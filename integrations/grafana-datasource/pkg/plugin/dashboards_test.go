package plugin

// Tests of what the three dashboards of the plugin read (src/dashboards): the numbers of the stats query, the
// stats per root name (the agent), the most expensive traces, the failed step of a failed trace, and a metric as a
// table. A fake server answers each route from a function of the request body.

import (
	"bytes"
	"context"
	"encoding/json"
	"fmt"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"reflect"
	"regexp"
	"sort"
	"strings"
	"sync"
	"testing"
	"time"

	"github.com/grafana/grafana-plugin-sdk-go/backend"
	"github.com/grafana/grafana-plugin-sdk-go/data"
)

// fakeAPI answers POST <route> with route(body). /v1/export answers a list of objects as JSON lines.
type fakeAPI struct {
	mu     sync.Mutex
	bodies map[string][]map[string]any
}

func newFakeAPI(t *testing.T, routes map[string]func(b map[string]any) any) (*fakeAPI, *httptest.Server) {
	t.Helper()
	f := &fakeAPI{bodies: map[string][]map[string]any{}}
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		var b map[string]any
		dec := json.NewDecoder(r.Body)
		dec.UseNumber()
		_ = dec.Decode(&b)
		f.mu.Lock()
		f.bodies[r.URL.Path] = append(f.bodies[r.URL.Path], b)
		f.mu.Unlock()
		route, ok := routes[r.URL.Path]
		if !ok {
			t.Errorf("no answer for %s %s", r.Method, r.URL.Path)
			w.WriteHeader(404)
			return
		}
		ans := route(b)
		if r.URL.Path == "/v1/export" {
			w.Header().Set("Content-Type", "application/x-ndjson")
			for _, l := range ans.([]map[string]any) {
				line, _ := json.Marshal(l)
				_, _ = w.Write(append(line, '\n'))
			}
			return
		}
		w.Header().Set("Content-Type", "application/json")
		_ = json.NewEncoder(w).Encode(ans)
	}))
	t.Cleanup(srv.Close)
	return f, srv
}

func (f *fakeAPI) sent(path string) []string {
	f.mu.Lock()
	defer f.mu.Unlock()
	out := []string{}
	for _, b := range f.bodies[path] {
		j, _ := json.Marshal(b)
		out = append(out, canonical(j))
	}
	return out
}

// findKey: the first value of key anywhere in a JSON value.
func findKey(v any, key string) (any, bool) {
	switch x := v.(type) {
	case map[string]any:
		if got, ok := x[key]; ok {
			return got, true
		}
		for _, k := range sortedKeys(x) {
			if got, ok := findKey(x[k], key); ok {
				return got, true
			}
		}
	case []any:
		for _, e := range x {
			if got, ok := findKey(e, key); ok {
				return got, true
			}
		}
	}
	return nil, false
}

func sortedKeys(m map[string]any) []string {
	ks := make([]string, 0, len(m))
	for k := range m {
		ks = append(ks, k)
	}
	sort.Strings(ks)
	return ks
}

func jnum(v any) int64 {
	n, _ := v.(json.Number).Int64()
	return n
}

// T0: the start of the range of these tests; a range of 20 minutes.
const t0 = int64(1796880000000)

func askRange(t *testing.T, d *Datasource, q string, from, to int64) backend.DataResponse {
	t.Helper()
	var head struct {
		QueryType string `json:"queryType"`
	}
	_ = json.Unmarshal([]byte(q), &head)
	res, err := d.QueryData(context.Background(), &backend.QueryDataRequest{Queries: []backend.DataQuery{{
		RefID: "A", QueryType: head.QueryType, JSON: json.RawMessage(q), Interval: time.Minute, MaxDataPoints: 1000,
		TimeRange: backend.TimeRange{From: time.UnixMilli(from), To: time.UnixMilli(to - 1)},
	}}})
	if err != nil {
		t.Fatal(err)
	}
	return res.Responses["A"]
}

// value of the field with this display name (or name) in the frame: its value in row i.
func fieldAt(t *testing.T, f *data.Frame, name string, i int) any {
	t.Helper()
	for _, fl := range f.Fields {
		if fl.Name == name || (fl.Config != nil && fl.Config.DisplayNameFromDS == name) {
			v := fl.At(i)
			if p, ok := v.(*float64); ok {
				if p == nil {
					return nil
				}
				return *p
			}
			return v
		}
	}
	var names []string
	for _, fl := range f.Fields {
		names = append(names, fl.Name)
	}
	t.Fatalf("frame %q has no field %q: %v", f.Name, name, names)
	return nil
}

func near6(a any, b float64) bool {
	x, ok := a.(float64)
	return ok && x-b < 1e-9 && b-x < 1e-9
}

func stats(count, failed, in, out, costNanos uint64, buckets ...[2]uint64) map[string]any {
	bs := []map[string]any{}
	for i, b := range buckets {
		bs = append(bs, map[string]any{"at": t0 + int64(i)*600_000, "count": b[0], "failed": b[1]})
	}
	return map[string]any{"count": count, "scanned": count, "complete": true, "failed": failed, "ended": count,
		"durationP50Ms": 900, "durationP95Ms": 4000, "inputTokens": in, "outputTokens": out, "costNanos": costNanos,
		"bucketMs": 600_000, "buckets": bs}
}

