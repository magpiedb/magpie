#!/usr/bin/env python3
"""Plants one bug at a time in crates/core/src/pack/search.rs and runs tests/pack_search.rs, every test to its end.

    python3 results/pack-search/plant.py            # all bugs; writes results/pack-search/planted.json
    python3 results/pack-search/plant.py 3 7        # only these

A bug is one change of text. The file is put back after each bug, also on an error. Run it with nothing else
that builds in the repo.
"""
import json, os, re, subprocess, sys

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
FILE = os.path.join(ROOT, "crates/core/src/pack/search.rs")

# (what is wrong, the text of the code, the text of the bug)
BUGS = [
    ("a dead row is not taken out", "            inside.minus(d);\n", ""),
    ("`not` keeps SURE and MAY as they are below it", "s.sure.minus(&o.may);\n                s.may.minus(&o.sure);", "s.sure.minus(&o.sure);\n                s.may.minus(&o.may);"),
    ("the end of a time range is inside it", "to.is_none_or(|e| t < e)", "to.is_none_or(|e| t <= e)"),
    ("a frame that a border of a time range cuts is taken whole", "let whole = is(f.earliest) && is(f.latest);", "let whole = is(f.earliest) || is(f.latest);"),
    ("a popular block gives rows that are not inside (changes no answer: every `and` above cuts them again)", "                r.and(&may);\n                sure.or(&r);", "                sure.or(&r);"),
    ("the output of a row is not looked at", "        out.feed(output, active, &mut tok, work)?;\n", ""),
    ("the positions of a piece of shared text start at 0 again", "tok.feed(text, self.pos, |pos, w|", "tok.feed(text, 0, |pos, w|"),
    ("a match that ends with the last word of an input is lost", "            st.m[j].finish(a.1);\n", ""),
    ("the rows of a longer list are sure also when it has not all words of the part", "                    if of.len() == needs.len() {", "                    if true {"),
    ("a piece at the start of a word finds only the whole word", "(false, true) => w.starts_with(x),", "(false, true) => w == x,"),
    ("in an `or`, a row that MAY meet one branch is not asked of the next", "left.minus(&o.sure);", "left.minus(&o.may);"),
    ("the rows of a key that is not common are sure", "None => w.take(within, &mut rare)?,", "None => w.take(within, &mut sure)?,"),
    ("a word that is not common on the second side is forgotten", "                    rare.or(&other);\n", ""),
    ("the last pack is not asked when several threads run", "                        if i >= packs.len() {", "                        if i + 1 >= packs.len() {"),
    ("a piece inside a word is looked for from the page of the piece on", "(true, _) => (0, pack.pages(1)),", "(true, _) => (pack.page_of_word(word).unwrap_or(0), pack.pages(1)),"),
    ("a fact of the caller is not cut to the rows inside (changes no answer: every `and` above cuts them again)", "                        b.and(inside);\n", ""),
    ("an `and` takes MAY of its last condition as it is (changes no answer: that condition saw only the rows left)", "let o = self.eval(c, &s.may, x)?;\n                    s.sure.and(&o.sure);\n                    s.may.and(&o.may);", "let o = self.eval(c, &s.may, x)?;\n                    s.sure.and(&o.sure);\n                    s.may = o.may;"),
    ("the answer of the first part of a text is given for every part", "found[j][i] = a.2[i] && out.m[j].found;", "found[j][i] = a.2[i] && out.m[0].found;"),
    ("a popular block gives its rows also when it has not the part", "            if m[0].found {\n                let mut r = Bits::new(rows);\n                pack.block_rows(b, &mut r)?;", "            if true {\n                let mut r = Bits::new(rows);\n                pack.block_rows(b, &mut r)?;"),
    ("the walk over the words that start with a piece ends at the first page that starts after the piece", "pack.first_word(page) > word && !pack.first_word(page).starts_with(word)", "pack.first_word(page) > word"),
    ("the row that owns a shared byte is found one row too far up", "        while k <= rows[a].keep {", "        while k < rows[a].keep && rows[a].keep > 0 {"),
    ("a sure row is also a row to look at", "        may.minus(&sure);\n        work.sure += sure.count();", "        work.sure += sure.count();"),
    ("a frame whose latest time is the start of a time range is left out", "from.is_some_and(|a| f.latest < a)", "from.is_some_and(|a| f.latest <= a)"),
    ("two chains of words are joined though the second does not go on from the first", " || a.of[1..] != b.of[..list - 2] {", " {"),
    ("a word too long to index at the end of a piece of text takes no position", "            n = t.position as u64 + 1;\n            if t.text.len() >= MAX_WORD_BYTES {\n                continue;\n            }\n", "            if t.text.len() >= MAX_WORD_BYTES {\n                continue;\n            }\n            n = t.position as u64 + 1;\n"),
]


def run():
    p = subprocess.run(["cargo", "test", "--release", "-p", "magpiedb", "--test", "pack_search", "--", "--test-threads=4"], cwd=ROOT, capture_output=True, text=True)
    out = p.stdout + p.stderr
    if "test result:" not in out:
        return None, out[-2000:]
    return sorted(set(re.findall(r"^test (\S+) \.\.\. FAILED", out, re.M))), ""


def main():
    want = [int(a) for a in sys.argv[1:]] or list(range(1, len(BUGS) + 1))
    src = open(FILE, encoding="utf-8").read()
    rows = []
    try:
        clean, err = run()
        assert clean == [], f"the tests must pass before a bug is planted: {clean} {err}"
        for n in want:
            what, code, bug = BUGS[n - 1]
            assert src.count(code) == 1, f"bug {n}: its code is in the file {src.count(code)} times"
            open(FILE, "w", encoding="utf-8").write(src.replace(code, bug))
            failed, err = run()
            rows.append({"bug": n, "what": what, "builds": failed is not None, "fails": failed or []})
            print(n, what, "->", failed if failed is not None else "DOES NOT BUILD: " + err, flush=True)
    finally:
        open(FILE, "w", encoding="utf-8").write(src)
    out = os.path.join(os.path.dirname(os.path.abspath(__file__)), "planted.json")
    if sys.argv[1:] and os.path.exists(out):
        # Some bugs again: they take the place of their rows of the last run.
        old = {r["bug"]: r for r in json.load(open(out))["bugs"]}
        old.update({r["bug"]: r for r in rows})
        rows = [old[k] for k in sorted(old)]
    if True:
        json.dump({"file": "crates/core/src/pack/search.rs", "tests": "crates/core/tests/pack_search.rs", "bugs": rows, "caught": sum(1 for r in rows if r["fails"]), "of": len(rows)}, open(out, "w"), indent=1)
        print("caught", sum(1 for r in rows if r["fails"]), "of", len(rows))


main()
