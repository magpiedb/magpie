# Work on the plugin

The user pages: [`README.md`](README.md) and [the Grafana guide](../../docs-site/guides/grafana.mdx). Facts for a change: [`AGENTS.md`](AGENTS.md).

## Build and test

```sh
npm ci
npm run typecheck && npm run lint && npm run test:ci   # the editors (Jest)
go test ./pkg/...                                      # every query type: request body and frame (recorded answers)
GOFLAGS=-trimpath mage -v                              # the backend for every platform, without the folder names of this computer
npm run build                                          # the frontend
e2e/run.sh                                             # end to end: magpie-server + Grafana 13.4.0 and 12.3.0 in Docker
```

Before a package goes to Grafana, the two checks their catalog runs on it (0.1.0 got warnings from both):

```sh
go run github.com/securego/gosec/v2/cmd/gosec@latest -quiet -severity high ./pkg/...
GOTOOLCHAIN=$(go mod edit -json | python3 -c 'import json,sys; print(json.load(sys.stdin)["Toolchain"])') go run golang.org/x/vuln/cmd/govulncheck@latest ./...
```

`govulncheck` must be built with the Go of the `toolchain` line of `go.mod` (the second line does it): built with an older Go it cannot read the packages.

Grafana runs its scan with its own Go and `GOTOOLCHAIN=local`. The `go` line of `go.mod` must not be newer than that Go, or the submission fails. A newer Go for the build goes in the `toolchain` line (`go mod edit -toolchain=go1.27.5`).

`e2e/run.sh` builds `magpie-server` from this checkout and the plugin, sends made-up traces, and starts Grafana in Docker with the plugin loaded unsigned. Then it checks:

- every query type, through `/api/ds/query`, against the Magpie API
- "Save & test" with a right and a wrong key
- an alert rule
- every panel query of the three dashboards, against the numbers of the sent traces
- the Playwright tests in `tests/`

It removes the containers at the end.

The Go tests replay answers of a real `magpie-server` (`pkg/plugin/testdata/cassettes`). Record them again: start a server with API keys, send it `e2e/traffic.py --now-ms 1796898000000` (the tests' time range), then `MAGPIE_RECORD_URL=http://127.0.0.1:<port> MAGPIE_RECORD_KEY=<read key> go test ./pkg/... -run . -update`.

## Try it with sample runs

`docker compose up` starts Grafana with the plugin of `dist/`, and a `magpie-server` with made-up agent runs. Build the plugin first. Then open <http://localhost:3000/dashboards> (no login).
