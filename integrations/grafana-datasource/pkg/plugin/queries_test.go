package plugin

import (
	"context"
	"encoding/json"
	"math"
	"strings"
	"testing"
	"time"

	"github.com/grafana/grafana-plugin-sdk-go/backend"
	"github.com/grafana/grafana-plugin-sdk-go/data"
	"github.com/grafana/grafana-plugin-sdk-go/experimental"
)

// The time range of every test: it holds all the traces of e2e/traffic.py --now-ms 1796898000000.
const (
	rangeFrom  = int64(1796887000000)
	rangeTo    = int64(1796898000000) // exclusive: Grafana's "to" is rangeTo - 1 ms
	firstTrace = "064fc2546035aac056bb2c625c923414"
)

// What e2e/traffic.py sent (its summary on stdout).
var sent = struct {
	traces, spans, failed, failedTools int
	costByModel                        map[string]float64
	inputTokens, outputTokens, cost    float64
}{24, 78, 8, 6, map[string]float64{"model-alpha": 0.016452, "model-beta": 0.017508, "model-gamma": 0.018564}, 6138, 2274, 0.052524}

func newDS(t *testing.T, url, key, tenant string) *Datasource {
	t.Helper()
	jd, _ := json.Marshal(map[string]any{"tenant": tenant})
	inst, err := NewDatasource(context.Background(), backend.DataSourceInstanceSettings{
		UID: "magpie-test", Name: "Magpie", Type: PluginID, URL: url, JSONData: jd,
		DecryptedSecureJSONData: map[string]string{"apiKey": key},
	})
	if err != nil {
		t.Fatal(err)
	}
	return inst.(*Datasource)
}

func run(t *testing.T, d *Datasource, queryJSON string, interval time.Duration) backend.DataResponse {
	t.Helper()
	var head struct {
		QueryType string `json:"queryType"`
	}
	if err := json.Unmarshal([]byte(queryJSON), &head); err != nil {
		t.Fatal(err)
	}
	res, err := d.QueryData(context.Background(), &backend.QueryDataRequest{Queries: []backend.DataQuery{{
		RefID: "A", QueryType: head.QueryType, JSON: json.RawMessage(queryJSON), Interval: interval, MaxDataPoints: 1000,
		TimeRange: backend.TimeRange{From: time.UnixMilli(rangeFrom), To: time.UnixMilli(rangeTo - 1)},
	}}})
	if err != nil {
		t.Fatal(err)
	}
	return res.Responses["A"]
}

// cassetteRun: the query against the recorded answers, and its golden frames.
func cassetteRun(t *testing.T, name, queryJSON string, interval time.Duration) (*fakeServer, backend.DataResponse) {
	t.Helper()
	f := newCassette(t, name)
	d := newDS(t, f.URL, "mgp_test", "")
	r := run(t, d, queryJSON, interval)
	if r.Error != nil {
		t.Fatalf("query error: %v", r.Error)
	}
	experimental.CheckGoldenJSONResponse(t, "testdata", name, &r, *update)
	return f, r
}

func wantBodies(t *testing.T, f *fakeServer, method, path string, want ...string) {
	t.Helper()
	got := f.bodiesOf(method, path)
	if len(got) != len(want) {
		t.Fatalf("%s %s: %d requests, want %d: %v", method, path, len(got), len(want), got)
	}
	for i := range want {
		if got[i] != canonical([]byte(want[i])) {
			t.Errorf("%s %s request %d:\n got %s\nwant %s", method, path, i, got[i], canonical([]byte(want[i])))
		}
	}
}

func field(t *testing.T, f *data.Frame, name string) *data.Field {
	t.Helper()
	fl, _ := f.FieldByName(name)
	if fl == nil {
		t.Fatalf("frame %q has no field %q", f.Name, name)
	}
	return fl
}

func near(a, b float64) bool { return math.Abs(a-b) < 1e-9 }

