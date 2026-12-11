package plugin

import (
	"context"
	"encoding/json"
	"fmt"
	"math"
	"strconv"
	"time"

	"github.com/grafana/grafana-plugin-sdk-go/data"
)

const (
	// The most buckets of a time series: a longer range gets wider buckets.
	maxBuckets = 11000
	// Series of a split, by default.
	splitDefaultLimit = 10
	splitMaxLimit     = 100
)

// A metric of the builder: what it asks of POST /v1/aggregate and how a row becomes a value.
type metricDef struct {
	label string
	unit  string
	// sums of the request (metrics), and its percentile when pct.
	metrics []string
	pctOf   string
	// zero: a bucket with no span is 0 (a count, a sum); else no value (a rate, a percentile).
	zero bool
	// sort of the series of a split: "count", {"sum": 0} or {"percentile": 0}.
	sortBy any
	value  func(r GroupRow) *float64
}

func num(n json.Number) float64 {
	f, _ := strconv.ParseFloat(n.String(), 64)
	return f
}

func sum0(r GroupRow) float64 {
	if len(r.Sums) == 0 {
		return 0
	}
	return num(r.Sums[0])
}

func fptr(v float64) *float64 { return &v }

// Metrics of the builder. Every one is over the spans that match the filter.
var metricDefs = map[string]metricDef{
	"count": {label: "spans", unit: "short", zero: true, sortBy: "count",
		value: func(r GroupRow) *float64 { return fptr(float64(r.Count)) }},
	"cost": {label: "cost", unit: "currencyUSD", metrics: []string{"costNanos"}, zero: true, sortBy: map[string]any{"sum": 0},
		value: func(r GroupRow) *float64 { return fptr(sum0(r) / 1e9) }},
	"inputTokens": {label: "input tokens", unit: "short", metrics: []string{"inputTokens"}, zero: true, sortBy: map[string]any{"sum": 0},
		value: func(r GroupRow) *float64 { return fptr(sum0(r)) }},
	"outputTokens": {label: "output tokens", unit: "short", metrics: []string{"outputTokens"}, zero: true, sortBy: map[string]any{"sum": 0},
		value: func(r GroupRow) *float64 { return fptr(sum0(r)) }},
	"totalTokens": {label: "tokens", unit: "short", metrics: []string{"totalTokens"}, zero: true, sortBy: map[string]any{"sum": 0},
		value: func(r GroupRow) *float64 { return fptr(sum0(r)) }},
	"errors": {label: "failed spans", unit: "short", metrics: []string{"errorCount"}, zero: true, sortBy: map[string]any{"sum": 0},
		value: func(r GroupRow) *float64 { return fptr(sum0(r)) }},
	"errorRate": {label: "error rate", unit: "percentunit", metrics: []string{"errorCount"}, sortBy: map[string]any{"sum": 0},
		value: func(r GroupRow) *float64 {
			if r.Count == 0 {
				return nil
			}
			return fptr(sum0(r) / float64(r.Count))
		}},
	"duration": {label: "duration", unit: "ms", pctOf: "durationMs", sortBy: map[string]any{"percentile": 0},
		value: func(r GroupRow) *float64 { return pct0(r) }},
	"timeToFirstToken": {label: "time to first token", unit: "ms", pctOf: "timeToFirstTokenMs", sortBy: map[string]any{"percentile": 0},
		value: func(r GroupRow) *float64 { return pct0(r) }},
	"costPercentile": {label: "cost of a span", unit: "currencyUSD", pctOf: "costNanos", sortBy: map[string]any{"percentile": 0},
		value: func(r GroupRow) *float64 {
			p := pct0(r)
			if p == nil {
				return nil
			}
			return fptr(*p / 1e9)
		}},
	"totalTokensPercentile": {label: "tokens of a span", unit: "short", pctOf: "totalTokens", sortBy: map[string]any{"percentile": 0},
		value: func(r GroupRow) *float64 { return pct0(r) }},
}

func pct0(r GroupRow) *float64 {
	if len(r.Percentiles) == 0 {
		return nil
	}
	return r.Percentiles[0]
}

// The fields a split takes (`groupBy` field of the Magpie API); anything else is an attribute path.
var splitFields = map[string]string{"model": "model", "kind": "kind", "name": "name", "userId": "user", "sessionId": "session", "tag": "tag", "traceId": "trace"}

func splitKey(q Query) (key map[string]any, label string, err error) {
	switch q.SplitBy {
	case "", "none":
		return nil, "", nil
	case "attribute":
		if q.SplitAttribute == "" {
			return nil, "", fmt.Errorf("give the attribute to split by (for example user.plan)")
		}
		return map[string]any{"attribute": q.SplitAttribute}, q.SplitAttribute, nil
	case "service", "environment":
		return nil, "", fmt.Errorf("magpie-server cannot split by %s yet: it groups by model, kind, name, userId, sessionId, tag, traceId or an attribute", q.SplitBy)
	}
	if _, ok := splitFields[q.SplitBy]; !ok {
		return nil, "", fmt.Errorf("unknown split %q: use model, kind, name, userId, sessionId, tag, traceId or attribute", q.SplitBy)
	}
	return map[string]any{"field": q.SplitBy}, q.SplitBy, nil
}

