# Types of the magpiedb package (for type checkers only: `from magpiedb import Span` works under `if TYPE_CHECKING:`).
# These are the types of the Rust crate in their JSON shape, the same as in the Node package (index.d.ts) and the magpie-server
# API: camelCase keys, unknown keys refused, None = not set. Examples with answers: testdata/query-examples.json.
# Times are Unix milliseconds. Integers are exact at any size the engine stores (u64): Python ints have no limit.
# Keys that are Python keywords (`from`) need the TypedDict call form.
#
# THE DEPTH RULE, for the spans of `write` and `upsert` and for the filter of every query and delete.
# A span has at most 64 levels, a filter at most 32.
# In `attributes` and `events` of a span, a list or an object is one level, and what is in it is one level deeper.
# In a filter, of a query or of a delete, each `and`, `or`, `not` and each span condition of a trace filter (`root`, `anySpan`) is one level deeper than the filter it is in, and a list or an object in a value of `attributes` counts on from there.
# A deeper span or filter is refused.

import os
from typing import Any, Dict, Iterator, List, Literal, Optional, Sequence, Tuple, TypedDict, Union

from typing_extensions import Unpack

__all__ = ["Store", "MagpieError", "upgrade"]

Status = Literal["unset", "ok", "error"]

class _SpanRequired(TypedDict):
    traceId: str
    spanId: str
    #: `agent_run`, `model_generation`, `tool_call`, ... Exact match.
    kind: str
    startedAt: int

class Span(_SpanRequired, total=False):
    """One unit of work in an agent run: the agent run itself, a model call, a tool call."""

    #: None = the root span of the trace.
    parentSpanId: Optional[str]
    name: Optional[str]
    model: Optional[str]
    userId: Optional[str]
    sessionId: Optional[str]
    service: Optional[str]
    environment: Optional[str]
    tags: Optional[List[str]]
    #: None = still running. Write the span again with `upsert` when it ends.
    endedAt: Optional[int]
    inputTokens: Optional[int]
    outputTokens: Optional[int]
    #: US dollars. Stored as whole nano-dollars, so values round to 9 decimals.
    cost: Optional[float]
    status: Optional[Status]
    #: Error message. A span counts as failed when `status` is `'error'` or `error` is set.
    error: Optional[str]
    input: Optional[str]
    output: Optional[str]
    #: A JSON object. Each leaf value can be filtered by exact match (`Filter.attributes`). The depth rule holds for
    #: it (the top of this file).
    attributes: Optional[Dict[str, Any]]
    #: A JSON array of span events. Stored, not indexed. The depth rule holds for it, as for `attributes`.
    events: Optional[List[Any]]
    #: Input tokens that the provider read from its cache. A PART of `inputTokens`, never added to it: `inputTokens`
    #: counts every input token, the cached ones too (the rule of the OpenTelemetry GenAI conventions). Anthropic
    #: reports input tokens WITHOUT the cached ones: add the three counts for `inputTokens`. A span with more cached
    #: tokens than input tokens is refused.
    cacheReadTokens: Optional[int]
    #: Input tokens that the provider wrote to its cache. A part of `inputTokens`, like `cacheReadTokens`.
    cacheWriteTokens: Optional[int]
    #: Output tokens that the model used to reason. A PART of `outputTokens`, never added to it. Google reports
    #: output tokens WITHOUT the thinking tokens: add the two counts for `outputTokens`.
    reasoningTokens: Optional[int]
    #: Time to first token: milliseconds from `startedAt` to the first piece of the answer. None: not known.
    timeToFirstTokenMs: Optional[int]
    #: The part of `cost` for the input tokens (cached ones too), US dollars. `cost` stays the total; when `cost` is
    #: not given and a part is, `cost` is the sum of the parts.
    inputCost: Optional[float]
    #: The part of `cost` for the output tokens (reasoning too).
    outputCost: Optional[float]
    #: The cost was computed from a price table (the `prices` option) when the span was written.
    costComputed: Optional[bool]

class _SpanUsage(TypedDict, total=False):
    """The keys of a span that are left out of every answer when they are 0, False or not set."""

    cacheReadTokens: int
    cacheWriteTokens: int
    reasoningTokens: int
    timeToFirstTokenMs: int
    inputCost: float
    outputCost: float
    costComputed: bool

class StoredSpan(_SpanUsage):
    """A span as `get_trace` returns it: every key is present, but the usage keys that the span does not have."""

    traceId: str
    spanId: str
    parentSpanId: Optional[str]
    name: str
    kind: str
    model: Optional[str]
    userId: Optional[str]
    sessionId: Optional[str]
    service: Optional[str]
    environment: Optional[str]
    tags: List[str]
    startedAt: int
    endedAt: Optional[int]
    inputTokens: int
    outputTokens: int
    cost: Optional[float]
    status: Status
    error: Optional[str]
    input: str
    output: str
    attributes: Optional[Dict[str, Any]]
    events: Optional[List[Any]]

#: number: any finite number (also when no type is given). boolean: 0 or 1; its average is the share of true.
#: category: the label is the result; the value is not in an average.
ScoreType = Literal["number", "boolean", "category"]

class _ScoreRequired(TypedDict):
    name: str
    at: int

class Score(_ScoreRequired, total=False):
    """A number or a label on one target: a trace (`traceId`), a span of a trace (`traceId` and `spanId`), or a
    session (`sessionId`, and no `traceId`). Scores with the same target, name, source, author and eval id replace
    each other. Checked when it is written: one target; a boolean is 0 or 1; a category has a label."""

    #: Left out for a score on a session.
    traceId: Optional[str]
    #: None = the score is on the whole trace.
    spanId: Optional[str]
    #: The score is on this session, not on a trace. `get_session_scores` lists it. It goes with `delete_session`,
    #: and when a `delete_traces` or a `drop_before` removes the last trace of the session.
    sessionId: Optional[str]
    #: A finite number. A score with a label may have none: it is then a category, stored with the value 0.
    value: Optional[float]
    label: Optional[str]
    #: The kind of giver: "human", "llm-judge", "code", ... (free text).
    source: Optional[str]
    #: A comment, or the reason a judge gave.
    comment: Optional[str]
    #: Default: a number, or a category when the score has a label and no value.
    type: Optional[ScoreType]
    #: Who gave it: a user id, or the name of a judge. Two authors can each have a score with one name on one target.
    authorId: Optional[str]
    #: The eval that made it: an evaluator and its version, a score config, or one run of an experiment. Two runs
    #: keep one score each on the same target.
    evalId: Optional[str]

class _StoredScoreAlways(TypedDict):
    spanId: Optional[str]
    name: str
    value: float
    label: Optional[str]
    source: Optional[str]
    comment: Optional[str]
    at: int

class StoredScore(_StoredScoreAlways, total=False):
    """A score as `get_scores` and `get_session_scores` return it. `traceId` is absent for a score on a session;
    `sessionId`, `type`, `authorId` and `evalId` are absent when not set."""

    traceId: str
    sessionId: str
    type: ScoreType
    authorId: str
    evalId: str

class _Words(TypedDict):
    words: str

class _Phrase(TypedDict):
    phrase: str

class _Contains(TypedDict):
    contains: str

class _Prefix(TypedDict):
    prefix: str

