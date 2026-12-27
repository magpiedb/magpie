#!/bin/bash
# Step 2 on the test machine: magpie-server deployed as a company would run it, its store in S3, real OTLP traffic.
#   bench/ec2/user-run.sh <bucket> <prefix>        (bench/ec2/aws.sh starts it with systemd-run)
# Servers run as the system user `magpie` under systemd (LimitNOFILE=65536, as crates/server/README.md "Limits" asks:
# the connection cap must fit `ulimit -n`), with API keys and TLS on both ports, every other flag at its default
# (durability disk, upload every 10 s, lease 60 s). Clients and servers share this one machine.
# Writes one JSON line per step to /mnt/nvme/out/user-run.jsonl; counts, hashes and times only.
set +x
set -uo pipefail
B=$1 PREFIX=$2
URL=s3://$B/$PREFIX
O=/mnt/nvme/out W=/mnt/nvme/user R=/mnt/nvme/magpie
E=$R/crates/server/e2e DATA=$R/data/small BIN=/usr/local/bin/magpie-server
export PATH=/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin HOME=/root AWS_REGION=us-east-1
unset AWS_ACCESS_KEY_ID AWS_SECRET_ACCESS_KEY AWS_SESSION_TOKEN AWS_PROFILE
WORKERS=${WORKERS:-4} INFLIGHT=${INFLIGHT:-4} BATCH=${BATCH:-512} RUNS=${RUNS:-101}
J=$O/user-run.jsonl
: > $J
log() { echo "$(date -u +%FT%TZ) $*" >> $O/user-run.log; }
rec() { jq -c --arg step "$1" '. + {step: $step}' >> $J; }   # a JSON object on stdin, with its step
now_ms() { date +%s%3N; }
fail() { log "FAIL: $*"; echo "{\"fail\": $(jq -Rn --arg m "$*" '$m')}" | rec fail; finish 1; }

mkdir -p $W && cd $W
id magpie > /dev/null 2>&1 || useradd --system --home-dir $W --shell /sbin/nologin magpie || fail "useradd"
chown magpie: $W || fail "chown"

# ---------- keys and TLS, as docs/guide/operations.md ----------
printf 'subjectAltName=DNS:localhost,IP:127.0.0.1\nbasicConstraints=CA:FALSE\n' > ext.cnf
openssl req -x509 -newkey rsa:2048 -nodes -keyout ca.key -out ca.pem -days 2 -subj /CN=magpie-ec2-test-ca 2> /dev/null
openssl req -newkey rsa:2048 -nodes -keyout key.pem -out server.csr -subj /CN=localhost 2> /dev/null
openssl x509 -req -in server.csr -CA ca.pem -CAkey ca.key -set_serial 1 -days 2 -extfile ext.cnf -out cert.pem 2> /dev/null
umask 077
$BIN keygen --tenant default --rights write >> keys.jsonl 2> app.key
$BIN keygen --tenant default --rights read >> keys.jsonl 2> dash.key
$BIN keygen --tenant default --rights read,write >> keys.jsonl 2> admin.key
umask 022
chown magpie: keys.jsonl key.pem cert.pem
APP=$(tail -n 1 app.key) DASH=$(tail -n 1 dash.key) ADMIN=$(tail -n 1 admin.key)
export OTEL_EXPORTER_OTLP_HEADERS="authorization=Bearer%20$APP" MAGPIE_READ_KEY=$DASH
export OTEL_EXPORTER_OTLP_CERTIFICATE=$W/ca.pem NODE_EXTRA_CA_CERTS=$W/ca.pem
W_HTTP=https://localhost:4318 R_HTTP=https://localhost:4320
COMMON=(--auth keys --keys-file $W/keys.jsonl --tls-cert $W/cert.pem --tls-key $W/key.pem)
# the default since D710, said here and in the record "setup"
PIECES=(--pieces on)

api() { curl -sS --cacert $W/ca.pem -H "authorization: Bearer $DASH" "$@"; }
storage() { api "$1/v1/storage"; }
healthy() { [ "$(curl -s --max-time 2 --cacert $W/ca.pem "$1/healthz")" = ok ]; }

