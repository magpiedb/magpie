#!/usr/bin/env python3
"""disk-parts.py <folder with the stores>: what takes the place in the stores of bench.py on the local disk. Magpie: the
files of the live segments, by kind (Tantivy's file endings). SpurDB: the compressed bytes of each column, from the
footers of the Parquet files. Counts only, no text. Prints JSON."""
import collections, json, os, sys
import pyarrow.parquet as pq

KIND = {"store": "texts and fields (doc store)", "idx": "word index: postings", "pos": "word index: positions", "term": "word index: word list", "fast": "columns", "fieldnorm": "field lengths"}
out = {}
for name in sorted(os.listdir(sys.argv[1])):
    db, n = os.path.join(sys.argv[1], name, "db"), collections.Counter()
    if os.path.exists(f"{db}/meta.json"):
        for sub in ("", "traces/"):
            ids = {s["segment_id"].replace("-", "") for s in json.load(open(f"{db}/{sub}meta.json"))["segments"]}
            for f in os.listdir(f"{db}/{sub}"):
                if f.split(".")[0] in ids:
                    n[("summaries: " if sub else "spans: ") + KIND.get(f.split(".")[-1], f.split(".")[-1])] += os.path.getsize(f"{db}/{sub}{f}")
    else:
        for d, _, fs in os.walk(db):
            for f in fs:
                if f.endswith(".parquet") and "/.spurdb" not in d and "compact" not in name:
                    m = pq.ParquetFile(os.path.join(d, f)).metadata
                    n["files"] += 1
                    for g in range(m.num_row_groups):
                        for c in range(m.num_columns):
                            x = m.row_group(g).column(c)
                            n[x.path_in_schema.split(".")[0]] += x.total_compressed_size
    if n:
        out[name] = {"sum_mb": round(sum(v for k, v in n.items() if k != "files") / 1e6, 1), "mb": {k: round(v / 1e6, 1) for k, v in n.most_common() if k != "files" and v > 1e5}, "files": n.get("files")}
print(json.dumps(out, indent=1))