#: Words: every part between spaces must occur (in input or output). A part of several words (`e-mail`,
#: `user@example.com`, a run of Thai or Chinese characters) is found together, in its order.
#: Phrase: the words next to each other, in order.
#: Contains: the string as typed for `LIKE '%...%'`, also inside words. One piece is found anywhere in a word:
#: `und` finds `refund`, `funding`, `REFUNDED`. With a space or a sign in it, the first piece is the end of a word,
#: the last piece is the start of a word, the pieces between are whole words, all next to each other: `fund pol`
#: finds `refund policy`. Signs and spaces are not in the index: `a-b`, `a b` and `a,b` are the same.
#: Prefix: as phrase, but the last word may go on: `refund` finds `refunded`, `refund pol` finds `refund policy`.
#: Contains and prefix read the list of different words of the store: a short piece matches many words and is
#: slower. Several pieces that match more than 16,384 different words in one segment are an error.
#: A phrase of 4,096 positions or more is an error (a position is a word, or a word of 256 bytes or more between
#: two words). Phrase, contains and prefix are one phrase each; in words, each part between spaces is one.
#: A phrase with 64 or more words of 256 bytes or more in a row between two of its words is an error too.
Text = Union[_Words, _Phrase, _Contains, _Prefix]

AttributeValue = Union[str, int, float, bool]

#: Conditions on one span. All set conditions must hold. `{}` matches every span.
#: `from`: startedAt >= from. `to`: startedAt < to. `tag`: the span has this tag. `hasError`: failed spans, or spans
#: that did not fail. `rootOnly`: only spans with no parent. `attributes`: exact match on attribute values, as
#: (path, value) pairs (`[("user.plan", "pro")]` matches `{"user": {"plan": "pro"}}`) or a dict of path: value.
#: `and`, `or`, `not` hold filters of the same shape, so a filter is a tree. `and`: every one of them holds. `or`: at
#: least one holds (an empty list matches no span). `not`: this filter does not hold (`{"not": {"model": "x"}}` also
#: matches the spans with no model). `errorText`: text to find in the span's `error` message, by the rules of `text`
#: (which looks in input and output only).
Filter = TypedDict(
    "Filter",
    {
        "text": Optional[Text],
        "errorText": Optional[Text],
        "traceId": Optional[str],
        "kind": Optional[str],
        "model": Optional[str],
        "userId": Optional[str],
        "sessionId": Optional[str],
        "name": Optional[str],
        "service": Optional[str],
        "environment": Optional[str],
        "tag": Optional[str],
        "hasError": Optional[bool],
        "from": Optional[int],
        "to": Optional[int],
        "rootOnly": Optional[bool],
        "attributes": Union[Sequence[Union[Tuple[str, AttributeValue], List[AttributeValue]]], Dict[str, AttributeValue], None],
        "and": Optional[List["Filter"]],
        "or": Optional[List["Filter"]],
        "not": Optional["Filter"],
    },
    total=False,
)

#: newest: startedAt descending. oldest: ascending. Ties: spanId, then traceId ascending (spans); traceId ascending
#: (traces).
Sort = Literal["newest", "oldest"]

class SearchQuery(TypedDict, total=False):
    filter: Optional[Filter]
    sort: Optional[Sort]
    #: Default 50.
    limit: Optional[int]
    #: The `nextCursor` of the page before: this page starts right after it. The rule while writes go on:
    #: `TraceQuery.cursor`.
    cursor: Optional[str]
    #: Give each row the first `previewChars` characters of the span's input and output (each row reads its stored span).
    previewChars: Optional[int]

class _SpanRefRequired(TypedDict):
    traceId: str
    spanId: str
    startedAt: int

class SpanRef(_SpanRefRequired, total=False):
    #: Only when the query has `previewChars`.
    inputPreview: str
    outputPreview: str

class SpanList(TypedDict):
    """One page of `search_page`."""

    spans: List[SpanRef]
    #: Give it back as `cursor` for the next page. None: no row after this page (at the time of the call).
    nextCursor: Optional[str]

class _TraceSpansRequired(TypedDict):
    traceId: str

class TraceSpansQuery(_TraceSpansRequired, total=False):
    #: Default 50. 0: only the count.
    limit: Optional[int]
    #: The `nextCursor` of the page before.
    cursor: Optional[str]

class _TraceSpanRequired(TypedDict):
    """One span of a trace without its text: what a trace view needs for the tree and the timeline. The fields have
    the names and the values of the same fields of a span."""

    spanId: str
    parentSpanId: Optional[str]
    #: "" when the span has no name.
    name: str
    kind: str
    model: Optional[str]
    startedAt: int
    endedAt: Optional[int]
    #: `status` is "error" or `error` is set. The status and the message are in the full span (`get_span`).
    hasError: bool
    inputTokens: int
    outputTokens: int
    #: US dollars.
    cost: Optional[float]

class TraceSpan(_TraceSpanRequired, total=False):
    #: As in a span, and like there left out when 0 or not set.
    cacheReadTokens: int
    cacheWriteTokens: int
    reasoningTokens: int
    timeToFirstTokenMs: int
    inputCost: float
    outputCost: float

class TraceSpanList(TypedDict):
    """One page of `trace_spans`."""

    #: All spans of the trace, not only the returned ones.
    count: int
    spans: List[TraceSpan]
    #: Give it back as `cursor` for the next page. None: no span after this page (at the time of the call).
    nextCursor: Optional[str]

class SpanKey(TypedDict):
    traceId: str
    spanId: str

class _DiffQueryRequired(TypedDict):
    #: The trace id of the run to compare with (for example the run that worked).
    a: str
    #: The trace id of the other run (for example the run that failed).
    b: str

class DiffThresholds(TypedDict, total=False):
    """When a time, a token count or a cost of two paired steps differs: the larger is at least the ratio times the
    smaller, and larger by at least the floor. Each left out: its default. The answer gives every value used."""

    #: Default 2.
    durationRatio: Optional[float]
    #: Default 250.
    durationMs: Optional[int]
    #: Of input plus output tokens. Default 2.
    tokenRatio: Optional[float]
    #: Default 100.
    tokens: Optional[int]
    #: Default 2.
    costRatio: Optional[float]
    #: US dollars. Default 0.001.
    cost: Optional[float]

class DiffQuery(_DiffQueryRequired, total=False):
    """The arguments of `diff_traces` (run diff)."""

    #: Steps read of each run, the first by start time: 1 to 2000. Default 500.
    maxSteps: Optional[int]
    #: Characters of each preview of a step's input, output and error: 0 to 1000. Default 200.
    previewChars: Optional[int]
    thresholds: Optional[DiffThresholds]

#: A pair with no difference that matters, a pair with one, a step of A with no pair, a step of B with no pair.
DiffChange = Literal["same", "changed", "onlyA", "onlyB"]
#: A field of a pair that differs. `name` is compared without the model and tool names; `duration`, `tokens`, `cost`
#: by the thresholds.
DiffField = Literal["kind", "name", "tool", "model", "input", "output", "error", "duration", "tokens", "cost"]

