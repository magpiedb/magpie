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
ROOT_MAX, CHAIN_MAX = 12 * 1024, 26 * 1024  # the root had 9 KiB at first: three more cross-area facts needed room
AREAS = ["crates/core", "crates/server", "crates/s3", "bindings", "bench", "stress"]
FILES = (["AGENTS.md", "CLAUDE.md"]
         + [f"{a}/{n}" for a in AREAS for n in ("AGENTS.md", "CLAUDE.md")]
         + [f"crates/core/docs/agent-{n}.md" for n in ("storage", "queries", "pieces", "ahead")]
         + ["docs/agents/commands.md", "docs/agents/lessons.md"])
# Old lines reworded on purpose: old line -> reason. Empty: nothing was reworded.
ALLOW = {
    "- The reader's block cache is bounded in bytes (`doc_cache_blocks`, D70). If the default block size changes, read that function.":
        "since D721 (F205, 2026-12-27) the unpacked blocks of all segments have one limit in bytes: the line names `UNPACKED_BYTES`",
    "bench/report.mjs    results/*.json -> results/TABLES.md":
        "results/TABLES.md is the fair race on AWS since 2026-12-06 (ANU-70, F105); report.mjs prints the old laptop tables, kept in results/TABLES-old-laptop.md",
    "node bench/report.mjs > results/TABLES.md":
        "results/TABLES.md is the fair race on AWS since 2026-12-06 (ANU-70, F105); the command must not overwrite it, so it prints the old laptop tables for results/TABLES-old-laptop.md",
    'docs/               QUICKSTART.md (every command on it was run: run them again when a route or an answer changes), PRODUCT.md, PLAN.md, FINDINGS.md, MARKET.md, DESIGN-PIECES.md (the design for "store and index a repeated piece once", ANU-72: its build step 1, the file format of schema 10, is in the store (F56); nothing is cut yet; its sizes are from the bench; the counting programs are in `bench/pieces-estimate/`); market/: the research reports behind MARKET.md (1 to 4: trace products; 5: the databases we compete with); img/: the two system design pictures and the script that draws them':
        "docs/QUICKSTART.md was replaced by the user guide docs/guide/ (LAUNCH item 15, 2026-12-04): the layout line names guide/",
    '3. Run `cargo test --release -p magpiedb` and `bench/magpie/run.sh dev zstd` (and `... dev zstd live` if writes changed).':
        "the variant `zstd` is the old default (zstd 3, 16 KB blocks); the step now names the default, zstd9-b1048576; since 2026-12-27 GitHub runs the whole suite, not the laptop",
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
        "the test switch `testing::CUT_TEXTS` and its variable are gone since ANU-72 change 3b-2 (D160): Options::pieces cuts; pieces are on by default since D710, the other mode is the feature `pieces-off-default`",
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
    "- Plan and status: `docs/PRODUCT.md` (start here), `docs/PLAN.md` (engine decisions D1.., stop conditions).":
        "the public/private split (2026-12-06): docs/PRODUCT.md moved to the private repo magpie-internal; the line names docs/PLAN.md and says where the product plan is",
    "- What the market needs: `docs/MARKET.md` (features of 10 products, what the store must do for each, Magpie's status, the must-have list; sources in `docs/market/`). The order of the roadmap comes from it. Update its \"Magpie today\" cell in the same change that ships a feature.":
        "the public/private split (2026-12-06): docs/MARKET.md and docs/market/ moved to the private repo magpie-internal; the rule is in the README of that repo",
    "bindings/mastra/    magpiedb-mastra (private, never published): Mastra observability store (spans, traces) on the Node package. README.md: mapping, Mastra test counts, gaps":
        "the public/private split (2026-12-06): the adapter bindings/mastra moved to the private repo magpie-internal",
    "(cd bindings/mastra && npm install && npm test && MASTRA_SRC=/tmp/mastra-src npm run test:mastra)   # needs bindings/node built and a Mastra checkout (checked 2026-11-29)":
        "the public/private split (2026-12-06): the adapter bindings/mastra moved to the private repo magpie-internal; its test command is in the README of that repo",
    "4. If behaviour or numbers changed: update `docs/FINDINGS.md` (a new F section, never rewrite old results), `docs/PLAN.md` for decisions, `docs/PRODUCT.md` for status.":
        "the public/private split (2026-12-06): docs/PRODUCT.md moved to the private repo magpie-internal; the step names FINDINGS and PLAN",
    "- A query struct made with `..Default::default()` in Rust has `limit: 0` (only the count). The default of 50 is the JSON default (`DEFAULT_LIMIT`), not the Rust one.":
        "since ANU-93 (D384) the Rust `Default` of the three list queries has `limit: DEFAULT_LIMIT`; the line in crates/core/docs/agent-queries.md says so",
    "- An open writer store holds 21 threads and about 7 MB before any write, whatever the `Options`. macOS stops a process at 6,144 threads: the 293rd open store failed, and then commits of open stores failed too (F25). Never open stores without a limit (the server's tenant router has `--max-open-tenants`).":
        "ANU-51 and ANU-91 (2026-12-10): the search pool is one for the process and the merge threads come from Options::merge_threads, so the threads of a store depend on its options; the line keeps F25 and the limit rule",
    "- Masking of private data (D77, `crates/core/src/mask.rs`) runs in ONE place: `Store::add` and `Store::write_scores`, before `self.record(..)` makes the log record. Never mask later, and never add a write path that does not go through these two: the log, both indexes, the summaries, the previews and the exports must only ever see masked text. Replay never masks (the records are masked), so a store opens with any policy or none.":
        "since ANU-118 gate R there is a third way into the index, `Store::replay` (pub(crate), only the upgrade in place calls it, with spans that come out of a store): the rule names it (docs/DESIGN-UPGRADE.md B11)",
    'bindings/python/    magpiedb (PyPI, `import magpiedb`): pyo3 + maturin binding of the engine, one abi3 wheel for CPython 3.9+. README.md, python/magpiedb/__init__.pyi, tests/':
        'the types of the Python package are a module of their own since ANU-142 (D596): the line names the folder',
    'target/release/magpie-server keygen --tenant acme --rights read,write >> keys.jsonl     # a new API key: the file line on stdout, the key once on stderr':
        '`keygen --keys-file` writes the file itself since ANU-142 (D590)',
    '- A new `GroupBy` or `StrField` variant also goes into `rollup_plan`, `group_keys` in `tests/model.rs`, the `.d.ts`, the `.pyi` and the three READMEs. A sum that does not fit 64 bits is an error also in a row that `limit` cuts.':
        'the Python types are in `_types.py` since ANU-142 (D596), not in the `.pyi`',
    "- Tantivy version is pinned (`=0.27.0`). Check its source in `~/.cargo/registry/src/*/tantivy-0.27.0` before you assume how an API behaves.":
        "since ANU-140 (D612) the workspace has its own copy of Tantivy in crates/tantivy: the line says where to read it",
    '- A new `Score` field goes into `normalized`, `score_to_doc`, `score_from_doc`, the key (if it tells two scores apart), `score_key` in `tests/model.rs`, `Op::Scores` in `stress/src/main.rs`, the `.d.ts`, the `.pyi`.':
        'the Python types are in `_types.py` since ANU-142 (D596), not in the `.pyi`',
    "crates/server/      magpie-server: OTLP in (HTTP, gRPC), JSON query API out. README.md has the API and the GenAI mapping":
        "README.md is the short page for users since 2026-12-14; docs/reference.md has the API and the GenAI mapping",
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

# The long server notes moved on 2026-12-14: crates/server/README.md is now the short page for users.
MOVED = ("crates/server/README.md", "crates/server/docs/reference.md")
missing = [s for s in need if s not in ALLOW and not any(s in ls or s.replace(*MOVED) in ls for ls in lines.values())]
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
print(f"\n{'FAIL' if fail else 'OK'}: {len(need)} old lines checked, {len(missing)} missing, {len(core_facts)} core facts")
sys.exit(1 if fail else 0)
