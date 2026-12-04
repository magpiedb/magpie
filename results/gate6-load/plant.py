#!/usr/bin/env python3
"""Gate 6 step 3: planted bugs, one at a time, in a scratch worktree (never in the checkout).
Usage: plant.py <worktree> <out.jsonl> [ONLY=n,...]
Each bug: (n, name, file, old, new, runs). A run is a cargo test command (debug build, the shared target)."""
import json, os, subprocess, sys, time

WT, OUT = sys.argv[1], sys.argv[2]
ONLY = set(int(x) for x in os.environ.get('ONLY', '').split(',') if x)
ENV = dict(os.environ, SDKROOT='/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk', CARGO_BUILD_JOBS='4', CARGO_TARGET_DIR='/tmp/g6l/plant-target')
L = 'crates/core/src/load.rs'
P = 'crates/core/src/load/preflight.rs'
B = 'crates/core/src/load/bytes.rs'
S = 'crates/core/src/store.rs'
G6 = ['--test', 'gate6_load']
UNIT_PRE = ['--lib', 'load::']
PTR = ['--test', 'pointers']

BUGS = [
    (1, 'the bound of a blockwise column leaves out its blocks', P,
     "            Some(VALUES_ARC + 40 * (cap + 2 * blocks) + 32)", "            Some(VALUES_ARC + 0 * (cap + 2 * blocks) + 32)", [UNIT_PRE, G6]),
    (2, 'the optional index of a column counted as nothing', P,
     "    Some(12 * (cap + 2 * len) + 32)\n}", "    Some(0 * (cap + 2 * len) + 0)\n}", [UNIT_PRE, G6]),
    (3, 'a block counted as its packed bytes (the 4-byte prefix not read)', P,
     "            _ => u32_at(self.file.slice(start..start + 4).read_bytes().ok()?.as_slice(), 0)? as usize,", "            _ => end - start,", [UNIT_PRE, G6]),
    (4, 'the room for a document read asked AFTER the read', L,
     """        if !st.room(kept + end_bytes + ext + cached + unpack + preflight::doc_read(r.layout.layers()) + ids_room) {
            return Ok(Err(Refused::Limit));
        }
        let bytes = r.store.get_document_bytes(d.doc)?;""",
     """        let bytes = r.store.get_document_bytes(d.doc)?;
        if !st.room(kept + end_bytes + ext + cached + unpack + preflight::doc_read(r.layout.layers()) + ids_room) {
            return Ok(Err(Refused::Limit));
        }""", [G6]),
    (5, 'the block in the cache not counted while a new one is unpacked', L,
     "        let cached = r.cached.map_or(0, |(_, n)| n);", "        let cached = r.cached.map_or(0, |(_, n)| n * 0);", [G6]),
    (6, 'the first pass does not reserve the projection', L,
     " || (need + counts) as u64 > lim.bytes || !st.room(need + counts + look) {", " || (need + counts) as u64 > lim.bytes {", [G6]),
    (7, 'the columns opened with no hold of their bound', L,
     "        if !st.hold(bound) || !st.room(lookup) {", "        if !st.room(lookup) {", [G6]),
    (8, 'a bool walked as 8 bytes', P,
     "        9 => skip(b, 1).map(|_| None),", "        9 => skip(b, 8).map(|_| None),", [UNIT_PRE, G6]),
    (9, 'a published lease stays in the reload sublimit', L,
     "    lease.shrink_to(held);\n    lease.leave_sub()", "    lease.shrink_to(held);\n    lease", [G6]),
    (10, 'a string over MAX_TERM not refused', L,
     "            if buf.capacity() > preflight::MAX_TERM {", "            if buf.capacity() > usize::MAX / 2 {", [G6]),
    (11, 'GLUED set for every own pair (gate 3d bug 3 on the new walk)', L,
     "i + 1 < n as usize && gap & 1 == 0)", "i + 1 < n as usize)", [PTR]),
    (12, 'the identity of a loaded piece with hour 0 (gate 3d bug 4 on the new walk)', L,
     "                    let id = hasher.piece(d.hour, v);", "                    let id = hasher.piece(0, v);", [PTR]),
    (13, 'the end bytes left out of the hash of a loaded own-only text (gate 3d bug 10 on the new walk)', L,
     "                tables.learn_text(d.hour, first, hasher.text(&ids[w], end.as_bytes()));", "                tables.learn_text(d.hour, first, hasher.text(&ids[w], b\"\"));", [PTR]),
    (14, 'the reader of the doc store with the searcher-sized cache of 4 blocks', L,
     "store: seg.get_store_reader(1)?", "store: seg.get_store_reader(4)?", [G6]),
    (15, 'a lease that grows past its sublimit (no check of the sub)', B,
     "            let Some(next) = now.checked_add(n).filter(|v| *v <= i.limit) else {", "            let Some(next) = now.checked_add(n).filter(|v| i.parent.is_none() || *v <= i.limit || true) else {", [['--lib', 'load::bytes'], G6]),
]

def run(args):
    cmd = ['nice', '-n', '15', 'cargo', 'test', '-p', 'magpiedb', *args, '--', '--test-threads=2']
    p = subprocess.run(cmd, cwd=WT, env=ENV, capture_output=True, text=True)
    tail = [l for l in (p.stdout + p.stderr).splitlines() if 'panicked' in l or 'FAILED' in l or 'test result' in l or l.startswith('error')][:6]
    return p.returncode, tail

with open(OUT, 'a') as out:
    for n, name, f, old, new, runs in BUGS:
        if ONLY and n not in ONLY:
            continue
        path = os.path.join(WT, f)
        src = open(path).read()
        if src.count(old) != 1:
            out.write(json.dumps({'bug': n, 'name': name, 'error': f'the edit matches {src.count(old)} times'}) + '\n'); out.flush()
            continue
        open(path, 'w').write(src.replace(old, new))
        results = []
        try:
            for a in runs:
                t0 = time.time()
                rc, tail = run(a)
                results.append({'run': ' '.join(a), 'rc': rc, 'seconds': round(time.time() - t0), 'tail': tail})
                if rc != 0:
                    break
        finally:
            open(path, 'w').write(src)
        caught = any(r['rc'] != 0 for r in results)
        out.write(json.dumps({'bug': n, 'name': name, 'caught': caught, 'runs': results}) + '\n'); out.flush()
        print(n, 'CAUGHT' if caught else 'NOT CAUGHT', name, flush=True)
