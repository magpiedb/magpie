# magpie-server @VERSION@ (@PLATFORM@)

Magpie is a trace store for AI agents. `magpie-server` takes OpenTelemetry traces (OTLP over HTTP and gRPC), keeps them in one folder, and answers queries over a JSON API. It also serves a read-only web viewer.

This archive holds `magpie-server` (the program), `LICENSE` (Apache-2.0) and this file.

## Start

```sh
./magpie-server --dir ./traces
```

- `./traces` is the store: one folder with all the data. The server makes it.
- It listens on `127.0.0.1` only: OTLP over HTTP, the query API and the viewer on <http://127.0.0.1:4318/>, OTLP over gRPC on `127.0.0.1:4317`.
- Ctrl-C stops it and closes the store.
- `./magpie-server --help` shows every flag. `--version` prints the version and the store format.

Tell your app where to send its traces:

```sh
export OTEL_EXPORTER_OTLP_ENDPOINT=http://127.0.0.1:4318
export OTEL_EXPORTER_OTLP_PROTOCOL=http/protobuf
```

## Next

- Send a trace and ask questions: <https://docs.magpiedb.com/quickstart>
- Before other machines can reach it (API keys, TLS): <https://docs.magpiedb.com/operations/keys-tls>
- Every flag: <https://docs.magpiedb.com/reference/server>
- Every route: <https://docs.magpiedb.com/reference/http-api>

## Notes

- **macOS refuses to start it?** The program is not signed with an Apple Developer ID, and a browser marks what it downloads. Check the checksum first (`SHA256SUMS` on the release page). Then remove the mark: `xattr -d com.apple.quarantine ./magpie-server`. A download with `curl` gets no mark.
- **Linux:** the program needs glibc 2.17 or newer (most distributions since 2014). It does not run on musl (Alpine): use the Docker image `ghcr.io/magpiedb/magpie-server:@VERSION@`.
