#!/usr/bin/env python3
"""The machine minutes of ci.yml for the last pull request runs, with the path lists of a commit and with those of now.

    python3 replay.py <commit of the old lists> [runs, default 200]       needs `gh`

Each green `pull_request` run of ci.yml counts its jobs at their median time over the green runs that ran every job.
The files are those of the whole pull request (what ci-changes.py compares), at its last push."""
import collections, importlib.util, json, statistics, subprocess, sys, tempfile
from datetime import datetime
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
sh = lambda *a: subprocess.run(a, check=True, capture_output=True, text=True, cwd=ROOT).stdout


def rule(text):
    with tempfile.NamedTemporaryFile("w", suffix=".py") as f:
        f.write(text), f.flush()
        spec = importlib.util.spec_from_file_location("rule", f.name)
        m = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(m)
    return lambda files: {"bindings": m.affected(files)["engine"], **m.affected(files)}


old, new = rule(sh("git", "show", sys.argv[1] + ":.github/ci-changes.py")), rule((ROOT / ".github/ci-changes.py").read_text())
runs = json.loads(sh("gh", "run", "list", "--workflow", "ci", "--event", "pull_request", "--status", "success", "--limit", (sys.argv[2:] or ["200"])[0], "--json", "databaseId,headBranch"))
prs = {p["headRefName"]: p for p in json.loads(sh("gh", "pr", "list", "--state", "all", "--limit", "200", "--json", "number,headRefName,files"))}
minutes, seen = collections.defaultdict(list), []
for r in runs:
    jobs = json.loads(sh("gh", "api", f"repos/{{owner}}/{{repo}}/actions/runs/{r['databaseId']}/jobs?per_page=100"))["jobs"]
    t = {j["name"]: (datetime.fromisoformat(j["completed_at"]) - datetime.fromisoformat(j["started_at"])).total_seconds() / 60 for j in jobs if j["conclusion"] == "success"}
    if "core (model_1)" in t and "server (1)" in t:  # today's jobs, and nothing was left out
        for n, m in t.items():
            minutes[n].append(m)
    seen.append(r)
median = {n: statistics.median(m) for n, m in minutes.items()}
AREA = lambda n: "server" if n.startswith(("server", "s3", "viewer", "e2e")) else "bindings" if n == "bindings_and_bench" else "always" if n in ("changes", "packages_pack") else "engine"
cost = lambda a: sum(m for n, m in median.items() if AREA(n) == "always" or a[AREA(n)])
total, changed, rows = [0, 0], 0, collections.Counter()
for r in seen:
    p = prs.get(r["headBranch"])
    if not p:
        continue
    files = [f["path"] for f in p["files"]]
    a, b = old(files), new(files)
    total[0] += cost(a); total[1] += cost(b); changed += a != b
    rows[p["number"], round(cost(a)), round(cost(b))] += 1
print(f"one run with every job: {cost(dict(engine=1, server=1, bindings=1)):.0f} machine minutes (sum of the medians of {len(next(iter(minutes.values())))} runs)")
print(f"{sum(rows.values())} green runs: {total[0]:.0f} -> {total[1]:.0f} machine minutes ({100 * (total[1] / total[0] - 1):.0f}%), {changed} runs have fewer jobs")
print("pull request, runs, minutes per run before, after")
for (n, a, b), k in sorted(rows.items()):
    print(f"#{n:<4} {k:3} {a:5} {b:5}")
