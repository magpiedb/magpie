package plugin

import (
	"encoding/json"
	"reflect"
	"testing"
	"time"

	"github.com/grafana/grafana-plugin-sdk-go/data"
)

func js(t *testing.T, v any) string {
	t.Helper()
	b, err := json.Marshal(v)
	if err != nil {
		t.Fatal(err)
	}
	return string(b)
}

func TestStrListTakesOneOrMany(t *testing.T) {
	var q Query
	if err := json.Unmarshal([]byte(`{"model":"a","service":["x"," y ",""],"kind":null,"name":""}`), &q); err != nil {
		t.Fatal(err)
	}
	if js(t, q.Model) != `["a"]` || js(t, q.Service) != `["x","y"]` || len(q.Kind) != 0 || len(q.Name) != 0 {
		t.Errorf("%v %v %v %v", q.Model, q.Service, q.Kind, q.Name)
	}
}

func TestSpanFilter(t *testing.T) {
	q := Query{Model: StrList{"a", "b"}, Service: StrList{"s"}, ErrorsOnly: true, Text: "refund policy", TextMode: "phrase",
		Attributes: []Attr{{"user.plan", "pro"}, {"retries", "3"}, {"flag", "true"}, {"code", `"42"`}}}
	f, err := q.SpanFilter()
	if err != nil {
		t.Fatal(err)
	}
	want := `{"and":[{"or":[{"model":"a"},{"model":"b"}]}],"attributes":{"code":"42","flag":true,"retries":3,"user.plan":"pro"},"hasError":true,"service":"s","text":{"phrase":"refund policy"}}`
	if got := js(t, f); got != want {
		t.Errorf("got  %s\nwant %s", got, want)
	}
	if _, err := (&Query{Text: "x", TextMode: "regex"}).SpanFilter(); err == nil {
		t.Error("an unknown text mode must be refused")
	}
	if _, err := (&Query{Attributes: []Attr{{"a", "1"}, {"a", "2"}}}).SpanFilter(); err == nil {
		t.Error("an attribute given twice must be refused")
	}
}

func TestTraceFilter(t *testing.T) {
	min := 1500.0
	cost := 0.25
	q := Query{Service: StrList{"s"}, Environment: StrList{"prod"}, Model: StrList{"m"}, Kind: StrList{"tool_call", "retrieval"},
		Text: "kettle", Name: StrList{"agent"}, ErrorsOnly: true, MinDurationMs: &min, MinCostUsd: &cost}
	f, err := q.TraceFilter()
	if err != nil {
		t.Fatal(err)
	}
	want := `{"anySpan":[{"model":"m"},{"or":[{"kind":"tool_call"},{"kind":"retrieval"}]},{"text":{"words":"kettle"}}],"costNanos":{"min":250000000},"durationMs":{"min":1500},"environment":"prod","hasError":true,"name":"agent","service":"s"}`
	if got := js(t, f); got != want {
		t.Errorf("got  %s\nwant %s", got, want)
	}
	if _, err := (&Query{RootOnly: true}).TraceFilter(); err == nil {
		t.Error("root only is a span condition")
	}
}

func TestUSDToNanos(t *testing.T) {
	for usd, want := range map[float64]uint64{0.00051: 510_000, 0.00102: 1_020_000, 0.001: 1_000_000, 1: 1_000_000_000, 0.000000001: 1, 0.0000000015: 2, 0.1: 100_000_000, 12.345678901: 12_345_678_901} {
		if got := usdToNanos(usd); got != want {
			t.Errorf("%v USD: %d, want %d", usd, got, want)
		}
	}
}

func TestWithTime(t *testing.T) {
	tr := TimeRange{From: 10, To: 20}
	if got := js(t, withTime(map[string]any{}, tr)); got != `{"from":10,"to":20}` {
		t.Error(got)
	}
	if got := js(t, withTime(nil, tr)); got != `{"from":10,"to":20}` {
		t.Error(got)
	}
	if got := js(t, withTime(map[string]any{"from": 5}, tr)); got != `{"and":[{"from":5}],"from":10,"to":20}` {
		t.Error(got)
	}
	// Grafana's "to" is the last ms of the range: a span that starts then is in it.
	if r := NewTimeRange(time.UnixMilli(1000), time.UnixMilli(1999)); r.From != 1000 || r.To != 2000 {
		t.Errorf("%+v", r)
	}
}