// The stats query gives the numbers the dashboards show beside the API's own: tokens, cost per trace, cost per 1k
// tokens, traces per minute of the range, and the error rate of each bar (none for a bar with no trace).
func TestStatsDerivedNumbers(t *testing.T) {
	_, srv := newFakeAPI(t, map[string]func(map[string]any) any{
		"/v1/traces/stats": func(map[string]any) any {
			return stats(40, 3, 30000, 10000, 2_000_000_000, [2]uint64{4, 1}, [2]uint64{0, 0})
		},
	})
	d := newDS(t, srv.URL, "mgp_test", "")
	r := askRange(t, d, `{"queryType":"stats"}`, t0, t0+20*60_000)
	if r.Error != nil {
		t.Fatal(r.Error)
	}
	one, bars := r.Frames[0], r.Frames[1]
	for name, want := range map[string]float64{"Tokens": 40000, "Cost per trace": 0.05, "Cost per 1k tokens": 0.05, "Traces per minute": 2} {
		if got := fieldAt(t, one, name, 0); !near6(got, want) {
			t.Errorf("%s: %v, want %v", name, got, want)
		}
	}
	if got := []any{fieldAt(t, bars, "Error rate per bar", 0), fieldAt(t, bars, "Error rate per bar", 1)}; !near6(got[0], 0.25) || got[1] != nil {
		t.Errorf("error rate per bar: %v, want [0.25 <nil>]", got)
	}
}

// compareTo: the same stats over the range moved back (1d: the same hours of the day before), and the change of the
// cost. No change when the earlier range cost nothing; a duration Grafana does not know is an error.
func TestStatsCompareTo(t *testing.T) {
	earlier := uint64(1_600_000_000)
	f, srv := newFakeAPI(t, map[string]func(map[string]any) any{
		"/v1/traces/stats": func(b map[string]any) any {
			from, _ := findKey(b, "from")
			if jnum(from) < t0 {
				return stats(30, 0, 1, 1, earlier)
			}
			return stats(40, 3, 30000, 10000, 2_000_000_000)
		},
	})
	d := newDS(t, srv.URL, "mgp_test", "")
	r := askRange(t, d, `{"queryType":"stats","compareTo":"1d"}`, t0, t0+20*60_000)
	if r.Error != nil {
		t.Fatal(r.Error)
	}
	if got := fieldAt(t, r.Frames[0], "Cost of the earlier range", 0); !near6(got, 1.6) {
		t.Errorf("cost of the earlier range: %v, want 1.6", got)
	}
	if got := fieldAt(t, r.Frames[0], "Cost change", 0); !near6(got, 0.25) {
		t.Errorf("cost change: %v, want 0.25", got)
	}
	bodies := f.sent("/v1/traces/stats")
	day := int64(86_400_000)
	want := fmt.Sprintf(`{"bars":48,"query":{"filter":{"from":%d,"to":%d}}}`, t0-day, t0+20*60_000-day)
	if len(bodies) != 2 || !contains(bodies, want) {
		t.Errorf("stats bodies: %v, want one of them %s", bodies, want)
	}

	earlier = 0
	r = askRange(t, d, `{"queryType":"stats","compareTo":"1d"}`, t0, t0+20*60_000)
	if got := fieldAt(t, r.Frames[0], "Cost change", 0); r.Error != nil || got != nil {
		t.Errorf("no change from an earlier range that cost nothing: %v %v", got, r.Error)
	}
	if r = askRange(t, d, `{"queryType":"stats","compareTo":"yesterday"}`, t0, t0+20*60_000); r.Error == nil {
		t.Errorf("compareTo yesterday: want an error")
	}
}

func contains(l []string, s string) bool {
	for _, x := range l {
		if x == s {
			return true
		}
	}
	return false
}

