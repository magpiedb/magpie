package plugin

import (
	"bytes"
	"encoding/json"
	"fmt"
	"math"
	"strconv"
	"strings"
	"time"
)

// Query types (the `queryType` of a Grafana query).
const (
	TypeSearch  = "search"
	TypeTraces  = "traces"
	TypeTrace   = "trace"
	TypeMetrics = "metrics"
	TypeStats   = "stats"
	TypeValues  = "values"
)

// Editor modes.
const (
	ModeBuilder = "builder"
	ModeCode    = "code"
)

// StrList is one value or several: a multi-value template variable gives a list. JSON: "a", ["a", "b"] or null.
type StrList []string

func (s *StrList) UnmarshalJSON(b []byte) error {
	b = bytes.TrimSpace(b)
	if bytes.Equal(b, []byte("null")) {
		*s = nil
		return nil
	}
	if len(b) > 0 && b[0] == '[' {
		var l []string
		if err := json.Unmarshal(b, &l); err != nil {
			return err
		}
		*s = clean(l)
		return nil
	}
	var one string
	if err := json.Unmarshal(b, &one); err != nil {
		return err
	}
	*s = clean([]string{one})
	return nil
}

func clean(l []string) []string {
	out := make([]string, 0, len(l))
	for _, v := range l {
		if v = strings.TrimSpace(v); v != "" {
			out = append(out, v)
		}
	}
	return out
}

// Attr is an exact match on an attribute: `value` is read as in AttrValue.
type Attr struct {
	Key   string `json:"key"`
	Value string `json:"value"`
}

// Query is the JSON of one Grafana query of this data source (src/types.ts, MagpieQuery).
type Query struct {
	QueryType  string `json:"queryType"`
	EditorMode string `json:"editorMode"`
	// RawBody: code mode, the JSON body of the route of the query type, as the Magpie API takes it. The plugin adds
	// Grafana's time range (and, for metrics, the time bucket when `groupBy` is left out).
	RawBody string `json:"rawBody"`

	// Q: the search words of the Magpie viewer (`refund model:gpt-4o is:error`). magpie-server reads them after
	// 0.1.0 (not on /v1/traces/stats).
	Q string `json:"q"`
	// The filter builder.
	Service     StrList `json:"service"`
	Model       StrList `json:"model"`
	Environment StrList `json:"environment"`
	Kind        StrList `json:"kind"`
	Name        StrList `json:"name"`
	UserID      StrList `json:"userId"`
	SessionID   StrList `json:"sessionId"`
	Tag         StrList `json:"tag"`
	ErrorsOnly  bool    `json:"errorsOnly"`
	Text        string  `json:"text"`
	// TextMode: "words" (default), "phrase", "contains" or "prefix" (crates/server/docs/reference.md, `text`).
	TextMode   string `json:"textMode"`
	Attributes []Attr `json:"attributes"`
	RootOnly   bool   `json:"rootOnly"`
	// StepsOnly: the spans that have a parent (the steps of a run), not the root spans.
	StepsOnly bool `json:"stepsOnly"`

	// Search and traces: rows (default 100 for search, 50 for traces; at most 1000).
	Limit int `json:"limit"`
	// Traces: "newest" (default), "oldest", "slowest" (traces above the p95 duration of the range, slowest first) or
	// "cost" (the most expensive first).
	Sort          string   `json:"sort"`
	MinDurationMs *float64 `json:"minDurationMs"`
	MinCostUsd    *float64 `json:"minCostUsd"`

	// Trace: the trace id.
	TraceID string `json:"traceId"`

	// Metrics.
	Metric         string   `json:"metric"`
	Percentile     *float64 `json:"percentile"` // nil: 95; 0 is the smallest value
	Approx         bool     `json:"approx"`
	SplitBy        string   `json:"splitBy"`
	SplitAttribute string   `json:"splitAttribute"`
	SplitLimit     int      `json:"splitLimit"`
	// Format of a metric: "timeseries" (default) or "table" (one row per value of the split, over the whole range).
	Format string `json:"format"`

	// Stats: compare with the same range moved back by this Grafana duration ("1d": the day before).
	CompareTo string `json:"compareTo"`

	// Values (template variables, the editor's lists): a field or an attribute.
	Field     string `json:"field"`
	Attribute string `json:"attribute"`

	// MaxDataPoints: Grafana's Max data points of the panel (backend.DataQuery), not a field of the query JSON. The
	// stats query takes it as its number of bars when it is under 48 (statsBars).
	MaxDataPoints int64 `json:"-"`
}

// percentile: the one asked for, 95 when none (0 is a percentile: the smallest value).
func (q Query) percentile() float64 {
	if q.Percentile == nil {
		return 95
	}
	return *q.Percentile
}

