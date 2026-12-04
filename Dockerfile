# magpie-server in a container. A local build from this repo: this image is not published.
#   docker build -t magpie-server .
#   docker run --rm -p 127.0.0.1:4318:4318 -p 127.0.0.1:4317:4317 -v magpie-data:/data magpie-server
# Arguments after the image name are added to the server's (crates/server/README.md, "Docker").

FROM rust:1-bookworm AS build
WORKDIR /src
COPY . .
RUN cargo build --release --locked -p magpie-server

FROM debian:bookworm-slim
# ca-certificates: --s3 on an https endpoint checks the certificate against the system's roots.
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates && rm -rf /var/lib/apt/lists/* \
 && useradd --system --uid 10001 --home-dir /data magpie && mkdir /data && chown magpie /data
COPY --from=build /src/target/release/magpie-server /usr/local/bin/magpie-server
USER magpie
VOLUME /data
EXPOSE 4318 4317
# 0.0.0.0: in a container the published ports reach the server only so. Keep them local with -p 127.0.0.1:...,
# or add --auth keys and TLS. --allowed-host localhost turns on the host check when there are no keys (README "Host
# names"): a web page of another host name cannot reach the server through the browser; localhost and IP addresses
# (a probe sends the pod's IP) pass; give a compose or Kubernetes service name with --allowed-host <name>. With
# --auth keys there is no host check.
# SIGTERM (docker stop) closes the store.
ENTRYPOINT ["magpie-server", "--dir", "/data", "--http-addr", "0.0.0.0:4318", "--grpc-addr", "0.0.0.0:4317", "--allowed-host", "localhost"]
