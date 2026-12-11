package plugin

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"net/http"
	"net/url"
	"sort"
	"strconv"
	"strings"

	"github.com/grafana/grafana-plugin-sdk-go/data"
)

const (
	// A trace with more spans than this is drawn from its light spans (no input, output, attributes, events).
	fullTraceSpans = 5000
	// The most spans drawn of one trace.
	maxTraceSpans = 50000
	// The text of a span in a tag of the trace view.
	tagTextChars = 20000
)

type kv struct {
	Key   string `json:"key"`
	Value any    `json:"value"`
}

type traceLog struct {
	Timestamp float64 `json:"timestamp"`
	Name      string  `json:"name,omitempty"`
	Fields    []kv    `json:"fields"`
}

// runTrace: one trace as the frame of Grafana's trace view (the fields of TraceSpanRow in @grafana/data, as the
// Tempo data source makes them), with the input and output, model, tokens and cost of each span as tags.
func (d *Datasource) runTrace(ctx context.Context, c *Client, q Query) (data.Frames, error) {
	id := strings.TrimSpace(q.TraceID)
	if id == "" {
		return nil, fmt.Errorf("give a trace id")
	}
	if len(id) > 256 {
		return nil, fmt.Errorf("a trace id is at most 256 characters")
	}
	path := "/v1/traces/" + url.PathEscape(id)
	var light struct {
		Count uint64 `json:"count"`
	}
	if err := c.Call(ctx, "GET", path+"/spans?limit=0", nil, &light); err != nil {
		return nil, err
	}
	if light.Count == 0 {
		return nil, fmt.Errorf("no trace with this id in the store")
	}
	var spans []Span
	var notices []data.Notice
	if light.Count <= fullTraceSpans {
		var full struct {
			Spans []Span `json:"spans"`
		}
		if err := c.Call(ctx, "GET", path, nil, &full); err != nil {
			var ae *APIError
			if errors.As(err, &ae) && ae.Status == http.StatusNotFound {
				return nil, fmt.Errorf("no trace with this id in the store")
			}
			return nil, err
		}
		spans = full.Spans
	} else {
		cursor := ""
		for len(spans) < maxTraceSpans {
			p := path + "/spans?limit=10000"
			if cursor != "" {
				p += "&cursor=" + url.QueryEscape(cursor)
			}
			var page struct {
				Spans      []Span  `json:"spans"`
				NextCursor *string `json:"nextCursor"`
			}
			if err := c.Call(ctx, "GET", p, nil, &page); err != nil {
				return nil, err
			}
			spans = append(spans, page.Spans...)
			if page.NextCursor == nil || len(page.Spans) == 0 {
				break
			}
			cursor = *page.NextCursor
		}
		if len(spans) > maxTraceSpans {
			spans = spans[:maxTraceSpans]
		}
		text := fmt.Sprintf("This trace has %d spans: above %d the trace view shows each span without its input, output, attributes and events.", light.Count, fullTraceSpans)
		if light.Count > uint64(len(spans)) {
			text += fmt.Sprintf(" It shows the first %d spans.", len(spans))
		}
		notices = append(notices, data.Notice{Severity: data.NoticeSeverityWarning, Text: text})
	}
	f, err := traceFrame(spans)
	if err != nil {
		return nil, err
	}
	f.AppendNotices(notices...)
	return data.Frames{f}, nil
}

func traceFrame(spans []Span) (*data.Frame, error) {
	f := data.NewFrame("Trace",
		data.NewField("traceID", nil, []string{}),
		data.NewField("spanID", nil, []string{}),
		data.NewField("parentSpanID", nil, []string{}),
		data.NewField("operationName", nil, []string{}),
		data.NewField("serviceName", nil, []string{}),
		data.NewField("kind", nil, []string{}),
		data.NewField("statusCode", nil, []int64{}),
		data.NewField("statusMessage", nil, []string{}),
		data.NewField("serviceTags", nil, []json.RawMessage{}),
		data.NewField("startTime", nil, []float64{}),
		data.NewField("duration", nil, []float64{}),
		data.NewField("logs", nil, []json.RawMessage{}),
		data.NewField("tags", nil, []json.RawMessage{}),
		data.NewField("warnings", nil, []json.RawMessage{}),
	)
	f.SetMeta(&data.FrameMeta{PreferredVisualization: data.VisTypeTrace})
	// The end of the trace, for a span that has not ended.
	var end int64
	for _, s := range spans {
		end = max(end, s.StartedAt)
		if s.EndedAt != nil {
			end = max(end, *s.EndedAt)
		}
	}
	for _, s := range spans {
		svc := str(s.Service)
		if svc == "" {
			svc = "(no service)"
		}
		serviceTags := []kv{}
		if s.Service != nil {
			serviceTags = append(serviceTags, kv{"service.name", *s.Service})
		}
		if s.Environment != nil {
			serviceTags = append(serviceTags, kv{"deployment.environment.name", *s.Environment})
		}
		var warnings []string
		dur := 0.0
		if s.EndedAt != nil {
			dur = float64(*s.EndedAt - s.StartedAt)
		} else {
			dur = float64(end - s.StartedAt)
			warnings = append(warnings, "This span has not ended: its bar goes to the end of the trace.")
		}
		status := int64(0)
		switch {
		case s.Failed():
			status = 2
		case s.Status == "ok":
			status = 1
		}
		tags, err := spanTags(s)
		if err != nil {
			return nil, err
		}
		logs, err := spanLogs(s.Events)
		if err != nil {
			return nil, err
		}
		f.AppendRow(s.TraceID, s.SpanID, str(s.ParentSpanID), s.Name, svc, s.Kind, status, str(s.Error),
			mustJSON(serviceTags), float64(s.StartedAt), dur, mustJSON(logs), mustJSON(tags), mustJSON(warnings))
	}
	return f, nil
}

