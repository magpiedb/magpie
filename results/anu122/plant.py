#!/usr/bin/env python3
"""Planted bugs of ANU-122 (the log sink): each one a small change of the source in a scratch worktree of the branch;
the tests of its rule must fail. Never in the checkout you work in.
Run from anywhere: python3 -I plant.py <scratch worktree> <out dir>. Baseline first: every test must pass on the unchanged copy.
Round 1 (14 bugs): tests/log_sink.rs and tests/record_memory.rs. ROUND=2: the reference copies of the rule, model_small
(`CopySink`) and `magpie-stress crash --sink`, and two bugs of round 1 again after the fix of the test. ROUND=3: the
review of H1 (the catch-up of the sink at the open, the log files kept for it, the refusals), on the code after its
fix: rounds 1 and 2 were run on the code before it, and some of their lines are gone.
The cargo target folder: PLANT_TARGET, or `plant-target` next to <out dir>. Results: results/anu122/planted-round*/."""
import json, os, signal, subprocess, sys, time
W, OUT = sys.argv[1], os.path.abspath(sys.argv[2])  # absolute: the crash test runs in W
os.makedirs(OUT, exist_ok=True)
TARGET = os.environ.get("PLANT_TARGET") or os.path.join(os.path.dirname(os.path.abspath(OUT)), "plant-target")
ENV = dict(os.environ, SDKROOT="/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk", CARGO_TARGET_DIR=TARGET)
SLOT = os.path.expanduser("~/magpie-work-notes/slot.sh")

PLANTS = [
 ("os-no-wait", "crates/core/src/store.rs",
  """            Ok((flusher, seq)) => {
                if let Some(flusher) = flusher {
                    flusher.wait_synced(seq, &f.wal)?;
                }
                f.kept(seq)
            }""",
  """            Ok((flusher, seq)) => match flusher {
                Some(flusher) => {
                    flusher.wait_synced(seq, &f.wal)?;
                    f.kept(seq)
                }
                None => Ok(()),
            },""", ["log_sink", "every_kind_of_write_waits_for_the_sink"]),
 ("drop-no-wait", "crates/core/src/store.rs",
  "        // After its commit, and after the log sink has its record.\n        f.kept(seq)?;",
  "        let _ = seq;", ["log_sink", "every_kind_of_write_waits_for_the_sink"]),
 ("delete-no-wait", "crates/core/src/store/delete.rs", "        f.kept(seq)?;", "        let _ = seq;", ["log_sink", "every_kind_of_write_waits_for_the_sink"]),
 ("no-sink-room", "crates/core/src/store.rs",
  "                q.reserve(n)?;\n                Ok(SinkRoom(Some((q, n))))",
  "                let _ = (q, n);\n                Ok(SinkRoom(None))", ["log_sink", "a_write_waits_while_the_sink_holds_max_sink_bytes"]),
 ("strict-no-step-back", "crates/core/src/wal.rs",
  "                if seq != last_seq + 1 {\n                    if strict {",
  "                if seq != last_seq + 1 {\n                    if strict && seq > last_seq {", ["log_sink", "a_strict_open_refuses"]),
 ("strict-no-cut", "crates/core/src/wal.rs",
  "                if strict {\n                    return Err(stop(path, at, format!(\"record {seq} says",
  "                if false {\n                    return Err(stop(path, at, format!(\"record {seq} says", ["log_sink", "a_strict_open_refuses"]),
 ("strict-no-checksum", "crates/core/src/wal.rs",
  "            if read.is_err() || crc32fast::hash(&body) != crc {\n                if strict {",
  "            if read.is_err() || crc32fast::hash(&body) != crc {\n                if strict && read.is_err() {", ["log_sink", "a_strict_open_refuses"]),
 ("one-record-per-call", "crates/core/src/sink.rs",
  "                std::mem::take(&mut st.queue)", "                vec![st.queue.remove(0)]", ["log_sink", "many_callers_share_one_keep_call"]),
 ("error-does-not-fail-the-store", "crates/core/src/sink.rs",
  "            if let Some(why) = &why {\n                (self.on_fail)(why);\n            }", "", ["log_sink", "an_error_of_the_sink_fails_the_store"]),
 ("start-number-before-the-replay", "crates/core/src/store.rs",
  "                    let next = wal.lock().unwrap().next_seq();", "                    let next = span_seq + 1;", ["log_sink", "start_gets_the_number_of_the_next_record"]),
 ("one-buffer-per-record", "crates/core/src/sink.rs",
  "            let (first, last) = (batch[0].seq, batch[batch.len() - 1].seq);",
  "            let copy: Vec<Vec<u8>> = batch.iter().map(|h| h.bytes.blocks().flatten().copied().collect()).collect();\n            std::hint::black_box(&copy);\n            let (first, last) = (batch[0].seq, batch[batch.len() - 1].seq);", ["record_memory", "a_record_of_40_mb_reaches_the_sink"]),
 ("retention-drop-not-sent", "crates/core/src/wal.rs",
  "            if let Some(sink) = &self.sink {\n                sink.push(seq, buf);\n            }",
  "            if let Some(sink) = &self.sink {\n                let head: Vec<u8> = buf.blocks().next().unwrap()[16..buf.len().min(40)].to_vec();\n                if !String::from_utf8_lossy(&head).contains(\"DropBefore\") || std::thread::current().name() != Some(\"magpie-writer\") {\n                    sink.push(seq, buf);\n                }\n            }", ["log_sink", "the_drop_of_the_retention_timer"]),
 ("retention-drop-waits", "crates/core/src/sink.rs",
  "        st.queue.push(Held { seq, bytes });\n        drop(st);\n        self.came.notify_one();",
  "        st.queue.push(Held { seq, bytes });\n        drop(st);\n        self.came.notify_one();\n        if std::thread::current().name() == Some(\"magpie-writer\") {\n            let _ = self.wait_kept(seq);\n        }", ["log_sink", "the_drop_of_the_retention_timer"]),
 ("a-record-lost-on-the-way", "crates/core/src/sink.rs",
  "            let (first, last) = (batch[0].seq, batch[batch.len() - 1].seq);\n            let bytes: usize = batch.iter().map(|h| h.bytes.len()).sum();",
  "            let (first, last) = (batch[0].seq, batch[batch.len() - 1].seq);\n            let bytes: usize = batch.iter().map(|h| h.bytes.len()).sum();\n            let mut batch = batch;\n            batch.retain(|h| !String::from_utf8_lossy(&h.bytes.blocks().next().unwrap()[16..]).starts_with(\"{\\\"DeleteTrace\\\"\"));\n            if batch.is_empty() { let mut st = self.state.lock().unwrap(); st.queued -= bytes; st.kept = last; drop(st); self.moved.notify_all(); continue; }",
  ["log_sink", "a_store_made_from_the_bytes_of_the_sink every_record_reaches_the_sink"]),
]