func TestBucket(t *testing.T) {
	day := TimeRange{From: 0, To: 86_400_000}
	if b := bucketFor(10*time.Millisecond, day); b != 86_400_000/maxBuckets+1 {
		t.Errorf("a day in at most %d buckets: %d", maxBuckets, b)
	}
	if b := bucketFor(time.Minute, day); b != 60_000 {
		t.Errorf("%d", b)
	}
	if b := bucketFor(0, TimeRange{From: 0, To: 60_000}); b != 1000 {
		t.Errorf("at least a second: %d", b)
	}
}

func TestSeriesFill(t *testing.T) {
	rows := []GroupRow{{Key: json.Number("3600000"), Count: 2}, {Key: json.Number("10800000"), Count: 5}}
	tr := TimeRange{From: 3_600_000, To: 4 * 3_600_000}
	fs := seriesFrames(rows, tr, 3_600_000, false, "", "spans", "short", true, func(r GroupRow) *float64 { return fptr(float64(r.Count)) })
	if len(fs) != 1 || fs[0].Rows() != 3 {
		t.Fatalf("%v", fs)
	}
	got := []float64{*fs[0].Fields[1].At(0).(*float64), *fs[0].Fields[1].At(1).(*float64), *fs[0].Fields[1].At(2).(*float64)}
	if got[0] != 2 || got[1] != 0 || got[2] != 5 {
		t.Errorf("a count fills an empty bucket with 0: %v", got)
	}
	fs = seriesFrames(rows, tr, 3_600_000, false, "", "p95", "ms", false, func(r GroupRow) *float64 { return fptr(float64(r.Count)) })
	if fs[0].Fields[1].At(1).(*float64) != nil {
		t.Error("a percentile leaves an empty bucket empty")
	}
	// No row at all: one empty series, so an alert rule sees 0 and not "no data".
	fs = seriesFrames(nil, tr, 3_600_000, false, "", "spans", "short", true, func(r GroupRow) *float64 { return fptr(float64(r.Count)) })
	if len(fs) != 1 || *fs[0].Fields[1].At(0).(*float64) != 0 {
		t.Errorf("%v", fs)
	}
}

// A split: the series of the spans with no value is dropped when it is 0 everywhere (the cost of spans with
// no model), and kept when it has a value (the count of those spans).
func TestSeriesNoneDroppedWhenZero(t *testing.T) {
	tr := TimeRange{From: 3_600_000, To: 3 * 3_600_000}
	rows := []GroupRow{
		{Key: json.Number("3600000"), Key2: "model-a", Count: 2, Sums: []json.Number{"7"}},
		{Key: json.Number("3600000"), Key2: nil, Count: 4, Sums: []json.Number{"0"}},
		{Key: json.Number("7200000"), Key2: nil, Count: 1, Sums: []json.Number{"0"}},
	}
	sum := func(r GroupRow) *float64 { f, _ := r.Sums[0].Float64(); return fptr(f) }
	names := func(fs data.Frames) []string {
		var n []string
		for _, f := range fs {
			n = append(n, f.Fields[1].Labels["model"])
		}
		return n
	}
	if got := names(seriesFrames(rows, tr, 3_600_000, true, "model", "cost", "currencyUSD", true, sum)); !reflect.DeepEqual(got, []string{"model-a"}) {
		t.Errorf("cost: the (none) series is 0 everywhere and must go: %v", got)
	}
	count := func(r GroupRow) *float64 { return fptr(float64(r.Count)) }
	if got := names(seriesFrames(rows, tr, 3_600_000, true, "model", "spans", "short", true, count)); !reflect.DeepEqual(got, []string{"model-a", "(none)"}) {
		t.Errorf("count: the (none) series has values and must stay: %v", got)
	}
}

func TestParseQuery(t *testing.T) {
	q, err := ParseQuery(json.RawMessage(`{"queryType":"metrics"}`), "")
	if err != nil || q.QueryType != TypeMetrics || q.EditorMode != ModeBuilder {
		t.Errorf("%+v %v", q, err)
	}
	q, _ = ParseQuery(json.RawMessage(`{"queryType":"metrics"}`), "trace")
	if q.QueryType != TypeTrace {
		t.Errorf("the queryType of the request wins: %s", q.QueryType)
	}
	if _, err := ParseQuery(json.RawMessage(`{"queryType":"logs"}`), ""); err == nil {
		t.Error("an unknown query type must be refused")
	}
	q, _ = ParseQuery(nil, "")
	if q.QueryType != TypeSearch {
		t.Error("the default is search")
	}
}

