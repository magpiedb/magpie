# Trace numbers on write

Base `121eab1c14fcd78227f76be8687bf1d928e06277`. Engine and tests `c7bb209a7a2b24feddcf7379001a066612bc8201`. Local branch `astra/trace-lookups`.

## Choice

1. One growing, randomly keyed Bloom filter per writer rules out fresh ids across all segments.
2. Walk the pinned traces snapshot once, on demand. Add each new summary before publication.
3. A merge cannot introduce an id. A delete leaves at worst an extra exact check.
4. Check all positives against live postings. A stale id with no summary still uses the span index.
5. Discard the filter in full on shrink or close. At its space limit revert to exact probes.

[Alternatives, public references, crash cases and limits](../../docs/DESIGN-TRACE-LOOKUPS.md).

**This report is of the first version (`c7bb209a`). The merged code has D534 (the build waits for its need, and a big store builds it in a thread): its counts are in [after-d534.txt](after-d534.txt), its planted bugs in [plant2.txt](plant2.txt), both explained in F139.**

## Counts

| Synthetic store run | Fresh ids | Possible probes | Actual probes | Skipped |
|---|---:|---:|---:|---:|
| [Base](before.txt) | 40,960 | 240,640 | 240,640 | 0% |
| [Filtered](after.txt) | 40,960 | 219,136 | 432 | 99.8029% |
| Worst filtered commit, 38 | 1,024 | 10,240 | 60 | 99.4141% |

Same 40 batches in both runs. The base failed the new assertion on all 40 rows (exit 101). Every filtered row passed, including both reopens. Each run has its own denominator because merges changed the segment counts. [Counts](counts.txt) from [counts.py](counts.py) cover every segment count from 1 to 10. At any fixed number of segments S, the fraction of probes is (positive ids × S) / (fresh ids × S). The filter's decision for an id applies to all S segments. This does not put a bound on the fraction of ids that can test positive.

Counter 30 counts unique unknown ids before the filter, 31 live ids found, 32 actual dictionary probes and 33 dictionary hits including dead terms. The key strings stay compatible with the F-NEW-1 analysis. The filter build is in timer 16, summary insertion in part 4. No times used here.

[Small commits](after.txt) used no fact cache. On first use after reopen the build walked 2 dictionaries and 3 terms. The returning id was found with 2 probes and 1 hit. Over the next 24 one-span commits the filter made 0 further walks. Warm filter cost by code inspection is 0 extra file reads, writes and flushes. A cold build or rebuild reads all the summary terms sequentially. OS reads and page faults were not counted.

[Filter only](filter.txt) used 86,524,311 generated ids. Of these, 890,844 already tested positive on first encounter. After insertion, all 86,524,311 tested positive. Of another 1,000,000 disjoint ids, 13,482 were false positives. The 11 layers used 178,954,240 bytes of blocks plus 440 bytes of metadata and layer capacity, 170.664 MiB or 2.068 bytes per distinct id. There are 2 bytes per slot and slack in the last layer. The ceiling is 512 MiB for blocks per writer. These are Rust capacities. They exclude the allocator, mappings, walk scratch and the temporary vector of candidate string references (16 bytes per allocated slot on this 64-bit build).

[Compatibility](compat.txt) used [this test](compat.rs) compiled on each build. Base, new, base, new each appended to the same trace. Every step saw one summary and the correct span count (1 through 4). No extra disk bytes per trace. A format-14 writer without this change uses the same files and does all probes.

## Reproduction

All builds and tests ran in a shared-machine slot at nice 10, including grouped steps in shell scripts. Run from the checkout root. Set the environment once.

```sh
export SDKROOT=/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk
export CARGO_TARGET_DIR="$PWD/target/astra" CARGO_BUILD_JOBS=4
R=results/astra-trace-lookups
slot_run() { ~/magpie-work-notes/slot.sh nice -n 10 "$@"; }
```

On the base, [control](control.txt) ran the original lookup test. For the red test add only `crates/core/tests/trace_lookups.rs` from the change to the base. For the compatibility probe, copy `$R/compat.rs` to `crates/core/tests/lookup_compat.rs` just for that build, then remove that copy before the whole suite. Save the base executable as `old-compat` and the changed one as `new-compat`. Use a fresh target for the pair.

```sh
slot_run cargo test --release -p magpiedb --test lookup_counts -- --nocapture
slot_run cargo test --release -p magpiedb --test trace_lookups -- --nocapture
slot_run cargo test --release -p magpiedb --test lookup_compat --no-run
# With build=old or build=new, immediately after the corresponding build
cp "$CARGO_TARGET_DIR"/release/deps/lookup_compat-???????????????? "$CARGO_TARGET_DIR/$build-compat"
```

On the changed engine, run the three integration tests, both saved builds on a single fresh folder and the filter alone.

```sh
slot_run cargo test --release -p magpiedb --test lookup_counts --test trace_lookups --test trace_numbers -- --nocapture
export FOLDER=$(mktemp -d "$CARGO_TARGET_DIR/roundtrip.XXXXXXXX")
i=0
for build in old new old new; do
    STEP=$i slot_run "$CARGO_TARGET_DIR/$build-compat" --exact append --nocapture || exit 1
    i=$((i+1))
done
rm -rf "$FOLDER"
slot_run cargo test --release -p magpiedb --lib store::known::tests -- --include-ignored --nocapture
```

