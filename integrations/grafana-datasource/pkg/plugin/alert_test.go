package plugin

import (
	"context"
	"encoding/json"
	"io"
	"net/http"
	"net/http/httptest"
	"reflect"
	"sync"
	"testing"
	"time"

	"github.com/grafana/grafana-plugin-sdk-go/backend"
	"github.com/grafana/grafana-plugin-sdk-go/data"
)

// Grafana's rule editor can save and preview a query that holds only its refId, while the query editor shows the
// default of alerting (metrics, failed spans). An alert evaluation (header FromAlert) runs such a query as that
// default, so the alert gets a time series; in a panel or Explore the same empty query stays a search.
func TestEmptyQueryOfAnAlertIsFailedSpans(t *testing.T) {
	var mu sync.Mutex
	var sent []string
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		b, _ := io.ReadAll(r.Body)
		mu.Lock()
		sent = append(sent, r.URL.Path+" "+canonical(b))
		mu.Unlock()
		w.Header().Set("Content-Type", "application/json")
		if r.URL.Path == "/v1/search" {
			_, _ = io.WriteString(w, `{"spans":[]}`)
			return
		}
		_, _ = io.WriteString(w, `{"rows":[]}`)
	}))
	defer srv.Close()
	d := newDS(t, srv.URL, "mgp_test", "")
	ask := func(headers map[string]string) backend.DataResponse {
		t.Helper()
		res, err := d.QueryData(context.Background(), &backend.QueryDataRequest{Headers: headers, Queries: []backend.DataQuery{{
			RefID: "A", JSON: json.RawMessage(`{"refId":"A"}`), Interval: 30 * time.Minute, MaxDataPoints: 1000,
			TimeRange: backend.TimeRange{From: time.UnixMilli(rangeFrom), To: time.UnixMilli(rangeTo - 1)},
		}}})
		if err != nil {
			t.Fatal(err)
		}
		return res.Responses["A"]
	}

	// Grafana canonicalizes the header name on the network ("Fromalert"): both spellings count.
	for _, h := range []string{"FromAlert", "Fromalert"} {
		sent = nil
		r := ask(map[string]string{h: "true"})
		if r.Error != nil {
			t.Fatalf("%s: %v", h, r.Error)
		}
		want := `/v1/aggregate {"filter":{"from":1796887000000,"to":1796898000000},"groupBy":"all","metrics":["errorCount"]}`
		if len(sent) != 1 || sent[0] != want {
			t.Errorf("%s: sent %v\nwant %s", h, sent, want)
		}
		if len(r.Frames) != 1 || r.Frames[0].Meta == nil || r.Frames[0].Meta.Type != data.FrameTypeTimeSeriesMulti ||
			r.Frames[0].Fields[1].Name != "failed spans" {
			t.Errorf("%s: an alert needs one time series of failed spans: %v", h, r.Frames)
		}
	}

	sent = nil
	if r := ask(nil); r.Error != nil || len(sent) != 1 || sent[0][:len("/v1/search")] != "/v1/search" {
		t.Errorf("not an alert: the empty query stays a search: %v %v", sent, r.Error)
	}
}

// fakeAggregate answers POST /v1/aggregate from a list of spans, as magpie-server does: groupBy "all", a field,
// or time buckets aligned to the epoch (with thenBy a field). sums: errorCount; a percentile is a fixed 1234.
type fakeSpan struct {
	at     int64
	model  any
	failed bool
}

func fakeAggregate(t *testing.T, spans []fakeSpan, bodies *[]map[string]any) *httptest.Server {
	return httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		var b map[string]any
		_ = json.NewDecoder(r.Body).Decode(&b)
		*bodies = append(*bodies, b)
		type key struct{ k, k2 any }
		var order []key
		rows := map[key]map[string]any{}
		for _, s := range spans {
			var k key
			switch g := b["groupBy"].(type) {
			case string: // "all"
			case map[string]any:
				if tm, ok := g["time"].(map[string]any); ok {
					bm := int64(tm["bucketMs"].(float64))
					k.k = s.at / bm * bm
					if b["thenBy"] != nil {
						k.k2 = s.model
					}
				} else {
					k.k = s.model
				}
			}
			row, ok := rows[k]
			if !ok {
				row = map[string]any{"key": k.k, "count": 0, "sums": []int{0}}
				if b["thenBy"] != nil {
					row["key2"] = k.k2
				}
				if b["percentiles"] != nil {
					row["percentiles"] = []int{1234}
				}
				rows[k] = row
				order = append(order, k)
			}
			row["count"] = row["count"].(int) + 1
			if s.failed {
				row["sums"] = []int{row["sums"].([]int)[0] + 1}
			}
		}
		out := []map[string]any{}
		for _, k := range order {
			out = append(out, rows[k])
		}
		w.Header().Set("Content-Type", "application/json")
		_ = json.NewEncoder(w).Encode(map[string]any{"rows": out})
	}))
}

