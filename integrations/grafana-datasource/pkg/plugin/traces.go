package plugin

import (
	"context"
	"fmt"
	"sort"
	"strings"
	"sync"
	"time"

	"github.com/grafana/grafana-plugin-sdk-go/data"
)

const (
	tracesDefaultLimit = 50
	tracesMaxLimit     = 1000
	// "slowest": the traces above the p95 duration that are read to find the slowest.
	slowestRead = 1000
	// The models of a page: at most this many, each one request.
	maxModels = 50
)

// tracesBody: the body of POST /v1/traces/find, and the trace filter (with the time range) for the stats of
// "slowest".
func tracesBody(q Query, tr TimeRange) (map[string]any, error) {
	if q.EditorMode == ModeCode {
		raw, err := parseRaw(q.RawBody)
		if err != nil {
			return nil, err
		}
		raw["filter"] = withTime(raw["filter"], tr)
		if _, ok := raw["limit"]; !ok {
			raw["limit"] = tracesDefaultLimit
		}
		raw["previewChars"] = 200
		return raw, nil
	}
	f, err := q.TraceFilter()
	if err != nil {
		return nil, err
	}
	body := map[string]any{"filter": withTime(f, tr), "limit": clampLimit(q.Limit, tracesDefaultLimit, tracesMaxLimit), "previewChars": 200}
	switch q.Sort {
	case "", "newest":
		body["sort"] = "newest"
	case "oldest":
		body["sort"] = "oldest"
	case "slowest":
		body["sort"] = "newest"
	default:
		return nil, fmt.Errorf("unknown sort %q: use newest, oldest or slowest", q.Sort)
	}
	if q.Q != "" {
		body["q"] = q.Q
	}
	return body, nil
}

// runTraces: a table of traces (POST /v1/traces/find), with the service and environment of each root span and the
// models of each trace, which the trace summary does not hold. That costs 2 more requests and one per model of the
// page: POST /v1/export of the root spans (by trace id), POST /v1/aggregate of the models of the page, then for each
// model POST /v1/aggregate by trace id.
func (d *Datasource) runTraces(ctx context.Context, c *Client, q Query, tr TimeRange) (data.Frames, error) {
	body, err := tracesBody(q, tr)
	if err != nil {
		return nil, err
	}
	var notices []data.Notice
	slowest := q.EditorMode != ModeCode && q.Sort == "slowest"
	limit := clampLimit(q.Limit, tracesDefaultLimit, tracesMaxLimit)
	if slowest {
		if q.Q != "" {
			return nil, fmt.Errorf("\"slowest\" reads the p95 duration from POST /v1/traces/stats, which does not take search words: use the filters, or sort by newest")
		}
		var st Stats
		if err := c.Call(ctx, "POST", "/v1/traces/stats", map[string]any{"query": map[string]any{"filter": body["filter"]}, "bars": 2}, &st); err != nil {
			return nil, err
		}
		if st.DurationP95Ms == nil {
			return data.Frames{d.tracesFrame(nil, nil, nil)}, nil
		}
		p95 := *st.DurationP95Ms
		f := body["filter"].(map[string]any)
		f["and"] = append(asList(f["and"]), map[string]any{"durationMs": map[string]any{"min": p95}})
		body["limit"] = slowestRead
		if !st.Complete {
			notices = append(notices, data.Notice{Severity: data.NoticeSeverityInfo, Text: fmt.Sprintf("The p95 duration (%d ms) is of the newest %d matching traces.", p95, st.Scanned)})
		}
	}
	var list TraceList
	if err := c.Call(ctx, "POST", "/v1/traces/find", body, &list); err != nil {
		return nil, withQHint(err, body)
	}
	traces := list.Traces
	if slowest {
		sort.SliceStable(traces, func(i, j int) bool { return traceDuration(traces[i]) > traceDuration(traces[j]) })
		if list.Count > uint64(len(traces)) {
			notices = append(notices, data.Notice{Severity: data.NoticeSeverityInfo, Text: fmt.Sprintf("%d traces are above the p95 duration: these are the slowest of the newest %d of them.", list.Count, len(traces))})
		}
		if len(traces) > limit {
			traces = traces[:limit]
		}
	} else if list.Count > uint64(len(traces)) {
		notices = append(notices, data.Notice{Severity: data.NoticeSeverityInfo, Text: fmt.Sprintf("%d traces match: the table shows %d. Raise the limit or narrow the query.", list.Count, len(traces))})
	}
	roots, models, err := d.traceDetails(ctx, c, traces)
	if err != nil {
		return nil, err
	}
	f := d.tracesFrame(traces, roots, models)
	f.AppendNotices(notices...)
	return data.Frames{f}, nil
}