// splitBy name on the stats query: one row per root span name (the agent of a run), with the trace numbers of that
// name under the whole filter of the query, the most expensive first, and its share of the cost of the range. The
// names come from the root spans of the range (service, environment and name only: a root span has no model). A
// name with no matching trace goes; more names than the limit gives a notice.
func TestStatsByName(t *testing.T) {
	per := map[string]map[string]any{
		"invoke_agent a": stats(5, 1, 100, 50, 1_000_000_000),
		"invoke_agent b": stats(3, 0, 10, 5, 3_000_000_000),
		"invoke_agent c": stats(0, 0, 0, 0, 0),
	}
	f, srv := newFakeAPI(t, map[string]func(map[string]any) any{
		"/v1/aggregate": func(b map[string]any) any {
			rows := []map[string]any{{"key": "invoke_agent a", "count": 5}, {"key": "invoke_agent b", "count": 3}, {"key": "invoke_agent c", "count": 1}}
			if n := int(jnum(b["limit"])); n < len(rows) {
				rows = rows[:n]
			}
			return map[string]any{"rows": rows}
		},
		"/v1/traces/stats": func(b map[string]any) any {
			if name, ok := findKey(b, "name"); ok {
				return per[name.(string)]
			}
			return stats(8, 1, 110, 55, 4_000_000_000)
		},
	})
	d := newDS(t, srv.URL, "mgp_test", "")
	r := askRange(t, d, `{"queryType":"stats","splitBy":"name","model":"m1","service":"s1"}`, t0, t0+20*60_000)
	if r.Error != nil {
		t.Fatal(r.Error)
	}
	if len(r.Frames) != 1 || r.Frames[0].Rows() != 2 {
		t.Fatalf("one table of 2 names (c has no matching trace): %v", r.Frames)
	}
	tb := r.Frames[0]
	type row struct {
		name                          string
		traces, cost, perTrace, share float64
		in, out                       float64
	}
	var got []row
	for i := 0; i < tb.Rows(); i++ {
		got = append(got, row{fieldAt(t, tb, "name", i).(string), fieldAt(t, tb, "Traces", i).(float64), fieldAt(t, tb, "Cost", i).(float64),
			fieldAt(t, tb, "Cost per trace", i).(float64), fieldAt(t, tb, "Share of cost", i).(float64),
			fieldAt(t, tb, "Input tokens", i).(float64), fieldAt(t, tb, "Output tokens", i).(float64)})
	}
	want := []row{{"invoke_agent b", 3, 3, 1, 0.75, 10, 5}, {"invoke_agent a", 5, 1, 0.2, 0.25, 100, 50}}
	if !reflect.DeepEqual(got, want) {
		t.Errorf("rows:\n got %v\nwant %v", got, want)
	}
	agg := f.sent("/v1/aggregate")
	wantAgg := fmt.Sprintf(`{"filter":{"and":[{"rootOnly":true,"service":"s1"}],"from":%d,"to":%d},"groupBy":{"field":"name"},"limit":11,"sort":{"by":"count","order":"desc"}}`, t0, t0+20*60_000)
	if len(agg) != 1 || agg[0] != wantAgg {
		t.Errorf("names body:\n got %v\nwant %s", agg, wantAgg)
	}
	if st := f.sent("/v1/traces/stats"); !contains(st, fmt.Sprintf(`{"bars":2,"query":{"filter":{"and":[{"anySpan":[{"model":"m1"}],"name":"invoke_agent b","service":"s1"}],"from":%d,"to":%d}}}`, t0, t0+20*60_000)) {
		t.Errorf("stats of one name: %v", st)
	}

	r = askRange(t, d, `{"queryType":"stats","splitBy":"name","splitLimit":1}`, t0, t0+20*60_000)
	if r.Error != nil || r.Frames[0].Rows() != 1 || fieldAt(t, r.Frames[0], "name", 0) != "invoke_agent a" ||
		r.Frames[0].Meta == nil || len(r.Frames[0].Meta.Notices) == 0 {
		t.Errorf("limit 1: the name with the most runs, and a notice that there are more: %v %v", r.Frames, r.Error)
	}
	if r = askRange(t, d, `{"queryType":"stats","splitBy":"model"}`, t0, t0+20*60_000); r.Error == nil {
		t.Errorf("stats split by model: want an error (a trace has many models)")
	}
}

// fakeTraces: n traces, one a second from t0, with the cost cost(i); POST /v1/traces/find as magpie-server answers
// it: the count of all matches, the newest `limit` of them; a costNanos minimum anywhere in the filter holds.
func fakeTraces(n int, cost func(i int) uint64) func(b map[string]any) any {
	return func(b map[string]any) any {
		min := uint64(0)
		if c, ok := findKey(b["filter"], "costNanos"); ok {
			min = uint64(jnum(c.(map[string]any)["min"]))
		}
		var match []map[string]any
		for i := n - 1; i >= 0; i-- {
			if cost(i) >= min {
				match = append(match, map[string]any{"traceId": fmt.Sprintf("t%05d", i), "rootSpanId": "r", "startedAt": t0 + int64(i)*1000,
					"spanCount": 3, "errorCount": 0, "inputTokens": 1, "outputTokens": 1, "costNanos": cost(i)})
			}
		}
		count := len(match)
		if l := int(jnum(b["limit"])); l < len(match) {
			match = match[:l]
		}
		return map[string]any{"count": count, "traces": match, "nextCursor": nil}
	}
}

func noDetails() map[string]func(map[string]any) any {
	return map[string]func(map[string]any) any{
		"/v1/export":    func(map[string]any) any { return []map[string]any{} },
		"/v1/aggregate": func(map[string]any) any { return map[string]any{"rows": []any{}} },
	}
}

func costs(t *testing.T, f *data.Frame) []float64 {
	t.Helper()
	out := []float64{}
	for i := 0; i < f.Rows(); i++ {
		out = append(out, fieldAt(t, f, "cost", i).(float64))
	}
	return out
}

