package plugin

import (
	"encoding/json"
	"fmt"
	"net/url"
	"regexp"
	"strings"

	"github.com/grafana/grafana-plugin-sdk-go/backend"
)

// PluginID is the id of plugin.json.
const PluginID = "magpiedb-magpie-datasource"

// Settings of one data source. The API key lives in secureJsonData: Grafana stores it encrypted and gives it only
// to this backend, never to a browser.
type Settings struct {
	// URL of magpie-server's HTTP port, with no slash at the end: http://magpie:4318 (a path prefix is kept, for a
	// server behind a proxy).
	URL string
	// Tenant is sent as x-magpie-tenant. Only for a server with tenants: with --auth trusted-header it names the
	// tenant; with --auth keys the key names it, and a header with another tenant is refused (403).
	Tenant string
	// APIKey is sent as "Authorization: Bearer <key>". Empty: no header.
	APIKey string
}

type jsonData struct {
	Tenant string `json:"tenant"`
}

// The rule of magpie-server for a tenant id (crates/server/docs/reference.md, "Tenants").
var tenantRule = regexp.MustCompile(`^[a-z0-9_-]{1,64}$`)

// LoadSettings reads and checks the settings of a data source. Its errors say what to change.
func LoadSettings(s backend.DataSourceInstanceSettings) (Settings, error) {
	var jd jsonData
	if len(s.JSONData) > 0 {
		if err := json.Unmarshal(s.JSONData, &jd); err != nil {
			return Settings{}, fmt.Errorf("the settings of this data source cannot be read: %w", err)
		}
	}
	u, err := checkURL(s.URL)
	if err != nil {
		return Settings{}, err
	}
	tenant := strings.TrimSpace(jd.Tenant)
	if tenant != "" && !tenantRule.MatchString(tenant) {
		return Settings{}, fmt.Errorf("the tenant must be 1 to 64 characters of a-z, 0-9, _ and - (lower case only), as magpie-server takes it")
	}
	return Settings{URL: u, Tenant: tenant, APIKey: strings.TrimSpace(s.DecryptedSecureJSONData["apiKey"])}, nil
}

func checkURL(raw string) (string, error) {
	raw = strings.TrimSpace(raw)
	if raw == "" {
		return "", fmt.Errorf("the URL is empty: give the HTTP address of magpie-server, for example http://localhost:4318")
	}
	u, err := url.Parse(raw)
	if err != nil || (u.Scheme != "http" && u.Scheme != "https") || u.Host == "" {
		return "", fmt.Errorf("the URL must start with http:// or https:// and name a host, for example http://localhost:4318")
	}
	if u.RawQuery != "" || u.Fragment != "" {
		return "", fmt.Errorf("the URL must not have a query (?...) or a fragment (#...): give the address of the server only, for example http://localhost:4318")
	}
	if u.User != nil {
		return "", fmt.Errorf("the URL must not hold a user or a password: put the API key in the API key field")
	}
	return strings.TrimRight(u.String(), "/"), nil
}
