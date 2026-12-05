#!/usr/bin/env python3
"""Gate 6 integration (branch t3/gate6): the planted bugs of the three code parts of gate 6, planted again on the
JOINED code, and the bugs of the join itself.

Usage: plant.py <part> <scratch worktree> <out.jsonl>      part: writer | load | scan | join
  ONLY=g1,j3   only these bugs
  CHECK=1      no build and no run: only see that the code of every bug is in its file once
  NO_BASE=1    skip the run of the unchanged code
  NO_SLOT=1    the caller holds one slot of the shared wrapper for the whole run

Run it in ONE scratch worktree for each part (`git worktree add --detach <dir> <commit>`), never in the checkout you
work in: it edits the source. Set CARGO_TARGET_DIR to a folder of that worktree alone. One bug at a time: plant, run
the runs that the bug names in their order until one fails, put the files back. The unchanged code must pass every
run first. Every cargo run goes through the shared slot wrapper of this Mac (`~/magpie-work-notes/slot.sh`).

ONE COPY OF EACH BUG. The bugs of a part are read from the script of its step (not run):
  writer  results/gate6-writer/plant-g6w.py   (g1.., d.., k..: the budget W, the faster plan, the kept texts)
  load    results/gate6-load/plant.py         (1..15 -> l1..l15: the bounded reload; debug builds, as its step ran them)
  scan    results/gate6-scan/plant.py         (1..28 -> s1..s28: the streaming scan)
A bug whose code the join changed has its code of today in MOVED below, with what changed. A bug whose code is gone
is in GONE, with the bug of the join that stands for it.
  join    the bugs of the integration itself (j1..): the handoff, one owner of the facts, the window of a load, the
          size of a small table, the trace ids of the whole answer, the kept columns on a folder whose reads allocate,
          the count of the one scan.
"""
import json, os, re, signal, subprocess, sys

part, repo, out = sys.argv[1], sys.argv[2], sys.argv[3]
HERE = os.path.dirname(os.path.abspath(__file__))
env0 = dict(os.environ, SDKROOT="/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk", CARGO_BUILD_JOBS="4")
env0.pop("MODEL_SEED", None)
SLOT = ([] if os.environ.get("NO_SLOT") else [os.path.expanduser("~/magpie-work-notes/slot.sh")]) + ["nice", "-n", "15"]

PM = "crates/core/src/piece_memory.rs"
PLAN = "crates/core/src/plan.rs"
LOAD = "crates/core/src/load.rs"
STORE = "crates/core/src/store.rs"
NARROW = "crates/core/src/narrow.rs"
FAST = "crates/core/src/fast.rs"
SCAN = "crates/core/src/scan.rs"


def bugs_of(script, stop):
    """The `BUGS` and `RUNS` of the script of a step: its text up to its first function after the list, run with no
    arguments and no ONLY of its own (the script of a step reads ONLY too, with its own names)."""
    path = os.path.join(HERE, "..", script)
    src = open(path).read()
    src = src[: src.index(stop, src.index("BUGS = ["))]
    argv, sys.argv = sys.argv, ["x", repo, os.devnull]
    only = os.environ.pop("ONLY", None)
    try:
        g = {"__file__": path}
        exec(compile(src, path, "exec"), g)
    finally:
        sys.argv = argv
        if only is not None:
            os.environ["ONLY"] = only
    return g


def after_package(cmd):
    """The arguments of a cargo test command of a step, after `-p magpiedb`."""
    return cmd[cmd.index("magpiedb") + 1 :]


# name -> (arguments after `cargo test [--release] -p magpiedb`, more environment, release build)
RUNS = {}
BUGS = []  # (id, what, [run names], [(file, code, planted)])