// The default alert rule: metric failed spans, the last 10 minutes, Reduce Last, Threshold above 0. Grafana runs
// it with a 1 s interval. Reduce Last reads only the last point of a series, so the series of an alert must hold
// the whole range in its last point: 4 failed spans in the range give a last value of 4 (with 1 s buckets the last
// point was the newest second, 0, and the rule never fired). A panel keeps its buckets.
func TestAlertMetricsLastPointIsTheWholeRange(t *testing.T) {
	to := int64(1796898000000)
	from := to - 10*60_000
	spans := []fakeSpan{
		{from + 60_000, "m1", true}, {from + 120_000, "m1", false}, {from + 180_000, "m1", true},
		{from + 300_000, "m2", true}, {from + 360_000, nil, false}, {from + 420_000, "m1", true},
		{to - 60_000, nil, false},
	}
	var bodies []map[string]any
	srv := fakeAggregate(t, spans, &bodies)
	defer srv.Close()
	d := newDS(t, srv.URL, "mgp_test", "")
	ask := func(alert bool, q string) backend.DataResponse {
		t.Helper()
		req := &backend.QueryDataRequest{Queries: []backend.DataQuery{{
			RefID: "A", JSON: json.RawMessage(q), Interval: time.Second, MaxDataPoints: 43200,
			TimeRange: backend.TimeRange{From: time.UnixMilli(from), To: time.UnixMilli(to)},
		}}}
		if alert {
			req.Headers = map[string]string{backend.FromAlertHeaderName: "true"}
		}
		res, err := d.QueryData(context.Background(), req)
		if err != nil {
			t.Fatal(err)
		}
		r := res.Responses["A"]
		if r.Error != nil {
			t.Fatalf("%s: %v", q, r.Error)
		}
		return r
	}
	last := func(f *data.Frame) float64 {
		t.Helper()
		v := f.Fields[1].At(f.Rows() - 1).(*float64)
		if v == nil {
			t.Fatalf("frame %q: no last value", f.Name)
		}
		return *v
	}

	r := ask(true, `{"queryType":"metrics","metric":"errors"}`)
	if len(r.Frames) != 1 || last(r.Frames[0]) != 4 {
		t.Fatalf("alert, failed spans: the last value must be the 4 failed spans of the range: %d frames, last %v (%d points)",
			len(r.Frames), last(r.Frames[0]), r.Frames[0].Rows())
	}

	r = ask(true, `{"queryType":"metrics","metric":"errors","splitBy":"model"}`)
	got := map[string]float64{}
	for _, f := range r.Frames {
		got[f.Fields[1].Labels["model"]] = last(f)
	}
	if !reflect.DeepEqual(got, map[string]float64{"m1": 3, "m2": 1}) {
		t.Errorf("alert, failed spans by model: the last value of each series is the whole range (and no flat (none)): %v", got)
	}

	r = ask(true, `{"queryType":"metrics","metric":"duration","percentile":95}`)
	if len(r.Frames) != 1 || r.Frames[0].Rows() != 1 || last(r.Frames[0]) != 1234 {
		t.Errorf("alert, p95 duration: one value, the p95 of the whole range: %v", r.Frames)
	}

	r = ask(false, `{"queryType":"metrics","metric":"errors"}`)
	if len(r.Frames) != 1 || r.Frames[0].Rows() < 2 {
		t.Errorf("a panel keeps its buckets: %v", r.Frames)
	}

	// The bodies: an alert groups the whole range (no time buckets, no thenBy); a panel groups by time.
	want := []string{
		`{"filter":{"from":1796897400000,"to":1796898000001},"groupBy":"all","metrics":["errorCount"]}`,
		`{"filter":{"from":1796897400000,"to":1796898000001},"groupBy":{"field":"model"},"limit":10,"metrics":["errorCount"],"sort":{"by":{"sum":0},"order":"desc"}}`,
		`{"filter":{"from":1796897400000,"to":1796898000001},"groupBy":"all","percentiles":[{"approx":false,"of":"durationMs","p":95}]}`,
		`{"filter":{"from":1796897400000,"to":1796898000001},"groupBy":{"time":{"bucketMs":1000}},"metrics":["errorCount"]}`,
	}
	for i, b := range bodies {
		j, _ := json.Marshal(b)
		if i >= len(want) || canonical(j) != want[i] {
			t.Errorf("body %d:\n got %s", i, canonical(j))
		}
	}
	if len(bodies) != len(want) {
		t.Errorf("%d bodies, want %d", len(bodies), len(want))
	}
}
