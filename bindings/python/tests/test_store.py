# .venv/bin/python -m unittest discover -s tests   (after `maturin develop --release`)
# The same cases as bindings/node/test/store.test.mjs, plus what is different in Python (exact big ints, threads, with).
import json
import os
import shutil
import tempfile
import threading
import time
import unittest
from concurrent.futures import ThreadPoolExecutor

from magpiedb import MagpieError, Store, upgrade

ROOT = tempfile.mkdtemp(prefix="magpie-python-test-")
_n = 0


def new_dir():
    global _n
    _n += 1
    return os.path.join(ROOT, f"s{_n}")


def tearDownModule():
    shutil.rmtree(ROOT, ignore_errors=True)


# No write log and no timer: the tests commit when they want, and do few disk flushes (AGENTS.md rule 2).
QUIET = dict(durability="none", commit_interval=None)


# 3 traces, 7 spans. Expected answers below are worked out by hand from these.
def spans():
    return [
        {"traceId": "t1", "spanId": "r1", "name": "chat", "kind": "agent_run", "userId": "u1", "sessionId": "s1", "service": "api",
         "environment": "prod", "tags": ["beta"], "startedAt": 1000, "endedAt": 5000, "input": "please refund my order", "output": "refund policy applies"},
        {"traceId": "t1", "spanId": "m1", "parentSpanId": "r1", "kind": "model_generation", "model": "gpt-x", "userId": "u1", "sessionId": "s1",
         "startedAt": 1100, "endedAt": 1600, "inputTokens": 100, "outputTokens": 50, "cost": 0.0015,
         "input": "what is the refund policy", "output": "the refund policy is thirty days"},
        {"traceId": "t1", "spanId": "tl1", "parentSpanId": "r1", "name": "lookup", "kind": "tool_call", "userId": "u1", "sessionId": "s1",
         "startedAt": 1700, "endedAt": 1900, "status": "error", "error": "timeout", "input": "lookup order",
         "attributes": {"user": {"plan": "pro"}, "retries": 2}, "events": [{"name": "retry"}]},
        {"traceId": "t2", "spanId": "r2", "kind": "agent_run", "userId": "u2", "startedAt": 2000, "endedAt": 3000, "input": "hello world"},
        {"traceId": "t2", "spanId": "m2", "parentSpanId": "r2", "kind": "model_generation", "model": "gpt-y", "userId": "u2",
         "startedAt": 2100, "endedAt": 2600, "inputTokens": 10, "outputTokens": 5, "cost": 0.0001, "input": "policy refund"},
        {"traceId": "t3", "spanId": "r3", "kind": "agent_run", "userId": "u1", "startedAt": 3000, "input": "refund"},
        {"traceId": "t3", "spanId": "tl3", "parentSpanId": "r3", "kind": "tool_call", "userId": "u1", "startedAt": 3100, "endedAt": 3200, "input": "refund lookup"},
    ]


def filled():
    s = Store.open(new_dir(), **QUIET)
    assert s.write(spans()) == 7
    s.commit()
    return s