class _DiffStepRequired(TypedDict):
    #: Its place in `steps` (tree order: a parent before its children, siblings by start).
    index: int
    spanId: str
    #: 0 for a top step.
    depth: int
    name: str
    kind: str
    startedAt: int
    #: `startedAt` minus the start of the run's first step.
    offsetMs: int
    inputPreview: str
    #: The characters of the whole input.
    inputChars: int
    outputPreview: str
    outputChars: int

class DiffStep(_DiffStepRequired, total=False):
    """One step (span) of a run of a diff. Fields that are 0, False or not set are left out."""

    parentSpanId: str
    #: The attribute `gen_ai.tool.name`.
    tool: str
    model: str
    endedAt: int
    #: Left out when the span has no end.
    durationMs: int
    hasError: bool
    errorPreview: str
    errorCut: bool
    inputTokens: int
    outputTokens: int
    #: US dollars.
    cost: float
    #: The input is longer than its preview.
    inputCut: bool
    outputCut: bool

class _DiffRunRequired(TypedDict):
    traceId: str
    #: Spans of the trace in the store (each copy of a span id counts).
    spanCount: int
    stepCount: int
    #: Not every span was read (more than maxSteps, or more than 256 MiB of text): the steps are the first by start.
    truncated: bool
    durationMs: int
    #: Steps that failed.
    errors: int
    steps: List[DiffStep]

class DiffRun(_DiffRunRequired, total=False):
    inputTokens: int
    outputTokens: int
    #: US dollars: the sum of the costs of the steps that have one.
    cost: float

class _DiffRowRequired(TypedDict):
    #: The index of the step in `a["steps"]`; None: a step of B only.
    a: Optional[int]
    #: The index of the step in `b["steps"]`; None: a step of A only.
    b: Optional[int]
    depth: int
    change: DiffChange

class DiffRow(_DiffRowRequired, total=False):
    #: What differs and matters.
    differs: List[DiffField]
    #: Texts that differ only in ids and times: not a difference.
    sameExceptIds: List[DiffField]
    #: B's time over A's, when the time differs.
    durationRatio: float
    tokenRatio: float
    costRatio: float

class _FirstDifferenceRequired(TypedDict):
    #: The index of the row in `alignment`.
    row: int
    a: Optional[int]
    b: Optional[int]
    change: DiffChange
    at: Literal["start", "end"]
    #: The difference in words: `A[2] and B[2], tool_call "lookup": failed only in B`. `A[i]` is `a["steps"][i]`.
    summary: str

class FirstDifference(_FirstDifferenceRequired, total=False):
    """The first row of the alignment where something that matters differs. What a step starts with (kind, name,
    tool, model, input; a step of one run only) counts at its row; its result (output, error, time, tokens, cost)
    after the rows of its children."""

    differs: List[DiffField]

DiffCounts = TypedDict("DiffCounts", {"same": int, "changed": int, "onlyA": int, "onlyB": int})

class TraceDiff(TypedDict):
    """The answer of `diff_traces`."""

    #: None: the runs do the same steps (as far as they were read).
    firstDifference: Optional[FirstDifference]
    #: The first input of each run is the same (ids and times aside): every difference counts for firstDifference in
    #: order. False: other inputs, so firstDifference looks first at what the runs did (a step of one run only, another
    #: kind, name, tool or model, a failure of one run only), then at time, tokens and cost, texts last.
    sameInput: bool
    counts: DiffCounts
    a: DiffRun
    b: DiffRun
    #: Every step of both runs once, in tree order.
    alignment: List[DiffRow]
    #: The thresholds used.
    thresholds: DiffThresholds

class ExportQuery(TypedDict, total=False):
    #: Every span that matches; left out: every span of the store. A time range is `{"from": a, "to": b}`.
    filter: Optional[Filter]

#: `from`, `to`: at >= from and at < to (ms), the time of the score, not of its trace.
ScoreExportQuery = TypedDict("ScoreExportQuery", {"from": Optional[int], "to": Optional[int]}, total=False)

class NumRange(TypedDict, total=False):
    """A range of one total of a trace: min <= value <= max; each end may be left out. A trace with no value for the
    total (a duration, while no span has ended) is in no range, not even `{}`. min above max matches no trace."""

    min: Optional[int]
    max: Optional[int]

#: Conditions on a whole trace. `userId`: the root span's user, or else the user of the earliest span that has one.
#: `name`: the name of the root span. `hasError`: traces with a failed span, or traces with none. `from` / `to`: the
#: trace started at or after / before this time (a trace starts when its earliest span starts). `tag`, `service`,
#: `environment`: a span of the trace has this value.
#: `spanCount`, `errorCount`, `inputTokens`, `outputTokens`, `totalTokens`, `costNanos`, `durationMs`: ranges of the
#: totals of the trace (the keys of `TraceRef`; one dollar is `{"min": 10**9}` nano-dollars; the duration is the end
#: of the latest span minus the start of the earliest, and a trace with no ended span has none).
#: `root`: the root span of the trace (`TraceRef.rootSpanId`) meets these conditions. `anySpan`: for each entry, a
#: span of the trace meets it. `anyScore`: for each entry, a score of the trace meets it.
#: `and`, `or`, `not` hold filters of the same shape, as in `Filter`: `{"not": {"anySpan": [{"kind": "tool_call"}]}}`
#: is the traces with no tool call. An empty `or` matches no trace.
TraceFilter = TypedDict(
    "TraceFilter",
    {
        "traceId": Optional[str],
        "userId": Optional[str],
        "sessionId": Optional[str],
        "name": Optional[str],
        "hasError": Optional[bool],
        "from": Optional[int],
        "to": Optional[int],
        "tag": Optional[str],
        "service": Optional[str],
        "environment": Optional[str],
        "spanCount": Optional[NumRange],
        "errorCount": Optional[NumRange],
        "inputTokens": Optional[NumRange],
        "outputTokens": Optional[NumRange],
        "totalTokens": Optional[NumRange],
        "costNanos": Optional[NumRange],
        "durationMs": Optional[NumRange],
        "root": Optional[Filter],
        "anySpan": Optional[List[Filter]],
        "anyScore": Optional[List["ScoreFilter"]],
        "and": Optional[List["TraceFilter"]],
        "or": Optional[List["TraceFilter"]],
        "not": Optional["TraceFilter"],
    },
    total=False,
)

class _ScoreFilterRequired(TypedDict):
    name: str

# `from` is a Python keyword: these keys are given as strings.
_ScoreFilterOptional = TypedDict(
    "_ScoreFilterOptional",
    {
        # value >= min
        "min": Optional[float],
        # value <= max
        "max": Optional[float],
        "label": Optional[str],
        "source": Optional[str],
        "authorId": Optional[str],
        "evalId": Optional[str],
        # at >= from (ms): the time of the score, not of its trace.
        "from": Optional[int],
        # at < to (ms).
        "to": Optional[int],
    },
    total=False,
)

class ScoreFilter(_ScoreFilterRequired, _ScoreFilterOptional):
    """Conditions on a score; all set conditions must hold. In `anyScore`: on the scores of a trace (on the trace or
    on one of its spans; a score on a session is no score of a trace). In `aggregate_scores`: on the scores that are
    summed."""

#: A field of `Step` `same`.
SameField = Literal["name", "kind", "model", "userId", "sessionId", "service", "environment"]

