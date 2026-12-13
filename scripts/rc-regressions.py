#!/usr/bin/env python3
"""Customer cases for magpie-server. Python 3.9+, no packages.

    python3 scripts/rc-regressions.py /path/to/magpie-server

Append Cases.test_refused_demo to run just that case. Each test owns its
store and processes. The server chooses both ports, except for a listener
held open by the bind-failure test.
"""

import contextlib
import http.client
import json
import re
import socket
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path


def span(i, name="invoke_agent", *, days_old=0, **attributes):
    start = time.time_ns() - days_old * 86_400 * 1_000_000_000
    return {
        "traceId": f"{i:032x}",
        "spanId": f"{i:016x}",
        "name": name,
        "startTimeUnixNano": str(start),
        "endTimeUnixNano": str(start + 10_000_000),
        "attributes": [
            {"key": k, "value": {"stringValue": v}} for k, v in attributes.items()
        ],
    }


def command(store, *extra, demo=False, port=0):
    return [
        BINARY, *(["demo"] if demo else []), "--dir", store,
        "--http-addr", f"127.0.0.1:{port}", "--grpc-addr", "127.0.0.1:0", *extra,
    ]


@contextlib.contextmanager
def server(store):
    # A file drains stderr even while the test is making requests.
    with tempfile.NamedTemporaryFile() as log:
        child = subprocess.Popen(command(store), stderr=log, stdout=log)
        try:
            deadline = time.monotonic() + 45
            while True:
                output = Path(log.name).read_bytes()
                match = re.search(rb"Send traces\s+http://127\.0\.0\.1:(\d+) ", output)
                if match:
                    port = int(match[1])
                    break
                if child.poll() is not None or time.monotonic() >= deadline:
                    raise RuntimeError(output.decode(errors="replace"))
                time.sleep(0.05)
            yield port
        finally:
            if child.poll() is None:
                child.terminate()
            try:
                child.wait(timeout=45)
            except subprocess.TimeoutExpired:
                child.kill()
                child.wait()
                raise
        if child.returncode:
            raise RuntimeError(Path(log.name).read_text(errors="replace"))


def request(port, path, body=None, status=200):
    with contextlib.closing(http.client.HTTPConnection("127.0.0.1", port, timeout=30)) as conn:
        if body is None:
            conn.request("GET", "/v1/" + path)
        else:
            conn.request("POST", "/v1/" + path, json.dumps(body), {"Content-Type": "application/json"})
        r = conn.getresponse()
        data = r.read()
        if r.status != status:
            raise AssertionError((path, r.status, data[:400]))
        if path == "export":
            return [json.loads(line) for line in data.splitlines()]
        return json.loads(data)


class Cases(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.store = folder.name

    def seed(self, *rows):
        # A graceful close commits before the next command opens this store.
        with server(self.store) as port:
            body = {"resourceSpans": [{"scopeSpans": [{"spans": rows}]}]}
            reply = request(port, "traces", body)
            self.assertEqual(int(reply.get("partialSuccess", {}).get("rejectedSpans", 0)), 0, reply)

    def retained(self):
        with server(self.store) as port:
            return sorted(int(row["traceId"], 16) for row in request(port, "export", {}))

    def test_refused_demo(self):
        """A refusal must leave both the old and recent customer run in place."""
        self.seed(span(1, days_old=1), span(2))
        self.assertEqual(self.retained(), [1, 2])
        cmd = command(self.store, "--retention", "1h", demo=True)
        result = subprocess.run(cmd, capture_output=True, text=True, timeout=45)
        self.assertNotEqual(result.returncode, 0, result.stderr)
        self.assertIn("demo", result.stderr)
        self.assertEqual(self.retained(), [1, 2], result.stderr)

    def test_busy_port(self):
        """Do not start deleting history before finding out whether serving is possible."""
        self.seed(span(1, days_old=1), span(2))
        self.assertEqual(self.retained(), [1, 2])
        with socket.socket() as listener:
            listener.bind(("127.0.0.1", 0))
            listener.listen()
            cmd = command(self.store, "--retention", "1h", port=listener.getsockname()[1])
            result = subprocess.run(cmd, capture_output=True, text=True, timeout=45)
        self.assertNotEqual(result.returncode, 0, result.stderr)
        self.assertIn("cannot listen", result.stderr)
        self.assertEqual(self.retained(), [1, 2], result.stderr)

    def test_tool_arguments(self):
        """These two calls update different customers. The target must survive mapping."""
        def update(i, customer):
            args = {"id": customer, "value": "Mumbai"}
            return span(i, "execute_tool update_address", **{"gen_ai.tool.call.arguments": json.dumps(args)})

        a, b = update(1, "orchard"), update(2, "harbour")
        self.seed(a, b)
        with server(self.store) as port:
            rows = request(port, "export", {})
            self.assertEqual(len(rows), 2)
            count = request(port, "count", {"text": "orchard"})["count"]
            diff = request(port, "traces/diff", {"a": a["traceId"], "b": b["traceId"]})
            with self.subTest("input"):
                self.assertIn("orchard", next(r for r in rows if r["traceId"] == a["traceId"])["input"])
            with self.subTest("search"):
                self.assertEqual(count, 1)
            with self.subTest("diff"):
                self.assertIsNotNone(diff["firstDifference"])
                self.assertIn("input", diff["firstDifference"]["differs"])

    def test_session_user(self):
        """An unset field in a template must not cancel the requested user."""
        self.seed(span(1, **{"session.id": "one", "user.id": "alice"}),
                  span(2, **{"session.id": "two", "user.id": "bob"}))
        with server(self.store) as port:
            q = {"userId": "alice"}
            self.assertEqual(request(port, "sessions/find", q)["count"], 1)
            q["filter"] = {"userId": None}
            rows = request(port, "sessions/find", q)["sessions"]
            self.assertEqual([row["userId"] for row in rows], ["alice"])

    def test_stats_invalid_step(self):
        """A bad relation must not be mistaken for a successful zero in a new store."""
        query = {"steps": [{"after": "missing"}]}
        with server(self.store) as port:
            request(port, "traces/find", query, status=400)
            request(port, "traces/stats", {"query": query}, status=400)

    def test_time_example(self):
        """The 400 for a bad time should also end with a usable request body."""
        with server(self.store) as port:
            error = request(port, "traces/find", {"from": "yesterday"}, status=400)["error"]
            self.assertIn("{", error)
            request(port, "traces/find", json.loads(error[error.index("{"):]))

    def test_span_dollars(self):
        """The Query API section promises the USD fields on detail responses too."""
        usage = {"gen_ai.request.model": "gpt-4o-mini",
                 "gen_ai.usage.input_tokens": "100", "gen_ai.usage.output_tokens": "20"}
        row = span(1, "chat", **usage)
        self.seed(row)
        with server(self.store) as port:
            trace = "traces/" + row["traceId"]
            summary = request(port, "traces/find", {})["traces"][0]
            self.assertGreater(summary["costUsd"], 0)
            fields = ["cost", "inputCost", "outputCost"]
            for path in [trace, trace + "/spans/" + row["spanId"]]:
                with self.subTest(path):
                    answer = request(port, path)
                    detail = answer["spans"][0] if path == trace else answer
                    raw = [detail[field] for field in fields]
                    self.assertEqual(raw, [summary[field + "Usd"] for field in fields])
                    self.assertEqual([detail.get(field + "Usd") for field in fields], raw)


if __name__ == "__main__":
    BINARY = sys.argv.pop(1)
    unittest.main(verbosity=2)
