package plugin

import (
	"bufio"
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/http"
	"net/url"
	"strings"
)

// maxAnswerBytes is the largest answer read from magpie-server. A larger answer is an error, not a cut answer.
const maxAnswerBytes = 64 << 20

// Client calls the JSON API of one magpie-server (crates/server/docs/reference.md, "Query API").
type Client struct {
	base   string
	tenant string
	key    string
	http   *http.Client
}

// NewClient makes a client for the settings. hc carries Grafana's TLS, proxy and timeout options.
func NewClient(s Settings, hc *http.Client) *Client {
	return &Client{base: s.URL, tenant: s.Tenant, key: s.APIKey, http: hc}
}

// APIError is an answer of magpie-server that is not 2xx. Message is the server's own `error` text: the server never
// quotes a request in it (D262), so it holds no prompt and no key.
type APIError struct {
	Status  int
	Route   string
	Message string
}

func (e *APIError) Error() string {
	what := ""
	switch e.Status {
	case http.StatusUnauthorized:
		what = "refused the API key (401)"
	case http.StatusForbidden:
		what = "refused the request (403)"
	case http.StatusBadRequest:
		what = "refused the query (400)"
	case http.StatusNotFound:
		what = "found nothing there (404)"
	case http.StatusTooManyRequests, http.StatusServiceUnavailable:
		what = fmt.Sprintf("is busy (%d)", e.Status)
	default:
		what = fmt.Sprintf("answered %d", e.Status)
	}
	msg := fmt.Sprintf("magpie-server %s on %s", what, e.Route)
	if e.Message != "" {
		msg += ": " + e.Message
	}
	return msg
}

// NetError is a request that got no answer (a wrong URL, a server that is down, a TLS error).
type NetError struct {
	Base string
	Err  error
}

func (e *NetError) Error() string {
	return fmt.Sprintf("magpie-server cannot be reached at %s: %v", e.Base, e.Err)
}

func (e *NetError) Unwrap() error { return e.Err }

// plainNetError takes the cause out of a *url.Error, whose text repeats the method and the URL.
func plainNetError(err error) error {
	var ue *url.Error
	if errors.As(err, &ue) && ue.Err != nil {
		return ue.Err
	}
	return err
}

func (c *Client) request(ctx context.Context, method, path string, body any) (*http.Response, error) {
	var rd io.Reader
	if body != nil {
		b, err := json.Marshal(body)
		if err != nil {
			return nil, err
		}
		rd = bytes.NewReader(b)
	}
	req, err := http.NewRequestWithContext(ctx, method, c.base+path, rd)
	if err != nil {
		return nil, err
	}
	if body != nil {
		req.Header.Set("Content-Type", "application/json")
	}
	req.Header.Set("Accept", "application/json")
	if c.key != "" {
		req.Header.Set("Authorization", "Bearer "+c.key)
	}
	if c.tenant != "" {
		req.Header.Set("x-magpie-tenant", c.tenant)
	}
	res, err := c.http.Do(req)
	if err != nil {
		if ctx.Err() != nil {
			return nil, ctx.Err()
		}
		return nil, &NetError{Base: c.base, Err: plainNetError(err)}
	}
	if res.StatusCode/100 != 2 {
		defer res.Body.Close()
		return nil, readAPIError(res, routeOf(method, path))
	}
	return res, nil
}

// routeOf names the route of a path for a message: `GET /v1/traces/:id`, never the id itself.
func routeOf(method, path string) string {
	p := path
	if i := strings.IndexByte(p, '?'); i >= 0 {
		p = p[:i]
	}
	if strings.HasPrefix(p, "/v1/traces/") && !strings.HasPrefix(p, "/v1/traces/find") && !strings.HasPrefix(p, "/v1/traces/stats") {
		rest := strings.TrimPrefix(p, "/v1/traces/")
		parts := strings.Split(rest, "/")
		parts[0] = ":id"
		if len(parts) == 3 {
			parts[2] = ":spanId"
		}
		p = "/v1/traces/" + strings.Join(parts, "/")
	}
	return method + " " + p
}

func readAPIError(res *http.Response, route string) error {
	b, _ := io.ReadAll(io.LimitReader(res.Body, 64<<10))
	msg := ""
	var e struct {
		Error string `json:"error"`
	}
	if json.Unmarshal(b, &e) == nil && e.Error != "" {
		msg = e.Error
	} else if t := strings.TrimSpace(string(b)); t != "" && len(t) < 300 && !strings.ContainsAny(t, "<>") {
		// A plain line (for example the 503 of /healthz); never an HTML page of a proxy.
		msg = t
	}
	return &APIError{Status: res.StatusCode, Route: route, Message: msg}
}

// Call sends a request and reads its JSON answer into out.
func (c *Client) Call(ctx context.Context, method, path string, body, out any) error {
	res, err := c.request(ctx, method, path, body)
	if err != nil {
		return err
	}
	defer res.Body.Close()
	b, err := io.ReadAll(io.LimitReader(res.Body, maxAnswerBytes+1))
	if err != nil {
		return &NetError{Base: c.base, Err: err}
	}
	if len(b) > maxAnswerBytes {
		return fmt.Errorf("the answer of %s is larger than %d MiB: narrow the query (time range, filters, limit)", routeOf(method, path), maxAnswerBytes>>20)
	}
	if out == nil {
		return nil
	}
	dec := json.NewDecoder(bytes.NewReader(b))
	dec.UseNumber()
	if err := dec.Decode(out); err != nil {
		return &NotJSONError{Route: routeOf(method, path), Page: looksLikePage(res.Header.Get("Content-Type"), b), Err: err}
	}
	return nil
}

// NotJSONError: a 2xx answer that is not the JSON of magpie-server (a web page of another app, a proxy's page).
type NotJSONError struct {
	Route string
	// Page: the answer is HTML.
	Page bool
	Err  error
}

func (e *NotJSONError) Error() string {
	if e.Page {
		return fmt.Sprintf("the answer of %s is a web page, not the JSON of magpie-server", e.Route)
	}
	return fmt.Sprintf("the answer of %s is not the JSON of magpie-server: %v", e.Route, e.Err)
}

func (e *NotJSONError) Unwrap() error { return e.Err }

func looksLikePage(contentType string, b []byte) bool {
	if strings.Contains(strings.ToLower(contentType), "html") {
		return true
	}
	t := bytes.TrimSpace(b)
	return len(t) > 0 && t[0] == '<'
}

// Lines sends a request whose answer is JSON Lines (POST /v1/export) and calls each for every line, at most
// maxLines lines and maxAnswerBytes bytes. each returns false to stop.
func (c *Client) Lines(ctx context.Context, path string, body any, maxLines int, each func(line []byte) (bool, error)) error {
	res, err := c.request(ctx, http.MethodPost, path, body)
	if err != nil {
		return err
	}
	defer res.Body.Close()
	rd := io.LimitReader(res.Body, maxAnswerBytes)
	buf := bufio.NewReaderSize(rd, 1<<20)
	n := 0
	for {
		line, err := buf.ReadBytes('\n')
		if len(bytes.TrimSpace(line)) > 0 {
			n++
			more, e := each(line)
			if e != nil {
				return e
			}
			if !more || n >= maxLines {
				return nil
			}
		}
		if err == io.EOF {
			return nil
		}
		if err != nil {
			return &NetError{Base: c.base, Err: err}
		}
	}
}