#: One step of a step search (`TraceQuery` `steps`). A plain step (no `count`, no `none`) takes one span; two plain
#: steps never take the same span. A step with none of `after`, `before`, `childOf`, `parentOf`, `descendantOf`,
#: `ancestorOf` comes after the last plain step above it (if there is one); a step that names a relation has only the
#: relations it names. A relation names a plain step above it, by its `as`, and joins two different spans.
#: `as`: a name of the step. `span`: the conditions on the span, as an entry of `anySpan` (default: any span).
#: `after` / `before`: the span starts at or after / at or before the start of the span of that step (two spans with
#: one start are each after the other). `childOf`: that step's span is the parent; `parentOf`: the other way;
#: `descendantOf`: the span is inside that step's span (its parent, the parent of its parent, ...); `ancestorOf`:
#: the other way. `same`: these fields have a value, the same as in the span of each step that this step names.
#: `count`: the number of different spans (span ids) that meet this step and its relations is in this range; such a
#: step takes no one span, and no step may name it. `none`: no span meets this step (`count` `{"max": 0}`).
#: `{"steps": [{"span": {"text": {"words": "refund"}}}, {"span": {"kind": "tool_call", "hasError": True}}]}`: the
#: word refund, then a failed tool call.
Step = TypedDict(
    "Step",
    {
        "as": Optional[str],
        "span": Optional[Filter],
        "after": Optional[str],
        "before": Optional[str],
        "childOf": Optional[str],
        "parentOf": Optional[str],
        "descendantOf": Optional[str],
        "ancestorOf": Optional[str],
        "same": Optional[List[SameField]],
        "count": Optional[NumRange],
        "none": Optional[bool],
    },
    total=False,
)

class TraceQuery(TypedDict, total=False):
    """Traces that match `filter`, whose root span matches `root`, that have at least one matching span for each
    `anySpan` entry, and at least one matching score for each `anyScore` entry. Different entries may match different
    spans. `root`, `anySpan` and `anyScore` mean the same as in `TraceFilter`; here they are for the query with no
    `or` and no `not`. `steps` must hold too."""

    filter: Optional[TraceFilter]
    #: The root span of the trace meets these conditions. The root is `TraceRef.rootSpanId`: the earliest span with no
    #: parent, or the earliest span when every span has a parent. (`rootOnly` in `anySpan` is another question: some
    #: span with no parent.)
    root: Optional[Filter]
    anySpan: Optional[List[Filter]]
    anyScore: Optional[List[ScoreFilter]]
    #: Step search: spans of the trace that meet these steps, in order, in the tree, in counts, and steps that must
    #: not happen. At most 16 steps. Only here, not in `TraceFilter`. A query that would check more than 50,000
    #: traces, read more than 200,000 spans of the steps or 200,000 parents, or do more than 20,000,000 steps of work
    #: is an error that says how to narrow it.
    steps: Optional[List[Step]]
    #: By trace start; ties by trace id ascending.
    sort: Optional[Sort]
    #: 0 = only the count. Default 50.
    limit: Optional[int]
    #: The `nextCursor` of the page before: this page starts right after it (no offset). A cursor is a position in
    #: the sort order, not a saved result: each page is read as of its own call. A trace whose start does not
    #: change is returned exactly once, in order, also while writes go on; a new trace that sorts before the
    #: position (with "newest": newer than page 1) is not returned and does not shift later pages. A trace whose
    #: start moves during the walk can come twice or not at all. Another sort, or a cursor of the other list, is an
    #: error.
    cursor: Optional[str]
    #: Give each trace the first `previewChars` characters of its root span's input and output. A root with no input:
    #: the input of the earliest span that has one (start, then span id). A root with no output: the output of the
    #: span that ended last among those that have one (ties: earlier start, then smaller span id). Up to 200 characters
    #: come from the trace's summary (no stored span is read); with more, the stored span of each longer text is read.
    previewChars: Optional[int]

class WhyGroup(TypedDict, total=False):
    """A group of runs: the conditions of a `TraceQuery`, or trace ids. All that are set must hold; at least one is
    set."""

    #: These runs (at most 100000). An id that is not in the store is left out, and `notLookedAt` says so.
    traceIds: Optional[List[str]]
    filter: Optional[TraceFilter]
    root: Optional[Filter]
    anySpan: Optional[List[Filter]]
    anyScore: Optional[List[ScoreFilter]]
    steps: Optional[List[Step]]

class _WhyQueryRequired(TypedDict):
    #: The runs to explain: the failed ones, the new release.
    a: WhyGroup

class WhyQuery(_WhyQueryRequired, total=False):
    """The arguments of `why_traces`."""

    #: The runs to compare with. Left out: every other run of the same time range, and when most runs of `a` failed
    #: (80%), only those that did not fail.
    b: Optional[WhyGroup]
    #: "beforeFailure": of each failed run of `a` only what it had before its first failed step, with the whole runs
    #: of `b`. "auto" (the default): that, when at least 80% of the runs of `a` and at most 20% of `b` failed, else
    #: "whole".
    compare: Optional[Literal["auto", "whole", "beforeFailure"]]
    #: Facts in the answer: 1 to 20. Default 5.
    limit: Optional[int]
    #: Runs read of each group: 10 to 10000. Default 2000. Of a bigger group a fixed random sample is read, and
    #: `sample` says so.
    maxRuns: Optional[int]
    #: 100 to 60000. Default 10000. At the limit the answer has what was found until then, and `notLookedAt` says so.
    timeLimitMs: Optional[int]

#: "word", "phrase": in a text. "value": a field of a step has a value. "order": a step starts before another.
#: "repeat": a step ran this often or more. "more": more tokens, or a longer time. "failedStep": the first step that
#: failed. "together": two of these in one run.
WhyKind = Literal["word", "phrase", "value", "order", "repeat", "more", "failedStep", "together"]

class _WhyPartRequired(TypedDict):
    kind: WhyKind
    #: Where. Words and phrases: "input", "output", "error", "toolResult" or "attributes.<path>". Values: "name",
    #: "kind", "model", "userId", "service", "environment", "tag", "tool" or "attributes.<path>". Orders, repeats and
    #: the failed step: "step". More: "tokens" or "durationMs".
    field: str
    #: The words (lower case, as the search takes them), the value, the name of the first step, or the number.
    text: str

class WhyPart(_WhyPartRequired, total=False):
    """One thing that a run has."""

    #: "user": a user wrote these words. They are in the input of the first step of the run (a plain text, not of a
    #: tool or a model call) or in a message with the role "user". Left out when that is not sure.
    by: Literal["user"]
    #: Of "toolResult": the tool.
    tool: str
    #: Of an order: the step that starts after it.
    then: str
    #: Of a repeat: this many times or more.
    times: int
    #: How many words the whole text has that goes with these words, when it is longer.
    words: int
    #: The start of that text, at most 240 characters.
    longer: str

#: Runs with a fact, of the runs that were counted.
WhyCount = TypedDict("WhyCount", {"with": int, "of": int})

class _WhyExampleRequired(TypedDict):
    traceId: str

class WhyExample(_WhyExampleRequired, total=False):
    #: The step that has it. Left out for a total of the run.
    spanId: str

