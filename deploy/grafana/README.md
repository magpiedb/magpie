# Grafana dashboard of magpie-server

`magpie-server.json`: import it in Grafana (Dashboards, New, Import) and pick a Prometheus data source that scrapes
`GET /metrics` of magpie-server. Its rows, the metrics and who may read
them: `docs-site/operations/metrics.mdx`.

The JSON is made by `gen.py`: change `gen.py`, then `python3 deploy/grafana/gen.py deploy/grafana/magpie-server.json`.

## Check it

`check/` runs the dashboard against real servers and fails when a query names a metric that does not exist or gives no
data. The commands below start:

- two servers of this repo: one with one store, one with tenants
- Prometheus and Grafana in containers
- 150 s of made-up traffic
- the import, the variable queries and every panel query, through Grafana

They need Docker Desktop: the containers reach the servers on the host as `host.docker.internal`. Run them from the
repo root:

```sh
cargo build --release -p magpie-server
B=target/release/magpie-server; D=$(mktemp -d)
$B --dir $D/one --http-addr 127.0.0.1:14318 --grpc-addr 127.0.0.1:14317 --metrics-addr 127.0.0.1:19464 --allowed-host host.docker.internal &
$B --tenants-dir $D/ten --auth trusted-header --max-open-tenants 7 --http-addr 127.0.0.1:24318 --grpc-addr 127.0.0.1:24317 \
  --metrics-addr 127.0.0.1:29464 --allowed-host host.docker.internal &
docker network create mg-check
docker run -d --name mg-prom --network mg-check -p 127.0.0.1:19090:9090 \
  -v "$PWD/deploy/grafana/check/prometheus.yml:/etc/prometheus/prometheus.yml:ro" prom/prometheus:v3.16.0
docker run -d --name mg-grafana --network mg-check -p 127.0.0.1:13000:3000 \
  -e GF_AUTH_ANONYMOUS_ENABLED=true -e GF_AUTH_ANONYMOUS_ORG_ROLE=Admin grafana/grafana:13.4.0
python3 deploy/grafana/check/traffic.py 150
python3 deploy/grafana/check/check.py deploy/grafana/magpie-server.json   # the last line: failed 0
docker rm -f mg-prom mg-grafana && docker network rm mg-check
kill -INT %1 %2; rm -rf $D
```

Grafana runs with an anonymous admin here: publish its port on `127.0.0.1` only, as above. Run on 2026-12-10
(`docs/FINDINGS.md` F120): 24 panels, 41 queries, 0 failed.