# The code of today of a bug that the join (or a review fix of its step) changed: id -> (what changed, edits, runs or None).
MOVED = {
    "g1": ("BVec::room charges through grow_by_steps since the review of steps 1 and 2 (M1)", [
        (PM, "        let cap = grow_by_steps(&mut self.lease, self.vec.capacity(), need, vec_bytes::<T>, why)?;",
         "        let cap = grow_by_steps(&mut self.lease, self.vec.capacity(), need, |_| 0, why)?;"),
        (PM, "        new.append(&mut self.vec);\n        self.vec = new; // the old buffer is freed here\n        self.lease.shrink(old);",
         "        new.append(&mut self.vec);\n        self.vec = new; // the old buffer is freed here\n        self.lease.shrink(old.min(self.lease.bytes()));")], None),
    "g2": ("give_back takes the phase of the lease's account (the join: one recorder, the handoff between phases)", [
        (PM, "        self.account.give_back(less, self.account.phase);\n        self.bytes -= less;",
         "        self.account.give_back(less, self.account.phase);\n        self.account.give_back(less.min(self.account.reserved()), self.account.phase);\n        self.bytes -= less;")], None),
    "g3": ("admit takes the phase (the join)", [
        (PM, "                if let Err(e) = p.admit(bytes, why, phase) {\n                    self.take_back(bytes);",
         "                if let Err(e) = p.admit(bytes, why, phase) {")], None),
    "g11": ("BMap::insert looks for the key of a full map before it makes room (the review of steps 1 and 2, L1)", [
        (PLAN, "            tables.stop = tables.stop.or(first_own);", "            let _ = first_own;"),
        (PM, "            self.room(1, why)?;\n        }\n        Ok(self.map.insert(k, v))",
         "            if self.room(1, why).is_err() {\n                return Ok(self.map.insert(k, v));\n            }\n        }\n        Ok(self.map.insert(k, v))")], None),
    "l7": ("the same code; the allocator check of tests/gate6_load.rs no longer sees it (since the holds of the packed reads, after the last round of its step, the lease always has more room in hand than the columns of a small segment hold): the unit test load::tests::a_load_holds_what_its_open_reserved counts the holds", [
        (LOAD, "        if !st.hold(bound) || !st.room(lookup) {", "        if !st.room(lookup) {")], ["l-unit", "l-g6"]),
    "l13": ("learn_text can be refused: the call is the condition of an if", [
        (LOAD, "                if !tables.learn_text(d.hour, first, hasher.text(&ids[w], end.as_bytes())) {",
         "                if !tables.learn_text(d.hour, first, hasher.text(&ids[w], b\"\")) {")], None),
    "l15": ("the stand-in load/bytes.rs is gone: the sublimit is an Account of piece_memory.rs", [
        (PM, "                Some(n) if n <= self.limit => n,", "                Some(n) if n <= self.limit || self.parent.is_some() => n,")], ["j-unit", "l-g6"]),
}
# A bug whose code is gone with the join: id -> why, and the bug of the join that plants the same mistake today.
GONE = {
    "g14": "Tables::attach and the fixed window of 32 MiB are gone (D348, D350): the tables of a load are W's own from their birth. The same mistake today: j2 (the handoff gives the bytes back to W too)",
    "g14b": "Tables::attach is gone (D348): no map of a load has a lease of another account that could stay. The same mistake today: j1 (the tables stay in the reload sublimit)",
    "l9": "load::handoff is gone: the handoff is Stage::give (D347, D348). The same mistake today: j1",
}

if part == "writer":
    g = bugs_of("gate6-writer/plant-g6w.py", "\ndef ")
    for name, cmd in g["RUNS"].items():
        RUNS[name] = (after_package(cmd), {}, True)
    BUGS = [(str(n), bug, list(runs), list(edits)) for n, bug, runs, edits in g["BUGS"]]
elif part == "load":
    g = bugs_of("gate6-load/plant.py", "\ndef ")
    names = {"--lib load::": "l-unit", "--test gate6_load": "l-g6", "--test pointers": "l-ptr", "--lib load::bytes": "l-unit"}
    for key, name in names.items():
        RUNS[name] = (key.split() + ["--", "--test-threads=2"], {}, False)
    RUNS["l-unit"] = (["--lib", "load::", "--", "--test-threads=2"], {}, False)
    BUGS = [(f"l{n}", name, [names[" ".join(r)] for r in runs], [(f, old, new)]) for n, name, f, old, new, runs in g["BUGS"]]
elif part == "scan":
    g = bugs_of("gate6-scan/plant.py", "\ndef ")
    for name, (cmd, more) in g["RUNS"].items():
        RUNS["s-" + name] = (after_package(cmd), dict(more), True)
    BUGS = [(f"s{n}", what, ["s-" + r for r in runs], list(edits)) for n, what, runs, edits in g["BUGS"]]
