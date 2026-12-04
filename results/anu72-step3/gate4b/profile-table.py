#!/usr/bin/env python3
"""ANU-72 gate 4b, the cause of F77: where the time of one query goes, from the call graph of `sample <pid> 25`
taken while `tests/real_search.rs` `profile` counts the filters of one kind again and again in one warm process.

Each sample of a frame's own time goes to the category of the NEAREST frame above it (itself first) whose name
matches a category; allocation, copies and the like match none, so they go to their caller. The samples of threads
that wait (`__psynch_cvwait`, ...) are left out. Names only: no text of a data set is in a call graph.

Usage: profile-table.py <sample file> [<mean us of one count>]  ->  a line for each category: share, us of a query.
"""
import re, sys

# In order: the first category whose pattern is in the name of a frame wins for that frame (the specific ones first:
# a method of `FastWeight` such as `holds` has both names in it).
CATEGORIES = [
    ("allowance bookkeeping (Tank, Meter, Fuel)", ["4Tank", "5Meter", "4Fuel", "prim3pay", "fuel_log"]),
    ("positions file: CompositeFile, the head of a positions range", ["pos_blocks", "CompositeFile", "8open_read"]),
    ("column opens (finding a column by name in the columnar, its codec, its dictionary)", ["cols_of", "ColumnarReader", "read_columns", "RangeSSTable", "FastFieldReaders", "DynamicColumnHandle", "open_u64", "open_str", "load_u64_based", "column_values", "ColumnIndex", "Dictionary4open", "SSTableIndex", "optional_index", "multivalued_index"]),
    ("trace id text (TEXT, KEYS: ord_to_str, the stream of a column dictionary)", ["ord_to_str", "ord_to_term", "3Ids", "VoidSSTable"]),
    ("holds: owner map, anchor index, places of owners", ["5holds", "owner_map", "anchor_index", "piece_at", "piece_of", "6places"]),
    ("word-list lookups (term infos, FST)", ["get_term_info", "TermDictionary", "TermInfoStore", "tantivy_fst", "terms3get"]),
    ("cursors: postings and positions decode, seek, walk", ["6Cursor", "SegmentPostings", "BlockSegmentPostings", "PositionReader", "walk_list", "read_postings", "BlockDecoder", "bitpacking"]),
    ("column value reads (values_for_doc, term_ords, first)", ["values_for_doc", "get_val", "term_ords", "5first", "BitUnpacker", "row_ids"]),
    ("the direct path, other (narrow.rs)", ["6narrow"]),
    ("gate 4's whole answer (ScanWeight, FastWeight, cells, B, D)", ["ScanWeight", "FastWeight", "make_cell", "matches_in", "4scan"]),
    ("Tantivy's query machinery (weights, scorers, collectors)", ["tantivy5query", "collector", "Intersection", "TermScorer", "BooleanWeight", "PhraseScorer", "Searcher"]),
    ("magpie: building the query (Store::build, Part::new)", ["5build", "Part3new", "4fast4Part", "ask_scope"]),
    ("the search threads and the loop (count, executor)", ["5count", "magpiedb5query", "Executor", "rayon"]),
]
WAIT = ["__psynch_cvwait", "__semwait_signal", "semaphore_timedwait_trap", "__workq_kernreturn", "mach_msg", "kevent"]


def parse(path):
    """-> list of (depth, count, name), the call graph in order."""
    out, started = [], False
    for line in open(path, errors="replace"):
        if line.startswith("Call graph:"):
            started = True
            continue
        if not started:
            continue
        if not line.strip() or line.startswith("Total number in stack") or line.startswith("Sort by top of stack"):
            if out:
                break
            continue
        m = re.match(r"^([ +!:|]*)(\d+) (.*)$", line.rstrip("\n"))
        if m:
            out.append((len(m.group(1)), int(m.group(2)), m.group(3)))
    return out


def category(name):
    for i, (_, pats) in enumerate(CATEGORIES):
        if any(p in name for p in pats):
            return i
    return None


def main():
    nodes = parse(sys.argv[1])
    mean = float(sys.argv[2]) if len(sys.argv) > 2 else None
    totals = [0] * (len(CATEGORIES) + 1)
    waits = 0
    stack = []  # (depth, count, name, child sum, index)
    selfs = []

    def close(node):
        depth, count, name, child, path = node
        selfs.append((count - child, path))

    for depth, count, name in nodes:
        while stack and stack[-1][0] >= depth:
            close(stack.pop())
        if stack:
            stack[-1] = (stack[-1][0], stack[-1][1], stack[-1][2], stack[-1][3] + count, stack[-1][4])
        path = (stack[-1][4] if stack else []) + [name]
        stack.append((depth, count, name, 0, path))
    while stack:
        close(stack.pop())
    for own, path in selfs:
        if own <= 0:
            continue
        if any(w in path[-1] for w in WAIT):
            waits += own
            continue
        c = None
        for name in reversed(path):
            c = category(name)
            if c is not None:
                break
        totals[len(CATEGORIES) if c is None else c] += own
    busy = sum(totals)
    print(f"samples of work: {busy} (left out, waiting threads: {waits})")
    for i, n in enumerate(totals):
        name = CATEGORIES[i][0] if i < len(CATEGORIES) else "other (allocation, the thread start, ...)"
        if n:
            us = f"  {mean * n / busy:8.1f} us" if mean else ""
            print(f"{100 * n / busy:6.1f}%{us}  {name}")


main()