// sort "cost": the most expensive traces of the range, exactly, also when more than 1000 match (the API sorts by
// time only): the plugin finds a cost that at least `limit` and at most 1000 traces reach, by counting, then sorts
// those. More than 1000 traces of one cost (a tie): the traces that cost more come first, then the newest traces
// at the tie cost fill the table, with a notice that gives both counts.
func TestTracesMostExpensive(t *testing.T) {
	for _, c := range []struct {
		name     string
		n        int
		cost     func(int) uint64
		want     []float64
		maxCalls int
		notice   bool
		says     string // a part of the notice
	}{
		{"few traces: one read", 30, func(i int) uint64 { return uint64((i*7)%30+1) * 1000 }, []float64{30e-6, 29e-6, 28e-6, 27e-6, 26e-6}, 1, false, ""},
		{"2500 traces", 2500, func(i int) uint64 { return uint64((i*7919)%2500+1) * 1000 }, []float64{2500e-6, 2499e-6, 2498e-6, 2497e-6, 2496e-6}, 70, false, ""},
		{"1500 traces of one cost", 1500, func(int) uint64 { return 5000 }, []float64{5e-6, 5e-6, 5e-6, 5e-6, 5e-6}, 70, true, "1500 traces cost exactly $0.000005 and 0 cost more"},
		// Fewer than `limit` traces above a cost that more than 1000 traces have: those first, then the newest at that
		// cost. The three expensive traces are the oldest: the newest 1000 do not hold them.
		{"3000 traces, the 3 oldest cost $1, the others $0", 3000, func(i int) uint64 { return map[bool]uint64{true: 1e9}[i < 3] },
			[]float64{1, 1, 1, 0, 0}, 70, true, "2997 traces cost exactly $0 and 3 cost more"},
		{"3000 traces, the 3 oldest cost $1, the others one same cost", 3000, func(i int) uint64 {
			return map[bool]uint64{true: 1e9, false: 5000}[i < 3]
		}, []float64{1, 1, 1, 5e-6, 5e-6}, 70, true, "2997 traces cost exactly $0.000005 and 3 cost more"},
	} {
		t.Run(c.name, func(t *testing.T) {
			routes := noDetails()
			routes["/v1/traces/find"] = fakeTraces(c.n, c.cost)
			f, srv := newFakeAPI(t, routes)
			d := newDS(t, srv.URL, "mgp_test", "")
			r := askRange(t, d, `{"queryType":"traces","sort":"cost","limit":5}`, t0, t0+3_600_000)
			if r.Error != nil {
				t.Fatal(r.Error)
			}
			if got := costs(t, r.Frames[0]); !reflect.DeepEqual(got, c.want) {
				t.Errorf("costs %v, want %v", got, c.want)
			}
			if calls := len(f.sent("/v1/traces/find")); calls > c.maxCalls {
				t.Errorf("%d calls of /v1/traces/find, at most %d", calls, c.maxCalls)
			}
			hasNotice := r.Frames[0].Meta != nil && len(r.Frames[0].Meta.Notices) > 0
			if hasNotice != c.notice {
				t.Errorf("notice %v, want %v", hasNotice, c.notice)
			}
			if hasNotice && !strings.Contains(r.Frames[0].Meta.Notices[0].Text, c.says) {
				t.Errorf("notice %q, want a part %q", r.Frames[0].Meta.Notices[0].Text, c.says)
			}
		})
	}
}

// The traces table says, for a failed trace, which step failed and its error: the failed span where the failure
// started (a failed span with no failed child; the earliest of them), its name and its error text on one line.
func TestTracesFailedStepAndError(t *testing.T) {
	trace := func(id string, errs int) map[string]any {
		return map[string]any{"traceId": id, "rootSpanId": "r" + id, "startedAt": t0 + 1000, "spanCount": 3, "errorCount": errs,
			"inputTokens": 1, "outputTokens": 1, "costNanos": 1}
	}
	span := func(tr, id, parent, name string, start int64, status string, errText any) map[string]any {
		s := map[string]any{"traceId": tr, "spanId": id, "name": name, "kind": "tool_call", "startedAt": t0 + start, "endedAt": t0 + start + 10,
			"status": status, "error": errText, "input": "in", "output": "out"}
		if parent != "" {
			s["parentSpanId"] = parent
		}
		return s
	}
	routes := map[string]func(map[string]any) any{
		"/v1/traces/find": func(map[string]any) any {
			return map[string]any{"count": 3, "traces": []any{trace("T1", 3), trace("T2", 0), trace("T3", 1)}}
		},
		"/v1/aggregate": func(map[string]any) any { return map[string]any{"rows": []any{}} },
		"/v1/export": func(b map[string]any) any {
			if _, ok := findKey(b, "hasError"); ok {
				return []map[string]any{
					span("T1", "rT1", "", "invoke_agent a", 0, "error", "the run failed"),
					span("T1", "s2", "rT1", "execute_tool web_fetch", 300, "error", "TLS handshake failed"),
					span("T1", "s1", "rT1", "execute_tool issue_refund", 200, "error", "payments API 503:\n  upstream timeout"),
					span("T3", "s3", "rT3", "chat m1", 100, "error", nil),
				}
			}
			return []map[string]any{span("T1", "rT1", "", "invoke_agent a", 0, "error", "x"), span("T2", "rT2", "", "invoke_agent b", 0, "ok", nil)}
		},
	}
	f, srv := newFakeAPI(t, routes)
	d := newDS(t, srv.URL, "mgp_test", "")
	r := askRange(t, d, `{"queryType":"traces"}`, t0, t0+3_600_000)
	if r.Error != nil {
		t.Fatal(r.Error)
	}
	tb := r.Frames[0]
	var got [][2]any
	for i := 0; i < tb.Rows(); i++ {
		got = append(got, [2]any{fieldAt(t, tb, "Failed step", i), fieldAt(t, tb, "Error", i)})
	}
	want := [][2]any{{"execute_tool issue_refund", "payments API 503: upstream timeout"}, {"", ""}, {"chat m1", ""}}
	if !reflect.DeepEqual(got, want) {
		t.Errorf("failed step and error:\n got %v\nwant %v", got, want)
	}
	var failedBody string
	for _, b := range f.sent("/v1/export") {
		if strings.Contains(b, "hasError") {
			failedBody = b
		}
	}
	if failedBody != `{"filter":{"hasError":true,"or":[{"traceId":"T1"},{"traceId":"T3"}]}}` {
		t.Errorf("export of the failed spans: %s", failedBody)
	}
}

