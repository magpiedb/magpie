package plugin

import (
	"bytes"
	"encoding/json"
	"strings"
	"unicode/utf8"
)

// Span is a span of the Magpie API (`span` in crates/server/docs/reference.md): the fields this plugin reads. Unknown
// fields (the readable `startedAtIso` and `costUsd` of later servers) are skipped: the plugin reads the raw fields,
// which every server since 0.1.0 sends.
type Span struct {
	TraceID            string          `json:"traceId"`
	SpanID             string          `json:"spanId"`
	ParentSpanID       *string         `json:"parentSpanId"`
	Name               string          `json:"name"`
	Kind               string          `json:"kind"`
	Model              *string         `json:"model"`
	UserID             *string         `json:"userId"`
	SessionID          *string         `json:"sessionId"`
	Service            *string         `json:"service"`
	Environment        *string         `json:"environment"`
	Tags               []string        `json:"tags"`
	StartedAt          int64           `json:"startedAt"`
	EndedAt            *int64          `json:"endedAt"`
	InputTokens        uint64          `json:"inputTokens"`
	OutputTokens       uint64          `json:"outputTokens"`
	Cost               *float64        `json:"cost"`
	InputCost          *float64        `json:"inputCost"`
	OutputCost         *float64        `json:"outputCost"`
	CacheReadTokens    uint64          `json:"cacheReadTokens"`
	CacheWriteTokens   uint64          `json:"cacheWriteTokens"`
	ReasoningTokens    uint64          `json:"reasoningTokens"`
	TimeToFirstTokenMs *uint64         `json:"timeToFirstTokenMs"`
	Status             string          `json:"status"`
	Error              *string         `json:"error"`
	Input              string          `json:"input"`
	Output             string          `json:"output"`
	Attributes         json.RawMessage `json:"attributes"`
	Events             json.RawMessage `json:"events"`
	// A light span of GET /v1/traces/:id/spans has hasError and no status.
	HasErrorField *bool `json:"hasError"`
}

// Failed is the rule of the engine: status error, or an error text.
func (s *Span) Failed() bool {
	if s.HasErrorField != nil {
		return *s.HasErrorField
	}
	return s.Status == "error" || (s.Error != nil && *s.Error != "")
}

// DurationMs: none while the span has not ended.
func (s *Span) DurationMs() *float64 {
	if s.EndedAt == nil {
		return nil
	}
	d := float64(*s.EndedAt - s.StartedAt)
	return &d
}

// TraceRef is a row of POST /v1/traces/find (`trace`).
type TraceRef struct {
	TraceID       string  `json:"traceId"`
	RootSpanID    string  `json:"rootSpanId"`
	StartedAt     int64   `json:"startedAt"`
	EndedAt       *int64  `json:"endedAt"`
	Name          *string `json:"name"`
	UserID        *string `json:"userId"`
	SessionID     *string `json:"sessionId"`
	SpanCount     uint64  `json:"spanCount"`
	ErrorCount    uint64  `json:"errorCount"`
	InputTokens   uint64  `json:"inputTokens"`
	OutputTokens  uint64  `json:"outputTokens"`
	CostNanos     uint64  `json:"costNanos"`
	InputPreview  *string `json:"inputPreview"`
	OutputPreview *string `json:"outputPreview"`
}

// TraceList is the answer of POST /v1/traces/find.
type TraceList struct {
	Count      uint64     `json:"count"`
	Traces     []TraceRef `json:"traces"`
	NextCursor *string    `json:"nextCursor"`
}

// SpanRef is a row of POST /v1/search.
type SpanRef struct {
	TraceID   string `json:"traceId"`
	SpanID    string `json:"spanId"`
	StartedAt int64  `json:"startedAt"`
}

// SpanList is the answer of POST /v1/search.
type SpanList struct {
	Spans      []SpanRef `json:"spans"`
	NextCursor *string   `json:"nextCursor"`
}

// GroupRow is a row of POST /v1/aggregate. Keys are a text, a number, true or false, or null.
type GroupRow struct {
	Key         any           `json:"key"`
	Key2        any           `json:"key2"`
	Count       uint64        `json:"count"`
	Sums        []json.Number `json:"sums"`
	Percentiles []*float64    `json:"percentiles"`
}

// Aggregate is the answer of POST /v1/aggregate.
type Aggregate struct {
	Rows []GroupRow `json:"rows"`
}

// Stats is the answer of POST /v1/traces/stats.
type Stats struct {
	Count         *uint64 `json:"count"`
	Scanned       uint64  `json:"scanned"`
	Complete      bool    `json:"complete"`
	Failed        uint64  `json:"failed"`
	Ended         uint64  `json:"ended"`
	DurationP50Ms *uint64 `json:"durationP50Ms"`
	DurationP95Ms *uint64 `json:"durationP95Ms"`
	InputTokens   uint64  `json:"inputTokens"`
	OutputTokens  uint64  `json:"outputTokens"`
	CostNanos     uint64  `json:"costNanos"`
	BucketMs      int64   `json:"bucketMs"`
	Buckets       []struct {
		At     int64  `json:"at"`
		Count  uint64 `json:"count"`
		Failed uint64 `json:"failed"`
		// The sums of the bar: not in magpie-server 0.1.0 (nil there).
		InputTokens  *uint64 `json:"inputTokens"`
		OutputTokens *uint64 `json:"outputTokens"`
		CostNanos    *uint64 `json:"costNanos"`
	} `json:"buckets"`
}

func decodeSpan(line []byte) (Span, error) {
	var s Span
	dec := json.NewDecoder(bytes.NewReader(line))
	dec.UseNumber()
	err := dec.Decode(&s)
	return s, err
}

// keyText is a group key as text: null is "", a number as JSON writes it.
func keyText(k any) (string, bool) {
	switch v := k.(type) {
	case nil:
		return "", false
	case string:
		return v, true
	case json.Number:
		return v.String(), true
	case bool:
		if v {
			return "true", true
		}
		return "false", true
	case float64:
		b, _ := json.Marshal(v)
		return string(b), true
	default:
		b, _ := json.Marshal(v)
		return string(b), true
	}
}

// cut keeps the first n characters of s, and says how much it left out.
func cut(s string, n int) string {
	if utf8.RuneCountInString(s) <= n {
		return s
	}
	r := []rune(s)
	return string(r[:n]) + "… (" + itoa(len(r)-n) + " more characters)"
}

// oneLine: the text with its line breaks and runs of spaces as one space, cut at n characters.
func oneLine(s string, n int) string {
	s = strings.Join(strings.Fields(s), " ")
	if utf8.RuneCountInString(s) <= n {
		return s
	}
	return string([]rune(s)[:n]) + "…"
}

func itoa(n int) string {
	b, _ := json.Marshal(n)
	return string(b)
}

func str(p *string) string {
	if p == nil {
		return ""
	}
	return *p
}

func nanosToUSD(n uint64) float64 { return float64(n) / 1e9 }
