"""F180: the runs of each file of run.sh: passes, the two peaks and their difference (MiB, counted), merge starts."""
import json
import re
import sys

for path in sys.argv[1:]:
    runs, cur = [], None
    for line in open(path):
        if line.startswith("run "):
            cur = {"rc": int(line.split("rc=")[1]), "open": {}}
            runs.append(cur)
        m = re.search(r"log of (\d+) MiB: (\{.*\})", line)
        if m and cur is not None:
            cur["open"][int(m.group(1))] = json.loads(m.group(2))
    deltas = [r["open"][32]["peak_counted_mb"] - r["open"][8]["peak_counted_mb"] for r in runs if len(r["open"]) == 2]
    merges = sorted({json.dumps([r["open"][mb].get("merges_started") for mb in (8, 32)]) for r in runs if len(r["open"]) == 2})
    commits = sorted({json.dumps([r["open"][mb].get("commits") for mb in (8, 32)]) for r in runs if len(r["open"]) == 2})
    # A pass needs both opens measured, not only an exit status of 0.
    passed = sum(r["rc"] == 0 and len(r["open"]) == 2 for r in runs)
    span = f"{min(deltas):+.2f} to {max(deltas):+.2f}" if deltas else "none"
    print(f"{path.rsplit('/', 1)[-1]}: {passed} of {len(runs)} passed; 32 MiB minus 8 MiB: {span} MiB; merges [8, 32]: {' '.join(merges)}; commits [8, 32]: {' '.join(commits)}")
