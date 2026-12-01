#!/usr/bin/env python3
"""ANU-72 build step 2 (F58): what the cut costs in bytes when every piece is the span's own (no pointer, no gain).
Reads the reports of `disk::parts` next to this file: parts-<data set>-off.json (the switch off: every store of the
product) and parts-<data set>-cut.json (the test switch on), each of one load of
`[CUT=1] bench/magpie/run.sh <data set> zstd9-b1048576` (the load, then the extra load). Prints bytes.json.
No times. Usage: python3 results/anu72-step2/bytes.py > results/anu72-step2/bytes.json"""
import json, os

here = os.path.dirname(os.path.abspath(__file__))
KINDS = ["columns", "span_lists", "word_lists", "positions", "fieldnorms"]
GROUPS = {
    "own piece numbers (p_in, p_out)": ["p_in", "p_out"],
    "end positions (o_in, o_out)": ["o_in", "o_out"],
    "recipes (r_in, r_out)": ["r_in", "r_out"],
    "pointer terms and words fields (r_piece, w_in, w_out): empty": ["r_piece", "w_in", "w_out"],
}
out = {"what": __doc__, "data_sets": {}}
for name in ["small", "dev"]:
    paths = {k: f"{here}/parts-{name}-{k}.json" for k in ["off", "cut"]}
    if not all(os.path.exists(p) for p in paths.values()):
        continue
    P = {k: json.load(open(p)) for k, p in paths.items()}
    raw = P["off"]["raw"]["file_bytes"]
    assert raw == P["cut"]["raw"]["file_bytes"]
    row = {"raw_bytes": raw, "spans": P["off"]["raw"]["spans"], "loads": {}}
    for k, p in P.items():
        t, st = p["tantivy"]["spans"], p["stored_before_compression"]["spans"]
        field = lambda f: sum(t[kind].get(f, 0) for kind in KINDS)
        row["loads"][k] = {
            "store_bytes": p["disk_bytes"],
            "store_per_raw": p["disk_per_raw"],
            "segments": {i: p["tantivy"][i]["segments"] for i in ["spans", "traces"]},
            "span_documents": st["docs"],
            "cut_texts": p["cut_texts"],
            "values_of_input_and_output": {f: st["values_by_field"].get(f, 0) for f in ["input", "output"]},
            "texts_with_end_bytes": {f: st["values_by_field"].get(f, 0) for f in ["r_in_end", "r_out_end"]},
            "end_bytes": {f: st["value_bytes_by_field"].get(f, 0) for f in ["r_in_end", "r_out_end"]},
            "text_bytes_stored": {f: st["value_bytes_by_field"].get(f, 0) for f in ["input", "output"]},
            "stored_documents_before_compression": st["doc_bytes"],
            "stored_documents_on_disk": t["stored_docs"]["blocks"] + t["stored_docs"]["places_of_blocks"],
            "text_index": {f: {kind: t[kind].get(f, 0) for kind in ["span_lists", "word_lists", "positions"]} for f in ["input", "output", "error"]},
            "text_index_total": sum(t[kind].get(f, 0) for f in ["input", "output", "error"] for kind in ["span_lists", "word_lists", "positions"]),
            "fields_of_pieces": {g: sum(field(f) for f in fs) for g, fs in GROUPS.items()},
            "fields_of_pieces_by_field": {f: field(f) for fs in GROUPS.values() for f in fs},
            "columns_total": t["columns_total"],
            "traces_index_bytes": p["tantivy"]["traces"]["total"],
            "files": p["files"],
        }
    a, b = row["loads"]["off"], row["loads"]["cut"]
    pct = lambda n: round(100 * n / raw, 4)
    row["cut_minus_off"] = {
        "store_bytes": b["store_bytes"] - a["store_bytes"],
        "store_points_of_raw": pct(b["store_bytes"] - a["store_bytes"]),
        "stored_documents_on_disk": b["stored_documents_on_disk"] - a["stored_documents_on_disk"],
        "stored_documents_on_disk_points_of_raw": pct(b["stored_documents_on_disk"] - a["stored_documents_on_disk"]),
        "stored_documents_before_compression": b["stored_documents_before_compression"] - a["stored_documents_before_compression"],
        "text_index_total": b["text_index_total"] - a["text_index_total"],
        "fields_of_pieces": {g: b["fields_of_pieces"][g] - a["fields_of_pieces"][g] for g in GROUPS},
        "fields_of_pieces_points_of_raw": {g: pct(b["fields_of_pieces"][g] - a["fields_of_pieces"][g]) for g in GROUPS},
        "all_fields_of_pieces": sum(b["fields_of_pieces"].values()) - sum(a["fields_of_pieces"].values()),
        "all_fields_of_pieces_points_of_raw": pct(sum(b["fields_of_pieces"].values()) - sum(a["fields_of_pieces"].values())),
        "pieces": sum(v["pieces"] for v in b["cut_texts"].values()),
        "texts_cut": sum(v["texts_with_a_recipe"] for v in b["cut_texts"].values()),
        "fields_of_pieces_bytes_for_each_piece": round((sum(b["fields_of_pieces"].values()) - sum(a["fields_of_pieces"].values())) / max(1, sum(v["pieces"] for v in b["cut_texts"].values())), 2),
        "stored_documents_on_disk_bytes_for_each_piece": round((b["stored_documents_on_disk"] - a["stored_documents_on_disk"]) / max(1, sum(v["pieces"] for v in b["cut_texts"].values())), 2),
    }
    out["data_sets"][name] = row
print(json.dumps(out, indent=1))
