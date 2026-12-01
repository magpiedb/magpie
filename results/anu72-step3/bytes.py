#!/usr/bin/env python3
"""ANU-72 build step 3, gate 1 (F60): what the four empty fields of schema 11 cost in bytes (`x_in`, `x_out`,
`pv_in`, `pv_out`). Reads the reports of `disk::parts` next to this file: parts-<data set>-main.json (`main` at
5220396, schema 10) and parts-<data set>-new.json (this branch, schema 11, both test switches off), each of one load
of `bench/magpie/run.sh <data set> zstd9-b1048576` (the load, then the extra load), back to back. Prints bytes.json.
No times. Usage: python3 results/anu72-step3/bytes.py > results/anu72-step3/bytes.json"""
import json, os

here = os.path.dirname(os.path.abspath(__file__))
KINDS = ["columns", "span_lists", "word_lists", "positions", "fieldnorms"]
NEW = ["x_in", "x_out", "pv_in", "pv_out"]
out = {"what": __doc__, "data_sets": {}}
for name in ["small", "dev"]:
    P = {k: json.load(open(f"{here}/parts-{name}-{k}.json")) for k in ["main", "new"]}
    raw = P["main"]["raw"]["file_bytes"]
    assert raw == P["new"]["raw"]["file_bytes"]
    row = {"raw_bytes": raw, "spans": P["main"]["raw"]["spans"], "loads": {}}
    for k, p in P.items():
        row["loads"][k] = {
            "store_bytes": p["disk_bytes"],
            "store_per_raw": p["disk_per_raw"],
            "segments": {i: p["tantivy"][i]["segments"] for i in ["spans", "traces"]},
            "index_bytes": {i: p["tantivy"][i]["total"] for i in ["spans", "traces"]},
            "meta_json_and_other_small_files": {i: p["files"][i]["other"] for i in ["spans", "traces"]},
            "the_four_new_fields": {i: {f: sum(p["tantivy"][i][kind].get(f, 0) for kind in KINDS) for f in NEW} for i in ["spans", "traces"]},
            "files": p["files"],
        }
    a, b = P["main"], P["new"]
    # every field of an index whose bytes differ between the two loads, by kind of file
    moved = {}
    for i in ["spans", "traces"]:
        for kind in KINDS + ["stored_docs"]:
            ta, tb = a["tantivy"][i].get(kind, {}), b["tantivy"][i].get(kind, {})
            for f in sorted(set(ta) | set(tb)):
                if ta.get(f, 0) != tb.get(f, 0):
                    moved[f"{i}.{kind}.{f}"] = tb.get(f, 0) - ta.get(f, 0)
    new_fields = sum(v for i in row["loads"]["new"]["the_four_new_fields"].values() for v in i.values())
    other = sum(b["files"][i]["other"] - a["files"][i]["other"] for i in ["spans", "traces"])
    diff = b["disk_bytes"] - a["disk_bytes"]
    row["new_minus_main"] = {
        "store_bytes": diff,
        "store_points_of_raw": round(100 * diff / raw, 5),
        "span_index_bytes": b["tantivy"]["spans"]["total"] - a["tantivy"]["spans"]["total"] + b["files"]["spans"]["other"] - a["files"]["spans"]["other"],
        "the_four_new_fields_in_both_indexes": new_fields,
        "meta_json_of_both_indexes": other,
        "the_rest": diff - new_fields - other,
        "the_rest_is": "bytes of fields that this step did not change, almost all in the traces index (summaries, their lists, their stored documents): see by_field. The order of the summaries follows the times of the commits of a load. A second load of the same build was not made to show how much two loads differ",
        "by_field": moved,
    }
    out["data_sets"][name] = row
print(json.dumps(out, indent=1))
