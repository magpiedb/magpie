# magpie-server

**One program that stores the traces of your AI agents and answers questions about them.** Your apps send OpenTelemetry. You search in the browser, over a JSON API, in Grafana, or from your own AI agent over MCP.

[Docs](https://docs.magpiedb.com) · [Quick start](https://docs.magpiedb.com/quickstart) · [HTTP API](https://docs.magpiedb.com/reference/http-api) · [All flags](https://docs.magpiedb.com/reference/server)

## Install

```sh
curl -fsSL https://magpiedb.com/install.sh | sh
```

For macOS and Linux. With Docker: `docker pull ghcr.io/magpiedb/magpie-server`. Other ways: [Install](https://docs.magpiedb.com/install).

## Quick start

Start a server with sample runs, then open the viewer address it prints:

```sh
magpie-server demo
```

Stop it with Ctrl-C. Then start your own store:

```sh
magpie-server --dir traces
```

It listens on the standard OpenTelemetry ports of your machine: `4318` for HTTP, `4317` for gRPC. The viewer is at <http://127.0.0.1:4318>.

## What it does

| You want to | Read |
|---|---|
| Send traces from your app or framework | [OpenTelemetry](https://docs.magpiedb.com/guides/opentelemetry), [Setup by framework](https://docs.magpiedb.com/agent-setup) |
| Ask questions over HTTP | [Query traces](https://docs.magpiedb.com/queries/overview) |
| Let an AI agent read the traces | [MCP](https://docs.magpiedb.com/guides/mcp) |
| Open it to other machines | [Keys and TLS](https://docs.magpiedb.com/operations/keys-tls) |
| Keep one store for each customer | [Tenants](https://docs.magpiedb.com/operations/tenants) |
| Run it in production | [Docker](https://docs.magpiedb.com/operations/docker), [Kubernetes](https://docs.magpiedb.com/operations/kubernetes), [Metrics](https://docs.magpiedb.com/operations/metrics) |
| Keep a copy, or use S3 | [Backup](https://docs.magpiedb.com/operations/backup-import), [S3](https://docs.magpiedb.com/operations/s3) |

## Good to know

- **Only your machine can reach it** until you set another address. Add keys and TLS first.
- **In Docker, it listens on all addresses.** Publish the port as `127.0.0.1:4318:4318` to keep it on your machine.
- **One server writes a store.** It has no second live copy that takes over.
- **The largest request is 64 MiB.** You can change it.

All limits: [docs.magpiedb.com/limits](https://docs.magpiedb.com/limits).

## Build from source

```sh
cargo build --release -p magpie-server
```

To change the server, read [the long reference](docs/reference.md).

## License

Apache-2.0
