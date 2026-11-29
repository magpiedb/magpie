# magpie-tenants

What many customers (tenants) cost in one process (Linear ANU-34). A measurement harness, like `bench/scale`, not a
crash or correctness stress test, so it is its own workspace member and not a `stress/` subcommand.

- `many`: option A, one store per tenant. Opens N stores in one process (at most `--cap` at once, in groups),
  writes a long tail of spans (tenant of rank r gets `top / r` spans, at least `--min`), commits each store
  `--rounds` times, checks the answers of each store (counts, a word of another tenant is never found, trace count,
  sums), closes. Reports memory (`phys_footprint`, as `bench/scale`), threads, open files, segments, disk and files
  per store, and where it breaks (the first open, write or commit that fails). `--reopen`: then opens each store
  again, counts, closes: the cost of opening on demand.
- `shared`: option B without an engine change. One store holds every tenant; the tenant is in `service` (an exact
  string field, the same kind of field a `tenant_id` would be) and in the attribute `tenant`. Each query runs with
  the tenant filter on the shared store and without a filter on the tenant's own store; the answers must be equal.
  Also shows what a forgotten filter returns, and that two tenants with the same trace and span ids overwrite each
  other in one store.
- `cycle`: opens and closes one store `--rounds` times (a write and a commit each time) and reports memory every
  10%: a router opens and closes stores all day, so memory must not grow with the number of cycles.

```sh
export SDKROOT=/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk CARGO_BUILD_JOBS=4
cargo build --release -p magpie-tenants
B=target/release/magpie-tenants
$B many --tenants 100 --reopen --out results/tenants-many-default-100.json
$B many --tenants 1000 --cap 100 --knobs small --reopen --out results/tenants-many-small-1000-cap100.json
$B many --tenants 1000                      # all open: on macOS store 293 fails (thread limit)
$B shared --tenants 100 --top 100000 --knobs small --out results/tenants-shared-100-top100000.json
$B cycle --knobs small --rounds 2000 --out results/tenants-cycle-small-2000.json
```

Flags: `$B` with no arguments prints them. `--knobs small` = writer heap 15 MB (Tantivy's minimum), durability
`os`, 8 MB queue, 10,000 cached spans. The commit timer is off in every mode: the program commits and times each
commit itself. Stores go to `$TMPDIR/magpie-tenants` (or `--work`) and are deleted at the end unless `--keep`. It
refuses to start without the disk it needs plus 20 GB. Exit code 1 if an answer is wrong.

Times in `results/tenants-*.json` are from a busy machine (other builds ran) and are not results. Memory, threads,
open files, segments and disk are counts.
