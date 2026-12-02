"""F72 (ANU-72, schema 12): the byte tables of results/schema12/ -> summary.json and TABLES.md. Bytes and counts only.
Main (schema 11) is F71's fresh loads `results/disk-nonrepeat/parts-base-*` (main at 24866a4 has the same format
code: only the test tool disk.rs changed since b22bf10). F71's scratch loads with the same two trims
(`parts-lossless-*`: MAGPIE_EXP_NO_NORMS=1 MAGPIE_EXP_RANGE_COLUMNS=1) and the combined store after its merge into one
segment (`parts-combo-one-segment-*`) are the references the new loads must match.
Run: python3 results/schema12/table.py"""
import json
import os

HERE = os.path.dirname(os.path.abspath(__file__))
F71 = os.path.join(os.path.dirname(HERE), "disk-nonrepeat")
SETS = ["small", "real-wildchat"]
MODES = ["off", "on"]


def load(folder, name):
    p = os.path.join(folder, name)
    return json.load(open(p)) if os.path.exists(p) else None


def kinds(p):
    """Disjoint parts of a store from disk::parts (as F71's table.py)."""
    out = {}
    for ix in ("spans", "traces"):
        t = p["tantivy"][ix]
        out[f"{ix}.doc_store"] = sum(t["stored_docs"].values())
        for k in ("span_lists_total", "positions_total", "word_lists_total", "columns_total", "fieldnorms_total", "deletes"):
            out[f"{ix}.{k.replace('_total', '')}"] = t[k]
    out["other"] = p["disk_bytes"] - sum(out.values())
    return out


def pct(a, b):
    return round(100.0 * a / b, 3)


rows, one_rows = [], []
for s in SETS:
    for m in MODES:
        main = load(F71, f"parts-base-{s}-{m}.json")
        ref = load(F71, f"parts-lossless-{s}-{m}.json")
        new = load(HERE, f"parts-zstd9-b1048576-{s}-{m}.json")
        if main and new:
            km, kn = kinds(main), kinds(new)
            rows.append({
                "set": s, "pieces": m, "main_bytes": main["disk_bytes"], "schema12_bytes": new["disk_bytes"],
                "saved": main["disk_bytes"] - new["disk_bytes"], "saved_pct": pct(main["disk_bytes"] - new["disk_bytes"], main["disk_bytes"]),
                "f71_same_trims_bytes": ref["disk_bytes"] if ref else None,
                "minus_f71_same_trims": new["disk_bytes"] - ref["disk_bytes"] if ref else None,
                "minus_f71_same_trims_pct": pct(new["disk_bytes"] - ref["disk_bytes"], ref["disk_bytes"]) if ref else None,
                "parts_that_moved": {k: kn[k] - km[k] for k in kn if abs(kn[k] - km[k]) > 0.001 * main["disk_bytes"]},
                "fieldnorms_left": new["tantivy"]["spans"]["fieldnorms_total"] + new["tantivy"]["traces"]["fieldnorms_total"],
                "segments": [new["tantivy"]["spans"]["segments"], new["tantivy"]["traces"]["segments"]],
                "docs": [new["tantivy"]["spans"]["docs"], new["tantivy"]["traces"]["docs"]],
            })
        combo = load(F71, f"parts-combo-one-segment-{s}-{m}.json")
        one = load(HERE, f"parts-zstd19-b1048576-one-{s}-{m}.json")
        if main and one:
            one_rows.append({
                "set": s, "pieces": m, "main_bytes": main["disk_bytes"], "schema12_zstd19_one_segment_bytes": one["disk_bytes"],
                "saved": main["disk_bytes"] - one["disk_bytes"], "saved_pct": pct(main["disk_bytes"] - one["disk_bytes"], main["disk_bytes"]),
                "f71_combined_bytes": combo["disk_bytes"] if combo else None,
                "minus_f71_combined": one["disk_bytes"] - combo["disk_bytes"] if combo else None,
                "minus_f71_combined_pct": pct(one["disk_bytes"] - combo["disk_bytes"], combo["disk_bytes"]) if combo else None,
                "segments": [one["tantivy"]["spans"]["segments"], one["tantivy"]["traces"]["segments"]],
            })

summary = {
    "what": "F72: schema 12 against main (F71's parts-base, schema 11) and against F71's scratch loads with the same trims; and schema 12 with zstd 19 and one segment per index (bench variant zstd19-b1048576-one) against F71's combined store. disk::parts after a fresh load with magpie-bench; bytes only.",
    "schema12": rows, "schema12_zstd19_one_segment": one_rows,
}
json.dump(summary, open(os.path.join(HERE, "summary.json"), "w"), indent=1)

f = lambda n: f"{n:,}" if isinstance(n, int) else ("" if n is None else str(n))
out = ["# F72 tables (results/schema12/table.py)", "", "Bytes of the store after a fresh load (`disk::parts`), doc store zstd 9 in 1 MiB blocks. Main: F71's `parts-base-*` (schema 11). F71 same trims: `parts-lossless-*`.", "",
       "| set | pieces | main | schema 12 | saved | % | F71 same trims | schema 12 minus F71 | % | fieldnorms left | segments (spans, traces) |", "|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---|"]
for r in rows:
    out.append(f"| {r['set']} | {r['pieces']} | {f(r['main_bytes'])} | {f(r['schema12_bytes'])} | {f(r['saved'])} | {r['saved_pct']}% | {f(r['f71_same_trims_bytes'])} | {f(r['minus_f71_same_trims'])} | {r['minus_f71_same_trims_pct']}% | {f(r['fieldnorms_left'])} | {r['segments'][0]}, {r['segments'][1]} |")
out += ["", "Parts that moved against main (more than 0.1% of the store), bytes:", ""]
for r in rows:
    out.append(f"- {r['set']} pieces {r['pieces']}: " + ", ".join(f"{k} {v:+,}" for k, v in sorted(r["parts_that_moved"].items())))
out += ["", "Schema 12 + zstd 19 in 1 MiB blocks + one segment per index (bench variant `zstd19-b1048576-one`), against F71's combined store (`parts-combo-one-segment-*`):", "",
        "| set | pieces | main | schema 12 + zstd 19 + one segment | saved | % | F71 combined | minus F71 | % | segments |", "|---|---|---:|---:|---:|---:|---:|---:|---:|---|"]
for r in one_rows:
    out.append(f"| {r['set']} | {r['pieces']} | {f(r['main_bytes'])} | {f(r['schema12_zstd19_one_segment_bytes'])} | {f(r['saved'])} | {r['saved_pct']}% | {f(r['f71_combined_bytes'])} | {f(r['minus_f71_combined'])} | {r['minus_f71_combined_pct']}% | {r['segments'][0]}, {r['segments'][1]} |")
open(os.path.join(HERE, "TABLES.md"), "w").write("\n".join(out) + "\n")
print("\n".join(out))