func asList(v any) []any {
	l, _ := v.([]any)
	return l
}

func traceDuration(t TraceRef) int64 {
	if t.EndedAt == nil {
		return -1
	}
	return *t.EndedAt - t.StartedAt
}

// traceDetails: the root span of each trace (service, environment) and its models.
func (d *Datasource) traceDetails(ctx context.Context, c *Client, traces []TraceRef) (map[string]Span, map[string][]string, error) {
	roots := map[string]Span{}
	models := map[string][]string{}
	if len(traces) == 0 {
		return roots, models, nil
	}
	ids := make([]any, len(traces))
	rootOf := map[string]string{}
	for i, t := range traces {
		ids[i] = map[string]any{"traceId": t.TraceID}
		rootOf[t.TraceID] = t.RootSpanID
	}
	var mu sync.Mutex
	var wg sync.WaitGroup
	var firstErr error
	fail := func(err error) {
		mu.Lock()
		if firstErr == nil {
			firstErr = err
		}
		mu.Unlock()
	}
	wg.Add(2)
	go func() {
		defer wg.Done()
		// The spans with no parent of these traces; the trace's root is the one of rootSpanId (else the earliest).
		err := c.Lines(ctx, "/v1/export", map[string]any{"filter": map[string]any{"rootOnly": true, "or": ids}}, 4*len(traces)+100, func(line []byte) (bool, error) {
			s, err := decodeSpan(line)
			if err != nil {
				return false, err
			}
			mu.Lock()
			defer mu.Unlock()
			old, seen := roots[s.TraceID]
			if !seen || s.SpanID == rootOf[s.TraceID] || (old.SpanID != rootOf[s.TraceID] && s.StartedAt < old.StartedAt) {
				s.Input, s.Output = "", ""
				roots[s.TraceID] = s
			}
			return true, nil
		})
		if err != nil {
			fail(err)
		}
	}()
	go func() {
		defer wg.Done()
		var all Aggregate
		err := c.Call(ctx, "POST", "/v1/aggregate", map[string]any{"filter": map[string]any{"or": ids}, "groupBy": map[string]any{"field": "model"},
			"sort": map[string]any{"by": "count"}, "limit": maxModels}, &all)
		if err != nil {
			fail(err)
			return
		}
		sem := make(chan struct{}, 4)
		var mwg sync.WaitGroup
		for _, r := range all.Rows {
			m, ok := r.Key.(string)
			if !ok {
				continue
			}
			mwg.Add(1)
			go func(m string) {
				defer mwg.Done()
				sem <- struct{}{}
				defer func() { <-sem }()
				var by Aggregate
				err := c.Call(ctx, "POST", "/v1/aggregate", map[string]any{"filter": map[string]any{"model": m, "or": ids}, "groupBy": map[string]any{"field": "traceId"}}, &by)
				if err != nil {
					fail(err)
					return
				}
				mu.Lock()
				for _, row := range by.Rows {
					if t, ok := row.Key.(string); ok {
						models[t] = append(models[t], m)
					}
				}
				mu.Unlock()
			}(m)
		}
		mwg.Wait()
	}()
	wg.Wait()
	if firstErr != nil {
		return nil, nil, firstErr
	}
	for t := range models {
		sort.Strings(models[t])
	}
	return roots, models, nil
}