# start <unit> <url> <args...>: a systemd service as user magpie; echoes ms until /healthz said ok, or "" if the
# service ended first (a refused start).
start() {
  local unit=$1 url=$2; shift 2
  systemctl reset-failed "$unit" > /dev/null 2>&1
  local t0; t0=$(now_ms)
  systemd-run --quiet --unit="$unit" --uid=magpie --gid=magpie -p LimitNOFILE=65536 -p WorkingDirectory=$W \
    --setenv=AWS_REGION=us-east-1 --setenv=HOME=$W $BIN "$@"
  for _ in $(seq 1 3000); do
    healthy "$url" && { echo $(($(now_ms) - t0)); return 0; }
    systemctl is-active --quiet "$unit" || { echo ""; return 1; }
    sleep 0.1
  done
  echo ""; return 1
}
stop() {   # SIGTERM (systemctl stop): the server closes its store and makes its last upload. Echoes ms.
  local t0; t0=$(now_ms)
  systemctl stop "$1"
  echo $(($(now_ms) - t0))
}
journal() { journalctl -u "$1" -o cat --no-pager > "$O/journal-$1-$2.log" 2>&1; }
lo_bytes() { awk '$1 == "lo:" {print $2}' /proc/net/dev; }
# The writer has every commit in the bucket: walSeq == localWalSeq and nothing waits. Echoes ms.
uploaded() {
  local t0 s; t0=$(now_ms)
  for _ in $(seq 1 1200); do
    s=$(storage "$1")
    [ "$(jq -r '(.walSeq == .localWalSeq) and (.notUploadedForMs == null)' <<< "$s")" = true ] && { echo $(($(now_ms) - t0)); return 0; }
    sleep 0.5
  done
  echo ""; return 1
}
find_count() {   # traces of the SDK users on a server; "err" when a request fails
  local n=0 u c
  for u in sdk-user-proto sdk-user-json sdk-user-grpc; do
    c=$(api "$1/v1/traces/find" -H 'content-type: application/json' -d "{\"filter\":{\"userId\":\"$u\"},\"limit\":0}" | jq -e .count 2> /dev/null) || { echo err; return; }
    [[ $c =~ ^[0-9]+$ ]] || { echo err; return; }
    n=$((n + c))
  done
  echo $n
}
delete_sdk() {   # the GDPR delete of the three SDK users, on the writer
  local u
  for u in sdk-user-proto sdk-user-json sdk-user-grpc; do
    curl -sS --cacert $W/ca.pem -H "authorization: Bearer $ADMIN" -H 'content-type: application/json' "$1/v1/traces/delete" -d "{\"userId\":\"$u\"}"
    echo
  done | jq -s -c '{tracesDeleted: (map(.tracesDeleted) | add), spansDeleted: (map(.spansDeleted) | add)}'
}
wait_count() {   # ms until <url> finds <n> SDK traces
  local t0; t0=$(now_ms)
  for _ in $(seq 1 1200); do
    [ "$(find_count "$1")" = "$2" ] && { echo $(($(now_ms) - t0)); return 0; }
    sleep 0.1
  done
  echo ""; return 1
}
check() {   # check.mjs against <url>, label, args
  local url=$1 label=$2; shift 2
  MAGPIE_HTTP=$url node $E/check.mjs --data $DATA --label "$label" "$@" > $O/check-$label.json 2> $O/check-$label.err
  local rc=$?
  [ -s $O/check-$label.json ] || echo '{"ok": false, "problems": ["check.mjs wrote no result"]}' > $O/check-$label.json
  jq -c --argjson rc $rc '. + {exit: $rc}' $O/check-$label.json | rec "check-$label"
  return $rc
}
STATUS=0
finish() {
  for u in magpie-w1 magpie-r1 magpie-w2; do systemctl is-active --quiet $u && systemctl stop $u; done
  du -sb $W/w1 $W/w2 $W/r1-cache 2> /dev/null | awk '{print $2, $1}' | jq -R -s -c 'split("\n") | map(select(length > 0) | split(" ") | {(.[0] | split("/") | last): (.[1] | tonumber)}) | add' | rec local-disk-bytes
  for p in manifest seg probe; do
    aws s3api list-objects-v2 --bucket $B --prefix "$PREFIX/$p/" --output json 2>> $O/user-run.log | jq -c --arg p $p '{folder: $p, objects: ([.Contents[]?] | length), bytes: ([.Contents[]?.Size] | add // 0)}'
  done | jq -s -c '{bucketAtTheEnd: .}' | rec bucket
  echo "exit=$1" > $O/user-run.exit
  exit "$1"
}

log "start; prefix $PREFIX"
jq -n -c --arg url "$URL" --argjson workers $WORKERS --argjson inflight $INFLIGHT --argjson batch $BATCH --argjson runs $RUNS --arg pieces "${PIECES[1]}" \
  --arg nofile "$(ulimit -Sn)" --arg dataSha "$(cut -c 1-16 $O/data.sha256 | tr '\n' ' ')" \
  '{url: $url, workersPerTransport: $workers, inflightPerWorker: $inflight, spansPerBatch: $batch, runsPerQuery: $runs, pieces: $pieces, nofileOfThisShell: $nofile, dataSha256Prefixes: $dataSha}' | rec setup

