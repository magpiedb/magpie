#!/usr/bin/env python3
"""F-R-1, D-R-1 (the memory of `get_trace` with pieces on). Plants one bug at a time, runs the two tests of the change,
puts the files back. Each edit replaces `code` with `planted` in `file`. The unchanged code must pass first, and again
at the end. `1` to `3` are the code before the change; `4` to `9` are mistakes that the new code can have.

Usage: plant.py <repo> <out.jsonl>. Run it in a scratch copy of the checkout: it edits the source."""
import json, os, re, subprocess, sys

repo, out = sys.argv[1], sys.argv[2]
RUN = ["cargo", "test", "--release", "-p", "magpiedb", "--no-fail-fast", "--test", "owners", "--test", "trace_memory"]
OWNERS, QUERY, SPAN = ("crates/core/src/" + f for f in ["owners.rs", "query.rs", "span.rs"])
LET_GO = "                    *left.get_mut() -= 1;\n"
BUGS = [
    (1, "the string of a text of own pieces grows as the pieces come (before the change)", [
        (SPAN, "String::with_capacity(values().map(str::len).sum())", "String::new()")]),
    (2, "the string of a text with pointers, before it goes into its document, grows as the pieces come (before the change)", [
        (OWNERS, "(String::with_capacity(room), 0usize)", "(String::with_capacity(room * 0), 0usize)")]),
    (3, "get_trace keeps every own piece of the trace (before the change)", [
        (OWNERS, ".filter(|(n, _)| self.needed.contains_key(n))", ".filter(|_| true)")]),
    (4, "a piece that a document needs from its own other text counts as one of another document", [
        (OWNERS, "r.p.iter().flat_map(|p| p.values_for_doc(doc))", "r.p[1..].iter().flat_map(|p| p.values_for_doc(doc))")]),
    (5, "the first text that needs a piece lets it go", [(OWNERS, LET_GO, "                    *left.get_mut() = 0;\n")]),
    (6, "a piece is never let go", [(OWNERS, LET_GO, "                    *left.get_mut() += 0;\n")]),
    (7, "the places that need a piece are counted once for a document, not once for a place", [
        (OWNERS, ".for_each(|n| *self.needed.entry(n).or_default() += 1);", ".for_each(|n| *self.needed.entry(n).or_default() = 1);")]),
    (8, "a piece is looked up by its number alone, without its hour", [
        (OWNERS, "known.insert((hour, *n), Arc::from(*v));", "known.insert((0, *n), Arc::from(*v));"),
        (OWNERS, "known.get(&(hour, p.recipe[i]))", "known.get(&(0, p.recipe[i]))"),
        (OWNERS, "known.remove(&(hour, n));", "known.remove(&(0, n));")]),
    (9, "the order of two copies of a span is made from documents whose texts are not whole", [
        (QUERY, "_ => with_texts(&self.fields, &d, [&span.input, &span.output]), // put together above", "_ => { let _ = (with_texts, span); d }")]),
]


def run():
    """-> the failed tests, and the first line of each failure (the texts are made-up words)."""
    p = subprocess.run(RUN, cwd=repo, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, timeout=1800)
    if "could not compile" in p.stdout:
        sys.exit(p.stdout[-3000:])
    failed = sorted(set(re.findall(r"^test (\S+) \.\.\. FAILED", p.stdout, re.M)))
    assert (p.returncode == 0) == (not failed), p.stdout[-3000:]
    return failed, [msg[:200] for msg in re.findall(r"panicked at \S+:\n(.*)", p.stdout)] + [m[:200] for m in re.findall(r"^Error: (.*)", p.stdout, re.M)]


only = [int(x) for x in os.environ.get("ONLY", "").split(",") if x]
assert run()[0] == [], "the unchanged code does not pass"
with open(out, "w") as rows:
    for n, bug, edits in BUGS:
        if only and n not in only:
            continue
        before = {f: open(os.path.join(repo, f)).read() for f, _, _ in edits}
        after = dict(before)
        for f, code, planted in edits:
            assert after[f].count(code) == 1, f"bug {n}: {after[f].count(code)} times in {f}: {code}"
            after[f] = after[f].replace(code, planted)
        try:
            for f, src in after.items():
                open(os.path.join(repo, f), "w").write(src)
            failed, why = run()
        finally:
            for f, src in before.items():
                open(os.path.join(repo, f), "w").write(src)
        row = {"n": n, "bug": bug, "caught": bool(failed), "caught_by": failed, "failed_at": why}
        print(json.dumps(row), flush=True)
        rows.write(json.dumps(row) + "\n")
assert run()[0] == [], "the code put back does not pass"
print("put back: pass")
