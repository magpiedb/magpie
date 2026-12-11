package plugin

import (
	"context"
	"encoding/json"
	"net"
	"net/http"
	"net/http/httptest"
	"strings"
	"testing"

	"github.com/grafana/grafana-plugin-sdk-go/backend"
)

func health(t *testing.T, d *Datasource) *backend.CheckHealthResult {
	t.Helper()
	r, err := d.CheckHealth(context.Background(), &backend.CheckHealthRequest{})
	if err != nil {
		t.Fatal(err)
	}
	return r
}

func wantHealth(t *testing.T, r *backend.CheckHealthResult, ok bool, parts ...string) {
	t.Helper()
	if (r.Status == backend.HealthStatusOk) != ok {
		t.Errorf("status %v, want ok=%v: %s", r.Status, ok, r.Message)
	}
	for _, p := range parts {
		if !strings.Contains(r.Message, p) {
			t.Errorf("message lacks %q: %s", p, r.Message)
		}
	}
}

// Recorded from the real server: a key that may read, and a key that is not in its key file.
func TestHealthRealServer(t *testing.T) {
	f := newCassette(t, "health_ok")
	wantHealth(t, health(t, newDS(t, f.URL, "mgp_test", "")), true, "Connected to magpie-server 0.1.0: 24 traces, 78 spans in the store.")
	if got := strings.Join(f.requests(), ", "); got != "GET /healthz, GET /v1/version, GET /v1/storage" {
		t.Errorf("requests: %s", got)
	}
	g := newCassette(t, "health_wrong_key")
	wantHealth(t, health(t, newDS(t, g.URL, "mgp_0000000000000000000000000000000000000000000000000000000000000000", "")), false,
		"magpie-server refused the API key (401)", "Check the key")
	h := newCassette(t, "health_no_key")
	wantHealth(t, health(t, newDS(t, h.URL, "", "")), false, "asks for an API key")
	// A key of tenant default with another tenant: the server refuses it (403).
	k := newCassette(t, "health_other_tenant")
	wantHealth(t, health(t, newDS(t, k.URL, "mgp_test", "acme")), false, "refused the request (403)", "the tenant comes from the key")
}

func fake(t *testing.T, routes map[string]func(w http.ResponseWriter, r *http.Request)) *httptest.Server {
	t.Helper()
	s := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if h, ok := routes[r.URL.Path]; ok {
			h(w, r)
			return
		}
		http.NotFound(w, r)
	}))
	t.Cleanup(s.Close)
	return s
}

func answer(status int, body string) func(http.ResponseWriter, *http.Request) {
	return func(w http.ResponseWriter, _ *http.Request) {
		w.WriteHeader(status)
		_, _ = w.Write([]byte(body))
	}
}

func TestHealthNotMagpie(t *testing.T) {
	s := fake(t, map[string]func(http.ResponseWriter, *http.Request){})
	wantHealth(t, health(t, newDS(t, s.URL, "", "")), false, "not magpie-server", "GET /healthz is 404")
	s2 := fake(t, map[string]func(http.ResponseWriter, *http.Request){"/healthz": answer(200, "ok"), "/v1/version": answer(200, `{"name":"something-else"}`)})
	wantHealth(t, health(t, newDS(t, s2.URL, "", "")), false, "does not name it")
	// A web app that answers every path with a page (Grafana itself, a proxy's login page): 200 with HTML.
	page := func(w http.ResponseWriter, _ *http.Request) {
		w.Header().Set("Content-Type", "text/html")
		_, _ = w.Write([]byte("<!doctype html><html><body>Grafana</body></html>"))
	}
	s3 := fake(t, map[string]func(http.ResponseWriter, *http.Request){"/healthz": answer(200, "Ok"), "/v1/version": page})
	wantHealth(t, health(t, newDS(t, s3.URL, "", "")), false, "is not magpie-server", "a web page", "port 4318")
}

func TestHealthNothingListens(t *testing.T) {
	l, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	addr := l.Addr().String()
	l.Close()
	wantHealth(t, health(t, newDS(t, "http://"+addr, "", "")), false, "cannot be reached at http://"+addr, "Nothing listens there")
}

func TestHealthHostNotAllowed(t *testing.T) {
	msg := `{"error":"HOST_NOT_ALLOWED: with no API keys this server answers only to localhost, IP addresses and the names of --allowed-host"}`
	s := fake(t, map[string]func(http.ResponseWriter, *http.Request){"/healthz": answer(403, msg)})
	wantHealth(t, health(t, newDS(t, s.URL, "", "")), false, "--allowed-host")
}