# ---------- A: the writer, on an empty folder and an empty prefix ----------
ms=$(start magpie-w1 $W_HTTP --dir $W/w1 --s3 "$URL" "${PIECES[@]}" "${COMMON[@]}") || { journal magpie-w1 a; fail "the writer did not start"; }
jq -n -c --argjson ms "$ms" '{startToHealthyMs: $ms}' | rec w1-start
log "w1 up in $ms ms"

# ---------- B: agent runs from the OTel SDK, found, then deleted (GDPR delete) ----------
MAGPIE_HTTP=$W_HTTP MAGPIE_GRPC=localhost:4317 node $E/replay.mjs sdk --runs 20 > $O/sdk-1.json 2> $O/sdk-1.err
rc=$?
jq -c --argjson rc $rc '{tracesChecked, traces, spans, sendMs, visibleAfterFlushMs, tracesFoundPerUser, exit: $rc}' $O/sdk-1.json | rec sdk-to-w1
[ $rc = 0 ] || fail "the SDK runs were not found"
delete_sdk $W_HTTP | rec sdk-delete-on-w1
[ "$(find_count $W_HTTP)" = 0 ] || fail "the SDK traces are still found after the delete"

# ---------- C: the data set, replayed through OTLP: protobuf/HTTP, JSON/HTTP, gRPC (a third of the traces each) ----------
for tr in proto json grpc; do
  b0=$(lo_bytes) t0=$(now_ms)
  pids=()
  for k in $(seq 0 $((WORKERS - 1))); do
    MAGPIE_HTTP=$W_HTTP MAGPIE_GRPC=localhost:4317 node $E/replay.mjs bench --data $DATA --transport $tr --part $k --parts $WORKERS \
      --batch $BATCH --inflight $INFLIGHT > $O/replay-$tr-$k.json 2> $O/replay-$tr-$k.err &
    pids+=($!)
  done
  bad=0
  for p in "${pids[@]}"; do wait $p || bad=1; done
  t1=$(now_ms) b1=$(lo_bytes)
  cat $O/replay-$tr-*.json | jq -s -c --argjson ms $((t1 - t0)) --argjson lo $((b1 - b0)) --argjson bad $bad --arg tr $tr '{
    transport: $tr, workers: length, spans: (map(.spans) | add), accepted: (map(.accepted) | add), failedSpans: (map(.failedSpans) | add),
    batches: (map(.batches) | add), sourceBytes: (map(.sourceBytes) | add), wallMs: $ms, loopbackBytes: $lo,
    spansPerSecond: ((map(.accepted) | add) / ($ms / 1000) | floor), sourceMBPerSecond: ((map(.sourceBytes) | add) / 1e6 / ($ms / 1000) * 100 | floor / 100),
    loopbackMBPerSecond: ($lo / 1e6 / ($ms / 1000) * 100 | floor / 100), anyWorkerFailed: ($bad == 1), errors: (map(.errors) | add)}' | rec "replay-$tr"
  log "replay $tr done"
done
ms=$(uploaded $W_HTTP) || fail "the writer did not upload every commit within 10 minutes"
storage $W_HTTP | jq -c --argjson ms "$ms" '{allCommitsInTheBucketMsAfterTheLastSend: $ms, storage: .}' | rec w1-uploaded

# ---------- D: the 8 checked queries and every span, on the writer ----------
check $W_HTTP w1 --runs $RUNS --export 1 --wait 600 || STATUS=1
storage $W_HTTP | jq -c '{storage: .}' | rec w1-storage-after-queries

# ---------- E: a restart of the writer (SIGTERM, start again on the same folder) ----------
ms=$(stop magpie-w1); journal magpie-w1 run1
jq -n -c --argjson ms "$ms" '{stopMs: $ms}' | rec w1-stop
ms=$(start magpie-w1 $W_HTTP --dir $W/w1 --s3 "$URL" "${PIECES[@]}" "${COMMON[@]}") || { journal magpie-w1 restart; fail "the writer did not start again"; }
jq -n -c --argjson ms "$ms" '{startToHealthyMs: $ms}' | rec w1-restart
check $W_HTTP w1-restarted --runs $RUNS --export 1 --wait 120 || STATUS=1

# ---------- F: a read-only follower from the bucket, empty cache ----------
ms=$(start magpie-r1 $R_HTTP --s3 "$URL" --read-only --cache-dir $W/r1-cache --http-addr 127.0.0.1:4320 --grpc-addr 127.0.0.1:4319 "${COMMON[@]}") \
  || { journal magpie-r1 a; fail "the read-only server did not start"; }
jq -n -c --argjson ms "$ms" '{startToHealthyMs: $ms}' | rec r1-start
storage $R_HTTP | jq -c '{storage: .}' | rec r1-storage-at-start
check $R_HTTP r1 --runs $RUNS --export 1 --wait 120 || STATUS=1
storage $R_HTTP | jq -c '{storage: .}' | rec r1-storage-after-queries

