package plugin

// A fake magpie-server for the tests: it answers each request with the answer that the real server gave to the same
// request (a "cassette" file in testdata/cassettes), and fails the test on a request it has no answer for.
//
// The answers were recorded from a real magpie-server (this repo's build) holding the made-up traces of
// e2e/traffic.py --now-ms 1796898000000. To record them again:
//
//	MAGPIE_RECORD_URL=http://127.0.0.1:<port> MAGPIE_RECORD_KEY=<read key> go test ./pkg/... -run . -update
//
// -update also writes the golden frames (testdata/*.jsonc, *.golden.jsonc).

import (
	"bytes"
	"encoding/json"
	"flag"
	"io"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"sort"
	"strings"
	"sync"
	"testing"
)

var update = flag.Bool("update", false, "record the answers of a real server (MAGPIE_RECORD_URL) and write the golden frames")

type exchange struct {
	Method string          `json:"method"`
	Path   string          `json:"path"`
	Body   json.RawMessage `json:"body,omitempty"`
	Status int             `json:"status"`
	Answer string          `json:"answer"`
}

type fakeServer struct {
	*httptest.Server
	t        *testing.T
	file     string
	mu       sync.Mutex
	recorded []exchange
	seen     []exchange // every request, in order of arrival
	replay   map[string]exchange
	upstream string
	key      string
}

// canonical JSON: keys sorted, no spaces; "" for no body.
func canonical(b []byte) string {
	if len(bytes.TrimSpace(b)) == 0 {
		return ""
	}
	dec := json.NewDecoder(bytes.NewReader(b))
	dec.UseNumber()
	var v any
	if err := dec.Decode(&v); err != nil {
		return "INVALID:" + string(b)
	}
	out, _ := json.Marshal(v)
	return string(out)
}

func exKey(method, path string, body []byte) string {
	return method + " " + path + " " + canonical(body)
}

// newCassette starts the fake server for cassette `name`. With -update and MAGPIE_RECORD_URL it forwards every
// request to that server and records the answers.
func newCassette(t *testing.T, name string) *fakeServer {
	t.Helper()
	f := &fakeServer{t: t, file: filepath.Join("testdata", "cassettes", name+".json"), replay: map[string]exchange{}}
	if *update && os.Getenv("MAGPIE_RECORD_URL") != "" {
		f.upstream = strings.TrimRight(os.Getenv("MAGPIE_RECORD_URL"), "/")
		f.key = os.Getenv("MAGPIE_RECORD_KEY")
	} else {
		b, err := os.ReadFile(f.file)
		if err != nil {
			t.Fatalf("no cassette %s (record it with -update and MAGPIE_RECORD_URL): %v", f.file, err)
		}
		var exs []exchange
		if err := json.Unmarshal(b, &exs); err != nil {
			t.Fatal(err)
		}
		for _, e := range exs {
			f.replay[exKey(e.Method, e.Path, e.Body)] = e
		}
	}
	f.Server = httptest.NewServer(http.HandlerFunc(f.serve))
	t.Cleanup(func() {
		f.Close()
		if f.upstream != "" {
			sort.Slice(f.recorded, func(i, j int) bool {
				return exKey(f.recorded[i].Method, f.recorded[i].Path, f.recorded[i].Body) < exKey(f.recorded[j].Method, f.recorded[j].Path, f.recorded[j].Body)
			})
			b, _ := json.MarshalIndent(f.recorded, "", "  ")
			_ = os.MkdirAll(filepath.Dir(f.file), 0o755)
			if err := os.WriteFile(f.file, append(b, '\n'), 0o644); err != nil {
				t.Error(err)
			}
		}
	})
	return f
}

func (f *fakeServer) serve(w http.ResponseWriter, r *http.Request) {
	body, _ := io.ReadAll(r.Body)
	path := r.URL.RequestURI()
	var bodyJSON json.RawMessage
	if c := canonical(body); c != "" {
		bodyJSON = json.RawMessage(c)
	}
	f.mu.Lock()
	f.seen = append(f.seen, exchange{Method: r.Method, Path: path, Body: bodyJSON})
	f.mu.Unlock()
	if f.upstream != "" {
		req, _ := http.NewRequest(r.Method, f.upstream+path, bytes.NewReader(body))
		req.Header = r.Header.Clone()
		// The tests send the key mgp_test; it stands for the real key. Any other key (a wrong one) goes as it is.
		if f.key != "" && r.Header.Get("Authorization") == "Bearer mgp_test" {
			req.Header.Set("Authorization", "Bearer "+f.key)
		}
		res, err := http.DefaultClient.Do(req)
		if err != nil {
			f.t.Errorf("record: %v", err)
			w.WriteHeader(599)
			return
		}
		ans, _ := io.ReadAll(res.Body)
		res.Body.Close()
		f.mu.Lock()
		f.recorded = append(f.recorded, exchange{Method: r.Method, Path: path, Body: bodyJSON, Status: res.StatusCode, Answer: string(ans)})
		f.mu.Unlock()
		w.Header().Set("Content-Type", res.Header.Get("Content-Type"))
		w.WriteHeader(res.StatusCode)
		_, _ = w.Write(ans)
		return
	}
	e, ok := f.replay[exKey(r.Method, path, body)]
	if !ok {
		f.t.Errorf("the plugin sent a request with no recorded answer: %s %s %s", r.Method, path, canonical(body))
		w.WriteHeader(599)
		return
	}
	w.WriteHeader(e.Status)
	_, _ = io.WriteString(w, e.Answer)
}

// bodiesOf: the canonical bodies the plugin sent to a route, in order of arrival.
func (f *fakeServer) bodiesOf(method, path string) []string {
	f.mu.Lock()
	defer f.mu.Unlock()
	var out []string
	for _, e := range f.seen {
		if e.Method == method && e.Path == path {
			out = append(out, string(e.Body))
		}
	}
	return out
}

// requests: every request, as "METHOD path".
func (f *fakeServer) requests() []string {
	f.mu.Lock()
	defer f.mu.Unlock()
	var out []string
	for _, e := range f.seen {
		out = append(out, e.Method+" "+e.Path)
	}
	return out
}
