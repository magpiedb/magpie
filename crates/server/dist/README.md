# magpie-server @VERSION@ (@PLATFORM@)

Magpie is a trace store for AI agents. `magpie-server` takes OpenTelemetry traces (OTLP over HTTP and gRPC), keeps them in one folder, and answers queries over a JSON API. It also serves a read-only web viewer.

This archive holds `magpie-server` (the program), `LICENSE` (Apache-2.0) and this file.

## Start

```sh
./magpie-server --dir ./traces
```

- `./traces` is the store: one folder with all the data. The server makes it.
- It listens on `127.0.0.1` only: OTLP over HTTP, the query API and the viewer on <http://127.0.0.1:4318/>, OTLP over gRPC on `127.0.0.1:4317`.
- Your app sends its traces with `OTEL_EXPORTER_OTLP_ENDPOINT=http://127.0.0.1:4318`.
- Ctrl-C stops it and closes the store. `./magpie-server --help` shows every flag; `./magpie-server --version` prints its version and the store format it reads and writes.

## Next

- Send a trace and ask questions: <https://github.com/intojhanurag/magpie/blob/v@VERSION@/docs/guide/quick-start.md>
- Before other machines can reach it (API keys, TLS): <https://github.com/intojhanurag/magpie/blob/v@VERSION@/docs/guide/operations.md>
- Every flag and route: <https://github.com/intojhanurag/magpie/blob/v@VERSION@/crates/server/README.md>

## Notes

- macOS: the program is not signed with an Apple Developer ID. When a browser downloads the archive, macOS marks the files, and then refuses to start the program. Check the checksum first (`SHA256SUMS` on the release page), then remove the mark: `xattr -dr com.apple.quarantine magpie-server-@VERSION@-@PLATFORM@`. A download with `curl` gets no mark.
- Linux: the program needs glibc 2.17 or newer (most distributions since 2014). It does not run on musl (Alpine): use the Docker image `ghcr.io/intojhanurag/magpie-server:@VERSION@`.
