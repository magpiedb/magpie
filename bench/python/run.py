# The 8 queries of bench/SPEC.md through the Python package (bindings/python), checked against truth.json in the same
# way as bench/node/run.mjs and bench/magpie/src/main.rs: same store settings, same API call per query, same checks.
#   bindings/python/.venv/bin/python bench/python/run.py <dev|small|heavy>
# Needs `maturin develop --release` in bindings/python and `node bench/gen.mjs <profile>`. Ingests into
# bench/python/index-<profile>, runs the queries in a new process (SPEC.md protocol), deletes the store. Exit 1 on a
# wrong answer. Prints times but writes nothing to results/.
import json
import os
import shutil
import subprocess
import sys
import time

from magpiedb import Store

sys.path.insert(0, os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
import fair  # noqa: E402  the Q4 value check (bench/fair.py)

HERE = os.path.dirname(os.path.abspath(__file__))
# bench/magpie variant zstd: core defaults, except no write log and no commit timer (the harness commits).
# PIECES=1 as in bench/magpie/run.sh: said here, never the default of the package.
PIECES = os.environ.get("PIECES") or "0"
if PIECES not in ("0", "1"):
    sys.exit(f"PIECES must be 0 or 1, not {PIECES}")
OPTS = dict(durability="none", commit_interval=None, pieces=PIECES == "1")
COMMIT_EVERY_BYTES = 64 << 20
BATCH = 1000
RUNS = 8


def to_span(i):
    return {"traceId": i["traceId"], "spanId": i["spanId"], "parentSpanId": i["parentSpanId"], "name": i["name"], "kind": i["spanType"],
            "model": i["model"], "userId": i["userId"], "startedAt": i["startedAt"], "endedAt": i["endedAt"], "inputTokens": i["inputTokens"],
            "outputTokens": i["outputTokens"], "error": i["error"], "input": i["input"], "output": i["output"]}


def ingest(data, store_dir):
    shutil.rmtree(store_dir, ignore_errors=True)
    t0 = time.perf_counter()
    store = Store.open(store_dir, **OPTS)
    batch, spans, commits, uncommitted = [], 0, 0, 0
    # Binary lines: split on b"\n" only (text mode would also split on a lone "\r").
    with open(os.path.join(data, "spans.ndjson"), "rb") as f:
        for line in f:
            if not line.strip():
                continue
            uncommitted += len(line)
            batch.append(to_span(json.loads(line)))
            if len(batch) == BATCH:
                spans += store.write(batch)
                batch = []
                if uncommitted >= COMMIT_EVERY_BYTES:
                    store.commit()
                    commits += 1
                    uncommitted = 0
    spans += store.write(batch)
    store.commit()
    commits += 1
    store.close()  # waits for merges
    print(f"ingest spans={spans} commits={commits} seconds={time.perf_counter() - t0:.3f}", flush=True)


def bench(run, want):
    """RUNS timed runs of `run`; every result is checked against `want`."""
    times, err, got = [], None, None
    for _ in range(RUNS):
        t = time.perf_counter()
        got = run()
        times.append((time.perf_counter() - t) * 1000)
        # `want` is the answer, or a function that checks the answer (None = right, else why it is wrong); outside the timer
        if err is None:
            if callable(want):
                err = want(got)
            elif got != want:
                err = f"MISMATCH got {json.dumps(got)[:400]} want {json.dumps(want)[:400]}"
    warm = sorted(times[1:])
    return {"ok": err is None, "cold": times[0], "warm_median": warm[len(warm) // 2],
            "note": err or ("checked" if callable(want) else json.dumps(got)[:80])}


def query(data, store_dir):
    with open(os.path.join(data, "truth.json"), encoding="utf-8") as f:
        truth = json.load(f)
    q4_ref = fair.load_q4_ref(data)  # the reference of the Q4 value check (bench/q4-ref.mjs), read before any timer
    rare, common, phrase = (truth["needles"][k] for k in ("RARE", "COMMON", "PHRASE"))
    agg_from, q5_user, q7_model = (truth["params"][k] for k in ("AGG_FROM", "Q5_USER", "Q7_MODEL"))
    store = Store.open(store_dir, **OPTS, read_only=True)
    n = store.span_count()
    checks = [("span_count", n == truth["spans"], f"{n} spans in store, truth {truth['spans']}")]

    q = {}
    q["Q1"] = bench(lambda: store.count({"text": {"words": rare}}), truth["q1_rare_spans"])
    q["Q2"] = bench(lambda: [h["spanId"] for h in store.search({"filter": {"text": {"words": common}}, "sort": "newest", "limit": 50})],
                    truth["q2_newest50"])
    q["Q3"] = bench(lambda: store.count({"text": {"phrase": phrase}}), truth["q3_phrase_spans"])
    # Q4: whole spans, input and output decoded in the client. The time is for all traces of the run together.
    q4_chars = 0

    def q4():
        nonlocal q4_chars
        q4_chars, traces = 0, []
        for t in truth["q4_traces"]:
            sp = store.get_trace(t["traceId"])
            q4_chars += sum(len(s["input"]) + len(s["output"]) for s in sp)
            traces.append(sp)
        return traces

    def q4_check(traces):
        # The same check as bench/fair.mjs checkQ4Trace: every span, all 14 values equal to the data (`kind` is spanType).
        for sp, t in zip(traces, truth["q4_traces"]):
            ok, why = fair.check_q4_trace(q4_ref, [{**s, "spanType": s["kind"]} for s in sp], t)
            if not ok:
                return f"MISMATCH {why}"
        return None

    q["Q4"] = bench(q4, q4_check)
    q["Q4"]["note"] += f" ({len(truth['q4_traces'])} traces per run, input+output chars {q4_chars})"
    q["Q5"] = bench(lambda: [t["traceId"] for t in store.find_traces({"filter": {"userId": q5_user}, "limit": 50})["traces"]], truth["q5_newest50"])

    def q6():
        rows = store.aggregate({"filter": {"kind": "model_generation", "from": agg_from}, "groupBy": {"field": "model"}, "metrics": ["totalTokens"]})
        return {("(no model)" if r["key"] is None else r["key"]): r["sums"][0] for r in rows}

    q["Q6"] = bench(q6, truth["q6_tokens_by_model"])

    def q7():
        l = store.find_traces({"anySpan": [{"kind": "tool_call", "hasError": True}, {"kind": "model_generation", "model": q7_model}], "limit": 50})
        return [l["count"], [t["traceId"] for t in l["traces"]]]

    q["Q7"] = bench(q7, [truth["q7_traces"], truth["q7_newest50"]])
    q["Q8"] = bench(lambda: store.count({"text": {"words": common}, "kind": "tool_call", "from": agg_from}), truth["q8_spans"])
    store.close()

    print(f"pieces {OPTS['pieces']}")
    print("times are not results: they count only from a timed run on a quiet machine (AGENTS.md rule 2)")
    for name, ok, note in checks:
        print(f"{name} ok={str(ok).lower()} {note}")
    for k, v in q.items():
        print(f"{k} ok={str(v['ok']).lower()} cold_ms={v['cold']:.3f} warm_median_ms={v['warm_median']:.3f} {v['note']}")
    if not all(c[1] for c in checks) or not all(v["ok"] for v in q.values()):
        print("at least one query returned a wrong answer", file=sys.stderr)
        return 1
    return 0


def main():
    if len(sys.argv) < 2:
        print("usage: python bench/python/run.py <dev|small|heavy>", file=sys.stderr)
        return 2
    profile = sys.argv[1]
    data = os.path.join(HERE, "..", "..", "data", profile)
    store_dir = os.path.join(HERE, f"index-{profile}")
    if sys.argv[2:] == ["query"]:
        return query(data, store_dir)
    try:
        ingest(data, store_dir)
        return subprocess.run([sys.executable, os.path.abspath(__file__), profile, "query"]).returncode
    finally:
        shutil.rmtree(store_dir, ignore_errors=True)


if __name__ == "__main__":
    sys.exit(main())