// ParseQuery reads the JSON of a query. queryType of the DataQuery wins over the one in the JSON.
func ParseQuery(raw json.RawMessage, queryType string) (Query, error) {
	return parseQuery(raw, queryType, false)
}

// parseQuery: in an alert (alert true) a query with no type is the default of the editor for alerting: metrics,
// failed spans (src/datasource.ts, getDefaultQuery). Grafana's rule editor can send a query that holds only its refId.
func parseQuery(raw json.RawMessage, queryType string, alert bool) (Query, error) {
	var q Query
	if len(bytes.TrimSpace(raw)) > 0 {
		if err := json.Unmarshal(raw, &q); err != nil {
			return q, fmt.Errorf("the query cannot be read: %w", err)
		}
	}
	if queryType != "" {
		q.QueryType = queryType
	}
	if q.QueryType == "" && alert {
		q.QueryType = TypeMetrics
		if q.Metric == "" {
			q.Metric = "errors"
		}
	}
	if q.QueryType == "" {
		q.QueryType = TypeSearch
	}
	switch q.QueryType {
	case TypeSearch, TypeTraces, TypeTrace, TypeMetrics, TypeStats, TypeValues:
	default:
		return q, fmt.Errorf("unknown query type %q: use search, traces, trace, metrics, stats or values", q.QueryType)
	}
	if q.EditorMode == "" {
		q.EditorMode = ModeBuilder
	}
	return q, nil
}

// TimeRange in ms: from <= startedAt < to.
type TimeRange struct{ From, To int64 }

// NewTimeRange from Grafana's range. A span that starts at the last ms of the range is in it.
func NewTimeRange(from, to time.Time) TimeRange {
	return TimeRange{From: from.UnixMilli(), To: to.UnixMilli() + 1}
}

// The fields of a span filter that the builder sets from a StrList, in this order.
func (q *Query) spanFields() []struct {
	key  string
	vals StrList
} {
	return []struct {
		key  string
		vals StrList
	}{
		{"service", q.Service}, {"model", q.Model}, {"environment", q.Environment}, {"kind", q.Kind},
		{"name", q.Name}, {"userId", q.UserID}, {"sessionId", q.SessionID}, {"tag", q.Tag},
	}
}

// AttrValue reads the value of an attribute condition: `true`, `false` and a number are that type; a value in
// double quotes is the text inside them (so "42" with its quotes is the text 42); anything else is text. The
// filter matches by type: the text "1" does not match the number 1.
func AttrValue(s string) any {
	t := strings.TrimSpace(s)
	if len(t) >= 2 && t[0] == '"' && t[len(t)-1] == '"' {
		return t[1 : len(t)-1]
	}
	switch t {
	case "true":
		return true
	case "false":
		return false
	}
	if n, err := strconv.ParseInt(t, 10, 64); err == nil {
		return n
	}
	if f, err := strconv.ParseFloat(t, 64); err == nil && !math.IsInf(f, 0) && !math.IsNaN(f) {
		return f
	}
	return t
}

func (q *Query) text() (map[string]any, error) {
	t := strings.TrimSpace(q.Text)
	if t == "" {
		return nil, nil
	}
	mode := q.TextMode
	if mode == "" {
		mode = "words"
	}
	switch mode {
	case "words", "phrase", "contains", "prefix":
	default:
		return nil, fmt.Errorf("unknown text mode %q: use words, phrase, contains or prefix", mode)
	}
	return map[string]any{mode: t}, nil
}

func (q *Query) attributes() (map[string]any, error) {
	if len(q.Attributes) == 0 {
		return nil, nil
	}
	m := map[string]any{}
	for _, a := range q.Attributes {
		k := strings.TrimSpace(a.Key)
		if k == "" {
			continue
		}
		if _, dup := m[k]; dup {
			return nil, fmt.Errorf("the attribute %q is given twice: one value per attribute", k)
		}
		m[k] = AttrValue(a.Value)
	}
	if len(m) == 0 {
		return nil, nil
	}
	return m, nil
}

// cond adds one field condition to a filter: one value as the field, several as an `or` in `and`.
func cond(f map[string]any, key string, vals StrList) {
	switch len(vals) {
	case 0:
	case 1:
		f[key] = vals[0]
	default:
		or := make([]any, len(vals))
		for i, v := range vals {
			or[i] = map[string]any{key: v}
		}
		and, _ := f["and"].([]any)
		f["and"] = append(and, map[string]any{"or": or})
	}
}

