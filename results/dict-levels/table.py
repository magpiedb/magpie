"""F73: levels-<set>-on.json -> TABLES.md (bytes; speeds are a direction only). Run: python3 results/dict-levels/table.py"""
import json
import os

HERE = os.path.dirname(os.path.abspath(__file__))
md = []
for s in ("small", "real-wildchat", "real-swe-smith"):
    p = os.path.join(HERE, f"levels-{s}-on.json")
    if not os.path.exists(p):
        continue
    d = json.load(open(p))
    md.append(f"## {s}, pieces on (store {d['store_disk_bytes']:,} bytes; span doc store {d['span_doc_store_bytes']:,})\n")
    md.append(f"Real blocks {d['blocks']:,} ({d['blocks_payload_bytes']:,} bytes unpacked); test blocks {d['test_blocks']:,} ({d['test_payload_bytes']:,} bytes unpacked, {d['test_stored_bytes_as_in_the_store']:,} as stored: the store's own zstd 1.6.0 frames at level 9); train: {d['train_trace_hours']:,} of {d['trace_hours']:,} trace-hours, {d['train_samples']:,} documents, {d['train_sample_bytes']:,} bytes. Plain level 9 here / the store's own frames on the same blocks: {d['plain_level9_vs_the_store']:.4f}.\n")
    md.append("| zstd | dictionary | test bytes | net vs the same level | net vs level 9 (today) | implied whole store | saved | % of store | compress MB/s per CPU s | decompress MB/s per CPU s | training s |")
    md.append("|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|")
    for a in d["arms"]:
        same = f"{100 * a['net_saving_of_plain_same_level']:.2f}%" if "net_saving_of_plain_same_level" in a else "0 (plain)"
        dict_cell = f"{a['dict_bytes']:,}" if a["dict_bytes"] else "none"
        train = f"{a['train_wall_s']:.0f}" if "train_wall_s" in a else ""
        md.append(f"| {a['zstd_level']} | {dict_cell} | {a['test_bytes']:,} | {same} | {100 * a['net_saving_of_plain_level9']:.2f}% | {a['implied_whole_store_bytes']:,} | {a['implied_whole_store_saving_bytes']:,} | {100 * a['implied_whole_store_saving_of_store']:.2f}% | {a['compress_mb_per_cpu_s']:.0f} | {a['decompress_mb_per_cpu_s']:.0f} | {train} |")
    md.append("")
open(os.path.join(HERE, "TABLES.md"), "w").write("\n".join(md) + "\n")
print("\n".join(md))
