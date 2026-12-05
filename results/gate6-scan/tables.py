#!/usr/bin/env python3
"""Gate 6 step 4 (ANU-72): the tables of docs/gate6/scan-findings.md, made from the raw files of this folder
(`peaks.json`, `real-stores.json`, `planted-bugs.jsonl`, `logs/`). Prints markdown; changes no file.

Usage: python3 results/gate6-scan/tables.py"""
import json, os, re

here = os.path.dirname(os.path.abspath(__file__))


def n(x):
    return f"{x:,}"


peaks = json.load(open(os.path.join(here, "peaks.json")))
print("## peaks.json\n")
print("| Kind of text | Text with a pointer | Streaming: first count | second | reserved at most | Scan of today |")
print("|---|---|---|---|---|---|")
most_outside = (0, "")
for k in peaks["kinds"]:
    s = k["streaming_scan"]
    today = k["scan_of_today_peak_bytes"]
    bold = "**" if k["scan_of_today_over_the_budget"] else ""
    print(f"| {k['kind']} | {k['text_bytes_with_a_pointer'] / 1e6:.2f} MB | {n(s['peak_bytes_first_count'])} | {n(s['peak_bytes_second_count'])} | {n(s['reserved_at_most'])} | {bold + n(today) + bold if today else 'not run'} |")
    most_outside = max(most_outside, (s["in_use_outside_the_workspace"], k["kind"]))
print(f"\nbudget {n(peaks['budget_bytes'])}; the most in use outside the workspace: {n(most_outside[0])} ({most_outside[1]})")
for k in peaks["kinds"]:
    small = k["streaming_scan_workspace_12_MiB"]
    if small:
        print(f"with a workspace of 12 MiB, {k['kind']}: {n(small['peak_bytes'])} in use, {n(small['reserved_at_most'])} reserved, {small['counts']['documents read as a stream (their block had no room)']} documents read as a stream")

real = json.load(open(os.path.join(here, "real-stores.json")))
print("\n## real-stores.json\n")
print("| Store | Spans, segments | Texts with a pointer read by one query | Queries with the same documents and the same texts read | Streaming scan: bytes in use at the peak (least, middle, most) | reserved at most | Scan of today: peak | CPU seconds of the queries: streaming, today |")
print("|---|---|---|---|---|---|---|---|")
for s in real["stores"]:
    qs = s["queries"]
    peak = sorted(q["streaming_scan"]["peak_bytes"] for q in qs)
    today = sorted(q["scan_of_today"]["peak_bytes"] for q in qs)
    same = sum(q["result"].startswith("the same documents") for q in qs)
    assert len({q["texts_read"] for q in qs}) == 1
    print(f"| `{s['store']}` | {n(s['spans'])}, {s['segments']} | {n(qs[0]['texts_read'])} ({n(qs[0]['text_bytes_read'])} bytes) | {same} of {len(qs)} | {n(peak[0])} / {n(peak[len(peak) // 2])} / {n(peak[-1])} | {n(max(q['streaming_scan']['reserved_at_most'] for q in qs))} | {n(today[0])} to {n(today[-1])} | {sum(q['streaming_scan']['cpu_seconds'] for q in qs):.1f}, {sum(q['scan_of_today']['cpu_seconds'] for q in qs):.1f} |")
for s in real["stores"]:
    qs = s["queries"]
    outside = sorted(q["streaming_scan"]["peak_bytes"] - q["streaming_scan"]["reserved_at_most"] for q in qs)
    big = max(qs, key=lambda q: q["streaming_scan"]["peak_bytes"])
    fast = sum(q["count_of_the_fast_search_of_the_store"] == q["spans_found"] for q in qs)
    print(f"{s['store']}: in use over the reservation {n(outside[0])} to {n(outside[-1])}; the most: {big['query']} ({n(big['spans_found'])} spans, {n(big['streaming_scan']['peak_bytes'])} in use, {n(big['streaming_scan']['reserved_at_most'])} reserved); the count of the store's own search is the same for {fast} of {len(qs)}")

rows = [json.loads(line) for line in open(os.path.join(here, "planted-bugs.jsonl"))]
print("\n## planted-bugs.jsonl\n")
print(f"{len(rows)} bugs, {sum(r['caught'] for r in rows)} caught, at {sorted({r['code_at'] for r in rows})}")
by = {}
for r in rows:
    for run in r["caught_by"]:
        by.setdefault(run, []).append(r["n"])
for run, bugs in sorted(by.items()):
    print(f"  {run}: {sorted(bugs)}")
print("  not caught:", [r["n"] for r in rows if not r["caught"]])
print("  caught after a run that passed:", [(r["n"], r["runs_that_passed_before"]) for r in rows if r["runs_that_passed_before"]])

print("\n## logs/\n")
logs = [os.path.join(d, f)[len(here) + 6:] for d, _, fs in os.walk(os.path.join(here, "logs")) for f in fs]
for name in sorted(logs):
    text = open(os.path.join(here, "logs", name)).read()
    results = re.findall(r"test result: \w+\. (\d+) passed; (\d+) failed; (\d+) ignored", text)
    code = re.findall(r"^exit=(\d+)", text, re.M)
    print(f"{name}: {sum(int(r[0]) for r in results)} passed, {sum(int(r[1]) for r in results)} failed, {sum(int(r[2]) for r in results)} ignored; exit {code[-1] if code else '?'}")
    for line in re.findall(r"^test (\S+) \.\.\. FAILED", text, re.M):
        print(f"    FAILED {line}")
