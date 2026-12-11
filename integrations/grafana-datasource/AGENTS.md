# integrations/grafana-datasource: the Grafana data source

Read the root `AGENTS.md` first. The user facts: `README.md` here and `docs-site/guides/grafana.mdx` (change both together). The Magpie API it calls: `crates/server/README.md`, "Query API".

```
src/            frontend (React, stock @grafana/ui): editors, datasource.ts, plugin.json, dashboards/agent-traces.json
pkg/plugin/     backend (Go, grafana-plugin-sdk-go): every query runs here; health.go is "Save & test"
e2e/            run.sh (the whole end-to-end test), checks.py, traffic.py (made-up traces), provisioning for the test
tests/          Playwright tests (@grafana/plugin-e2e), run by e2e/run.sh
provisioning/   the provisioning examples (data source, dashboard)
.config/        managed by @grafana/create-plugin: never edit it
```

## Verified facts (2026-12-11)

- Scaffold: `@grafana/create-plugin` 10.2.2. Builds: webpack with `.config/` (`npm run build`), mage with the SDK's targets (`mage -v`: every platform; `mage build:linuxARM64` for Docker on this Mac). Go: Homebrew's go 1.27.3, the same as the `go` line of `go.mod`. `grafana-plugin-sdk-go` v0.303.3. `@grafana/*` 13.2.4, React 19.
- `grafanaDependency` is `>=12.3.0`: the bundle leaves `react/jsx-runtime` to Grafana (`.config/bundler/externals.ts`), which Grafana gives plugins since 12.3 (Tempo declares `>=12.3.0-0` too). `e2e/run.sh` tests 12.3.0 and 13.4.0.
- The plugin version (`package.json`, 0.1.0) is its own: not the one version line of `docs/RELEASE.md`.
- The backend sends only what `magpie-server` 0.1.0 reads: times as ms numbers, raw fields (`costNanos`, `startedAt`). Only the search words (`q`) need the next release; a 400 "unknown field" on a query with `q` gets a hint (`withQHint`). Filters are strict JSON on the server: an unknown field is a 400.
- `Query` in `pkg/plugin/query.go` and `MagpieQuery` in `src/types.ts` are one shape: change both. A list field takes one value or a list (`StrList`); a list is an `or`.
- `magpie-server` cannot group by `service` or `environment` (not in `StrField`, `crates/core/src/query.rs`): no split and no variable by them. The trace summary has no service or model: the Traces table adds them with an export of the root spans and one sum per model (2 + M requests).
- Display names of the frames are used by the dashboard (the stat panel's field regex, the tables' organize transform). Change a display name: change `src/dashboards/agent-traces.json` (made by `scripts/gen-dashboard.py`: change the script, then run it) and the Playwright tests.
- A query with no type runs as the editor shows it: the default of the place (`getDefaultQuery`). The frontend fills it in `DataSource.query`; an alert runs on the backend, which takes an empty query with the header `FromAlert` as metrics, failed spans (`parseQuery`). Grafana 13.4's rule editor can send only `{"refId":"A"}` while its editor shows the default (seen in `tests/alerting.spec.ts`).
- An alert (header `FromAlert`, set by Grafana on every rule evaluation and preview, `eval.go`) gets one point per series for a builder metric: `groupBy` `"all"` or the split key, no time buckets (`runMetrics`). Grafana runs a rule with a 1 s interval and its default Reduce is Last: with buckets, Last was the newest second (0) and the default rule never fired (seen in `e2e/checks.py`). Panels keep their buckets; code mode is sent as written.
- A text box runs the query on Enter, and on blur only when the query is not the one of the last run (`data.request`): a second run redraws the trace view and closes the open span.
- The messages of "Save & test" are checked by `e2e/checks.py` and `tests/configEditor.spec.ts`.
- A multi-value variable is sent as a list (`datasource.ts`, `interpolateList`, the `json` format). The custom all value `*` means no filter (`ANY_VALUE`), so "All" keeps the spans with no value.
- `@grafana/ui` is Grafana's own copy at run time (an external of the bundle), not the 13.2.4 of the tests. Grafana 12.3's `Combobox` reads no `aria-label`: it gets its name from the `InlineField` label only when it has an `id` (`getChildId`). Every `Combobox` here has an `id` (`useId`); only the 12.3 e2e shows a miss.
- Grafana's `Combobox` draws its options in a virtual list that reads `clientHeight`/`clientWidth`: jsdom gives 0, so the editor tests call `giveElementsASize()` (`src/testUtils.ts`). One test file alone (`npx jest <file>`) does not exit (the scaffold's MessageChannel): add `--forceExit`.
- Go tests replay answers recorded from a real `magpie-server` (`pkg/plugin/testdata/cassettes`, the traces of `e2e/traffic.py --now-ms 1796898000000`); `-update` without `MAGPIE_RECORD_URL` rewrites only the golden frames.
- `e2e/run.sh`: the servers bind `127.0.0.1:0` (the port is read from the start line) with `--allowed-host host.docker.internal`; Grafana in Docker reaches them as `host.docker.internal`. It removes its containers and stops its servers on exit. Run it alone: no timed benchmark at the same time.
- Never commit `dist/`, `node_modules/`, a zip or `playwright/.auth` (`.gitignore`). The plugin is not signed: signing and the catalog are Anurag's (the steps are in `docs/PLAN.md`, the G-NEW decisions).
