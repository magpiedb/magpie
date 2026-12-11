package plugin

import (
	"context"
	"fmt"
	"time"

	"github.com/grafana/grafana-plugin-sdk-go/data"
)

// statsBody: the body of POST /v1/traces/stats. That route does not read search words (q).
func statsBody(q Query, tr TimeRange) (map[string]any, error) {
	if q.EditorMode == ModeCode {
		raw, err := parseRaw(q.RawBody)
		if err != nil {
			return nil, err
		}
		if _, ok := raw["q"]; ok {
			return nil, fmt.Errorf("POST /v1/traces/stats does not take search words (q): put the conditions in query.filter")
		}
		inner, _ := raw["query"].(map[string]any)
		if inner == nil {
			if _, ok := raw["query"]; ok {
				return nil, fmt.Errorf("query must be a JSON object")
			}
			inner = map[string]any{}
		}
		inner["filter"] = withTime(inner["filter"], tr)
		raw["query"] = inner
		if _, ok := raw["bars"]; !ok {
			raw["bars"] = 48
		}
		return raw, nil
	}
	if q.Q != "" {
		return nil, fmt.Errorf("the stats query type does not take search words: POST /v1/traces/stats reads the filters only")
	}
	f, err := q.TraceFilter()
	if err != nil {
		return nil, err
	}
	return map[string]any{"query": map[string]any{"filter": withTime(f, tr)}, "bars": 48}, nil
}

// runStats: the numbers of the viewer's summary strip for the traces that match, as one row (for stat panels), and
// the traces per bucket with their failed part (for a bar chart).
func (d *Datasource) runStats(ctx context.Context, c *Client, q Query, tr TimeRange) (data.Frames, error) {
	body, err := statsBody(q, tr)
	if err != nil {
		return nil, err
	}
	var st Stats
	if err := c.Call(ctx, "POST", "/v1/traces/stats", body, &st); err != nil {
		return nil, err
	}
	var rate *float64
	if st.Scanned > 0 {
		rate = fptr(float64(st.Failed) / float64(st.Scanned))
	}
	u := func(p *uint64) *float64 {
		if p == nil {
			return nil
		}
		return fptr(float64(*p))
	}
	traces := u(st.Count)
	if traces == nil {
		traces = fptr(float64(st.Scanned))
	}
	field := func(name, display, unit string, v *float64) *data.Field {
		return data.NewField(name, nil, []*float64{v}).SetConfig(&data.FieldConfig{DisplayNameFromDS: display, Unit: unit})
	}
	one := data.NewFrame("stats",
		field("traces", "Traces", "short", traces),
		field("failed", "Failed traces", "short", fptr(float64(st.Failed))),
		field("errorRate", "Error rate", "percentunit", rate),
		field("durationP50", "Duration p50", "ms", u(st.DurationP50Ms)),
		field("durationP95", "Duration p95", "ms", u(st.DurationP95Ms)),
		field("inputTokens", "Input tokens", "short", fptr(float64(st.InputTokens))),
		field("outputTokens", "Output tokens", "short", fptr(float64(st.OutputTokens))),
		field("cost", "Cost", "currencyUSD", fptr(nanosToUSD(st.CostNanos))),
	)
	if !st.Complete {
		one.AppendNotices(data.Notice{Severity: data.NoticeSeverityInfo, Text: fmt.Sprintf("More traces match than the server reads for these numbers: they are of the newest %d.", st.Scanned)})
	}
	n := len(st.Buckets)
	at := make([]time.Time, n)
	count := make([]float64, n)
	failed := make([]float64, n)
	for i, b := range st.Buckets {
		at[i] = time.UnixMilli(b.At).UTC()
		count[i], failed[i] = float64(b.Count), float64(b.Failed)
	}
	bars := data.NewFrame("traces over time",
		data.NewField("time", nil, at),
		data.NewField("traces", nil, count).SetConfig(&data.FieldConfig{DisplayNameFromDS: "Traces per bar", Unit: "short"}),
		data.NewField("failed", nil, failed).SetConfig(&data.FieldConfig{DisplayNameFromDS: "Failed traces per bar", Unit: "short"}),
	)
	bars.SetMeta(&data.FrameMeta{Type: data.FrameTypeTimeSeriesWide, TypeVersion: data.FrameTypeVersion{0, 1}})
	return data.Frames{one, bars}, nil
}
