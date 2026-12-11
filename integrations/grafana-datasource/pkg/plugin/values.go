package plugin

import (
	"context"
	"fmt"
	"strings"

	"github.com/grafana/grafana-plugin-sdk-go/data"
)

const valuesDefaultLimit = 1000

// valueFields: the fields whose values magpie-server lists (`groupBy` field). service and environment are not
// among them: the server cannot group by them.
var valueFields = map[string]bool{"model": true, "kind": true, "name": true, "userId": true, "sessionId": true, "tag": true, "traceId": true}

// Value is a value of a field or attribute and its span count.
type Value struct {
	Value string `json:"value"`
	Count uint64 `json:"count"`
}

func valuesBody(q Query, tr TimeRange, limit int) (map[string]any, error) {
	var gb map[string]any
	switch {
	case strings.TrimSpace(q.Attribute) != "":
		gb = map[string]any{"attribute": strings.TrimSpace(q.Attribute)}
	case valueFields[q.Field]:
		gb = map[string]any{"field": q.Field}
	case q.Field == "service" || q.Field == "environment":
		return nil, fmt.Errorf("magpie-server cannot list the values of %s yet: it lists model, kind, name, userId, sessionId, tag, traceId or an attribute", q.Field)
	case q.Field == "":
		return nil, fmt.Errorf("choose a field or an attribute to list")
	default:
		return nil, fmt.Errorf("unknown field %q: use model, kind, name, userId, sessionId, tag, traceId or an attribute", q.Field)
	}
	f, err := q.SpanFilter()
	if err != nil {
		return nil, err
	}
	body := map[string]any{"filter": withTime(f, tr), "groupBy": gb, "sort": map[string]any{"by": "count", "order": "desc"},
		"limit": clampLimit(limit, valuesDefaultLimit, 10000)}
	if q.Q != "" {
		body["q"] = q.Q
	}
	return body, nil
}

// fetchValues: the values of a field or an attribute among the spans that match, most spans first. Spans with no
// value are left out.
func fetchValues(ctx context.Context, c *Client, q Query, tr TimeRange, limit int) ([]Value, error) {
	body, err := valuesBody(q, tr, limit)
	if err != nil {
		return nil, err
	}
	var agg Aggregate
	if err := c.Call(ctx, "POST", "/v1/aggregate", body, &agg); err != nil {
		return nil, withQHint(err, body)
	}
	out := make([]Value, 0, len(agg.Rows))
	for _, r := range agg.Rows {
		if t, ok := keyText(r.Key); ok {
			out = append(out, Value{Value: t, Count: r.Count})
		}
	}
	return out, nil
}

// runValues: the values as the frame of a query variable (fields text and value).
func (d *Datasource) runValues(ctx context.Context, c *Client, q Query, tr TimeRange) (data.Frames, error) {
	vals, err := fetchValues(ctx, c, q, tr, q.Limit)
	if err != nil {
		return nil, err
	}
	text := make([]string, len(vals))
	for i, v := range vals {
		text[i] = v.Value
	}
	return data.Frames{data.NewFrame("values", data.NewField("text", nil, text), data.NewField("value", nil, append([]string(nil), text...)))}, nil
}