func TestSearchBuilder(t *testing.T) {
	f, r := cassetteRun(t, "search_builder", `{"queryType":"search","model":"model-alpha","text":"kettle","limit":3}`, time.Minute)
	filter := `{"and":[{"model":"model-alpha","text":{"words":"kettle"}}],"from":1796887000000,"to":1796898000000}`
	wantBodies(t, f, "POST", "/v1/search", `{"filter":`+filter+`,"limit":3,"sort":"newest"}`)
	ex := f.bodiesOf("POST", "/v1/export")
	if len(ex) != 1 || !strings.Contains(ex[0], `"and":[`+canonical([]byte(filter))+`]`) {
		t.Fatalf("export of the page: %v", ex)
	}
	fr := r.Frames[0]
	if fr.Meta.Type != data.FrameTypeLogLines || fr.Meta.PreferredVisualization != data.VisTypeLogs {
		t.Errorf("meta: %+v", fr.Meta)
	}
	if fr.Rows() != 3 {
		t.Fatalf("rows %d, want 3", fr.Rows())
	}
	for i := 0; i < fr.Rows(); i++ {
		if m := field(t, fr, "model").At(i).(string); m != "model-alpha" {
			t.Errorf("row %d model %q", i, m)
		}
		if b := field(t, fr, "body").At(i).(string); !strings.Contains(b, "kettle") {
			t.Errorf("row %d body %q has no kettle", i, b)
		}
	}
	link := field(t, fr, "traceId").Config.Links[0]
	if link.Internal == nil || link.Internal.DatasourceUID != "magpie-test" {
		t.Errorf("trace link: %+v", link)
	}
}

func TestSearchWords(t *testing.T) {
	f, r := cassetteRun(t, "search_q", `{"queryType":"search","q":"kettle model:model-alpha","limit":2}`, time.Minute)
	wantBodies(t, f, "POST", "/v1/search", `{"filter":{"from":1796887000000,"to":1796898000000},"limit":2,"q":"kettle model:model-alpha","sort":"newest"}`)
	if ex := f.bodiesOf("POST", "/v1/export"); len(ex) != 1 || !strings.Contains(ex[0], `"q":"kettle model:model-alpha"`) {
		t.Errorf("the export must carry the search words: %v", ex)
	}
	if r.Frames[0].Rows() != 2 {
		t.Errorf("rows %d", r.Frames[0].Rows())
	}
}

func TestSearchCode(t *testing.T) {
	f, r := cassetteRun(t, "search_code", `{"queryType":"search","editorMode":"code","rawBody":"{\"filter\": {\"kind\": \"tool_call\", \"hasError\": true}, \"limit\": 10}"}`, time.Minute)
	wantBodies(t, f, "POST", "/v1/search", `{"filter":{"and":[{"hasError":true,"kind":"tool_call"}],"from":1796887000000,"to":1796898000000},"limit":10}`)
	fr := r.Frames[0]
	if fr.Rows() != sent.failedTools {
		t.Errorf("failed tool calls: %d, want %d", fr.Rows(), sent.failedTools)
	}
	for i := 0; i < fr.Rows(); i++ {
		if field(t, fr, "severity").At(i) != "error" {
			t.Errorf("row %d is not an error", i)
		}
	}
}

func TestTracesNewest(t *testing.T) {
	f, r := cassetteRun(t, "traces_newest", `{"queryType":"traces","service":"checkout-api","limit":4}`, time.Minute)
	wantBodies(t, f, "POST", "/v1/traces/find", `{"filter":{"and":[{"service":"checkout-api"}],"from":1796887000000,"to":1796898000000},"limit":4,"previewChars":200,"sort":"newest"}`)
	fr := r.Frames[0]
	if fr.Rows() != 4 {
		t.Fatalf("rows %d", fr.Rows())
	}
	for i := 0; i < 4; i++ {
		if s := field(t, fr, "service").At(i); s != "checkout-api" {
			t.Errorf("row %d service %v", i, s)
		}
		if m := field(t, fr, "models").At(i).(string); !strings.HasPrefix(m, "model-") {
			t.Errorf("row %d models %q", i, m)
		}
	}
	// One export of the roots and one of the failed spans of the page; one request for the models of the page, one
	// per model.
	if ex := f.bodiesOf("POST", "/v1/export"); len(ex) != 2 || !strings.Contains(strings.Join(ex, " "), `"hasError":true`) {
		t.Errorf("exports: %v", ex)
	}
	if len(fr.Meta.Notices) != 1 || !strings.Contains(fr.Meta.Notices[0].Text, "12 traces match") {
		t.Errorf("notice: %+v", fr.Meta.Notices)
	}
}

