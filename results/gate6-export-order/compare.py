#!/usr/bin/env python3
"""Two exports of the same spans (the files of `--example export_order`): do they differ only in the order of spans
with one start time? Prints one JSON object of counts. No text of a data set."""
import json, sys
from collections import Counter

def load(f):
    return [l.rstrip('\n').split('\t') for l in open(f)]

a, b = load(sys.argv[1]), load(sys.argv[2])
ta, tb = [int(x[0]) for x in a], [int(x[0]) for x in b]
mono = lambda t: all(t[i] <= t[i + 1] for i in range(len(t) - 1))
def groups(rows):
    g = {}
    for t, _, h in rows:
        g.setdefault(t, []).append(h)
    return g
ga, gb = groups(a), groups(b)
diff = [i for i in range(min(len(a), len(b))) if a[i][2] != b[i][2]]
print(json.dumps({
    "lines": [len(a), len(b)],
    "time_never_goes_back": [mono(ta), mono(tb)],
    "same_sequence_of_start_times": ta == tb,
    "start_times": len(ga),
    "start_times_with_more_than_one_span": sum(1 for v in ga.values() if len(v) > 1),
    "start_times_whose_set_of_spans_differs": sum(1 for t in ga if Counter(ga[t]) != Counter(gb.get(t, []))),
    "positions_with_another_span": len(diff),
    "start_times_where_the_order_differs": len({a[i][0] for i in diff}),
    "each_of_them_has_more_than_one_span": all(len(ga[a[i][0]]) > 1 for i in diff),
}, indent=1))
