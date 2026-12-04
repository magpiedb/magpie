"""F80 (schema 13): the bytes of the loads of results/schema13/run.sh -> TABLES.md and summary.json.
`base` is main at b001f2a (schema 12), `s13` this branch. For each data set and pieces off/on: the file lengths of
the whole store (`disk_bytes` of disk::parts: every file of both indexes and of the write log), the bytes saved, and
in the rows "-one" both indexes merged into one segment after the load (so the segments of both builds are
the same), the word list + span list bytes of `parent_span_id` and `tr_root_span_id` in `base` (what F74 measured offline), and
in `s13` (must be 0), the segments of both indexes and the documents.
Run: python3 results/schema13/table.py"""
import json
import os

here = os.path.dirname(os.path.abspath(__file__))
SETS, MODES = ["small", "heavy", "real-wildchat"], ["off", "on", "off-one", "on-one"]  # -one: V=zstd9-b1048576-one in run.sh
FIELDS = [("spans", "parent_span_id"), ("traces", "tr_root_span_id")]


def load(build, s, m):
    p = os.path.join(here, f"parts-{build}-{s}-{m}.json")
    return json.load(open(p)) if os.path.exists(p) else None


def field_bytes(d, ix, f):
    t = d["tantivy"][ix]
    return sum(t[k].get(f, 0) or 0 for k in ["word_lists", "span_lists", "positions", "fieldnorms"])


rows, out = [], []
for s in SETS:
    for m in MODES:
        b, n = load("base", s, m), load("s13", s, m)
        if not (b and n):
            continue
        two_base = {f: field_bytes(b, ix, f) for ix, f in FIELDS}
        two_new = {f: field_bytes(n, ix, f) for ix, f in FIELDS}
        saved = b["disk_bytes"] - n["disk_bytes"]
        row = {
            "set": s, "pieces": m, "base_bytes": b["disk_bytes"], "s13_bytes": n["disk_bytes"], "saved": saved,
            "saved_pct": round(100 * saved / b["disk_bytes"], 3),
            "two_fields_in_base": two_base, "two_fields_in_s13": two_new, "two_fields_sum_base": sum(two_base.values()),
            "saved_minus_two_fields": saved - sum(two_base.values()),
            "segments_base": [b["tantivy"]["spans"]["segments"], b["tantivy"]["traces"]["segments"]],
            "segments_s13": [n["tantivy"]["spans"]["segments"], n["tantivy"]["traces"]["segments"]],
            "docs_base": [b["tantivy"]["spans"]["docs"], b["tantivy"]["traces"]["docs"]],
            "docs_s13": [n["tantivy"]["spans"]["docs"], n["tantivy"]["traces"]["docs"]],
            "raw_bytes": b["raw"]["file_bytes"], "store_per_raw_base": round(b["disk_per_raw"], 4), "store_per_raw_s13": round(n["disk_per_raw"], 4),
        }
        rows.append(row)
        out.append(f"| {s} | {m} | {row['base_bytes']:,} | {row['s13_bytes']:,} | {saved:,} | {row['saved_pct']}% | {two_base['parent_span_id']:,} | {two_base['tr_root_span_id']:,} | {row['saved_minus_two_fields']:,} | {sum(two_new.values())} | {row['segments_base']} -> {row['segments_s13']} | {row['docs_base'] == row['docs_s13']} |")
head = ("| set | pieces | schema 12 (main b001f2a) | schema 13 | saved | % | parent_span_id terms in 12 | tr_root_span_id terms in 12 | saved minus the two | the two in 13 | segments (spans, traces) | same docs |\n"
        "|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---|---|")
text = "# F80: schema 13, bytes of fresh loads (file lengths of the whole store)\n\nMade by `table.py` from `parts-*.json`. No times.\n\n" + head + "\n" + "\n".join(out) + "\n"
open(os.path.join(here, "TABLES.md"), "w").write(text)
json.dump({"what": "F80: schema 13 against main at b001f2a (schema 12), fresh loads with magpie-bench ingest (zstd9-b1048576), disk::parts right after the load. Bytes are file lengths (disk_bytes). The two fields: word list + span list + positions + fieldnorms of parent_span_id (span index) and tr_root_span_id (traces index).", "rows": rows},
          open(os.path.join(here, "summary.json"), "w"), indent=1)
print(text)
