# magpie-server Helm chart

Runs [magpie-server](../../../crates/server/README.md) on Kubernetes: one pod with a volume for the store, the
OTLP ports 4318 (HTTP) and 4317 (gRPC), API keys and TLS from Secrets, tenants, and `/metrics` for Prometheus.

The chart is not in a Helm repository yet. Install it from a checkout:

```sh
helm install magpie-server deploy/helm/magpie-server -n observability --create-namespace
```

Apps in the cluster then send to `http://magpie-server.observability:4318`. The guide, with keys, TLS, tenants and
metrics: `docs-site/operations/kubernetes.mdx`. Every value: `values.yaml` (with comments) and `values.schema.json`.

## Design

| choice | why |
|---|---|
| A StatefulSet with one replica, no `replicaCount` | One store allows one writer process. A StatefulSet stops the old pod before it starts the new one. |
| A volume claim template on `/data` | The store. `persistence.enabled: false` gives an `emptyDir` (a test only). |
| Startup, readiness and liveness: a TCP connect, never `GET /healthz` | `/healthz` is `503` while writes are refused (a nearly full disk), but queries still work, and a restart would not make room. It is `503` too while the server upgrades a store of an older release (`--upgrade auto`): the port is open then, so no probe stops a long upgrade. |
| uid 10001, read-only root, no capabilities, `fsGroup: 10001` | The image's user. `/tmp` is an `emptyDir`. |
| With no keys, `--allowed-host` gets the four names of the Service (and of the metrics Service, when it is on) | The server's host check refuses other names (DNS rebinding); `--metrics-addr` has the same check. Prometheus scrapes by the pod's IP, which passes. Add an Ingress host in `server.allowedHosts`. |
| Keys: the whole Secret is mounted as a folder, not with `subPath` | The kubelet then updates the file in the pod, and the server reads it again every 2 s: a changed Secret needs no restart. |
| `/metrics` on its own port (`--metrics-addr`) and its own Service `<name>-metrics` | The metrics need no key there; the OTLP Service has no metrics port. |
| Values that do not work together fail the render with the reason | For example tenants with no auth, keys with no Secret, metrics with the image 0.1.0. |

## Value files of the checks

`ci/` holds four value files: the defaults, keys + TLS + tenants, metrics + ServiceMonitor (needs an image after
0.1.0), and trusted-header with no volume on IPv6. The checks:

```sh
for f in deploy/helm/magpie-server/ci/*.yaml; do
  helm lint --strict deploy/helm/magpie-server -f "$f"
  helm template t deploy/helm/magpie-server -f "$f" | kubeconform -strict -summary -kubernetes-version 1.33.0 \
    -schema-location default \
    -schema-location 'https://raw.githubusercontent.com/datreeio/CRDs-catalog/main/{{.Group}}/{{.ResourceKind}}_{{.ResourceAPIVersion}}.json'
done
```

What was run on kind, and what was not tested: the guide's "What was tested", and `docs/FINDINGS.md` F120.
