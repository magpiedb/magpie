package plugin

import (
	"context"
	"encoding/json"
	"time"

	"github.com/grafana/grafana-plugin-sdk-go/data"
)

const (
	searchDefaultLimit = 100
	searchMaxLimit     = 1000
	// The text of a span in a row: the whole input and output up to this many characters each.
	rowTextChars = 2000
	// The text of a log line.
	lineTextChars = 300
)

// searchBodies: the body of POST /v1/search, and the span filter of the page (with the time range), for the export
// of the page's spans.
func searchBodies(q Query, tr TimeRange) (search map[string]any, filter any, err error) {
	if q.EditorMode == ModeCode {
		raw, err := parseRaw(q.RawBody)
		if err != nil {
			return nil, nil, err
		}
		raw["filter"] = withTime(raw["filter"], tr)
		if _, ok := raw["limit"]; !ok {
			raw["limit"] = searchDefaultLimit
		}
		return raw, raw["filter"], nil
	}
	f, err := q.SpanFilter()
	if err != nil {
		return nil, nil, err
	}
	body := map[string]any{
		"filter": withTime(f, tr),
		"sort":   "newest",
		"limit":  clampLimit(q.Limit, searchDefaultLimit, searchMaxLimit),
	}
	if q.Q != "" {
		body["q"] = q.Q
	}
	return body, body["filter"], nil
}

// runSearch: the spans that match, newest first, as one frame that Explore shows as logs and a table panel as rows.
// Two requests: POST /v1/search gives the page (ids and times), then POST /v1/export with the same filter, narrowed to
// the times of the page, gives those spans with every field. A span of the export that is not in the page is left
// out, so the frame holds exactly the page.
func (d *Datasource) runSearch(ctx context.Context, c *Client, q Query, tr TimeRange) (data.Frames, error) {
	body, filter, err := searchBodies(q, tr)
	if err != nil {
		return nil, err
	}
	var page SpanList
	if err := c.Call(ctx, "POST", "/v1/search", body, &page); err != nil {
		return nil, withQHint(err, body)
	}
	spans := make([]Span, 0, len(page.Spans))
	if len(page.Spans) > 0 {
		lo, hi := page.Spans[0].StartedAt, page.Spans[0].StartedAt
		want := make(map[[2]string]int, len(page.Spans))
		for i, r := range page.Spans {
			lo, hi = min(lo, r.StartedAt), max(hi, r.StartedAt)
			want[[2]string{r.TraceID, r.SpanID}] = i
		}
		export := map[string]any{"filter": map[string]any{"from": lo, "to": hi + 1, "and": []any{filter}}}
		if v, ok := body["q"]; ok {
			export["q"] = v
		}
		got := make([]*Span, len(page.Spans))
		err := c.Lines(ctx, "/v1/export", export, 4*len(page.Spans)+1000, func(line []byte) (bool, error) {
			s, err := decodeSpan(line)
			if err != nil {
				return false, err
			}
			if i, ok := want[[2]string{s.TraceID, s.SpanID}]; ok && got[i] == nil {
				got[i] = &s
			}
			return true, nil
		})
		if err != nil {
			return nil, withQHint(err, export)
		}
		for i, r := range page.Spans {
			if got[i] != nil {
				spans = append(spans, *got[i])
			} else {
				// Deleted between the two requests: keep the row with what the page knows.
				spans = append(spans, Span{TraceID: r.TraceID, SpanID: r.SpanID, StartedAt: r.StartedAt})
			}
		}
	}
	frame := d.spanFrame(spans)
	if page.NextCursor != nil {
		frame.AppendNotices(data.Notice{Severity: data.NoticeSeverityInfo, Text: "More spans match than the limit of this query: raise the limit or narrow the search."})
	}
	return data.Frames{frame}, nil
}

