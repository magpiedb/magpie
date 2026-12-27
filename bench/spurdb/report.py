#!/usr/bin/env python3
"""Tables from the result files of bench.py: report.py <results folder>. Prints markdown, and nothing that is not in a
file. The last column is one Magpie against the better of the two SpurDB formats of that row: in the tables of a release
the default (pieces on, D710), in the tables of F145 pieces off (the default of Magpie 0.1.0). A
tie is a difference under 10%. Several passes of one load: the median. A question with several right ways to ask it: the
fastest right one (report.py <folder> sql prints each way, its SQL and its time)."""
import glob, json, os, re, statistics, sys

D = sys.argv[1]
release = sys.argv[3] if len(sys.argv) == 4 and sys.argv[2] == "release" else None
R = []
for p in sorted(glob.glob(f"{D}/**/*.json", recursive=True)):
    if release and os.path.basename(os.path.dirname(p)) not in ("magpie", release):
        continue
    if not release and any(x in p for x in ("/smoke/", "/not-valid/", "/profile-load/")):
        continue
    try:
        r = json.load(open(p))
    except ValueError:
        continue
    if isinstance(r, dict) and "step" in r and "unix" in r:
        r["file"] = os.path.relpath(p, D)
        R.append(r)
R.sort(key=lambda r: r["unix"])

NAMES = {"trace_by_id": "One whole trace by id", "count_rare_word": "Count of the spans with a rare word", "newest50_common_word": "50 newest spans with a common word",
         "count_phrase": "Count of an exact phrase", "newest50_traces_of_user": "50 newest traces of one user", "tokens_per_model": "Tokens per model, last day",
         "traces_failed_tool_and_model": "Traces: a tool failed and a given model ran", "count_common_tool_since": "Count of tool calls with a common word, last day"}


def get(step, engine, data):
    return [r for r in R if r["step"] == step and r["engine"] == engine and r["data"] == data]


med = lambda v: statistics.median(v) if v else None


def num(x, d=1):
    return "-" if x is None else x if isinstance(x, str) else f"{x:,.{d}f}"


def ms(x):
    return "-" if x is None else x if isinstance(x, str) else f"{x:,.0f}" if x >= 100 else f"{x:.1f}" if x >= 10 else f"{x:.2f}"


def verdict(magpie, spur, high_is_good):
    spur = [x for x in spur if x and not isinstance(x, str)]
    if not magpie or isinstance(magpie, str) or not spur:
        return "-"
    s = max(spur) if high_is_good else min(spur)
    k = magpie / s if high_is_good else s / magpie
    if 1 / 1.1 < k < 1.1:
        return "tie"
    n = lambda x: f"{x:,.0f}" if x >= 10 else f"{x:.1f}"
    return f"win, {n(k)}x" if k > 1 else f"**loss, {n(1 / k)}x**"


def passes(step, e, data):
    """The passes of an engine with its best number of connections: the group of passes with the best median rate."""
    g = {}
    for r in R:
        if r["step"] == step and r["data"] == data and re.sub(r"\+(conns\d+|steady|pass2)", "", r["engine"]) == e:
            if step == "load" or (r["send"].get("steady") or {}).get("seconds", 0) >= 290:
                g.setdefault(r["send"]["conns"], []).append(r)
    return max(g.values(), key=lambda v: med([r["send"]["mb_per_s"] for r in v]), default=[])


def loads(e, data, fn):
    return med([x for x in (fn(r) for r in passes("load", e, data)) if x is not None])


def steady(e, data):
    return med([r["send"]["steady"]["mb_per_s"] for r in passes("steady", e, data)])


def counted(e, data):
    """Every accepted span of the steady loads was found after them."""
    return all((r.get("found") or {}).get("ok") for r in passes("steady", e, data))


def question(e, data, q, kind, step="queries"):
    """(median, p95) of the fastest right way to ask a question. In step "queries" the ways of SpurDB through its view
    `traces_latest` count too, in step "queries!" they do not."""
    recs = []
    for s in (step, "queries-latest") if step == "queries" else (step.rstrip("!"),):
        rs = [r for r in get(s, e, data) if q in r["queries"]]
        recs += rs[-1]["queries"][q] if rs else []
    ok = [(x[kind]["median_ms"], x[kind]["p95_ms"]) for x in recs if x["ok"] and x.get(kind) and "median_ms" in x[kind]]
    return min(ok) if ok else "FAIL" if recs and not any(x["ok"] for x in recs) else None


