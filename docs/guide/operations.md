# Run Magpie for a company

This page is for the person who runs `magpie-server` for a team or for many customers. It shows how to turn on each part, with commands that were run on 2026-12-04 (macOS, the code of `main`). Every flag, with its default: [`crates/server/README.md`, "Run it"](../../crates/server/README.md#run-it).

You need `magpie-server` on your `PATH` ([quick-start.md](quick-start.md)), and `curl`. The commands below run in an empty folder.

## The basics

- **One store is one folder.** It holds every span, index and log. Back up the folder, and you back up the store ([Backup](#backup)). From the next release (not in 0.1.0), `magpie-server backup` copies it while the server runs.
- **One writer per folder.** Only one process may write to a store at a time. A second one is refused. With many app instances, they all send to one server: that server is the writer.
- **A write is searchable after the next commit.** The server commits every 0.5 s, and a commit takes some time too: 1.1 to 1.2 s in all on the test machine while other builds ran. The commands below wait 2 s after a send.
- **Stop it with SIGINT or SIGTERM** (Ctrl-C, `kill`, `docker stop`). The server waits for the requests in progress and closes the store. With the default `--durability disk`, a `kill -9` loses no accepted write either ([Durability](#durability)).
- **Health check:** `GET /healthz` answers `ok`. It needs no key.
- **Containers:** from release 0.1.0 on, the image is `ghcr.io/magpiedb/magpie-server` (amd64 and arm64); the `Dockerfile` in the repo root builds it from the sources. The image runs as a user without rights and has a health check (`GET /healthz`). The Compose file was run on 2026-12-06 and the Kubernetes file on 2026-12-07 (k3s v1.31, one node), both with the image 0.1.0: [`crates/server/README.md`, "Docker"](../../crates/server/README.md#docker).

## API keys

Without keys, the server has no authentication. So by default it listens on `127.0.0.1` only. Before you open it to other machines, turn on keys and TLS.

Make a key. The line for the key file goes to stdout; the key goes to stderr, and only this once. The file holds a SHA-256 of the key, not the key.

```sh
magpie-server keygen --tenant default --rights read,write >> keys.jsonl 2> key.txt
chmod 600 key.txt   # it holds the key: for you only
KEY=$(tail -n 1 key.txt)
echo "${KEY:0:4}... is ${#KEY} characters"
```

```text
mgp_... is 68 characters
```

When your app has the key, delete `key.txt`. Start the server with the key file:

```sh
magpie-server --dir ./traces --auth keys --keys-file keys.jsonl
```

Keep the server open. In a second terminal, in the same folder, read the key and send a request without it (`401`) and with it:

```sh
KEY=$(tail -n 1 key.txt)
curl -s -o /dev/null -w '%{http_code}\n' localhost:4318/v1/count -d '{}'
curl -s localhost:4318/v1/count -H "authorization: Bearer $KEY" -d '{}'
```

```text
401
{"count":0}
```

- A key has the right `read` (queries and exports), `write` (OTLP, scores, deletes, purge), or both. An app that sends traces needs `write`; a dashboard needs `read`.
- A key with no right for a route gets `403`.
- The server reads the key file every 2 s. A new line works, and a removed line stops working, within about 2 s, with no restart. To revoke a key, delete its line.
- With one store (`--dir`), keys belong to the tenant `default`.
- OpenTelemetry SDKs send the key with `OTEL_EXPORTER_OTLP_HEADERS="authorization=Bearer%20mgp_..."` ([opentelemetry.md](opentelemetry.md)).

<!-- check: stop -->

## TLS

`--tls-cert` and `--tls-key` turn on TLS on both ports. Give the certificate chain (PEM, the server's certificate first) and its private key (PEM). For a test, make a CA and a certificate for `localhost` with `openssl`. The server certificate must not be a CA (`basicConstraints=CA:FALSE`): rustls clients, `magpie-server doctor` among them, refuse it (`CaUsedAsEndEntity`):

```sh
printf 'subjectAltName=DNS:localhost,IP:127.0.0.1\nbasicConstraints=CA:FALSE\n' > ext.cnf
openssl req -x509 -newkey rsa:2048 -nodes -keyout ca.key -out ca.pem -days 30 -subj /CN=my-test-ca 2> /dev/null
openssl req -newkey rsa:2048 -nodes -keyout key.pem -out server.csr -subj /CN=localhost 2> /dev/null
openssl x509 -req -in server.csr -CA ca.pem -CAkey ca.key -set_serial 1 -days 30 -extfile ext.cnf -out cert.pem 2> /dev/null
```

Stop the server (Ctrl-C) and start it again with keys and TLS:

```sh
magpie-server --dir ./traces --auth keys --keys-file keys.jsonl --tls-cert cert.pem --tls-key key.pem
```

In the second terminal, use `https://` and trust your CA:

```sh
KEY=$(tail -n 1 key.txt)
curl -s --cacert ca.pem https://localhost:4318/v1/count -H "authorization: Bearer $KEY" -d '{}'
```

```json
{"count":0}
```

- TLS 1.2 and 1.3 (rustls). The HTTP port then speaks HTTPS only: a plain `http://` request fails (curl: `Received HTTP/0.9 when not allowed`), and the server logs `InvalidContentType`.
- A new certificate needs a restart. At start the server prints the end date of the certificate. When the server's own certificate (the first of the file) is not valid now, the server does not start (exit code 1). When the key does not match the first certificate (for example, the CA is first in the file), the server does not start either: `TLS: keys may not be consistent: KeyMismatch`. Another certificate of the file that is not valid now only gets a warning with its place in the file. One that ends within 30 days gets a warning at start and once a day (for a certificate of under 90 days: within a third of its time). After the end, an error line every hour.
- A failed TLS handshake is logged: the first at once, then at most one line a minute with a count and the reason (for example `received fatal alert: CertificateExpired`). If your clients cannot connect, look there.
- No client certificates (mTLS).
- A proxy that ends TLS (nginx, Caddy, a cloud load balancer) works too: run the server without `--tls-*` on a private address behind it, and pass the `authorization` header on. For gRPC, the proxy must speak HTTP/2 to the server.
- To accept connections from other machines: `--http-addr 0.0.0.0:4318 --grpc-addr 0.0.0.0:4317`.

<!-- check: stop -->

## Tenants: one store per customer

With `--tenants-dir`, each tenant has its own store in its own folder. No query sees the spans of another tenant. To delete a tenant, stop the server and delete its folder.

The tenant of a request comes from its API key. Make keys for two tenants:

```sh
magpie-server keygen --tenant acme --rights write >> tenant-keys.jsonl 2> acme-app.txt
magpie-server keygen --tenant acme --rights read >> tenant-keys.jsonl 2> acme-dashboard.txt
magpie-server keygen --tenant globex --rights read,write >> tenant-keys.jsonl 2> globex.txt
chmod 600 acme-app.txt acme-dashboard.txt globex.txt   # they hold the keys: for you only
```

```sh
magpie-server --tenants-dir ./tenants --auth keys --keys-file tenant-keys.jsonl
```

Keep the server open. In a second terminal, in the same folder, read the keys. Then the app of `acme` sends one agent run. `scripts/send-trace.sh` makes a run with three spans:

```sh
ACME_APP=$(tail -n 1 acme-app.txt) ACME_DASHBOARD=$(tail -n 1 acme-dashboard.txt) GLOBEX=$(tail -n 1 globex.txt)
"$REPO/scripts/send-trace.sh" --url http://127.0.0.1:4318 --key "$ACME_APP" > /dev/null
sleep 2   # the next commit makes it searchable
```

`acme`'s dashboard sees it. `globex` has no store yet (`404`). The app key cannot read (`403`):

```sh
curl -s localhost:4318/v1/count -H "authorization: Bearer $ACME_DASHBOARD" -d '{}'; echo
curl -s -o /dev/null -w '%{http_code}\n' localhost:4318/v1/count -H "authorization: Bearer $GLOBEX" -d '{}'
curl -s -o /dev/null -w '%{http_code}\n' localhost:4318/v1/count -H "authorization: Bearer $ACME_APP" -d '{}'
```

```text
{"count":3}
404
403
```

When each app has its key, delete the three `.txt` files.

- A tenant id is 1 to 64 characters of `a-z`, `0-9`, `_` and `-`. Lower case only.
- A tenant's store is made at its first write, opens at its first request, and closes after `--tenant-idle-secs` (300) with no request. At most `--max-open-tenants` (100) stores are open at once ([Memory and threads](#memory-and-threads)).
- `--auth trusted-header` is the other way: the server trusts the header `x-magpie-tenant`. Use it only behind a proxy or a Collector that checks the caller and sets the header.
- One mask policy, one price table and one retention for all tenants in this version.
- Not with `--s3` ([limits.md](limits.md#server)).

<!-- check: stop -->

## Retention

`--retention 30d` keeps spans for 30 days (also `h`, `m`, `s`). The server drops older spans by itself: when a store opens, and then every 10 minutes. With tenants, it opens each tenant's store once an hour to do it. It prints no line about it: the start line counts the spans before the drop, and `GET /v1/storage` shows what is left.

The sample data of [queries.md](queries.md) has times in 1970. So with any retention, it all goes when the server opens the store:

```sh
jq -c '.spans[], .scores[]' "$REPO/testdata/query-examples.json" > sample.ndjson
magpie-server import --dir ./old --format magpie sample.ndjson > /dev/null
magpie-server --dir ./old --retention 30d
```

```sh
sleep 2   # the drop runs in the background after the start
curl -s localhost:4318/v1/count -d '{}'; echo
curl -s localhost:4318/v1/traces/find -d '{"limit": 0}'; echo
curl -s localhost:4318/v1/storage | jq -c '{spans, traces}'
curl -sN localhost:4318/v1/export/scores -d '{}' | jq -c '{traceId, name}'
```

```text
{"count":0}
{"count":0,"traces":[],"nextCursor":null}
{"spans":0,"traces":0}
{"traceId":"t9","name":"helpful"}
```

- The drop at the start runs in the background. For a moment after the start (about 1 s with this small store), queries can still find the old spans.
- The score on `t9` stays: the sample has no span of `t9`. A score on a trace id that has no span, or on a session that never had a trace, is never dropped: nothing says how old it is. Delete it with `{"traceIds": [...]}` or `{"sessionId": ...}` (below).
- The cutoff is `now - retention`, rounded down to a whole hour. A span is gone at most 1 hour and 10 minutes after it got too old (about 2 hours and 10 minutes for a tenant with no requests), plus the time of the drop.
- A trace with no span left goes with its summary and its scores. A session with no trace left loses its scores. A trace with spans on both sides of the cutoff keeps the newer spans.
- Old data goes as whole files. The one file that crosses the cutoff keeps its old spans on disk (not in any answer) until all of it is old. So there is no fixed time by which the bytes of a dropped span leave the disk. For a privacy request, use a delete and a purge (below).

<!-- check: stop -->

## Deletes for privacy, and purge

A person asks you to delete their data (a GDPR request). Delete every trace of that user, then take the bytes off the disk.

```sh
magpie-server --dir ./traces
```

```sh
"$REPO/scripts/send-trace.sh" --url http://127.0.0.1:4318 --user user-42 > /dev/null
"$REPO/scripts/send-trace.sh" --url http://127.0.0.1:4318 --user user-7 > /dev/null
curl -s localhost:4318/v1/traces/delete -H 'content-type: application/json' -d '{"userId": "user-42"}'; echo
curl -s -X POST localhost:4318/v1/purge -H 'content-type: application/json' | jq -c '{segmentsWithDeleted}'
curl -s localhost:4318/v1/traces/find -d '{"filter": {"userId": "user-42"}, "limit": 0}'
```

```text
{"tracesDeleted":1,"spansDeleted":3,"scoresDeleted":0,"segmentsTouched":...,"segmentsWithDeleted":...}
{"segmentsWithDeleted":0}
{"count":0,"traces":[],"nextCursor":null}
```

- `segmentsTouched` and `segmentsWithDeleted` count files of the store; they depend on the commits before.
- `POST /v1/traces/delete` takes one of `{"userId": ...}`, `{"sessionId": ...}`, `{"traceIds": [...]}` or `{"filter": traceFilter}` (the filters of [queries.md](queries.md)). It deletes whole traces: every span, the summary and the scores. A trace with spans of two users goes whole. With none of the four (`{}`) or with two, the answer is `400` with `bad request body: expected value at line 1 column ...`: the message does not name the four.
- The answer comes after the commit: from then on no query returns the data, and a crash leaves the store before the delete or after it.
- The bytes stay in the store's files until those files are written again (`segmentsWithDeleted` counts them). `POST /v1/purge` writes them again now. With `"segmentsWithDeleted": 0`, no file of the store holds data that was deleted before the call. A purge can take minutes on a large store: give the client a long timeout. Delete all the users of one request first, then purge once.
- The answer of a purge also has `bytesBefore` and `bytesAfter`, the size of the store. Each part of the store that a purge writes has a fixed part of a few KB, also when it holds very little. So on a very small store, `bytesAfter` can be larger than `bytesBefore`.
- A span that arrives after the delete is kept, also of the same user.
- Copies outside the store folder (backups, exports, S3) are not touched.
- Both routes need the `write` right, and `Content-Type: application/json` (`curl -d` alone sends another type: `415`).

<!-- check: stop -->

## Masking private data

With `--mask`, the server replaces private data in every span and score **before** it is stored. No file of the store holds the original text, and no search finds it. It is off by default.

```sh
cat > mask.json <<'EOF'
{
  "rules": [
    {"builtin": "email"},
    {"builtin": "secret"},
    {"builtin": "credit_card", "replace": "<card>"},
    {"name": "order", "pattern": "ORD-[0-9]{8}"}
  ],
  "dropAttributes": ["customer.address"]
}
EOF
printf 'Card 4111 1111 1111 1111, mail bob@example.com, order ORD-12345678\n' | magpie-server mask-test --mask mask.json 2> /dev/null
```

```text
Card <card>, mail [EMAIL], order [ORDER]
```

`mask-test` tries a policy on a text and stores nothing. Then start the server with it:

```sh
magpie-server --dir ./masked --mask mask.json
```

```sh
"$REPO/scripts/send-trace.sh" --url http://127.0.0.1:4318 --text "My mail is bob@example.com" > /dev/null
sleep 2
curl -s localhost:4318/v1/count -d '{"filter": {"text": {"phrase": "bob example com"}}}'; echo
curl -s localhost:4318/v1/count -d '{"filter": {"text": {"words": "EMAIL"}}}'; echo
curl -s localhost:4318/v1/mask
```

```text
{"count":0}
{"count":2}
{"droppedAttributes":0,"enabled":true,"rules":[{"masked":2,"name":"email"},{"masked":0,"name":"secret"},{"masked":0,"name":"credit_card"},{"masked":0,"name":"order"}]}
```

`send-trace.sh` puts the text into two spans (the agent run and the model call): two matches of `email`, and the address is found by no search.

- Built-in rules: `email`, `credit_card` (with the Luhn check), `ipv4`, `phone` (only numbers that start with `+`), `secret` (key shapes such as `sk-...`, AWS key ids, GitHub and Slack tokens, JWTs, `Bearer ...`, PEM keys). Each is narrow on purpose. None finds names of people. A `pattern` is a regex of the Rust `regex` crate.
- Masked: `input`, `output`, `error`, every text value in `attributes` and `events`, and the `label` and `comment` of a score. **Not masked:** ids (also `userId` and `sessionId`), `name`, `kind`, `model`, `service`, `environment`, `tags`, attribute keys, numbers. Do not put private data there.
- A wrong policy stops the start, with the name of the rule. A write never fails because of the policy.
- A new policy changes new writes only. For old data, use the deletes above.
- `GET /v1/mask` gives counts only, never a value.
- What each rule does not find, and the other limits: [`crates/server/README.md`, "Masking"](../../crates/server/README.md#masking).

<!-- check: stop -->

## Import

`magpie-server import` loads traces from files into a store: a Magpie export, OTLP/JSON files of the OpenTelemetry Collector's `file` exporter, or LangSmith runs. **Stop the server first**, or import into a new folder: an import is a writer.

An OTLP/JSON file has one request per line (`jq -c . trace.json` makes one line of a request that is printed on many lines; else every line is skipped, and the import ends with exit 1 and `nothing was imported: ... Is --format otlp right?`):

```sh
cat > old-traces.json <<'EOF'
{"resourceSpans":[{"resource":{"attributes":[{"key":"service.name","value":{"stringValue":"support-bot"}}]},"scopeSpans":[{"spans":[{"traceId":"5b8efff798038103d269b633813fc60c","spanId":"eee19b7ec3c1b174","name":"chat gpt-4o","startTimeUnixNano":"1764500000000000000","endTimeUnixNano":"1764500002000000000","attributes":[{"key":"gen_ai.operation.name","value":{"stringValue":"chat"}},{"key":"gen_ai.prompt","value":{"stringValue":"Where is my refund?"}}]}]}]}]}
EOF
magpie-server import --dir ./imported --format otlp old-traces.json 2> /dev/null | jq -c '{format, lines, spans, skippedLines, spansInStore, tracesInStore}'
```

```json
{"format":"otlp","lines":1,"spans":1,"skippedLines":0,"spansInStore":1,"tracesInStore":1}
```

- Formats: `magpie` (the lines of `POST /v1/export` and `/v1/export/scores`), `otlp`, `langsmith`. A file that ends in `.gz` is read as gzip; `-` is the standard input.
- A bad line is skipped and counted; the first 10 are named in the summary. `--strict` stops at the first one.
- An import is safe to run again: every span replaces the stored span with the same ids. There is no resume: a stopped import starts from the first line again.
- The import writes in time order. So import old traces first, into an empty store, then go live.
- `--prices` and `--mask` work as on the server: give the import the same files.
- Memory (`--memory-mb`, default 1024), disk, and formats in full: [`crates/server/README.md`, "Import old traces"](../../crates/server/README.md#import-old-traces).

## Backup

Three ways work and were run here: `magpie-server backup` while the server runs (not in 0.1.0, it comes with the next release), export and import while the server runs, or a copy of the folder while it is stopped.

**1. `magpie-server backup`** (not in 0.1.0, it comes with the next release). It copies a store into a new folder while the server runs on it and takes writes. The copy is the last commit of the store, and a store of its own. Nothing in the store folder changes. The command reads the folder, not the API, so it needs no API key: run it on the machine of the store, as a user who can read the store folder.

```sh
magpie-server --dir ./store
```

```sh
"$REPO/scripts/send-trace.sh" --url http://127.0.0.1:4318 --count 3 > /dev/null
sleep 2
magpie-server backup --dir ./store --to ./backup-1 | jq -c '{spans, traces}'
```

```json
{"spans":9,"traces":3}
```

Each backup goes into a new folder or an empty one, for example one folder per run: `magpie-server backup --dir ./store --to "./backups/$(date -u +%Y-%m-%dT%H%M%SZ)"`. The JSON on stdout has `walSeq` (the last write in the copy), `spans`, `traces`, `files`, `bytes`, `seconds`, `from` and `to`. Exit code 0: the copy is whole; 1: there is no copy; 2: a wrong flag.

The copy holds every write of one commit of the store, the last one when the copy starts, and nothing after. The server commits 0.5 s after a write, so a write accepted just before the backup can be missing from it. A trace that was deleted or purged before that commit is not in the copy.

To restore, stop the server of `store` (Ctrl-C in its terminal). Then start a server on the copy, or put the copy in the place of the store folder and start the server as before (the `curl` in a second terminal):

```sh
magpie-server --dir ./backup-1
```

```sh
curl -s localhost:4318/v1/count -d '{}'
```

```json
{"count":9}
```

<!-- check: stop -->

- **When a backup fails** (a full disk, a read error), the command deletes what it copied and ends with exit code 1 and the reason. Before it copies, it looks at the free space of the target volume: a backup that does not fit ends with `DISK_FULL:` at once. On the volume of the store it also leaves free the space that the store keeps there: give the backup the `--min-free-mb` of your server (by default 5% of the volume, at most 1 GiB).
- **After a crash of the server**, with writes that it had accepted but not committed: they are only in its write log. A backup with no server running copies nothing and ends with exit code 1 (`1 accepted write is only in the write log`). Start the server on the store once (it applies the log when it starts), then make the backup. With `--tenants-dir`, the server opens a tenant's store only at the first request for that tenant: after the restart, send one request for that tenant (for example a count as that tenant), then make the backup.
- **On a busy server** the backup can wait before it copies, while the server is in the middle of a commit. The command says so on stderr, after 2 s and then every 30 s, and starts to copy by itself. It gives up after 10 minutes, with exit code 1. With no server running it does not wait: a server that was killed in the middle of a commit leaves a store that only the next start repairs, so the backup ends at once with `no writer runs`. Start the server on the store once, then make the backup.
- **A backup that is killed** leaves the file `backup-unfinished` in its folder, and no server opens that folder (`a backup into this folder did not finish (the file backup-unfinished is there): it is not a whole store`). Delete the folder, and run the backup again.
- **Tenants.** `magpie-server backup --tenants-dir ./tenants --to ./tenants-backup` copies every tenant into `<to>/<tenant>`, each at its own last commit; `--tenant <id>` copies one tenant into `<to>`. A server starts on the copy with the same flags. Until every tenant is copied, the folder `<to>` holds the file `backup-unfinished`, and a server does not start on it as `--tenants-dir`. A tenant that fails does not stop the others: the JSON names it in `failed`, the exit code is 1, and the file stays.
- **S3.** On the writer of `--s3`, back up its `--dir`: the copy is a local store, not a writer of the bucket. The `--cache-dir` of a read-only server is not a store, and the command refuses it.
- **Limits.** Linux and macOS only: on another system the command refuses. Each backup copies the whole store; there is no incremental backup. While a copy runs, the files that a merge of the server removes keep their disk space until the copy ends.

**2. Export, then import.** The server keeps running. The export is the commit of the moment of the request.

```sh
magpie-server --dir ./live
```

```sh
"$REPO/scripts/send-trace.sh" --url http://127.0.0.1:4318 --count 3 > /dev/null
sleep 2
curl -sN localhost:4318/v1/export -d '{}' > backup-spans.ndjson
curl -sN localhost:4318/v1/export/scores -d '{}' > backup-scores.ndjson
wc -l < backup-spans.ndjson | tr -d ' '
```

```text
9
```

<!-- check: stop -->

To restore, import both files into an empty folder:

```sh
magpie-server import --dir ./restored --format magpie backup-spans.ndjson backup-scores.ndjson 2> /dev/null | jq -c '{spansInStore, tracesInStore}'
```

```json
{"spansInStore":9,"tracesInStore":3}
```

The import keeps one span per trace id and span id. A store of `magpie-server` has only one: the server writes with `upsert`. A store that the library's `write` filled can hold two copies of a span. Its export has both, but the restored store keeps one, so it has fewer spans and other sums. A copy of the stopped folder keeps both.

**3. Stop the server, copy the folder.** A store folder that no process has open is a whole store. Stop the server of `live` first (Ctrl-C in its terminal). Then copy the folder, and start a server on the copy (the `curl` in a second terminal):

```sh
cp -R live live-copy
```

```sh
magpie-server --dir ./live-copy
```

```sh
curl -s localhost:4318/v1/count -d '{}'
```

```json
{"count":9}
```

<!-- check: stop -->

- A copy of the folder with `cp` **while the server writes** is not tested. Do not rely on it: use `magpie-server backup` (from the next release), the export, or stop the server.
- A disk snapshot of the whole volume (for example an EBS snapshot) is not tested either.
- With `--s3`, the bucket is a copy that is at most about 10 s behind ([S3](#s3)).
- A backup holds private data. Deletes and purges do not touch it: delete old backups by your own rule.

## S3

`--s3 s3://<bucket>/<prefix>` keeps the store in a bucket too. **Tested with MinIO on this machine, and once on Amazon S3 from one EC2 machine with an instance role** (2026-12-05, `docs/FINDINGS.md` F95, the EC2 run: the S3 test list, and a deployment with 809,982 spans sent over OTLP, every one read back; one run, [limits.md](limits.md#s3)). The faults of a real service (a lost answer, `503 SlowDown`, a slow bucket) are tested with a proxy that makes them on purpose (`docs/FINDINGS.md` F88). What to set up on AWS: [On Amazon S3](#on-amazon-s3) below.

The keys and the region come from the usual AWS variables:

<!-- check: skip -->
```sh
export AWS_ACCESS_KEY_ID=... AWS_SECRET_ACCESS_KEY=... AWS_REGION=us-east-1
```

**The writer** has the store on its local disk, as without S3, and uploads its commits to the bucket (at most one upload per 10 s):

```sh
magpie-server --dir ./writer --s3 s3://my-bucket/traces
```

```sh
"$REPO/scripts/send-trace.sh" --url http://127.0.0.1:4318 > /dev/null
sleep 12
curl -s localhost:4318/v1/storage | jq -c '{mode, spans, uploads: (.uploads > 0), fenced, lastError}'
```

```json
{"mode":"s3-writer","spans":3,"uploads":true,"fenced":null,"lastError":null}
```

**A read-only server** answers queries from the bucket, on any machine, with a block cache on its disk. Run as many as you need:

```sh
magpie-server --s3 s3://my-bucket/traces --read-only --cache-dir ./cache --http-addr 127.0.0.1:4320 --grpc-addr 127.0.0.1:4319
```

```sh
curl -s localhost:4320/v1/count -d '{}'
```

```json
{"count":3}
```

<!-- check: stop -->

- For a service that is not AWS (MinIO, others): `--s3-endpoint http://host:9000`.
- **One writer per prefix.** A second writer is refused while the first one's lease (60 s) is fresh. `--s3-take-over` starts it anyway; the old writer then refuses writes (`503`, "fenced"). A clean stop does not end the lease: to move the writer, wait up to 60 s, or give `--s3-take-over` after the old one printed `the last commit is in the bucket` (nothing is lost then).
- **What can be lost:** if the writer's disk is lost, the writes after its last upload are lost (about 10 s with the defaults, **while the bucket can be reached**). If only the process dies, nothing is lost: start it again on the same folder.
- **While the bucket cannot be reached, the writer goes on taking writes**, and the bucket falls behind for as long as that lasts. `GET /v1/storage` says how far: `walSeq` is the last write in the bucket, `localWalSeq` the last one on the disk, `notUploadedForMs` how long the oldest commit that is not in the bucket has waited (`null`: nothing waits), `lastError` why. Watch `notUploadedForMs`. After the lease (60 s) another writer may start from the bucket; the first one is then fenced, and its writes since its last upload are in its folder only.
- A read-only server is behind the writer by up to the upload interval plus 5 s. When its look at the bucket fails, it goes on answering from what it has: `lastRefreshAgeMs` and `lastRefreshError` in its `GET /v1/storage` say since when and why. A query that needs a part that is not in its cache fails until the bucket is back: `500` with `S3 request failed (GET seg): could not connect`, or an export that ends early. No restart is needed.
- **`--s3-refresh` of a read-only server must be at most half of the writer's `--s3-gc-grace`** (5 s against 30 min with the defaults). With more, it does not start: the writer's cleanup could delete a file under it.
- An empty `--dir` with a store in the bucket: the writer downloads the store and goes on.
- The server checks at start that the bucket refuses a second create of one object (`If-None-Match`). Without that it does not start.
- An error of the S3 service is shown as its kind, its HTTP status and its error code only, for example `S3 request failed (PUT seg): no permission, HTTP 403 AccessDenied`: never a URL, a key id or the body of the answer.
- Every flag and every case of folder against bucket: [`crates/server/README.md`, "S3"](../../crates/server/README.md#s3). The design: [`docs/S3.md`](../S3.md).

### On Amazon S3

Read from the AWS documentation and from the code, and **run once on AWS** from EC2 with an instance role and the writer policy below (`docs/FINDINGS.md` F95, the EC2 run). The whole list, with a link to the AWS page for each point: [`docs/S3.md`, section 7](../S3.md#7-amazon-s3-what-to-set-up-and-what-is-not-supported).

**The bucket.** A general purpose bucket, storage class S3 Standard, with its default encryption (SSE-S3). Block Public Access on. `AWS_REGION` must be the region of the bucket: it is never looked up, and without it `us-east-1` is taken.

**Credentials.** Keys in the environment (`AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY`, `AWS_SESSION_TOKEN`), or a role: of an EC2 instance, of an ECS task, of an EKS service account. Keys in the environment win over a role and are never renewed. **A profile or an `aws sso login` alone does not work**: the server does not read `~/.aws`. From a profile:

<!-- check: skip -->
```sh
eval "$(aws configure export-credentials --profile my-profile --format env)"
```

**The least permissions of a writer** (bucket `BUCKETNAME`, prefix `PREFIX`). A read-only server needs only the first statement for `PREFIX/manifest/*` and `s3:GetObject` on `manifest/*` and `seg/*`.

<!-- check: skip -->
```json
{
  "Version": "2012-10-17",
  "Statement": [
    { "Effect": "Allow", "Action": "s3:ListBucket", "Resource": "arn:aws:s3:::BUCKETNAME",
      "Condition": { "StringLike": { "s3:prefix": ["PREFIX/manifest/*", "PREFIX/seg/*", "PREFIX/probe/*"] } } },
    { "Effect": "Allow", "Action": "s3:GetObject",
      "Resource": ["arn:aws:s3:::BUCKETNAME/PREFIX/manifest/*", "arn:aws:s3:::BUCKETNAME/PREFIX/seg/*", "arn:aws:s3:::BUCKETNAME/PREFIX/probe/*"] },
    { "Effect": "Allow", "Action": ["s3:PutObject", "s3:DeleteObject"],
      "Resource": ["arn:aws:s3:::BUCKETNAME/PREFIX/manifest/*", "arn:aws:s3:::BUCKETNAME/PREFIX/seg/*", "arn:aws:s3:::BUCKETNAME/PREFIX/probe/*"] },
    { "Effect": "Allow", "Action": "s3:AbortMultipartUpload", "Resource": "arn:aws:s3:::BUCKETNAME/PREFIX/seg/*" }
  ]
}
```

With SSE-KMS as the bucket's default encryption: also `kms:GenerateDataKey` and `kms:Decrypt` (a reader: `kms:Decrypt`) on the one key, and the key policy must allow the role.

**Lifecycle rules.**

- **Never** a rule that expires or moves current objects under the store's prefix (for example "delete everything after 30 days", or a move to Glacier). A file of the store is written once and read for as long as the index needs it. Such a rule deletes live data.
- **Add** a rule that gives up unfinished multipart uploads after 1 to 7 days (`AbortIncompleteMultipartUpload`). A writer that is killed in the middle of a big file leaves parts that cost money, and Magpie's cleanup cannot see them.
- With versioning on, a delete only hides an object: the old version stays and is billed, also data that you deleted for privacy. Add a rule that expires noncurrent versions.

**Not supported:** directory buckets (S3 Express One Zone; refused at the start), Object Lock with a default retention (the server does not start), access points, archive storage classes for the store's objects.

**Limits:** one file of the store can be at most about 97.6 GiB (10,000 parts of 10 MiB). A prefix can be any text up to 800 bytes with no empty part, no part `.` or `..` and no control character; the keys in the bucket are exactly `<prefix>/manifest/...`, `<prefix>/seg/...` and `<prefix>/probe/...`.

**The first day:** `wire` in `GET /v1/storage` counts every request to the service (each try, by the kinds of the price list). Read it before you guess the bill. One whole test run against your own bucket, with a cleanup: `scripts/s3-real-run.sh --help`. Run it in a clone of the repo at the tag of your server; it builds the S3 tests, so it needs `cargo` too.

## Durability

`--durability` says what an accepted write survives. The server answers `200` only after that.

| value | an accepted write survives | use it for |
|---|---|---|
| `disk` (default) | a crash of the machine. The write is in the write log on disk before the answer. | live traffic |
| `os` | a crash of the server process, not of the machine | faster writes, if a machine crash may lose the last moment |
| `none` | nothing after the last commit (the commit is about every 0.5 s) | imports and loads that you can run again |

A restart replays the write log. The crash tests (`kill -9` in the middle of writes, with checked answers) are in `docs/FINDINGS.md` F17. A live demo of one: [`docs/DEMO.md`](../DEMO.md), step 7.

On macOS, `disk` flushes with `F_FULLFSYNC`. It is slow, and it slows every other writer on the machine.

To survive the loss of the disk too, an app that uses the Rust library can give every record of the write log to a second place before a write returns (a log sink; not in 0.1.0, it comes with the next release): [log-sink.md](log-sink.md).

## Upgrades and the store version

A store has a format version. The file `store.json` in the folder holds it, and so does each commit. Every build checks it before it changes a byte (the "door"). A build opens only a store of its own version. It refuses an older or a newer one, and says what to do:

<!-- check: sh mkdir -p other-version && printf '{"format":"magpie-store","compat":12}' > other-version/store.json -->
```sh
magpie-server import --dir ./other-version --format magpie /dev/null 2>&1 | head -n 1
```

```text
magpie-server import: cannot open store ./other-version: io: ./other-version/store.json: format version 12, and this build of magpiedb reads format version 14 only. An earlier build of Magpie wrote it, and this build does not read that format (there is no upgrade from a build before release 1). Export the store with the build that wrote it (`Store::export` and `Store::export_scores`, or POST /v1/export and /v1/export/scores of its server), and load the export into a new store with `magpie-server import`. Nothing was changed.
```

A server, the Node package and the Python package refuse the store with the same message.

So, today:

- **From 0.1.0 to the next release there is nothing to upgrade.** Both use format 14: stop the server, change the program, start it on the same folder. The way back is the same.
- **In 0.1.0 there is no upgrade in place.** A store of another format is moved with export and import: export with the old build, import with the new one ([Import](#import), [Backup](#backup)). The import keeps one copy of a span that the library's `write` stored twice.
- Not in 0.1.0, it comes with the next release: `magpie-server upgrade` upgrades a store in place when a later release changes the format. It keeps the old files until you finalize, so you can go back. The steps: [`crates/server/README.md`, "Upgrade a store in place"](../../crates/server/README.md#upgrade-a-store-in-place).
- A newer store in an older build is refused too, and nothing is changed: go back to the newer build.
- A folder with files and no `store.json` is refused. A new store needs an empty folder.
- The design of the upgrade in place: [`docs/DESIGN-UPGRADE.md`](../DESIGN-UPGRADE.md), part B.

## What an error means

An error of the query API is `{"error": "message"}`. Two have no body: a `405` (wrong method) and a `404` for a path that is not a route. An OTLP error over HTTP (but for a `415` of an unknown content type, which answers in plain text) is a `google.rpc.Status`, as `{"code":3,"message":"..."}`: read the HTTP status, not this `code`, which is 14 for `429` and `503`, 8 for `413`, and 3 for the other `4xx` codes, also `401` and `403`. The message never quotes the request: a prompt or an email in a filter does not come back, also not in logs. It names the place and the kind of problem, and a short hash of what it cut out.

| HTTP | gRPC | meaning | what to do |
|---|---|---|---|
| `400` | `INVALID_ARGUMENT`, `INTERNAL` | a bad request: unknown field, wrong type, a filter deeper than 32 levels, a body that is not OTLP | fix the request; do not retry |
| `401` | `UNAUTHENTICATED` | no API key, or a key that is not in the file | send `authorization: Bearer <key>` |
| `403` | `PERMISSION_DENIED` | the key has no right for this route; another tenant's header; a request from a page of another site (`CROSS_SITE`); a host name that is not allowed (`HOST_NOT_ALLOWED`) | use the right key; see `--allowed-host`; your own web app on another origin: `--cors-origin` (after 0.1.0; `crates/server/README.md`, "CORS") |
| `404` | | no such trace, span or session; a tenant with no store yet | |
| `405` | `FAILED_PRECONDITION` | a write to a read-only server (S3 reader); a wrong method on a path of the API (the `Allow` header names the right one) | write to the writer; use the method of the route |
| `408` | | the body did not arrive within `--body-timeout` (60 s); OTLP over HTTP gets `503` with `Retry-After` instead, gRPC `DEADLINE_EXCEEDED` | |
| `413` | `RESOURCE_EXHAUSTED` | too large: the body (64 MiB), the spans of one request (100,000), one list (10,000 items), or the memory of the decode | send smaller batches |
| `415` | | a write without `Content-Type: application/json`, or an unknown OTLP content type | set the header |
| `429` | `UNAVAILABLE` | 16 writes run and 64 wait: the server is busy (`Retry-After: 1`). Over HTTP the server still reads the refused body to its end (at most `--max-body-bytes`, within `--body-timeout`) and drops it, so a client that sends its whole body before it reads gets the `429`, not a broken connection | retry later (OTLP SDKs do) |
| `500` | | a bug. In 0.1.0 also a write of scores on a full disk (fixed after 0.1.0: `503`) | report it ([`SECURITY.md`](../../SECURITY.md) if it is a security problem) |
| `503` | `UNAVAILABLE` | the store cannot write now (disk full, a tenant limit, the thread limit: `THREADS`), a slow OTLP body, or an S3 writer that was fenced. Over HTTP with `Retry-After: 1` | retry later (OTLP SDKs do) |

In 0.1.0 a `401`, `403`, `404`, `405` or `415` to a request with a body of 1 MB or more reached a client that sends its whole body before it reads (such as Python's `urllib`) as `Connection reset by peer` or `Broken pipe`. Fixed after 0.1.0: the server reads the rest of the body and drops it, at most `--max-body-bytes`, within `--body-timeout`.

Each limit is a flag: [`crates/server/README.md`, "Run it"](../../crates/server/README.md#run-it) and "Limits". In the library (Rust, Node, Python) an error is an exception with the full message.

## Memory and threads

| | measured | source |
|---|---|---|
| threads of one open store | 13 and one more for each CPU up to 8: 21 with 8 or more CPUs, 17 with 4. Before any write and after a commit, whatever the options | `crates/server/tests/threads.rs` (it fails when the number changes); `docs/FINDINGS.md` F25, F100 |
| memory of one open store, no data | about 7 MB | F25, `results/tenants-*.json` |
| memory of one open store after small writes | 11 to 25 MB | F25, `results/tenants-*.json` |
| the most open stores in one process on a Mac | 292 with no reserve in 0.1.0 (the 293rd failed: macOS stops a process at 6,144 threads). The server keeps 512 threads in reserve there: about 266 (8 or more CPUs) in 0.1.0; about 698 tenant stores with 8 threads each and one search pool (a computation, not a run) | F25; F100; F119 |
| the server, 16 OTLP writes at once, each an SDK's full batch (512 spans of 50 KB, 26 MB) | 1.0 to 1.3 GB peak (HTTP JSON, gRPC, HTTP protobuf) | F99, `results/anu87-sdk-batch/` |
| the server, 16 OTLP writes at once at the body limit (64 MiB) | 2.0 GB (JSON) to 2.7 GB (protobuf) peak | F99 |

- The write path of one store: a writer heap of 256 MB and a write queue of 256 MB. The store keeps its write memory to about 2 to 3 times the queue plus the heap. That is a rule of the code, not a measured peak.
- A tenant store gets 32 MB + 32 MB, so about 100 to 130 MB at most while it takes writes (by the same rule; not measured). Keep `--max-open-tenants` under the thread limit of your system (next lines).
- **Threads, with tenants.** One open tenant store holds 8 threads, and the process has one search pool of up to 8 threads for all stores (in 0.1.0: 13 and one more for each CPU up to 8 per store, 21 with 8 or more CPUs). Count `--max-open-tenants` x 8, plus the pool, plus the server's own (12 or 13 when idle and 33 to 38 under the load of F100 in [`docs/FINDINGS.md`](../FINDINGS.md), so count 40; up to 512 more while many requests wait for a store), plus the reserve. The idle number was measured with 0.1.0 on a Mac with 10 CPUs (`ps -M`, two runs), with no store open; one open tenant store added 21 threads then. The limit is `kern.num_taskthreads` on macOS (6,144, per process) and on Linux the pids limit of the container (`pids.max` of its own cgroup: Docker `--pids-limit`; it counts the threads of every process in the container), `ulimit -u` and `/proc/sys/kernel/threads-max`. For the default of 100 open stores set the pids limit to 4,096 or more (100 x 8 + 8 + 40 + 512 + 512 = 1,872; 3,164 with 0.1.0), or leave it unlimited. A pids limit of a Kubernetes POD (`podPidsLimit`) is not seen: on cgroup v2 a container sees only its own cgroup, and the limit of the pod is in the cgroup above it. The server then writes no warning and makes no check before an open; it still answers `503` `THREADS` when an open gets no thread, and opens a failed store again. With a limit of the pod, set `--max-open-tenants` by hand: threads of one store x stores + the server's own threads (count 40, and up to 512 more under load) must stay under the limit.
- **What the server does at the limit.** At its start it writes a `WARNING` line when `--max-open-tenants` does not fit the limit it reads, with the number of stores that fit. Before it opens a tenant's store it reads the limit again: with no room for the threads of one store and the reserve (an eighth of the limit, 16 to 512), it closes the store used longest ago first; while every open store is in use the request gets `503` with a text that starts with `THREADS:` and `Retry-After: 1`, and no folder is made for a new tenant. The reserve is there so that the commits of the open stores keep their threads.
- **If a commit gets no thread all the same** (another process of the container took them): that store stops taking writes (`503`), and the next request for its tenant opens it again, as a restart does. A query waits up to 1 s for the other requests of the tenant to end; a write never waits (it gets `503` at once while another request holds the store). The writes that were answered OK before are in the write log and are shown after that open. Until then, queries of that tenant answer from its last commit. A stop of the server opens such a store once more and closes it: the exit code is 0 when that works; when not, a log line names the tenant, and the next start applies its write log.
- Merges in the background use memory that these limits do not cover.
- **The trace ids of a busy store.** A store that gets many new traces keeps a small filter of its trace ids in memory, 2 bytes per trace: 20 MB for 10 million traces, and at most 512 MB (1 GB for the short time of its build). It is counted per open store: with many large tenants, count it for each one. Not measured in a server.
- The memory of the requests in flight has its own budget: `--ingest-memory-mb` (512) for the decodes of writes. The bodies (at most 16 at once, each at most `--max-body-bytes`) and the mapped spans are not in it: 16 full SDK batches of 50 KB model calls at once take about 1.3 GB, and 16 bodies of 64 MiB about 2.7 GB (F99). On a small machine (or a container with 1 GB of memory), lower the SDK's batch (`OTEL_BSP_MAX_EXPORT_BATCH_SIZE`, for example 128) together with `--max-body-bytes` and `--max-mapped-bytes`: a `--max-body-bytes` below the SDK's full batch refuses that batch with `413`, and the SDK does not send it again. Queries have no memory budget yet ([limits.md](limits.md#server)).
- Memory of an import: `--memory-mb`, with measured peaks in [`crates/server/README.md`, "Import old traces"](../../crates/server/README.md#import-old-traces).