class _WhyFactRequired(TypedDict):
    #: In words: `an output has the word "quota"`.
    fact: str
    kind: WhyKind
    #: One thing, or two that are in the same run.
    parts: List[WhyPart]
    a: WhyCount
    b: WhyCount
    #: True: counted on every run of both groups. False: on the runs that were read.
    allRuns: bool
    #: How many other words, phrases, values and steps go with this fact and say nothing more.
    folded: int
    #: Two runs of `a` with it (one, when there is only one).
    examples: List[WhyExample]

class WhyFact(_WhyFactRequired, total=False):
    """Something that the runs of `a` have more often than the runs of `b`."""

    #: The index of another fact of the list: this one is in some of the runs of that one. Left out when it stands
    #: alone.
    inside: int
    #: Other things in the same runs. Left out when empty.
    sameRuns: List[WhyPart]

class WhyRuns(TypedDict):
    #: How the sentences of the answer call the runs of the group: "failed runs", "good runs", 'runs with the tag "v2"'.
    name: str
    #: The group in words.
    what: str
    #: Runs in the group.
    runs: int
    #: Of those, the runs that were read.
    read: int
    #: Of `runs`, those with a failed step.
    failed: int
    #: The middle run has this many steps.
    steps: int

class WhyWork(TypedDict):
    spansLookedAt: int
    spansRead: int
    textBytes: int
    newTextBytes: int
    things: int
    pairs: int
    memoryBytes: int
    threads: int
    ms: int

class WhyAnswer(TypedDict):
    """The answer of `why_traces`."""

    #: The answer in one or two sentences.
    summary: str
    #: How the runs of `a` fail: words of their errors, and the first step that failed. At most three.
    errors: List[WhyFact]
    #: The surest first. Empty: nothing that was compared separates the groups.
    facts: List[WhyFact]
    #: True: everything was looked at, and no other thing of these kinds separates the groups. False: see
    #: `notLookedAt`.
    nothingElse: bool
    #: What was cut, left out or not looked at, one sentence each.
    notLookedAt: List[str]
    #: What else to know about the groups: they have other lengths, other days.
    notes: List[str]
    #: What `facts` compared of a failed run of `a`.
    compared: Literal["whole", "beforeFailure"]
    a: WhyRuns
    b: WhyRuns
    #: On how many runs the answer stands.
    sample: str
    #: What was compared, for a person.
    lookedAt: List[str]
    #: What the answer cost.
    work: WhyWork

class _TraceRefRequired(TypedDict):
    traceId: str
    #: The span with no parent. If the trace has none, its earliest span.
    rootSpanId: str
    #: Start of the earliest span.
    startedAt: int
    #: End of the latest span. None while no span has ended.
    endedAt: Optional[int]
    name: Optional[str]
    userId: Optional[str]
    sessionId: Optional[str]
    spanCount: int
    errorCount: int
    inputTokens: int
    outputTokens: int
    costNanos: int

class TraceRef(_TraceRefRequired, total=False):
    #: Only when the query has `previewChars`.
    inputPreview: str
    outputPreview: str
    #: Parts of `inputTokens`, of `outputTokens` and of `costNanos`, summed over the spans. Left out when 0.
    cacheReadTokens: int
    cacheWriteTokens: int
    reasoningTokens: int
    inputCostNanos: int
    outputCostNanos: int
    #: Time to first token of the trace: milliseconds from its start to the earliest first token of any of its spans
    #: (the start of that span plus its `timeToFirstTokenMs`). Left out when no span has one.
    timeToFirstTokenMs: int
    #: Only when the query has `steps`: for each step, the span ids of the match (the earliest). A plain step gives
    #: one span, a `count` step the spans it counted (by start), a `none` step none.
    stepSpans: List[List[str]]

class TraceList(TypedDict):
    #: All matching traces, not only the returned ones (and not only those after the cursor).
    count: int
    traces: List[TraceRef]
    #: Give it back as `cursor` for the next page. None: no trace after this page (at the time of the call).
    nextCursor: Optional[str]

#: `userId`: the user of the session (of its earliest trace that has one). `from` / `to`: the session started at or
#: after / before this time (a session starts when its earliest trace starts).
SessionFilter = TypedDict(
    "SessionFilter",
    {
        "userId": Optional[str],
        "from": Optional[int],
        "to": Optional[int],
    },
    total=False,
)

class SessionQuery(TypedDict, total=False):
    filter: Optional[SessionFilter]
    #: By session start; ties by session id ascending. Default newest.
    sort: Optional[Sort]
    #: 0 = only the count. Default 50.
    limit: Optional[int]
    #: The `nextCursor` of the page before: this page starts right after it. The rule while writes go on: `TraceQuery.cursor`.
    cursor: Optional[str]

class _SessionUsage(TypedDict, total=False):
    #: Parts of `inputTokens`, of `outputTokens` and of `costNanos`, summed over the traces. Left out when 0.
    cacheReadTokens: int
    cacheWriteTokens: int
    reasoningTokens: int
    inputCostNanos: int
    outputCostNanos: int

class SessionRef(_SessionUsage):
    """One session: the traces with this `sessionId` (a trace's session is its root span's, or else its earliest
    span's that has one). First trace: the earliest (start, then traceId). Last trace: the latest (start descending,
    then traceId ascending)."""

    sessionId: str
    #: The user of the earliest trace that has one.
    userId: Optional[str]
    #: Start of the first trace.
    startedAt: int
    #: The latest end of a trace. None while no span has ended.
    endedAt: Optional[int]
    traceCount: int
    spanCount: int
    errorCount: int
    inputTokens: int
    outputTokens: int
    costNanos: int
    firstTraceId: str
    lastTraceId: str
    #: The first 200 characters (code points) of the input of the first trace (the rule of `TraceQuery.previewChars`).
    firstInput: str
    #: The first 200 characters of the output of the last trace (the same rule).
    lastOutput: str

class SessionList(TypedDict):
    #: All matching sessions, not only the returned ones (and not only those after the cursor).
    count: int
    sessions: List[SessionRef]
    #: Give it back as `cursor` for the next page. None: no session after this page (at the time of the call).
    nextCursor: Optional[str]

class SessionTraces(TypedDict):
    """A session and all its traces, oldest first (start, then traceId). For a very large session, page `find_traces`
    with `filter.sessionId`."""

    session: SessionRef
    traces: List[TraceRef]

#: tag: one group per tag. A span with two tags is in both groups, so the counts of the groups add up to more than
#: the spans; a tag given twice on one span counts once; a span with no tag has the key None.
StrField = Literal["traceId", "kind", "model", "userId", "sessionId", "name", "tag"]

class _ByField(TypedDict):
    field: StrField

class _ByAttribute(TypedDict):
    attribute: str

class _Bucket(TypedDict):
    bucketMs: int

class _ByTime(TypedDict):
    time: _Bucket

#: all: one group. field: one group per value. time: buckets of startedAt, bucketMs wide, from the Unix epoch (a
#: bucket of a day is a UTC day); only buckets with a span are returned.
#: attribute: one group per value at this attribute path, read as in the attributes filter ("user.plan"). The key
#: keeps its type (str, int or float, bool; 1.0 is 1). A span with a list there is in the group of each value; a
#: span with no value there (no such path, None, a dict) has the key None. Attributes have no column: a path with
#: very many values is slow.
GroupBy = Union[Literal["all"], _ByField, _ByAttribute, _ByTime]

