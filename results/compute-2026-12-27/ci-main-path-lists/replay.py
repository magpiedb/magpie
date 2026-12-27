#!/usr/bin/env python3
"""The machine minutes of ci.yml for the last pushes to main, today (every job) and with the path lists of .github/ci-changes.py.

    python3 replay.py [pushes, default 60]     needs `gh` and the history of main

The minutes of a job are its medians in ../ci-path-lists/replay.txt's method: the green runs of a pull request with every job."""
import collections, importlib.util, json, statistics, subprocess, sys
from datetime import datetime
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
sh = lambda *a: subprocess.run(a, check=True, capture_output=True, text=True, cwd=ROOT).stdout
spec = importlib.util.spec_from_file_location("rule", ROOT / ".github/ci-changes.py")
rule = importlib.util.module_from_spec(spec); spec.loader.exec_module(rule)
runs = json.loads(sh("gh", "run", "list", "--workflow", "ci", "--event", "push", "--branch", "main", "--limit", (sys.argv[1:] or ["60"])[0], "--json", "databaseId,headSha,createdAt,conclusion"))
runs.sort(key=lambda r: r["createdAt"])
minutes = collections.defaultdict(list)
for r in runs:
    jobs = json.loads(sh("gh", "api", f"repos/{{owner}}/{{repo}}/actions/runs/{r['databaseId']}/jobs?per_page=100"))["jobs"]
    t = {j["name"]: (datetime.fromisoformat(j["completed_at"]) - datetime.fromisoformat(j["started_at"])).total_seconds() / 60 for j in jobs if j["conclusion"] == "success"}
    if "core (model_1)" in t and "server (1)" in t:
        for n, m in t.items():
            minutes[n].append(m)
median = {n: statistics.median(m) for n, m in minutes.items()}
AREA = lambda n: "server" if n.startswith(("server", "s3", "viewer", "e2e")) else "bindings" if n == "bindings_and_bench" else "always" if n in ("changes", "packages_pack") else "engine"
cost = lambda a: sum(m for n, m in median.items() if AREA(n) == "always" or a[AREA(n)])
old, new, rows = 0, 0, []
for a, b in zip(runs, runs[1:]):  # the commit of the push before is the `before` of this one
    files = sh("git", "diff", "--name-only", "--no-renames", a["headSha"], b["headSha"]).split()
    every, now = cost(dict(engine=1, server=1, bindings=1)), cost(rule.affected(files))
    old += every; new += now
    rows.append((b["createdAt"], b["headSha"][:8], len(files), round(every), round(now)))
print(f"{len(rows)} pushes to main: {old:.0f} -> {new:.0f} machine minutes ({100 * (new / old - 1):.0f}%), {sum(r[4] < r[3] for r in rows)} have fewer jobs")
print("time, commit, changed files, minutes today, minutes with the lists")
for r in rows:
    print(*r)
