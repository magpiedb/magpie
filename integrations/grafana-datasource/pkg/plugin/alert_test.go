package plugin

import (
	"context"
	"encoding/json"
	"io"
	"net/http"
	"net/http/httptest"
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
		want := `/v1/aggregate {"filter":{"from":1796887000000,"to":1796898000000},"groupBy":{"time":{"bucketMs":1800000}},"metrics":["errorCount"]}`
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