// format "table": the metric over the whole range, one row per value of the split (count of spans and the metric),
// in the order of the API (the largest first). stepsOnly: spans that are not a root span.
func TestMetricsTable(t *testing.T) {
	f, srv := newFakeAPI(t, map[string]func(map[string]any) any{
		"/v1/aggregate": func(b map[string]any) any {
			if b["groupBy"] == "all" {
				return map[string]any{"rows": []any{map[string]any{"key": nil, "count": 12, "sums": []any{4}}}}
			}
			return map[string]any{"rows": []any{
				map[string]any{"key": "execute_tool a", "count": 10, "percentiles": []any{3000}},
				map[string]any{"key": "chat m1", "count": 20, "percentiles": []any{1200}},
			}}
		},
	})
	d := newDS(t, srv.URL, "mgp_test", "")
	r := askRange(t, d, `{"queryType":"metrics","metric":"duration","splitBy":"name","format":"table","stepsOnly":true}`, t0, t0+3_600_000)
	if r.Error != nil {
		t.Fatal(r.Error)
	}
	if len(r.Frames) != 1 || r.Frames[0].Rows() != 2 {
		t.Fatalf("one table of 2 rows: %v", r.Frames)
	}
	tb := r.Frames[0]
	got := [][3]any{}
	for i := 0; i < 2; i++ {
		got = append(got, [3]any{fieldAt(t, tb, "name", i), fieldAt(t, tb, "Spans", i), fieldAt(t, tb, "p95 duration", i)})
	}
	if want := [][3]any{{"execute_tool a", 10.0, 3000.0}, {"chat m1", 20.0, 1200.0}}; !reflect.DeepEqual(got, want) {
		t.Errorf("rows %v, want %v", got, want)
	}
	if tb.Meta == nil || tb.Meta.PreferredVisualization != data.VisTypeTable {
		t.Errorf("a table frame: %v", tb.Meta)
	}
	r = askRange(t, d, `{"queryType":"metrics","metric":"errors","format":"table"}`, t0, t0+3_600_000)
	if r.Error != nil || r.Frames[0].Rows() != 1 || !near6(fieldAt(t, r.Frames[0], "failed spans", 0), 4) {
		t.Errorf("no split: one row of the whole range: %v %v", r.Frames, r.Error)
	}
	bodies := f.sent("/v1/aggregate")
	want := fmt.Sprintf(`{"filter":{"and":[{"not":{"rootOnly":true}}],"from":%d,"to":%d},"groupBy":{"field":"name"},"limit":10,"percentiles":[{"approx":false,"of":"durationMs","p":95}],"sort":{"by":{"percentile":0},"order":"desc"}}`, t0, t0+3_600_000)
	if len(bodies) != 2 || bodies[0] != want {
		t.Errorf("body:\n got %v\nwant %s", bodies, want)
	}
}

// stepsOnly is a span condition: the spans that have a parent. With rootOnly, or on traces, it is an error.
func TestStepsOnly(t *testing.T) {
	q := Query{StepsOnly: true}
	f, err := q.SpanFilter()
	j, _ := json.Marshal(f)
	if err != nil || !bytes.Equal(j, []byte(`{"not":{"rootOnly":true}}`)) {
		t.Errorf("span filter %s %v", j, err)
	}
	q.RootOnly = true
	if _, err := q.SpanFilter(); err == nil {
		t.Errorf("root spans only and steps only: want an error")
	}
	if _, err := (&Query{StepsOnly: true}).TraceFilter(); err == nil {
		t.Errorf("steps only on traces: want an error")
	}
}

// The tiles with a line (D502, D504): Grafana draws a stat panel's line from the field whose reduce is its number
// (fieldDisplay.ts: `y: field`), so such a tile sums a field of bars. The bars of traces, failed traces, tokens and
// cost add up to the numbers of the stats row. A magpie-server with no tokens and cost per bar (0.1.0) gets them as
// one value for the whole range: the same number, no line (Grafana draws a line only for more than one value), and a
// notice.
func TestStatsBarsAddUp(t *testing.T) {
	bucket := func(i int, count, failed, in, out, cost uint64) map[string]any {
		return map[string]any{"at": t0 + int64(i)*600_000, "count": count, "failed": failed, "inputTokens": in, "outputTokens": out, "costNanos": cost}
	}
	perBar := stats(7, 3, 600, 160, 3_000_000_123)
	perBar["buckets"] = []any{bucket(0, 4, 1, 400, 100, 1_000_000_001), bucket(1, 0, 0, 0, 0, 0), bucket(2, 3, 2, 200, 60, 2_000_000_122)}
	old := stats(7, 3, 600, 160, 3_000_000_123, [2]uint64{4, 1}, [2]uint64{0, 0}, [2]uint64{3, 2})
	for _, c := range []struct {
		name   string
		answer map[string]any
		perBar bool
	}{{"tokens and cost per bar", perBar, true}, {"0.1.0: no tokens and cost per bar", old, false}} {
		t.Run(c.name, func(t *testing.T) {
			_, srv := newFakeAPI(t, map[string]func(map[string]any) any{"/v1/traces/stats": func(map[string]any) any { return c.answer }})
			d := newDS(t, srv.URL, "mgp_test", "")
			r := askRange(t, d, `{"queryType":"stats"}`, t0, t0+30*60_000)
			if r.Error != nil {
				t.Fatal(r.Error)
			}
			// The frame (after the stats row) that has the field: the sum of its values, how many, and if it has time.
			bars := func(name string) (sum float64, n int, timed bool) {
				for _, f := range r.Frames[1:] {
					for _, fl := range f.Fields {
						if fl.Config == nil || fl.Config.DisplayNameFromDS != name {
							continue
						}
						for i := 0; i < fl.Len(); i++ {
							if v, ok := fl.ConcreteAt(i); ok {
								sum += v.(float64)
							}
						}
						for _, g := range f.Fields {
							timed = timed || g.Type() == data.FieldTypeTime
						}
						return sum, fl.Len(), timed
					}
				}
				t.Fatalf("no frame has the field %q", name)
				return
			}
			for line, total := range map[string]string{"Traces per bar": "Traces", "Failed traces per bar": "Failed traces", "Tokens per bar": "Tokens", "Cost per bar": "Cost"} {
				sum, n, timed := bars(line)
				want := fieldAt(t, r.Frames[0], total, 0).(float64)
				if d := sum - want; d > 1e-12*want || -d > 1e-12*want {
					t.Errorf("%s adds up to %v, %s is %v", line, sum, total, want)
				}
				every := c.perBar || line == "Traces per bar" || line == "Failed traces per bar"
				if every && (n != 3 || !timed) {
					t.Errorf("%s: %d values (timed %v), want the 3 bars", line, n, timed)
				}
				if !every && (n != 1 || timed) {
					t.Errorf("%s: %d values (timed %v), want one value for the whole range, with no time", line, n, timed)
				}
			}
			noticed := false
			for _, f := range r.Frames {
				if f.Meta != nil {
					for _, n := range f.Meta.Notices {
						noticed = noticed || strings.Contains(n.Text, "per bar")
					}
				}
			}
			if noticed == c.perBar {
				t.Errorf("a notice about the bars: %v, want %v", noticed, !c.perBar)
			}
		})
	}
}