def rows(title, cols, cells, data, spur, magpie, load=True, against="Magpie"):
    """cols: column titles; cells: an engine (or (engine, step of the questions)) per column; spur, magpie: the columns of the last column."""
    eng = [c if isinstance(c, tuple) else (c, "queries") for c in cells]
    notes = []
    print(f"\n{title}\n\n| | " + " | ".join(cols) + f" | {against} against SpurDB |\n|---|" + "---:|" * len(cols) + "---|")

    def row(name, fn, fmt, high):
        v = [fn(*e) for e in eng]
        if any(x is not None for x in v):
            m = [x[0] if isinstance(x, tuple) else x for x in v]
            print(f"| {name} | " + " | ".join(fmt(x) for x in v) + " | " + (verdict(m[magpie], [m[i] for i in spur], high) if high is not None else "") + " |")

    first = lambda g: (lambda e, s: g(e) if load and s == "queries" else None)
    row("Load, MB/s of OTLP", first(lambda e: loads(e, data, lambda r: r["send"]["mb_per_s"])), num, True)
    row("Load, spans/s", first(lambda e: loads(e, data, lambda r: r["send"]["spans_per_s"])), lambda x: num(x, 0), True)
    row("Steady load of 300 s, MB/s", first(lambda e: steady(e, data)), num, True)
    for c, (e, _) in zip(cols, eng):
        if not counted(e, data):
            notes.append(f"The rows of the steady load of {c} could not be counted after it: that rate is NOT checked.")
    row("First request until every span is found, s", first(lambda e: loads(e, data, lambda r: r.get("seconds_until_all_found"))), num, False)
    row("Connections (the best tried)", first(lambda e: loads(e, data, lambda r: r["send"]["conns"])), lambda x: num(x, 0), None)
    row("CPUs used during the load", first(lambda e: loads(e, data, lambda r: (r["during_send"] or {}).get("mean_cpus"))), lambda x: num(x, 2), None)
    row("CPU seconds per GB of OTLP", first(lambda e: loads(e, data, lambda r: r["until_quiet"]["cpu_seconds"] / r["send"]["bytes"] * 1e9 if r.get("until_quiet") else None)), num, False)
    row("Written to the disk until quiet, MB", first(lambda e: loads(e, data, lambda r: r["until_quiet"].get("disk_written_mb") if r.get("until_quiet") else None)), lambda x: num(x, 0), False if "@local" in eng[0][0] else None)
    row("Peak memory of the process alone, MB", first(lambda e: loads(e, data, lambda r: r["until_quiet"]["anon_max_mb"] if r.get("until_quiet") else None)), lambda x: num(x, 0), False)
    row("Peak memory with its files in the page cache, MB", first(lambda e: loads(e, data, lambda r: r["until_quiet"]["memory_current_max_mb"] if r.get("until_quiet") else None)), lambda x: num(x, 0), False)
    row("Live bytes at rest, MB", first(lambda e: loads(e, data, lambda r: r["disk"]["live_bytes"] / 1e6 if r["disk"].get("live_bytes") else None)), num, False)
    row("All bytes at rest, MB", first(lambda e: loads(e, data, lambda r: r["disk"]["file_bytes"] / 1e6)), num, False)
    qs = []
    for e, s in eng:
        for r in get(s.rstrip("!"), e, data):
            qs += [q for q in r["queries"] if q not in qs]
    for kind in ("warm", "cold"):
        for q in qs:
            row(f"{NAMES.get(q, q)}, {kind}", lambda e, s: question(e, data, q, kind, s), lambda x: f"{ms(x[0])} / {ms(x[1])}" if isinstance(x, tuple) else ms(x), False)
    if load and notes:
        print("\n" + "\n".join(notes))


S = ["spurdb-iceberg{}", "spurdb-parquet{}"]
M = ["magpie{}", "magpie+t3{}", "magpie+pieces{}", "magpie+pieces+t2{}"]
MT = ["Magpie", "Magpie, 3 indexing threads", "Magpie, pieces on", "Magpie, pieces on, 2 threads"]


def data_tables():
    for data in ("long", "swe", "heavy"):
        rows(f"### `{data}`: local disk, 4 CPUs", ["SpurDB Iceberg", "SpurDB Parquet"] + MT, [x.format("@local") for x in S + M], data, (0, 1), 2)
    rows("### `long`: S3, 4 CPUs", ["SpurDB Iceberg", "SpurDB Parquet", "Magpie"], [x.format("@s3") for x in S + M[:1]], "long", (0, 1), 2)
    rows("### `long`: local disk, 8 CPUs", ["SpurDB Iceberg", "SpurDB Parquet", "Magpie", "Magpie, 4 indexing threads", "Magpie, 6 indexing threads", "Magpie, pieces on", "Magpie, pieces on, 4 threads"],
         [x.format("+c8@local") for x in S] + ["magpie+c8@local", "magpie+t4+c8@local", "magpie+t6+c8@local", "magpie+pieces+c8@local", "magpie+pieces+t4+c8@local"], "long", (0, 1), 2)
    i = "spurdb-iceberg@local"
    rows("### `long`: the questions after a compaction of the Iceberg table, local disk, 4 CPUs", ["Iceberg, as loaded", "Iceberg, compacted by Spark", "Iceberg, compacted and sorted by trace id", "Iceberg, `traces_latest`", "Magpie"],
         [(i, "queries!"), (i, "queries-compacted"), (i, "queries-sorted"), (i, "queries-latest"), ("magpie@local", "queries")], "long", (0, 1, 2, 3), 4, load=False)


