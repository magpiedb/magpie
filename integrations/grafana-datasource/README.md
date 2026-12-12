# Magpie data source for Grafana

See the traces of your AI agents in Grafana: search prompts and answers, list traces with their cost and tokens, open a trace as a waterfall, and graph and alert on cost, tokens, errors and duration. The data comes from [Magpie](https://github.com/magpiedb/magpie), a trace store for AI agents (`magpie-server`).

Plugin id `magpiedb-magpie-datasource`. A backend plugin: queries run on Grafana's server, so the API key never reaches a browser, and alert rules work.

![The dashboard Magpie — Overview](https://raw.githubusercontent.com/magpiedb/magpie/main/integrations/grafana-datasource/src/img/screenshots/dashboard-overview.png)

## What you can do

| query type | what you get | panel |
|---|---|---|
| Search | The spans that match, newest first: input, output, model, tokens, cost, error. Each row links to its trace. | Logs (Explore), table |
| Traces | One row per trace: time, root name, service, models, duration, tokens, cost in USD, error; for a failed trace the failed step (the failed span where the failure started: one with no failed child) and its error text. The trace ID opens the trace view. Sort: newest, oldest, slowest, most expensive (exact, also over more than 1000 traces; when more than 1000 have one cost, the ones that cost more first, then the newest at that cost, with a notice). | Table |
| Trace | One trace as Grafana's waterfall. Each span has its model, tokens, cost, input and output as tags. | Trace (Explore, trace panel) |
| Metrics | A number over time: spans, cost, input/output tokens, failed spans, error rate, a percentile of duration, time to first token, cost or tokens of a span. Optional split by model, kind, name, user, session, tag, trace or an attribute: one series per value, and a `(none)` series for the spans with no value (left out when it is 0 everywhere). The bucket follows Grafana's interval. Format Table: the whole range, one row per value of the split (spans and the metric). | Time series, table, bar gauge, alert rules |
| Stats | Totals of the traces in the range: traces, failed traces, error rate, duration p50 and p95, tokens, cost, cost per trace, cost per 1k tokens, traces per minute; and traces, failed traces, error rate, tokens and cost per bar over time: at most 48 bars, or at most the panel's Max data points when it is lower (the number tiles ask for 25; tokens and cost per bar need a `magpie-server` after 0.1.0). "Compare with" (for example `1d`): also the cost of the same range that much earlier, and the change. Split by name: one row per root span name (the agent of a run) with its traces, tokens, cost, cost per trace and share of the cost. | Stat, table |

Every query type takes the filter builder (service, model, environment, kind, errors only; under "More filters": name, user, session, tag, text in the input or output, attributes, root spans only, steps only) and Grafana's time range. Search, Traces, Metrics and Stats also have a code mode: the raw JSON body of the Magpie API, started from the builder's body. A variable there is put in as the text of a JSON string (`"$model"`; a `"` in its value is escaped); `${model:json}` gives a JSON list.

The plugin also has:

- Template variables: the values of a field or an attribute (model, kind, name, user, session, tag, trace, or `user.plan`), most spans first.
- Three dashboards, with the same variables (data source, service, model, environment, and a search over prompts):
  - "Magpie — Overview", health first: runs, failed runs, error rate, p95 run time, tokens, cost; cost by model, error rate with an alert line, p95 and p50 run time; the failed and the slowest runs with trace links.
  - "Magpie — Cost", cost first: spend in the range, per run, per 1k tokens and against the same range yesterday; cost per hour by model; cost by agent with its share of the spend; the most expensive runs; tokens per hour.
  - "Magpie — On-call", on-call first: failed runs and error rate of the last 15 minutes (red or orange over the threshold), p95 run time, runs per minute; the failed runs, newest first, with the agent, the failed step, its error and a trace link; error rate with the alert line; failures by step; the slowest steps (p95) with their calls.

  An agent is the name of the root span of a run (`invoke_agent <agent>` in the OpenTelemetry GenAI names; the tables show the part after `invoke_agent `). A step is a span with a parent: the On-call dashboard shows `execute_tool <tool>` as `tool: <tool>` and `chat <model>` as `llm: <model>`. Service and environment are text boxes (commas give a list): `magpie-server` cannot list their values yet. The alert line is a fixed dashboard threshold, and no alert rule comes with the plugin. The error rate panels show a Stats query (failed runs / runs; a run fails when one of its spans failed); an alert rule takes a Metrics query, and no Metrics query gives that number (metric Error rate is failed spans / spans). For an alert on runs use Metrics, metric Error rate, Root spans only: the number of the panel when your agent marks the root span failed when a step fails, else lower. Set the dashed line to the threshold of that rule and link the rule to the panel: Grafana draws its state changes there.

  The number tiles stay dark: the number is grey until it passes its threshold, then it turns orange or red. Runs, failed runs, tokens and cost have a line of their bars under the number, and the number is the sum of that line; error rate, p95 run time, runs per minute and the cost ratios have no line (a rate or a percentile is not a sum of bars). The lines of tokens and cost need a `magpie-server` after 0.1.0; with 0.1.0 these tiles show the same number with no line. A tile shows its name and number at the top left and the line under them; it has no panel title, so its header (the (i) of the description and the menu) shows when you point at the tile.
- "Save & test" that says what is wrong: nothing listens, a TLS error, a refused or missing key, a tenant problem, or a server that is not `magpie-server`.

## Requirements

- Grafana 12.3.0 or newer (tested on 12.3.0 and 13.4.0).
- `magpie-server` 0.1.0 or newer. The search words box (`q`, the syntax of the Magpie viewer such as `refund model:gpt-4o is:error`) is not in 0.1.0: it comes with the next release. With 0.1.0 use the filters; a query with search words gets an error that says so.

## Install

The plugin is not signed and not in the Grafana catalog yet, so Grafana must be told to load it.

1. Build it (Node 24, Go 1.27 and [mage](https://magefile.org)):

   ```sh
   cd integrations/grafana-datasource
   npm ci && npm run build && mage -v
   ```

2. Copy `dist/` to Grafana's plugin folder as `magpiedb-magpie-datasource` (in the Grafana image: `/var/lib/grafana/plugins/magpiedb-magpie-datasource`).

3. Allow the unsigned plugin, in `grafana.ini`:

   ```ini
   [plugins]
   allow_loading_unsigned_plugins = magpiedb-magpie-datasource
   ```

   or with the variable `GF_PLUGINS_ALLOW_LOADING_UNSIGNED_PLUGINS=magpiedb-magpie-datasource`. Restart Grafana.

With Docker:

```sh
docker run -d -p 3000:3000 \
  -e GF_PLUGINS_ALLOW_LOADING_UNSIGNED_PLUGINS=magpiedb-magpie-datasource \
  -v "$PWD/dist:/var/lib/grafana/plugins/magpiedb-magpie-datasource:ro" \
  grafana/grafana:13.4.0
```

## Configure

Connections, Data sources, Add data source, Magpie:

| setting | what to put |
|---|---|
| URL | The HTTP address of `magpie-server` (port 4318 by default, not the gRPC port 4317). From Grafana in Docker, the host machine is `host.docker.internal`, not `127.0.0.1`: start the server with `--allowed-host host.docker.internal` too. |
| API key | For a server with `--auth keys`: a key with the `read` right, `magpie-server keygen --rights read`. Kept encrypted. |
| Tenant | Only for `--tenants-dir --auth trusted-header`: the tenant to read (lower case). With keys leave it empty: the key decides the tenant. |
| With CA certificate | For `https://` with a certificate of your own CA: paste the CA (PEM). |
| Timeout | Seconds to wait for an answer (default 30). |

Provisioning: [`provisioning/datasources/magpie.yaml`](https://github.com/magpiedb/magpie/blob/main/integrations/grafana-datasource/provisioning/datasources/magpie.yaml) (the key from the variable `MAGPIE_API_KEY`) and [`provisioning/dashboards/magpie.yaml`](https://github.com/magpiedb/magpie/blob/main/integrations/grafana-datasource/provisioning/dashboards/magpie.yaml) (the three dashboards from the plugin's folder).

## Examples

- Cost per model per hour: Metrics, metric Cost (USD), kind `model_generation`, split by Model, panel option "Min interval" `1h`.
- Failed tool calls in the last day: Search, kind `tool_call`, Errors only.
- The slowest runs of a service: Traces, service `checkout-api`, sort Slowest.
- An alert when runs fail: a new alert rule as it starts: Metrics, metric Failed spans, the last 10 minutes, Reduce Last, Threshold above 0. In an alert rule each series is one value, the metric over the whole time range of the rule (here: the failed spans of the last 10 minutes), so Reduce Last, Max and Sum give the same value. A code-mode query runs as written (with time buckets, Last is the newest bucket).
- A variable of models: a query variable, "Values of" Model. Turn on "Include All option" and set the custom all value to `*`: the plugin reads `*` as "any value", so All also keeps the spans with no model.

## Limits

| limit | value |
|---|---|
| Rows of Search and of Traces | 1000 at most (default 100 and 50) |
| Traces sorted Slowest | the traces above the p95 duration of the range, at most 1000 read, slowest first |
| A trace in the trace view | up to 5000 spans with input, output, attributes and events; above that each span without them (a warning says so), at most 50,000 spans |
| Buckets of a Metrics query | at most 11,000 in the range (a wider bucket is used) |
| Series of a split | 10 by default, at most 100 (the largest first) |
| Values of a variable | 1000 by default |
| Split or variable by service or environment | not possible yet: `magpie-server` groups by model, kind, name, user, session, tag, trace or an attribute |
| Stats with search words | not possible: `POST /v1/traces/stats` takes no `q` |
| Stats (Runs, Spend in range, Runs per minute and the other numbers) | of the newest 100,000 traces of the range when more match: `magpie-server` reads at most 100,000 per call (`crates/server/src/stats.rs`). A notice says so |
| The line of the Cost and Spend in range tiles | flat on Grafana 13 when the largest bar of the range costs under $0.005: Grafana rounds the line's range to the 2 decimals of the number (cents). The number stays right. Grafana 12.3 draws the line |
| An answer of `magpie-server` | at most 64 MiB (`pkg/plugin/client.go`): a larger answer is an error, not a cut table |

The Traces table asks the server more than once: one `POST /v1/traces/find`, one export of the root spans for the service and environment, and one sum per model for the models of each trace (2 + the number of models requests).

## Development

```sh
npm ci
npm run typecheck && npm run lint && npm run test:ci   # the editors (Jest)
go test ./pkg/...                                      # every query type: request body and frame (recorded answers)
mage -v                                                # the backend for every platform
npm run build                                          # the frontend
e2e/run.sh                                             # end to end: magpie-server + Grafana 13.4.0 and 12.3.0 in Docker
```

`e2e/run.sh` builds `magpie-server` from this checkout and the plugin, sends made-up traces, starts Grafana in Docker with the plugin loaded unsigned, checks every query type through `/api/ds/query` against the Magpie API, "Save & test" with a right and a wrong key, an alert rule, every panel query of the three dashboards against the numbers of the sent traces, and runs the Playwright tests in `tests/`. Containers are removed at the end.

The Go tests replay answers of a real `magpie-server` (`pkg/plugin/testdata/cassettes`). Record them again: start a server with API keys, send it `e2e/traffic.py --now-ms 1796898000000` (the tests' time range), then `MAGPIE_RECORD_URL=http://127.0.0.1:<port> MAGPIE_RECORD_KEY=<read key> go test ./pkg/... -run . -update`.

## License

Apache-2.0.