func TestHealthTenants(t *testing.T) {
	ok := func(w http.ResponseWriter, _ *http.Request) {
		_, _ = w.Write([]byte(`{"name":"magpie-server","version":"0.1.0"}`))
	}
	// --auth trusted-header with no tenant in the settings: 400.
	s := fake(t, map[string]func(http.ResponseWriter, *http.Request){"/healthz": answer(200, "ok"), "/v1/version": ok,
		"/v1/storage": answer(400, `{"error":"x-magpie-tenant is required"}`)})
	wantHealth(t, health(t, newDS(t, s.URL, "", "")), false, "set the tenant")
	// A tenant with no store yet: fine, with a note.
	var gotTenant string
	s2 := fake(t, map[string]func(http.ResponseWriter, *http.Request){"/healthz": answer(200, "ok"), "/v1/version": ok,
		"/v1/storage": func(w http.ResponseWriter, r *http.Request) {
			gotTenant = r.Header.Get("x-magpie-tenant")
			w.WriteHeader(404)
			_, _ = w.Write([]byte(`{"error":"no store for this tenant"}`))
		}})
	wantHealth(t, health(t, newDS(t, s2.URL, "", "acme")), true, `The tenant "acme" has no store yet`)
	if gotTenant != "acme" {
		t.Errorf("x-magpie-tenant: %q", gotTenant)
	}
	// Writes refused (a nearly full disk): queries still work.
	s3 := fake(t, map[string]func(http.ResponseWriter, *http.Request){"/healthz": answer(503, "writes are refused: the disk is nearly full"), "/v1/version": ok,
		"/v1/storage": answer(200, `{"mode":"local","spans":3,"traces":1}`)})
	wantHealth(t, health(t, newDS(t, s3.URL, "", "")), true, "1 traces, 3 spans", "writes are refused: the disk is nearly full")
}

func TestBadSettings(t *testing.T) {
	for url, want := range map[string]string{
		"":                      "the URL is empty",
		"localhost:4318":        "must start with http:// or https://",
		"http://u:p@host:4318":  "must not hold a user or a password",
		"http://host:4318/?x=1": "must not have a query",
		"ftp://host":            "must start with http:// or https://",
	} {
		wantHealth(t, health(t, newDS(t, url, "", "")), false, want)
	}
	wantHealth(t, health(t, newDS(t, "http://localhost:4318", "", "Acme")), false, "lower case only")
	d := newDS(t, "http://localhost:4318/", "", "")
	if d.settings.URL != "http://localhost:4318" {
		t.Errorf("url %q", d.settings.URL)
	}
	// A query of a data source with bad settings says what is wrong.
	r := run(t, newDS(t, "localhost", "", ""), `{"queryType":"search"}`, 0)
	if r.Error == nil || !strings.Contains(r.Error.Error(), "must start with http://") {
		t.Errorf("query error: %v", r.Error)
	}
}

func TestKeyAndTenantHeaders(t *testing.T) {
	var auth, tenant string
	s := fake(t, map[string]func(http.ResponseWriter, *http.Request){"/v1/traces/stats": func(w http.ResponseWriter, r *http.Request) {
		auth, tenant = r.Header.Get("Authorization"), r.Header.Get("x-magpie-tenant")
		_, _ = w.Write([]byte(`{"scanned":0,"complete":true,"buckets":[]}`))
	}})
	r := run(t, newDS(t, s.URL, "mgp_abc", "acme"), `{"queryType":"stats"}`, 0)
	if r.Error != nil {
		t.Fatal(r.Error)
	}
	if auth != "Bearer mgp_abc" || tenant != "acme" {
		t.Errorf("headers: %q %q", auth, tenant)
	}
	run(t, newDS(t, s.URL, "", ""), `{"queryType":"stats"}`, 0)
	if auth != "" || tenant != "" {
		t.Errorf("no key and no tenant must send no header: %q %q", auth, tenant)
	}
}

// magpie-server 0.1.0 does not read search words: its 400 gets a hint.
func TestSearchWordsOnOldServer(t *testing.T) {
	s := fake(t, map[string]func(http.ResponseWriter, *http.Request){"/v1/search": answer(400,
		`{"error":"bad request body: an unknown field, expected one of `+"`filter`, `sort`"+` at line 1 column 5"}`)})
	r := run(t, newDS(t, s.URL, "", ""), `{"queryType":"search","q":"refund"}`, 0)
	if r.Error == nil || !strings.Contains(r.Error.Error(), "magpie-server 0.1.0") || !strings.Contains(r.Error.Error(), "use the filters") {
		t.Fatalf("error: %v", r.Error)
	}
	if r.Status != backend.StatusBadRequest || r.ErrorSource != backend.ErrorSourceDownstream {
		t.Errorf("status %v source %v", r.Status, r.ErrorSource)
	}
	// Without search words the same 400 has no hint.
	r = run(t, newDS(t, s.URL, "", ""), `{"queryType":"search","model":"x"}`, 0)
	if r.Error == nil || strings.Contains(r.Error.Error(), "0.1.0") {
		t.Errorf("error: %v", r.Error)
	}
}