func TestTracesFilters(t *testing.T) {
	f, r := cassetteRun(t, "traces_filters", `{"queryType":"traces","model":["model-alpha","model-beta"],"errorsOnly":true,"minCostUsd":0.001,"limit":10}`, time.Minute)
	wantBodies(t, f, "POST", "/v1/traces/find", `{"filter":{"and":[{"anySpan":[{"or":[{"model":"model-alpha"},{"model":"model-beta"}]}],"costNanos":{"min":1000000},"hasError":true}],"from":1796887000000,"to":1796898000000},"limit":10,"previewChars":200,"sort":"newest"}`)
	fr := r.Frames[0]
	for i := 0; i < fr.Rows(); i++ {
		if field(t, fr, "status").At(i) != "error" {
			t.Errorf("row %d is not failed", i)
		}
		if c := field(t, fr, "cost").At(i).(float64); c < 0.001 {
			t.Errorf("row %d cost %v", i, c)
		}
	}
}

func TestTracesSlowest(t *testing.T) {
	f, r := cassetteRun(t, "traces_slowest", `{"queryType":"traces","sort":"slowest","limit":3}`, time.Minute)
	wantBodies(t, f, "POST", "/v1/traces/stats", `{"bars":2,"query":{"filter":{"from":1796887000000,"to":1796898000000}}}`)
	wantBodies(t, f, "POST", "/v1/traces/find", `{"filter":{"and":[{"durationMs":{"min":6010}}],"from":1796887000000,"to":1796898000000},"limit":1000,"previewChars":200,"sort":"newest"}`)
	fr := r.Frames[0]
	d := field(t, fr, "duration")
	for i := 1; i < fr.Rows(); i++ {
		if *d.At(i - 1).(*float64) < *d.At(i).(*float64) {
			t.Errorf("not slowest first at row %d", i)
		}
	}
	if fr.Rows() == 0 || *d.At(0).(*float64) < 6010 {
		t.Errorf("the slowest must be at or above the p95 (6010 ms)")
	}
}

func TestTraceByID(t *testing.T) {
	f, r := cassetteRun(t, "trace_by_id", `{"queryType":"trace","traceId":"`+firstTrace+`"}`, time.Minute)
	if got := strings.Join(f.requests(), ", "); got != "GET /v1/traces/"+firstTrace+"/spans?limit=0, GET /v1/traces/"+firstTrace {
		t.Errorf("requests: %s", got)
	}
	fr := r.Frames[0]
	if fr.Meta.PreferredVisualization != data.VisTypeTrace {
		t.Errorf("meta %+v", fr.Meta)
	}
	if fr.Rows() != 4 {
		t.Fatalf("spans %d, want 4 (two model calls, a tool call, the root)", fr.Rows())
	}
	// The fields Grafana's trace view reads (TraceSpanRow).
	for _, n := range []string{"traceID", "spanID", "parentSpanID", "operationName", "serviceName", "serviceTags", "startTime", "duration", "logs", "tags", "kind", "statusCode", "statusMessage"} {
		field(t, fr, n)
	}
	tags := string(field(t, fr, "tags").At(1).(json.RawMessage))
	for _, want := range []string{`{"key":"model","value":"model-alpha"}`, `{"key":"tokens.input","value":120}`, `{"key":"cost.usd","value":"0.00096"}`, `"key":"input","value":"user: where is my kettle order"`} {
		if !strings.Contains(tags, want) {
			t.Errorf("tags of a model call lack %s: %s", want, tags)
		}
	}
	if p := field(t, fr, "parentSpanID").At(0); p != "" {
		t.Errorf("root parent %q", p)
	}
}

func TestTraceNotFound(t *testing.T) {
	f := newCassette(t, "trace_not_found")
	d := newDS(t, f.URL, "mgp_test", "")
	r := run(t, d, `{"queryType":"trace","traceId":"0000000000000000000000000000beef"}`, time.Minute)
	if r.Error == nil || !strings.Contains(r.Error.Error(), "no trace with this id") {
		t.Fatalf("error: %v", r.Error)
	}
}

func seriesSum(t *testing.T, fr *data.Frame) float64 {
	t.Helper()
	s := 0.0
	v := fr.Fields[1]
	for i := 0; i < v.Len(); i++ {
		if p := v.At(i).(*float64); p != nil {
			s += *p
		}
	}
	return s
}

