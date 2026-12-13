#!/usr/bin/env python3
"""Prints the tables of F-U-3 from the raw lines of this folder: python3 results/anu118-finish/table.py [folder]"""
import json, os, statistics as st, sys

d = sys.argv[1] if len(sys.argv) > 1 else os.path.dirname(os.path.abspath(__file__))
def rows(name):
    p = os.path.join(d, name)
    return [json.loads(l) for l in open(p)] if os.path.exists(p) else []
med = lambda v: st.median(v)
gb = lambda b: f"{b / 1e9:.2f}"

def upgrades(lines, key):
    groups = {}
    for r in lines:
        groups.setdefault(key(r), []).append(r)
    for k, g in groups.items():
        walls = sorted(r["wall_s"] for r in g)
        assert all(r["rc"] == 0 for r in g), k
        right = {r.get("queries_right_of_8") for r in g}
        new_files = max(r["disk_peak"] - r["disk_before"] for r in g)
        need = g[0].get("need_bytes")
        print("| " + " | ".join([*map(str, k), str(len(g)), f"{med(walls):.1f} ({walls[0]:.1f} to {walls[-1]:.1f})", gb(g[0]["disk_before"]), gb(new_files),
              gb(need) if need else "-", gb(med([r["peak_anon_bytes"] for r in g])), f"{med([r['user_s'] + r['sys_s'] for r in g]):.0f}", "/".join(map(str, right))]) + " |")

print("| set | program | runs | seconds (median, range) | store GB | most new GB on the disk | asked free GB | peak memory GB | CPU s | queries right of 8 |\n|---|---|---|---|---|---|---|---|---|---|")
upgrades([r for r in rows("upgrades.jsonl") if r["label"][0] in "rm"], lambda r: (r["set"], r["bin"]))
print("\nheld to some CPUs:")
upgrades(rows("cpus.jsonl"), lambda r: (r["set"], r["bin"], r["label"]))
print("\nthreads of the walk:")
upgrades([r for r in rows("tune.jsonl") or [r for r in rows("upgrades.jsonl") if r["env"]]], lambda r: (r["set"], r["env"]))
print("\nnormal loads:")
for r in rows("loads.jsonl"):
    print(f"| {r['set']} | {r.get('bin', 'new')} | {r['wall_s']:.1f} s | {gb(r['peak_anon_bytes'])} GB |")
print("\na server with --upgrade auto:")
for r in rows("auto.jsonl"):
    print(f"| {r['set']} | {r['bin']} | first answer {r['first_answer_s']} s ({r['first_status']}) | ready {r['ready_s']} s | writes refused {r['writes_refused']} | steps {r['step_began_s']} |")
print("\nin a container (a limit on the memory, no swap):")
for r in rows("containers.jsonl"):
    print(f"| {r['set']} | {r['bin']} | {r['label'][4:]} | exit {r['rc']} | {r['wall_s']:.1f} s | {gb(r['peak_anon_bytes'])} GB |")
print("\nthe large store:")
for r in rows("undo.jsonl"):
    print(f"| {r['what']} | {r.get('bin', 'new')} | exit {r['rc']} | {r['wall_s']} s |")
