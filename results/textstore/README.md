# Counts for docs/DESIGN-TEXTSTORE.md (ANU-72)

Counts only, no times; no text (the search word of the span page is kept as its sha256). The design and its F73 note
in `docs/FINDINGS.md` read them.

| file | what |
|---|---|
| `page-<set>-on.json` | `disk::page` (crates/core/src/disk.rs) on a schema 12 store with pieces on: for a page of 50 search results, of the 50 newest traces and of the 50 newest sessions, the doc store blocks a page unpacks, by block size (16, 64, 256 KiB and 1 MiB). For traces and sessions both what it reads now (the summaries) and what it would read with previews by reference (the stored spans that give the previews) |
| `page.sh` | the run: load, `disk::page`, the word replaced by its hash, the store deleted |
| `step0-<set>-on.json` | step 0 of `docs/DESIGN-TEXTSTORE.md` revision 2 (`step0.py`): one complete layout of the text store per data set: per real segment its documents, merge output or not, text bytes, blocks with and without a dictionary trained on its own records, the plugin's own bytes; the arms B (split, no dictionary), C (the policy), D, E; the totals at three boundaries |
| `step0-split-<set>-on.json` | `disk::split`: per segment the span documents stored again whole and without the texts (Tantivy's StoreWriter, the store's settings) |
| `step0-parts-<set>-on.json`, `step0-boundaries-<set>-on.json` | `disk::parts` of the loaded store; its bytes at three boundaries (live segment files, every file of the folder, `du`) and the sha256 of the data file |
| `allocation-real-wildchat-on.json` | file lengths against allocated bytes of a finished store, by kind of file (APFS) |
| `step0.sh` | the run: load, parts, boundaries, `disk::split`, `step0.py`; the store and the work files (they hold text) deleted after |