func TestMetricsCostByModel(t *testing.T) {
	f, r := cassetteRun(t, "metrics_cost_by_model", `{"queryType":"metrics","metric":"cost","kind":"model_generation","splitBy":"model"}`, time.Hour)
	wantBodies(t, f, "POST", "/v1/aggregate", `{"filter":{"and":[{"kind":"model_generation"}],"from":1796887000000,"to":1796898000000},"groupBy":{"time":{"bucketMs":3600000}},"limit":10,"metrics":["costNanos"],"sort":{"by":{"sum":0},"order":"desc"},"thenBy":{"field":"model"}}`)
	if len(r.Frames) != 3 {
		t.Fatalf("series %d, want 3", len(r.Frames))
	}
	for _, fr := range r.Frames {
		model := fr.Fields[1].Labels["model"]
		if got, want := seriesSum(t, fr), sent.costByModel[model]; !near(got, want) {
			t.Errorf("%s: cost %v, want %v (what e2e/traffic.py sent)", model, got, want)
		}
		if fr.Meta.Type != data.FrameTypeTimeSeriesMulti || fr.Fields[1].Config.Unit != "currencyUSD" {
			t.Errorf("meta %+v unit %q", fr.Meta, fr.Fields[1].Config.Unit)
		}
		// Every hour of the range is there: 1796886000000 (the bucket of the start) to the last before the end.
		if fr.Rows() != 4 {
			t.Errorf("%s: %d buckets, want 4", model, fr.Rows())
		}
	}
}

func TestMetricsErrorRate(t *testing.T) {
	f, r := cassetteRun(t, "metrics_error_rate", `{"queryType":"metrics","metric":"errorRate"}`, 30*time.Minute)
	wantBodies(t, f, "POST", "/v1/aggregate", `{"filter":{"from":1796887000000,"to":1796898000000},"groupBy":{"time":{"bucketMs":1800000}},"metrics":["errorCount"]}`)
	fr := r.Frames[0]
	if fr.Fields[1].Config.Unit != "percentunit" {
		t.Errorf("unit %q", fr.Fields[1].Config.Unit)
	}
	// A bucket's rate is its failed spans over its spans.
	for i := 0; i < fr.Rows(); i++ {
		if p := fr.Fields[1].At(i).(*float64); p != nil && (*p < 0 || *p > 1) {
			t.Errorf("rate %v", *p)
		}
	}
}

func TestMetricsDurationP95(t *testing.T) {
	f, _ := cassetteRun(t, "metrics_duration_p95", `{"queryType":"metrics","metric":"duration","percentile":95,"rootOnly":true}`, time.Hour)
	wantBodies(t, f, "POST", "/v1/aggregate", `{"filter":{"and":[{"rootOnly":true}],"from":1796887000000,"to":1796898000000},"groupBy":{"time":{"bucketMs":3600000}},"percentiles":[{"approx":false,"of":"durationMs","p":95}]}`)
}

func TestMetricsSplitByAttribute(t *testing.T) {
	f, r := cassetteRun(t, "metrics_split_attribute", `{"queryType":"metrics","metric":"count","splitBy":"attribute","splitAttribute":"user.plan","rootOnly":true}`, time.Hour)
	wantBodies(t, f, "POST", "/v1/aggregate", `{"filter":{"and":[{"rootOnly":true}],"from":1796887000000,"to":1796898000000},"groupBy":{"time":{"bucketMs":3600000}},"limit":10,"sort":{"by":"count","order":"desc"},"thenBy":{"attribute":"user.plan"}}`)
	total := 0.0
	for _, fr := range r.Frames {
		total += seriesSum(t, fr)
	}
	if total != float64(sent.traces) {
		t.Errorf("root spans by plan add up to %v, want %d", total, sent.traces)
	}
}

func TestMetricsCode(t *testing.T) {
	q := `{"queryType":"metrics","editorMode":"code","rawBody":"{\"filter\": {\"kind\": \"model_generation\"}, \"metrics\": [\"inputTokens\", \"outputTokens\"], \"thenBy\": {\"field\": \"model\"}}"}`
	f, r := cassetteRun(t, "metrics_code", q, time.Hour)
	wantBodies(t, f, "POST", "/v1/aggregate", `{"filter":{"and":[{"kind":"model_generation"}],"from":1796887000000,"to":1796898000000},"groupBy":{"time":{"bucketMs":3600000}},"metrics":["inputTokens","outputTokens"],"thenBy":{"field":"model"}}`)
	in, out := 0.0, 0.0
	for _, fr := range r.Frames {
		switch fr.Fields[1].Name {
		case "inputTokens":
			in += seriesSum(t, fr)
		case "outputTokens":
			out += seriesSum(t, fr)
		}
	}
	if in != sent.inputTokens || out != sent.outputTokens {
		t.Errorf("tokens %v/%v, want %v/%v", in, out, sent.inputTokens, sent.outputTokens)
	}
}

