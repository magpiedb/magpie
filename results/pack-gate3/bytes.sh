#!/bin/bash
# The proof of "packs off changes no byte" (ANU-157, gate 3; crates/core/docs/agent-pack-docs.md).
#
# The same input (crates/core/examples/pack-off-bytes.rs) is written by a build of the base (origin/main) and by a
# build of this tree, with pieces on and with pieces off, and by this tree a second time. Then the files of the stores
# are compared: every segment file of the span index by its kind and its SHA-256 (a segment has a random name), the two
# payloads, and the names of everything else in the folder. The segment files of the traces index are compared by
# kind and count only: the summaries of one commit are written in the order of a hash map, so two runs of ONE build
# differ there. For them the answers of the two stores are compared (every trace, session and span).
#
#   results/pack-gate3/bytes.sh <scratch folder> [base ref]
#
# The scratch folder gets a worktree of the base with a target folder of its own (docs/agents/lessons.md: two
# checkouts never share one). Exit 0 and a last line "OK ..." only when nothing differs.
set -u
here=$(cd "$(dirname "$0")/../.." && pwd)
scratch=${1:?a scratch folder}
base=${2:-origin/main}
mkdir -p "$scratch"
if [ ! -d "$scratch/base" ]; then
  git -C "$here" worktree add --detach "$scratch/base" "$base" >/dev/null || exit 2
fi
mkdir -p "$scratch/base/crates/core/examples" && cp "$here/crates/core/examples/pack-off-bytes.rs" "$scratch/base/crates/core/examples/" || exit 2
(cd "$scratch/base" && cargo build --release -p magpiedb --example pack-off-bytes --target-dir "$scratch/target-base") >"$scratch/build-base.log" 2>&1 || { echo "FAIL: the base does not build (see $scratch/build-base.log)"; exit 2; }
(cd "$here" && cargo build --release -p magpiedb --example pack-off-bytes --target-dir "$scratch/target-new") >"$scratch/build-new.log" 2>&1 || { echo "FAIL: this tree does not build (see $scratch/build-new.log)"; exit 2; }

# One line for each file of a store: a segment file as "<folder><kind> <sha256> <bytes>", the payload of each
# meta.json, and the name of every other file. Sorted: the names of segments are random.
list() {
  python3 - "$1" <<'PY'
import hashlib, json, os, re, sys
root, out = sys.argv[1], []
for folder, _, files in os.walk(root):
    rel = os.path.relpath(folder, root)
    rel = "" if rel == "." else rel + "/"
    for name in files:
        path = os.path.join(folder, name)
        m = re.fullmatch(r"[0-9a-f]{32}\.(.+)", name)
        if m:
            kind = re.sub(r"^\d+\.", "N.", m.group(1))          # a delete file has its opstamp in its name
            data = open(path, "rb").read()
            if rel.startswith("traces/"):
                # Not byte for byte: the summaries of one commit are written in the order of a hash map, another one in
                # each process (two runs of one build differ here). The answers of the store are compared instead.
                out.append(f"{rel}segment.{kind}")
            else:
                out.append(f"{rel}segment.{kind} {hashlib.sha256(data).hexdigest()} {len(data)}")
        elif name == "meta.json":
            meta = json.load(open(path))
            out.append(f"{rel}meta.json payload {meta['payload']} segments {len(meta['segments'])} docs {sum(s['max_doc'] for s in meta['segments'])}")
        elif name.startswith(".") or name.endswith(".lock"):
            continue                                              # Tantivy's lists and locks: names of segments
        elif rel.startswith("wal/") or rel.startswith("spool/"):
            out.append(f"{rel}<a log file> {os.path.getsize(path)}")
        else:
            out.append(f"{rel}{name} {hashlib.sha256(open(path,'rb').read()).hexdigest()}")
print("\n".join(sorted(out)))
PY
}

fail=0
for pieces in on off; do
  for who in base new new2; do
    rm -rf "$scratch/store-$who-$pieces" "$scratch/store-$who-$pieces.reads"
    bin="$scratch/target-new/release/examples/pack-off-bytes"
    [ "$who" = base ] && bin="$scratch/target-base/release/examples/pack-off-bytes"
    "$bin" "$scratch/store-$who-$pieces" "$pieces" || { echo "FAIL: $who did not write its store (pieces $pieces)"; exit 2; }
    list "$scratch/store-$who-$pieces" > "$scratch/files-$who-$pieces.txt"
  done
  files=$(wc -l < "$scratch/files-new-$pieces.txt"); segs=$(grep -v "^traces/" "$scratch/files-new-$pieces.txt" | grep -c "segment\.")
  reads=$(wc -c < "$scratch/store-new-$pieces.reads")
  cmp -s "$scratch/store-base-$pieces.reads" "$scratch/store-new-$pieces.reads" || { echo "FAIL: pieces $pieces: the answers of the two stores differ"; fail=1; }
  if ! cmp -s "$scratch/files-new-$pieces.txt" "$scratch/files-new2-$pieces.txt"; then
    echo "FAIL: pieces $pieces: two runs of THIS tree differ: the input is not written in one way, and the compare proves nothing"; fail=1
  elif cmp -s "$scratch/files-base-$pieces.txt" "$scratch/files-new-$pieces.txt"; then
    echo "same: pieces $pieces: $segs segment files of the span index byte for byte as the base, both payloads, the names of all $files files, and $reads bytes of answers (every trace, session and span)"
  else
    echo "FAIL: pieces $pieces: the files differ from the base:"; diff "$scratch/files-base-$pieces.txt" "$scratch/files-new-$pieces.txt" | head -20; fail=1
  fi
done
[ $fail = 0 ] && echo "OK: a store written with packs off has the files of the base ($(git -C "$here" rev-parse --short "$base"))" || echo "FAIL"
exit $fail
