#!/usr/bin/env python3
"""The test of the split of AGENTS.md (2026-12-01).

Every bullet, numbered step and code line of the old root AGENTS.md (commit
41d4a24) must be in the new instruction files as it was. A bullet of "Core
facts" has one home (plus, for a few, the root file). The root file, and the
root file with each area file, must fit what Codex loads (32 KiB in total).
Run from anywhere: python3 docs/agents/check-split.py
"""
import re, subprocess, sys
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
BASE = "41d4a24"
SUFFIX = " (also in the root file)"
ROOT_MAX, CHAIN_MAX = 12 * 1024, 24 * 1024  # the root had 9 KiB at first: three more cross-area facts needed room
AREAS = ["crates/core", "crates/server", "crates/s3", "bindings", "bench", "stress"]
FILES = (["AGENTS.md", "CLAUDE.md"]
         + [f"{a}/{n}" for a in AREAS for n in ("AGENTS.md", "CLAUDE.md")]
         + [f"crates/core/docs/agent-{n}.md" for n in ("storage", "queries", "pieces")]
         + ["docs/agents/commands.md", "docs/agents/lessons.md"])
# Old lines reworded on purpose: old line -> reason. Empty: nothing was reworded.
ALLOW = {
    'docs/               QUICKSTART.md (every command on it was run: run them again when a route or an answer changes), PRODUCT.md, PLAN.md, FINDINGS.md, MARKET.md, DESIGN-PIECES.md (the design for "store and index a repeated piece once", ANU-72: its build step 1, the file format of schema 10, is in the store (F56); nothing is cut yet; its sizes are from the bench; the counting programs are in `bench/pieces-estimate/`); market/: the research reports behind MARKET.md (1 to 4: trace products; 5: the databases we compete with); img/: the two system design pictures and the script that draws them':
        "docs/QUICKSTART.md was replaced by the user guide docs/guide/ (LAUNCH item 15, 2026-12-04): the layout line names guide/",
    '3. Run `cargo test --release -p magpiedb` and `bench/magpie/run.sh dev zstd` (and `... dev zstd live` if writes changed).':
        "the variant `zstd` is the old default (zstd 3, 16 KB blocks); the step now names the default, zstd9-b1048576",
    "- Schema 10 (ANU-72 build step 1, D80 to D82, F56) is the file format of pieces. In every store of the product its 11 fields of pieces (`f::PIECE_COLUMNS`, `PIECE_ENDS`, `R_PIECE`, `PIECE_WORDS` in `span.rs`; the last 11 of the schema) are empty, no text is cut, and `Options::pieces` changes nothing. `Fields` has handles for the eight that build step 2 fills (`p`, `o`, `r`, `r_end`: input, output), none yet for `r_piece` and the words fields.":
        "the file format is schema 11 since ANU-72 build step 3, gate 1 (F60): 15 fields of pieces, and `Fields` has a handle for each",
    "- A text that is empty has no value (`Fields::to_doc`). Never `add_text` an empty `input` or `output`: an empty value is a gap of 4,096 positions between two runs of pieces. `has_input` and `has_output` say what the span has.":
        "the gap of an empty value is 64 positions since schema 11 (D91)",
    "- Two analyzers (`tokenizer.rs`). `field_analyzer()` is the one registered under `magpie`, for `error`, `input`, `output`: the words of the plain one at the same positions, each 0 positions long, plus two marks that are words of the index: U+0002 at the position of a last word that is too long to index, and U+0003 (4,096 positions long, `GAP`) for an empty value. `analyzer()` is the plain one: queries (`tokenize` in `query.rs`), the cutter of a later step, the reference copies in `tests/model.rs` and `bench/real/convert.mjs`. For a text with one value the index has the words and positions of the plain one (test `one_value_has_the_positions_of_the_plain_analyzer`), so those copies did not change.":
        "the gap mark is 64 positions long since schema 11 (D91)",
    '- Every read of `input` or `output` from a stored document goes through `Fields::text` (all values, one after the other, then the end bytes) or `Fields::text_start` (the first n characters: it copies only the values that hold them). Never `get_first` for these two fields, and never join all values for a preview. `a_cut_text_reads_back_everywhere` (`tests/pieces.rs`) compares every read call with a store that cut nothing; a read of the first value only fails it (planted bugs 17 and 18 of step 2; in step 1 the second one could not be caught).':
        "since ANU-72 change 3b-1 (F67) a text can have a pointer: a read of a stored span goes through the resolver of owners (owners::Texts), which uses Fields::text and Fields::text_start for a text with no pointer",
    "cargo test --release -p magpiedb --test model model_cut -- --nocapture   # the model test with long texts that the store cuts (ANU-72 build step 2): prints how many long texts it made and how many queries over a cut it asked; fails under a floor":
        "since ANU-72 change 3b-2 (D160) `model_cut` makes pointers with Options::pieces: the command stays, its comment says what it prints now",
    "MAGPIE_TESTING_CUT_TEXTS=1 cargo test --release -p magpiedb -- --test-threads=4   # the whole core suite with the test switch on: every store cuts its texts of 256 bytes or more (a second run, not in place of the run with the switch off)":
        "the test switch `testing::CUT_TEXTS` and its variable are gone since ANU-72 change 3b-2 (D160): Options::pieces cuts; the command is the feature `pieces-default`",
    "CUT=1 RESULTS=<abs dir> bench/magpie/run.sh <profile> zstd9-b1048576 [live]   # a load with the test switch on: store and result file get \"-cut\" in the name, the result says `\"cut_texts\": true`; the answers must still pass":
        "`CUT=1` is gone since ANU-72 change 3b-2 (D160) and refused: `PIECES=1 bench/magpie/run.sh` loads with Options::pieces",
    "cargo run --release -p magpie-stress -- crash --cut --durability disk --n 20 --tag anu72-step2-disk   # the crash test with the switch on and long texts (only `crash` takes --cut); the result says how many texts were cut":
        "`magpie-stress --cut` is gone since ANU-72 change 3b-2 (D160) and refused: `--pieces`",
    "- Build step 2 (F58, D84 to D88): with the test switch `testing::CUT_TEXTS` a store cuts each `input` and `output` of 256 bytes or more into pieces, every piece the span's own: one value of the text field for each piece, `o_in` / `o_out`, the end bytes (`r_in_end`, `r_out_end`), and the numbers (`p_in`, `r_in`, ...). No pointer: the store is not smaller, it is a little larger. The switch is per thread and a store takes it at `open` (set it before `Store::open`, and set it back before you open a control store). Its start value is the environment variable `MAGPIE_TESTING_CUT_TEXTS=1`, read in that one place. Never use the switch outside a test or a measurement, and never tie it to `Options::pieces`.":
        "the test switch of build step 2 is gone since ANU-72 change 3b-2 (D160): the line says so and keeps the history",
    "- The cut is made on the caller's thread (`prepare_spans`, `Fields::to_doc` with a `Cutter`); the piece numbers come from the writer thread (`Writer::apply`, `Fields::number_pieces`), like the trace number. An `upsert` gives the new version new numbers (the rule \"the same numbers again\" comes with the pointers, build step 3).":
        "since ANU-72 change 3b-2 the writer thread plans a cut text (`plan::plan`, `Fields::put_texts`); `Fields::number_pieces` is gone",
    "- `next_piece` (D81) is in the payload of every commit: three calls of `payload(..)` in `store.rs` (the two commits of `commit_inner`, and `finish_spans` for a half-done drop or delete). `open` reads it from the span index (`span_sizes`). It stays 0 in a store that cuts no text; with the test switch on each piece takes a number (`tests/pieces.rs` computes the numbers it expects with the store's cutter, `internals::Cutter`).":
        "since ANU-72 change 3b-2 each own piece of a planned text takes a number (no test switch), and the numbers run out at `plan::MAX_PIECE`",
    "- The planted bugs of ANU-72 build steps 1 and 2 are in `results/planted-bugs-anu72-step2.jsonl` (38: the script `results/anu72-step2/plant.py`; the file of step 1 is the record of that step). After a change of `cut.rs`, of `field_analyzer`, of the text code of `Store::build`, of the texts in `to_doc`, of `Fields::text` or `text_start`, of `number_pieces`, of the commit payload, or of `Gen::cut_text` and `Gen::cut_needles` in the model test: plant them again.":
        "`number_pieces` is gone since ANU-72 change 3b-2: the list of what makes these bugs be planted again names `plan.rs` and `Fields::put_texts`",
    "bench/magpie/run.sh <profile> zstd<level>-b<block bytes>   # a load with given doc store settings. zstd9-b1048576 is the default of the core (D74); the variant `zstd` is zstd 3 with 16 KB blocks, the default until F50":
        "the default of the core is zstd19-b1048576 since D-ds-1 (F-docstore); the line names both and the fixed level of the traces index",
    "- The traces index always has doc store blocks of 16,384 bytes and zstd 3 (`doc_store(opts, i)` in `store.rs`, D72). Never give it the span index's block size: a list of traces would unpack big blocks again.":
        "the traces index has zstd 19 since D-ds-1 (F-docstore)",
    "- The doc store settings are not part of the file format (D69). A writer applies `compression` and `docstore_block_bytes` at each open. A merge with no deletes copies whole blocks, so old data keeps its block size.":
        "the merge rule of Tantivy 0.27 was read and tested (F-docstore, D-ds-3): a merge copies blocks only of a segment with no deletes and 6 blocks or more; the line says that, and why no compatibility number is needed (D-ds-2)",
    "- The default doc store settings of the span index are zstd 9 and blocks of 1 MB (D74, F50). A read of one stored span unpacks its whole block: a whole trace takes 0.3 to 0.5 ms, a page of 50 search results with previews 2.9 to 6.2 ms (one stored span per row). Lists of traces and sessions read no stored span (D71). Never add a read of a stored span to a list without a count of the blocks it unpacks.":
        "the default level of the stored spans is 19 since D-ds-1 (F-docstore)",
    "- In `bench/magpie` the variant `zstd` means zstd 3 with 16 KB blocks, not the default: a result file named `magpie-zstd-*` is not a result of the default settings. The default is `zstd9-b1048576`.":
        "the default variant is zstd19-b1048576 since D-ds-1 (F-docstore, D-ds-4)",
}