func mustJSON(v any) json.RawMessage {
	b, err := json.Marshal(v)
	if err != nil {
		return json.RawMessage("null")
	}
	return b
}

// spanTags: the Magpie fields first (model, tokens, cost, input, output...), then every attribute by its dotted path.
func spanTags(s Span) ([]kv, error) {
	t := []kv{{"magpie.kind", s.Kind}}
	add := func(k string, v any) { t = append(t, kv{k, v}) }
	if s.Model != nil {
		add("model", *s.Model)
	}
	if s.InputTokens > 0 || s.OutputTokens > 0 {
		add("tokens.input", s.InputTokens)
		add("tokens.output", s.OutputTokens)
	}
	if s.CacheReadTokens > 0 {
		add("tokens.cache_read", s.CacheReadTokens)
	}
	if s.CacheWriteTokens > 0 {
		add("tokens.cache_write", s.CacheWriteTokens)
	}
	if s.ReasoningTokens > 0 {
		add("tokens.reasoning", s.ReasoningTokens)
	}
	if s.Cost != nil {
		add("cost.usd", strconv.FormatFloat(*s.Cost, 'f', -1, 64))
	}
	if s.InputCost != nil {
		add("cost.input_usd", strconv.FormatFloat(*s.InputCost, 'f', -1, 64))
	}
	if s.OutputCost != nil {
		add("cost.output_usd", strconv.FormatFloat(*s.OutputCost, 'f', -1, 64))
	}
	if s.TimeToFirstTokenMs != nil {
		add("time_to_first_token_ms", *s.TimeToFirstTokenMs)
	}
	if s.UserID != nil {
		add("user.id", *s.UserID)
	}
	if s.SessionID != nil {
		add("session.id", *s.SessionID)
	}
	if len(s.Tags) > 0 {
		add("tags", strings.Join(s.Tags, ", "))
	}
	if s.Failed() {
		add("error", true)
		if s.Error != nil {
			add("error.message", cut(*s.Error, tagTextChars))
		}
	}
	if s.Input != "" {
		add("input", cut(s.Input, tagTextChars))
	}
	if s.Output != "" {
		add("output", cut(s.Output, tagTextChars))
	}
	attrs, err := flatten(s.Attributes)
	if err != nil {
		return nil, err
	}
	return append(t, attrs...), nil
}

// flatten: an attributes object as dotted paths (`{"user": {"plan": "pro"}}` is `user.plan`), sorted; a list stays
// one JSON value.
func flatten(raw json.RawMessage) ([]kv, error) {
	if len(bytes.TrimSpace(raw)) == 0 || string(bytes.TrimSpace(raw)) == "null" {
		return nil, nil
	}
	dec := json.NewDecoder(bytes.NewReader(raw))
	dec.UseNumber()
	var v any
	if err := dec.Decode(&v); err != nil {
		return nil, fmt.Errorf("the attributes of a span cannot be read: %w", err)
	}
	var out []kv
	var walk func(prefix string, v any)
	walk = func(prefix string, v any) {
		switch x := v.(type) {
		case map[string]any:
			if len(x) == 0 && prefix != "" {
				out = append(out, kv{prefix, "{}"})
			}
			for k, c := range x {
				p := k
				if prefix != "" {
					p = prefix + "." + k
				}
				walk(p, c)
			}
		case []any:
			b, _ := json.Marshal(x)
			out = append(out, kv{prefix, cut(string(b), tagTextChars)})
		case string:
			out = append(out, kv{prefix, cut(x, tagTextChars)})
		case json.Number:
			out = append(out, kv{prefix, x.String()})
		default:
			out = append(out, kv{prefix, x})
		}
	}
	walk("", v)
	sort.SliceStable(out, func(i, j int) bool { return out[i].Key < out[j].Key })
	return out, nil
}

// spanLogs: the events of a span (`[{"name", "time", "attributes"}]`) as the logs of the trace view.
func spanLogs(raw json.RawMessage) ([]traceLog, error) {
	if len(bytes.TrimSpace(raw)) == 0 || string(bytes.TrimSpace(raw)) == "null" {
		return []traceLog{}, nil
	}
	var events []struct {
		Name       string          `json:"name"`
		Time       float64         `json:"time"`
		Attributes json.RawMessage `json:"attributes"`
	}
	if err := json.Unmarshal(raw, &events); err != nil {
		// Events of another shape (a span written by the library with free JSON): one log with the JSON.
		return []traceLog{{Name: "events", Fields: []kv{{"events", cut(string(raw), tagTextChars)}}}}, nil
	}
	out := make([]traceLog, 0, len(events))
	for _, e := range events {
		fields, err := flatten(e.Attributes)
		if err != nil {
			return nil, err
		}
		if fields == nil {
			fields = []kv{}
		}
		out = append(out, traceLog{Timestamp: e.Time, Name: e.Name, Fields: fields})
	}
	return out, nil
}