class StoreTest(unittest.TestCase):
    def test_a_lone_surrogate_is_stored_as_the_replacement_character(self):
        # User review F1: a str with half of a UTF-16 surrogate pair (from a JS client, or `surrogatepass`): json.dumps
        # writes it as an escape. Before, the whole call was refused ("expected an array of span objects: unexpected
        # end of hex escape"). Now the half is U+FFFD and every span of the call is stored.
        with Store.open(new_dir(), **QUIET) as s:
            many = [{"traceId": "cut", "spanId": f"s{i}", "kind": "model_generation", "startedAt": i, "input": f"ok {i}"} for i in range(21)]
            many[7]["input"] = "Your parcel is on its way now \ud83d"
            many[8]["attributes"] = {"note": "bad \ud800 text", "k\udc00": "\ud83d\ude00"}
            self.assertEqual(s.write(many), 21)
            s.commit()
            got = {x["spanId"]: x for x in s.get_trace("cut")}
            self.assertEqual(len(got), 21)
            self.assertEqual(got["s7"]["input"], "Your parcel is on its way now \ufffd")
            self.assertEqual(got["s8"]["attributes"], {"note": "bad \ufffd text", "k\ufffd": "\U0001F600"})

    def test_open_write_commit_counts_get_trace_returns_every_field(self):
        with filled() as s:
            self.assertEqual(s.span_count(), 7)
            self.assertEqual(s.trace_count(), 3)
            self.assertGreaterEqual(s.segment_count(), 1)
            self.assertGreater(s.disk_bytes(), 0)
            t1 = s.get_trace("t1")
            self.assertEqual([x["spanId"] for x in t1], ["r1", "m1", "tl1"])
            self.assertEqual(t1[2], {
                "traceId": "t1", "spanId": "tl1", "parentSpanId": "r1", "name": "lookup", "kind": "tool_call", "model": None, "userId": "u1",
                "sessionId": "s1", "service": None, "environment": None, "tags": [], "startedAt": 1700, "endedAt": 1900, "inputTokens": 0,
                "outputTokens": 0, "cost": None, "status": "error", "error": "timeout", "input": "lookup order", "output": "",
                "attributes": {"user": {"plan": "pro"}, "retries": 2}, "events": [{"name": "retry"}],
            })
            self.assertEqual(t1[1]["cost"], 0.0015)
            self.assertEqual(t1[0]["tags"], ["beta"])
            self.assertEqual(s.get_trace("nope"), [])

    def test_write_appends_upsert_replaces(self):
        with Store.open(new_dir(), **QUIET) as s:
            start = {"traceId": "t", "spanId": "a", "kind": "agent_run", "startedAt": 10}
            s.upsert([start])
            s.commit()
            s.upsert([{**start, "endedAt": 20, "output": "done", "inputTokens": 3}])
            s.commit()
            self.assertEqual(s.span_count(), 1)
            [got] = s.get_trace("t")
            self.assertEqual((got["endedAt"], got["output"], got["inputTokens"]), (20, "done", 3))
            s.write([start])
            s.commit()
            self.assertEqual(s.span_count(), 2, "write does not look for an older version")

    def test_scores_write_replace_get_scores_find_traces_any_score(self):
        with filled() as s:
            s.write_scores([
                {"traceId": "t1", "name": "quality", "value": 0.9, "at": 1},
                {"traceId": "t2", "name": "quality", "value": 0.2, "at": 1, "source": "human", "label": "fail", "comment": "wrong"},
                {"traceId": "t1", "spanId": "m1", "name": "hallucination", "value": 1, "at": 2},
            ])
            s.commit()
            self.assertEqual(s.write_scores([{"traceId": "t1", "name": "quality", "value": 0.4, "at": 3}]), 1)
            s.commit()
            self.assertEqual(s.get_scores("t1"), [
                {"traceId": "t1", "spanId": "m1", "name": "hallucination", "value": 1, "label": None, "source": None, "comment": None, "at": 2},
                {"traceId": "t1", "spanId": None, "name": "quality", "value": 0.4, "label": None, "source": None, "comment": None, "at": 3},
            ])

            def ids(any_score):
                return [t["traceId"] for t in s.find_traces({"anyScore": any_score, "limit": 10})["traces"]]

            self.assertEqual(ids([{"name": "quality", "min": 0.3}]), ["t1"])
            self.assertEqual(ids([{"name": "quality", "max": 0.3}]), ["t2"])
            self.assertEqual(ids([{"name": "quality", "label": "fail", "source": "human"}]), ["t2"])
            self.assertEqual(ids([{"name": "quality"}, {"name": "hallucination"}]), ["t1"])

    def test_delete_traces_by_user_session_ids_and_filter_and_purge_deleted_takes_the_bytes_off_the_disk(self):
        d, secret = new_dir(), "qzjxkvwpyhgfdmtbnrslcaeiouxqpwzmkjvhgfbdy"

        def in_files():
            for folder, _, names in os.walk(d):
                for name in names:
                    try:
                        with open(os.path.join(folder, name), "rb") as f:
                            if secret.encode() in f.read():
                                return True
                    except FileNotFoundError:  # a file that a merge just removed
                        pass
            return False

        with Store.open(d, compression="lz4", **QUIET) as s:
            s.write(spans())
            s.write([{"traceId": "t2", "spanId": "x2", "parentSpanId": "r2", "kind": "tool_call", "userId": "u1", "startedAt": 2200, "input": secret}])
            s.write([{"traceId": "t4", "spanId": "r4", "kind": "agent_run", "userId": "u3", "startedAt": 4000, "input": "this one stays"}])
            s.write_scores([{"traceId": t, "name": "q", "value": 1, "at": 1} for t in ("t1", "t2", "ghost")])
            # No commit before it: the delete commits. u1 has t1 and t3, and one span in t2 (of u2): all three go whole.
            r = s.delete_user("u1")
            self.assertEqual((r["tracesDeleted"], r["spansDeleted"], r["scoresDeleted"], r["segmentsTouched"]), (3, 8, 2, 1))
            self.assertGreaterEqual(r["segmentsWithDeleted"], 1)
            self.assertEqual((s.span_count(), s.trace_count(), s.count({"userId": "u1"}), s.count({"userId": "u2"}), s.count({"text": {"words": secret}})), (1, 1, 0, 0, 0))
            self.assertEqual((s.get_trace("t1"), s.get_scores("t2"), s.find_sessions({})["count"], [x["count"] for x in s.aggregate({})]), ([], [], 0, [1]))
            # The text is hidden but still in a file, until the purge.
            self.assertTrue(in_files())
            p = s.purge_deleted()
            self.assertEqual((p["segmentsWithDeleted"], p["docsRemoved"] >= 8, p["bytesBefore"] > 0 and p["bytesAfter"] > 0), (0, True, True))
            self.assertFalse(in_files())
            self.assertEqual(s.count({"text": {"words": "stays"}}), 1)
            # A span that comes after the delete stays. Then the other three ways to name traces.
            s.write(spans())
            r = s.delete_session("s1")
            self.assertEqual((r["tracesDeleted"], r["spansDeleted"]), (1, 3))
            r = s.delete_traces({"traceIds": ["t2", "ghost", "nope"]})
            self.assertEqual((r["tracesDeleted"], r["spansDeleted"], r["scoresDeleted"]), (1, 2, 1))
            r = s.delete_traces({"filter": {"or": [{"hasError": True}, {"anySpan": [{"text": {"words": "lookup"}}]}]}})
            self.assertEqual((r["tracesDeleted"], r["spansDeleted"]), (1, 2))
            self.assertEqual((s.span_count(), s.trace_count()), (1, 1))
            for bad, why in (({"filter": {}}, "no condition"), ({"userId": ""}, "empty"), ({}, "delete_traces: say which traces to delete, with one of the fields userId, sessionId, traceIds or filter"), ({"user": "u1"}, "delete_traces: unknown variant `user`"), ({"filter": {"usrId": "u1"}}, "unknown field `usrId`")):
                with self.assertRaisesRegex(MagpieError, why):
                    s.delete_traces(bad)
            # A text in one field is for queries: a delete with it is refused.
            for field in ("inputText", "outputText"):
                one = {field: {"words": "stays"}}
                for tree in ({"anySpan": [one]}, {"not": {"root": {"or": [one]}}}):
                    with self.assertRaisesRegex(MagpieError, field):
                        s.delete_traces({"filter": tree})
            self.assertEqual(s.span_count(), 1)
        with Store.open(d, read_only=True) as ro:
            for call in (lambda: ro.delete_user("u1"), ro.purge_deleted):
                with self.assertRaisesRegex(MagpieError, "read-only"):
                    call()

    def test_drop_before_removes_old_spans_by_whole_hours_and_retention_ms_does_it_on_a_timer(self):
        H = 3_600_000
        with Store.open(new_dir(), **QUIET) as s:
            # old: both spans in hour 0. cut: one span in hour 0, one in hour 1. kept: hour 2.
            s.write([
                {"traceId": "old", "spanId": "r", "kind": "agent_run", "startedAt": 5, "sessionId": "s1", "inputTokens": 1},
                {"traceId": "old", "spanId": "c", "parentSpanId": "r", "kind": "tool_call", "startedAt": H - 1},
                {"traceId": "cut", "spanId": "r", "kind": "agent_run", "startedAt": 10, "sessionId": "s1", "inputTokens": 2},
                {"traceId": "cut", "spanId": "c", "parentSpanId": "r", "kind": "tool_call", "startedAt": H, "inputTokens": 4},
                {"traceId": "kept", "spanId": "r", "kind": "agent_run", "startedAt": 2 * H, "sessionId": "s1", "inputTokens": 8},
            ])
            s.write_scores([{"traceId": "old", "name": "q", "value": 1, "at": 1}, {"traceId": "cut", "name": "q", "value": 1, "at": 1}])
            # No commit before it: the drop commits. The cutoff goes down to the hour line at 1 h.
            self.assertEqual(s.drop_before(2 * H - 1), {"cutoff": H, "spansDropped": 3, "tracesDropped": 1, "tracesCut": 1, "segmentsRemoved": 0})
            self.assertEqual((s.span_count(), s.trace_count()), (2, 2))
            self.assertEqual((s.get_trace("old"), s.get_scores("old")), ([], []))
            self.assertEqual(len(s.get_scores("cut")), 1)
            traces = s.find_traces({"sort": "oldest"})["traces"]
            self.assertEqual(
                [(t["traceId"], t["rootSpanId"], t["startedAt"], t["spanCount"], t["inputTokens"]) for t in traces],
                [("cut", "c", H, 1, 4), ("kept", "r", 2 * H, 1, 8)],
            )
            self.assertEqual([(x["sessionId"], x["traceCount"], x["firstTraceId"]) for x in s.find_sessions({})["sessions"]], [("s1", 1, "kept")])
            rows = s.aggregate({"groupBy": {"time": {"bucketMs": H}}, "metrics": ["inputTokens"]})
            self.assertEqual([(r["key"], r["count"], r["sums"]) for r in rows], [(H, 1, [4]), (2 * H, 1, [8])])
            for bad in (1.5, "yesterday"):
                with self.assertRaisesRegex(MagpieError, "whole number of milliseconds"):
                    s.drop_before(bad)
        # The timer: with 2 h of retention, a span from 3 h ago goes when the store opens; a span from now stays.
        d, now = new_dir(), int(time.time() * 1000)
        with Store.open(d, **QUIET) as w:
            w.write([
                {"traceId": "a", "spanId": "r", "kind": "agent_run", "startedAt": now - 3 * H - 1},
                {"traceId": "b", "spanId": "r", "kind": "agent_run", "startedAt": now},
            ])
        with Store.open(d, retention_ms=2 * H, **QUIET) as r:
            deadline = time.monotonic() + 10
            while r.span_count() != 1:
                self.assertLess(time.monotonic(), deadline, "the old span is still there after 10 s")
                time.sleep(0.02)
            self.assertEqual([t["traceId"] for t in r.find_traces({})["traces"]], ["b"])
        with self.assertRaisesRegex(MagpieError, "invalid value: integer `-1`"):
            Store.open(new_dir(), retention_ms=-1)

    def test_pack_after_ms_turns_the_tight_pack_on_and_without_it_a_store_has_no_folder_of_packs(self):
        off, on = new_dir(), new_dir()
        span = {"traceId": "a", "spanId": "r", "kind": "agent_run", "startedAt": int(time.time() * 1000), "input": "a made-up question", "output": "a made-up answer"}
        for d, more in ((off, {}), (on, {"pack_after_ms": 7 * 24 * 3_600_000})):
            with Store.open(d, **more, **QUIET) as s:
                s.write([span])
                s.commit()
                self.assertEqual(s.get_span({"traceId": "a", "spanId": "r"})["input"], "a made-up question")
        # Off: nothing of the packs is in the folder. (On: a span of now is not old enough, so no pack is made here.)
        self.assertFalse(os.path.exists(os.path.join(off, "packs")))
        with self.assertRaisesRegex(MagpieError, "invalid value: integer `-1`"):
            Store.open(new_dir(), pack_after_ms=-1)
        # The engine refuses 0, so this fails when the package does not give the option to the engine.
        with self.assertRaisesRegex(MagpieError, "the tight pack: .* must be more than 0"):
            Store.open(new_dir(), pack_after_ms=0)

    def test_delete_trace_removes_spans_scores_and_summary(self):
        with filled() as s:
            s.write_scores([{"traceId": "t2", "name": "q", "value": 1, "at": 1}])
            s.commit()
            self.assertIsNone(s.delete_trace("t2"))
            s.commit()
            self.assertEqual(s.span_count(), 5)
            self.assertEqual(s.trace_count(), 2)
            self.assertEqual(s.get_trace("t2"), [])
            self.assertEqual(s.get_scores("t2"), [])

    def test_trace_spans_by_pages_and_get_span(self):
        light = [
            {"spanId": "r1", "parentSpanId": None, "name": "chat", "kind": "agent_run", "model": None, "startedAt": 1000, "endedAt": 5000,
             "hasError": False, "inputTokens": 0, "outputTokens": 0, "cost": None},
            {"spanId": "m1", "parentSpanId": "r1", "name": "", "kind": "model_generation", "model": "gpt-x", "startedAt": 1100, "endedAt": 1600,
             "hasError": False, "inputTokens": 100, "outputTokens": 50, "cost": 0.0015},
            {"spanId": "tl1", "parentSpanId": "r1", "name": "lookup", "kind": "tool_call", "model": None, "startedAt": 1700, "endedAt": 1900,
             "hasError": True, "inputTokens": 0, "outputTokens": 0, "cost": None},
        ]
        with filled() as s:
            self.assertEqual(s.trace_spans({"traceId": "t1"}), {"count": 3, "spans": light, "nextCursor": None})
            page1 = s.trace_spans({"traceId": "t1", "limit": 2})
            self.assertEqual((page1["count"], page1["spans"]), (3, light[:2]))
            self.assertEqual(s.trace_spans({"traceId": "t1", "limit": 2, "cursor": page1["nextCursor"]}), {"count": 3, "spans": light[2:], "nextCursor": None})
            self.assertEqual(s.trace_spans({"traceId": "t1", "limit": 0}), {"count": 3, "spans": [], "nextCursor": None})
            self.assertEqual(s.trace_spans({"traceId": "nope"}), {"count": 0, "spans": [], "nextCursor": None})
            for bad, why in [({}, "traceId"), ({"traceId": "t1", "sort": "newest"}, "unknown field"),
                             ({"traceId": "t1", "cursor": s.search_page({"limit": 1})["nextCursor"]}, "cursor is from the list of spans")]:
                with self.assertRaises(MagpieError) as cm:
                    s.trace_spans(bad)
                self.assertIn(why, str(cm.exception))

            # One span with its text, without the trace.
            self.assertEqual(s.get_span({"traceId": "t1", "spanId": "tl1"}), s.get_trace("t1")[2])
            self.assertIsNone(s.get_span({"traceId": "t1", "spanId": "r2"}))
            self.assertIsNone(s.get_span({"traceId": "nope", "spanId": "r1"}))
            with self.assertRaises(MagpieError):
                s.get_span("t1")

            # A trace of 5,000 spans in pages of 1,000: every row once, in the order of get_trace, no text in a row.
            big = [{"traceId": "big", "spanId": f"s{i:04}", "parentSpanId": f"s{(i - 1) >> 2:04}" if i else None, "kind": "tool_call",
                    "startedAt": 10_000 + (i >> 1), "input": f"input {i} " * 50} for i in range(5000)]
            for i in range(0, len(big), 500):
                s.upsert(big[i:i + 500])
                s.commit()
            rows, pages, cursor = [], 0, None
            while True:
                p = s.trace_spans({"traceId": "big", "limit": 1000, "cursor": cursor})
                self.assertEqual(p["count"], 5000)
                rows += p["spans"]
                pages += 1
                cursor = p["nextCursor"]
                if cursor is None:
                    break
            self.assertEqual(pages, 5)
            self.assertEqual([(r["spanId"], r["parentSpanId"], r["startedAt"]) for r in rows], [(x["spanId"], x["parentSpanId"], x["startedAt"]) for x in big])
            self.assertTrue(all("input" not in r and "output" not in r and "attributes" not in r for r in rows))
            self.assertEqual(s.get_span({"traceId": "big", "spanId": "s4999"})["input"], big[4999]["input"])

    def test_diff_traces_lines_up_two_runs_and_names_the_first_difference(self):
        with filled() as s:
            d = s.diff_traces({"a": "t1", "b": "t2", "previewChars": 6})
            # t1: the agent, a model call, a failed lookup; t2: the agent and a model call. The first difference: the
            # top pair (another name and input); the lookup is only in A.
            # The two roots got other inputs (sameInput False): the name of the top pair is what the runs did, so it
            # still comes first.
            self.assertFalse(d["sameInput"])
            self.assertEqual(d["counts"], {"same": 0, "changed": 2, "onlyA": 1, "onlyB": 0})
            self.assertEqual([(r["a"], r["b"], r["change"]) for r in d["alignment"]], [(0, 0, "changed"), (1, 1, "changed"), (2, None, "onlyA")])
            self.assertEqual(d["alignment"][1]["differs"], ["model", "input", "output", "tokens", "cost"])
            f = d["firstDifference"]
            self.assertEqual((f["row"], f["at"], f["differs"]), (0, "start", ["name", "input", "output", "duration"]))
            self.assertEqual(f["summary"], 'A[0] and B[0], agent_run "chat" / agent_run: name "chat" in A, "" in B; another input; another output; time 4000 ms in A, 1000 ms in B (0.25x)')
            self.assertEqual(d["a"]["steps"][2], {"index": 2, "spanId": "tl1", "parentSpanId": "r1", "depth": 1, "name": "lookup", "kind": "tool_call",
                                                  "startedAt": 1700, "offsetMs": 700, "endedAt": 1900, "durationMs": 200, "hasError": True,
                                                  "errorPreview": "timeou", "errorCut": True, "inputPreview": "lookup", "inputChars": 12, "inputCut": True,
                                                  "outputPreview": "", "outputChars": 0})
            self.assertEqual((d["a"]["errors"], d["a"]["inputTokens"], d["a"]["cost"], d["b"]["stepCount"], d["b"]["truncated"]), (1, 100, 0.0015, 2, False))
            self.assertIsNone(s.diff_traces({"a": "t1", "b": "t1"})["firstDifference"])
            for bad, why in [({"a": "t1", "b": "nope"}, "diff: trace b not found"), ({"a": "t1"}, "missing field `b`"),
                             ({"a": "t1", "b": "t2", "maxSteps": 0}, "diff: maxSteps must be from 1 to 2000")]:
                with self.assertRaises(MagpieError) as cm:
                    s.diff_traces(bad)
                self.assertIn(why, str(cm.exception))

    def test_export_json_lines_in_chunks_and_the_lines_load_back(self):
        # Text with every character that a line reader can take as a line end, and scripts with and without spaces.
        ls, ps, nel = "\N{LINE SEPARATOR}", "\N{PARAGRAPH SEPARATOR}", "\N{NEXT LINE}"
        nasty = f'one\ntwo\r\nnel{nel}ls{ls}ps{ps}vt\x0bff\x0cfs\x1c "q" back\\slash 日本語 ภาษาไทย 🙂'
        spans_in = [{
            "traceId": f"t{i % 40}", "spanId": f"s{i}", "parentSpanId": None if i % 40 == i else f"s{i % 40}", "kind": "tool_call" if i % 3 else "model_generation",
            "userId": f"u{i % 7}", "sessionId": f"c{i % 11}", "startedAt": 1000 + (i * 7919) % 3000, "endedAt": 5000 + i if i % 5 else None,
            "inputTokens": i, "cost": None if i % 3 else i / 1e6, "input": f"{nasty} {i}", "output": f"answer {i}" if i % 2 else "",
            "attributes": {f"k{ls}{i % 2}": nasty, "n": i, "big": 2**63 + i},
        } for i in range(3000)]
        with Store.open(new_dir(), **QUIET) as s, Store.open(new_dir(), **QUIET) as s2:
            for i in range(0, len(spans_in), 600):
                s.write(spans_in[i:i + 600])
                s.commit()
            s.write_scores([{"traceId": "t1", "name": "quality", "value": 0.5, "comment": nasty, "at": 7},
                            {"traceId": "t2", "spanId": "s2", "name": "quality", "value": 1, "source": "human", "at": 9}])
            s.commit()

            chunks = list(s.export())
            self.assertGreater(len(chunks), 1)
            self.assertTrue(all(isinstance(c, str) and c.endswith("\n") for c in chunks), "a chunk is whole lines")
            text = "".join(chunks)
            lines = text.split("\n")
            self.assertEqual(lines.pop(), "")
            self.assertEqual(len(lines), 3000)
            # One span per line for every line reader: str.splitlines ends a line at more characters than any other.
            self.assertEqual(text.splitlines(), lines)
            spans = [json.loads(line) for line in lines]
            self.assertTrue(all(a["startedAt"] <= b["startedAt"] for a, b in zip(spans, spans[1:])), "oldest first")
            self.assertEqual(next(x for x in spans if x["spanId"] == "s7"), next(x for x in s.get_trace("t7") if x["spanId"] == "s7"))
            self.assertEqual(spans[5]["attributes"]["big"], 2**63 + int(spans[5]["spanId"][1:]))

            # A filter with a time range; no match is no chunk at all.
            part = [json.loads(line) for c in s.export({"filter": {"kind": "tool_call", "from": 1000, "to": 2000}}) for line in c.splitlines()]
            self.assertEqual(len(part), s.count({"kind": "tool_call", "from": 1000, "to": 2000}))
            self.assertTrue(part and all(x["kind"] == "tool_call" and 1000 <= x["startedAt"] < 2000 for x in part))
            self.assertEqual(list(s.export({"filter": {"userId": "nobody"}})), [])
            self.assertEqual("".join(s.export({"filter": None})), text)

            # Scores have their own export; with a time range on `at`.
            scores = [json.loads(line) for c in s.export_scores() for line in c.splitlines()]
            self.assertEqual(sorted(x["at"] for x in scores), [7, 9])
            self.assertEqual(next(x for x in scores if x["at"] == 7)["comment"], nasty)
            self.assertEqual(sum(len(c.splitlines()) for c in s.export_scores({"from": 8})), 1)

            # The lines load back: a second store gives the same answers.
            self.assertEqual(s2.write(spans), 3000)
            self.assertEqual(s2.write_scores(scores), 2)
            s2.commit()
            for t in ["t0", "t7", "t39"]:
                self.assertEqual(s2.get_trace(t), s.get_trace(t))
                self.assertEqual(s2.get_scores(t), s.get_scores(t))
                self.assertEqual(s2.trace_spans({"traceId": t, "limit": 100}), s.trace_spans({"traceId": t, "limit": 100}))
            agg = {"groupBy": {"field": "userId"}, "metrics": ["inputTokens", "costNanos", "durationMs"], "percentiles": [{"p": 50}]}
            self.assertEqual(s2.aggregate(agg), s.aggregate(agg))
            self.assertEqual(s2.find_traces({"limit": 100, "sort": "oldest", "previewChars": 20}), s.find_traces({"limit": 100, "sort": "oldest", "previewChars": 20}))
            self.assertEqual(s2.find_sessions({"limit": 100}), s.find_sessions({"limit": 100}))
            self.assertEqual(s2.count({"text": {"words": "ภาษาไทย"}}), 3000)

            # Through a file, read back line by line.
            path = os.path.join(ROOT, "export.ndjson")
            with open(path, "w", encoding="utf-8", newline="") as f:
                for chunk in s.export():
                    f.write(chunk)
            with open(path, encoding="utf-8", newline="\n") as f:
                self.assertEqual(sum(1 for line in f if json.loads(line)["input"].startswith(nasty)), 3000)

            # One commit: an export that has started does not see a later delete; one that starts after it does.
            it = s.export()
            rest = next(it)
            s.delete_trace("t0")
            s.commit()
            rest += "".join(it)
            self.assertEqual(rest, text)
            self.assertEqual(sum(len(c.splitlines()) for c in s.export()), 3000 - 75)

            # A loop that is left early gives the export up; a bad query raises at the call, not in the loop.
            for chunk in s.export():
                self.assertTrue(chunk)
                break
            it = s.export()
            next(it)
            it.close()
            for bad in [lambda: s.export({"filter": {"nope": 1}}), lambda: s.export({"limit": 3}), lambda: s.export_scores({"traceId": "t1"})]:
                with self.assertRaises(MagpieError) as cm:
                    bad()
                self.assertIn("unknown field", str(cm.exception))
            # An export that is open goes on with its commit after the store is closed; a new one raises.
            it = s.export()
            tail = next(it)
            s.close()
            tail += "".join(it)
            self.assertEqual(len(tail.splitlines()), 3000 - 75)
            with self.assertRaises(MagpieError) as cm:
                s.export()
            self.assertIn("closed", str(cm.exception))

    def test_search_words_phrase_sort_limit(self):
        with filled() as s:
            def ids(q):
                return [h["spanId"] for h in s.search(q)]

            self.assertEqual(ids({"filter": {"text": {"words": "refund"}}, "limit": 3}), ["tl3", "r3", "m2"])
            self.assertEqual(ids({"filter": {"text": {"words": "refund"}}, "sort": "oldest", "limit": 2}), ["r1", "m1"])
            self.assertEqual(ids({"filter": {"text": {"phrase": "refund policy"}}, "limit": 10}), ["m1", "r1"])
            self.assertEqual(s.search({"filter": {"kind": "tool_call"}, "sort": "newest", "limit": 1}),
                             [{"traceId": "t3", "spanId": "tl3", "startedAt": 3100}])
            self.assertEqual(s.search({"limit": 0}), [])

    def test_only_the_selected_field_matches_in_a_session(self):
        with Store.open(new_dir(), **QUIET) as s:
            prompt = "退款 已批准"
            s.write([
                {"traceId": trace, "spanId": "m", "sessionId": session, "kind": "model_generation",
                 "startedAt": i, "input": text, "output": reply}
                for i, (trace, session, text, reply) in enumerate([
                    ("answer", "chat", "status", prompt),
                    ("quote", "chat", prompt, "declined"),
                    ("other", "different", prompt, prompt),
                ])
            ])
            s.commit()
            for key, want in [("inputText", "quote"), ("outputText", "answer")]:
                f = {"sessionId": "chat", key: {"phrase": prompt}}
                self.assertEqual([row["traceId"] for row in s.search({"filter": f})], [want])
                self.assertEqual([json.loads(line)["traceId"] for chunk in s.export({"filter": f})
                                  for line in chunk.splitlines()], [want])

    def test_count_every_filter_field(self):
        with filled() as s:
            cases = [
                (None, 7), ({}, 7),
                ({"text": {"words": "refund"}}, 5), ({"text": {"words": "refund policy"}}, 3), ({"text": {"phrase": "refund policy"}}, 2),
                ({"traceId": "t2"}, 2), ({"kind": "tool_call"}, 2), ({"model": "gpt-x"}, 1), ({"userId": "u1"}, 5),
                ({"sessionId": "s1"}, 3), ({"name": "lookup"}, 1), ({"service": "api"}, 1), ({"environment": "prod"}, 1),
                ({"tag": "beta"}, 1), ({"hasError": True}, 1), ({"hasError": False}, 6), ({"from": 2000, "to": 3000}, 2),
                ({"rootOnly": True}, 3), ({"attributes": [["user.plan", "pro"]]}, 1), ({"attributes": [["retries", 2]]}, 1),
                ({"attributes": [("user.plan", "pro")]}, 1), ({"attributes": {"user.plan": "pro"}}, 1),
                ({"attributes": [["user.plan", "free"]]}, 0), ({"text": {"words": "refund"}, "kind": "tool_call", "from": 3000}, 1),
                ({"kind": "agent_run", "model": None, "rootOnly": None}, 3),
            ]
            for f, want in cases:
                self.assertEqual(s.count(f), want, f)
            self.assertEqual(s.count(), 7)

    def test_find_traces_every_trace_filter_field_any_span_sort_limit_summaries(self):
        with filled() as s:
            def ids(q):
                return [t["traceId"] for t in s.find_traces({"limit": 10, **q})["traces"]]

            self.assertEqual(ids({}), ["t3", "t2", "t1"])
            self.assertEqual(ids({"filter": {"userId": "u1"}}), ["t3", "t1"])
            self.assertEqual(ids({"filter": {"traceId": "t2"}}), ["t2"])
            self.assertEqual(ids({"filter": {"sessionId": "s1"}}), ["t1"])
            self.assertEqual(ids({"filter": {"name": "chat"}}), ["t1"])
            self.assertEqual(ids({"filter": {"hasError": True}}), ["t1"])
            self.assertEqual(ids({"filter": {"hasError": False}}), ["t3", "t2"])
            self.assertEqual(ids({"filter": {"from": 2000}}), ["t3", "t2"])
            self.assertEqual(ids({"filter": {"to": 2000}}), ["t1"])
            self.assertEqual(ids({"filter": {"tag": "beta", "service": "api", "environment": "prod"}}), ["t1"])
            self.assertEqual(ids({"anySpan": [{"kind": "tool_call", "hasError": True}, {"kind": "model_generation", "model": "gpt-x"}]}), ["t1"])
            self.assertEqual(ids({"anySpan": [{"kind": "tool_call", "hasError": True}, {"model": "gpt-y"}]}), [])
            self.assertEqual(ids({"anySpan": [{"text": {"words": "hello"}}]}), ["t2"])
            self.assertEqual(ids({"sort": "oldest", "limit": 2}), ["t1", "t2"])
            self.assertEqual(s.find_traces({"limit": 0}), {"count": 3, "traces": [], "nextCursor": None})
            self.assertEqual(s.find_traces({"filter": {"traceId": "t1"}, "limit": 1}), {
                "count": 1,
                "traces": [{"traceId": "t1", "rootSpanId": "r1", "startedAt": 1000, "endedAt": 5000, "name": "chat", "userId": "u1", "sessionId": "s1",
                            "spanCount": 3, "errorCount": 1, "inputTokens": 100, "outputTokens": 50, "costNanos": 1500000}],
                "nextCursor": None,
            })
            [t3] = s.find_traces({"filter": {"traceId": "t3"}, "limit": 1})["traces"]
            self.assertEqual(t3["endedAt"], 3200)
            self.assertIsNone(t3["name"])

    def test_aggregate_all_field_time_every_metric_exact_sums(self):
        with filled() as s:
            metrics = ["inputTokens", "outputTokens", "totalTokens", "costNanos", "durationMs"]
            self.assertEqual(s.aggregate({"groupBy": "all", "metrics": metrics}), [{"key": None, "count": 7, "sums": [110, 55, 165, 1600000, 6300]}])
            self.assertEqual(s.aggregate({"filter": {"kind": "model_generation"}, "groupBy": {"field": "model"}, "metrics": ["totalTokens"]}), [
                {"key": "gpt-x", "count": 1, "sums": [150]},
                {"key": "gpt-y", "count": 1, "sums": [15]},
            ])
            self.assertEqual(s.aggregate({"groupBy": {"field": "model"}})[0], {"key": None, "count": 5, "sums": []}, "spans with no model")
            self.assertEqual(s.aggregate({"groupBy": {"field": "userId"}, "metrics": ["inputTokens"]}), [
                {"key": "u1", "count": 5, "sums": [100]},
                {"key": "u2", "count": 2, "sums": [10]},
            ])
            self.assertEqual(s.aggregate({"filter": {"rootOnly": True}, "groupBy": {"time": {"bucketMs": 1000}}}), [
                {"key": 1000, "count": 1, "sums": []},
                {"key": 2000, "count": 1, "sums": []},
                {"key": 3000, "count": 1, "sums": []},
            ])
            for field in ["traceId", "kind", "sessionId", "name"]:
                self.assertEqual(sum(r["count"] for r in s.aggregate({"groupBy": {"field": field}})), 7, field)

    def test_aggregate_time_series_per_value_tags_attributes_percentiles_of_cost_and_tokens(self):
        with filled() as s:
            # sort and limit pick the series: u1 has the highest cost over all buckets, and comes with every bucket it is in
            q = {"groupBy": {"time": {"bucketMs": 1000}}, "thenBy": {"field": "userId"}, "metrics": ["costNanos"], "sort": {"by": {"sum": 0}}, "limit": 1}
            self.assertEqual(s.aggregate(q), [
                {"key": 1000, "key2": "u1", "count": 3, "sums": [1500000]},
                {"key": 3000, "key2": "u1", "count": 2, "sums": [0]},
            ])
            self.assertEqual(s.aggregate({"groupBy": {"attribute": "retries"}}), [{"key": None, "count": 6, "sums": []}, {"key": 2, "count": 1, "sums": []}])
            self.assertEqual(
                s.aggregate({"filter": {"kind": "model_generation"}, "percentiles": [{"p": 50, "of": "costNanos"}, {"p": 100, "of": "totalTokens"}]}),
                [{"key": None, "count": 2, "sums": [], "percentiles": [100000, 150]}],
            )
        big = 2**64 - 1
        with Store.open(new_dir(), **QUIET) as t:
            def span(span_id, tags, attributes):
                return {"traceId": "t", "spanId": span_id, "kind": "k", "startedAt": 1, "tags": tags, "attributes": attributes}
            t.write([span("a", ["x", "y"], {"n": big, "ok": True}), span("b", ["x", "x"], {"n": 1.5, "ok": False}), span("c", [], None)])
            t.commit()
            # a span with two tags is in two groups (4 in all for 3 spans); a tag given twice counts once
            self.assertEqual(t.aggregate({"groupBy": {"field": "tag"}}), [
                {"key": None, "count": 1, "sums": []},
                {"key": "x", "count": 2, "sums": []},
                {"key": "y", "count": 1, "sums": []},
            ])
            # the key keeps its type: bool, float, and an int above 2^53 stays exact (Node has to refuse that one)
            rows = t.aggregate({"groupBy": {"attribute": "ok"}})
            self.assertEqual([(r["key"], type(r["key"])) for r in rows], [(None, type(None)), (False, bool), (True, bool)])
            rows = t.aggregate({"groupBy": {"attribute": "n"}})
            self.assertEqual([(r["key"], type(r["key"]), r["count"]) for r in rows], [(None, type(None), 1), (1.5, float, 1), (big, int, 1)])

    def test_ints_above_2_to_the_53_stay_exact(self):
        # Node has to refuse these sums (a JavaScript number is a float). A Python int holds them exactly.
        big = 2**53 + 1
        with Store.open(new_dir(), **QUIET) as s:
            s.write([{"traceId": "t", "spanId": f"s{i}", "kind": "k", "startedAt": big + i, "endedAt": big + 2 * i, "inputTokens": big} for i in range(3)])
            s.commit()
            [row] = s.aggregate({"metrics": ["inputTokens", "totalTokens", "durationMs"]})
            self.assertEqual(row, {"key": None, "count": 3, "sums": [3 * big, 3 * big, 0 + 1 + 2]})
            self.assertIs(type(row["sums"][0]), int)
            [t] = s.find_traces({})["traces"]
            self.assertEqual((t["inputTokens"], t["startedAt"]), (3 * big, big))
            self.assertEqual([x["inputTokens"] for x in s.get_trace("t")], [big] * 3)
            self.assertEqual(s.count({"from": big + 1}), 2)
            # Larger than the engine stores (u64): an error, never a rounded number.
            with self.assertRaisesRegex(MagpieError, "span 0: invalid type: floating point"):
                s.write([{"traceId": "t", "spanId": "x", "kind": "k", "startedAt": 1, "inputTokens": 2**64}])

    def test_read_only_open_sees_commits_and_refuses_writes_a_second_writer_is_refused(self):
        d = new_dir()
        w = Store.open(d, **QUIET)
        w.write(spans()[:3])
        w.commit()
        r = Store.open(d, read_only=True)
        self.assertEqual(r.count(), 3)
        with self.assertRaisesRegex(MagpieError, "store is read-only"):
            r.write(spans())
        with self.assertRaisesRegex(MagpieError, "store is read-only"):
            r.commit()
        with self.assertRaises(MagpieError):
            Store.open(d, **QUIET)
        w.write(spans()[3:])
        w.commit()
        r.refresh()
        self.assertEqual(r.count(), 7)
        r.close()
        w.close()

    def test_close_later_calls_raise_close_twice_is_fine_data_survives_a_reopen(self):
        d = new_dir()
        s = Store.open(d, **QUIET)
        s.write(spans())
        s.close()  # commits
        with self.assertRaisesRegex(MagpieError, "store is closed"):
            s.count()
        with self.assertRaisesRegex(MagpieError, "store is closed"):
            s.write(spans())
        s.close()
        with Store(d, **QUIET) as again:
            self.assertEqual(again.span_count(), 7)

    def test_with_block_closes_the_store_also_on_an_exception(self):
        d = new_dir()
        with self.assertRaisesRegex(RuntimeError, "boom"):
            with Store.open(d, **QUIET) as s:
                s.write(spans())
                raise RuntimeError("boom")
        with self.assertRaisesRegex(MagpieError, "store is closed"):
            s.count()
        with Store.open(d, **QUIET) as again:  # the writer lock is free again; close committed the spans
            self.assertEqual(again.span_count(), 7)

    def test_options_commit_timer_lz4_zstd_level_durability_os(self):
        from pathlib import Path

        with Store.open(Path(new_dir()), durability="os", commit_interval=20, compression="lz4", indexing_threads=2) as s:
            s.write(spans())
            until = time.monotonic() + 10
            while s.count() != 7 and time.monotonic() < until:
                time.sleep(0.02)
            self.assertEqual(s.count(), 7, "the commit timer made the spans searchable")
        with Store.open(new_dir(), **QUIET, compression={"zstd": 1}, docstore_block_bytes=1 << 20, cluster_by_trace=True, max_queued_bytes=1 << 20,
                        writer_heap_bytes=64 << 20, final_segment_bytes=1 << 20, trace_cache_spans=10, load_memory_bytes=0, pieces=True) as z:
            z.write(spans())
            z.commit()
            self.assertEqual(z.count({"text": {"words": "refund"}}), 5)

    def test_options_a_repeated_text_is_kept_once_by_default(self):
        text = " ".join(f"word{i * 7919 % 5000}" for i in range(1200))
        for options, kept in [({}, True), ({"pieces": True}, True), ({"pieces": False}, False)]:
            path = new_dir()
            with Store.open(path, **QUIET, **options) as s:
                s.write([{"traceId": "t", "spanId": f"s{i}", "kind": "k", "startedAt": i, "input": text} for i in (1, 2, 3)])
                s.commit()
                self.assertEqual([x["input"] for x in s.get_trace("t")], [text] * 3)
            # The commit of a store holds the number of its next piece: 0 when every text is whole.
            with open(os.path.join(path, "meta.json")) as f:
                self.assertEqual(json.loads(json.load(f)["payload"])["next_piece"] > 0, kept, options)

    def test_errors_invalid_input_raises_with_the_engine_text_and_the_store_still_works(self):
        with filled() as s:
            bad = [
                (lambda: s.write([{"traceId": "", "spanId": "x", "kind": "k", "startedAt": 1}]), "invalid span: trace_id, span_id and kind must not be empty"),
                (lambda: s.write([{"traceId": "t", "spanId": "x", "kind": "k", "startedAt": 5, "endedAt": 1}]), "invalid span: ended_at is before started_at"),
                (lambda: s.write([{"traceId": "t", "spanId": "x", "kind": "k", "startedAt": 1, "inputToken": 5}]), "span 0: unknown field `inputToken`"),
                (lambda: s.write([{"traceId": "t", "spanId": "x", "kind": "k"}]), "span 0: missing field `startedAt`"),
                (lambda: s.write([{"traceId": "t", "spanId": "x", "kind": "k", "startedAt": 1.5}]), "span 0: invalid type"),
                (lambda: s.write([{"traceId": "t", "spanId": "x", "kind": "k", "startedAt": 1, "inputTokens": -1}]), "span 0: invalid value"),
                (lambda: s.write([{"traceId": "t", "spanId": "x", "kind": "k", "startedAt": 1, "status": "broken"}]), "unknown variant `broken`"),
                (lambda: s.write([{"traceId": "t", "spanId": "x", "kind": "k", "startedAt": 1, "attributes": [1]}]), "attributes must be a JSON object"),
                (lambda: s.write([spans()[0], {"traceId": "t", "spanId": "x", "kind": "k", "startedAt": 1, "bogus": 1}]), "span 1: unknown field `bogus`"),
                (lambda: s.write("spans"), "expected an array of span objects"),
                (lambda: s.write(None), "expected an array of span objects"),
                (lambda: s.write_scores([{"traceId": "t", "name": "q", "value": 1}]), "score 0: missing field `at`"),
                (lambda: s.write_scores([{"traceId": "t", "name": "", "value": 1, "at": 1}]), "invalid span: score: trace_id and name must not be empty"),
                (lambda: s.count({"userID": "u1"}), "unknown field `userID`"),
                (lambda: s.count({"text": "refund"}), "unknown variant `refund`"),
                (lambda: s.count({"attributes": [["a", {"b": 1}]]}), "invalid query"),
                (lambda: s.search(None), "invalid type: null, expected struct SearchQuery"),
                (lambda: s.search({"sort": "up", "limit": 1}), "unknown variant `up`"),
                (lambda: s.search({"limit": -1}), "invalid value"),
                (lambda: s.find_traces({"anySpan": [{"kind": "x", "bogus": 1}], "limit": 1}), "unknown field `bogus`"),
                (lambda: s.find_traces({"anyScore": [{"min": 1}], "limit": 1}), "missing field `name`"),
                (lambda: s.aggregate({"groupBy": {"time": {"bucketMs": 0}}}), "invalid query: bucket_ms must be > 0"),
                (lambda: s.aggregate({"groupBy": {"field": "cost"}}), "unknown variant `cost`"),
                (lambda: s.aggregate({"groupBy": "all", "metrics": ["tokens"]}), "unknown variant `tokens`"),
                (lambda: s.get_trace(5), "invalid type: integer `5`, expected a string"),
                (lambda: Store.open(new_dir(), readonly=True), "unknown field `readonly`"),
                (lambda: Store.open(new_dir(), readOnly=True), "unknown field `readOnly`"),
                (lambda: Store.open(new_dir(), pack_after=1000), "unknown field `pack_after`"),  # no public option makes a pack
                (lambda: Store.open(new_dir(), compression={"zstd": 99}), "zstd level must be 1 to 22"),
                (lambda: Store.open(new_dir(), durability="fast"), "unknown variant `fast`"),
                (lambda: Store.open(new_dir(), commit_interval=0.5), "invalid type: floating point `0.5`"),
                (lambda: Store.open(""), "path must not be empty"),
            ]
            for call, text in bad:
                with self.assertRaises(MagpieError) as cm:
                    call()
                self.assertIn(text, str(cm.exception))
            # Values that JSON cannot hold are Python's own errors, raised before the engine sees the call.
            with self.assertRaisesRegex(ValueError, "Out of range float values are not JSON compliant"):
                s.write([{"traceId": "t", "spanId": "x", "kind": "k", "startedAt": 1, "cost": float("nan")}])
            with self.assertRaisesRegex(TypeError, "not JSON serializable"):
                s.write([{"traceId": "t", "spanId": "x", "kind": "k", "startedAt": 1, "attributes": {"at": object()}}])
            with self.assertRaises(TypeError):
                Store.open(None)
            with self.assertRaises(TypeError):
                s.write()
            self.assertEqual(s.span_count(), 7, "nothing was written by the bad calls")
            self.assertEqual(s.write([{"traceId": "t9", "spanId": "a", "kind": "k", "startedAt": 1, "name": None, "tags": None}]), 1, "None = not set")
            s.commit()
            self.assertEqual(s.span_count(), 8)

    def test_calls_from_many_threads_run_concurrently(self):
        with filled() as s:
            with ThreadPoolExecutor(8) as pool:
                got = list(pool.map(lambda i: s.count({"text": {"words": "refund" if i % 2 else "policy"}}), range(50)))
            self.assertEqual(got[:2], [3, 5])
            self.assertEqual(sorted(set(got)), [3, 5])

    def test_a_long_call_releases_the_gil(self):
        with Store.open(new_dir(), **QUIET) as s:
            text = "word " * 200
            s.write([{"traceId": f"t{i % 50}", "spanId": f"s{i}", "kind": "k", "startedAt": i, "input": text} for i in range(20000)])
            # A thread that notes the time while the main thread commits. If commit held the GIL, it would stand still for
            # the whole commit: a gap of 0.87 or more of it, in 300 tries on a busy Mac. With the GIL free: at most 0.36.
            at = []
            stop = threading.Event()

            def tick():
                while not stop.is_set():
                    at.append(time.monotonic())
                    time.sleep(0.001)

            t = threading.Thread(target=tick)
            t.start()
            time.sleep(0.01)
            started = time.monotonic()
            s.commit()
            ended = time.monotonic()
            stop.set()
            t.join()
            marks = [started, *(x for x in at if started < x < ended), ended]
            gap = max(b - a for a, b in zip(marks, marks[1:])) / (ended - started)
            self.assertLess(gap, 0.7, f"another thread stood still for {gap:.2f} of a {(ended - started) * 1000:.0f} ms commit")
            self.assertEqual(s.span_count(), 20000)

    def test_usage_fields_error_text_and_a_price_table(self):
        # Made-up prices, dollars per million tokens. The cost is computed at write time and stored.
        prices = {"perMillionTokens": {"made-up-large": {"input": 3, "output": 15, "cacheRead": 0.3, "cacheWrite": 3.75}}}
        with Store.open(new_dir(), prices=prices, **QUIET) as s:
            s.write([
                {"traceId": "t", "spanId": "a", "kind": "model_generation", "model": "made-up-large", "sessionId": "s", "startedAt": 100,
                 "inputTokens": 1000, "cacheReadTokens": 600, "cacheWriteTokens": 100, "outputTokens": 200, "reasoningTokens": 64, "timeToFirstTokenMs": 400},
                {"traceId": "t", "spanId": "b", "kind": "model_generation", "model": "made-up-large", "startedAt": 200, "inputTokens": 10, "outputTokens": 10, "cost": 0.5},
                {"traceId": "t", "spanId": "c", "kind": "model_generation", "model": "other", "startedAt": 300, "inputTokens": 10, "outputTokens": 10,
                 "status": "error", "error": "TimeoutError: timed out"},
            ])
            s.commit()
            # In the table and no cost given: 300 x 3 + 600 x 0.3 + 100 x 3.75 and 200 x 15 dollars per million tokens.
            a = s.get_span({"traceId": "t", "spanId": "a"})
            self.assertEqual([a["inputCost"], a["outputCost"], a["cost"], a["costComputed"], a["cacheReadTokens"], a["timeToFirstTokenMs"]], [0.001455, 0.003, 0.004455, True, 600, 400])
            # A given cost wins; keys that are 0 or not set are left out. A model that is not in the table has no cost.
            b = s.get_span({"traceId": "t", "spanId": "b"})
            self.assertEqual([b["cost"], "inputCost" in b, "costComputed" in b, "cacheReadTokens" in b], [0.5, False, False, False])
            self.assertIsNone(s.get_span({"traceId": "t", "spanId": "c"})["cost"])
            # The parts are inside the totals, never added to them.
            t = s.find_traces({})["traces"][0]
            self.assertEqual(
                [t[k] for k in ("inputTokens", "cacheReadTokens", "cacheWriteTokens", "reasoningTokens", "inputCostNanos", "outputCostNanos", "costNanos", "timeToFirstTokenMs")],
                [1020, 600, 100, 64, 1455000, 3000000, 504455000, 400])
            session = s.get_session("s")["session"]
            self.assertEqual([session["cacheReadTokens"], session["reasoningTokens"], session["inputCostNanos"]], [600, 64, 1455000])
            self.assertEqual(
                s.aggregate({"metrics": ["totalTokens", "cacheReadTokens", "inputCostNanos"], "percentiles": [{"p": 50, "of": "timeToFirstTokenMs"}]}),
                [{"key": None, "count": 3, "sums": [1240, 600, 1455000], "percentiles": [400]}])
            # errorText looks in the error message, text does not.
            self.assertEqual(s.count({"errorText": {"words": "timed out"}}), 1)
            self.assertEqual(s.count({"text": {"words": "timed"}}), 0)
            with self.assertRaisesRegex(MagpieError, "input_tokens counts every input token"):
                s.write([{"traceId": "t", "spanId": "x", "kind": "k", "startedAt": 1, "inputTokens": 1, "cacheReadTokens": 2}])
        with self.assertRaisesRegex(MagpieError, "output"):
            Store.open(new_dir(), prices={"perMillionTokens": {"m": {"input": 1}}}, **QUIET)

    def test_a_mask_policy(self):
        # Private data is replaced before it is stored, and counted. Made-up values; the card number is a public test number.
        mask = {
            "rules": [{"builtin": "email"}, {"builtin": "credit_card", "replace": "<card>"}, {"name": "order", "pattern": "ORD-[0-9]{8}"}],
            "dropAttributes": ["user.address"],
        }
        path = new_dir()
        with Store.open(path, durability="os", commit_interval=None, mask=mask) as s:
            zero = {"rules": [{"name": "email", "masked": 0}, {"name": "credit_card", "masked": 0}, {"name": "order", "masked": 0}], "droppedAttributes": 0}
            self.assertEqual(s.mask_counts(), zero)
            s.write([{"traceId": "t", "spanId": "a", "kind": "agent_run", "name": "qzxjvw@example.com", "userId": "qzxjvw@example.com", "sessionId": "s",
                      "startedAt": 100, "input": "Mail qzxjvw@example.com about ORD-20261201", "output": "card 4111 1111 1111 1111",
                      "error": "no mail to qzxjvw@example.com",
                      "attributes": {"user": {"address": {"street": "12 Qzxjvw Lane"}, "contact": ["qzxjvw@example.com"]}, "n": 4111111111111111},
                      "events": [{"name": "exception", "message": "qzxjvw@example.com"}]}])
            s.upsert([{"traceId": "t", "spanId": "b", "parentSpanId": "a", "kind": "tool_call", "startedAt": 200, "input": "second qzxjvw@example.com"}])
            s.write_scores([{"traceId": "t", "name": "quality", "value": 1, "comment": "from qzxjvw@example.com", "at": 300}])
            # Before the commit: the write log is on disk, and no file of the store holds the text of a masked place.
            # (The span name and the user id are not masked, and they are in the log.)
            data = {}
            for folder, _, names in os.walk(path):
                for name in names:
                    try:
                        with open(os.path.join(folder, name), "rb") as f:
                            data[name] = f.read()
                    except FileNotFoundError:
                        pass  # a temporary file of the index that went between the listing and the read
            self.assertTrue(any(name.endswith(".log") and b"[EMAIL]" in b for name, b in data.items()), "the write log holds the masked spans")
            for secret in (b"Mail qzxjvw", b"ORD-2026", b"Qzxjvw Lane", b"4111 1111"):
                self.assertFalse(any(secret in b for b in data.values()), secret)
            s.commit()
            # No search finds it in a masked place; the replacement is found.
            for text in ({"words": "qzxjvw"}, {"contains": "xjv"}, {"prefix": "qzx"}, {"phrase": "ORD-20261201"}, {"contains": "1111"}):
                self.assertEqual(s.count({"text": text}), 0, text)
                for field in ("inputText", "outputText", "errorText"):
                    self.assertEqual(s.count({field: text}), 0, (field, text))
            self.assertEqual(s.count({"attributes": {"user.contact": "qzxjvw@example.com"}}), 0)
            self.assertEqual(s.count({"attributes": {"user.contact": "[EMAIL]"}}), 1)
            self.assertEqual(s.count({"text": {"words": "EMAIL"}}), 2)
            a = s.get_span({"traceId": "t", "spanId": "a"})
            self.assertEqual([a["input"], a["output"], a["error"]], ["Mail [EMAIL] about [ORDER]", "card <card>", "no mail to [EMAIL]"])
            self.assertEqual(a["attributes"], {"user": {"contact": ["[EMAIL]"]}, "n": 4111111111111111})
            self.assertEqual(a["events"], [{"name": "exception", "message": "[EMAIL]"}])
            # Not masked: ids and the span name.
            self.assertEqual([a["name"], a["userId"]], ["qzxjvw@example.com", "qzxjvw@example.com"])
            self.assertEqual(s.get_span({"traceId": "t", "spanId": "b"})["input"], "second [EMAIL]")
            self.assertEqual(s.get_scores("t")[0]["comment"], "from [EMAIL]")
            t = s.find_traces({"previewChars": 100})["traces"][0]
            self.assertEqual([t["inputPreview"], t["outputPreview"]], ["Mail [EMAIL] about [ORDER]", "card <card>"])
            self.assertEqual(s.find_sessions({})["sessions"][0]["firstInput"], "Mail [EMAIL] about [ORDER]")
            lines = "".join(s.export({})) + "".join(s.export_scores({}))
            self.assertTrue("Mail qzxjvw" not in lines and "4111 1111" not in lines and "Lane" not in lines and "from [EMAIL]" in lines)
            self.assertEqual(
                s.mask_counts(),
                {"rules": [{"name": "email", "masked": 6}, {"name": "credit_card", "masked": 1}, {"name": "order", "masked": 1}], "droppedAttributes": 1},
            )
        # No policy: no counts. A wrong rule makes the open raise.
        with Store.open(new_dir(), **QUIET) as plain:
            self.assertIsNone(plain.mask_counts())
        with self.assertRaisesRegex(MagpieError, "invalid mask policy: rule 1 .*no built-in rule"):
            Store.open(new_dir(), mask={"rules": [{"builtin": "person_name"}]}, **QUIET)
        with self.assertRaisesRegex(MagpieError, r'invalid mask policy: rule 1 \("x"\): pattern'):
            Store.open(new_dir(), mask={"rules": [{"name": "x", "pattern": "("}]}, **QUIET)
        with self.assertRaisesRegex(MagpieError, "unknown field `action`"):
            Store.open(new_dir(), mask={"rules": [{"builtin": "email", "action": "hash"}]}, **QUIET)

    # The upgrade in place (ANU-118). This package has no older format to upgrade from, so a store of its own
    # format is what the calls can be shown on: nothing to do, and nothing changed. (A real upgrade: the tests of
    # the engine and of the server in the build with the test format.)
    def test_upgrade_a_store_of_this_format_needs_nothing(self):
        d = new_dir()
        with Store.open(d, upgrade="auto", **QUIET) as s:
            s.write([{"traceId": "t", "spanId": "a", "kind": "llm_call", "startedAt": 1000}])
            # The check only reads: it runs while the store is open for writing.
            c = upgrade.check(d)
            self.assertEqual([c["needed"], c["kind"], c["from"], c["oldCopyBytes"], c["leftovers"]], [False, "none", c["to"], 0, []])
            # The other calls take the writer lock: refused while the store is open.
            with self.assertRaisesRegex(MagpieError, "another writer"):
                upgrade.run(d)

        def files():
            return sorted(os.path.join(r, f) for r, _, fs in os.walk(d) for f in fs)

        before = files()
        run = upgrade.run(d, **QUIET)
        self.assertEqual([run["kind"], run["from"], run["to"], run["generation"]], ["none", c["to"], c["to"], 1])
        self.assertEqual(upgrade.finalize(d)["oldCopyBytes"], 0)
        with self.assertRaisesRegex(MagpieError, "no upgrade to undo"):
            upgrade.undo(d)
        with self.assertRaisesRegex(MagpieError, "no upgrade to undo"):
            upgrade.undo(d, lose_writes=True)
        self.assertEqual(files(), before)
        with self.assertRaisesRegex(MagpieError, "no store at"):
            upgrade.check(new_dir())
        with self.assertRaisesRegex(MagpieError, "unknown variant `always`"):
            Store.open(new_dir(), upgrade="always", **QUIET)
        with Store.open(d, upgrade="never", **QUIET) as again:
            self.assertEqual(again.count({}), 1)

    # An upgrade of another process moves the store to a new folder in its folder, in one step: the record `store.json`
    # then names it. Made by hand here, because this package has no older format. A store that is open read-only says
    # so in every read, also in the counts, and does not go on with the old numbers.
    def test_upgrade_a_read_only_store_says_that_the_store_moved(self):
        d = new_dir()
        with Store.open(d, **QUIET) as s:
            s.write([{"traceId": "t", "spanId": "a", "kind": "llm_call", "startedAt": 1000}])
        r = Store.open(d, read_only=True, **QUIET)
        self.assertEqual([r.span_count(), r.trace_count()], [1, 1])
        gen = os.path.join(d, "gen-0000000002")
        os.mkdir(gen)
        for f in os.listdir(d):
            if f == "store.json" or f.endswith(".lock") or f.startswith("gen-"):
                continue
            a = os.path.join(d, f)
            (shutil.copytree if os.path.isdir(a) else shutil.copy)(a, os.path.join(gen, f))
        with open(os.path.join(d, "store.json")) as f:
            record = json.load(f)
        with open(os.path.join(d, "new-record"), "w") as f:
            json.dump({**record, "generation": 2}, f)
        os.replace(os.path.join(d, "new-record"), os.path.join(d, "store.json"))
        time.sleep(0.1)  # a read asks the record at most every 50 ms
        for read in (r.span_count, r.trace_count, r.segment_count, lambda: r.count({})):
            with self.assertRaisesRegex(MagpieError, "the store moved to another generation: open it again"):
                read()
        r.close()
        with Store.open(d, read_only=True, **QUIET) as again:
            self.assertEqual([again.span_count(), again.trace_count()], [1, 1])

    def test_why_traces_what_the_failed_runs_have_before_they_fail(self):
        # 12 runs that fail at the tool refund, all paid with a gift card; 12 good ones, paid with a visa card.
        rows = []
        for i in range(24):
            failed, t, at = i % 2 == 0, f"w{i}", 1000 + i * 1000
            rows += [
                {"traceId": t, "spanId": f"r{i}", "name": "support", "kind": "agent_run", "startedAt": at, "endedAt": at + 900},
                {"traceId": t, "spanId": f"o{i}", "parentSpanId": f"r{i}", "name": "order", "kind": "tool_call", "startedAt": at + 100, "endedAt": at + 200,
                 "output": f"order {i} was paid with a {'gift' if failed else 'visa'} card"},
                {"traceId": t, "spanId": f"f{i}", "parentSpanId": f"r{i}", "name": "refund", "kind": "tool_call", "startedAt": at + 300, "endedAt": at + 400,
                 **({"status": "error", "error": "no card to pay back to"} if failed else {"output": "done"})},
            ]
        with Store.open(new_dir(), **QUIET) as s:
            s.write(rows)
            s.commit()
            w = s.why_traces({"a": {"filter": {"hasError": True}}})
            self.assertEqual(w["compared"], "beforeFailure")
            self.assertEqual((w["a"]["runs"], w["a"]["failed"], w["b"]["runs"], w["b"]["failed"]), (12, 12, 12, 0))
            self.assertEqual(len(w["facts"]), 1)
            f = w["facts"][0]
            self.assertEqual((f["a"], f["b"]), ({"with": 12, "of": 12}, {"with": 0, "of": 12}))
            self.assertIn("gift", f["fact"])
            self.assertEqual(f["parts"][0]["tool"], "order")
            # The examples are runs of the failed group, with the step that has it.
            for e in f["examples"]:
                self.assertIn("gift", s.get_span({"traceId": e["traceId"], "spanId": e["spanId"]})["output"])
            # The error itself is in a list of its own.
            self.assertTrue(w["errors"] and all((e["a"]["with"], e["b"]["with"]) == (12, 0) for e in w["errors"]))
            # Groups that differ in nothing.
            ids = lambda n: [f"w{2 * i + (n if i < 6 else 1 - n)}" for i in range(12)]
            same = s.why_traces({"a": {"traceIds": ids(0)}, "b": {"traceIds": ids(1)}, "compare": "whole"})
            self.assertEqual((same["facts"], same["errors"], same["nothingElse"], same["notLookedAt"]), ([], [], True, []))
            for bad, why in [({"a": {}}, "why: the group a has no condition"), ({}, "missing field `a`"),
                             ({"a": {"filter": {"hasError": True}}, "limit": 0}, "why: limit must be 1 to 20")]:
                with self.assertRaises(MagpieError) as cm:
                    s.why_traces(bad)
                self.assertIn(why, str(cm.exception))


if __name__ == "__main__":
    unittest.main()
