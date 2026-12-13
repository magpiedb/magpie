#!/usr/bin/env python3
"""F-R-1: the most bytes that `get_trace` has allocated at one time, on the two big traces of `magpie-stress bigtrace`
(`plain` and `repeated-history`), pieces off and on. The stress tool writes the store and compares every span of the
answer with what it wrote. This script puts the counting allocator of `tests/trace_memory.rs` into the tool.

Usage: stress.py <repo> <label> [<spans>] >> stress.jsonl. Run it in a scratch copy of the checkout: it edits
`stress/src/main.rs`."""
import json, os, shutil, subprocess, sys, tempfile

repo, label, spans = sys.argv[1], sys.argv[2], (sys.argv[3:] or ["100000"])[0]
test = open(f"{repo}/crates/core/tests/trace_memory.rs").read()
count = test[test.index("struct Counting;"):test.index("/// The next number of a made-up row")]
main = open(f"{repo}/stress/src/main.rs").read()
for code, planted in [
    ("            let spans = st.get_trace(&big)?;\n            let (held_mb",
     "            let (spans, peak, asked) = count(|| st.get_trace(&big));\n            let (spans, kept) = (spans?, magpiedb::testing::TRACE_KEPT.get());\n            let room: usize = spans.iter().map(|s| s.input.capacity() + s.output.capacity()).sum();\n            let (held_mb"),
    ('out = json!({"spans": spans.len(), "spans_checked"', 'out = json!({"peak_bytes": peak, "asked_bytes": asked, "strings_bytes": room, "pieces_kept": kept, "spans": spans.len(), "spans_checked"'),
]:
    assert main.count(code) == 1, code
    main = main.replace(code, planted)
main += "\nuse std::{alloc::{GlobalAlloc, Layout, System}, cell::Cell};\n" + count
open(f"{repo}/stress/src/main.rs", "w").write(main)
subprocess.run(["cargo", "build", "-q", "--release", "-p", "magpie-stress"], cwd=repo, check=True)
for workload in ["plain", "repeated-history"]:
    for pieces in [False, True]:
        d = tempfile.mkdtemp(prefix="magpie-trace-read-")
        for step in ["write", "get_trace"]:
            args = [f"{repo}/target/release/magpie-stress", "child-bigtrace", step, d, spans, "--workload", workload] + ["--pieces"] * pieces
            out = json.loads(subprocess.run(args, stdout=subprocess.PIPE, check=True).stdout)
            assert out["pass"], out
        shutil.rmtree(d)
        row = {"code": label, "workload": workload, "pieces": pieces}
        print(json.dumps(row | {k: out[k] for k in ["spans_checked", "text_bytes", "strings_bytes", "peak_bytes", "asked_bytes", "pieces_kept"]}), flush=True)
