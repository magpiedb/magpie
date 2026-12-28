REVIEW IN WORK

# Review of gate 9b of the tight pack (ANU-157): packs of a store in a bucket

Reviewed: `git diff origin/claude/pack-base3 origin/claude/pack-gate9b`, at 15515fa9. No product code was changed.

One cloud container: 4 CPUs, Linux, as root. MinIO `RELEASE.2025-10-15T17-29-55Z`, built with `go install`.

## Part 1: the diff, read line by line

What was looked for, and what the code does. A finding has its number in the list below.

| looked for | result |
|---|---|
| a name that passes `is_name` and is a path | none found. `..`, `/`, `\`, an empty part, a NUL, a long number, capitals, `pack-*.tmp`, `*.source.tmp`: all refused |
| a manifest before its pack files | not found. The files go first (`Up::upload`), from handles of the commit hook |
| a failed PUT, a retry | a file that an earlier try sent is listed again before the manifest (`not_there`) |
| a pack made again between the list and the upload | the handle of the commit keeps the bytes; the next commit takes the place of the one that waits |
| a half file under the final name in a download | not found: `<name>.restoring`, flushed, then renamed |
| a download with no check of length and checksum | the length is checked. No checksum: finding 3 |
| a restore that opens a wrong generation | the core compares id, generation and checksum of the footer with the commit at the first read |
| a generation deleted while a kept manifest names it | not found: the rule of segment files, with the wait |
| a generation that is never deleted | not found in the bucket. On the disk of a reader: finding 2 |
| the reader: a range past the end | the range is cut at the length of the manifest |
| the reader: a block of another generation | the cache key holds the object key: writer id, generation, random part |
| the reader: the end of a pack read twice | not for one thread. Two threads at once: finding 8 |
| `--s3-ack bucket`: an answered write lost after a kill | not found. A purge and a delete wait for their manifest |
| the three new `pub` functions of the core | no door for a normal build: finding 6 |
| a pack test skipped with a green job | the guard of the MinIO tests holds. The tests in memory: finding 1 |