func TestCodeMode(t *testing.T) {
	if _, err := parseRaw(`[1]`); err == nil {
		t.Error("a body that is not an object")
	}
	if _, err := parseRaw(`{"a":1} {"b":2}`); err == nil {
		t.Error("two values")
	}
	m, err := parseRaw(`{"filter":{"costNanos":{"min":12345678901234567890}}}`)
	if err != nil || js(t, m) != `{"filter":{"costNanos":{"min":12345678901234567890}}}` {
		t.Errorf("big numbers stay exact: %s %v", js(t, m), err)
	}
	if _, err := statsBody(Query{EditorMode: ModeCode, RawBody: `{"q":"x"}`}, TimeRange{}); err == nil {
		t.Error("stats takes no search words")
	}
	b, err := statsBody(Query{EditorMode: ModeCode, RawBody: `{"query":{"filter":{"service":"s"}}}`}, TimeRange{From: 1, To: 2})
	if err != nil || js(t, b) != `{"bars":48,"query":{"filter":{"and":[{"service":"s"}],"from":1,"to":2}}}` {
		t.Errorf("%s %v", js(t, b), err)
	}
	route, body, err := CodeBody(Query{QueryType: TypeTraces, Sort: "slowest", Service: StrList{"s"}})
	if err != nil || route != "POST /v1/traces/find" || js(t, body) != `{"filter":{"service":"s"},"limit":50,"sort":"newest"}` {
		t.Errorf("%s %s %v", route, js(t, body), err)
	}
	_, body, _ = CodeBody(Query{QueryType: TypeSearch})
	if js(t, body) != `{"limit":100,"sort":"newest"}` {
		t.Errorf("a builder with no condition has no filter in code mode: %s", js(t, body))
	}
}

func TestSplitRefusesService(t *testing.T) {
	_, _, err := splitKey(Query{SplitBy: "service"})
	if err == nil {
		t.Error("magpie-server cannot group by service")
	}
}

// A percentile of 0 (the smallest value) is a percentile, not "no percentile": only a missing one means 95.
func TestPercentileZeroIsKept(t *testing.T) {
	tr := TimeRange{From: 0, To: 3_600_000}
	for _, c := range []struct {
		json string
		want float64
	}{{`{"queryType":"metrics","metric":"duration","percentile":0}`, 0}, {`{"queryType":"metrics","metric":"duration"}`, 95}} {
		q, err := ParseQuery(json.RawMessage(c.json), "")
		if err != nil {
			t.Fatal(err)
		}
		body, _, _, err := metricsBody(q, tr, 60_000, false)
		if err != nil {
			t.Fatal(err)
		}
		p := body["percentiles"].([]any)[0].(map[string]any)["p"]
		if p != c.want {
			t.Errorf("%s: p %v, want %v", c.json, p, c.want)
		}
	}
}

// Two or more multi-value filters at once (two variables with several values each): each list is its own `or`,
// and all of them stay (an `and` of the `or`s); none overwrites another.
func TestSeveralListFilters(t *testing.T) {
	var q Query
	if err := json.Unmarshal([]byte(`{"model":["a","b"],"service":["s1","s2"],"userId":["u1","u2"],"kind":"llm"}`), &q); err != nil {
		t.Fatal(err)
	}
	f, err := q.SpanFilter()
	if err != nil {
		t.Fatal(err)
	}
	want := `{"and":[{"or":[{"service":"s1"},{"service":"s2"}]},{"or":[{"model":"a"},{"model":"b"}]},{"or":[{"userId":"u1"},{"userId":"u2"}]}],"kind":"llm"}`
	if got := js(t, f); got != want {
		t.Errorf("span filter:\n got %s\nwant %s", got, want)
	}

	if err := json.Unmarshal([]byte(`{"service":["s1","s2"],"environment":["prod","dev"],"model":["a","b"],"kind":["x","y"]}`), &q); err != nil {
		t.Fatal(err)
	}
	q.UserID = nil
	tf, err := q.TraceFilter()
	if err != nil {
		t.Fatal(err)
	}
	want = `{"and":[{"or":[{"service":"s1"},{"service":"s2"}]},{"or":[{"environment":"prod"},{"environment":"dev"}]}],"anySpan":[{"or":[{"model":"a"},{"model":"b"}]},{"or":[{"kind":"x"},{"kind":"y"}]}]}`
	if got := js(t, tf); got != want {
		t.Errorf("trace filter:\n got %s\nwant %s", got, want)
	}
}