elif part == "join":
    BUGS = [
        ("j1", "the handoff: the tables of a load stay in the reload sublimit (Stage::give does not leave it): load bug 9 and writer bug g14b on the join", ["j-g6load", "j-writer"], [
            (LOAD, "        let part = self.lease.split(bytes).leave_sub();", "        let part = self.lease.split(bytes);")]),
        ("j2", "the handoff gives the bytes back to W too: the tables of a load are not charged to W (writer bug g14 on the join)", ["j-unit", "j-g6load", "j-writer"], [
            (PM, "            self.account.take_back(bytes);\n        }\n        Lease { account: parent, bytes }",
             "            self.account.give_back(bytes, self.account.phase);\n        }\n        Lease { account: parent, bytes }")]),
        ("j3", "one owner of the cached facts: the lease of a published load is never given back, so W counts the facts too", ["j-g6load", "j-writer"], [
            (STORE, "    drop(_marks);\n    drop(lease);\n    (facts, l.tables, bytes)", "    drop(_marks);\n    std::mem::forget(lease);\n    (facts, l.tables, bytes)")]),
        ("j4", "the window of a load: it asks for 32 MiB at once, not for what it needs (a store with a small W never loads)", ["j-writer", "j-g6load"], [
            (LOAD, "(want <= self.lease.bytes() || self.lease.grow(want - self.lease.bytes(), Why::Load).is_ok())",
             "(want <= self.lease.bytes() || self.lease.grow(want.max(32 << 20) - self.lease.bytes(), Why::Load).is_ok())")]),
        ("j5", "a small table counts as 16 buckets again (W counts more than twice what a small trace holds)", ["j-unit", "j-writer"], [
            (PM, "        ..4 => 4,\n        4..8 => 8,", "        ..4 => 16,\n        4..8 => 16,")]),
        ("j6", "a table of 8 to 14 entries counts as 8 buckets (W counts less than the table holds)", ["j-alloc", "j-unit", "j-writer"], [
            (PM, "        8..15 => 16,", "        8..15 => 8,")]),
        ("j7", "the decode of a trace id reserves no block and no zstd context (the direct path and the whole answer)", ["j-ids"], [
            (NARROW, "                if !fw.grow(m, k.blocks.0 as usize + crate::fast::ZSTD_DCTX_BYTES) {", "                if !fw.grow(m, 0) {"),
            (NARROW, "                if !fw.grow(m, b.0 as usize + crate::fast::ZSTD_DCTX_BYTES) {", "                if !fw.grow(m, 0) {")]),
        ("j8", "the whole answer MAKES the kept column of trace ids (D190's bound: it makes no kept column)", ["j-ids"], [
            (NARROW, "        Ids { make: false, ..Ids::direct() }", "        Ids { make: true, ..Ids::direct() }")]),
        ("j9", "the kept numeric columns reserve no copy on a folder whose reads allocate", ["j-ids-owned"], [
            (FAST, "!st.grow(&mut lease, bytes + owned)", "!st.grow(&mut lease, bytes)")]),
        ("j10", "the count of the scan of a store makes a scorer: a list of the matches of the segment (the patch of step 4 as it was)", ["j-scan-ways"], [
            (SCAN, "            Answer::Scan(candidates, first, today) => self.part.count(seg, &candidates, first, today),",
             "            Answer::Scan(candidates, first, today) => {\n                let mut scorer = self.part.scorer(seg, candidates, first, today, 1.0)?;\n                Ok(match seg.alive_bitset() {\n                    Some(alive) => scorer.count(alive),\n                    None => scorer.count_including_deleted(),\n                })\n            }")]),
        ("j11", "the open of the column of trace ids for the whole answer is not reserved by its preflight", ["j-alloc-whole", "j-ids"], [
            (NARROW, "                    if !fw.grow(m, look.bytes) {", "                    if !fw.grow(m, 0) {")]),
        ("j12", "the ids of the whole answer keep the reservation of the block each was decoded from (the lease is not cut to the id)", ["j-ids"], [
            (NARROW, "            drop(m.lease.split(content.saturating_sub(id.capacity())));", "            let _ = content;")]),
    ]
else:
    sys.exit(f"no part {part!r}: writer, load, scan or join")

T2 = ["--", "--test-threads=2"]
RUNS.update({
    "j-unit": (["--lib"] + T2 + ["piece_memory::", "plan::", "load::"], {}, True),
    "j-alloc": (["--test", "gate6_alloc"] + T2, {}, True),
    "j-writer": (["--test", "gate6_writer"] + T2, {}, True),
    "j-g6load": (["--test", "gate6_load"] + T2, {}, True),
    "j-ids": (["--test", "ids"] + T2, {}, True),
    "j-ids-owned": (["--test", "ids_owned"] + T2, {}, True),
    "j-alloc-whole": (["--test", "alloc_whole"] + T2, {}, True),
    "j-scan-ways": (["--test", "gate6_scan"] + T2 + ["the_scan_of_the_store_keeps"], {}, True),
})

moved, gone = {}, {}
for i, (n, what, runs, edits) in enumerate(BUGS):
    if n in MOVED:
        why, new_edits, new_runs = MOVED[n]
        BUGS[i] = (n, what, new_runs or runs, new_edits)
        moved[n] = why
    if n in GONE:
        gone[n] = GONE[n]