// The rules of the number tiles of the three dashboards (lit number + line, D501 to D505): the tile stays dark (no colour
// mode background), and a tile has a line only when its number is the sum of a field of bars that adds up to it
// exactly (TestStatsBarsAddUp); every other number (a rate, a percentile, a ratio) has no line, since Grafana draws
// the line from the field it reduces. A total that has such bars uses them.
func TestDashboardTiles(t *testing.T) {
	lines := map[string]string{"Traces": "Traces per bar", "Failed traces": "Failed traces per bar", "Tokens": "Tokens per bar", "Cost": "Cost per bar"}
	isLine := map[string]bool{}
	for _, l := range lines {
		isLine[l] = true
	}
	// The fields of real answers of the plugin: of a server with sums per bar, and of 0.1.0 (tokens and cost of the
	// whole range in a third frame).
	perBar, old := statsAnswers()
	answers := map[string][]string{"a server with sums per bar": statsNames(t, perBar), "0.1.0": statsNames(t, old)}
	files, _ := filepath.Glob("../../src/dashboards/*.json")
	if len(files) != 3 {
		t.Fatalf("dashboards: %v", files)
	}
	tiles, costTiles := 0, 0
	for _, file := range files {
		raw, err := os.ReadFile(file)
		if err != nil {
			t.Fatal(err)
		}
		var d struct {
			Panels []struct {
				Title         string `json:"title"`
				Type          string `json:"type"`
				Description   string `json:"description"`
				MaxDataPoints int    `json:"maxDataPoints"`
				GridPos       struct {
					Y int `json:"y"`
					H int `json:"h"`
				} `json:"gridPos"`
				FieldConfig struct {
					Defaults struct {
						FieldMinMax bool `json:"fieldMinMax"`
						Decimals    *int `json:"decimals"`
						tileColours
					} `json:"defaults"`
					Overrides []tileOverride `json:"overrides"`
				} `json:"fieldConfig"`
				Options struct {
					ColorMode     string `json:"colorMode"`
					GraphMode     string `json:"graphMode"`
					TextMode      string `json:"textMode"`
					JustifyMode   string `json:"justifyMode"`
					ReduceOptions struct {
						Calcs  []string `json:"calcs"`
						Fields string   `json:"fields"`
					} `json:"reduceOptions"`
				} `json:"options"`
			} `json:"panels"`
		}
		if err := json.Unmarshal(raw, &d); err != nil {
			t.Fatal(err)
		}
		rowH := map[int]int{}
		for _, p := range d.Panels {
			if p.Type != "stat" {
				continue
			}
			tiles++
			o := p.Options
			name := p.Title
			// A list of numbers with their names ("Unit cost, vs yesterday": a
			// regex of several fields) keeps its title. Every other stat panel is
			// a tile: no title, its name is the display name of its field.
			list := strings.Contains(o.ReduceOptions.Fields, "|")
			var shown string
			for which, names := range answers {
				got := tileFields(o.ReduceOptions.Fields, p.FieldConfig.Overrides, names)
				if !list && len(got) != 1 {
					t.Errorf("%s, %s: the fields %s match %v of %s, want exactly one", filepath.Base(file), o.ReduceOptions.Fields, o.ReduceOptions.Fields, got, which)
				}
				if which == "a server with sums per bar" && len(got) == 1 {
					shown, name = got[0].field, got[0].name
				}
			}
			where := fmt.Sprintf("%s, %q", filepath.Base(file), name)
			if list {
				if p.Title == "" || o.GraphMode != "none" {
					t.Errorf("%s: a list of numbers keeps its title and has no line", where)
				}
			} else {
				// Variant 2 (D507): the name and the number at the top left, the
				// line under them. A title in the value area turns off the centring
				// (BigValueLayout shouldJustifyCenter); the panel title is empty, so
				// Grafana shows the header (the description and the menu) on hover.
				// The name is a real word, never a blank to hide a title.
				if p.Title != "" {
					t.Errorf("%s: the panel title is %q, want none (the name is in the tile)", where, p.Title)
				}
				if strings.TrimSpace(name) != name || !strings.ContainsAny(strings.ToLower(name), "abcdefghijklmnopqrstuvwxyz") {
					t.Errorf("%s: the name of the tile is %q, want a visible word", where, name)
				}
				if o.TextMode != "value_and_name" || o.JustifyMode == "center" {
					t.Errorf("%s: textMode %q, justifyMode %q: want value_and_name, not centre (the name and the number at the top left)", where, o.TextMode, o.JustifyMode)
				}
				if p.Description == "" {
					t.Errorf("%s: no description: the (i) of the header on hover tells what the number is", where)
				}
				if h, ok := rowH[p.GridPos.Y]; ok && h != p.GridPos.H {
					t.Errorf("%s: %d rows high, the other tiles of its row %d", where, p.GridPos.H, h)
				}
				rowH[p.GridPos.Y] = p.GridPos.H
			}
			if o.ColorMode == "background" || o.ColorMode == "background_solid" {
				t.Errorf("%s: colorMode %s (the tile stays dark: only the number and its line take the colour)", where, o.ColorMode)
			}
			sum := reflect.DeepEqual(o.ReduceOptions.Calcs, []string{"sum"})
			if o.GraphMode != "none" && !(isLine[shown] && sum) {
				t.Errorf("%s: a line (graphMode %q) on %q %v: a line only on the sum of a field of bars", where, o.GraphMode, shown, o.ReduceOptions.Calcs)
			}
			// Grafana scales a line to one min and max over every number of the
			// query (StatPanel.tsx getValues, fieldOverrides.ts calculateRange)
			// unless fieldMinMax is on: then 3 runs per bar next to 8k tokens
			// is a flat line at the bottom.
			if o.GraphMode != "none" && !p.FieldConfig.Defaults.FieldMinMax {
				t.Errorf("%s: a line with no fieldMinMax: it is scaled to every number of the query and shows flat", where)
			}
			// A calm line: about 25 wide bars (Max data points, statsBars), not 48
			// thin spikes. The number does not change: the bars add up to it.
			if o.GraphMode != "none" && (p.MaxDataPoints < 20 || p.MaxDataPoints > 30) {
				t.Errorf("%s: a line of maxDataPoints %d bars, want 20 to 30", where, p.MaxDataPoints)
			}
			// A cost shows cents: a company spends dollars, and with no decimals
			// Grafana keeps about 3 digits ($45.67 shows $45.7, $999.99 $1000).
			// The price: Grafana 13 rounds the line's min and max to these 2
			// decimals (Sparkline getYRange, grafana#115030), so the line is flat
			// when the largest bar of the range is under $0.005 (the limit in the
			// README and the guide). Grafana 12.3 does not round.
			if shown == "Cost per bar" {
				if d := p.FieldConfig.Defaults.Decimals; d == nil || *d != 2 {
					t.Errorf("%s: the cost has decimals %v, want 2 (cents)", where, fmtDecimals(d))
				}
				costTiles++
			}
			// A missing value takes the first colour of the thresholds
			// (displayProcessor.ts: scaleFunc(-Infinity)) unless a special
			// null mapping gives one: "no runs" is not a change, it stays neutral.
			if c := p.FieldConfig.Defaults.noValueColour(); c != "text" {
				t.Errorf("%s: no value shows in %q, want text", where, c)
			}
			for _, ov := range p.FieldConfig.Overrides {
				c := p.FieldConfig.Defaults.tileColours
				for _, pr := range ov.Properties {
					var err error
					switch pr.ID {
					case "thresholds":
						err = json.Unmarshal(pr.Value, &c.Thresholds)
					case "mappings":
						err = json.Unmarshal(pr.Value, &c.Mappings)
					}
					if err != nil {
						t.Fatal(err)
					}
				}
				if got := c.noValueColour(); got != "text" {
					t.Errorf("%s, field %s: no value shows in %q, want text", where, ov.Matcher.Options, got)
				}
			}
			if isLine[shown] && !sum {
				t.Errorf("%s: %s reduced by %v: its number is the sum of the bars", where, shown, o.ReduceOptions.Calcs)
			}
			if l, ok := lines[shown]; ok {
				t.Errorf("%s: shows %s with no line: use the sum of %q", where, shown, l)
			}
		}
	}
	if costTiles != 2 {
		t.Errorf("%d cost tiles (Cost per bar), want 2: Overview Cost and Spend in range", costTiles)
	}
	if tiles != 12 {
		t.Errorf("%d number tiles, want 12 (6 Overview, 2 Cost, 4 On-call)", tiles)
	}
}

