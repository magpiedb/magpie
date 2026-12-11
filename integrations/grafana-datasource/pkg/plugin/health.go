package plugin

import (
	"context"
	"errors"
	"fmt"
	"net/http"
	"strings"

	"github.com/grafana/grafana-plugin-sdk-go/backend"
)

type version struct {
	Name         string `json:"name"`
	Version      string `json:"version"`
	StoreFormat  int    `json:"storeFormat"`
	GenaiMapping int    `json:"genaiMapping"`
}

type storage struct {
	Mode   string `json:"mode"`
	Spans  uint64 `json:"spans"`
	Traces uint64 `json:"traces"`
}

// CheckHealth is "Save & test": the server answers, it is magpie-server, the key may read, the tenant has a store.
// Each failure says what to change.
func (d *Datasource) CheckHealth(ctx context.Context, req *backend.CheckHealthRequest) (*backend.CheckHealthResult, error) {
	fail := func(msg string) (*backend.CheckHealthResult, error) {
		return &backend.CheckHealthResult{Status: backend.HealthStatusError, Message: msg}, nil
	}
	if d.settingsErr != nil {
		return fail(d.settingsErr.Error())
	}
	c := d.client
	// 1. The server answers. /healthz needs no key.
	var healthNote string
	if err := c.Call(ctx, "GET", "/healthz", nil, nil); err != nil {
		var ne *NetError
		var ae *APIError
		switch {
		case errors.As(err, &ne):
			return fail(netHint(d.settings.URL, ne))
		case errors.As(err, &ae) && ae.Status == http.StatusServiceUnavailable && strings.HasPrefix(ae.Message, "writes are refused"):
			// Queries still answer when writes are refused (a nearly full disk).
			healthNote = " Note: the server says \"" + ae.Message + "\": queries work, new traces are not stored."
		case errors.As(err, &ae) && ae.Status == http.StatusForbidden && strings.HasPrefix(ae.Message, "HOST_NOT_ALLOWED"):
			return fail(fmt.Sprintf("magpie-server refuses the host name of %s: with no API keys it answers only to localhost, IP addresses and the names of --allowed-host. Start it with --allowed-host <the host of this URL>, or with API keys.", d.settings.URL))
		case errors.As(err, &ae) && ae.Status == http.StatusNotFound:
			return fail(fmt.Sprintf("%s answers, but it is not magpie-server: GET /healthz is 404. Check the URL: the HTTP port of magpie-server (default 4318), not its gRPC port (4317), and not the viewer's page.", d.settings.URL))
		default:
			return fail(fmt.Sprintf("%s answers, but not as magpie-server: %v", d.settings.URL, err))
		}
	}
	// 2. It is magpie-server, and the key may read.
	var v version
	if err := c.Call(ctx, "GET", "/v1/version", nil, &v); err != nil {
		var ae *APIError
		if errors.As(err, &ae) {
			switch ae.Status {
			case http.StatusUnauthorized:
				if d.settings.APIKey == "" {
					return fail("magpie-server asks for an API key (it runs with --auth keys): add a key with the read right (magpie-server keygen --tenant <tenant> --rights read).")
				}
				msg := "magpie-server refused the API key (401)"
				if ae.Message != "" {
					msg += ": " + ae.Message
				}
				return fail(msg + ". Check the key, or make a new one: magpie-server keygen --tenant <tenant> --rights read.")
			case http.StatusForbidden:
				msg := "magpie-server refused the request (403)"
				if ae.Message != "" {
					msg += ": " + ae.Message
				}
				if d.settings.Tenant != "" {
					msg += ". With API keys, the tenant comes from the key: leave the tenant empty, or set the key's own tenant."
				} else {
					msg += ". The key needs the read right."
				}
				return fail(msg)
			case http.StatusNotFound:
				return fail(fmt.Sprintf("%s answers GET /healthz, but GET /v1/version is 404: it is not magpie-server, or a version before 0.1.0.", d.settings.URL))
			}
		}
		var nj *NotJSONError
		if errors.As(err, &nj) {
			what := "an answer that is not magpie-server's JSON"
			if nj.Page {
				what = "a web page"
			}
			return fail(fmt.Sprintf("%s answers, but it is not magpie-server: GET /v1/version gives %s. Use the HTTP port of magpie-server (port 4318 by default); behind a proxy, check that it passes /v1/ to magpie-server.", d.settings.URL, what))
		}
		return fail(fmt.Sprintf("GET /v1/version failed: %v", err))
	}
	if v.Name != "magpie-server" {
		return fail(fmt.Sprintf("%s answers, but it is not magpie-server: GET /v1/version does not name it.", d.settings.URL))
	}
	// 3. The store of the tenant: a query route, with the tenant header.
	var st storage
	if err := c.Call(ctx, "GET", "/v1/storage", nil, &st); err != nil {
		var ae *APIError
		if errors.As(err, &ae) {
			switch {
			case ae.Status == http.StatusBadRequest && d.settings.Tenant == "":
				return fail("magpie-server runs with tenants (--auth trusted-header) and needs the tenant of each request: set the tenant in these settings. Server: " + ae.Message)
			case ae.Status == http.StatusBadRequest:
				return fail("magpie-server refused the tenant: " + ae.Message + ". A server with one store (--dir) and no keys takes no tenant: leave it empty.")
			case ae.Status == http.StatusNotFound && d.settings.Tenant != "":
				return &backend.CheckHealthResult{Status: backend.HealthStatusOk,
					Message: fmt.Sprintf("Connected to magpie-server %s. The tenant %q has no store yet: it is made when the first traces for it arrive.%s", v.Version, d.settings.Tenant, healthNote)}, nil
			}
		}
		return fail(fmt.Sprintf("GET /v1/storage failed: %v", err))
	}
	where := ""
	if d.settings.Tenant != "" {
		where = fmt.Sprintf(" (tenant %s)", d.settings.Tenant)
	}
	return &backend.CheckHealthResult{
		Status:  backend.HealthStatusOk,
		Message: fmt.Sprintf("Connected to magpie-server %s: %d traces, %d spans in the store%s.%s", v.Version, st.Traces, st.Spans, where, healthNote),
	}, nil
}

func netHint(base string, ne *NetError) string {
	msg := ne.Error()
	text := strings.ToLower(ne.Err.Error())
	switch {
	case strings.Contains(text, "certificate") || strings.Contains(text, "x509") || strings.Contains(text, "tls"):
		msg += ". A TLS error: for a server certificate signed by your own CA, turn on \"With CA certificate\" and paste the CA."
	case strings.Contains(text, "malformed http response") || strings.Contains(text, "http/0.9"):
		msg += ". The server may speak HTTPS: start the URL with https://."
	case strings.Contains(text, "refused"):
		msg += ". Nothing listens there: check the host and the port (magpie-server's HTTP port is 4318 by default). From Grafana in Docker, 127.0.0.1 is the container itself."
	case strings.Contains(text, "no such host"):
		msg += ". The host name is not known to Grafana's machine."
	case strings.Contains(text, "deadline") || strings.Contains(text, "timeout"):
		msg += ". No answer in time: check the address, a firewall, or raise the timeout."
	}
	return msg
}