#: costNanos: sum of cost in nano-dollars. durationMs: spans that have not ended count 0.
#: errorCount: failed spans (status 'error' or an error message).
#: totalTokens: input plus output tokens. cacheReadTokens and cacheWriteTokens are parts of inputTokens,
#: reasoningTokens is a part of outputTokens, inputCostNanos and outputCostNanos are parts of costNanos: never add a
#: part to its whole. timeToFirstTokenMs: the sum of the times (spans with none count 0); its percentile is the
#: useful one.
Metric = Literal[
    "inputTokens",
    "outputTokens",
    "totalTokens",
    "costNanos",
    "durationMs",
    "errorCount",
    "cacheReadTokens",
    "cacheWriteTokens",
    "reasoningTokens",
    "inputCostNanos",
    "outputCostNanos",
    "timeToFirstTokenMs",
]

class Percentile(TypedDict, total=False):
    """A percentile of one value of the spans of a group: the duration (ms), or the value `of` names. Spans with
    no value do not count: for the duration, spans that have not ended; for the cost and its two parts, spans with
    no such cost; for the time to first token, spans with none (never taken as 0). A span always has its token counts
    (0 when not given), the cached and reasoning ones too.

    Exact: nearest rank, the value at rank ceil(p / 100 * n) of the n values (p 0 = smallest, p 100 = largest).
    approx: from a sketch, at most 1% off the exact value, small memory for any span count; p 0 and p 100 exact.
    """
    #: 0 to 100, at most 4 decimals. Required.
    p: float
    #: Default False.
    approx: Optional[bool]
    #: Default "durationMs". Any `Metric` but "errorCount", which is an error. {"p": 95, "of": "timeToFirstTokenMs"}.
    of: Optional[Metric]

class _SumIndex(TypedDict):
    sum: int

class _PercentileIndex(TypedDict):
    percentile: int

#: "count": the row's count. {"sum": i}: its sums[i]. {"percentile": i}: its percentiles[i].
GroupSortBy = Union[Literal["count"], _SumIndex, _PercentileIndex]

class GroupSort(TypedDict, total=False):
    """Ties: key ascending. Rows with no value (a percentile of a group where no span has a value) come last.
    With thenBy the sort is of the series, not of the rows: see AggregateQuery.thenBy."""
    #: Required.
    by: GroupSortBy
    #: Default 'desc'.
    order: Optional[Literal["desc", "asc"]]

class AggregateQuery(TypedDict, total=False):
    filter: Optional[Filter]
    #: Default 'all'.
    groupBy: Optional[GroupBy]
    #: A second key, for a time series per value. groupBy must be a time bucket; thenBy is a field or an attribute.
    #: One row per bucket and value: `key` is the bucket, `key2` the value. Cost per model per hour:
    #: {"groupBy": {"time": {"bucketMs": 3600000}}, "thenBy": {"field": "model"}, "metrics": ["costNanos"]}.
    #:
    #: A series is one value over all buckets. `sort` and `limit` are about the series, not single rows: the series
    #: are put in order by their count, sum or percentile over all matching spans (default: by key), the first
    #: `limit` series are kept, and every bucket of a kept series is returned. Rows come by bucket (oldest first),
    #: and inside a bucket in the order of the series.
    thenBy: Optional[Union[_ByField, _ByAttribute]]
    metrics: Optional[List[Metric]]
    percentiles: Optional[List[Percentile]]
    #: Default: rows by key.
    sort: Optional[GroupSort]
    #: Keep the first `limit` rows after sort (top-N). With thenBy: the first `limit` series. Default: every row.
    limit: Optional[int]

#: The value; for an attribute also an int, a float or a bool. None: groupBy 'all', or spans with no value. Rows by
#: key: None, then text, then True and False, then numbers.
GroupKey = Union[str, int, float, bool, None]

class GroupRow(TypedDict, total=False):
    #: groupBy 'all': None. field or attribute: the value, or None for spans with no value. time: the bucket start.
    #: Always set.
    key: GroupKey
    #: The value of thenBy (`key` is then the time bucket). Absent when the query has no thenBy.
    key2: GroupKey
    #: Number of spans in the group. Always set.
    count: int
    #: One exact integer sum per requested metric, in the requested order. Always set.
    sums: List[int]
    #: One value per requested percentile, in the requested order (ms for a duration); None when no span of the
    #: group has a value. Absent when the query asks for none.
    percentiles: List[Optional[int]]

#: A field of the trace of a score. model, tag, environment, service: every value that a span of the trace has (a
#: trace with two models is in both groups). userId, sessionId: of the trace. name: of its root span.
TraceField = Literal["model", "userId", "sessionId", "name", "tag", "environment", "service"]

class _ByTraceField(TypedDict):
    traceField: TraceField

class _ByRootAttribute(TypedDict):
    rootAttribute: str

#: The key of a group of scores. time: buckets of the score's own time (`at`), aligned to the Unix epoch.
#: traceField: a field of the score's trace. rootAttribute: the value at an attribute path of the root span of the
#: score's trace. The trace is read as it is when the query runs. A score with no trace in the store (a score on a
#: session, a score that came before its trace) and a trace with no value are in the group with the key None.
ScoreGroupBy = Union[Literal["all"], _ByTime, _ByTraceField, _ByRootAttribute]

class _ScoreSortRequired(TypedDict):
    by: Literal["count", "avg"]

class ScoreSort(_ScoreSortRequired, total=False):
    """Ties: key ascending. Rows with no average come last. With thenBy the sort is of the series."""

    #: Default "desc".
    order: Optional[Literal["desc", "asc"]]

class _ScoreAggregateRequired(TypedDict):
    #: Which scores: the name (it must be given) and conditions on the score. `from` and `to` are the time range of
    #: a chart.
    score: ScoreFilter

class ScoreAggregateQuery(_ScoreAggregateRequired, total=False):
    """Sums of the scores with one name. The average of `quality` per day:
    `{"score": {"name": "quality"}, "groupBy": {"time": {"bucketMs": 86400000}}}`. Per model, for one environment:
    `{"score": {"name": "quality"}, "traces": {"environment": "prod"}, "groupBy": {"traceField": "model"}}`."""

    #: Only the scores of the traces that meet this filter (the filter of `find_traces`). A score with no trace in
    #: the store does not count then. To compare two groups of traces (two experiments, two environments), run the
    #: query once per group.
    traces: Optional[TraceFilter]
    #: Default "all".
    groupBy: Optional[ScoreGroupBy]
    #: A second key, for a time series per value. groupBy must be a time bucket; `key` is then the bucket and `key2`
    #: the value. `sort` and `limit` are about the series (one value over all buckets), as in `AggregateQuery.thenBy`.
    thenBy: Optional[Union[_ByTraceField, _ByRootAttribute]]
    #: Percentiles of the value, each 0 to 100 with at most 4 decimals. Exact (nearest rank): a value that occurred.
    percentiles: Optional[List[float]]
    #: Default: rows by key.
    sort: Optional[ScoreSort]
    #: Keep the first `limit` rows after sort. With thenBy: the first `limit` series. Default: every row.
    limit: Optional[int]