// tileOverride: a field override of a panel (only byName matchers are used on the tiles).
type tileOverride struct {
	Matcher struct {
		ID      string `json:"id"`
		Options string `json:"options"`
	} `json:"matcher"`
	Properties []struct {
		ID    string          `json:"id"`
		Value json.RawMessage `json:"value"`
	} `json:"properties"`
}

type tileField struct{ field, name string }

// tileFields: the fields a stat panel shows, as Grafana picks them: the overrides set a display name on the fields
// whose name (the plugin's) they match, in order (Grafana matches on the name from before the overrides: it caches
// it, fieldState.ts), then the panel's field regex (reduceOptions.fields) runs on the new names (fieldOverrides.ts
// clears the cache after the overrides).
func tileFields(fields string, overrides []tileOverride, names []string) []tileField {
	re := regexp.MustCompile(strings.TrimSuffix(strings.TrimPrefix(fields, "/"), "/"))
	var out []tileField
	for _, n := range names {
		shown := n
		for _, ov := range overrides {
			if ov.Matcher.ID != "byName" || ov.Matcher.Options != n {
				continue
			}
			for _, pr := range ov.Properties {
				if pr.ID == "displayName" {
					_ = json.Unmarshal(pr.Value, &shown)
				}
			}
		}
		if re.MatchString(shown) {
			out = append(out, tileField{n, shown})
		}
	}
	return out
}

