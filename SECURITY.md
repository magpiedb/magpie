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
- Prompts and replies are stored as they arrive. Magpie does not mask private data yet.
- A store is one folder. Anyone who can read the folder can read all of its data.
- The server serves a read-only web viewer at `/` on its HTTP port (`--no-ui` turns it off). Its files are public and hold no data; the API it calls keeps the same keys. It shows every value as text and sends a strict Content-Security-Policy (`crates/server/README.md`, "Viewer"). A script that breaks out of that would count as a security problem.

## Versions

Magpie is not released yet. Until the first release, fixes go to `main` only.
