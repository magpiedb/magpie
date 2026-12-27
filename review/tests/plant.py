#!/usr/bin/env python3
"""Plants the review's own bugs, one at a time, in a COPY of the repo, and says which tests catch each.
    git worktree add /tmp/plant origin/claude/pack-search && cp review/tests/review_pack_*.rs /tmp/plant/crates/core/tests/
    python3 review/tests/plant.py /tmp/plant [names]      # prints one line of JSON for each bug
"""
import json, os, re, subprocess, sys
ROOT = sys.argv[1]
FILE = os.path.join(ROOT, "crates/core/src/pack/search.rs")
B = [
 ("P1", "the walk over the words of a piece stops at the first word after the piece", "if !n.before && have > word && !have.starts_with(word) {", "if !n.before && have > word {"),
 ("P2", "the rows of a longer key that is not common are forgotten in MAY", "                    rare.or(&r);\n                    let mut all = s;", "                    let mut all = s;"),
 ("P3", "a common longer key with no room is not handed on as `rare`", "commons.push(Known { num, rows: r }) } else { rare.or(&r) }", "commons.push(Known { num, rows: r }) }"),
 ("P4", "a common word with no room is not handed on as `rare`", "                    _ => w.take(None, rare)?,\n                }\n                Ok(())\n            },\n        )?;\n    }\n    c.all.or(&c.rare);", "                    Some(_) => w.take(None, all)?,\n                    None => w.take(None, rare)?,\n                }\n                Ok(())\n            },\n        )?;\n    }\n    c.all.or(&c.rare);"),
 ("P5", "a whole word that is not common is forgotten by the longer lists", "Some(_) => Chain { of: vec![i], all: r.clone(), rare: r, commons: vec![] },", "Some(_) => Chain { of: vec![i], all: r, rare: Bits::new(rows), commons: vec![] },"),
 ("P6", "the start of a time range is outside it", "from.is_none_or(|f| t >= f)", "from.is_none_or(|f| t > f)"),
 ("P7", "a leaf that is not MAY for a row counts as true for it", "Some(s) if !s.may.has(r) => false,", "Some(s) if !s.may.has(r) => true,"),
 ("P8", "the ring keeps the count of an earlier first position", "*slot = (first + 1, 0);", "slot.0 = first + 1;"),
 ("P9", "two words at one position that meet the same requirement count twice", "if !std::mem::replace(&mut self.marks[i as usize], true) {", "if !std::mem::replace(&mut self.marks[i as usize], true) || p_twice() {"),
 ("P10", "a word that is not ASCII keeps its large letters", "self.low.extend(t.text.chars().flat_map(char::to_lowercase));", "self.low.push_str(&t.text);"),
 ("P11", "a word of 256 bytes is kept", "if t.text.len() >= MAX_WORD_BYTES {", "if t.text.len() > MAX_WORD_BYTES {"),
 ("P12", "the page that starts before the first key (a, ..) is not read", "before((a, 0)).saturating_sub(1)", "before((a, 0))"),
 ("P13", "63 long words between two words are refused as 64 are", "w[1].0 > w[0].0 + GAP)", "w[1].0 >= w[0].0 + GAP)"),
 ("P14", "a phrase of 4,096 positions is not refused", "if positions >= MAX_PHRASE_POSITIONS {", "if positions > MAX_PHRASE_POSITIONS {"),
 ("P15", "a pack with an error counts as 0", "        for e in each {\n            let (c, w) = e.unwrap_or_else(|| Err(Error::Pack(Fault::Wrong(\"a pack was not asked\".into()))))?;", "        for e in each {\n            let Some(Ok((c, w))) = e else { continue };"),
 ("P16", "a phrase goes on from the end of the input into the output", "        let mut out = new();\n", "        let mut out = st.clone();\n"),
 ("P17", "no more words are read when ONE of the open parts is found", "self.m.iter().all(|m| m.found)", "self.m.iter().any(|m| m.found)"),
 ("P18", "an `or` forgets the rows that a later branch MAY have", "s.may.or(&o.may);\n                    left", "if s.may.empty() { s.may.or(&o.may) } else { s.may.or(&o.sure) }\n                    left"),
 ("P19", "the filter's order: the depth of the lists is one too few for SURE (a chain one word short is sure)", "if of.len() == needs.len() {", "if of.len() + 1 >= needs.len() {"),
 # The five changes of the builder that "change no answer".
 ("B5", "builder 5: popular block not cut to the rows inside", "                r.and(&may);\n                sure.or(&r);", "                sure.or(&r);"),
 ("B16", "builder 16: a fact is not cut", "                        b.and(inside);\n", ""),
 ("B17", "builder 17: `and` takes MAY of its last condition", "let o = self.eval(c, &s.may, x)?;\n                    s.sure.and(&o.sure);\n                    s.may.and(&o.may);", "let o = self.eval(c, &s.may, x)?;\n                    s.sure.and(&o.sure);\n                    s.may = o.may;"),
 ("B21", "builder 21: owner one row too far up", "        while k <= rows[a].keep {", "        while k < rows[a].keep && rows[a].keep > 0 {"),
 ("B24", "builder 24: chains joined with no test", " || a.of[1..] != b.of[..list - 2] {", " {"),
]
PAIR = ("B16+17", "builder 16 and 17 together (a control: this must fail)", ["B16", "B17"])
RUNS = [("unit", ["--lib", "pack::search"], {}), ("pack_search", ["--test", "pack_search"], {}),
        ("review_pack_search", ["--test", "review_pack_search"], {"REVIEW_SEEDS": "0..6", "REVIEW_ASK": "300", "REVIEW_BIG": "0..0"})]
def cargo(args, env):
    p = subprocess.run(["cargo", "test", "--release", "-p", "magpiedb", *args], cwd=ROOT, capture_output=True, text=True, env={**os.environ, **env})
    out = p.stdout + p.stderr
    if "test result:" not in out:
        return "DOES NOT BUILD " + out[-1500:]
    return sorted(set(re.findall(r"^test (\S+) .*FAILED", out, re.M)) | set(re.findall(r"^    (\S+)$", out.split("failures:")[-1], re.M) if p.returncode else []))
src = open(FILE).read()
def plant(s, n):
    _, _, a, b = next(x for x in B if x[0] == n)
    assert s.count(a) == 1, (n, s.count(a))
    if "p_twice" in b:
        b = b.replace("p_twice()", "true")
    return s.replace(a, b)
want = sys.argv[2:] or ["none"] + [x[0] for x in B] + [PAIR[0]]
try:
    for n in want:
        s = src
        for k in ([] if n == "none" else PAIR[2] if n == PAIR[0] else [n]):
            s = plant(s, k)
        open(FILE, "w").write(s)
        what = "" if n == "none" else PAIR[1] if n == PAIR[0] else next(x[1] for x in B if x[0] == n)
        print(json.dumps({"bug": n, "what": what, **{r[0]: cargo(r[1], r[2]) for r in RUNS}}), flush=True)
finally:
    open(FILE, "w").write(src)
