# Types of the calls of the magpiedb package. The types of the spans, scores, queries and answers: _types.py, the same
# names at run time (`from magpiedb import Span`).

import os
from typing import Iterator, List, Optional, Sequence, Union

from typing_extensions import Unpack

from ._types import *

__all__ = ["Store", "MagpieError", "upgrade"]

class MagpieError(Exception):
    """An error from the magpie engine: invalid input, a closed or read-only store, a failed disk write."""

class Store:
    """A trace store in one folder. One writer per folder; any number of read-only stores."""

    def __init__(self, path: Union[str, os.PathLike[str]], **options: Unpack[Options]) -> None: ...
    @classmethod
    def open(cls, path: Union[str, os.PathLike[str]], **options: Unpack[Options]) -> "Store":
        """Opens or creates the store in `path`. The same as `Store(path, **options)`."""
    def write(self, spans: Sequence[Span]) -> int:
        """Adds spans (no check for an older version). Searchable after the next commit. Returns the count."""
    def upsert(self, spans: Sequence[Span]) -> int:
        """Adds spans, each replacing the stored span with the same traceId and spanId."""
    def write_scores(self, scores: Sequence[Score]) -> int:
        """Adds scores. A score replaces the one with the same target (trace, span or session), name, source, author
        and eval id. A batch with one invalid score is refused whole."""
    def delete_trace(self, trace_id: str) -> None:
        """Removes a trace: its spans, scores and summary. Takes effect at the next commit."""
    def drop_before(self, cutoff_ms: int) -> DropReport:
        """Retention: removes every span with `startedAt` before `cutoff_ms`, rounded DOWN to a whole hour. A trace
        with no span left goes with its summary and its scores; a trace that keeps spans gets its summary made again
        from them. Commits (first what was written so far, then the drop) and returns when the drop is durable."""
    def delete_traces(self, what: DeleteTraces) -> DeleteReport:
        """Deletes whole traces for privacy: every trace that `what` matches, with all its spans, its summary and its scores.

        Commits (first what was written so far, then the delete). When it returns, no query gives the deleted data. A span
        written after the call stays: it starts the trace again.

        The bytes of the deleted spans stay in the files of the store until `purge_deleted`.
        """
    def delete_user(self, user_id: str) -> DeleteReport:
        """All data of one user: `delete_traces({"userId": user_id})`."""
    def delete_session(self, session_id: str) -> DeleteReport:
        """One session: `delete_traces({"sessionId": session_id})`. The scores on the session go too."""
    def purge_deleted(self) -> PurgeReport:
        """Takes the bytes of deleted documents off the disk: writes again every segment that holds one, and waits for it.
        One call serves many deletes. The cost is the live documents of those segments (`docsRewritten`).

        Commits first, so the write log holds nothing from before the call. With `segmentsWithDeleted` 0 in the answer, no
        file of the store holds a document that was deleted before the call.
        """
    def commit(self) -> int:
        """Makes everything written so far durable and searchable. Returns the commit's operation stamp."""
    def search(self, query: SearchQuery) -> List[SpanRef]:
        """Matching spans, sorted by time: the rows of `search_page`."""
    def search_page(self, query: SearchQuery) -> SpanList:
        """One page of matching spans and the cursor of the next page."""
    def count(self, filter: Optional[Filter] = None) -> int: ...
    def get_trace(self, trace_id: str) -> List[StoredSpan]:
        """Every span of one trace with all fields, by startedAt, then spanId."""
    def get_scores(self, trace_id: str) -> List[StoredScore]:
        """Every score of one trace (on the trace and on its spans), by time, then name."""
    def get_session_scores(self, session_id: str) -> List[StoredScore]:
        """Every score on one session itself (`sessionId` of the score), by time, then name. The scores of its traces
        are in `get_scores`."""
    def aggregate_scores(self, query: ScoreAggregateQuery) -> List[ScoreRow]:
        """Sums of the scores with one name: per group the count, the average, percentiles and the count per label.
        Rows by key, or by `sort`, cut to `limit`. With `traces`, a trace field or a root attribute it is a join: it
        also reads one trace summary per distinct trace of the matching scores."""
    def trace_spans(self, query: TraceSpansQuery) -> TraceSpanList:
        """One page of the spans of a trace without their text, by startedAt, then spanId (the order of `get_trace`), with the
        count of all its spans.

        For a trace that is too big for `get_trace`: the list draws the tree, `get_span` gets the text of one step. Read
        from columns; only the parent ids are read from the stored spans of the page.
        """
    def get_span(self, key: SpanKey) -> Optional[StoredSpan]:
        """One span with all fields. None: no such span. Reads one stored span, not the trace. A span written more
        than once with `write`: the copy that started last."""
    def diff_traces(self, query: DiffQuery) -> TraceDiff:
        """Run diff: two traces lined up step by step, what differs at each pair, and the first step where they
        differ (`firstDifference`, with the reason in words). A trace with no span raises MagpieError
        (`diff: trace a not found ...`). Reads at most `maxSteps` spans of each run."""
    def check_contract(self, contract: Contract) -> CheckReport:
        """Checks a JSON rule on the traces as they are now. The answer is PASS, FAIL or UNKNOWN, with the traces that failed.
        Scope picks the traces. A missing value is UNKNOWN, not a pass."""
    def verify_contract(self, query: VerifyQuery) -> VerifyReport:
        """Checks a contract, then says whether it catches the known failures and leaves the known successes."""
    def why_traces(self, query: WhyQuery) -> WhyAnswer:
        """Why? Two groups of runs compared: what the runs of `a` have that the runs of `b` do not, as a short list of plain
        facts, each with its counts and two example runs. The facts show what goes together, not what led to what.

        The failed runs against the others: `{"a": {"filter": {"hasError": True}}}`.

        Reads the texts of at most `maxRuns` runs of each group, with half of the CPUs, one question at a time in the
        process.
        """
    def export(self, query: Optional[ExportQuery] = None) -> Iterator[str]:
        """Every span that matches, oldest first, as JSON Lines: one span per line, in the shape that `write` takes.

        Each item is a str of whole lines (each ended by "\\n"), at most a few MB. The next one is made when the loop asks
        for it, so memory stays small for a store of any size. A line has no line break inside, also not U+2028, U+2029 or
        U+0085 (`str.splitlines` is safe).

        The export reads the commit of the moment of the call: later writes and deletes are not in it. It keeps the files
        of that commit open until the loop ends; leave the loop (`break`) or call `.close()` on the iterator to give it up.
        """
    def export_scores(self, query: Optional[ScoreExportQuery] = None) -> Iterator[str]:
        """Every score (with a time range on `at`, if given) as JSON Lines, in the shape that `write_scores` takes.
        In no promised order."""
    def find_traces(self, query: TraceQuery) -> TraceList: ...
    def find_sessions(self, query: SessionQuery) -> SessionList:
        """One page of sessions with their sums and previews, newest first by default."""
    def get_session(self, session_id: str) -> Optional[SessionTraces]:
        """One session and its traces, oldest first. None: no trace has this session id."""
    def aggregate(self, query: AggregateQuery) -> List[GroupRow]:
        """Count and exact integer sums per group, over matching spans. Rows sorted by key."""
    def mask_counts(self) -> Optional[MaskCounts]:
        """What the `mask` option replaced since this store opened. None: the store has no mask policy, or is read-only."""
    def span_count(self) -> int: ...
    def trace_count(self) -> int: ...
    def segment_count(self) -> int: ...
    def disk_bytes(self) -> int:
        """Bytes of all files in the store directory."""
    def refresh(self) -> None:
        """Picks up commits made by the writer process (read-only stores also do this on their own)."""
    def close(self) -> None:
        """Commits, waits for merges and releases the writer lock. Later calls raise MagpieError."""
    def __enter__(self) -> "Store": ...
    def __exit__(self, *exc: object) -> None: ...

class upgrade:
    """The upgrade in place of a store that an older release wrote (an older file format).
    No store may be open for writing on the folder (the calls but `check` take its writer
    lock)."""

    @staticmethod
    def check(path: Union[str, os.PathLike[str]], **options: Unpack[Options]) -> UpgradeCheck:
        """What an upgrade would do. It only reads: no lock, no file."""
    @staticmethod
    def run(path: Union[str, os.PathLike[str]], **options: Unpack[Options]) -> UpgradeReport:
        """The upgrade. Until its last step the store is as it was (a failure changes nothing). After it the old
        files stay in the store folder as the old copy, until `finalize`; `undo` goes back to them."""
    @staticmethod
    def finalize(path: Union[str, os.PathLike[str]]) -> UpgradeReport:
        """Removes the old copy. After it there is no `undo`."""
    @staticmethod
    def undo(path: Union[str, os.PathLike[str]], lose_writes: bool = False) -> UpgradeReport:
        """Goes back to the old copy. Writes after the upgrade are lost: the call raises when there is one, unless
        `lose_writes`."""