class ScoreRow(TypedDict, total=False):
    #: groupBy "all": None. time: the bucket start. traceField or rootAttribute: the value, or None. Always set.
    key: GroupKey
    #: The value of thenBy (`key` is then the time bucket). Absent when the query has no thenBy.
    key2: GroupKey
    #: Scores in the group, of every type. Always set.
    count: int
    #: The average value of the scores that are not a category: of numbers, and of booleans (the share of true).
    #: None when the group has only categories. The same on every run: the exact sum, rounded once, divided by the
    #: count. Always set.
    avg: Optional[float]
    #: One value per requested percentile, of the same scores as `avg`. Absent when the query asks for none.
    percentiles: List[Optional[float]]
    #: The scores of the group that have a label, counted per label. Always set.
    labels: Dict[str, int]

#: What a write that returned survives. none: no write log. os: a crash of the process. disk: a crash of the machine.
Durability = Literal["none", "os", "disk"]

class _Zstd(TypedDict):
    zstd: int

#: Doc store compression. zstd level: 1 to 22. A writer uses it for the files it writes: old files stay as they are and stay readable.
Compression = Union[Literal["lz4"], _Zstd]

class Options(TypedDict, total=False):
    """The keyword arguments of `Store.open`. Every one is optional; a missing one takes the magpiedb default."""

    #: Default 'disk'.
    durability: Durability
    #: Milliseconds from the first uncommitted write to an automatic commit. Default 500. None: no timer.
    commit_interval: Optional[int]
    #: `write` waits when this many bytes are accepted but not yet indexed. Default 256 MiB.
    max_queued_bytes: int
    #: Memory the writer may use before it flushes a segment. Default 256 MiB.
    writer_heap_bytes: int
    #: Threads that build the index. Default 1.
    indexing_threads: int
    #: Default {'zstd': 9}.
    compression: Compression
    #: Stored spans are compressed in blocks of about this many bytes. A bigger block makes the store smaller; a read
    #: of one span decompresses its whole block. Like `compression`, for the files this writer writes. Default 1048576.
    #: Trace summaries (with the previews), scores and session rows are in a second index that always has small blocks.
    docstore_block_bytes: int
    #: Keep every segment sorted by trace. Chosen when the store is created. Default False.
    cluster_by_trace: bool
    #: A segment with more span text than this is not merged again. Default 1 GiB.
    final_segment_bytes: int
    #: Spans of recent traces the writer remembers. Default 500000.
    trace_cache_spans: int
    #: Open without a writer. Many read-only processes can open one store. Default False.
    read_only: bool
    #: Keep spans this many milliseconds: the writer calls `drop_before(now - retention_ms)` when the store opens and
    #: then every 10 minutes. The cutoff is a whole hour, so a span is gone at most 1 hour and 10 minutes after it got
    #: too old (plus the time of the drop), while the store is open. Default: not set, keep everything.
    retention_ms: Optional[int]
    #: A price table. With one, `write` and `upsert` compute the cost of a span that has a model of the table and
    #: tokens and comes with no cost, and store it with the span (`costComputed: True`). The cost is computed once:
    #: a new table changes the cost of new spans only. A model that is not in the table gets no cost. Default: not
    #: set, no cost is computed.
    prices: Optional[Prices]
    #: Mask private data. With a policy, `write`, `upsert` and `write_scores` replace every match of its rules before
    #: the write goes into the write log: no file of the store holds the original text, and no search finds it.
    #: Masked: `input`, `output`, `error`, every string value in `attributes` and `events` (all depths), and the
    #: `label` and `comment` of a score. Not masked: ids, `name`, `kind`, `model`, `service`, `environment`, `tags`,
    #: attribute keys, numbers. A wrong rule makes `open` raise. A new policy changes new writes only. Default: not
    #: set, nothing is masked.
    mask: Optional[MaskPolicy]
    #: Keep a repeated piece of a long text once (a pointer): a long text of a span is cut into pieces of about 1 KB,
    #: and a piece that an earlier span of the same trace and hour holds is stored once. Not a part of the file
    #: format: a store opens with either value. Default False.
    pieces: bool
    #: Not in 0.1.0, it comes with the next release. A store that an older release wrote (an older file format):
    #: "never" (default): the open raises an error that names the upgrade (`upgrade.check`, `upgrade.run`), and
    #: changes nothing. "auto": an open for writing upgrades the store in place first. With "auto" no old copy is
    #: kept: there is no `upgrade.undo`, and the older release refuses the store from then on. A read-only open
    #: never upgrades.
    upgrade: Literal["never", "auto"]

class MaskRule(TypedDict, total=False):
    """One rule: `builtin` or `pattern`. The built-in rules are narrow on purpose, and none finds names of people:
    `email` (ASCII addresses); `credit_card` (13 to 19 digits, in one run, in four groups of four, or as 4-6-4 or
    4-6-5 with spaces or dashes, that start with 2 to 6 and pass the Luhn check); `ipv4` (four numbers of 0 to 255
    with dots); `phone` (`+` and 8 to 15 digits, with spaces, dots, dashes or brackets between them; no `+`: not
    found); `secret` (`sk-` keys, Stripe live keys, AWS access key ids, GitHub tokens, Slack tokens, Google API
    keys, JWTs, `Bearer <token>`, PEM private key blocks)."""

    #: The name in `mask_counts` and in the default `replace`. Needed with `pattern`; default: the name of the built-in.
    name: str
    builtin: Literal["email", "credit_card", "ipv4", "phone", "secret"]
    #: A regex in the syntax of the Rust `regex` crate (no look-around, no back-references).
    pattern: str
    #: The text that goes in the place of a match, as it is. Not empty. Default: the name in upper case, `[EMAIL]`.
    replace: str

class MaskPolicy(TypedDict, total=False):
    """What to mask (the `mask` option). {"rules": [{"builtin": "email"}], "dropAttributes": ["user.address"]}"""

    #: Where two matches start at one place and are equally long, the first rule wins.
    rules: List[MaskRule]
    #: Attribute paths whose values are removed whole. A dot is a path step, as in an attribute filter, and a path
    #: names everything below it.
    dropAttributes: List[str]

class MaskRuleCount(TypedDict):
    name: str
    #: Matches of this rule that were replaced.
    masked: int

class MaskCounts(TypedDict):
    """What the mask policy replaced since the store opened. Counts only, never a value."""

    #: One row per rule, in the order of the policy.
    rules: List[MaskRuleCount]
    #: Attribute values that `dropAttributes` removed.
    droppedAttributes: int

class _ModelPriceRequired(TypedDict):
    input: float
    output: float

class ModelPrice(_ModelPriceRequired, total=False):
    #: Input tokens read from the provider's cache. Default: the `input` price.
    cacheRead: Optional[float]
    #: Input tokens written to the provider's cache. Default: the `input` price.
    cacheWrite: Optional[float]

class Prices(TypedDict):
    """What the tokens of each model cost, in US dollars per one million tokens (as the price pages of the providers
    give them), by the exact model name of the spans. At most 6 decimals. No price list comes with magpiedb.
    {"perMillionTokens": {"made-up-model": {"input": 3, "output": 15, "cacheRead": 0.3, "cacheWrite": 3.75}}}"""

    perMillionTokens: Dict[str, ModelPrice]

