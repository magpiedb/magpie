# Security

## Report a problem

Please do not open a public issue for a security problem.

Use GitHub's private report: the "Security" tab of this repository, then "Report a vulnerability". Say what you did, what you saw and what you expected. A small set of commands that shows the problem helps most.

We answer as soon as we can. Magpie is a small project with no paid support, so there is no promised time.

## What counts

- Data of one tenant that another tenant can read or change (`magpie-server --tenants-dir`).
- A request that runs without a valid API key when keys are on, or that does more than the rights of its key.
- Since 0.2.0, the MCP browser login (`--public-url`): a token of it that writes, reads another tenant or works on a route other than `/mcp`; a login approved with no valid read key or login code; a code, token or key that leaves the server in a URL or a log line.
- A request, a span or a file that makes the server or the library crash, hang or use memory without limit.
- Accepted writes that are lost or changed.
- Deleted data that is still readable after `purge_deleted` reports that it is gone.

## What to know before you run it

- Without `--auth keys` the server has no authentication. It then listens on `127.0.0.1` only by default. Do not put it on a public address without keys and TLS.
- `--auth trusted-header` trusts the `x-magpie-tenant` header. Use it only behind a proxy that authenticates the caller.
- API keys are stored as hashes in the key file. The key itself is shown once, by `keygen`.
- Since 0.2.0, `--auth keys --public-url` turns on the [MCP browser login](https://docs.magpiedb.com/security#ai-agents-that-log-in-from-the-browser). It adds public routes (`/.well-known/oauth-*`, `/oauth/*`) that hold no data.
  - Any program may register as an app. Only a person with a read API key or a one-time login code of the admin can approve it, for that tenant.
  - The token it gets is read-only, works only on `/mcp`, and ends when the approving key leaves the key file.
  - The login file holds hashes only (mode 600).
  - App registrations, login pages and wrong login codes are limited for each caller (an IPv4 address or an IPv6 /64) and for the whole server. Behind a proxy, name it with `--trusted-proxy`; otherwise all callers share one count.
- The store is not encrypted on disk. Use an encrypted disk or bucket if you need that.
- Prompts and replies are stored as they arrive, unless a mask policy (`--mask`) replaces private data first ([Masking](https://docs.magpiedb.com/operations/masking)).
- A store is one folder. Anyone who can read the folder can read all of its data.
- The server serves a read-only [web viewer](https://docs.magpiedb.com/reference/viewer#security) at `/` on its HTTP port (`--no-ui` turns it off). Its files are public and hold no data; the API it calls keeps the same keys.
- The viewer shows every value as text and sends a strict Content-Security-Policy with Trusted Types. A script that breaks out of that would count as a security problem. Its code is in `web/viewer/`; `cargo test -p magpie-server` checks the built files in `crates/server/viewer/` against it.

## What the server does with requests from outside

### Requests from a browser

- **Writes from another site.** A page of another site cannot make a browser send a write (`403`), on the HTTP port and on the gRPC port. The routes that write take `application/json` only, and the gRPC port `application/grpc` only ([the rule](https://docs.magpiedb.com/reference/api/errors#why-was-my-request-refused-as-cross-site)).
- **CORS** is off by default. `--cors-origin` allows exact origins only (never `*`) and needs API keys, or `--cors-allow-no-keys`, which allows only reads. The server never sends `Access-Control-Allow-Credentials` ([the flags](https://docs.magpiedb.com/reference/server#browser-apps-cors)).
- **DNS rebinding.** With no keys on a loopback address (the default), or with no keys and `--allowed-host`, the server answers only to `localhost`, IP addresses and the names of `--allowed-host`. So it refuses a page of a host name that its owner points at `127.0.0.1`. With keys there is no host check: a rebound page has no key ([Host names](https://docs.magpiedb.com/reference/server#host-names)).

### Answers and logs

- **Errors never quote the request.** No value, number, name, key or header comes back, also not in the report of an `import`. A message whose shape the server does not know gives a fixed reason. A hash and a length of what was left out do come back.
- **TLS certificates.** A server certificate that is not valid now stops the start; another certificate of the file only warns. One that ends within 30 days gets a warning. Failed handshakes are logged: at most one line a minute per port, with no client address. So an expired certificate is not a silent loss of every span.

### Limits of a write

Each limit and how it is counted: [Request limits](https://docs.magpiedb.com/reference/server-limits).

- **Places.** A write takes one of 16 places before its body is read (64 more wait; then `429`). With keys, the key is checked first, on both ports.
- **Memory.** The server counts the memory of a decode (an OTLP request or a score write) from its bytes, before it decodes. A request that would cost more than `--ingest-memory-mb` is refused (`413`), and the ones in flight share that budget.
- **That count is an estimate, not a proof.** It is not below the real decode for any body shape measured in `crates/server/tests/budget_alloc.rs`. An OTLP/JSON body with an array directly in an array is refused (`400`): no encoder writes this form of a struct, and the count would not follow it.
- **Spans.** They are counted before the decode too. One OTLP request may not map to more than `--max-spans-per-request` spans or `--max-mapped-bytes` bytes (`413`).
- **Lists.** One list of a request (attributes, events, links, values, a JSON array, the words of a search) has at most `--max-list-items` items, counted before the decode (`413`). On macOS the allocator keeps the memory of a decoded very long list, and this cap stops that (`docs/FINDINGS.md` F78; not measured on Linux).
- **Repeated fields.** A protobuf field that holds one message may come only once (`400`): the decoder would join the lists of its copies.
- **Slow and idle clients** have deadlines (`--header-timeout`, `--body-timeout`, `--grpc-max-connection-age`, which closes gracefully). Each port has at most `--max-connections` connections ([Slow clients](https://docs.magpiedb.com/reference/server#slow-clients)).

### Not bounded yet

- Queries, deletes and purges take no place, and queries have no work budget.
- The spans that one OTLP request maps to are not in the memory budget: each span has a copy of its resource, at most `--max-mapped-bytes` in all (default 128 MiB).
- 16 small requests that copy a resource of 100 KB into each span took the server to 5.6 GB (2.8 GB with the old cap of 64 MiB; `docs/FINDINGS.md` F99). On a small machine, lower `--max-mapped-bytes`.

## Versions

The first release, 0.1.0, came out on 2026-12-06. A fix goes to `main` and comes out in a later release. A bad release is yanked on crates.io and PyPI, deprecated on npm, and its release notes say so at the top. Every release, with its notes: [github.com/magpiedb/magpie/releases](https://github.com/magpiedb/magpie/releases).
