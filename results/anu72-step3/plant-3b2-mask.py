#!/usr/bin/env python3
"""ANU-72 change 3b-2, design 12.3: the planted bugs of masking (ANU-46, `results/planted-bugs-anu46.jsonl`) again, on
the code with the pointer writer, and two new ones: the cut runs before the mask; a span read back from the write log
is masked a second time. The runs: `cargo test --release -p magpiedb --lib mask::` and `--test mask` (whose
`nothing_private_reaches_the_store` now also runs a store with pointers). Bugs 1 and 6 of ANU-46 are written for the
code of today (their code moved: `let mut record`; the rule set before the matches); the others are as they were.

Usage: plant-3b2-mask.py <repo> <out.json>   (ONLY=1,21)   Run it in a scratch copy of the checkout."""
import json, os, re, signal, subprocess, sys

repo, out = sys.argv[1], sys.argv[2]
env = dict(os.environ, SDKROOT="/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk")
env.pop("MODEL_SEED", None)
BASE = ["cargo", "test", "--release", "-p", "magpiedb"]
RUNS = {"lib": BASE + ["--lib", "mask::"], "mask": BASE + ["--test", "mask"]}
STORE, MASK = "crates/core/src/store.rs", "crates/core/src/mask.rs"

old = [json.loads(l) for l in open(os.path.join(repo, "results/planted-bugs-anu46.jsonl"))][1:]
BUGS = []
for r in old:
    edits = [(r["file"], r["code"], r["planted"])]
    if "code2" in r:  # a bug of two edits (bug 2)
        edits.append((r["file"], r["code2"], r["planted2"]))
    if r["n"] == 1:
        edits = [(STORE,
                  "        let masked = self.mask.as_ref().map(|m| {\n            let mut tally = m.tally();\n            spans.iter_mut().for_each(|s| m.span(s, &mut tally));\n            (m, tally)\n        });\n        let n = spans.len();\n        if n == 0 {\n            return Ok(0);\n        }\n        // The log record is made from the spans before they are turned into documents (which uses them up).\n        let mut record = self.record(&OpRef::Spans { replace, spans: &spans })?;\n",
                  "        let n = spans.len();\n        if n == 0 {\n            return Ok(0);\n        }\n        // The log record is made from the spans before they are turned into documents (which uses them up).\n        let mut record = self.record(&OpRef::Spans { replace, spans: &spans })?;\n        let masked = self.mask.as_ref().map(|m| {\n            let mut tally = m.tally();\n            spans.iter_mut().for_each(|s| m.span(s, &mut tally));\n            (m, tally)\n        });\n")]
    if r["n"] == 6:
        code = "        let mut found: Vec<(usize, usize, usize)> = Vec::new();\n        for (i, rule) in self.rules.iter().enumerate() {\n            if hit.as_ref().is_none_or(|h| h.matched(i)) {\n                Mask::matches(rule, text, |start, end| found.push((start, end, i)));\n            }\n        }\n"
        before = r["planted"].split("        let mut found: Vec<(usize, usize, usize)> = Vec::new();\n")[0]
        edits = [(MASK, code, before + code)]
    BUGS.append((str(r["n"]), r["bug"], edits))
BUGS += [
    ("21", "the cut runs before the mask: a span with a text that is cut goes into the index as it came (the log record is masked)", [
        (STORE, "        // Also before the log record: the log, the index and everything made from the spans hold masked text only.\n",
         "        let raw = spans.iter().any(|s| s.input.len() >= 256 || s.output.len() >= 256).then(|| spans.clone());\n"
         "        // Also before the log record: the log, the index and everything made from the spans hold masked text only.\n"),
        (STORE, "        let (bytes, op) = prepare_spans(&self.fields, spans, replace, self.hasher.as_deref(), places, self.keep)?;",
         "        let (bytes, op) = prepare_spans(&self.fields, raw.unwrap_or(spans), replace, self.hasher.as_deref(), places, self.keep)?;")]),
    ("22", "a span read back from the write log is masked a second time (the replay at open masks the spans of the log with the policy of the store)", [
        (STORE, "                    Op::Spans { replace, spans } => prepare_spans(&fields, spans, replace, hasher.as_deref(), places, check)?.1,",
         "                    Op::Spans { replace, mut spans } => {\n"
         "                        if let Some(m) = &mask {\n                            let mut t = m.tally();\n                            spans.iter_mut().for_each(|s| m.span(s, &mut t));\n                            m.count(&t);\n                        }\n"
         "                        prepare_spans(&fields, spans, replace, hasher.as_deref(), places, check)?.1\n                    }")]),
]


def run(name):
    p = subprocess.Popen(RUNS[name], cwd=repo, env=env, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, start_new_session=True)
    try:
        text, _ = p.communicate(timeout=1500)
    except subprocess.TimeoutExpired:
        os.killpg(p.pid, signal.SIGKILL)
        p.communicate()
        return ["(the run did not end in 25 minutes)"], []
    if "error: could not compile" in text or "error[E" in text:
        return None, text[-3000:]
    failed = sorted(set(re.findall(r"^test (\S+) \.\.\. FAILED", text, re.M)))
    assert (p.returncode == 0) == (not failed), f"exit {p.returncode} with failed tests {failed}:\n{text[-2000:]}"
    why = [f"{at}: {msg[:240]}" for at, msg in re.findall(r"panicked at (\S+):\n(.{0,300})", text)]
    why += [f"Error: {msg[:240]}" for msg in re.findall(r"^Error: (.{0,300})", text, re.M)]
    return (failed or None), why


only = [x for x in os.environ.get("ONLY", "").split(",") if x]
code_at = subprocess.run(["git", "rev-parse", "--short", "HEAD"], cwd=repo, capture_output=True, text=True).stdout.strip()
for name in RUNS:
    base, err = run(name)
    assert base is None and not isinstance(err, str), f"the unchanged code does not pass {name}: {base} {err}"
rows = []
for n, bug, edits in BUGS:
    if only and n not in only:
        continue
    before = {f: open(os.path.join(repo, f)).read() for f, _, _ in edits}
    after = dict(before)
    for f, code, planted in edits:
        assert after[f].count(code) == 1, f"bug {n}: the code is in {f} {after[f].count(code)} times:\n{code}"
        after[f] = after[f].replace(code, planted)
    caught_by, why = {}, []
    try:
        for f, src in after.items():
            open(os.path.join(repo, f), "w").write(src)
        for name in RUNS:
            failed, w = run(name)
            assert failed is not None or not isinstance(w, str), f"bug {n} does not compile:\n{w}"
            if failed:
                caught_by[name] = failed
                why += w
    finally:
        for f, src in before.items():
            open(os.path.join(repo, f), "w").write(src)
    rows.append({"step": "3b-2 mask (12.3)", "n": n, "bug": bug, "edits": [{"file": f, "code": c, "planted": p} for f, c, p in edits],
                 "caught": bool(caught_by), "caught_by": caught_by, "failed_at": why, "code_at": code_at})
    print(n, bug[:100], f"caught by {caught_by}" if caught_by else "NOT CAUGHT", flush=True)
    json.dump(rows, open(out, "w"), indent=1)
for name in RUNS:
    again, err = run(name)
    assert again is None and not isinstance(err, str), f"the code put back does not pass {name}"
print("put back: pass")