// bucketFor: Grafana's interval, at least 1 s, and wide enough for at most maxBuckets buckets in the range.
func bucketFor(interval time.Duration, tr TimeRange) int64 {
	b := interval.Milliseconds()
	if b < 1000 {
		b = 1000
	}
	if span := tr.To - tr.From; span/b > maxBuckets {
		b = (span + maxBuckets - 1) / maxBuckets
	}
	return b
}

// metricsBody: the body of POST /v1/aggregate for the builder. whole (an alert): no time buckets, one group for
// the whole range ("all", or one per value of the split), so the series of an alert has one point.
func metricsBody(q Query, tr TimeRange, bucket int64, whole bool) (map[string]any, metricDef, string, error) {
	m := q.Metric
	if m == "" {
		m = "count"
	}
	def, ok := metricDefs[m]
	if !ok {
		return nil, def, "", fmt.Errorf("unknown metric %q", m)
	}
	f, err := q.SpanFilter()
	if err != nil {
		return nil, def, "", err
	}
	key, label, err := splitKey(q)
	if err != nil {
		return nil, def, "", err
	}
	var group any = map[string]any{"time": map[string]any{"bucketMs": bucket}}
	if whole {
		group = "all"
		if key != nil {
			group = key
		}
	}
	body := map[string]any{"filter": withTime(f, tr), "groupBy": group}
	if len(def.metrics) > 0 {
		body["metrics"] = def.metrics
	}
	if def.pctOf != "" {
		p := q.percentile()
		if p < 0 || p > 100 {
			return nil, def, "", fmt.Errorf("the percentile must be from 0 to 100")
		}
		body["percentiles"] = []any{map[string]any{"p": p, "approx": q.Approx, "of": def.pctOf}}
	}
	if key != nil {
		if !whole {
			body["thenBy"] = key
		}
		body["sort"] = map[string]any{"by": def.sortBy, "order": "desc"}
		body["limit"] = clampLimit(q.SplitLimit, splitDefaultLimit, splitMaxLimit)
	}
	if q.Q != "" {
		body["q"] = q.Q
	}
	return body, def, label, nil
}

// runMetrics: one time series per value of the split (one with no split), in buckets of Grafana's interval. The
// buckets with no span, which the API leaves out, are 0 for counts and sums and empty for rates and percentiles.
//
// An alert (alert true) gets one point per series, at the start of the range: the value of the whole range (the
// failed spans of the last 10 minutes, the p95 of the range). Grafana runs a rule with a 1 s interval and its
// default Reduce is Last, which reads only the last point: with buckets that is the newest second, and the rule
// would not fire on a failure of a minute ago. With one point, Last, Sum, Max and Mean all give that value.
func (d *Datasource) runMetrics(ctx context.Context, c *Client, q Query, tr TimeRange, interval time.Duration, alert bool) (data.Frames, error) {
	bucket := bucketFor(interval, tr)
	if q.EditorMode == ModeCode {
		return d.runMetricsCode(ctx, c, q, tr, bucket)
	}
	table := false
	switch q.Format {
	case "", "timeseries":
	case "table":
		table = !alert
	default:
		return nil, fmt.Errorf("unknown format %q: use timeseries or table", q.Format)
	}
	body, def, label, err := metricsBody(q, tr, bucket, alert || table)
	if err != nil {
		return nil, err
	}
	var agg Aggregate
	if err := c.Call(ctx, "POST", "/v1/aggregate", body, &agg); err != nil {
		return nil, withQHint(err, body)
	}
	name := def.label
	if def.pctOf != "" {
		p := q.percentile()
		name = fmt.Sprintf("p%s %s", strconv.FormatFloat(p, 'f', -1, 64), def.label)
	}
	split := label != ""
	if table {
		return data.Frames{metricTable(agg.Rows, split, label, name, def)}, nil
	}
	if alert {
		// One group per row (the value of the split in key): one point each, at the start of the range.
		at := json.Number(strconv.FormatInt(tr.From, 10))
		for i := range agg.Rows {
			if split {
				agg.Rows[i].Key2 = agg.Rows[i].Key
			}
			agg.Rows[i].Key = at
		}
		return framesAt(agg.Rows, []time.Time{time.UnixMilli(tr.From).UTC()}, split, label, name, def.unit, def.zero, def.value), nil
	}
	return seriesFrames(agg.Rows, tr, bucket, split, label, name, def.unit, def.zero, def.value), nil
}

