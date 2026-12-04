#!/usr/bin/env python3
"""Disk step I, part 1: the tables of docs/disk/i-results.md, made from the result files of this folder.

    python3 results/disk-i/table.py     # writes the tables between the marks of docs/disk/i-results.md

Reads equal-<data set>.json (crates/core/tests/idmap_stores.rs), build-memory.json (tests/idmap_memory.rs) and
planted-bugs.jsonl (plant.py). A file that is not there gives the line "NOT MEASURED"."""
import json
import re
from pathlib import Path

HERE = Path(__file__).resolve().parent
DOC = HERE.parents[1] / "docs/disk/i-results.md"
SETS = ["small", "real-wildchat"]


def n(x):
    return f"{x:,}"


def equal():
    found = [(s, json.loads((HERE / f"equal-{s}.json").read_text())) for s in SETS if (HERE / f"equal-{s}.json").exists()]
    if not found:
        return "NOT MEASURED: no `results/disk-i/equal-*.json`."
    rows = ["| | " + " | ".join(s for s, _ in found) + " |", "|---|" + "---:|" * len(found)]

    def row(name, f):
        rows.append(f"| {name} | " + " | ".join(f(d) for _, d in found) + " |")

    row("spans", lambda d: n(d["spans"]))
    row("traces", lambda d: n(d["traces"]))
    row("commits of the load", lambda d: n(d["commits"]))
    for index, title in [("span_index", "span index"), ("traces_index", "traces index")]:
        row(f"**{title}**: segments", lambda d: n(d[index]["segments"]))
        row("documents (deleted ones)", lambda d: f"{n(d[index]['documents'])} ({n(d[index]['deleted_documents'])})")
        for field in ["trace_id", "span_id"]:
            def f(d, key):
                return d[index]["fields"][field][key]
            row(f"`{field}`: ids equal", lambda d: n(f(d, "ids_equal")))
            row(f"`{field}`: (id, document) pairs equal", lambda d: n(f(d, "pairs_equal")))
            row(f"`{field}`: segments by mode (none / one each / lists)", lambda d: f"{f(d, 'segments_empty')} / {f(d, 'segments_unique')} / {f(d, 'segments_lists')}")
            row(f"`{field}`: longest list; lists with a table", lambda d: f"{n(f(d, 'longest_list'))}; {n(f(d, 'lists_with_a_table'))}")
            row(f"`{field}`: bytes of its streams", lambda d: n(f(d, "map_stream_bytes")))
        row("map files, all bytes", lambda d: n(d[index]["map_file_bytes"]))
    row("**`tr_id`**: terms equal to trace ids of type 1", lambda d: n(d["traces_index"]["tr_id_terms_equal"]))
    row("`tr_id`: documents equal", lambda d: n(d["traces_index"]["tr_id_documents_equal"]))
    row("**all map files, bytes**", lambda d: "**" + n(d["span_index"]["map_file_bytes"] + d["traces_index"]["map_file_bytes"]) + "**")
    row("of them `span_id` of spans", lambda d: n(d["span_index"]["fields"]["span_id"]["map_stream_bytes"]))
    row("of them `trace_id` of both indexes", lambda d: n(d["span_index"]["fields"]["trace_id"]["map_stream_bytes"] + d["traces_index"]["fields"]["trace_id"]["map_stream_bytes"]))
    row("scratch files of the builds with 1 MiB", lambda d: n(d["span_index"]["scratch_files_of_the_small_budget"] + d["traces_index"]["scratch_files_of_the_small_budget"]))
    row("every comparison equal", lambda d: "yes" if d["equal"] else "**NO**")
    row("SHA-256 of `spans.ndjson`", lambda d: "`" + d["sha256_of_spans_ndjson"][:16] + "..`")
    return "\n".join(rows)


def memory():
    path = HERE / "build-memory.json"
    if not path.exists():
        return "NOT MEASURED: no `results/disk-i/build-memory.json`."
    d = json.loads(path.read_text())
    rows = ["| case | budget | pairs | peak | % of the budget | largest block | scratch files | scratch bytes at most | map bytes |", "|---|---:|---:|---:|---:|---:|---:|---:|---:|"]
    for r in d["builder_alone"]:
        rows.append(f"| {r['case']} | {n(r['budget_bytes'])} | {n(r['pairs'])} | {n(r['peak_bytes'])} | {100 * r['peak_bytes'] / r['budget_bytes']:.1f}% | {n(r['largest_block_bytes'])} | {n(r['scratch_files'])} | {n(r['scratch_peak_bytes'])} | {n(r['map_bytes'])} |")
    rows += ["", "Through the column file of a segment (the builder AND what Tantivy asks for when it opens the two columns):", "",
             "| budget | documents | pairs | peak | largest block | scratch files | map bytes | column file bytes |", "|---:|---:|---:|---:|---:|---:|---:|---:|"]
    for r in d["through_a_segment"]:
        rows.append(f"| {n(r['budget_bytes'])} | {n(r['documents'])} | {n(r['pairs'])} | {n(r['peak_bytes'])} | {n(r['largest_block_bytes'])} | {n(r['scratch_files'])} | {n(r['map_bytes'])} | {n(r['column_file_bytes'])} |")
    return "\n".join(rows)


def planted():
    path = HERE / "planted-bugs.jsonl"
    if not path.exists():
        return "NOT MEASURED: no `results/disk-i/planted-bugs.jsonl`."
    lines = [json.loads(x) for x in path.read_text().splitlines()]
    bugs = [x for x in lines if x.get("bug")]
    rows = ["| # | bug | caught by |", "|---|---|---|"]
    for b in bugs:
        by = "; ".join(f"`{run}`: " + (", ".join(f"`{t}`" for t in tests) if len(tests) <= 4 else f"{len(tests)} tests (`{tests[0]}`, ..)") for run, tests in b["caught_by"].items())
        rows.append(f"| {b['bug']} | {b['what']} | {by if b['caught'] else '**NOT CAUGHT**'} |")
    clean = [x for x in lines if x.get("bug") == 0]
    ok = all(not any((x.get("failed") or {}).values()) and not x.get("compile_error") for x in clean)
    rows += ["", f"{sum(1 for b in bugs if b['caught'])} of {len(bugs)} caught. The code without a bug passed every run before the first bug and after the last: {'yes' if ok and len(clean) == 2 else '**NO**'}. Commit of the run: `{lines[0]['head'][:7]}`."]
    return "\n".join(rows)


def main():
    text = DOC.read_text()
    for name, make in [("equal", equal), ("memory", memory), ("planted", planted)]:
        block = f"<!-- {name}:begin -->\n{make()}\n<!-- {name}:end -->"
        text, count = re.subn(rf"<!-- {name}:begin -->.*<!-- {name}:end -->", lambda _: block, text, flags=re.S)
        assert count == 1, name
    DOC.write_text(text)


if __name__ == "__main__":
    main()
