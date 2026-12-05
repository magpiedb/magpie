#!/usr/bin/env python3
"""File lengths of Magpie stores, per index and per kind of file (stage 2, F-stage2). Bytes and counts only: no text
of a data set is read or written.

Usage: bytes.py <label>=<store folder> ... > out.json

For each store: every file of the span index (the store folder) and of the traces index (`traces/`), summed by the end
of its name (`idx`, `pos`, `term`, `fast`, `store`, `fieldnorm`, `del`, `json`, other). A packed `.idx` or `.pos` file
(schema 13, magic `MAGPIEPK` ... `MAGPIEPE`, a tail of 52 bytes) is also read by its layout (crates/core/docs/agent-storage.md, "Packed
index files"): its logical length (the bytes Tantivy wrote, what schema 12 stores), its raw and zstd blocks and the
bytes of its head, table and tail. The `wal/` folder, the lock files and `store.json` are counted apart. Only the
files that the last commit names are "live"; the folder total is every file (what `du` and `disk_bytes` see).
"""
import json
import os
import struct
import sys


def kind(name):
    if name.endswith(".del"):
        return "del"
    ext = name.rsplit(".", 1)[-1] if "." in name else ""
    return ext if ext in ("idx", "pos", "term", "fast", "store", "fieldnorm", "json") else "other"


def packed(path):
    with open(path, "rb") as f:
        f.seek(0, 2)
        n = f.tell()
        if n < 68:
            return None
        f.seek(0)
        head = f.read(16)
        f.seek(n - 52)
        tail = f.read(52)
        if head[:8] != b"MAGPIEPK" or tail[44:] != b"MAGPIEPE":
            return None
        logical, blocks, data = struct.unpack("<QQQ", tail[:24])
        level = struct.unpack("<i", tail[32:36])[0]
        f.seek(16 + data)
        table = f.read(12 * blocks)
    raw = sum(1 for i in range(blocks) if struct.unpack("<I", table[12 * i:12 * i + 4])[0] == 0)
    return {"logical": logical, "blocks": blocks, "raw_blocks": raw, "zstd_blocks": blocks - raw, "framing": n - data, "level": level}


def live(folder):
    meta = json.load(open(os.path.join(folder, "meta.json")))
    out = set()
    for s in meta["segments"]:
        sid = s["segment_id"].replace("-", "")
        for ext in ("idx", "pos", "term", "fast", "store", "fieldnorm"):
            out.add(f"{sid}.{ext}")
        if s.get("deletes"):
            out.add(f"{sid}.{s['deletes']['opstamp']}.del")
    return out


def index(folder):
    names = live(folder)
    by = {}
    for e in os.scandir(folder):
        if not e.is_file():
            continue
        k = kind(e.name)
        n = e.stat().st_size
        r = by.setdefault(k, {"files": 0, "bytes": 0, "live_files": 0, "live_bytes": 0})
        r["files"] += 1
        r["bytes"] += n
        if e.name in names or e.name == "meta.json":
            r["live_files"] += 1
            r["live_bytes"] += n
        if k in ("idx", "pos") and e.name in names:
            p = packed(e.path)
            r.setdefault("packed_files", 0)
            r.setdefault("logical_bytes", 0)
            if p is None:
                r["logical_bytes"] += n
                continue
            r["packed_files"] += 1
            for key in ("logical", "blocks", "raw_blocks", "zstd_blocks", "framing"):
                r.setdefault(key if key != "logical" else "logical_bytes", 0)
                r[key if key != "logical" else "logical_bytes"] += p[key]
            r.setdefault("levels", [])
            if p["level"] not in r["levels"]:
                r["levels"].append(p["level"])
    return dict(sorted(by.items()))


def store(path):
    spans, traces = index(path), index(os.path.join(path, "traces"))
    wal = sum(e.stat().st_size for e in os.scandir(os.path.join(path, "wal")) if e.is_file()) if os.path.isdir(os.path.join(path, "wal")) else 0
    total = sum(r["bytes"] for r in spans.values()) + sum(r["bytes"] for r in traces.values())
    live_total = sum(r["live_bytes"] for r in spans.values()) + sum(r["live_bytes"] for r in traces.values())
    both = {}
    for side in (spans, traces):
        for k, r in side.items():
            b = both.setdefault(k, {})
            for key, v in r.items():
                b[key] = sorted(set(b.get(key, [])) | set(v)) if isinstance(v, list) else b.get(key, 0) + v
    meta = json.load(open(os.path.join(path, "meta.json")))
    payload = json.loads(meta["payload"])
    return {
        "schema_version": payload.get("schema_version"),
        "span_segments": len(meta["segments"]),
        "trace_segments": len(json.load(open(os.path.join(path, "traces", "meta.json")))["segments"]),
        "span_docs": sum(s["max_doc"] - (s.get("deletes") or {}).get("num_deleted_docs", 0) for s in meta["segments"]),
        "folder_bytes_both_indexes": total,
        "live_bytes_both_indexes": live_total,
        "wal_bytes": wal,
        "both": dict(sorted(both.items())),
        "spans": spans,
        "traces": traces,
    }


out = {}
for arg in sys.argv[1:]:
    label, path = arg.split("=", 1)
    out[label] = store(path)
json.dump(out, sys.stdout, indent=1, sort_keys=False)
print()