// metricTable: the rows of a metric over the whole range as a table, in the order of the API (with a split: the
// largest first): the value of the split, the spans of the row and the metric.
func metricTable(rows []GroupRow, split bool, label, name string, def metricDef) *data.Frame {
	keys := make([]string, len(rows))
	counts := make([]*float64, len(rows))
	vals := make([]*float64, len(rows))
	for i, r := range rows {
		if t, ok := keyText(r.Key); ok {
			keys[i] = t
		} else {
			keys[i] = "(none)"
		}
		counts[i] = fptr(float64(r.Count))
		vals[i] = def.value(r)
	}
	f := data.NewFrame("metric")
	if split {
		f.Fields = append(f.Fields, data.NewField(label, nil, keys))
	}
	f.Fields = append(f.Fields,
		data.NewField("spans", nil, counts).SetConfig(&data.FieldConfig{DisplayNameFromDS: "Spans", Unit: "short"}),
		data.NewField(name, nil, vals).SetConfig(&data.FieldConfig{DisplayNameFromDS: name, Unit: def.unit}))
	f.SetMeta(&data.FrameMeta{PreferredVisualization: data.VisTypeTable})
	return f
}

// seriesFrames: rows by bucket (and value) -> one wide frame per series, every bucket of the range.
func seriesFrames(rows []GroupRow, tr TimeRange, bucket int64, split bool, label, name, unit string, zero bool, value func(GroupRow) *float64) data.Frames {
	start := tr.From - mod(tr.From, bucket)
	var times []time.Time
	for t := start; t < tr.To; t += bucket {
		times = append(times, time.UnixMilli(t).UTC())
	}
	return framesAt(rows, times, split, label, name, unit, zero, value)
}

// framesAt: rows by time (a bucket start in key) and value (key2) -> one wide frame per series, at these times.
func framesAt(rows []GroupRow, times []time.Time, split bool, label, name, unit string, zero bool, value func(GroupRow) *float64) data.Frames {
	type series struct {
		key   any
		order int
		vals  map[int64]*float64
	}
	byKey := map[string]*series{}
	var order []string
	for _, r := range rows {
		at, ok := bucketOf(r.Key)
		if !ok {
			continue
		}
		k := ""
		var key any
		if split {
			key = r.Key2
			t, has := keyText(r.Key2)
			if has {
				k = "v:" + t
			} else {
				k = "null"
			}
		}
		s, ok := byKey[k]
		if !ok {
			s = &series{key: key, order: len(order), vals: map[int64]*float64{}}
			byKey[k] = s
			order = append(order, k)
		}
		s.vals[at] = value(r)
	}
	if !split && len(order) == 0 {
		byKey[""] = &series{vals: map[int64]*float64{}}
		order = append(order, "")
	}
	frames := make(data.Frames, 0, len(order))
	for _, k := range order {
		s := byKey[k]
		// The spans with no value of the split field: a series that is 0 everywhere (the cost of the spans
		// with no model) only adds a flat line, so it goes.
		if split && k == "null" && allZero(s.vals) {
			continue
		}
		vals := make([]*float64, len(times))
		for i, t := range times {
			if v, ok := s.vals[t.UnixMilli()]; ok {
				vals[i] = v
			} else if zero {
				vals[i] = fptr(0)
			}
		}
		cfg := &data.FieldConfig{Unit: unit}
		var labels data.Labels
		display := name
		if split {
			t, has := keyText(s.key)
			if !has {
				t = "(none)"
			}
			labels = data.Labels{label: t}
			display = t
		}
		cfg.DisplayNameFromDS = display
		f := data.NewFrame(display,
			data.NewField("time", nil, times),
			data.NewField(name, labels, vals).SetConfig(cfg),
		)
		f.SetMeta(&data.FrameMeta{Type: data.FrameTypeTimeSeriesMulti, TypeVersion: data.FrameTypeVersion{0, 1}})
		frames = append(frames, f)
	}
	return frames
}

func allZero(vals map[int64]*float64) bool {
	for _, v := range vals {
		if v != nil && *v != 0 {
			return false
		}
	}
	return true
}

func mod(a, b int64) int64 {
	m := a % b
	if m < 0 {
		m += b
	}
	return m
}

func bucketOf(k any) (int64, bool) {
	switch v := k.(type) {
	case json.Number:
		i, err := v.Int64()
		return i, err == nil
	case float64:
		return int64(v), !math.IsNaN(v)
	}
	return 0, false
}