func TestResourceValuesAndBody(t *testing.T) {
	f := newCassette(t, "values_model")
	d := newDS(t, f.URL, "mgp_test", "")
	var got struct {
		Values []Value `json:"values"`
	}
	callResource(t, d, "GET", "values?field=model&from=1796887000000&to=1796897999999&limit=1000", nil, &got)
	if len(got.Values) != 3 || got.Values[0].Count == 0 {
		t.Errorf("values: %+v", got.Values)
	}
	var body struct {
		Route string         `json:"route"`
		Body  map[string]any `json:"body"`
	}
	callResource(t, d, "POST", "body", []byte(`{"query":{"queryType":"metrics","metric":"cost","model":"model-alpha","splitBy":"kind"}}`), &body)
	b, _ := json.Marshal(body.Body)
	want := `{"filter":{"model":"model-alpha"},"limit":10,"metrics":["costNanos"],"sort":{"by":{"sum":0},"order":"desc"},"thenBy":{"field":"kind"}}`
	if body.Route != "POST /v1/aggregate" || string(b) != want {
		t.Errorf("code body: %s %s\nwant %s", body.Route, b, want)
	}
}

type sender struct{ res *backend.CallResourceResponse }

func (s *sender) Send(r *backend.CallResourceResponse) error {
	s.res = r
	return nil
}

func callResource(t *testing.T, d *Datasource, method, path string, body []byte, out any) {
	t.Helper()
	var s sender
	url := "/" + path
	if err := d.CallResource(context.Background(), &backend.CallResourceRequest{Method: method, Path: strings.SplitN(path, "?", 2)[0], URL: url, Body: body}, &s); err != nil {
		t.Fatal(err)
	}
	if s.res == nil || s.res.Status != 200 {
		t.Fatalf("%s %s: %+v", method, path, s.res)
	}
	if err := json.Unmarshal(s.res.Body, out); err != nil {
		t.Fatal(err)
	}
}

// The search frame holds exactly the page of POST /v1/search, in its order: a span of the export that is not in the
// page (a tie at the edge of the window, a span that came late) is left out, and a span of the page that the export
// does not have (deleted in between) keeps its row.
func TestSearchKeepsExactlyThePage(t *testing.T) {
	page := `{"spans":[{"traceId":"t1","spanId":"b","startedAt":2000},{"traceId":"t1","spanId":"a","startedAt":1000},{"traceId":"t2","spanId":"gone","startedAt":1000}],"nextCursor":null}`
	export := `{"traceId":"t9","spanId":"late","name":"late","kind":"internal","startedAt":1500,"input":"not in the page"}
{"traceId":"t1","spanId":"a","name":"first","kind":"internal","startedAt":1000,"input":"one"}
{"traceId":"t1","spanId":"b","name":"second","kind":"internal","startedAt":2000,"input":"two"}
`
	var exportBody string
	s := fake(t, map[string]func(http.ResponseWriter, *http.Request){
		"/v1/search": answer(200, page),
		"/v1/export": func(w http.ResponseWriter, r *http.Request) {
			b := make([]byte, 4096)
			n, _ := r.Body.Read(b)
			exportBody = string(b[:n])
			_, _ = w.Write([]byte(export))
		},
	})
	r := run(t, newDS(t, s.URL, "", ""), `{"queryType":"search","kind":"internal"}`, 0)
	if r.Error != nil {
		t.Fatal(r.Error)
	}
	fr := r.Frames[0]
	if fr.Rows() != 3 {
		t.Fatalf("rows %d, want the 3 of the page", fr.Rows())
	}
	ids := []string{fr.Fields[3].At(0).(string), fr.Fields[3].At(1).(string), fr.Fields[3].At(2).(string)}
	if ids[0] != "t1:b" || ids[1] != "t1:a" || ids[2] != "t2:gone" {
		t.Errorf("rows %v", ids)
	}
	if b := fr.Fields[1].At(0).(string); b != "second: two" {
		t.Errorf("body %q", b)
	}
	if !strings.Contains(exportBody, `"from":1000`) || !strings.Contains(exportBody, `"to":2001`) {
		t.Errorf("the export must be the window of the page: %s", exportBody)
	}
}
