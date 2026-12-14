# Word search with pieces

## The word pass (F175, 2026-12-14)

- `pass.jsonl`: one line for each data set, kind of query, way to ask and seed. `before_*` is main 2b3bfda5, `off` and `on` the word pass without and with pieces: instructions of one query, the mean of eight, warm. `answer` and `input` are the first 16 digits of a SHA-256. `-one`: the same stores with their segments joined into one.
- `python3 -I results/word-pieces/rows.py` prints the summary and every row over a line. `... rows.py all` prints all rows.
- `work.jsonl`: instructions of one count of 14 small filters on one made-up store, two rounds, for main 2b3bfda5, the word pass before its review (3ec330d9, `before`) and after it (`now`). Made by `work.py` with `work.rs`, which checks each count; how to run it is at its top.
- `planted.py`: the planted bugs. It wants a copy of the repo. `planted.jsonl`: what each run gave.
- A row was measured as the research below did: `/usr/bin/time -l` around `magpie-bench g6-kinds` with 1 and with 1+n runs, n until the difference is 500 million instructions. The rows named `threaded_count` and lists over several segments run on several threads: they move by up to 20% between two runs of one build.

## The research before it (2026-12-13)

[The builder's plan](../../docs/plans/WORD-PIECES.md) explains the result. These are disposable research patches. The checkout has no change to the engine or harness.

## Check the saved evidence

Run `python3 -I results/word-pieces/check.py` from the root. It requires only Python. It checks the complete grid, duplicates, hashes across runs, count versus threaded count, the instruction deltas and the list histograms. It cannot reconstruct an answer from a hash. The generating runner compared each run with the first plain base answer and rejected errors and unstable answers. This is differential testing. A shared error in the base and probe could pass.

- `inputs.json` records source versions, machine, input and binary hashes and a counter check. `stores.json` records case hashes and segment sizes. Its side 0 is off, 1 is on. `before` is the number of segments before the first merge. Each store had another merge until both index metadata files were unchanged. The reference branch refreshes its ingest report. Main at this commit does not. The measured segment counts off/on were small 1/2, WildChat 2/4, LMCache-new 1/1, SWE-smith 3/3.
- `base.jsonl` and `adaptive.jsonl` cover the full grid. The intermediate `probe.jsonl` and `join.jsonl` cover the focused rows. `serial.jsonl` changes only the threshold for pooling list work. `follow.jsonl` keeps additional list controls and three more pairs on each of two variable threaded rows. No run was discarded in favor of a better one.
- `one` and `many` count process instructions retired for g6-kinds with 1 and 1+n warm runs. `warm` is floor((many − one) / n) for **all eight cases**. The seed for n is the saved F-GP-5 repeat count. Grow n until the delta reaches one billion instructions. The count includes harness work, serializing the output and hashing pages. Thread scheduling and process startup still vary. The reported totals come from builds without any counter hooks. The benchmark writes timing fields to private scratch files. No time was used or retained.
- `input` hashes the filtered case file. `answer` hashes the ordered vector of eight answer objects (JSON sorted by key). Counts are integers. List answers include row count, ordered row digest, presence of the next page and cursor digest. See `bench/magpie/src/gate6.rs` 64–66 and 430–575. Case files contain private words. Never copy them, stores, harness output or stderr into results.
- `count.jsonl` is a **separate build of the original query path**. Each probe stores [calls, instructions] over 15 warm passes, with the first call of each case excluded. Divide both by 15. The original harness's `fast` counters include the cold pass too. `postings_df` is the sum of frequencies of opened lists including keys and reopens. It need not be the number of documents advanced. `calibration` stores one median read cost. The probes use this Mac's thread_selfcounts selector 1 and first counter. They subtract the median of 101 adjacent reads and remove enclosed scopes on the same thread. The `cal.c` check runs a two-instruction loop once and a million times. The triples in inputs.json give both return codes and the raw counter delta. The probes do not charge scheduler work to a worker's parent. Tiny scopes are approximate. Separate code generation, interrupts and the probes' own work prevent exact attribution.
- `shape.jsonl` is a second independent build. Each array gives max_doc, live docs, four physical frequencies and 16 histogram counts. The four bits in order are input, w_in, output and w_out. Only this offline diagnostic allocates a byte per document. It checks actual postings without relying on how the writer built them.

## Repeat on this Mac

Use a fresh scratch folder, Python 3, the named Rust toolchain and the same private data. The script below runs from the repo root. It needs the two commits from inputs.json locally. It extracts base source into a temporary directory. It never patches your working tree. Hold new work when the one-minute load exceeds 20. Do not use a shared target. Use an ordinary shell with no benchmark overrides. Do not run Python with assertions disabled.

```sh
set -eu
export SDKROOT=/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk
export CARGO_BUILD_JOBS=4
export D="$HOME/magpie-work-notes/launch-proof/qw-checkout/data"
export W="$(mktemp -d /tmp/word-pieces.XXXXXXXX)"
export CARGO_TARGET_DIR="$W/target"
R="$PWD/results/word-pieces"
mkdir "$W/src"
git archive 0dbd38f830cf224e3172781d8a639a0a3d4d4bba | tar -x -C "$W/src"
git show 2eac00264464edd3db80c410f19dffcdce99ef11:results/gate6-protocol/instructions.jsonl > "$W/ref.jsonl"
cp "$R"/{load,measure,follow}.py "$W/"
cd "$W/src"
wait_for_load() {
    while uptime | awk -F'load averages?: ' '{exit !($2+0>20)}'
    do sleep 10
    done
}
build_word_probe() {
    wait_for_load
    nice -n 15 cargo build --locked --release -p magpie-bench
    cp "$CARGO_TARGET_DIR/release/magpie-bench" "$W/$1"
}
build_word_probe base
for b in count shape serial
do
    git apply "$R/$b.patch"
    build_word_probe "$b"
    git apply -R "$R/$b.patch"
done
for b in probe join adaptive
do
    git apply "$R/$b.patch"
    build_word_probe "$b"
done
wait_for_load
nice -n 15 clang -O2 "$R/cal.c" -o "$W/cal"
nice -n 15 "$W/cal"
nice -n 15 python3 "$W/load.py" > "$W/load.log" 2>&1
nice -n 15 python3 "$W/measure.py" base count shape probe join serial adaptive
nice -n 15 python3 "$W/measure.py" base adaptive more
nice -n 15 python3 "$W/follow.py"
nice -n 15 python3 - <<'PY'
from pathlib import Path
import json, os
w = Path(os.environ['W'])
(w/'stores.json').write_text(json.dumps({p.stem: json.loads(p.read_text()) for p in w.glob('*.rest')}))
PY
nice -n 15 python3 -I "$R/check.py" "$W"
cd "$R"
rm -rf -- "$W"
```

The original run overlapped some independent builds, loads and counts while load permitted. The commands above serialize them for convenience. The only changes to the runner here are selecting the serial and intermediate subsets in one invocation and checking for disabled assertions. The binaries were built in separate stages from one source tree and one private target. The chosen stores were reused read-only after merging. The reference's case selection is unchanged. The first pair of builds and the three query probes share the same public calls. None of these research binaries is a release candidate.
