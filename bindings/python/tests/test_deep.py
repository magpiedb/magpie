# Very deep JSON in a call of the package (ANU-79): an error, and the process answers the next call. A call runs its
# Rust code on the thread of the Python caller (pyo3 `Python::detach` releases the GIL and runs the closure on the
# same thread): the main thread, or a `threading.Thread` with the stack that Python gives it. A stack overflow ends
# the whole Python process: this file then stops with a signal, not with a failed test. Run it on a release AND on
# a debug build (`maturin develop --release` / `maturin develop`): a debug build needs several times the stack.
import json
import os
import shutil
import tempfile
import threading
import unittest

from magpiedb import MagpieError, Store
from magpiedb._native import open as native_open

ROOT = tempfile.mkdtemp(prefix="magpie-python-deep-")
QUIET = json.dumps(dict(durability="none", commit_interval=None))
DEPTHS = [127, 128, 129, 5000, 200000]


def tearDownModule():
    shutil.rmtree(ROOT, ignore_errors=True)


def nest(open_, inner, close, n):
    return open_ * n + inner + close * n


def lists(n):
    return nest("[", "0", "]", n)


LEAF = '{"userId":"u"}'


def span_filters(n):
    return [
        ("not", nest('{"not":', LEAF, "}", n)),
        ("and", nest('{"and":[', LEAF, "]}", n)),
        ("or", nest('{"or":[', LEAF, "]}", n)),
        ("attributes", '{"attributes":{"k":%s}}' % lists(n)),
    ]


def trace_filters(n):
    return [
        ("not", nest('{"not":', LEAF, "}", n)),
        ("and", nest('{"and":[', LEAF, "]}", n)),
        ("or", nest('{"or":[', LEAF, "]}", n)),
        ("anySpan not", '{"anySpan":[%s]}' % nest('{"not":', LEAF, "}", n)),
        ("root attributes", '{"root":{"attributes":{"k":%s}}}' % lists(n)),
    ]


OPS = ["write", "upsert", "write_scores", "delete_trace", "drop_before", "delete_traces", "search", "search_page", "count",
       "get_trace", "get_scores", "get_session_scores", "aggregate_scores", "trace_spans", "get_span", "find_traces",
       "find_sessions", "get_session", "aggregate", "diff_traces", "why_traces", "check_contract", "verify_contract"]


def calls(n):
    """Every call that takes a JSON text, with a text n levels deep: (op, what, text)."""
    out = [(op, "lists as the argument", lists(n)) for op in OPS]
    for kind, f in span_filters(n):
        out += [("search", kind, '{"filter":%s}' % f), ("search_page", kind, '{"filter":%s}' % f), ("count", kind, f), ("aggregate", kind, '{"filter":%s}' % f)]
    for kind, f in trace_filters(n):
        out += [("find_traces", kind, '{"filter":%s}' % f), ("why_traces", kind, '{"a":{"filter":%s}}' % f), ("delete_traces", kind, '{"filter":%s}' % f),
                ("aggregate_scores", kind, '{"score":{"name":"q"},"traces":%s}' % f)]
    for op in ["write", "upsert"]:
        out.append((op, "attributes", '[{"traceId":"t","spanId":"s","kind":"k","startedAt":1,"attributes":{"k":%s}}]' % lists(n)))
        out.append((op, "events", '[{"traceId":"t","spanId":"s","kind":"k","startedAt":1,"events":[%s]}]' % lists(n)))
    out.append(("write_scores", "a list as the value", '[{"traceId":"t","name":"q","value":%s,"at":1}]' % lists(n)))
    return out


def every_deep_call(test, where):
    s = native_open(os.path.join(ROOT, where), QUIET)
    s.call("write", '[{"traceId":"t","spanId":"s","kind":"k","startedAt":1,"userId":"u"}]')
    s.call("commit", "null")
    for n in DEPTHS:
        for op, what, text in calls(n):
            with test.assertRaises(MagpieError, msg=f"{op}, {what}, {n} levels: taken"):
                s.call(op, text)
            test.assertEqual(s.call("span_count", "null"), "1", f"{op}, {what}, {n} levels")
        exports = [("spans", '{"filter":%s}' % f) for _, f in span_filters(n)] + [("spans", lists(n)), ("scores", lists(n))]
        for kind, text in exports:
            with test.assertRaises(MagpieError, msg=f"export {kind}, {n} levels: taken"):
                s.export(kind, text)
        for i, text in enumerate([lists(n), '{"mask":{"rules":%s}}' % lists(n)]):
            with test.assertRaises(MagpieError, msg=f"open, {n} levels: taken"):
                native_open(os.path.join(ROOT, f"{where}-open-{n}-{i}"), text)
    test.assertEqual(s.call("trace_count", "null"), "1")
    s.close()


class DeepJson(unittest.TestCase):
    def test_every_call_on_the_main_thread(self):
        self.assertIs(threading.current_thread(), threading.main_thread())
        every_deep_call(self, "main")

    def test_every_call_on_a_thread_of_python(self):
        """A `threading.Thread` with the stack that Python gives it (`threading.stack_size()` is 0: the default)."""
        self.assertEqual(threading.stack_size(), 0)
        failed = []

        def run():
            try:
                every_deep_call(self, "thread")
            except BaseException as e:  # noqa: BLE001: the failure is raised again on the test thread
                failed.append(e)

        t = threading.Thread(target=run)
        t.start()
        t.join()
        if failed:
            raise failed[0]

    def test_the_store_class(self):
        """A very deep value through the Store class: `json.dumps` refuses what is too deep for it (RecursionError),
        the rest is refused by the package."""
        s = Store.open(os.path.join(ROOT, "class"), durability="none", commit_interval=None)
        for n in DEPTHS:
            v = {"userId": "u"}
            for _ in range(n):
                v = {"not": v}
            with self.assertRaises((MagpieError, RecursionError)):
                s.find_traces({"filter": v})
            self.assertEqual(s.span_count(), 0)
        s.close()


if __name__ == "__main__":
    unittest.main()