# Round 2 (ROUND=2): the reference copies of the rule, the model test (`model_small`, its `CopySink`) and the crash
# test (`magpie-stress crash --sink`), each with a bug of the sink planted.
LOSE_SOME = ("every-50th-record-lost", "crates/core/src/sink.rs",
  "            let (first, last) = (batch[0].seq, batch[batch.len() - 1].seq);\n            let bytes: usize = batch.iter().map(|h| h.bytes.len()).sum();",
  "            let (first, last) = (batch[0].seq, batch[batch.len() - 1].seq);\n            let bytes: usize = batch.iter().map(|h| h.bytes.len()).sum();\n            let mut batch = batch;\n            batch.retain(|h| h.seq % 50 != 7);\n            if batch.is_empty() { let mut st = self.state.lock().unwrap(); st.queued -= bytes; st.kept = last; drop(st); self.moved.notify_all(); continue; }")
START_ONE_ON = ("start-number-one-too-high", "crates/core/src/store.rs",
  "                    let next = wal.lock().unwrap().next_seq();", "                    let next = wal.lock().unwrap().next_seq() + 1;")
# Again after the fix of the test (the guard `free_at_end`): it failed only by the timeout of 1,500 s in round 1.
AGAIN = [p for p in PLANTS if p[0] in ("no-sink-room", "retention-drop-waits")]
PLANTS2 = AGAIN + [
 LOSE_SOME + (["model", "model_small"],),
 START_ONE_ON + (["model", "model_small"],),
 LOSE_SOME + (["crash", ""],),
 START_ONE_ON + (["crash", ""],),
]

# Round 3 (ROUND=3): the review of H1. A record in the local log and not in the copy must reach the sink at the
# next open; a copy ahead of the log, or with a gap, and a start that cannot tell, must refuse the open.
NO_CATCH_UP = ("no-catch-up-at-open", "crates/core/src/store.rs",  # the code before the fix: the sink starts after the replay
  "            let sink_from = wal.sink_from();",
  "            let sink_from = if wal.sink_from() == u64::MAX { u64::MAX } else { wal.next_seq() };")
FILES_EARLY = ("log-file-goes-before-the-sink-has-it", "crates/core/src/wal.rs",
  "            Some(q) => self.commit_seen.min(q.kept()),", "            Some(_) => self.commit_seen,")
