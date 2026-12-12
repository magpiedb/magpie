#!/usr/bin/env python3
"""Set 1 of "why?" (ANU-135): 1,500 runs of a data set of real coding agents, with one planted difference for each case.
The plants go into spans that exist. Writes <out>/d/spans.ndjson and <out>/groups/<case>.tsv (trace id, A or B).
usage: set1.py <real-swe-smith/spans.ndjson> <out dir>"""
import collections, json, math, pathlib, random, re, sys
SRC, OUT = pathlib.Path(sys.argv[1]), pathlib.Path(sys.argv[2])
rng = random.Random(90817)
N = 1500
runs = collections.defaultdict(list)
for l in open(SRC):
    d = json.loads(l); runs[d["traceId"]].append(d)
ids = sorted(runs); keep = sorted(rng.sample(ids, N)); del_ = set(ids) - set(keep)
for i in del_: del runs[i]
labels = {}
def lab(name, p=lambda i: .5, exact=N // 2):
    if exact is None: A = {i for i in keep if rng.random() < p(i)}
    else: A = set(rng.sample(keep, exact))
    labels[name] = A; return A
def put(i, text, field=None):
    s = rng.choice(runs[i]); f = field or rng.choice(["input", "output"])
    old = s.get(f) or ""; at = rng.choice([m.start() for m in re.finditer(" ", old)] or [0])
    s[f] = old[:at] + " " + text + " " + old[at:]
def add(i, name, frac, out="done"):
    r = runs[i]; t0, t1 = min(s["startedAt"] for s in r), max(s["startedAt"] for s in r)
    base = dict(r[len(r) // 2]); base.update(spanId="j%016x" % rng.getrandbits(60), name=name, spanType="tool_call", startedAt=int(t0 + (t1 - t0) * frac), input="{}", output=out, error=None, inputTokens=0, outputTokens=0)
    base["endedAt"] = base["startedAt"] + 1; r.append(base)
A = lab("word")
for i in keep:
    if rng.random() < (.35 if i in A else .10): put(i, "zorbelin", "output")
A = lab("phrase")
for i in keep:
    if rng.random() < .6: put(i, "quillop vexatine" if rng.random() < (.9 if i in A else .05) else "vexatine then quillop", "input")
A = lab("order")
for i in keep:
    first = rng.random() < (.7 if i in A else .15)
    add(i, "alpha_check", .3 if first else .7); add(i, "beta_commit", .7 if first else .3)
A = lab("pair")
for i in keep:
    u = rng.random() < .5; v = u if rng.random() < (.9 if i in A else .1) else not u
    if u: put(i, "marrowick", "input")
    if v: put(i, "tessilode", "output")
A = lab("rare")
for i in keep:
    if rng.random() < (.08 if i in A else .005): put(i, "ERR_GLIMFAULT", "output")
A = lab("toolword")  # the same word from two tools; only the one from the pay tool goes with A
for i in keep:
    bad = rng.random() < (.5 if i in A else .06)
    add(i, "pay_tool", .4, "drenchlock reply" if bad else "fine reply"); add(i, "mail_tool", .6, "fine reply" if bad else "drenchlock reply")
order = {i: k / N for k, i in enumerate(sorted(keep, key=lambda i: (len(runs[i]), i)))}
lab("length", lambda i: 1 / (1 + math.exp(-6 * (order[i] - .5))), None)
A = lab("release")  # A is a new release with a new 300-word prompt; a true defect hits 30% of A
words = ["relq%03d" % k for k in range(300)]
for i in keep:
    if i in A:
        put(i, " ".join(words), "input")
        if rng.random() < .3: put(i, "snagglewort", "output")
labels["natural"] = {i for i in keep if any(s.get("error") for s in runs[i])}
for k in range(40): lab("shuffle%02d" % k, exact=[750, 200, 1300, 75][k % 4])
(OUT / "d").mkdir(parents=True, exist_ok=True); (OUT / "groups").mkdir(exist_ok=True)
with open(OUT / "d/spans.ndjson", "w") as f:
    for i in keep:
        for s in sorted(runs[i], key=lambda s: s["startedAt"]): f.write(json.dumps(s, ensure_ascii=False) + "\n")
for name, A in labels.items():
    (OUT / f"groups/{name}.tsv").write_text("".join(f"{i}\t{'A' if i in A else 'B'}\n" for i in keep))