// runMetricsCode: the aggregate body as written, with the time range. With no groupBy, the time bucket of Grafana's
// interval. A time bucket gives series (count, each sum, each percentile; per value of thenBy); any other groupBy
// gives a table of the rows as the API gives them.
func (d *Datasource) runMetricsCode(ctx context.Context, c *Client, q Query, tr TimeRange, bucket int64) (data.Frames, error) {
	raw, err := parseRaw(q.RawBody)
	if err != nil {
		return nil, err
	}
	raw["filter"] = withTime(raw["filter"], tr)
	if _, ok := raw["groupBy"]; !ok {
		raw["groupBy"] = map[string]any{"time": map[string]any{"bucketMs": bucket}}
	}
	var agg Aggregate
	if err := c.Call(ctx, "POST", "/v1/aggregate", raw, &agg); err != nil {
		return nil, withQHint(err, raw)
	}
	metrics := stringList(raw["metrics"])
	pcts := percentileNames(raw["percentiles"])
	gb, _ := raw["groupBy"].(map[string]any)
	tb, _ := gb["time"].(map[string]any)
	_, split := raw["thenBy"]
	if tb != nil {
		b, err := strconv.ParseInt(fmt.Sprint(tb["bucketMs"]), 10, 64)
		if err != nil || b <= 0 {
			return nil, fmt.Errorf("groupBy.time.bucketMs must be a whole number above 0")
		}
		if (tr.To-tr.From)/b > maxBuckets {
			return nil, fmt.Errorf("groupBy.time.bucketMs gives more than %d buckets in this time range: make it wider", maxBuckets)
		}
		label := "key2"
		if tk, ok := raw["thenBy"].(map[string]any); ok {
			for _, v := range tk {
				label = fmt.Sprint(v)
			}
		}
		frames := seriesFrames(agg.Rows, tr, b, split, label, "count", "short", true, func(r GroupRow) *float64 { return fptr(float64(r.Count)) })
		for i, m := range metrics {
			i := i
			frames = append(frames, seriesFrames(agg.Rows, tr, b, split, label, m, "short", true, func(r GroupRow) *float64 {
				if i < len(r.Sums) {
					return fptr(num(r.Sums[i]))
				}
				return nil
			})...)
		}
		for i, p := range pcts {
			i := i
			frames = append(frames, seriesFrames(agg.Rows, tr, b, split, label, p, "short", false, func(r GroupRow) *float64 {
				if i < len(r.Percentiles) {
					return r.Percentiles[i]
				}
				return nil
			})...)
		}
		if split {
			// A series name says its value and its number.
			for _, f := range frames {
				f.Fields[1].Config.DisplayNameFromDS = f.Fields[1].Name + " " + f.Name
			}
		}
		return frames, nil
	}
	return data.Frames{rowsFrame(agg.Rows, metrics, pcts, split)}, nil
}

func stringList(v any) []string {
	l, _ := v.([]any)
	out := make([]string, 0, len(l))
	for _, x := range l {
		out = append(out, fmt.Sprint(x))
	}
	return out
}

func percentileNames(v any) []string {
	l, _ := v.([]any)
	out := make([]string, 0, len(l))
	for _, x := range l {
		m, _ := x.(map[string]any)
		of := "durationMs"
		if s, ok := m["of"].(string); ok {
			of = s
		}
		out = append(out, fmt.Sprintf("p%v %s", m["p"], of))
	}
	return out
}

// rowsFrame: the rows of a group-by that is not a time bucket, as a table (key, key2, count, sums, percentiles).
func rowsFrame(rows []GroupRow, metrics, pcts []string, split bool) *data.Frame {
	keys := make([]*string, len(rows))
	keys2 := make([]*string, len(rows))
	counts := make([]uint64, len(rows))
	sums := make([][]*float64, len(metrics))
	for i := range sums {
		sums[i] = make([]*float64, len(rows))
	}
	ps := make([][]*float64, len(pcts))
	for i := range ps {
		ps[i] = make([]*float64, len(rows))
	}
	for r, row := range rows {
		if t, ok := keyText(row.Key); ok {
			keys[r] = &t
		}
		if t, ok := keyText(row.Key2); ok {
			keys2[r] = &t
		}
		counts[r] = row.Count
		for i := range metrics {
			if i < len(row.Sums) {
				sums[i][r] = fptr(num(row.Sums[i]))
			}
		}
		for i := range pcts {
			if i < len(row.Percentiles) {
				ps[i][r] = row.Percentiles[i]
			}
		}
	}
	f := data.NewFrame("rows", data.NewField("key", nil, keys))
	if split {
		f.Fields = append(f.Fields, data.NewField("key2", nil, keys2))
	}
	f.Fields = append(f.Fields, data.NewField("count", nil, counts))
	for i, m := range metrics {
		f.Fields = append(f.Fields, data.NewField(m, nil, sums[i]))
	}
	for i, p := range pcts {
		f.Fields = append(f.Fields, data.NewField(p, nil, ps[i]))
	}
	f.SetMeta(&data.FrameMeta{PreferredVisualization: data.VisTypeTable})
	return f
}