class DropReport(TypedDict):
    """What `Store.drop_before` did."""

    #: The cutoff used (ms): the given time, rounded down to a whole hour.
    cutoff: int
    spansDropped: int
    #: Traces that lost all their spans: their summaries and their scores are gone too.
    tracesDropped: int
    #: Traces that keep the spans from the cutoff on: their summaries were made again from those.
    tracesCut: int
    #: Span segments that held old spans only: they went as whole files, with no merge.
    segmentsRemoved: int

class _DeleteUser(TypedDict):
    #: Every trace that has a span with this `userId`. A trace with spans of two users goes whole.
    userId: str

class _DeleteSession(TypedDict):
    #: Every trace that has a span with this `sessionId`.
    sessionId: str

class _DeleteIds(TypedDict):
    #: These traces. Scores of a listed trace go also when the trace has no span.
    traceIds: Sequence[str]

class _DeleteFilter(TypedDict):
    #: Every trace that `find_traces` gives for this filter. A filter with no condition is an error. The depth rule
    #: holds for the filter (the top of this file).
    filter: TraceFilter

#: Which traces `Store.delete_traces` removes: exactly one of the four.
DeleteTraces = Union[_DeleteUser, _DeleteSession, _DeleteIds, _DeleteFilter]

class DeleteReport(TypedDict):
    """What `Store.delete_traces` did. When the call returns, the delete is committed."""

    tracesDeleted: int
    spansDeleted: int
    scoresDeleted: int
    #: Span segments that held a deleted span.
    segmentsTouched: int
    #: Segments that hold deleted documents after this delete. Their bytes are still in the files of the store;
    #: `purge_deleted` brings this to 0.
    segmentsWithDeleted: int

class PurgeReport(TypedDict):
    """What `Store.purge_deleted` did."""

    #: Segments written again without their deleted documents. Neighbours in time are written into one new segment
    #: where they fit, and such a group can hold a segment with no deleted document: it is counted too.
    segmentsRewritten: int
    #: Live documents written again: the cost.
    docsRewritten: int
    #: Deleted documents that left the files.
    docsRemoved: int
    #: Segments that hold deleted documents when the call ends. 0 unless other writes ran during the call.
    segmentsWithDeleted: int
    #: Bytes of all files of the store before and after.
    bytesBefore: int
    bytesAfter: int
    #: Bytes of the old copy of an upgrade in place that the purge removed first. 0: the store had none. Not in
    #: 0.1.0, it comes with the next release.
    oldCopyBytesRemoved: int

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
        """Deletes whole traces for privacy: every trace that `what` matches, with all its spans, its summary and its
        scores. Commits (first what was written so far, then the delete). When it returns, no query gives the deleted
        data. A span written after the call stays: it starts the trace again. The bytes of the deleted spans stay in
        the files of the store until `purge_deleted`."""
    def delete_user(self, user_id: str) -> DeleteReport:
        """All data of one user: `delete_traces({"userId": user_id})`."""
    def delete_session(self, session_id: str) -> DeleteReport:
        """One session: `delete_traces({"sessionId": session_id})`. The scores on the session go too."""
    def purge_deleted(self) -> PurgeReport:
        """Takes the bytes of deleted documents off the disk: writes again every segment that holds one, and waits
        for it. Commits first, so the write log holds nothing from before the call. With `segmentsWithDeleted` 0 in
        the answer, no file of the store holds a document that was deleted before the call. The cost is the live
        documents of those segments (`docsRewritten`). One call serves many deletes."""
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
        """One page of the spans of a trace without their text, by startedAt, then spanId (the order of `get_trace`),
        with the count of all its spans. For a trace that is too big for `get_trace`: the list draws the tree,
        `get_span` gets the text of one step. Read from columns; only the parent ids are read from the stored spans
        of the page."""
    def get_span(self, key: SpanKey) -> Optional[StoredSpan]:
        """One span with all fields. None: no such span. Reads one stored span, not the trace. A span written more
        than once with `write`: the copy that started last."""
    def diff_traces(self, query: DiffQuery) -> TraceDiff:
        """Run diff: two traces lined up step by step, what differs at each pair, and the first step where they
        differ (`firstDifference`, with the reason in words). A trace with no span raises MagpieError
        (`diff: trace a not found ...`). Reads at most `maxSteps` spans of each run."""
    def why_traces(self, query: WhyQuery) -> WhyAnswer:
        """Why? Two groups of runs compared: what the runs of `a` have that the runs of `b` do not, as a short list of
        plain facts, each with its counts and two example runs. `{"a": {"filter": {"hasError": True}}}`: the failed
        runs against the others. The facts show what goes together, not what led to what. Reads the texts of at most
        `maxRuns` runs of each group, with half of the CPUs, one question at a time in the process."""
    def export(self, query: Optional[ExportQuery] = None) -> Iterator[str]:
        """Every span that matches, oldest first, as JSON Lines: one span per line, in the shape that `write` takes.
        Each item is a str of whole lines (each ended by "\\n"), at most a few MB; the next one is made when the loop
        asks for it, so memory stays small for a store of any size. A line has no line break inside, also not
        U+2028, U+2029 or U+0085 (`str.splitlines` is safe). The export reads the commit of the moment of the call:
        later writes and deletes are not in it. It keeps the files of that commit open until the loop ends; leave
        the loop (`break`) or call `.close()` on the iterator to give it up."""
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


class UpgradeCheck(TypedDict):
    """What `upgrade.check` says. `from` and `to`: the format number of the store and of this package. `needed`:
    False when the store has the format of this package. `kind`: "rebuild" or "none". `needBytes`, `freeBytes`:
    what the upgrade needs free on the volume of the store and what is free (None: the volume gives no numbers).
    `oldCopyBytes`: the old copy of an earlier upgrade (0: none). `leftovers`: folders of an upgrade that did not
    finish; the next `upgrade.run`, `finalize`, `undo` or open for writing removes them."""

    to: int
    needed: bool
    kind: str
    generation: int
    sourceBytes: int
    tailBytes: int
    tailRecords: int
    deletesByFilter: int
    queriesChange: bool
    needBytes: Optional[int]
    freeBytes: Optional[int]
    enoughRoom: bool
    oldCopyBytes: int
    oldCopySinceMs: Optional[int]
    leftovers: List[str]

class UpgradeReport(TypedDict):
    """What `upgrade.run`, `upgrade.finalize` and `upgrade.undo` say (also the key `from`). `kind`: "rebuild",
    "none" (the store had the format already), "finalize" or "undo". `deletesNotRun`: deletes of the write log that
    were not run because the upgrade changes what a query means: send them again. `oldCopyBytes`: `run`: the bytes
    of the old copy that is kept; `finalize`: the bytes removed; `undo`: the bytes of the new files removed.
    `writesLost`: `undo`: the writes after the upgrade that are lost."""

    to: int
    kind: str
    generation: int
    spans: int
    scores: int
    traces: int
    sourceBytes: int
    tailBytes: int
    tailRecords: int
    deletesByFilter: int
    deletesNotRun: int
    walSeq: int
    oldCopyBytes: int
    writesLost: int

class upgrade:
    """The upgrade in place of a store that an older release wrote (an older file format). Not in 0.1.0, it comes
    with the next release. No store may be open for writing on the folder (the calls but `check` take its writer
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
