# Architecture diagrams

Nine pictures of Magpie on `main` `11797c61`. Each picture is one question. The older drawings stay in [`docs/img/`](../img/).

| Picture | Question |
|---|---|
| [01](01-product-ecosystem.png) | What is Magpie, and how do you enter it? |
| [02](02-trace-lifecycle.png) | How does one agent run become a searchable trace? |
| [03](03-server-mcp-security.png) | Who may write, and who may read? |
| [04](04-write-wal-recovery.png) | What does an accepted write survive? |
| [05](05-storage-dual-index-pieces.png) | What is on disk? |
| [06](06-tantivy-fork-internals.png) | Why does Magpie keep its own Tantivy? |
| [07](07-query-intelligence-engine.png) | What can one commit answer? |
| [08](08-s3-publication-fencing.png) | How does S3 publish, and when is a writer fenced? |
| [09](09-deployment-topologies.png) | How do you deploy it? |

Pitch order: 01, 02, 07, 09. Technical order: 01, 02, 04, 05, 06, 07, 08, 09. Enterprise order: 01, 03, 04, 08, 09.

The HTML in `slides/` is the source. Render with Chrome:

```sh
mkdir -p /tmp/arch-render && (cd /tmp/arch-render && npm i playwright-core)
ARCH_RENDER_DIR=/tmp/arch-render CHROME_PATH=/usr/bin/google-chrome-stable node docs/architecture/generate.mjs
```

A number on a picture names its finding in [`FINDINGS.md`](../FINDINGS.md). Read the limits there before you quote it.
