#!/usr/bin/env bash
# ANU-84, F78: the memory of the server while it decodes one OTLP/protobuf body of 16 MiB that holds only empty spans
# (2 bytes each on the wire). Made-up bytes, no text. macOS (`/usr/bin/time -l`: peak memory footprint, the
# phys_footprint of the process; not RSS). Run from the repo root after `cargo build --release -p magpie-server`:
#   results/anu84-hardening/decode-empty-spans.sh > results/anu84-hardening/decode-empty-spans.json
set -euo pipefail
bin=$PWD/target/release/magpie-server
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
python3 - "$work/body.bin" <<'PY'
import sys
def varint(n):
    out = b''
    while True:
        b, n = n & 0x7f, n >> 7
        if n: out += bytes([b | 0x80])
        else: return out + bytes([b])
n = ((16 << 20) - 32) // 2               # spans: field 2 of ScopeSpans, length 0
spans = b'\x12\x00' * n
ss = b'\x12' + varint(len(spans)) + spans # ScopeSpans: field 2 of ResourceSpans
open(sys.argv[1], 'wb').write(b'\x0a' + varint(len(ss)) + ss)
open(sys.argv[1] + '.n', 'w').write(str(n))
PY
port() { python3 -c 'import socket;s=socket.socket();s.bind(("127.0.0.1",0));print(s.getsockname()[1])'; }
# run <send the body: 0|1> -> "<http status> <peak footprint> <max rss>"
run() {
  local p g pid code=none
  p=$(port); g=$(port)
  /usr/bin/time -l "$bin" --dir "$work/store$1" --durability none --http-addr 127.0.0.1:$p --grpc-addr 127.0.0.1:$g 2> "$work/time$1.log" > /dev/null &
  pid=$!
  until curl -sf "http://127.0.0.1:$p/healthz" > /dev/null; do sleep 0.2; done
  if [ "$1" = 1 ]; then
    code=$(curl -s -o "$work/resp" -w '%{http_code}' -H 'content-type: application/x-protobuf' --data-binary @"$work/body.bin" "http://127.0.0.1:$p/v1/traces")
  fi
  pkill -INT -P "$pid" magpie-server || true
  wait "$pid"
  echo "$code $(awk '/peak memory footprint/ {print $1}' "$work/time$1.log") $(awk '/maximum resident set size/ {print $1}' "$work/time$1.log")"
}
read -r _ idle_peak idle_rss <<< "$(run 0)"
read -r code peak rss <<< "$(run 1)"
answer=$(LC_ALL=C tr -cd '[:print:]' < "$work/resp" | grep -o 'TOO_MANY_SPANS\|MAPPED_TOO_LARGE' | head -1 || true)
cat <<JSON
{"test": "one OTLP/protobuf body of only empty spans, POST /v1/traces", "commit": "$(git rev-parse --short HEAD)", "date": "$(date -u +%FT%TZ)",
 "machine": "$(uname -m), $(($(sysctl -n hw.memsize) >> 30)) GiB, $(sw_vers -productVersion)",
 "body_bytes": $(stat -f %z "$work/body.bin"), "spans": $(cat "$work/body.bin.n"), "http_status": $code, "answer_code": "$answer",
 "peak_footprint_bytes": $peak, "max_rss_bytes": $rss, "idle_peak_footprint_bytes": $idle_peak, "idle_max_rss_bytes": $idle_rss}
JSON