func (d *Datasource) tracesFrame(traces []TraceRef, roots map[string]Span, models map[string][]string) *data.Frame {
	n := len(traces)
	ts := make([]time.Time, n)
	ids := make([]string, n)
	names := make([]string, n)
	services := make([]string, n)
	envs := make([]string, n)
	mods := make([]string, n)
	durs := make([]*float64, n)
	spans := make([]uint64, n)
	errs := make([]uint64, n)
	status := make([]string, n)
	inTok := make([]uint64, n)
	outTok := make([]uint64, n)
	cost := make([]float64, n)
	users := make([]string, n)
	sessions := make([]string, n)
	inputs := make([]string, n)
	outputs := make([]string, n)
	for i, t := range traces {
		ts[i] = time.UnixMilli(t.StartedAt).UTC()
		ids[i] = t.TraceID
		names[i] = str(t.Name)
		if r, ok := roots[t.TraceID]; ok {
			services[i], envs[i] = str(r.Service), str(r.Environment)
		}
		mods[i] = strings.Join(models[t.TraceID], ", ")
		if t.EndedAt != nil {
			v := float64(*t.EndedAt - t.StartedAt)
			durs[i] = &v
		}
		spans[i], errs[i] = t.SpanCount, t.ErrorCount
		if t.ErrorCount > 0 {
			status[i] = "error"
		} else {
			status[i] = "ok"
		}
		inTok[i], outTok[i] = t.InputTokens, t.OutputTokens
		cost[i] = nanosToUSD(t.CostNanos)
		users[i], sessions[i] = str(t.UserID), str(t.SessionID)
		inputs[i], outputs[i] = str(t.InputPreview), str(t.OutputPreview)
	}
	statusMap := data.ValueMappings{data.ValueMapper{"error": {Text: "error", Color: "red", Index: 0}, "ok": {Text: "ok", Color: "green", Index: 1}}}
	f := data.NewFrame("traces",
		data.NewField("time", nil, ts).SetConfig(&data.FieldConfig{DisplayNameFromDS: "Time"}),
		d.traceIDField(ids),
		data.NewField("name", nil, names).SetConfig(&data.FieldConfig{DisplayNameFromDS: "Name"}),
		data.NewField("service", nil, services).SetConfig(&data.FieldConfig{DisplayNameFromDS: "Service"}),
		data.NewField("environment", nil, envs).SetConfig(&data.FieldConfig{DisplayNameFromDS: "Environment"}),
		data.NewField("models", nil, mods).SetConfig(&data.FieldConfig{DisplayNameFromDS: "Models"}),
		data.NewField("duration", nil, durs).SetConfig(&data.FieldConfig{DisplayNameFromDS: "Duration", Unit: "ms"}),
		data.NewField("spans", nil, spans).SetConfig(&data.FieldConfig{DisplayNameFromDS: "Spans"}),
		data.NewField("errors", nil, errs).SetConfig(&data.FieldConfig{DisplayNameFromDS: "Failed spans"}),
		data.NewField("status", nil, status).SetConfig(&data.FieldConfig{DisplayNameFromDS: "Status", Mappings: statusMap}),
		data.NewField("inputTokens", nil, inTok).SetConfig(&data.FieldConfig{DisplayNameFromDS: "Input tokens", Unit: "short"}),
		data.NewField("outputTokens", nil, outTok).SetConfig(&data.FieldConfig{DisplayNameFromDS: "Output tokens", Unit: "short"}),
		data.NewField("cost", nil, cost).SetConfig(&data.FieldConfig{DisplayNameFromDS: "Cost", Unit: "currencyUSD", Decimals: uint16Ptr(6)}),
		data.NewField("userId", nil, users).SetConfig(&data.FieldConfig{DisplayNameFromDS: "User"}),
		data.NewField("sessionId", nil, sessions).SetConfig(&data.FieldConfig{DisplayNameFromDS: "Session"}),
		data.NewField("input", nil, inputs).SetConfig(&data.FieldConfig{DisplayNameFromDS: "Input"}),
		data.NewField("output", nil, outputs).SetConfig(&data.FieldConfig{DisplayNameFromDS: "Output"}),
	)
	f.SetMeta(&data.FrameMeta{PreferredVisualization: data.VisTypeTable})
	return f
}
