#!/usr/bin/env python3
"""The data set "full history" of docs/DESIGN-PIECES.md 1.6 as a file a store can load: real-swe-smith with the input
of each `model_generation` span made the whole context before it (every earlier model input and output of its
trace, then its own input), as `magpie-bench repeats ... full-history` makes it in memory (bench/magpie/src/
repeats.rs: context += input; input = context; context += "\\n" + output + "\\n").

Usage: full-history.py <data/real-swe-smith/spans.ndjson> <out spans.ndjson>
The output holds real text: write it under data/ (not in git), never under results/."""
import json, sys

src, out = sys.argv[1], sys.argv[2]
trace, context, done = None, "", set()
with open(src, encoding="utf-8") as f, open(out, "w", encoding="utf-8") as w:
    for line in f:
        v = json.loads(line)
        if v["traceId"] != trace:
            assert v["traceId"] not in done, "the spans of a trace are not together in the file"
            trace = v["traceId"]
            done.add(trace)
            context = ""
        if v.get("spanType") == "model_generation":
            context += v.get("input") or ""
            v["input"] = context
            context += "\n" + (v.get("output") or "") + "\n"
        w.write(json.dumps(v, ensure_ascii=False, separators=(",", ":")) + "\n")
