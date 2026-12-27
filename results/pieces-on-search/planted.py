"""Makes planted.json: the outputs of results/anu72-step3/plant-gate4.py and plant-gate5-step3.py (run with ONLY=...),
as one list. Each run has its commit (`code_at`). A failure text is cut at 300 characters.

Usage: planted.py <out.json> <output file or folder of output files>...
"""
import glob, json, os, sys

out = []
for path in sys.argv[2:]:
    for f in sorted(glob.glob(path + "/*.json")) if os.path.isdir(path) else [path]:
        for x in json.load(open(f)):
            x["failed_at"] = [t[:300] for t in x.get("failed_at", [])]
            out.append(x)
json.dump(out, open(sys.argv[1], "w"), indent=1)
free = [x["n"] + "@" + x["code_at"] for x in out if not x.get("caught") and not x.get("must_pass")]
print(len(out), "runs;", sum(1 for x in out if x.get("caught")), "caught;", sum(1 for x in out if x.get("must_pass") and not x.get("caught")), "must pass and pass; not caught:", free)