func TestStats(t *testing.T) {
	f, r := cassetteRun(t, "stats_all", `{"queryType":"stats"}`, time.Minute)
	wantBodies(t, f, "POST", "/v1/traces/stats", `{"bars":48,"query":{"filter":{"from":1796887000000,"to":1796898000000}}}`)
	fr := r.Frames[0]
	get := func(n string) float64 { return *field(t, fr, n).At(0).(*float64) }
	if get("traces") != float64(sent.traces) || get("failed") != float64(sent.failed) || !near(get("cost"), sent.cost) ||
		get("inputTokens") != sent.inputTokens || get("outputTokens") != sent.outputTokens {
		t.Errorf("stats: traces %v failed %v cost %v tokens %v/%v", get("traces"), get("failed"), get("cost"), get("inputTokens"), get("outputTokens"))
	}
	if !near(get("errorRate"), float64(sent.failed)/float64(sent.traces)) {
		t.Errorf("rate %v", get("errorRate"))
	}
	tokens := sent.inputTokens + sent.outputTokens
	if get("totalTokens") != tokens || !near(get("costPerTrace"), sent.cost/float64(sent.traces)) ||
		!near(get("costPer1kTokens"), sent.cost/tokens*1000) || !near(get("tracesPerMinute"), float64(sent.traces)/(float64(rangeTo-rangeFrom)/60000)) {
		t.Errorf("tokens %v, cost per trace %v, per 1k tokens %v, traces per minute %v", get("totalTokens"), get("costPerTrace"), get("costPer1kTokens"), get("tracesPerMinute"))
	}
	if len(r.Frames) != 2 || r.Frames[1].Rows() == 0 {
		t.Fatalf("the bars frame is missing")
	}
	// The tiles sum the bars (lit tiles): from a real magpie-server they add up to what was sent.
	sum := func(n string) float64 {
		s := 0.0
		for i, fl := 0, field(t, r.Frames[1], n); i < fl.Len(); i++ {
			s += fl.At(i).(float64)
		}
		return s
	}
	if sum("traces") != float64(sent.traces) || sum("failed") != float64(sent.failed) || sum("tokens") != tokens || !near(sum("cost"), sent.cost) {
		t.Errorf("bars: traces %v failed %v tokens %v cost %v", sum("traces"), sum("failed"), sum("tokens"), sum("cost"))
	}
}

func TestStatsFilter(t *testing.T) {
	f, r := cassetteRun(t, "stats_service", `{"queryType":"stats","service":"search-api"}`, time.Minute)
	wantBodies(t, f, "POST", "/v1/traces/stats", `{"bars":48,"query":{"filter":{"and":[{"service":"search-api"}],"from":1796887000000,"to":1796898000000}}}`)
	if v := *field(t, r.Frames[0], "traces").At(0).(*float64); v != 12 {
		t.Errorf("traces of search-api: %v, want 12", v)
	}
}

func TestValues(t *testing.T) {
	f, r := cassetteRun(t, "values_model", `{"queryType":"values","field":"model"}`, time.Minute)
	wantBodies(t, f, "POST", "/v1/aggregate", `{"filter":{"from":1796887000000,"to":1796898000000},"groupBy":{"field":"model"},"limit":1000,"sort":{"by":"count","order":"desc"}}`)
	fr := r.Frames[0]
	if fr.Rows() != 3 || field(t, fr, "text").Len() != 3 || field(t, fr, "value").Len() != 3 {
		t.Fatalf("values: %d rows", fr.Rows())
	}
	f2, r2 := cassetteRun(t, "values_attribute", `{"queryType":"values","attribute":"user.plan"}`, time.Minute)
	wantBodies(t, f2, "POST", "/v1/aggregate", `{"filter":{"from":1796887000000,"to":1796898000000},"groupBy":{"attribute":"user.plan"},"limit":1000,"sort":{"by":"count","order":"desc"}}`)
	if got := []any{field(t, r2.Frames[0], "text").At(0), field(t, r2.Frames[0], "text").At(1)}; got[0] != "pro" || got[1] != "free" || r2.Frames[0].Rows() != 2 {
		t.Errorf("plans: %v (%d rows; spans with no plan are left out)", got, r2.Frames[0].Rows())
	}
}

func TestValuesOfServiceAreRefused(t *testing.T) {
	d := newDS(t, "http://127.0.0.1:1", "", "")
	r := run(t, d, `{"queryType":"values","field":"service"}`, time.Minute)
	if r.Error == nil || !strings.Contains(r.Error.Error(), "cannot list the values of service") {
		t.Fatalf("error: %v", r.Error)
	}
}
