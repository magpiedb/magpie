#!/usr/bin/env python3
"""ANU-72 gate 4b (F77): the time of `holds` split by its steps, from a call graph of `sample`. Only the samples under
a frame of `FastWeight::holds` count; each sample of a frame's own time goes to the NEAREST frame above it (itself
first) that names a step. Names only, no text of a data set.

Usage: holds-split.py <sample file> [<us of one count>]
"""
import re, sys
sys.path.insert(0, __file__.rsplit("/", 1)[0])
from importlib import util
spec = util.spec_from_file_location("pt", __file__.rsplit("/", 1)[0] + "/profile-table.py")

# The steps of `holds`: the nearest of these frames above a sample (itself first) names its step.
STEPS = [
    ("owner map: the trace's list in each segment, the hour, the own runs, the sort", "owner_map"),
    ("anchor index: the places of the anchor in each owner, their pieces, the sort", "anchor_index"),
    ("piece ends of an owner (piece_at: VALUES of o)", "piece_at"),
    ("the owner of a piece (piece_of: a binary search in the map)", "piece_of"),
    ("places of a word in an owner", "6places"),
    ("the walk of holds itself (runs, hits, binary searches)", "5holds"),
]
# Inside a step, what Tantivy or the meter does (the nearest of these, below the step's frame).
INNER = [
    ("positions (Cursor::positions)", ["9positions", "PositionReader"]),
    ("open a cursor (LOOK, the head of positions, OPEN)", ["get_term_info", "read_postings_from_terminfo", "pos_blocks", "Cursor4open", "TermDictionary", "tantivy_fst"]),
    ("seek (Cursor::seek)", ["4seek", "SegmentPostings", "BlockSegmentPostings"]),
    ("column reads (values_for_doc, first)", ["values_for_doc", "5first", "row_ids", "BitUnpacker"]),
    ("the allowance and the room (pay, grow, room_in, map_room)", ["prim3pay", "4Tank", "5Meter", "room_in", "map_room", "work_room", "grow_meter", "search_grow"]),
    ("hash maps (the memos of places, pieces, cursors)", ["hashbrown", "HashMap"]),
    ("allocation", ["malloc", "free", "xzm", "realloc"]),
]


def main():
    exec(open(__file__.rsplit("/", 1)[0] + "/profile-table.py").read().split("\ndef main")[0], globals())
    nodes = parse(sys.argv[1])
    mean = float(sys.argv[2]) if len(sys.argv) > 2 else None
    stack, selfs = [], []
    for depth, count, name in nodes:
        while stack and stack[-1][0] >= depth:
            d, c, n, ch, path = stack.pop()
            selfs.append((c - ch, path))
        if stack:
            stack[-1] = (stack[-1][0], stack[-1][1], stack[-1][2], stack[-1][3] + count, stack[-1][4])
        stack.append((depth, count, name, 0, (stack[-1][4] if stack else []) + [name]))
    while stack:
        d, c, n, ch, path = stack.pop()
        selfs.append((c - ch, path))
    busy = sum(own for own, path in selfs if own > 0 and not any(w in path[-1] for w in WAIT))
    totals = {}
    for own, path in selfs:
        if own <= 0 or not any("5holds" in f for f in path):
            continue
        at = max(i for i, f in enumerate(path) if any(pat in f for _, pat in STEPS))
        step = next(name for name, pat in STEPS if pat in path[at])
        inner = "its own code"
        for f in reversed(path[at + 1:]):
            hit = next((name for name, pats in INNER if any(p in f for p in pats)), None)
            if hit:
                inner = hit
                break
        totals[(step, inner)] = totals.get((step, inner), 0) + own
    h = sum(totals.values())
    print(f"samples under holds: {h} of {busy} samples of work" + (f" ({mean * h / busy:.1f} us of {mean} us)" if mean else ""))
    by_step = {}
    for (step, inner), n in totals.items():
        by_step.setdefault(step, []).append((inner, n))
    for step, items in sorted(by_step.items(), key=lambda x: -sum(n for _, n in x[1])):
        s = sum(n for _, n in items)
        us = f" {mean * s / busy:6.1f} us" if mean else ""
        print(f"{100 * s / h:5.1f}%{us}  {step}")
        for inner, n in sorted(items, key=lambda x: -x[1]):
            if 100 * n / h >= 0.5:
                print(f"        {100 * n / h:5.1f}%{(f' {mean * n / busy:6.1f} us' if mean else '')}  {inner}")


main()