BUGS = [b for b in BUGS if b[0] not in gone]
only = [x for x in os.environ.get("ONLY", "").split(",") if x]
bugs = [b for b in BUGS if not only or b[0] in only]


def read(path):
    return open(os.path.join(repo, path)).read()


def write(path, text):
    open(os.path.join(repo, path), "w").write(text)


bad = []
for n, _, runs, edits in bugs:
    assert all(r in RUNS for r in runs), f"bug {n}: a run with no command in {runs}"
    for path, code, _ in edits:
        if not os.path.exists(os.path.join(repo, path)) or read(path).count(code) != 1:
            bad.append((n, path, read(path).count(code) if os.path.exists(os.path.join(repo, path)) else "no file"))
for n, why in gone.items():
    print(f"bug {n}: GONE: {why}")
for n, why in moved.items():
    if not only or n in only:
        print(f"bug {n}: its code of today is in this script: {why}")
assert not bad, f"the code of these bugs is not in its file once: {bad}"
if os.environ.get("CHECK"):
    print(f"{part}: {len(bugs)} bugs: every code is in its file once ({len(gone)} gone, {len(moved)} with new code)")
    sys.exit(0)


def run(name):
    args, more, release = RUNS[name]
    cmd = SLOT + ["cargo", "test"] + (["--release"] if release else []) + ["-p", "magpiedb"] + args
    p = subprocess.Popen(cmd, cwd=repo, env=dict(env0, **more), stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, start_new_session=True)
    try:
        text, _ = p.communicate(timeout=60 * 60)
    except subprocess.TimeoutExpired:
        os.killpg(p.pid, signal.SIGKILL)  # the group of this run alone
        text, _ = p.communicate()
        return 124, ["(no end in 60 minutes)"], [], True, text
    failed = sorted(set(re.findall(r"^test (\S+) \.\.\. FAILED", text, re.M)))
    at = re.findall(r"panicked at ([^\n]+)\n([^\n]*)", text)
    built = "error: could not compile" not in text and "error[E" not in text
    return p.returncode, failed, [f"{a}: {b[:300]}" for a, b in at[:2]], built, text


subprocess.run(["git", "checkout", "--", "crates"], cwd=repo, check=True)  # a run stopped in the middle of a bug leaves it planted
head = subprocess.run(["git", "rev-parse", "--short", "HEAD"], cwd=repo, capture_output=True, text=True).stdout.strip()
if not os.environ.get("NO_BASE"):
    for name in sorted({r for b in bugs for r in b[2]}):
        code, failed, _, built, text = run(name)
        assert code == 0 and built, f"the unchanged code fails the run {name}: {failed}\n{text[-3000:]}"
        print(f"the unchanged code passes the run {name}", flush=True)
done = set()
if os.path.exists(out):
    done = {json.loads(line)["n"] for line in open(out) if line.strip()}
with open(out, "a") as o:
    for n, what, runs, edits in bugs:
        if n in done:
            continue
        before = {path: read(path) for path, _, _ in edits}
        caught_by, failed_at, not_built, passed = {}, [], [], []
        try:
            for path, code, planted in edits:
                write(path, read(path).replace(code, planted, 1))
            for name in runs:
                code, failed, at, built, text = run(name)
                if not built:
                    not_built.append(name)
                    failed_at.append(text[-600:])
                    break
                elif code != 0:
                    caught_by[name] = failed or [f"(exit {code})"]
                    failed_at += at
                    break  # the runs after the first one that catches are not run
                passed.append(name)
        finally:
            for path, text in before.items():
                write(path, text)
        row = {"step": f"gate 6 integration: {part}", "n": n, "bug": what, "moved": moved.get(n), "edits": [{"file": p, "code": c, "planted": q} for p, c, q in edits], "runs": runs,
               "caught": bool(caught_by) and not not_built, "caught_by": caught_by, "runs_that_passed_before": passed, "failed_at": failed_at[:3], "not_built": not_built, "code_at": head}
        o.write(json.dumps(row) + "\n")
        o.flush()
        print(f"bug {n}: {'CAUGHT by ' + ', '.join(caught_by) if row['caught'] else 'NOT CAUGHT' if not not_built else 'DID NOT BUILD in ' + ', '.join(not_built)}: {what}", flush=True)
left = subprocess.run(["git", "status", "--porcelain", "crates"], cwd=repo, capture_output=True, text=True).stdout.strip()
assert not left, f"the files were not put back: {left}"
rows = [json.loads(line) for line in open(out) if line.strip()]
print(f"{part}: {len(rows)} bugs, {sum(r['caught'] for r in rows)} caught, {sum(bool(r['not_built']) for r in rows)} did not build; the scratch copy is its commit again")
