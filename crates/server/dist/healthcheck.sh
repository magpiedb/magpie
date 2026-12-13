#!/bin/bash
# The health check of the Docker image (HEALTHCHECK in the Dockerfile): GET /healthz on the server's HTTP port must
# answer 200 and "ok". The image has no curl: plain HTTP goes through bash's /dev/tcp, TLS through openssl.
# It reads the flags of the running server from /proc, as the server reads them (the last --http-addr counts), so it
# follows a changed port, and it speaks TLS when the server has --tls-cert. Exit 0: healthy; 1: not.
# A server that upgrades its store (--upgrade auto) answers 503 and says so: that is healthy too. A tool that stops an
# unhealthy container would else stop each long upgrade before its end. An upgrade that failed is not healthy.
# usage: healthcheck.sh [host:port]   (with an address: plain HTTP to it, and /proc is not read)
set -u
addr=${1:-0.0.0.0:4318} tls=
[ $# = 0 ] && for p in /proc/[0-9]*; do
  mapfile -d '' -t argv 2> /dev/null < "$p/cmdline" || continue
  [ "${#argv[@]}" -gt 0 ] && [ "${argv[0]##*/}" = magpie-server ] || continue
  for ((i = 1; i < ${#argv[@]}; i++)); do
    case "${argv[i]}" in
      --http-addr=*) addr=${argv[i]#*=} ;;
      --http-addr) addr=${argv[i + 1]:-$addr} ;;
      --tls-cert | --tls-cert=*) tls=1 ;;
    esac
  done
  break
done
host=${addr%:*} port=${addr##*:}
host=${host#\[} host=${host%\]}
case "$host" in 0.0.0.0 | :: | '') host=127.0.0.1 ;; esac
request=$'GET /healthz HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n'
if [ -n "$tls" ]; then
  answer=$(printf '%s' "$request" | timeout 4 openssl s_client -quiet -connect "$host:$port" -servername localhost 2> /dev/null)
else
  answer=$(exec 3<> "/dev/tcp/$host/$port" && printf '%s' "$request" >&3 && timeout 4 cat <&3)
fi
status=${answer%%$'\r'*}
body=${answer#*$'\r\n\r\n'}
case "$status $body" in
  "HTTP/1."?" 503 "*" the store is being upgraded"*) echo "magpie-healthcheck: $body"; exit 0 ;;
esac
case "$status" in
  "HTTP/1."?" 200 "*) ;;
  *) echo "magpie-healthcheck: $host:$port${tls:+ (TLS)}: no 200 answer: ${status:-none}"; exit 1 ;;
esac
[ "${answer##*$'\n'}" = ok ] || { echo "magpie-healthcheck: $host:$port${tls:+ (TLS)}: the answer is not ok"; exit 1; }
