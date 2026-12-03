# Security

## Report a problem

Please do not open a public issue for a security problem.

Use GitHub's private report: the "Security" tab of this repository, then "Report a vulnerability". Say what you did, what you saw and what you expected. A small set of commands that shows the problem helps most.

We answer as soon as we can. Magpie is a small project with no paid support, so there is no promised time.

## What counts

- Data of one tenant that another tenant can read or change (`magpie-server --tenants-dir`).
- A request that runs without a valid API key when keys are on, or that does more than the rights of its key.
- A request, a span or a file that makes the server or the library crash, hang or use memory without limit.
- Accepted writes that are lost or changed.
- Deleted data that is still readable after `purge_deleted` reports that it is gone.

## What to know before you run it

- Without `--auth keys` the server has no authentication. It then listens on `127.0.0.1` only by default. Do not put it on a public address without keys and TLS.
- `--auth trusted-header` trusts the `x-magpie-tenant` header. Use it only behind a proxy that authenticates the caller.
- API keys are stored as hashes in the key file. The key itself is shown once, by `keygen`.
- The store is not encrypted on disk. Use an encrypted disk or bucket if you need that.
- Prompts and replies are stored as they arrive, unless a mask policy (`--mask`) replaces private data first (`crates/server/README.md`, "Masking").
- A store is one folder. Anyone who can read the folder can read all of its data.
- The server serves a read-only web viewer at `/` on its HTTP port (`--no-ui` turns it off). Its files are public and hold no data; the API it calls keeps the same keys. It shows every value as text and sends a strict Content-Security-Policy (`crates/server/README.md`, "Viewer"). A script that breaks out of that would count as a security problem.

## What the server does with requests from outside (ANU-84)

- A page of another site cannot make a browser send a write (`403`), and the routes that write take `application/json` only (`crates/server/README.md`, "Query API").
- An error never quotes the request: no value, name, key or header comes back, also not in the report of an `import`. A hash and a length of what was cut out do.
- A write takes one of 16 places before its body is read (64 more wait; then `429`). With keys, the key is checked first, on both ports.
- One OTLP request may not map to more than `--max-spans-per-request` spans or `--max-mapped-bytes` bytes (`413`).
- Slow and idle clients have deadlines (`--header-timeout`, `--body-timeout`, `--grpc-max-connection-age`), and each port has at most `--max-connections` connections (README "Slow clients").
- Not bounded yet: the memory of decoding one request (one body of 16 MiB of empty spans took 2.27 GB; `docs/FINDINGS.md` F78). DNS rebinding is not stopped without keys.

## Versions

Magpie is not released yet. Until the first release, fixes go to `main` only.
