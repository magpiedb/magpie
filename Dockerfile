# magpie-server in a container (crates/server/docs/reference.md, "Docker").
#   docker build -t magpie-server .        builds the server from the sources of this repo
#   docker run --rm -p 127.0.0.1:4318:4318 -p 127.0.0.1:4317:4317 -v magpie-data:/data magpie-server
# Flags after the image name are added to the server's. A sub-command runs alone: docker run --rm magpie-server keygen
# (crates/server/dist/entrypoint.sh).
#
# The published image, ghcr.io/magpiedb/magpie-server, is this file with --build-arg BINARY=release: it takes the
# binary of the release archive (dist/docker/linux-<arch>/magpie-server, put there by
# .github/workflows/server-release.yml), so the image runs the same bytes as the download, and no Rust is compiled
# under emulation. BuildKit builds only the stage that BINARY names.
ARG BINARY=source

FROM rust:1-trixie AS source
WORKDIR /src
COPY . .
RUN cargo build --release --locked -p magpie-server && cp target/release/magpie-server /magpie-server

FROM scratch AS release
ARG TARGETARCH
COPY dist/docker/linux-${TARGETARCH}/magpie-server /magpie-server

FROM ${BINARY} AS binary

FROM debian:trixie-slim
# ca-certificates: --s3 on an https endpoint checks the certificate against the system's roots. It brings openssl,
# which the health check uses when the server has TLS.
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates && rm -rf /var/lib/apt/lists/* \
 && groupadd --system --gid 10001 magpie && useradd --system --uid 10001 --gid 10001 --home-dir /data magpie \
 && mkdir /data && chown 10001:10001 /data
COPY --from=binary /magpie-server /usr/local/bin/magpie-server
COPY crates/server/dist/healthcheck.sh /usr/local/bin/magpie-healthcheck
COPY crates/server/dist/entrypoint.sh /usr/local/bin/magpie-entrypoint
LABEL org.opencontainers.image.title="magpie-server" \
      org.opencontainers.image.description="Magpie, a trace store for AI agents: OpenTelemetry in, JSON queries out" \
      org.opencontainers.image.source="https://github.com/magpiedb/magpie" \
      org.opencontainers.image.licenses="Apache-2.0"
# Numbers, not the name: Kubernetes with runAsNonRoot: true refuses an image whose user is a name (it cannot tell that
# the name is not root). The name magpie stays in /etc/passwd for `id` and `ls -l`.
USER 10001:10001
VOLUME /data
EXPOSE 4318 4317
# GET /healthz on the HTTP port (it follows --http-addr and --tls-cert: crates/server/dist/healthcheck.sh).
HEALTHCHECK --interval=30s --timeout=5s --start-period=60s --retries=3 CMD ["magpie-healthcheck"]
# The server's flags are in the script: --dir /data --http-addr 0.0.0.0:4318 --grpc-addr 0.0.0.0:4317
# --allowed-host localhost.
# 0.0.0.0: in a container the published ports reach the server only so. Keep them local with -p 127.0.0.1:...,
# or add --auth keys and TLS. --allowed-host localhost turns on the host check when there are no keys (README "Host
# names"): a web page of another host name cannot reach the server through the browser; localhost and IP addresses
# (a probe sends the pod's IP) pass; give a compose or Kubernetes service name with --allowed-host <name>. With
# --auth keys there is no host check.
# SIGTERM (docker stop) closes the store.
ENTRYPOINT ["magpie-entrypoint"]
