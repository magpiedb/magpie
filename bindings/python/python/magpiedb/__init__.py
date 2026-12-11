"""Magpie: a trace store for AI agents in one folder. Full-text search over span input and output, whole-trace
queries, and sums.

Each call sends its argument to the native module as JSON text. The native module parses it, runs the store call
and makes the answer with the GIL released (src/lib.rs), so other Python threads run while the engine works.
Types for every call and every field: __init__.pyi. Examples with answers: testdata/query-examples.json.
"""

import json
import os

from ._native import MagpieError
from ._native import open as _open

__all__ = ["Store", "MagpieError"]

# Compact JSON. NaN and infinity are refused (ValueError): they are not JSON, and no span field means them.
_dumps = json.JSONEncoder(allow_nan=False, separators=(",", ":")).encode
_loads = json.loads


def _chunks(export):
    """The chunks of an export, one at a time: the next one is made when the loop asks for it. A loop that is left
    early (break, an exception) gives the export up, which frees the files it holds."""
    try:
        while True:
            chunk = export.next()
            if chunk is None:
                return
            yield chunk
    finally:
        export.close()


class Store:
    """A trace store in one folder. One writer per folder; any number of read-only stores.

    ``Store.open(path, **options)`` and ``Store(path, **options)`` are the same. Use it in a ``with`` block, or call
    ``close()``: it commits what is left and frees the folder for another writer.
    """

    def __init__(self, path, **options):
        self._native = _open(os.fspath(path), _dumps(options))

    @classmethod
    def open(cls, path, **options):
        return cls(path, **options)

    def _call(self, op, arg=None):
        return _loads(self._native.call(op, _dumps(arg)))

    def write(self, spans):
        return self._call("write", spans)

    def upsert(self, spans):
        return self._call("upsert", spans)

    def write_scores(self, scores):
        return self._call("write_scores", scores)

    def delete_trace(self, trace_id):
        self._call("delete_trace", trace_id)

    def drop_before(self, cutoff_ms):
        return self._call("drop_before", cutoff_ms)

    def delete_traces(self, what):
        return self._call("delete_traces", what)

    def delete_user(self, user_id):
        return self._call("delete_traces", {"userId": user_id})

    def delete_session(self, session_id):
        return self._call("delete_traces", {"sessionId": session_id})

    def purge_deleted(self):
        return self._call("purge_deleted")

    def commit(self):
        return self._call("commit")

    def search(self, query):
        return self._call("search", query)

    def search_page(self, query):
        return self._call("search_page", query)

    def count(self, filter=None):
        return self._call("count", filter)

    def get_trace(self, trace_id):
        return self._call("get_trace", trace_id)

    def get_scores(self, trace_id):
        return self._call("get_scores", trace_id)

    def get_session_scores(self, session_id):
        return self._call("get_session_scores", session_id)

    def aggregate_scores(self, query):
        return self._call("aggregate_scores", query)

    def trace_spans(self, query):
        return self._call("trace_spans", query)

    def get_span(self, key):
        return self._call("get_span", key)

    def diff_traces(self, query):
        return self._call("diff_traces", query)

    def export(self, query=None):
        return _chunks(self._native.export("spans", _dumps(query)))

    def export_scores(self, query=None):
        return _chunks(self._native.export("scores", _dumps(query)))

    def find_traces(self, query):
        return self._call("find_traces", query)

    def find_sessions(self, query):
        return self._call("find_sessions", query)

    def get_session(self, session_id):
        return self._call("get_session", session_id)

    def aggregate(self, query):
        return self._call("aggregate", query)

    def mask_counts(self):
        return self._call("mask_counts")

    def span_count(self):
        return self._call("span_count")

    def trace_count(self):
        return self._call("trace_count")

    def segment_count(self):
        return self._call("segment_count")

    def disk_bytes(self):
        return self._call("disk_bytes")

    def refresh(self):
        self._call("refresh")

    def close(self):
        self._native.close()

    def __enter__(self):
        return self

    def __exit__(self, *exc):
        self.close()