// SpanFilter is the builder's filter as a Magpie span filter (every condition on one span), with no time range.
func (q *Query) SpanFilter() (map[string]any, error) {
	f := map[string]any{}
	for _, c := range q.spanFields() {
		cond(f, c.key, c.vals)
	}
	if q.ErrorsOnly {
		f["hasError"] = true
	}
	if q.RootOnly && q.StepsOnly {
		return nil, fmt.Errorf("choose \"root spans only\" or \"steps only\", not both")
	}
	if q.RootOnly {
		f["rootOnly"] = true
	}
	if q.StepsOnly {
		f["not"] = map[string]any{"rootOnly": true}
	}
	t, err := q.text()
	if err != nil {
		return nil, err
	}
	if t != nil {
		f["text"] = t
	}
	a, err := q.attributes()
	if err != nil {
		return nil, err
	}
	if a != nil {
		f["attributes"] = a
	}
	return f, nil
}

// TraceFilter is the builder's filter as a Magpie trace filter, with no time range. As in the viewer: service,
// environment, user, session, root name and tag are on the trace; model, kind, text and attributes each need some
// span of the trace (`anySpan`); "errors only" is a trace with a failed span.
func (q *Query) TraceFilter() (map[string]any, error) {
	f := map[string]any{}
	cond(f, "service", q.Service)
	cond(f, "environment", q.Environment)
	cond(f, "userId", q.UserID)
	cond(f, "sessionId", q.SessionID)
	cond(f, "name", q.Name)
	cond(f, "tag", q.Tag)
	if q.ErrorsOnly {
		f["hasError"] = true
	}
	var spans []any
	for _, c := range []struct {
		key  string
		vals StrList
	}{{"model", q.Model}, {"kind", q.Kind}} {
		switch len(c.vals) {
		case 0:
		case 1:
			spans = append(spans, map[string]any{c.key: c.vals[0]})
		default:
			or := make([]any, len(c.vals))
			for i, v := range c.vals {
				or[i] = map[string]any{c.key: v}
			}
			spans = append(spans, map[string]any{"or": or})
		}
	}
	t, err := q.text()
	if err != nil {
		return nil, err
	}
	if t != nil {
		spans = append(spans, map[string]any{"text": t})
	}
	a, err := q.attributes()
	if err != nil {
		return nil, err
	}
	if a != nil {
		spans = append(spans, map[string]any{"attributes": a})
	}
	if q.RootOnly || q.StepsOnly {
		// A trace filter has no rootOnly: the builder's switches are about spans. Say so rather than drop them.
		return nil, fmt.Errorf("\"root spans only\" and \"steps only\" are span conditions: they are not used by the traces and stats query types")
	}
	if len(spans) > 0 {
		f["anySpan"] = spans
	}
	if q.MinDurationMs != nil {
		if *q.MinDurationMs < 0 {
			return nil, fmt.Errorf("the minimum duration must be 0 or more")
		}
		f["durationMs"] = map[string]any{"min": uint64(math.Ceil(*q.MinDurationMs))}
	}
	if q.MinCostUsd != nil {
		if *q.MinCostUsd < 0 {
			return nil, fmt.Errorf("the minimum cost must be 0 or more")
		}
		f["costNanos"] = map[string]any{"min": usdToNanos(*q.MinCostUsd)}
	}
	return f, nil
}

// withTime puts the time range around a filter: {"from", "to", "and": [filter]}. A filter with no condition gives
// only the range. The filter's own from and to (code mode) still hold: both must hold.
func withTime(filter any, tr TimeRange) map[string]any {
	out := map[string]any{"from": tr.From, "to": tr.To}
	if m, ok := filter.(map[string]any); ok && len(m) == 0 {
		return out
	}
	if filter != nil {
		out["and"] = []any{filter}
	}
	return out
}

// parseRaw reads a code-mode body: a JSON object. Numbers stay exact (json.Number).
func parseRaw(raw string) (map[string]any, error) {
	raw = strings.TrimSpace(raw)
	if raw == "" {
		return map[string]any{}, nil
	}
	dec := json.NewDecoder(strings.NewReader(raw))
	dec.UseNumber()
	var v any
	if err := dec.Decode(&v); err != nil {
		return nil, fmt.Errorf("the body of code mode is not JSON: %w", err)
	}
	if dec.More() {
		return nil, fmt.Errorf("the body of code mode has more than one JSON value")
	}
	m, ok := v.(map[string]any)
	if !ok {
		return nil, fmt.Errorf("the body of code mode must be a JSON object ({...})")
	}
	return m, nil
}

// clampLimit: def when 0 or less, at most max.
func clampLimit(n, def, max int) int {
	if n <= 0 {
		return def
	}
	if n > max {
		return max
	}
	return n
}

// usdToNanos: whole nano-dollars, rounded up (a minimum must not let a smaller cost in), with the float error of a
// decimal input taken off first (0.001 x 1e9 is 1000000.0000000001).
func usdToNanos(usd float64) uint64 {
	n := usd * 1e9
	if r := math.Round(n); math.Abs(n-r) < 1e-3 {
		return uint64(r)
	}
	return uint64(math.Ceil(n))
}
