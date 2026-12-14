# Magpie data source for Grafana

See the traces of your AI agents in Grafana: search prompts and answers, list traces with their cost and tokens, open a trace as a waterfall, and graph and alert on cost, tokens, errors and duration. The data comes from [Magpie](https://github.com/magpiedb/magpie), a trace store for AI agents (`magpie-server`).

Plugin id `magpiedb-magpie-datasource`. A backend plugin: queries run on Grafana's server, so the API key never reaches a browser, and alert rules work.

![The dashboard Magpie — Overview](https://raw.githubusercontent.com/magpiedb/magpie/main/integrations/grafana-datasource/src/img/screenshots/dashboard-overview.png)

## What you can do

| query type | what you get | panel |
|---|---|---|
| Search | The spans that match, newest first: input, output, model, tokens, cost, error. Each row links to its trace. | Logs (Explore), table |
| Traces | One row per trace: time, root name, service, models, duration, tokens, cost in USD, error, and the failed step of a failed trace. Sort: newest, oldest, slowest, most expensive. | Table |
| Trace | One trace as Grafana's waterfall. Each span has its model, tokens, cost, input and output as tags. | Trace (Explore, trace panel) |
| Metrics | A number over time: spans, cost, input or output tokens, failed spans, error rate, or a percentile of duration, time to first token, cost or tokens of a span. | Time series, table, bar gauge, alert rules |
| Stats | Totals of the traces in the range, the same per bar over time, or one row per agent. | Stat, table |

### Filters and code mode

Every query type takes Grafana's time range and the filter builder: service, model, environment, kind, errors only. "More filters" adds name, user, session, tag, text in the input or output, attributes, root spans only and steps only.

Search, Traces, Metrics and Stats also have a code mode: the raw JSON body of the Magpie API, started from the builder's body. A variable there goes in as the text of a JSON string: write `"$model"` (a `"` in its value is escaped). `${model:json}` gives a JSON list.

### Traces

- The trace ID opens the trace view.
- The failed step is the failed span where the failure started: one with no failed child. The row has its error text too.
- "Most expensive" is exact, also over more than 1000 traces. When more than 1000 have one cost, the ones that cost more come first, then the newest at that cost, with a notice.

### Metrics

- Split by model, kind, name, user, session, tag, trace or an attribute gives one series per value. The spans with no value make a `(none)` series, left out when it is 0 everywhere.
- The bucket follows Grafana's interval.
- Format Table gives the whole range: one row per value of the split, with its spans and the metric.

### Stats

- Totals: traces, failed traces, error rate, duration p50 and p95, tokens, cost, cost per trace, cost per 1k tokens, traces per minute.
- Per bar over time: traces, failed traces, error rate, tokens and cost. At most 48 bars, or the panel's Max data points when that is lower (the number tiles ask for 25). Tokens and cost per bar need `magpie-server` 0.2.0 or newer.
- "Compare with" (for example `1d`) adds the cost of the same range that much earlier, and the change.
- Split by name gives one row per root span name (the agent of a run): its traces, tokens, cost, cost per trace and share of the cost.

### Variables and the connection test

- A template variable lists the values of a field or an attribute (model, kind, name, user, session, tag, trace, or `user.plan`), most spans first.
- "Save & test" says what is wrong: nothing listens, a TLS error, a refused or missing key, a tenant problem, or a server that is not `magpie-server`.

## The three dashboards

All three have the same variables: data source, service, model, environment, and a search over prompts.

| dashboard | what it shows first | then |
|---|---|---|
| "Magpie — Overview" | Health: runs, failed runs, error rate, p95 run time, tokens, cost. | Cost by model; error rate with an alert line; p95 and p50 run time; the failed and the slowest runs with trace links. |
| "Magpie — Cost" | Cost: spend in the range, per run, per 1k tokens and against the same range yesterday. | Cost per hour by model; cost by agent with its share of the spend; the most expensive runs; tokens per hour. |
| "Magpie — On-call" | The last 15 minutes: failed runs and error rate (red or orange over the threshold), p95 run time, runs per minute. | The failed runs, newest first, with the agent, the failed step, its error and a trace link; error rate with the alert line; failures by step; the slowest steps (p95) with their calls. |

- **An agent** is the name of the root span of a run: `invoke_agent <agent>` in the OpenTelemetry GenAI names. The tables show the part after `invoke_agent `.
- **A step** is a span with a parent. The On-call dashboard shows `execute_tool <tool>` as `tool: <tool>` and `chat <model>` as `llm: <model>`.
- **Service and environment** are text boxes (commas give a list): `magpie-server` cannot list their values yet.

### The alert line

The alert line is a fixed threshold of the dashboard. No alert rule comes with the plugin.

The error rate panels show failed runs divided by runs (a Stats query). A run fails when one of its spans failed. An alert rule takes a Metrics query, and no Metrics query gives that number: its Error rate is failed spans divided by spans.

For an alert on runs:

1. Make a rule with Metrics, metric Error rate, Root spans only. It gives the number of the panel when your agent marks the root span failed when a step fails, else a lower one.
2. Set the dashed line of the panel to the threshold of that rule.
3. Link the rule to the panel: Grafana draws its state changes there.

### The number tiles

- The number is grey until it passes its threshold. Then it turns orange or red. The tile stays dark.
- Runs, failed runs, tokens and cost have a line of their bars under the number, and the number is the sum of that line.
- Error rate, p95 run time, runs per minute and the cost ratios have no line: a rate or a percentile is not a sum of bars.
- The lines of tokens and cost need `magpie-server` 0.2.0 or newer. With 0.1.0 these tiles show the same number with no line.
- A tile has no panel title. Point at it to see its header, with the description (i) and the menu.

- Grafana 12.3.0 or newer (tested on 12.3.0 and 13.4.0).
- `magpie-server` 0.1.0 or newer. The search words box (`q`, the syntax of the Magpie viewer such as `refund model:gpt-4o is:error`) needs 0.2.0 or newer.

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
- An alert when runs fail: a new alert rule as it starts (Metrics, metric Failed spans, the last 10 minutes, Reduce Last, Threshold above 0).
- A variable of models: a query variable, "Values of" Model. Turn on "Include All option" and set the custom all value to `*`: the plugin reads `*` as "any value", so All also keeps the spans with no model.

In an alert rule, each series is one value: the metric over the whole time range of the rule (above: the failed spans of the last 10 minutes). So Reduce Last, Max and Sum give the same value. A code-mode query runs as written: with time buckets, Last is the newest bucket.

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

`e2e/run.sh` builds `magpie-server` from this checkout and the plugin, sends made-up traces, and starts Grafana in Docker with the plugin loaded unsigned. Then it checks:

- every query type, through `/api/ds/query`, against the Magpie API
- "Save & test" with a right and a wrong key
- an alert rule
- every panel query of the three dashboards, against the numbers of the sent traces
- the Playwright tests in `tests/`

It removes the containers at the end.

The Go tests replay answers of a real `magpie-server` (`pkg/plugin/testdata/cassettes`). Record them again: start a server with API keys, send it `e2e/traffic.py --now-ms 1796898000000` (the tests' time range), then `MAGPIE_RECORD_URL=http://127.0.0.1:<port> MAGPIE_RECORD_KEY=<read key> go test ./pkg/... -run . -update`.

## License

Apache-2.0.
