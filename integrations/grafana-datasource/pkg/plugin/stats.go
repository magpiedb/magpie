package plugin

import (
	"context"
	"fmt"
	"sort"
	"strconv"
	"strings"
	"sync"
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
			raw["bars"] = statsBars(q)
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
	return map[string]any{"query": map[string]any{"filter": withTime(f, tr)}, "bars": statsBars(q)}, nil
}

// statsBars: the bars of the time chart of a stats query. 48, or Grafana's Max data points of the panel when it is
// under 48 (at least 2): a number tile sets about 25 for a calmer line of wider bars. Grafana sets Max data points
// from the panel width when the panel has none, so other panels keep 48. The server picks the round width that
// gives at most that many bars; every read trace is in one bar, so the bars add up to the totals at any number.
func statsBars(q Query) int64 {
	if q.MaxDataPoints > 0 && q.MaxDataPoints < 48 {
		return max(q.MaxDataPoints, 2)
	}
	return 48
}

// runStats: the numbers of the viewer's summary strip for the traces that match, as one row (for stat panels), and
// the traces per bucket with their failed part (for a bar chart). Besides the API's numbers the row has tokens,
// cost per trace, cost per 1k tokens and traces per minute of the range; with compareTo also the cost of the same
// range moved back and the change. splitBy name: a table, one row per root span name (runStatsByName).
func (d *Datasource) runStats(ctx context.Context, c *Client, q Query, tr TimeRange) (data.Frames, error) {
	if q.EditorMode != ModeCode {
		switch q.SplitBy {
		case "", "none":
		case "name":
			return d.runStatsByName(ctx, c, q, tr)
		default:
			return nil, fmt.Errorf("the stats query type splits by name only (the name of the root span: the agent of a run); a trace has many models and kinds")
		}
	}
	var shift time.Duration
	if q.CompareTo != "" && q.EditorMode != ModeCode {
		var ok bool
		if shift, ok = parseShift(q.CompareTo); !ok {
			return nil, fmt.Errorf("compare with: %q is not a duration (a whole number and s, m, h, d or w: 1d, 7d, 1h)", q.CompareTo)
		}
	}
	body, err := statsBody(q, tr)
	if err != nil {
		return nil, err
	}
	var st, before Stats
	if shift > 0 {
		earlier := TimeRange{From: tr.From - shift.Milliseconds(), To: tr.To - shift.Milliseconds()}
		eb, err := statsBody(q, earlier)
		if err != nil {
			return nil, err
		}
		if err := c.Call(ctx, "POST", "/v1/traces/stats", eb, &before); err != nil {
			return nil, err
		}
	}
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
	cost := nanosToUSD(st.CostNanos)
	tokens := float64(st.InputTokens + st.OutputTokens)
	var perTrace, per1k, perMinute *float64
	if *traces > 0 {
		perTrace = fptr(cost / *traces)
	}
	if tokens > 0 {
		per1k = fptr(cost / tokens * 1000)
	}
	if minutes := float64(tr.To-tr.From) / 60000; minutes > 0 {
		perMinute = fptr(*traces / minutes)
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
		field("cost", "Cost", "currencyUSD", fptr(cost)),
		field("totalTokens", "Tokens", "short", fptr(tokens)),
		field("costPerTrace", "Cost per trace", "currencyUSD", perTrace),
		field("costPer1kTokens", "Cost per 1k tokens", "currencyUSD", per1k),
		field("tracesPerMinute", "Traces per minute", "short", perMinute),
	)
	if shift > 0 {
		was := nanosToUSD(before.CostNanos)
		var change *float64
		if before.CostNanos > 0 {
			change = fptr((cost - was) / was)
		}
		one.Fields = append(one.Fields, field("costBefore", "Cost of the earlier range", "currencyUSD", fptr(was)),
			field("costChange", "Cost change", "percentunit", change))
		if !before.Complete {
			one.AppendNotices(data.Notice{Severity: data.NoticeSeverityInfo, Text: fmt.Sprintf("More traces match in the earlier range than the server reads: its cost is of the newest %d.", before.Scanned)})
		}
	}
	if !st.Complete {
		one.AppendNotices(data.Notice{Severity: data.NoticeSeverityInfo, Text: fmt.Sprintf("More traces match than the server reads for these numbers: they are of the newest %d.", st.Scanned)})
	}
	n := len(st.Buckets)
	at := make([]time.Time, n)
	count := make([]float64, n)
	failed := make([]float64, n)
	rates := make([]*float64, n)
	for i, b := range st.Buckets {
		at[i] = time.UnixMilli(b.At).UTC()
		count[i], failed[i] = float64(b.Count), float64(b.Failed)
		if b.Count > 0 {
			rates[i] = fptr(float64(b.Failed) / float64(b.Count))
		}
	}
	bars := data.NewFrame("traces over time",
		data.NewField("time", nil, at),
		data.NewField("traces", nil, count).SetConfig(&data.FieldConfig{DisplayNameFromDS: "Traces per bar", Unit: "short"}),
		data.NewField("failed", nil, failed).SetConfig(&data.FieldConfig{DisplayNameFromDS: "Failed traces per bar", Unit: "short"}),
		data.NewField("errorRate", nil, rates).SetConfig(&data.FieldConfig{DisplayNameFromDS: "Error rate per bar", Unit: "percentunit"}),
	)
	bars.SetMeta(&data.FrameMeta{Type: data.FrameTypeTimeSeriesWide, TypeVersion: data.FrameTypeVersion{0, 1}})
	// Tokens and cost per bar: a tile sums them and draws them as its line (Grafana draws a stat panel's line from
	// the field whose reduce is its number). Every read trace is in one bar, so the bars add up to the row. A server
	// with no sums per bar (0.1.0): one value for the whole range, the same total, and no line.
	tokenBars, costBars := make([]float64, n), make([]float64, n)
	perBar := true
	for i, b := range st.Buckets {
		if b.InputTokens == nil || b.OutputTokens == nil || b.CostNanos == nil {
			perBar = false
			break
		}
		tokenBars[i], costBars[i] = float64(*b.InputTokens+*b.OutputTokens), nanosToUSD(*b.CostNanos)
	}
	tokenField := func(v []float64) *data.Field {
		return data.NewField("tokens", nil, v).SetConfig(&data.FieldConfig{DisplayNameFromDS: "Tokens per bar", Unit: "short"})
	}
	costField := func(v []float64) *data.Field {
		return data.NewField("cost", nil, v).SetConfig(&data.FieldConfig{DisplayNameFromDS: "Cost per bar", Unit: "currencyUSD"})
	}
	if perBar {
		bars.Fields = append(bars.Fields, tokenField(tokenBars), costField(costBars))
		return data.Frames{one, bars}, nil
	}
	whole := data.NewFrame("the whole range", tokenField([]float64{tokens}), costField([]float64{cost}))
	whole.AppendNotices(data.Notice{Severity: data.NoticeSeverityInfo,
		Text: "This magpie-server gives no tokens and cost per bar (they come in 0.2.0 or newer): the tokens and the cost are of the whole range, with no line."})
	return data.Frames{one, bars, whole}, nil
}