The four tests in `trace_numbers.rs` independently check the live columns in both indexes, one summary per id and one id per number. They cover growth, reopen, upsert, ids containing NUL and Unicode, purge with a changed segment id, retention across a trace, bulk deletion, recreation, unlogged orphan repair and disk-log replay on either side of the traces commit.

## Validation

[Core suite](core.txt) passed. The 65 result lines including doctests sum to 668 passed, 0 failed and 40 ignored. The model suite passed all 22 tests. The release fixture, two-index crash, concurrent drop and new tests passed. The large ignored filter test ran separately above. The [workspace check](check.txt) passed with nine warnings from the unchanged `magpie-proof` benchmark, repeated for its test target.

[Disk crash stress](crash.json) passed with 10 child stops, including one between the two index commits. None of 60 acknowledged writes were lost. Only two children acknowledged writes before the stop. [Output](stress.txt) and [first run exit codes](status.txt).

[OS durability with forced hour rebuilds](rebuild.json) passed with 12 child stops. Four stopped after a delete, four between adds. Three stops were between index commits. All 12 children acknowledged writes. None of 183 acknowledged writes were lost. The parent rebuilt 300 trace hours in replay. These tests kill processes and check the model after reopening. They do not simulate power loss. [Output](rebuild.txt).

```sh
slot_run cargo test --release -p magpiedb -- --test-threads=4
slot_run cargo check --workspace --all-targets
slot_run cargo run --release -p magpie-stress -- crash --durability disk --n 10 --work-dir "$CARGO_TARGET_DIR/trace-stress" --out "$R/crash.json"
slot_run python3 -I "$R/counts.py"
slot_run cargo run --release -p magpie-stress -- crash --durability os --n 12 --rebuild 1 --work-dir "$CARGO_TARGET_DIR/rebuild-stress" --out "$R/rebuild.json"
```

## Planted faults

[plant.py](plant.py) temporarily adds fault branches in two source files. Each child enables just one. Each test must first pass without a fault. A second control limits the cold build to one block and requires the exact fallback to work. A failure counts only when the named test panics and Cargo exits 101. The runner restores both source files and checks their contents. Run it alone in a clean private checkout with its own build directory. Rebuild afterwards.

The [first run](mutations-first.txt) ended with 12 caught and one gap. The growth test had rewritten all live summaries in one commit before reopening. Reading just one segment could succeed. I changed the test paired with `one-segment` to the existing two-segment fixture, which checks both the live hit and the number of terms walked. No engine change.

The [second run](mutations.txt) caught 13 of 13 after eight passing controls. For `one-segment` the live id happened to be in the first segment. The coverage assertion still failed with cumulative counts of two streams and two terms instead of three and three. The production source matched `c7bb209a` again after each campaign.

On [restored source](restored.txt) all six focused integration tests and three regular filter unit tests passed. The scale test was ignored in this rerun and had passed separately. [Instruction check](split.txt) passed with 305 old lines checked and none missing. [Final exit codes](finish.txt).

| Planted fault | Test that failed |
|---|---|
| `forget-add` skips every summary insertion | `every_id_returns_after_growth_and_a_cold_start` |
| `one-segment` walks only the first segment | `the_trace_number_lookups_are_counted` |
| `publish-prefix` uses an incomplete cold build at capacity | `every_id_returns_after_growth_and_a_cold_start` |
| `wrong-hash` changes only the cold hash | `the_trace_number_lookups_are_counted` |
| `last-layer` ignores older layers | `growth_keeps_every_bit_and_stops_at_the_budget` |
| `no-orphans` skips the span lookup in repair | `repair_finds_an_orphan_on_spans_and_a_late_write_finds_the_repaired_summary` |
| `all-positive` probes every id | `new_ids_skip_at_least_nine_in_ten_probes_at_each_segment_count` |
| `rescan` drops the filter on every commit | `the_trace_number_lookups_are_counted` |
| `never-shrink` retains old layers after purge | `the_trace_number_lookups_are_counted` |
| `grow-on-repeat` inserts the same id again | `repeated_summaries_do_not_grow_the_filter` |
| `ignore-cap` keeps an incomplete filter | `a_full_filter_falls_back_for_old_and_new_ids` |
| `hide-probes` reports zero dictionary calls | `the_trace_number_lookups_are_counted` |
| `hide-hits` reports zero term hits | `the_trace_number_lookups_are_counted` |

```sh
(
  export TMPDIR=$(mktemp -d "$CARGO_TARGET_DIR/mutations.XXXXXXXX")
  trap 'rm -rf "$TMPDIR"' EXIT
  slot_run python3 -I "$R/plant.py"
)
git diff --exit-code HEAD -- crates/core/src
slot_run cargo test --release -p magpiedb --test lookup_counts --test trace_lookups --test trace_numbers
slot_run cargo test --release -p magpiedb --lib store::known::tests
slot_run python3 docs/agents/check-split.py
```

## Limits

No claim about wall time, a billion-span rerun, speed on a cold store, allocator RSS, real power loss or an unconditional percentage for all inputs. A deleted id or a collision can cost every segment. At the memory ceiling the rest of that open uses exact lookup.
