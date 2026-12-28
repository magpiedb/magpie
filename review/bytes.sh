#!/bin/bash
# review/bytes.sh <scratch folder> [base]: the input of review/bytes_input.rs, written by main and by this branch.
# EVERY file is compared (also traces/): segment files by kind and SHA-256, the others by name and SHA-256.
set -u
here=$(cd "$(dirname "$0")/.." && pwd); w=${1:?a scratch folder}; base=${2:-origin/main}; mkdir -p "$w"
for who in base new; do
  ref=$base; [ $who = new ] && ref=origin/claude/pack-gate3
  [ -d "$w/$who" ] || git -C "$here" worktree add --detach "$w/$who" "$ref" >/dev/null || exit 2
  mkdir -p "$w/$who/crates/core/examples"; cp "$here/review/bytes_input.rs" "$w/$who/crates/core/examples/"
  (cd "$w/$who" && cargo build --release -q -p magpiedb --example bytes_input --target-dir "$w/target-$who" 2>"$w/$who.log") || { tail -20 "$w/$who.log"; exit 2; }
done
list() { python3 -I - "$1" <<'PY'
import hashlib, json, os, re, sys
root, out = sys.argv[1], []
for d, _, fs in os.walk(root):
    for n in fs:
        p = os.path.join(d, n); rel = os.path.relpath(d, root); b = open(p, "rb").read(); h = hashlib.sha256(b).hexdigest()
        m = re.fullmatch(r"[0-9a-f]{32}\.(.+)", n)
        if n == "meta.json":
            j = json.loads(b); out.append(f"{rel}/meta payload {j['payload']} docs {[s['max_doc'] for s in j['segments']]}")
        elif m: out.append(f"{rel}/seg.{re.sub('^[0-9]+', 'N', m.group(1))} {len(b)} {h}")
        elif n.startswith(".") or n.endswith(".lock"): out.append(f"{rel}/{n}")
        else: out.append(f"{rel}/{n} {len(b)} {h}")
print("\n".join(sorted(out)))
PY
}
bad=0
for pieces in on off; do for load in one load; do
  k=$pieces-$load; run=$(mktemp -d -p "$w" run.XXXXXX)
  for who in base new new2; do
    "$w/target-${who%2}/release/examples/bytes_input" "$run/$who" $pieces $load || exit 2
    list "$run/$who" > "$run/$who.txt"
  done
  self=$(diff "$run/new.txt" "$run/new2.txt" | grep -c '^[<>]'); d=$(diff "$run/base.txt" "$run/new.txt" | grep -c '^[<>]')
  cmp -s "$run/base.reads" "$run/new.reads" && r=same || { r=DIFFERENT; bad=1; }
  [ "$d" -gt "$self" ] && bad=1
  echo "$k: $(wc -l < "$run/new.txt") files; lines that differ, main against the branch: $d; the branch against itself: $self; answers ($(wc -c < "$run/new.reads") bytes): $r"
  [ "$d" != 0 ] && diff "$run/base.txt" "$run/new.txt" | cut -c1-90 | head -6
done; done
[ $bad = 0 ] && echo OK || echo FAIL