# ---------- G: how far the follower is behind: new traces on the writer, then their delete ----------
t0=$(now_ms)
MAGPIE_HTTP=$W_HTTP MAGPIE_GRPC=localhost:4317 node $E/replay.mjs sdk --runs 1 > $O/sdk-2.json 2> $O/sdk-2.err || fail "SDK runs to the restarted writer"
t1=$(now_ms)
lag=$(wait_count $R_HTTP 3)
del=$(delete_sdk $W_HTTP); t2=$(now_ms)
gone=$(wait_count $R_HTTP 0)
jq -n -c --argjson sdk $((t1 - t0)) --arg lag "$lag" --argjson del "$del" --arg gone "$gone" \
  '{sdkSendAndCheckOnWriterMs: $sdk, followerSeesNewTracesMsAfterThat: ($lag | tonumber? // null), delete: $del, followerSeesTheDeleteMsAfterIt: ($gone | tonumber? // null)}' | rec follower-lag
[ -n "$lag" ] && [ -n "$gone" ] || STATUS=1

# ---------- H: the writer's machine is gone: a new writer on an empty folder, from the bucket only ----------
storage $W_HTTP | jq -c '{storage: .}' | rec w1-storage-at-the-end
ms=$(stop magpie-w1); journal magpie-w1 run2
tstop=$(now_ms)
jq -n -c --argjson ms "$ms" '{stopMs: $ms}' | rec w1-stop-2
# At once: refused while the lease of the stopped writer is fresh (it may be alive, as far as the new one knows).
if out=$(timeout 120 runuser -u magpie -- env AWS_REGION=us-east-1 HOME=$W $BIN --dir $W/w2-try --s3 "$URL" "${PIECES[@]}" "${COMMON[@]}" 2>&1); then
  rc=0
else
  rc=$?
fi
first=$(grep -m1 -o 'another writer may hold[^.]*' <<< "$out" | head -c 120)
jq -n -c --argjson rc $rc --arg first "$first" '{exit: $rc, refusedForTheLease: ($first != ""), reason: $first}' | rec w2-first-try
rm -rf $W/w2-try
# Then as an operator does: try again every 10 s until it starts.
tries=0
while :; do
  tries=$((tries + 1))
  if ms=$(start magpie-w2 $W_HTTP --dir $W/w2 --s3 "$URL" "${PIECES[@]}" "${COMMON[@]}"); then break; fi
  journal magpie-w2 try$tries
  [ $tries -ge 20 ] && fail "the new writer did not start in 20 tries"
  sleep 10
done
jq -n -c --argjson ms "$ms" --argjson tries $tries --argjson since $(($(now_ms) - tstop)) \
  '{startToHealthyMs: $ms, tries: $tries, msFromTheStopOfTheOldWriter: $since}' | rec w2-cold-start
check $W_HTTP w2 --runs $RUNS --export 1 --wait 120 || STATUS=1
check $R_HTTP r1-after-new-writer --runs 11 --wait 120 || STATUS=1

# ---------- I: the new writer takes writes; the follower sees them ----------
t0=$(now_ms)
MAGPIE_HTTP=$W_HTTP MAGPIE_GRPC=localhost:4317 node $E/replay.mjs sdk --runs 1 > $O/sdk-3.json 2> $O/sdk-3.err || STATUS=1
t1=$(now_ms)
lag=$(wait_count $R_HTTP 3)
del=$(delete_sdk $W_HTTP)
gone=$(wait_count $R_HTTP 0)
jq -n -c --argjson sdk $((t1 - t0)) --arg lag "$lag" --argjson del "$del" --arg gone "$gone" \
  '{sdkSendAndCheckOnWriterMs: $sdk, followerSeesNewTracesMsAfterThat: ($lag | tonumber? // null), delete: $del, followerSeesTheDeleteMsAfterIt: ($gone | tonumber? // null)}' | rec w2-writes
[ -n "$lag" ] && [ -n "$gone" ] || STATUS=1

ms=$(uploaded $W_HTTP) || STATUS=1
storage $W_HTTP | jq -c '{storage: .}' | rec w2-storage-at-the-end
storage $R_HTTP | jq -c '{storage: .}' | rec r1-storage-at-the-end
ms=$(stop magpie-r1); journal magpie-r1 all; jq -n -c --argjson ms "$ms" '{stopMs: $ms}' | rec r1-stop
ms=$(stop magpie-w2); journal magpie-w2 all; jq -n -c --argjson ms "$ms" '{stopMs: $ms}' | rec w2-stop
log "done, status $STATUS"
finish $STATUS
