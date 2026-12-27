#!/bin/bash
# The tests load_memory and budget_alloc before and after, on one Linux machine with 4 CPUs. In a clean checkout:
#   results/compute-2026-12-27/load-memory-text-once/measure.sh same|load|budget > out.txt
# same: the spans of every load, made by the old and by the new `batch`: one hash each, the same room in each text.
# load, budget: old and new in turn. `T <what> <wall s> <user s> <system s> <max RSS KB>` is GNU time.
set -euo pipefail
cd "$(dirname "$0")/../../.."
base=$(git merge-base HEAD origin/main)
echo "$(uname -srm), $(nproc) CPUs, $(rustc --version), commit $(git rev-parse --short HEAD), base $(git rev-parse --short "$base")"
# <package> <test>: builds the test of both versions, as /tmp/<test>-old and /tmp/<test>-new
both() {
  for v in new old; do
    [ $v = new ] || git show "$base:crates/$1/tests/$2.rs" > "crates/$1/tests/$2.rs"
    cargo test --release --locked -p "$3" --test "$2" --no-run --message-format json 2>/dev/null | python3 -c '
import json, shutil, sys
exe = [m["executable"] for m in map(json.loads, sys.stdin) if m.get("reason") == "compiler-artifact" and m.get("executable") and m["target"]["name"] == sys.argv[1]]
shutil.copy(exe[-1], sys.argv[2])' "$2" "/tmp/$2-$v"
  done
  git checkout -q -- crates
}
case $1 in
  same)
    python3 - "$base" <<'P'
import subprocess, sys
f = "crates/core/tests/load_memory.rs"
old, new = subprocess.run(["git", "show", f"{sys.argv[1]}:{f}"], check=True, capture_output=True, text=True).stdout, open(f).read()
part = lambda s: s[s.index("/// `bytes` of words"):s.index("fn write_all(")].replace("struct Kind", "pub struct Kind").replace("fn batch", "pub fn batch").replace("\n    name:", "\n    pub name:").replace("\n    batch:", "\n    pub batch:").replace("\n    spans:", "\n    pub spans:")
kinds = new[new.index("let kinds = ["):new.index("let mut over = ")]
assert kinds == old[old.index("let kinds = ["):old.index("let mut over = ")]
assert part(old) != part(new)
fields = "input vocabulary chat attributes callers stands_still_ms".split()
pub = lambda s: "".join(f"mod {n} {{\n#![allow(dead_code)]\nuse magpiedb::*;\n{t}\n}}\n" for n, t in s)
def opened(s):
    for x in fields:
        s = s.replace(f"\n    {x}:", f"\n    pub {x}:")
    return s
print("the parts of load_memory.rs that make the spans: old", len(part(old)), "bytes, new", len(part(new)))
open("crates/core/tests/same_spans.rs", "w").write(pub([("old", opened(part(old))), ("new", opened(part(new)))]) + """
use std::hash::{DefaultHasher, Hasher};
fn hash(spans: &[magpiedb::Span], h: &mut DefaultHasher) -> u64 {
    for s in spans {
        h.write(&serde_json::to_vec(s).unwrap());
        h.write_usize(s.input.capacity());
    }
    h.finish()
}
#[test]
fn same() {
    let a = { use old::Kind; KINDS };
    let b = { use new::Kind; KINDS };
    for (a, b) in a.iter().zip(&b) {
        let (mut x, mut y, mut bytes, mut from) = (DefaultHasher::new(), DefaultHasher::new(), 0usize, 0);
        while from < a.spans {
            let (s, t) = (old::batch(a, from, &mut (from as u64 + 1)), new::batch(b, from, &mut (from as u64 + 1)));
            bytes += s.iter().map(|s| s.input.len()).sum::<usize>();
            assert_eq!(s.len(), t.len());
            assert_eq!(hash(&s, &mut x), hash(&t, &mut y), "{}: from {from}", a.name);
            from += a.batch;
        }
        println!("{}: {} spans, {} MB of text, old {:016x}, new {:016x}", a.name, a.spans, bytes >> 20, x.finish(), y.finish());
    }
}
""".replace("KINDS", kinds[len("let kinds = "):kinds.rindex(";")]))
P
    cargo test --release --locked -p magpiedb --test same_spans -- --nocapture 2>&1 | grep -v Compiling
    rm crates/core/tests/same_spans.rs ;;
  load)
    both core load_memory magpiedb
    for n in 1 2; do
      order="old new"; [ $n = 1 ] || order="new old"
      for v in $order; do
        /usr/bin/time -f "T load_memory-$v-$n %e %U %S %M" "/tmp/load_memory-$v" --test-threads=4 --nocapture 2>&1 | grep -v ' of 1536 MB; \[\]\|^$\|in another part'
      done
    done ;;
  budget)
    both server budget_alloc magpie-server
    for n in 1 2 3; do
      for v in old new; do /usr/bin/time -f "T budget_alloc-$v-$n %e %U %S %M" "/tmp/budget_alloc-$v" --nocapture > "/tmp/budget-$v-$n" 2>&1; tail -1 "/tmp/budget-$v-$n"; done
    done
    echo "the bodies, the counts and the peaks of the decodes, old against new (sorted; no line below: the same):"
    lines() { grep '^OTLP\|^scores\|^diff\|^why' "$1" | sort; }
    diff <(lines /tmp/budget-old-1) <(lines /tmp/budget-new-1) || true
    lines /tmp/budget-new-1 | wc -l
    lines /tmp/budget-new-1 | cut -c1-230 ;;
esac