// spanFrame: one row per span. The names of the first five fields are those of Grafana's logs data frame
// (timestamp, body, severity, id, labels), so Explore shows the rows as log lines; the trace id opens the trace.
func (d *Datasource) spanFrame(spans []Span) *data.Frame {
	n := len(spans)
	ts := make([]time.Time, n)
	body := make([]string, n)
	sev := make([]string, n)
	ids := make([]string, n)
	labels := make([]json.RawMessage, n)
	traceIDs := make([]string, n)
	spanIDs := make([]string, n)
	names := make([]string, n)
	kinds := make([]string, n)
	models := make([]string, n)
	services := make([]string, n)
	durations := make([]*float64, n)
	inTok := make([]uint64, n)
	outTok := make([]uint64, n)
	costs := make([]*float64, n)
	errs := make([]string, n)
	inputs := make([]string, n)
	outputs := make([]string, n)
	for i, s := range spans {
		ts[i] = time.UnixMilli(s.StartedAt).UTC()
		line := s.Name
		if s.Input != "" || s.Output != "" {
			line += ": " + oneLine(s.Input, lineTextChars)
			if s.Output != "" {
				line += " → " + oneLine(s.Output, lineTextChars)
			}
		}
		if s.Error != nil && *s.Error != "" {
			line += " ✗ " + oneLine(*s.Error, lineTextChars)
		}
		body[i] = line
		if s.Failed() {
			sev[i] = "error"
		} else {
			sev[i] = "info"
		}
		ids[i] = s.TraceID + ":" + s.SpanID
		l := map[string]string{}
		for k, v := range map[string]string{"service": str(s.Service), "environment": str(s.Environment), "kind": s.Kind,
			"model": str(s.Model), "name": s.Name, "userId": str(s.UserID), "sessionId": str(s.SessionID)} {
			if v != "" {
				l[k] = v
			}
		}
		labels[i], _ = json.Marshal(l)
		traceIDs[i], spanIDs[i] = s.TraceID, s.SpanID
		names[i], kinds[i], models[i], services[i] = s.Name, s.Kind, str(s.Model), str(s.Service)
		durations[i] = s.DurationMs()
		inTok[i], outTok[i] = s.InputTokens, s.OutputTokens
		costs[i] = s.Cost
		errs[i] = str(s.Error)
		inputs[i], outputs[i] = cut(s.Input, rowTextChars), cut(s.Output, rowTextChars)
	}
	f := data.NewFrame("spans",
		data.NewField("timestamp", nil, ts).SetConfig(&data.FieldConfig{DisplayNameFromDS: "Time"}),
		data.NewField("body", nil, body).SetConfig(&data.FieldConfig{DisplayNameFromDS: "Span"}),
		data.NewField("severity", nil, sev).SetConfig(&data.FieldConfig{DisplayNameFromDS: "Level"}),
		data.NewField("id", nil, ids),
		data.NewField("labels", nil, labels),
		d.traceIDField(traceIDs),
		data.NewField("spanId", nil, spanIDs).SetConfig(&data.FieldConfig{DisplayNameFromDS: "Span ID"}),
		data.NewField("name", nil, names).SetConfig(&data.FieldConfig{DisplayNameFromDS: "Name"}),
		data.NewField("kind", nil, kinds).SetConfig(&data.FieldConfig{DisplayNameFromDS: "Kind"}),
		data.NewField("model", nil, models).SetConfig(&data.FieldConfig{DisplayNameFromDS: "Model"}),
		data.NewField("service", nil, services).SetConfig(&data.FieldConfig{DisplayNameFromDS: "Service"}),
		data.NewField("duration", nil, durations).SetConfig(&data.FieldConfig{DisplayNameFromDS: "Duration", Unit: "ms"}),
		data.NewField("inputTokens", nil, inTok).SetConfig(&data.FieldConfig{DisplayNameFromDS: "Input tokens", Unit: "short"}),
		data.NewField("outputTokens", nil, outTok).SetConfig(&data.FieldConfig{DisplayNameFromDS: "Output tokens", Unit: "short"}),
		data.NewField("cost", nil, costs).SetConfig(&data.FieldConfig{DisplayNameFromDS: "Cost", Unit: "currencyUSD", Decimals: uint16Ptr(6)}),
		data.NewField("error", nil, errs).SetConfig(&data.FieldConfig{DisplayNameFromDS: "Error"}),
		data.NewField("input", nil, inputs).SetConfig(&data.FieldConfig{DisplayNameFromDS: "Input"}),
		data.NewField("output", nil, outputs).SetConfig(&data.FieldConfig{DisplayNameFromDS: "Output"}),
	)
	f.SetMeta(&data.FrameMeta{Type: data.FrameTypeLogLines, TypeVersion: data.FrameTypeVersion{0, 0}, PreferredVisualization: data.VisTypeLogs})
	return f
}

// traceIDField: trace ids that open the trace in Grafana's trace view (an internal link to a query of type trace of
// this data source).
func (d *Datasource) traceIDField(ids []string) *data.Field {
	return data.NewField("traceId", nil, ids).SetConfig(&data.FieldConfig{
		DisplayNameFromDS: "Trace ID",
		Links: []data.DataLink{{
			Title: "Open the trace",
			Internal: &data.InternalDataLink{
				DatasourceUID:  d.uid,
				DatasourceName: d.name,
				Query:          map[string]any{"queryType": TypeTrace, "traceId": "${__value.raw}"},
			},
		}},
	})
}

func uint16Ptr(v uint16) *uint16 { return &v }
