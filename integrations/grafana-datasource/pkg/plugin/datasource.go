package plugin

import (
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"net/http"
	"strconv"
	"strings"
	"sync"
	"time"

	"github.com/grafana/grafana-plugin-sdk-go/backend"
	"github.com/grafana/grafana-plugin-sdk-go/backend/httpclient"
	"github.com/grafana/grafana-plugin-sdk-go/backend/instancemgmt"
	"github.com/grafana/grafana-plugin-sdk-go/backend/resource/httpadapter"
	"github.com/grafana/grafana-plugin-sdk-go/data"
)

var (
	_ backend.QueryDataHandler      = (*Datasource)(nil)
	_ backend.CheckHealthHandler    = (*Datasource)(nil)
	_ backend.CallResourceHandler   = (*Datasource)(nil)
	_ instancemgmt.InstanceDisposer = (*Datasource)(nil)
)

// Queries of one request that run at once.
const parallelQueries = 4

// Datasource is one configured Magpie data source.
type Datasource struct {
	uid, name   string
	settings    Settings
	settingsErr error
	client      *Client
	resources   backend.CallResourceHandler
}

// NewDatasource makes the instance for a data source's settings. Bad settings do not fail here: the health check
// and every query say what is wrong.
func NewDatasource(ctx context.Context, s backend.DataSourceInstanceSettings) (instancemgmt.Instance, error) {
	d := &Datasource{uid: s.UID, name: s.Name}
	d.settings, d.settingsErr = LoadSettings(s)
	if d.settingsErr == nil {
		opts, err := s.HTTPClientOptions(ctx)
		if err != nil {
			d.settingsErr = fmt.Errorf("the HTTP settings of this data source cannot be used: %w", err)
		} else {
			hc, err := httpclient.New(opts)
			if err != nil {
				d.settingsErr = fmt.Errorf("the HTTP client cannot be made (check the CA certificate): %w", err)
			} else {
				d.client = NewClient(d.settings, hc)
			}
		}
	}
	mux := http.NewServeMux()
	mux.HandleFunc("/values", d.handleValues)
	mux.HandleFunc("/body", d.handleBody)
	d.resources = httpadapter.New(mux)
	return d, nil
}

// Dispose: nothing to free (the HTTP client keeps no state that needs a close).
func (d *Datasource) Dispose() {}

// QueryData runs the queries of a request, a few at once.
func (d *Datasource) QueryData(ctx context.Context, req *backend.QueryDataRequest) (*backend.QueryDataResponse, error) {
	res := backend.NewQueryDataResponse()
	var mu sync.Mutex
	var wg sync.WaitGroup
	sem := make(chan struct{}, parallelQueries)
	alert := fromAlert(req.Headers)
	for _, q := range req.Queries {
		wg.Add(1)
		go func(q backend.DataQuery) {
			defer wg.Done()
			sem <- struct{}{}
			defer func() { <-sem }()
			r := d.query(ctx, q, alert)
			mu.Lock()
			res.Responses[q.RefID] = r
			mu.Unlock()
		}(q)
	}
	wg.Wait()
	return res, nil
}

// fromAlert: Grafana evaluates an alert rule (or its preview) with the header FromAlert; on the network its name
// can arrive canonicalized ("Fromalert").
func fromAlert(headers map[string]string) bool {
	for k, v := range headers {
		if strings.EqualFold(k, backend.FromAlertHeaderName) && v == "true" {
			return true
		}
	}
	return false
}

func (d *Datasource) query(ctx context.Context, dq backend.DataQuery, alert bool) backend.DataResponse {
	if d.settingsErr != nil {
		return backend.ErrDataResponseWithSource(backend.StatusBadRequest, backend.ErrorSourceDownstream, d.settingsErr.Error())
	}
	q, err := parseQuery(dq.JSON, dq.QueryType, alert)
	if err != nil {
		return backend.ErrDataResponseWithSource(backend.StatusBadRequest, backend.ErrorSourceDownstream, err.Error())
	}
	q.MaxDataPoints = dq.MaxDataPoints
	tr := NewTimeRange(dq.TimeRange.From, dq.TimeRange.To)
	frames, err := d.run(ctx, q, tr, dq.Interval, alert)
	if err != nil {
		return errResponse(err)
	}
	return backend.DataResponse{Frames: frames}
}

func (d *Datasource) run(ctx context.Context, q Query, tr TimeRange, interval time.Duration, alert bool) (data.Frames, error) {
	c := d.client
	switch q.QueryType {
	case TypeSearch:
		return d.runSearch(ctx, c, q, tr)
	case TypeTraces:
		return d.runTraces(ctx, c, q, tr)
	case TypeTrace:
		return d.runTrace(ctx, c, q)
	case TypeMetrics:
		return d.runMetrics(ctx, c, q, tr, interval, alert)
	case TypeStats:
		return d.runStats(ctx, c, q, tr)
	case TypeValues:
		return d.runValues(ctx, c, q, tr)
	}
	return nil, fmt.Errorf("unknown query type %q", q.QueryType)
}

// errResponse: an error of magpie-server or of the network is the server's side (downstream); a query that cannot be
// made is the user's (also downstream for Grafana: not an error of the plugin).
func errResponse(err error) backend.DataResponse {
	var ae *APIError
	var ne *NetError
	switch {
	case errors.As(err, &ae):
		return backend.ErrDataResponseWithSource(backend.Status(ae.Status), backend.ErrorSourceDownstream, err.Error())
	case errors.As(err, &ne):
		return backend.ErrDataResponseWithSource(backend.StatusBadGateway, backend.ErrorSourceDownstream, err.Error())
	case errors.Is(err, context.Canceled), errors.Is(err, context.DeadlineExceeded):
		return backend.ErrDataResponseWithSource(backend.StatusTimeout, backend.ErrorSourceDownstream, "the query was stopped before magpie-server answered: "+err.Error())
	}
	return backend.ErrDataResponseWithSource(backend.StatusBadRequest, backend.ErrorSourceDownstream, err.Error())
}