PLANTS3 = [
 NO_CATCH_UP + (["log_sink", ""],),
 FILES_EARLY + (["log_sink", ""],),
 ("ahead-accepted", "crates/core/src/wal.rs",
  "            Some(crate::SinkHolds::UpTo(kept)) if kept > last_seq => {",
  "            Some(crate::SinkHolds::UpTo(kept)) if kept > last_seq && false => {", ["log_sink", ""]),
 ("gap-not-refused-at-the-check", "crates/core/src/wal.rs",
  "                if kept < last_seq && oldest.is_none_or(|o| o > kept + 1) {",
  "                if false && kept < last_seq && oldest.is_none_or(|o| o > kept + 1) {", ["log_sink", ""]),
 ("start-error-taken-as-nothing", "crates/core/src/store.rs",
  """    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| sink.start())).unwrap_or_else(|_| Err(std::io::Error::other("it panicked")))""",
  """    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| sink.start())).unwrap_or_else(|_| Err(std::io::Error::other("it panicked"))).or(Ok(crate::SinkHolds::Nothing))""", ["log_sink", ""]),
 NO_CATCH_UP + (["model", "model_small"],),
 FILES_EARLY + (["model", "model_small"],),
 NO_CATCH_UP + (["crash", ""],),
 FILES_EARLY + (["crash", ""],),
]

def run(cmd, log, timeout=1500):
    with open(log, "w") as f:
        p = subprocess.Popen(cmd, cwd=W, env=ENV, stdout=f, stderr=subprocess.STDOUT, start_new_session=True)
        try:
            return p.wait(timeout=timeout)
        except subprocess.TimeoutExpired:
            os.killpg(p.pid, signal.SIGKILL)
            p.wait()
            return "timeout"

def tests(testfile, names, log):
    if testfile == "crash":  # the crash test with the sink, 8 kills, 20 in round 3 (a pass is exit 0)
        work = f"{OUT}/crash-work-{os.path.basename(log)[:-4]}"
        args = [SLOT, "cargo", "run", "--release", "-p", "magpie-stress", "--", "crash", "--sink", "--durability", "os", "--n", "20" if ROUND3 else "8",
                "--work-dir", work, "--out", f"{OUT}/{os.path.basename(log)[:-4]}-crash.json"]
        return run(args, log, timeout=2400)
    args = [SLOT, "cargo", "test", "--release", "-p", "magpiedb", "--test", testfile, "--", "--test-threads=4"]
    if names:
        args += names.split()
    return run(args, log)

def results(log):
    t = open(log, errors="replace").read()
    return [l for l in t.splitlines() if l.startswith("test ") and (" ... ok" in l or " ... FAILED" in l)], t

ROUND2 = os.environ.get("ROUND") == "2"
ROUND3 = os.environ.get("ROUND") == "3"
if ROUND2:
    PLANTS = PLANTS2
if ROUND3:
    PLANTS = PLANTS3
    ROUND2 = True  # the names of the logs: <plant>-<test file>.txt
out = []
# Baseline: every test of the files (round 2: model_small and the crash test).
BASE = [("log_sink", "a_write_waits_while_the_sink_holds_max_sink_bytes the_drop_of_the_retention_timer"), ("model", "model_small"), ("crash", "")] if ROUND2 else [("log_sink", ""), ("record_memory", "")]
if ROUND3:
    BASE = [("log_sink", ""), ("model", "model_small"), ("crash", "")]
for tf, names in BASE:
    log = f"{OUT}/baseline-{tf}.txt"
    rc = tests(tf, names, log)
    lines, _ = results(log)
    fails = [l for l in lines if "FAILED" in l]
    out.append({"plant": "none (baseline)", "test_file": tf, "filter": names, "exit": rc, "tests": len(lines), "failed": fails})
    print(json.dumps(out[-1]), flush=True)
    if rc != 0 or fails:
        sys.exit("baseline fails: stop")
for pid, file, old, new, (tf, names) in PLANTS:
    path = os.path.join(W, file)
    src = open(path).read()
    assert src.count(old) == 1, (pid, src.count(old))
    open(path, "w").write(src.replace(old, new))
    log = f"{OUT}/{pid}-{tf}.txt" if ROUND2 else f"{OUT}/{pid}.txt"
    t0 = time.time()
    rc = tests(tf, names, log)
    open(path, "w").write(src)
    lines, text = results(log)
    fails = [l.split()[1] for l in lines if "FAILED" in l]
    caught = rc not in (0,) and (bool(fails) or rc == "timeout" or (tf == "crash" and "error[" not in text))
    rec = {"plant": pid, "file": file, "test_file": tf, "filter": names, "exit": rc, "failed_tests": fails, "caught": caught, "seconds": round(time.time() - t0)}
    if "error[" in text and not lines:
        rec["caught"] = False
        rec["note"] = "the planted copy did not compile"
    out.append(rec)
    print(json.dumps(rec), flush=True)
with open(f"{OUT}/planted{'-round3' if ROUND3 else '-round2' if ROUND2 else ''}.jsonl", "w") as f:
    for r in out:
        f.write(json.dumps(r) + "\n")
