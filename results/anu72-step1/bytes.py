#!/usr/bin/env python3
"""ANU-72 build step 1 (F56): what schema 10 costs in bytes with nothing in its new fields.
Reads the four reports of `disk::parts` next to this file (parts-small-<build>-<round>.json: `new` is the build of
schema 10, `main` is commit 189a126, schema 9; two loads each of `bench/magpie/run.sh small zstd9-b1048576`) and
prints bytes-small.json. No times. Usage: python3 results/anu72-step1/bytes.py > results/anu72-step1/bytes-small.json"""
import json, os

here = os.path.dirname(os.path.abspath(__file__))
P = {k: json.load(open(f"{here}/parts-small-{k}.json")) for k in ["new-1", "new-2", "main-1", "main-2"]}
NEW = ["p_in", "p_out", "o_in", "o_out", "r_in", "r_out", "r_in_end", "r_out_end", "r_piece", "w_in", "w_out"]
KINDS = ["columns", "span_lists", "word_lists", "positions", "fieldnorms"]


def new_fields(p):
    out = {}
    for index in ["spans", "traces"]:
        t = p["tantivy"][index]
        out[index] = {"segments": t["segments"], "by_kind": {k: sum(t[k].get(f, 0) for f in NEW) for k in KINDS}, "by_field": {f: sum(t[k].get(f, 0) for k in KINDS) for f in NEW}}
        out[index]["total"] = sum(out[index]["by_kind"].values())
    return out


def texts(p):
    t = p["tantivy"]["spans"]
    return {f: {k: t[k].get(f, 0) for k in ["span_lists", "word_lists", "positions"]} for f in ["input", "output", "error"]}


rows = {}
for k, p in P.items():
    rows[k] = {
        "store_bytes": p["disk_bytes"],
        "store_per_raw": p["disk_per_raw"],
        "span_index_segments": p["tantivy"]["spans"]["segments"],
        "traces_index_segments": p["tantivy"]["traces"]["segments"],
        "files": p["files"],
        "stored_docs_blocks": {i: p["tantivy"][i]["stored_docs"]["blocks"] for i in ["spans", "traces"]},
        "text_fields": texts(p),
        "new_fields": new_fields(p),
    }
raw = P["new-1"]["raw"]["file_bytes"]
mean = lambda b: sum(rows[f"{b}-{r}"]["store_bytes"] for r in "12") / 2
out = {
    "what": __doc__,
    "raw_bytes": raw,
    "spans": P["new-1"]["raw"]["spans"],
    "loads": rows,
    "store_bytes_mean_of_2": {"new": mean("new"), "main": mean("main")},
    "new_minus_main_bytes": mean("new") - mean("main"),
    "new_minus_main_points_of_raw": 100 * (mean("new") - mean("main")) / raw,
    "difference_of_the_two_loads_of_one_build_bytes": {b: abs(rows[f"{b}-1"]["store_bytes"] - rows[f"{b}-2"]["store_bytes"]) for b in ["new", "main"]},
    "new_fields_bytes_all_kinds_both_indexes": {k: rows[k]["new_fields"]["spans"]["total"] + rows[k]["new_fields"]["traces"]["total"] for k in ["new-1", "new-2"]},
}
print(json.dumps(out, indent=1))
