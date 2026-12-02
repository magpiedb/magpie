#!/usr/bin/env python3
"""ANU-72 change 3b-2: the store bytes of each data set by part, pieces off against on, from the files of
`measure-3b2.sh` (disk-parts-3b2-<set>-<off|on>.json, measure-3b2.jsonl). Bytes and counts only.

Usage: disk-table-3b2.py [set ...]   -> a Markdown table on stdout, and disk-table-3b2.json next to this file."""
import json, os, sys

HERE = os.path.dirname(os.path.abspath(__file__))
SETS = sys.argv[1:] or ["real-lmcache-new", "real-wildchat", "real-swe-smith", "small", "real-swe-smith-full-history", "real-lmcache", "heavy"]
PIECE_COLUMNS = ["p_in", "p_out", "o_in", "o_out", "r_in", "r_out"]


def parts(v):
    t = v["tantivy"]["spans"]
    idx = lambda kind, names: sum(dict(t[kind]).get(n, 0) if isinstance(t[kind], dict) else 0 for n in names)
    get = lambda kind: t[kind] if isinstance(t[kind], dict) else {}
    text = sum(get(k).get(f, 0) for k in ["span_lists", "positions", "word_lists", "fieldnorms"] for f in ["input", "output"])
    w = sum(get(k).get(f, 0) for k in ["span_lists", "positions", "word_lists", "fieldnorms"] for f in ["w_in", "w_out"])
    x = sum(get(k).get(f, 0) for k in ["span_lists", "positions", "word_lists", "fieldnorms"] for f in ["x_in", "x_out"])
    rp = sum(get(k).get("r_piece", 0) for k in ["span_lists", "positions", "word_lists", "fieldnorms"])
    cols = sum(get("columns").get(c, 0) for c in PIECE_COLUMNS)
    stored = t["stored_docs"]["blocks"] + t["stored_docs"].get("places_of_blocks", 0) if isinstance(t["stored_docs"], dict) else t["stored_docs"]
    total = v["disk_bytes"]
    sb = v["stored_before_compression"]["spans"]["value_bytes_by_field"]
    return {
        "disk": total,
        "stored_docs_compressed": stored,
        "stored_input_output_before_compression": sb.get("input", 0) + sb.get("output", 0) + sb.get("r_in_end", 0) + sb.get("r_out_end", 0),
        "stored_previews_before_compression": sb.get("pv_in", 0) + sb.get("pv_out", 0),
        "index_of_input_output": text,
        "index_of_W": w,
        "index_of_stitches": x,
        "index_of_r_piece": rp,
        "piece_columns": cols,
        "rest": total - stored - text - w - x - rp - cols,
    }


rows, out = [], {}
for s in SETS:
    try:
        off = json.load(open(f"{HERE}/disk-parts-3b2-{s}-off.json"))
        on = json.load(open(f"{HERE}/disk-parts-3b2-{s}-on.json"))
    except FileNotFoundError:
        continue
    a, b = parts(off), parts(on)
    raw = off["raw"]["file_bytes"]
    out[s] = {"raw_bytes": raw, "off": a, "on": b, "on_per_off": b["disk"] / a["disk"], "off_per_raw": a["disk"] / raw, "on_per_raw": b["disk"] / raw}
    rows.append((s, raw, a, b))
json.dump(out, open(f"{HERE}/disk-table-3b2.json", "w"), indent=1)
mb = lambda n: f"{n / 1e6:,.1f}"
keys = list(parts.__code__.co_consts) and ["disk", "stored_docs_compressed", "index_of_input_output", "index_of_W", "index_of_stitches", "index_of_r_piece", "piece_columns", "rest"]
print("| data set | raw MB | " + " | ".join(f"{k} off / on (MB)" for k in keys) + " | on / off |")
print("|---|---:|" + "---:|" * len(keys) + "---:|")
for s, raw, a, b in rows:
    print(f"| {s} | {mb(raw)} | " + " | ".join(f"{mb(a[k])} / {mb(b[k])}" for k in keys) + f" | {b['disk'] / a['disk']:.3f} |")