def small_tables():
    print("\n### Every load: the engine, its setting, the rate (median of the passes)\n\n| Engine and setting | Data | Connections | MB/s | CPUs used | Passes |\n|---|---|---:|---:|---:|---:|")
    seen = []
    for r in R:
        k = (r["engine"], r["data"])
        if r["step"] in ("load", "steady") and k not in seen:
            seen.append(k)
            rs = [x for x in R if x["step"] == r["step"] and (x["engine"], x["data"]) == k]
            print(f"| `{k[0]}`{' (steady)' if r['step'] == 'steady' else ''} | {k[1]} | {r['send']['conns']} | {num(med([x['send']['mb_per_s'] for x in rs]))} | {num(med([(x['during_send'] or {}).get('mean_cpus', 0) for x in rs]), 2)} | {len(rs)} |")
    print("\n### SIGKILL 10 times during a load\n\n| Engine | Offered MB/s | Spans accepted | Accepted and not found | Rows stored more than once | Rows in the table with one row per span | Start after a kill, s (least to most) |\n|---|---:|---:|---:|---:|---:|---|")
    for r in R:
        if r["step"] == "kills":
            print(f"| `{r['engine']}` | {r['send']['offered_mbps'] or 'full speed'} | {r['spans_accepted']:,} | {r['accepted_and_not_found']} | {r['rows_more_than_once']:,} | {r['rows_of_the_table_with_one_row_per_span']:,} | {min(r['restart_seconds']):.2f} to {max(r['restart_seconds']):.2f} |")
    print("\n### Time from the 200 until the span is found (20 spans, one at a time)\n\n| Engine | Load beside it | Request until the 200, median ms | Found after the 200, median ms | p95 ms | Sum of the two medians, ms |\n|---|---|---:|---:|---:|---:|")
    for r in R:
        if r["step"].startswith("visible"):
            a, b = r["until_200_ms"], r["found_after_the_200_ms"]
            x = f" (refused after {a['runs']} spans)" if r.get("refused") else ""
            print(f"| `{r['engine']}` | {str(r['offered_mbps']) + ' MB/s' if r['offered_mbps'] else 'none'}{x} | {ms(a['median_ms'])} | {ms(b['median_ms'])} | {ms(b['p95_ms'])} | {ms(a['median_ms'] + b['median_ms'])} |")


def sql():
    for r in R:
        if r["step"].startswith("queries"):
            print(f"\n## {r['file']}")
            for q, recs in r["queries"].items():
                for x in recs:
                    w, c = x.get("warm") or {}, x.get("cold") or {}
                    print(f"\n- {NAMES.get(q, q)}, {x['how']}: {'right' if x['ok'] else 'FAIL: ' + x.get('why', '')[:200]}; warm {ms(w.get('median_ms'))} / {ms(w.get('p95_ms'))} ms, {w.get('runs', 0)} runs; cold {ms(c.get('median_ms'))} / {ms(c.get('p95_ms'))} ms, {c.get('runs', 0)} runs\n  `{x['sql'] if 'sql' in x else json.dumps(x['request'])}`")


if release:
    ON = "Magpie (default, pieces on)"
    # Only the unmodified public binaries. Never pool versions or include the patched thread columns.
    for data in ("long", "swe", "heavy"):
        rows(f"### `{data}` local disk, 4 CPUs", ["SpurDB Iceberg", "SpurDB Parquet", "Magpie, pieces off", ON],
             [x.format("@local") for x in S + M[::2]], data, (0, 1), 3, against="Default Magpie")
    rows("### `long` S3, 4 CPUs", ["SpurDB Iceberg", "SpurDB Parquet", ON],
         [x.format("@s3") for x in S + M[2:3]], "long", (0, 1), 2, against="Default Magpie")
    rows("### `long` local disk, 8 CPUs", ["SpurDB Iceberg", "SpurDB Parquet", "Magpie, pieces off", ON],
         [x.format("+c8@local") for x in S + M[::2]], "long", (0, 1), 3, against="Default Magpie")
elif len(sys.argv) > 2:
    sql()
else:
    data_tables()
    small_tables()
