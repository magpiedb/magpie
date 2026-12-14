# Magpie data source for Grafana

See what your AI agents do, in Grafana: search their prompts and answers, open a run step by step, and graph and alert on cost, tokens, errors and time.

The data comes from [Magpie](https://magpiedb.com), an open-source trace store for AI agents.

![The dashboard Magpie — Overview](https://raw.githubusercontent.com/magpiedb/magpie/main/integrations/grafana-datasource/src/img/screenshots/dashboard-overview.png)

## What you can do

| Query | What you get |
|---|---|
| **Search** | The steps that match: words of a prompt or an answer, a model, a user, errors only. |
| **Traces** | One row per run, with its cost, tokens, time and the step that failed. |
| **Trace** | One run as a waterfall, with the input and output of each step. |
| **Metrics** | Cost, tokens, errors or a percentile of time, as a graph. Works in alert rules. |
| **Stats** | Totals of the time range, for stat panels, or one row per agent. |

Three dashboards come with the plugin: **Overview** (is everything healthy?), **Cost** (where does the money go?) and **On-call** (what fails now?).

Queries run on Grafana's server, so the API key never reaches a browser.

## Requirements

- Grafana 12.3.0 or newer
- `magpie-server` 0.1.0 or newer. The search words box, and the small lines under tokens and cost, need 0.2.0.

No server yet? This one has sample runs. Keep the terminal open:

```sh
curl -fsSL https://magpiedb.com/install.sh | sh
~/.local/bin/magpie-server demo
```

## Get started

1. Install the plugin: [steps](https://docs.magpiedb.com/guides/grafana#install-the-plugin).
2. In Grafana, open **Connections > Data sources > Add data source** and pick **Magpie**.
3. Set the URL to your server, for example `http://localhost:4318`. If the server has API keys, add one with the `read` right.
4. Click **Save & test**. It says how many traces it found, or what is wrong.
5. Open the **Dashboards** tab of the data source and import the three dashboards.

Grafana in Docker, and the server on the same computer? The URL is `http://host.docker.internal:4318`, and the server needs `--allowed-host host.docker.internal`.

## Learn more

- [Guide](https://docs.magpiedb.com/guides/grafana): every query type, variables, alerts, the dashboards and the limits
- [Provisioning files](https://github.com/magpiedb/magpie/tree/main/integrations/grafana-datasource/provisioning)
- [Build the plugin yourself](https://github.com/magpiedb/magpie/blob/main/integrations/grafana-datasource/DEVELOPMENT.md)
- [Ask a question or report a problem](https://github.com/magpiedb/magpie/issues)

## License

Apache-2.0