// statsAnswers: a stats answer with sums per bar, and one of magpie-server 0.1.0 (count and failed per bar only).
func statsAnswers() (perBar, old map[string]any) {
	bucket := func(i int, count, failed, in, out, cost uint64) map[string]any {
		return map[string]any{"at": t0 + int64(i)*600_000, "count": count, "failed": failed, "inputTokens": in, "outputTokens": out, "costNanos": cost}
	}
	perBar = stats(7, 3, 600, 160, 3_000_000_123)
	perBar["buckets"] = []any{bucket(0, 4, 1, 400, 100, 1_000_000_001), bucket(1, 0, 0, 0, 0, 0), bucket(2, 3, 2, 200, 60, 2_000_000_122)}
	old = stats(7, 3, 600, 160, 3_000_000_123, [2]uint64{4, 1}, [2]uint64{0, 0}, [2]uint64{3, 2})
	return perBar, old
}

// statsNames: the names of the fields of a stats answer of the plugin, frame by frame (the display name it gives).
func statsNames(t *testing.T, answer map[string]any) []string {
	t.Helper()
	_, srv := newFakeAPI(t, map[string]func(map[string]any) any{"/v1/traces/stats": func(map[string]any) any { return answer }})
	d := newDS(t, srv.URL, "mgp_test", "")
	r := askRange(t, d, `{"queryType":"stats"}`, t0, t0+30*60_000)
	if r.Error != nil {
		t.Fatal(r.Error)
	}
	var names []string
	for _, f := range r.Frames {
		for _, fl := range f.Fields {
			n := fl.Name
			if fl.Config != nil && fl.Config.DisplayNameFromDS != "" {
				n = fl.Config.DisplayNameFromDS
			}
			names = append(names, n)
		}
	}
	return names
}

// tileColours is what gives a stat tile's value its colour when it has none.
type tileColours struct {
	Thresholds struct {
		Steps []struct {
			Color string `json:"color"`
		} `json:"steps"`
	} `json:"thresholds"`
	Mappings []struct {
		Type    string `json:"type"`
		Options struct {
			Match  string `json:"match"`
			Result struct {
				Color string `json:"color"`
			} `json:"result"`
		} `json:"options"`
	} `json:"mappings"`
}

func (c tileColours) noValueColour() string {
	for _, m := range c.Mappings {
		if m.Type == "special" && (m.Options.Match == "null" || m.Options.Match == "null+nan") && m.Options.Result.Color != "" {
			return m.Options.Result.Color
		}
	}
	if len(c.Thresholds.Steps) == 0 {
		return "text"
	}
	return c.Thresholds.Steps[0].Color
}

func fmtDecimals(d *int) string {
	if d == nil {
		return "none"
	}
	return fmt.Sprint(*d)
}

// The bars of a stats query: Grafana's Max data points of the panel when it is under 48 (a number tile asks for
// about 25 wide bars, a calmer line), else 48. Grafana sets it from the panel width when the panel has none, so
// other panels keep 48. A code-mode body with its own bars keeps them. The totals do not depend on it: every read
// trace is in one bar (the_bars_add_up_to_the_totals in crates/server/tests/stats.rs).
func TestStatsBarsFromMaxDataPoints(t *testing.T) {
	for _, c := range []struct {
		query string
		max   int64
		want  string
	}{
		{`{"queryType":"stats"}`, 1000, "48"},
		{`{"queryType":"stats"}`, 0, "48"},
		{`{"queryType":"stats"}`, 48, "48"},
		{`{"queryType":"stats"}`, 25, "25"},
		{`{"queryType":"stats"}`, 1, "2"},
		{`{"queryType":"stats","compareTo":"1d"}`, 25, "25"},
		{`{"queryType":"stats","editorMode":"code","rawBody":"{\"query\":{}}"}`, 25, "25"},
		{`{"queryType":"stats","editorMode":"code","rawBody":"{\"query\":{},\"bars\":10}"}`, 25, "10"},
	} {
		f, srv := newFakeAPI(t, map[string]func(map[string]any) any{"/v1/traces/stats": func(map[string]any) any { return stats(7, 3, 600, 160, 3_000_000_123) }})
		d := newDS(t, srv.URL, "mgp_test", "")
		res, err := d.QueryData(context.Background(), &backend.QueryDataRequest{Queries: []backend.DataQuery{{
			RefID: "A", QueryType: "stats", JSON: json.RawMessage(c.query), Interval: time.Minute, MaxDataPoints: c.max,
			TimeRange: backend.TimeRange{From: time.UnixMilli(t0), To: time.UnixMilli(t0 + 6*3_600_000)},
		}}})
		if err != nil {
			t.Fatal(err)
		}
		if r := res.Responses["A"]; r.Error != nil {
			t.Fatalf("%s: %v", c.query, r.Error)
		}
		f.mu.Lock()
		bodies := f.bodies["/v1/traces/stats"]
		f.mu.Unlock()
		if len(bodies) == 0 {
			t.Fatalf("%s: no stats call", c.query)
		}
		for _, b := range bodies {
			if got := fmt.Sprint(b["bars"]); got != c.want {
				t.Errorf("%s with Max data points %d: bars %s, want %s", c.query, c.max, got, c.want)
			}
		}
	}
}