// withQHint: a 400 for an unknown field when the body has search words is the answer of magpie-server 0.1.0, which
// does not read them.
func withQHint(err error, body map[string]any) error {
	var ae *APIError
	if _, hasQ := body["q"]; hasQ && errors.As(err, &ae) && ae.Status == http.StatusBadRequest && strings.Contains(ae.Message, "unknown field") {
		return fmt.Errorf("%w. If this server is magpie-server 0.1.0: it does not read search words (they come with the next release); use the filters", err)
	}
	return err
}

// CallResource serves the resources of the query editor: GET values, POST body.
func (d *Datasource) CallResource(ctx context.Context, req *backend.CallResourceRequest, sender backend.CallResourceResponseSender) error {
	return d.resources.CallResource(ctx, req, sender)
}

func writeJSON(w http.ResponseWriter, status int, v any) {
	w.Header().Set("Content-Type", "application/json")
	w.WriteHeader(status)
	_ = json.NewEncoder(w).Encode(v)
}

func writeErr(w http.ResponseWriter, err error) {
	status := http.StatusBadRequest
	var ae *APIError
	var ne *NetError
	if errors.As(err, &ae) || errors.As(err, &ne) {
		status = http.StatusBadGateway
	}
	writeJSON(w, status, map[string]string{"error": err.Error()})
}

// handleValues: GET values?field=model (or attribute=user.plan) &from=<ms>&to=<ms>&limit=<n>: the values of a field
// or attribute in the time range, most spans first. For the lists of the query editor.
func (d *Datasource) handleValues(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodGet {
		writeJSON(w, http.StatusMethodNotAllowed, map[string]string{"error": "GET only"})
		return
	}
	if d.settingsErr != nil {
		writeErr(w, d.settingsErr)
		return
	}
	qs := r.URL.Query()
	now := time.Now()
	tr := NewTimeRange(now.Add(-24*time.Hour), now)
	if v, err := strconv.ParseInt(qs.Get("from"), 10, 64); err == nil {
		tr.From = v
	}
	if v, err := strconv.ParseInt(qs.Get("to"), 10, 64); err == nil {
		tr.To = v + 1
	}
	limit, _ := strconv.Atoi(qs.Get("limit"))
	q := Query{QueryType: TypeValues, Field: qs.Get("field"), Attribute: qs.Get("attribute")}
	vals, err := fetchValues(r.Context(), d.client, q, tr, clampLimit(limit, 200, 1000))
	if err != nil {
		writeErr(w, err)
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"values": vals})
}

// handleBody: POST body {"query": <query>}: the JSON body that the builder's query sends (without the time range,
// which a query of code mode gets on each run), so the editor can start code mode from the builder.
func (d *Datasource) handleBody(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodPost {
		writeJSON(w, http.StatusMethodNotAllowed, map[string]string{"error": "POST only"})
		return
	}
	var in struct {
		Query json.RawMessage `json:"query"`
	}
	if err := json.NewDecoder(http.MaxBytesReader(w, r.Body, 1<<20)).Decode(&in); err != nil {
		writeErr(w, fmt.Errorf("the request cannot be read: %w", err))
		return
	}
	q, err := ParseQuery(in.Query, "")
	if err != nil {
		writeErr(w, err)
		return
	}
	route, body, err := CodeBody(q)
	if err != nil {
		writeErr(w, err)
		return
	}
	writeJSON(w, http.StatusOK, map[string]any{"route": route, "body": body})
}

// CodeBody: the route and the body of a builder query, with the time range taken out (and, for metrics, the time
// bucket, which the plugin sets from Grafana's interval).
func CodeBody(q Query) (string, map[string]any, error) {
	q.EditorMode = ModeBuilder
	tr := TimeRange{}
	unwrap := func(f any) (any, bool) {
		m, _ := f.(map[string]any)
		and, _ := m["and"].([]any)
		if len(and) == 1 {
			return and[0], true
		}
		return nil, false
	}
	switch q.QueryType {
	case TypeSearch:
		body, _, err := searchBodies(q, tr)
		if err != nil {
			return "", nil, err
		}
		setOrDelete(body, "filter", unwrap)
		return "POST /v1/search", body, nil
	case TypeTraces:
		sortSlowest := q.Sort == "slowest"
		if sortSlowest {
			q.Sort = "newest"
		}
		body, err := tracesBody(q, tr)
		if err != nil {
			return "", nil, err
		}
		delete(body, "previewChars")
		setOrDelete(body, "filter", unwrap)
		return "POST /v1/traces/find", body, nil
	case TypeMetrics:
		body, _, _, err := metricsBody(q, tr, 60000, false)
		if err != nil {
			return "", nil, err
		}
		delete(body, "groupBy")
		setOrDelete(body, "filter", unwrap)
		return "POST /v1/aggregate", body, nil
	case TypeStats:
		body, err := statsBody(q, tr)
		if err != nil {
			return "", nil, err
		}
		inner := body["query"].(map[string]any)
		setOrDelete(inner, "filter", unwrap)
		return "POST /v1/traces/stats", body, nil
	}
	return "", nil, fmt.Errorf("the query type %s has no code mode", q.QueryType)
}

func setOrDelete(m map[string]any, key string, unwrap func(any) (any, bool)) {
	if v, ok := unwrap(m[key]); ok {
		m[key] = v
	} else {
		delete(m, key)
	}
}
