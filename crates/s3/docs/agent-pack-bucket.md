# The tight pack, gate 9b: a store with packs in a bucket (ANU-157)

Read `crates/core/docs/pack-design.md` first: 3.2, 4, 7, 9, 10. Then `agent-pack-purge.md` there, "What gate 9 must
know". This page has what gate 9b builds, the facts of its code, its decisions, and at its end the Report.

Packs exist only in the test format (`--features magpiedb/test-next-format`). A normal build writes the bytes of before,
and refuses a manifest that names a pack.

## What a pack is in a bucket

- **One more file of a commit.** Its name in a manifest is `packs/<id>-<generation>-<16 hex digits>.pack`. Its object is
  `seg/<writer id>/packs/<the same>`.
- **It goes the way of a segment file:** the uploader, a download, `sync`, the block cache and the cleanup treat it as one.
- **The list of the packs is in `spans_meta`,** in the commit payload. The manifest does not repeat it: `files` says only where
  each file is.

## Names (part 1)

- `packs::is_name` is the one rule: `packs/`, two numbers as they are written, 16 small hex digits, `.pack`. No leading zero,
  no sign, no number that is too large, no folder.
- `Bucket::manifest` asks it, through `file_of_a_store`. It is the one door for names (D671). A refused name stops the
  call before the first byte.
- **What goes up is what a commit names** (`writer::names`): never what stands in the folder. So a file in work and a
  generation that no commit names stay local.

## Upload and download (part 2)

- **The hook of the store opens each new file at the commit.** The writer removes an old generation right after the next
  commit. The open handle keeps its bytes until the upload has them.
- **A download makes `packs/`** when the manifest names a pack, and flushes that folder before a `meta.json` names its files.
- **`sync` keeps a pack** that is whole: the size, and the footer against its checksum. `check_bytes` reads every part of it.
- **The old packs stay until the switch is done.** `names` gives the files of the old state too, so a download that fails
  leaves a store that opens.
- **The sweep takes what a stopped pack job left** in the folder (`pack-*.tmp/`, `*.source.tmp`, a pack that nobody names).
  It holds text of users, and a folder that only reads is never opened by a writer.
- **Tantivy's list `.managed.json` never names a pack.** Tantivy deletes files of that list that no segment has.

## The reader (part 3)

- **Opening a store reads no pack.** It opens the file by its name and size in the manifest.
- **The first use of a pack is one request for its end.** `FileAt::end` says how many bytes that is: the start text, the
  directory, the tables, the popular blocks and the footer.
- **`packs::end_of`** finds the number at the upload, in the footer of the file. A reader with an unknown `end` still works,
  with more requests.
- **A frame or a page of a list** is read by range, in whole blocks, through the cache. A block that is there is not
  asked again.
- **A small cache** (less than the end of a pack) can fetch blocks of the end again. The default is 1 GiB.

## The cleanup (part 4)

- No new code. An object under `seg/` goes when no kept manifest names it and it is older than the wait
  (`--s3-gc-grace`). A manifest is kept for the wait after the next one.
- **With `--s3-ack bucket`** the log objects hold the text of a write too. They go when every kept manifest holds their records.
- **A reader that is late** gets "not found", takes the newest manifest and asks once more (`Reader::query`).

## A pack made again during an upload (part 5)

- The files of a commit go up before its manifest, from handles that were opened at that commit.
- A newer commit takes the place of the one that waits, and opens its own files. A commit whose file could not be opened is
  not uploaded; the next one is.

## Decisions

| id | the question | taken | why |
|---|---|---|---|
| D-pack-9b-1 | Where are the objects of packs? | Under `seg/<writer id>/packs/` | The cleanup, the permissions and the lifecycle rules know `seg/` |
| D-pack-9b-2 | Does a normal build take the name of a pack? | No | "As before". Gate 10 takes the condition out |
| D-pack-9b-3 | How is an open one request? | The manifest has the length of the end (`FileAt::end`) | The end can be larger than a block. Without the number, a reader needs a first request to learn it |
| D-pack-9b-4 | Is `end` written for other files? | No, it is left out | A manifest with no pack keeps its bytes |
| D-pack-9b-5 | Who lists the packs of a commit? | `CommitPoint::pack_files`, next to `files` | `store.rs` belongs to gate 9a. `names` takes each name once, so `files` may name packs later |
| D-pack-9b-6 | May `sync` delete in `packs/`? | Packs and files of a pack job, nothing else | The rule of `sync`: never a file that nobody here knows |
| D-pack-9b-7 | How does a test make a server pack? | `MAGPIE_TEST_PACK_EVERY=<ms>`, only in the test format | The crates around the core cannot see its features. As `MAGPIE_UPGRADE_HOLD` |

## Facts for whoever changes it

- **New functions in `crates/core/src/packs.rs`**, all hidden from the docs: `CommitPoint::pack_files`,
  `Options::packs_for_a_test`, `Store::pack_for_a_test`. The last two do nothing, or give an error, in a normal build.
- **A new part of a pack that an open reads** must be in the list of `packs::end_of`
  (`the_end_of_a_pack_is_what_its_open_reads`).
- **The look for a planted text** is the one of gate 8 (`crates/core/tests/pack_purge_support/scan.rs`, included). It takes
  a dump of the bucket.
- **`magpie_s3::testing::read`** gives the bytes of an object to a test.

## Report

GATE 9B PARTLY ac4af38a

The parts are built and their tests pass in memory and on a local MinIO. The planted bugs and the whole runs are in work.
