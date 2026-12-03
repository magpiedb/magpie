# Counts for docs/DESIGN-TEXTSTORE.md (ANU-72)

Counts only, no times; no text (the search word of the span page is kept as its sha256). The design and its F73 note
in `docs/FINDINGS.md` read them.

| file | what |
|---|---|
| `page-<set>-on.json` | `disk::page` (crates/core/src/disk.rs) on a schema 12 store with pieces on: for a page of 50 search results, of the 50 newest traces and of the 50 newest sessions, the doc store blocks a page unpacks, by block size (16, 64, 256 KiB and 1 MiB). For traces and sessions both what it reads now (the summaries) and what it would read with previews by reference (the stored spans that give the previews) |
| `page.sh` | the run: load, `disk::page`, the word replaced by its hash, the store deleted |
