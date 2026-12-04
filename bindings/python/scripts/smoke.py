"""A smoke test of an INSTALLED magpiedb package (a wheel, the sdist, or PyPI after a publish). It opens a new store
in a temporary folder, writes two spans, commits, counts, searches, finds the trace, and checks every answer. Exit 1
on a wrong answer.

    <venv>/bin/python -I bindings/python/scripts/smoke.py

`-I`: the package is imported from the venv, never from this checkout.
"""
import os
import sys
import tempfile
import time

import magpiedb
from magpiedb import Store


def check(what, got, want):
    if got != want:
        sys.exit(f"smoke: {what}: got {got!r}, want {want!r}")


with tempfile.TemporaryDirectory() as d:
    now = int(time.time() * 1000)
    with Store.open(os.path.join(d, "traces")) as store:
        check("write", store.write([
            {"traceId": "t1", "spanId": "s1", "kind": "agent_run", "startedAt": now, "input": "please refund my order"},
            {"traceId": "t1", "spanId": "s2", "parentSpanId": "s1", "kind": "tool_call", "startedAt": now + 1, "error": "timeout"},
        ]), 2)
        store.commit()
        check("count", store.count({"text": {"words": "refund"}}), 1)
        check("search", [r["spanId"] for r in store.search({"filter": {"text": {"phrase": "refund my order"}}, "limit": 10})], ["s1"])
        found = store.find_traces({"anySpan": [{"kind": "tool_call", "hasError": True}], "limit": 10})
        check("find_traces", (found["count"], [t["traceId"] for t in found["traces"]]), (1, ["t1"]))
        check("span_count", store.span_count(), 2)
print(f"smoke: ok (magpiedb from {magpiedb.__file__}, Python {sys.version.split()[0]})")