old = subprocess.run(["git", "-C", str(REPO), "show", f"{BASE}:AGENTS.md"],
                     capture_output=True, text=True, check=True).stdout.splitlines()

need, core_facts, in_code, section = [], set(), False, ""
for line in old:
    s = line.strip()
    if s.startswith("```"):
        in_code = not in_code
        continue
    if not in_code and line.startswith("## "):
        section = line
    if not s:
        continue
    if in_code or s.startswith("- ") or re.match(r"\d+\. ", s):
        need.append(s)
        if section.startswith("## Core facts") and s.startswith("- "):
            core_facts.add(s)

text = {}
for f in FILES:
    p = REPO / f
    if not p.exists():
        print(f"MISSING FILE {f}")
        sys.exit(1)
    text[f] = p.read_bytes()
lines = {f: {l.strip().removesuffix(SUFFIX) for l in t.decode().splitlines()} for f, t in text.items()}

missing = [s for s in need if s not in ALLOW and not any(s in ls for ls in lines.values())]
for s in missing:
    print("MISSING:", s[:160])
for s in sorted(core_facts):
    homes = [f for f, ls in lines.items() if s in ls and f != "AGENTS.md"]
    if len(homes) > 1:
        print("TWO HOMES:", homes, s[:100])
    in_root = s in lines["AGENTS.md"]
    if in_root and not any((s + SUFFIX) in t.decode() for f, t in text.items() if f != "AGENTS.md"):
        print("ROOT DOUBLE WITHOUT '(also in the root file)':", s[:100])

fail = bool(missing)
print(f"\n{'file':40} {'bytes':>7} {'lines':>6}")
for f, t in text.items():
    print(f"{f:40} {len(t):7} {t.count(b'\n'):6}")
root = len(text["AGENTS.md"])
if root > ROOT_MAX:
    print(f"FAIL: root AGENTS.md is {root} bytes, limit {ROOT_MAX}")
    fail = True
for a in AREAS:
    chain = root + len(text[f"{a}/AGENTS.md"])
    print(f"chain root + {a}/AGENTS.md: {chain} bytes")
    if chain > CHAIN_MAX:
        print(f"FAIL: over {CHAIN_MAX}")
        fail = True
print(f"\n{len(need)} old lines checked, {len(missing)} missing, {len(core_facts)} core facts")
sys.exit(1 if fail else 0)