// parseShift reads a duration as Grafana writes it: a whole number above 0 and s, m, h, d (24 h) or w (7 d).
func parseShift(s string) (time.Duration, bool) {
	s = strings.TrimSpace(s)
	if len(s) < 2 {
		return 0, false
	}
	units := map[byte]time.Duration{'s': time.Second, 'm': time.Minute, 'h': time.Hour, 'd': 24 * time.Hour, 'w': 7 * 24 * time.Hour}
	unit, ok := units[s[len(s)-1]]
	if !ok {
		return 0, false
	}
	n, err := strconv.ParseInt(s[:len(s)-1], 10, 64)
	if err != nil || n <= 0 || n > int64(100*365*24*time.Hour/unit) {
		return 0, false
	}
	return time.Duration(n) * unit, true
}

// runStatsByName: the trace numbers per root span name (the agent of a run: "invoke_agent support-agent"), the most
// expensive first, with the share of the cost of all matching traces. The names are those of the root spans of the
// range with the most runs (service, environment and name of the query only: a root span has no model); each name
// then gets POST /v1/traces/stats with the whole filter of the query, and a name with no matching trace goes. That is
// 2 + N requests for N names.
func (d *Datasource) runStatsByName(ctx context.Context, c *Client, q Query, tr TimeRange) (data.Frames, error) {
	if q.Q != "" {
		return nil, fmt.Errorf("the stats query type does not take search words: POST /v1/traces/stats reads the filters only")
	}
	limit := clampLimit(q.SplitLimit, splitDefaultLimit, splitMaxLimit)
	roots := map[string]any{"rootOnly": true}
	cond(roots, "service", q.Service)
	cond(roots, "environment", q.Environment)
	cond(roots, "name", q.Name)
	var names Aggregate
	if err := c.Call(ctx, "POST", "/v1/aggregate", map[string]any{"filter": withTime(roots, tr), "groupBy": map[string]any{"field": "name"},
		"sort": map[string]any{"by": "count", "order": "desc"}, "limit": limit + 1}, &names); err != nil {
		return nil, err
	}
	var list []string
	for _, r := range names.Rows {
		if t, ok := r.Key.(string); ok && len(list) < limit {
			list = append(list, t)
		}
	}
	more := len(names.Rows) > limit
	all, err := statsBody(q, tr)
	if err != nil {
		return nil, err
	}
	all["bars"] = 2
	type result struct {
		name string
		st   Stats
	}
	results := make([]result, len(list))
	var total Stats
	var mu sync.Mutex
	var firstErr error
	var wg sync.WaitGroup
	sem := make(chan struct{}, 4)
	call := func(body map[string]any, out *Stats) {
		defer wg.Done()
		sem <- struct{}{}
		defer func() { <-sem }()
		if err := c.Call(ctx, "POST", "/v1/traces/stats", body, out); err != nil {
			mu.Lock()
			if firstErr == nil {
				firstErr = err
			}
			mu.Unlock()
		}
	}
	wg.Add(1 + len(list))
	go call(all, &total)
	for i, name := range list {
		one := q
		one.Name = StrList{name}
		body, err := statsBody(one, tr)
		if err != nil {
			return nil, err
		}
		body["bars"] = 2
		results[i].name = name
		go call(body, &results[i].st)
	}
	wg.Wait()
	if firstErr != nil {
		return nil, firstErr
	}
	kept := results[:0]
	for _, r := range results {
		if r.st.Scanned > 0 {
			kept = append(kept, r)
		}
	}
	sort.SliceStable(kept, func(i, j int) bool {
		if kept[i].st.CostNanos != kept[j].st.CostNanos {
			return kept[i].st.CostNanos > kept[j].st.CostNanos
		}
		return kept[i].name < kept[j].name
	})
	n := len(kept)
	nameCol := make([]string, n)
	traces, failed, in, out, cost, perTrace, share := make([]*float64, n), make([]*float64, n), make([]*float64, n), make([]*float64, n), make([]*float64, n), make([]*float64, n), make([]*float64, n)
	incomplete := false
	for i, r := range kept {
		nameCol[i] = r.name
		count := float64(r.st.Scanned)
		if r.st.Count != nil {
			count = float64(*r.st.Count)
		}
		incomplete = incomplete || !r.st.Complete
		usd := nanosToUSD(r.st.CostNanos)
		traces[i], failed[i], cost[i] = fptr(count), fptr(float64(r.st.Failed)), fptr(usd)
		in[i], out[i] = fptr(float64(r.st.InputTokens)), fptr(float64(r.st.OutputTokens))
		if r.st.Scanned > 0 {
			perTrace[i] = fptr(usd / float64(r.st.Scanned))
		}
		if total.CostNanos > 0 {
			share[i] = fptr(float64(r.st.CostNanos) / float64(total.CostNanos))
		}
	}
	col := func(name, display, unit string, v []*float64) *data.Field {
		return data.NewField(name, nil, v).SetConfig(&data.FieldConfig{DisplayNameFromDS: display, Unit: unit})
	}
	f := data.NewFrame("stats by name",
		data.NewField("name", nil, nameCol).SetConfig(&data.FieldConfig{DisplayNameFromDS: "Name"}),
		col("traces", "Traces", "short", traces),
		col("failed", "Failed traces", "short", failed),
		col("inputTokens", "Input tokens", "short", in),
		col("outputTokens", "Output tokens", "short", out),
		col("cost", "Cost", "currencyUSD", cost),
		col("costPerTrace", "Cost per trace", "currencyUSD", perTrace),
		col("shareOfCost", "Share of cost", "percentunit", share),
	)
	f.SetMeta(&data.FrameMeta{PreferredVisualization: data.VisTypeTable})
	if more {
		f.AppendNotices(data.Notice{Severity: data.NoticeSeverityInfo, Text: fmt.Sprintf("More root span names are in the range: these are the %d with the most runs. Raise the limit (at most %d).", limit, splitMaxLimit)})
	}
	if incomplete || !total.Complete {
		f.AppendNotices(data.Notice{Severity: data.NoticeSeverityInfo, Text: "More traces match than the server reads for these numbers: some rows are of the newest matching traces only."})
	}
	return data.Frames{f}, nil
}
