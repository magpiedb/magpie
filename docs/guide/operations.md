# Run Magpie for a company

This page is for the person who runs `magpie-server` for a team or for many customers. It shows how to turn on each part. Every part has a page with all the details on the docs site, and every flag with its default is [in the reference](https://docs.magpiedb.com/reference/server).

The commands were run on 2026-12-12 with release 0.1.0 on macOS, unless the text says otherwise.

You need `magpie-server` on your `PATH` ([quick-start.md](quick-start.md)).

## The basics

- **One store is one folder.** It holds every span, index and log. Back up the folder, and you back up the store ([Backup](#backup)). Since 0.2.0, `magpie-server backup` copies it while the server runs.
- **One writer per folder.** Only one process may write to a store at a time. A second one is refused. With many app instances, they all send to one server: that server is the writer.
- **A write is searchable after the next commit.** The first write that waits starts a 0.5 s timer, and the commit itself takes time too.
  - On a busy Mac, the median wait from an OTLP reply to finding the span was 1,207 ms over 40 sends (`results/user-review/searchable-delay.json`, F90).
- **Stop it with SIGINT or SIGTERM** (Ctrl-C, `kill`, `docker stop`). The server waits for the requests in progress and closes the store. With the default `--durability disk`, a `kill -9` loses no accepted write either ([Durability](#durability)).
- **Health check:** `GET /healthz` answers `ok`. It needs no key.
- **Containers:** the image is `ghcr.io/magpiedb/magpie-server` (amd64 and arm64). It runs as a user without rights and has a health check (`GET /healthz`). ([Docker](https://docs.magpiedb.com/operations/docker), [Kubernetes](https://docs.magpiedb.com/operations/kubernetes).)
  - The `Dockerfile` in the repo root builds it from the sources.
  - The Compose file was run on 2026-12-06 and the Kubernetes file on 2026-12-07 (k3s v1.31, one node), both with the image 0.1.0.

## API keys

Without keys, the server has no authentication. So by default it listens on `127.0.0.1` only. Before you open it to other machines, turn on keys and TLS.

Make a key:

```sh
magpie-server keygen --rights read,write >> keys.jsonl
```

```text
magpie-server: a new API key of tenant "default" (read,write). It is shown only now; the key file holds its hash:
mgp_34d3c9aba8b3859f...
```

The last line is the key: `mgp_` and 64 hex characters (cut here). Copy it now, because it is printed only this once. `keys.jsonl` holds a SHA-256 of the key, not the key.

Since 0.2.0, `keygen` can write the file itself. It prints the key and how to use it:

```sh
magpie-server keygen --rights read,write --keys-file keys.jsonl
```

Start the server with that file:

```sh
magpie-server --dir traces --auth keys --keys-file keys.jsonl
```

In a second terminal, let `doctor` try your key:

```sh
export MAGPIE_KEY=mgp_...
magpie-server doctor
```

When the key works, it says `All 5 checks passed.` It leaves one test span in the store, and prints the command that deletes it. With `curl`, send the key as `-H "authorization: Bearer $MAGPIE_KEY"`.

- With no key, or an unknown one, the answer is `401`.
- A key has the right `read` (queries and exports), `write` (OTLP, scores, deletes, purge), or both. An app that sends traces needs `write`; a dashboard needs `read`.
- A key with no right for a route gets `403`.
- The server reads the key file every 2 s. A new line works, and a removed line stops working, within about 2 s, with no restart. To revoke a key, delete its line.
- With one store (`--dir`), keys belong to the tenant `default`.
- Since 0.2.0, a key can have an end date: `magpie-server keygen --rights write --expires 2027-01-31`.
- OpenTelemetry SDKs send the key with `OTEL_EXPORTER_OTLP_HEADERS="authorization=Bearer%20mgp_..."` ([opentelemetry.md](opentelemetry.md)).

Every rule of the keys: [API keys and TLS](https://docs.magpiedb.com/operations/keys-tls#know-the-rules).

## TLS

`--tls-cert` and `--tls-key` turn on TLS on both ports. Give the certificate chain (PEM, the server's certificate first) and its private key (PEM):

```sh
magpie-server --dir traces \
  --auth keys --keys-file keys.jsonl \
  --tls-cert cert.pem --tls-key key.pem
```

Apps then send to `https://<host>:4318`.

For a test, this makes `cert.pem` and `key.pem` for `localhost`, for 30 days. Keep `basicConstraints=CA:FALSE`: rustls clients, `magpie-server doctor` among them, refuse a server certificate that is a CA (`CaUsedAsEndEntity`).

```sh
openssl req -x509 -newkey rsa:2048 -nodes -days 30 -subj /CN=localhost \
  -addext subjectAltName=DNS:localhost,IP:127.0.0.1 \
  -addext basicConstraints=CA:FALSE \
  -keyout key.pem -out cert.pem
```

No system trusts this certificate, so each client must be told to:

| client | how |
|---|---|
| `doctor` | `--ca cert.pem` |
| an OpenTelemetry SDK | `OTEL_EXPORTER_OTLP_CERTIFICATE=cert.pem` |
| `curl` | `--cacert cert.pem` |

With a certificate that your own CA signed, give the file of that CA. With one of a public CA, give nothing.

Check it with your key. The same five checks pass, now over TLS:

```sh
magpie-server doctor --url https://localhost:4318 --ca cert.pem
```

- TLS 1.2 and 1.3 (rustls). The HTTP port then speaks HTTPS only: a plain `http://` request fails.
- A new certificate needs a restart.
- The server does not start when its own certificate is not valid now, or when the key does not match it.
- A certificate that ends within 30 days gets a warning at start and once a day. ([Every case of a certificate](https://docs.magpiedb.com/operations/keys-tls#know-the-tls-rules).)
- If your clients cannot connect, look in the log: it names the reason of a failed TLS handshake (for example `received fatal alert: CertificateExpired`).
- No client certificates (mTLS).
- A proxy that ends TLS (nginx, Caddy, a cloud load balancer) works too. Run the server without `--tls-*` on a private address behind it, and pass the `authorization` header on. For gRPC, the proxy must speak HTTP/2 to the server.
- To accept connections from other machines: `--http-addr 0.0.0.0:4318 --grpc-addr 0.0.0.0:4317`.

## Tenants: one store per customer

With `--tenants-dir`, each tenant has its own store in its own folder. No query sees the spans of another tenant. To delete a tenant, stop the server and delete its folder.

The tenant of a request comes from its API key. Make a key for each customer:

```sh
magpie-server keygen --tenant acme --rights write >> keys.jsonl
magpie-server keygen --tenant acme --rights read >> keys.jsonl
magpie-server keygen --tenant globex --rights read,write >> keys.jsonl
```

Each command prints one key, only this once: copy it. Here the app of `acme` gets the key that writes, and the dashboard of `acme` the key that reads. Start the server:

```sh
magpie-server --tenants-dir tenants --auth keys --keys-file keys.jsonl
```

Run the app of `acme` once with its key, or send a sample run in its place:

```sh
export MAGPIE_KEY=mgp_...
curl -fsSL https://magpiedb.com/sample.sh | bash
```

Then open `http://127.0.0.1:4318`. The viewer asks for a key:

| key | what you see |
|---|---|
| the read key of `acme` | the runs of `acme`, and nothing else |
| the key of `globex` | `404`, `this tenant has no data`: `globex` has no store yet |
| the write key of `acme` | `403`, `this API key may not read` |

- A tenant id is 1 to 64 characters of `a-z`, `0-9`, `_` and `-`. Lower case only.
- A tenant's store is made at its first write, opens at its first request, and closes after `--tenant-idle-secs` (300) with no request. At most `--max-open-tenants` (100) stores are open at once ([Memory and threads](#memory-and-threads)).
- `--auth trusted-header` is the other way: the server trusts the header `x-magpie-tenant`. Use it only behind a proxy or a Collector that checks the caller and sets the header.
- One mask policy and one price table for all tenants. `--tenant-settings` gives a tenant [its own retention](https://docs.magpiedb.com/operations/data-lifecycle#a-retention-per-tenant).
- Not with `--s3` ([limits.md](limits.md#server)).

Every rule of tenants: [Tenants, keys and TLS](https://docs.magpiedb.com/reference/tenants-and-keys#tenants).

## Retention

```sh
magpie-server --dir traces --retention 30d
```

This keeps spans for 30 days (also `h`, `m`, `s`). The server drops older spans by itself: when a store opens, and then every 10 minutes. With tenants, it opens each tenant's store once an hour to do it.

The number of spans at the start of the server is from before the drop. Since 0.2.0, the log has one line for each drop. To see what is left, ask the store:

```sh
curl localhost:4318/v1/storage
```

```json
{
  "diskBytes": 87880,
  "mode": "local",
  "spans": 3,
  "traces": 1
}
```

- **When a span goes:** the cutoff is `now - retention`, rounded down to a whole hour. A span is gone at most 1 hour and 10 minutes after it got too old, plus the time of the drop. For a tenant with no requests it is about 2 hours and 10 minutes.
- **What goes with it:** a trace with no span left goes with its summary and its scores. A session with no trace left loses its scores. A trace with spans on both sides of the cutoff keeps the newer spans.
- **Not the bytes at once:** old data goes as whole files, so there is no fixed time by which the bytes of a dropped span leave the disk. For a privacy request, use a delete and a purge (below).

Scores with no span, the first second after a start, and a retention for each tenant: [Retention](https://docs.magpiedb.com/operations/data-lifecycle#what-goes-and-when).

## Deletes for privacy, and purge

A person asks you to delete their data (a GDPR request). You look what there is, delete it, and then purge: the delete removes the data from all answers, and the purge takes the bytes off the disk.

The commands use the user id `user-42`. With [API keys](#api-keys), add `-H "authorization: Bearer $MAGPIE_KEY"` to each one. To try it on made-up data first, send a sample run of that user:

```sh
curl -fsSL https://magpiedb.com/sample.sh | bash -s -- --user user-42
```

See what will go. `count` is the number of traces that have a span of this user, and the delete takes the same ones:

```sh
curl localhost:4318/v1/traces/find -d '{
  "anySpan": [{"userId": "user-42"}],
  "limit": 0
}'
```

```json
{
  "count": 1,
  "traces": [],
  "nextCursor": null
}
```

Delete them:

```sh
curl localhost:4318/v1/traces/delete \
  -H 'content-type: application/json' \
  -d '{"userId": "user-42"}'
```

```json
{
  "tracesDeleted": 1,
  "spansDeleted": 3,
  "scoresDeleted": 0,
  "segmentsTouched": 1,
  "segmentsWithDeleted": 2
}
```

Then take the bytes off the disk:

```sh
curl -X POST localhost:4318/v1/purge \
  -H 'content-type: application/json'
```

```json
{
  "segmentsWithDeleted": 0,
  "bytesBefore": 87710,
  "bytesAfter": 87880
}
```

To check the result, run the first command again: `count` is `0`. (The answer of the purge has more fields.)

- **What you can delete by:** exactly one of `{"userId": ...}`, `{"sessionId": ...}`, `{"traceIds": [...]}` or `{"filter": traceFilter}` (the filters of [queries.md](queries.md)). With none of the four or with two, the answer is `400`.
- **Whole traces go:** every span, the summary and the scores. A trace with spans of two users goes whole.
- **The answer of a delete comes after the commit.** From then on no query returns the data, and a crash leaves the store before the delete or after it.
- **A purge writes the files again** that still hold deleted bytes. With `"segmentsWithDeleted": 0`, no file of the store holds data that was deleted before the call.
- **A purge can take minutes** on a large store: give the client a long timeout. Delete all the users of one request first, then purge once.
- **What stays:** a span that arrives after the delete, also of the same user, and copies outside the store folder (backups, exports, S3).
- Both routes need the `write` right, and `Content-Type: application/json` (`curl -d` alone sends another type: `415`).

More: [Deletes and purge](https://docs.magpiedb.com/operations/deletes#how-the-two-routes-work).

## Masking private data

With `--mask`, the server replaces private data in every span and score **before** it is stored. No file of the store holds the original text, and no search finds it. It is off by default.

Say what to replace in a JSON file, `mask.json`:

```json
{
  "rules": [
    {"builtin": "email"},
    {"builtin": "secret"},
    {"builtin": "credit_card", "replace": "<card>"},
    {"name": "order", "pattern": "ORD-[0-9]{8}"}
  ],
  "dropAttributes": ["customer.address"]
}
```

`mask-test` masks a text and stores nothing:

```sh
echo 'Card 4111 1111 1111 1111, mail bob@example.com, order ORD-12345678' |
  magpie-server mask-test --mask mask.json
```

```text
Card <card>, mail [EMAIL], order [ORDER]
```

It also prints how many matches each rule had. Then start the server with the policy:

```sh
magpie-server --dir traces --mask mask.json
```

Run your app once, or send a sample run with an address in its prompt:

```sh
curl -fsSL https://magpiedb.com/sample.sh | bash -s -- --text "My mail is bob@example.com"
```

Open the run in the viewer (`http://127.0.0.1:4318`): the prompt is `My mail is [EMAIL]`. `GET /v1/mask` counts the matches of each rule:

```sh
curl localhost:4318/v1/mask
```

```json
{
  "droppedAttributes": 0,
  "enabled": true,
  "rules": [
    {"masked": 2, "name": "email"},
    {"masked": 0, "name": "secret"},
    {"masked": 0, "name": "credit_card"},
    {"masked": 0, "name": "order"}
  ]
}
```

The sample run has the text in two steps (the agent and the model call), so `email` has two matches.

- **Built-in rules:** `email`, `credit_card`, `ipv4`, `phone` and `secret` (API keys, tokens, PEM keys). Each is narrow on purpose, and none finds names of people. A `pattern` is a regex of the Rust `regex` crate.
- **Masked:** `input`, `output`, `error`, every text value in `attributes` and `events`, and the `label` and `comment` of a score.
- **Not masked:** ids (also `userId` and `sessionId`), `name`, `kind`, `model`, `service`, `environment`, `tags`, attribute keys, numbers. Do not put private data there.
- A wrong policy stops the start, with the name of the rule. A write never fails because of the policy.
- A new policy changes new writes only. For old data, use the deletes above.
- `GET /v1/mask` gives counts only, never a value.
- What each rule finds and does not find: [Masking](https://docs.magpiedb.com/reference/mapping-cost-masking#masking).

## Import

`magpie-server import` loads traces from files into a store: a Magpie export, OTLP/JSON files of the OpenTelemetry Collector's `file` exporter, or LangSmith runs. **Stop the server first**, or import into a new folder: an import is a writer.

```sh
magpie-server import --dir traces --format otlp old-traces.json
```

In the JSON line at the end, `spans` is how many spans were imported, `skippedLines` how many lines were bad, and `spansInStore` what the store has now.

An OTLP/JSON file has one request per line. If a request is printed over many lines, every line is skipped, and the import ends with exit 1 and `nothing was imported: ...`. Put it on one line first:

```sh
jq -c . trace.json > old-traces.json
```

- Formats: `magpie` (the lines of `POST /v1/export` and `/v1/export/scores`), `otlp`, `langsmith`. A file that ends in `.gz` is read as gzip; `-` is the standard input.
- A bad line is skipped and counted; the first 10 are named in the summary. `--strict` stops at the first one.
- An import is safe to run again: every span replaces the stored span with the same ids. There is no resume: a stopped import starts from the first line again.
- The import writes in time order. So import old traces first, into an empty store, then go live.
- `--prices` and `--mask` work as on the server: give the import the same files.
- Memory (`--memory-mb`), disk, and the formats in full: [Import](https://docs.magpiedb.com/reference/import).

## Backup

Three ways work and were run here: a copy of the folder while the server is stopped, export and import while the server runs, and `magpie-server backup` while the server runs.

**1. Stop the server, copy the folder.** A store folder that no process has open is a whole store:

```sh
cp -R traces traces-backup
```

To restore, start a server on the copy. It says at the start how many spans are in the store:

```sh
magpie-server --dir traces-backup
```

**2. Export, then import.** The server keeps running. The export is the commit of the moment of the request:

```sh
curl localhost:4318/v1/export -d '{}' > spans.ndjson
curl localhost:4318/v1/export/scores -d '{}' > scores.ndjson
```

To restore, import both files into a new folder:

```sh
magpie-server import --dir restored --format magpie spans.ndjson scores.ndjson
```

The output has one line of JSON (since 0.2.0 also a last line in words). Here are the fields that say it worked:

```json
{
  "spans": 9,
  "skippedLines": 0,
  "spansInStore": 9,
  "tracesInStore": 3
}
```

The import keeps one span per trace id and span id. A store of `magpie-server` has only one. A store that the library's `write` filled can hold two copies of a span, and then the restored store has fewer spans. ([Export, then import](https://docs.magpiedb.com/operations/backup-import#export-then-import).)

**3. `magpie-server backup`**. It copies a store into a new folder while the server runs on it and takes writes:

```sh
magpie-server backup --dir traces --to backup-1
```

```json
{
  "spans": 9,
  "traces": 3,
  "walSeq": 3,
  "files": 14,
  "bytes": 71084,
  "seconds": 0.028,
  "from": "traces",
  "to": "backup-1"
}
```

`walSeq` is the last write in the copy. Exit code 0: the copy is whole; 1: there is no copy; 2: a wrong flag.

- **Where it runs:** on the machine of the store, as a user who can read the store folder. It reads the folder, not the API, so it needs no API key. Nothing in the store folder changes.
- **`--to`:** a new folder or an empty one. For a job that runs every night, put the date in the name: `--to "backups/$(date +%F)"`.
- **What is in the copy:** every write of the last commit when the copy starts, and nothing after. A write accepted just before the backup can be missing from it. A trace that was deleted or purged before that commit is not in the copy.

To restore, stop the server of `traces`. Then start a server on the copy (`magpie-server --dir backup-1`), or put the copy in the place of the store folder and start the server as before.

When something is not normal:

| case | what happens | what to do |
|---|---|---|
| a full disk, a read error | The command deletes what it copied. Exit code 1 and the reason (`DISK_FULL:` when the backup does not fit). | Make room, run it again. |
| the server was killed, and no server runs | Exit code 1: `1 accepted write is only in the write log`, or `no writer runs`. | Start the server on the store once, then make the backup. |
| the server is in the middle of a commit | The command waits and says so. After 10 minutes it gives up with exit code 1. | Nothing: it starts to copy by itself. |
| the backup was killed | The folder holds the file `backup-unfinished`, and no server opens it. | Delete the folder, run the backup again. |

- **Tenants:** `magpie-server backup --tenants-dir tenants --to tenants-backup` copies every tenant, each at its own last commit. With `--tenant <id>` it copies one.
  - A tenant that fails does not stop the others: the JSON names it in `failed`, and the exit code is 1.
  - After a crash, send one request for each tenant first: the server opens a tenant's store only then.
- **S3:** on the writer of `--s3`, back up its `--dir`. The copy is a local store, not a writer of the bucket. The `--cache-dir` of a read-only server is not a store, and the command refuses it.
- **Limits:** Linux and macOS only. Each backup copies the whole store; there is no incremental backup. While a copy runs, the files that a merge of the server removes keep their disk space until the copy ends.

The free space it leaves, and every case in full: [The backup command](https://docs.magpiedb.com/operations/backup-import#the-backup-command).

Not backups, or with a limit:

- A copy of the folder with `cp` **while the server writes** is not tested. Do not rely on it: use `magpie-server backup`, the export, or stop the server.
- A disk snapshot of the whole volume (for example an EBS snapshot) is not tested either.
- With `--s3`, the bucket is a copy that is at most about 10 s behind ([S3](#s3)).
- A backup holds private data. Deletes and purges do not touch it: delete old backups by your own rule.

## S3

`--s3 s3://<bucket>/<prefix>` keeps the store in a bucket too. What to set up on AWS: [On Amazon S3](#on-amazon-s3) below.

**Tested with MinIO, and once on Amazon S3** from one EC2 machine with an instance role (2026-12-05, `docs/FINDINGS.md` F95). That run had the S3 test list and a deployment with 809,982 spans, every one read back. What was not run: [limits.md](limits.md#s3).

The keys and the region come from the usual AWS variables:

```sh
export AWS_ACCESS_KEY_ID=...
export AWS_SECRET_ACCESS_KEY=...
export AWS_REGION=us-east-1
```

**The writer** has the store on its local disk, as without S3, and uploads its commits to the bucket (at most one upload per 10 s):

```sh
magpie-server --dir traces --s3 s3://my-bucket/traces
```

Run your app once, wait about 10 seconds for the upload, and ask the server:

```sh
curl localhost:4318/v1/storage
```

```json
{
  "mode": "s3-writer",
  "spans": 3,
  "uploads": 2,
  "notUploadedForMs": null,
  "lastError": null
}
```

`"notUploadedForMs": null` says that the bucket has every commit. These are some of the fields.

**A read-only server** answers queries from the bucket, on any machine, with a block cache on its disk. Run as many as you need:

```sh
magpie-server --s3 s3://my-bucket/traces --read-only --cache-dir cache
```

Its viewer is at `http://127.0.0.1:4318`. To run it on the machine of the writer, give it other ports, for example `--http-addr 127.0.0.1:4320 --grpc-addr 127.0.0.1:4319`.

- For a service that is not AWS (MinIO, others): `--s3-endpoint http://host:9000`.
- An empty `--dir` with a store in the bucket: the writer downloads the store and goes on.
- The server checks at start that the bucket refuses a second create of one object (`If-None-Match`). Without that it does not start.
- An error of the S3 service is shown as its kind, its HTTP status and its error code only, for example `S3 request failed (PUT seg): no permission, HTTP 403 AccessDenied`. It never shows a URL, a key id or the body of the answer.

**One writer per prefix.** A second writer is refused while the first one's lease (60 s) is fresh.

- `--s3-take-over` starts it anyway. The old writer then refuses writes (`503`, "fenced").
- To move the writer, stop the old one and wait for `the last commit is in the bucket`. Then start the new one with `--s3-take-over`, or wait up to 60 s. Nothing is lost then.

**What can be lost.** If only the process dies, nothing is lost: start it again on the same folder. If the writer's disk is lost, the writes after its last upload are lost: about 10 s with the defaults, **while the bucket can be reached**.

**To lose nothing with the disk**, give `--s3-ack bucket` (next release): a write is answered when it is in the bucket. Start again with an empty `--dir` after a lost disk. Each write waits for the bucket, and gets `503` after 8 s when the bucket is away. All of it: [An answer after the bucket](../../crates/server/docs/reference.md#an-answer-after-the-bucket---s3-ack-bucket).

**With the default, while the bucket cannot be reached, the writer goes on taking writes**, and the bucket falls behind for as long as that lasts.

- Watch `notUploadedForMs` in `GET /v1/storage`: how long the oldest commit that is not in the bucket has waited (`null`: nothing waits). `lastError` says why.
- After the lease (60 s) another writer may start from the bucket. The first one is then fenced, and its writes since its last upload are in its folder only.

**A read-only server** is behind the writer by up to the upload interval plus 5 s.

- While it cannot reach the bucket, it answers from what it has. A query that needs a part that is not in its cache fails until the bucket is back (`500`, `S3 request failed`). No restart is needed.
- Its `--s3-refresh` (5 s) must be at most half of the writer's `--s3-gc-grace` (30 min), or it does not start: the writer's cleanup could delete a file under it.
- Since 0.2.0, `--copy-dir` keeps [a full copy of the store](https://docs.magpiedb.com/operations/s3#keep-a-full-copy-on-its-disk) on its disk.

Every flag, status field and case of folder against bucket: [S3 with the server](https://docs.magpiedb.com/reference/server-s3). The design: [`docs/S3.md`](../S3.md).

### On Amazon S3

This setup was **run once on AWS**, from EC2 with an instance role and the writer policy below (`docs/FINDINGS.md` F95). Every other point is read from the AWS documentation and from the code. All of it, with the links to the AWS pages: [Set up Amazon S3](https://docs.magpiedb.com/operations/s3-aws).

**The bucket.** A general purpose bucket, storage class S3 Standard, with its default encryption (SSE-S3). Block Public Access on. `AWS_REGION` must be the region of the bucket: it is never looked up, and without it `us-east-1` is taken.

**Credentials.** Keys in the environment (`AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY`, `AWS_SESSION_TOKEN`), or a role: of an EC2 instance, of an ECS task, of an EKS service account. Keys in the environment win over a role and are never renewed.

**A profile or an `aws sso login` alone does not work**: the server does not read `~/.aws`. From a profile:

```sh
eval "$(aws configure export-credentials --profile my-profile --format env)"
```

**The least permissions of a writer** (bucket `BUCKETNAME`, prefix `PREFIX`). A read-only server needs only the first statement for `PREFIX/manifest/*` and `s3:GetObject` on `manifest/*` and `seg/*`.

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

- **Never** a rule that expires or moves current objects under the store's prefix (for example "delete everything after 30 days", or a move to Glacier). Such a rule deletes live data.
- **Add** a rule that gives up unfinished multipart uploads after 1 to 7 days (`AbortIncompleteMultipartUpload`). A writer that is killed in the middle of a big file leaves parts that cost money.
- **With versioning on**, add a rule that expires noncurrent versions. A delete only hides an object: the old version stays and is billed, also data that you deleted for privacy.

**Not supported:** directory buckets (S3 Express One Zone; refused at the start), Object Lock with a default retention (the server does not start), access points, archive storage classes for the store's objects.

**Limits:** one file of the store can be at most about 97.6 GiB (10,000 parts of 10 MiB). The prefix: up to 800 bytes ([the rules](https://docs.magpiedb.com/operations/s3-aws#make-the-bucket)).

**The first day:** read `wire` in `GET /v1/storage` before you guess the bill. It counts every request to the service, by the kinds of the price list.

**A test of your own bucket:** `scripts/s3-real-run.sh --help` ([how to run it](https://docs.magpiedb.com/operations/s3-aws#test-your-bucket)).

## Durability

`--durability` says what an accepted write survives. The server answers `200` only after that.

| value | an accepted write survives | use it for |
|---|---|---|
| `disk` (default) | a crash of the machine. The write is in the write log on disk before the answer. | live traffic |
| `os` | a crash of the server process, not of the machine | faster writes, if a machine crash may lose the last moment |
| `none` | nothing after the last commit | imports and loads that you can run again |

A restart replays the write log. The crash tests (`kill -9` in the middle of writes, with checked answers) are in `docs/FINDINGS.md` F17. A live demo of one: [`docs/DEMO.md`](../DEMO.md), step 7.

On macOS, `disk` flushes with `F_FULLFSYNC`. It is slow, and it slows every other writer on the machine.

To survive the loss of the disk too, use a [log sink](log-sink.md) (Rust library only). It gives every record of the write log to a second place before a write returns.

## Upgrades and the store version

A store has a format version. The file `store.json` in the folder holds it, and so does each commit. Every build checks it before it changes a byte. A build opens only a store of its own version. It refuses an older or a newer one, and says what to do:

```text
magpie-server: cannot open store traces: io: traces/store.json: format version 12, and this build of magpiedb reads format version 14 only. An earlier build of Magpie wrote it, and this build does not read that format (there is no upgrade from a build before release 1). Export the store with the build that wrote it (`Store::export` and `Store::export_scores`, or POST /v1/export and /v1/export/scores of its server), and load the export into a new store with `magpie-server import`. Nothing was changed.
```

A server, the Node package and the Python package refuse the store with the same message.

**From 0.1.0 to 0.2.0 there is nothing to upgrade.** Both use format 14:

1. Stop the server. Make a copy of the store.
2. Change the program, and start it on the same folder.

The way back is the same: 0.1.0 opens a store that the new build wrote. What is different in the answers: [`CHANGELOG.md`](../../CHANGELOG.md), "Before you update". The check: `docs/FINDINGS.md` F146.

**When a later release changes the format** (since 0.2.0):

- `magpie-server upgrade` upgrades a store in place. It keeps the old files until you finalize, so you can go back.
- A server with `--upgrade auto` does it at its start and answers `503` meanwhile, with no way back.
- A store in a bucket: update the writer first, then the read-only servers.

The steps: [Upgrade a store](https://docs.magpiedb.com/operations/upgrade). The design: [`docs/DESIGN-UPGRADE.md`](../DESIGN-UPGRADE.md), part B.

**Refused, and nothing is changed:**

- A newer store in an older build: go back to the newer build.
- A folder with files and no `store.json`: a new store needs an empty folder.

## What an error means

- **Query API:** an error is `{"error": "message"}`.
- **OTLP over HTTP:** an error is a `google.rpc.Status`, as `{"code":3,"message":"..."}`. Read the HTTP status, not this `code`. (A `415` of an unknown content type answers in plain text.)
- **No body:** a path that is not a route (`404`), and a wrong method (`405`), except for `GET /v1/traces` since 0.2.0.
- **The message never quotes the request.** A prompt or an email in a filter does not come back, also not in logs. The message names the place and the kind of problem, and a short hash of what it cut out.

| HTTP | gRPC | meaning | what to do |
|---|---|---|---|
| `400` | `INVALID_ARGUMENT`, `INTERNAL` | a bad request: unknown field, wrong type, a filter deeper than 32 levels, a body that is not OTLP | fix the request; do not retry |
| `401` | `UNAUTHENTICATED` | no API key, or a key that is not in the file | send `authorization: Bearer <key>` |
| `403` | `PERMISSION_DENIED` | the key has no right for this route; another tenant's header; a request from a page of another site (`CROSS_SITE`); a host name that is not allowed (`HOST_NOT_ALLOWED`) | use the right key; see `--allowed-host`; your own web app on another origin: [`--cors-origin`](../../crates/server/docs/reference.md#cors) |
| `404` | | no such trace, span or session; a tenant with no store yet | |
| `405` | `FAILED_PRECONDITION` | a write to a read-only server (S3 reader); a wrong method on a path of the API (the `Allow` header names the right one) | write to the writer; use the method of the route |
| `408` | | the body did not arrive within `--body-timeout` (60 s); OTLP over HTTP gets `503` with `Retry-After` instead, gRPC `DEADLINE_EXCEEDED` | |
| `413` | `RESOURCE_EXHAUSTED` | too large: the body (64 MiB), the spans of one request (100,000), one list (10,000 items), or the memory of the decode | send smaller batches |
| `415` | | a write without `Content-Type: application/json`, or an unknown OTLP content type | set the header |
| `429` | `UNAVAILABLE` | 16 writes run and 64 wait: the server is busy (`Retry-After: 1`) | retry later (OTLP SDKs do) |
| `500` | | a bug | report it ([`SECURITY.md`](../../SECURITY.md) if it is a security problem) |
| `503` | `UNAVAILABLE` | the store cannot write now (disk full, a tenant limit, the thread limit: `THREADS`), a slow OTLP body, or an S3 writer that was fenced. Over HTTP with `Retry-After: 1` | retry later (OTLP SDKs do) |

Which limits you can change: [Server flags](https://docs.magpiedb.com/reference/server#limits). Rust returns an error; Node and Python raise an exception. All three give the full message.

## Memory and threads

| | measured | source |
|---|---|---|
| threads of one open tenant store | 8, and one search pool of up to 8 threads for the whole process | `crates/server/tests/threads.rs` (it fails when the number changes); `docs/FINDINGS.md` F25, F100, F119 |
| memory of one open store, no data | about 2 MB (up to 0.4.0: about 7 MB) | F222 (F25) |
| memory of one open store after small writes | 2 to 15 MB (up to 0.4.0: 11 to 25 MB) | F222 (F25) |
| the most open stores in one process on a Mac | 292 in 0.1.0 with no reserve (the 293rd failed: macOS stops a process at 6,144 threads) | F25 |
| the same, with the server's reserve of 512 threads | about 698 tenant stores (a computation, not a run) | F100; F119 |
| the server, 16 OTLP writes at once, each an SDK's full batch (512 spans of 50 KB, 26 MB) | 1.0 to 1.3 GB peak (HTTP JSON, gRPC, HTTP protobuf) | F99, `results/anu87-sdk-batch/` |
| the server, 16 OTLP writes at once at the body limit (64 MiB) | 2.0 GB (JSON) to 2.7 GB (protobuf) peak | F99 |

### Threads, with tenants

Set the thread limit of the system above this sum, or leave it unlimited. For the default of 100 open stores, set a pids limit of 4,096 or more.

| part | threads | with 100 open stores |
|---|---|---|
| the tenant stores | `--max-open-tenants` x 8 | 800 |
| the search pool | up to 8 | 8 |
| the server's own | 33 to 38 under the load of F100: count 40 | 40 |
| requests that wait for a store | up to 512 | 512 |
| the reserve | an eighth of the limit, 16 to 512 | 512 |
| together | | 1,872 (0.1.0: 3,164) |

The limit is:

- **macOS:** `kern.num_taskthreads` (6,144, per process).
- **Linux:** the pids limit of the container (`pids.max` of its own cgroup; Docker `--pids-limit`; it counts every process in the container), `ulimit -u` and `/proc/sys/kernel/threads-max`.

**A pids limit of a Kubernetes pod (`podPidsLimit`) is not seen:** on cgroup v2 a container sees only its own cgroup. The server then writes no warning and makes no check before an open. Set `--max-open-tenants` by hand there.

**At the limit:** the server closes the store used longest ago first. While every open store is in use, the request gets `503` with a text that starts with `THREADS:`. The writes that were answered OK before are in the write log. [Every case](https://docs.magpiedb.com/operations/errors-memory#what-the-server-does-at-the-thread-limit).

### Write memory

- **One store:** a writer heap of 256 MB and a write queue of 256 MB. The store keeps its write memory to about 2 to 3 times the queue plus the heap. That is a rule of the code, not a measured peak.
  - One write larger than the queue is taken whole, alone in the queue. With such writes the limit is about 3 times the largest write, plus the heap.
  - A bulk load has its own budget (`load_memory_bytes`). While it runs, more than the queue can wait for a commit.
  - The open after a hard stop has the same limit: it applies the write log one record after the other and commits as it goes (`docs/FINDINGS.md` F178).
  - The queue counts the input, the output and the error of each span, plus about 4 KB. Not its attributes and events: spans with very large attributes can take more.
- **A tenant store:** 32 MB + 32 MB, so about 100 to 130 MB at most while it takes writes (by the same rule; not measured).
- **Repeated texts (`--pieces`, on by default):** up to 128 MiB more for a store, for the traces that are open. And the memory of the texts it has seen (`docs/FINDINGS.md` F168, F173):
  - At most 64 MiB for all stores together, plus 64 KiB for each open store (100 stores: 70.25 MiB). This and the memory of the open traces go after 15 minutes with no write.
  - After text searches: up to 64 MiB of word lists for each store, kept for the next search. A search takes only what it needs. They stay when no write comes, and go when the store closes.
- **Requests in flight:** `--ingest-memory-mb` (512) is the budget for the decodes of writes. The bodies (at most 16 at once, each at most `--max-body-bytes`) and the mapped spans are not in it.
- **An import:** `--memory-mb`, with [measured peaks](https://docs.magpiedb.com/reference/import#memory).
- **Not covered by these limits:** merges in the background, and queries ([limits.md](limits.md#queries)).
- **The trace ids of a busy store:** a store that gets many new traces keeps a small filter of its trace ids in memory, 2 bytes per trace. That is 20 MB for 10 million traces, and at most 512 MB (1 GB for the short time of its build).
  - It is counted per open store: with many large tenants, count it for each one. Not measured in a server.

**On a small machine** (or a container with 1 GB of memory), lower the SDK's batch (`OTEL_BSP_MAX_EXPORT_BATCH_SIZE`, for example 128) together with `--max-body-bytes` and `--max-mapped-bytes`. A `--max-body-bytes` below the SDK's full batch refuses that batch with `413`, and the SDK does not send it again.
