"""Summarize each run against the segment counts that its writer actually saw."""
import json
from pathlib import Path
import re

def summarize(label):
    log = Path(__file__).with_name(label + ".txt").read_text()
    rows = re.findall(r"^commit=(\d+) reopen=\w+ segments=(\d+) new=(\d+) pairs=(\d+) probes=(\d+)$", log, re.M)
    rows = [tuple(map(int, row)) for row in rows]
    assert [r[0] for r in rows] == list(range(40))
    assert all(n == 1024 and pairs == segments * n and 0 <= probes <= pairs for _, segments, n, pairs, probes in rows)
    if label == "before":
        assert "missed the 90% target" in log and all(r[3] == r[4] for r in rows)
    else:
        assert "test new_ids_skip_at_least_nine_in_ten_probes_at_each_segment_count ... ok" in log
        assert all(r[4] * 10 <= r[3] for r in rows)
    pairs = sum(r[3] for r in rows)
    probes = sum(r[4] for r in rows)
    worst = max(rows, key=lambda r: r[4] / r[3])
    return dict(new=sum(r[2] for r in rows), commits=len(rows), segments=sorted(set(r[1] for r in rows)),
                pairs=pairs, probes=probes, percent_saved=round(100 * (1 - probes / pairs), 4),
                worst=dict(commit=worst[0], segments=worst[1], pairs=worst[3], probes=worst[4],
                           percent_saved=round(100 * (1 - worst[4] / worst[3]), 4)))

print(json.dumps({key: summarize(key) for key in ("before", "after")}, indent=2))
