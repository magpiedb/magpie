// Types of the magpiedb Node package. These are the types of the Rust crate in their JSON shape, the same as in the magpie-server API:
// camelCase names, unknown fields refused, null = not set. Examples with answers: testdata/query-examples.json.
// Times are Unix milliseconds. Integers are exact up to 2^53; a sum above that is an error, not a rounded number.
//
// THE DEPTH RULE, for the spans of `write` and `upsert` and for the filter of every query and delete.
// A span has at most 64 levels, a filter at most 32.
// In `attributes` and `events` of a span, a list or an object is one level, and what is in it is one level deeper.
// In a filter, of a query or of a delete, each `and`, `or`, `not` and each span condition of a trace filter (`root`, `anySpan`) is one level deeper than the filter it is in, and a list or an object in a value of `attributes` counts on from there.
// A deeper span or filter is refused.

export type Status = 'unset' | 'ok' | 'error'

/** One unit of work in an agent run: the agent run itself, a model call, a tool call. */
export interface Span {
  traceId: string
  spanId: string
  /** null = the root span of the trace. */
  parentSpanId?: string | null
  name?: string
  /** `agent_run`, `model_generation`, `tool_call`, ... Exact match. */
  kind: string
  model?: string | null
  userId?: string | null
  sessionId?: string | null
  service?: string | null
  environment?: string | null
  tags?: string[]
  startedAt: number
  /** null = still running. Write the span again with `upsert` when it ends. */
  endedAt?: number | null
  inputTokens?: number
  outputTokens?: number
  /** US dollars. Stored as whole nano-dollars, so values round to 9 decimals. */
  cost?: number | null
  status?: Status
  /** Error message. A span counts as failed when `status` is `'error'` or `error` is set. */
  error?: string | null
  input?: string
  output?: string
  /**
   * A JSON object. Each leaf value can be filtered by exact match (`Filter.attributes`). The depth rule holds for it
   * (the top of this file).
   */
  attributes?: Record<string, unknown> | null
  /** A JSON array of span events. Stored, not indexed. The depth rule holds for it, as for `attributes`. */
  events?: unknown[] | null
  /**
   * Input tokens that the provider read from its cache. A PART of `inputTokens`, never added to it: `inputTokens`
   * counts every input token, the cached ones too (the rule of the OpenTelemetry GenAI conventions). Anthropic
   * reports input tokens WITHOUT the cached ones: add the three counts for `inputTokens`. A span with more cached
   * tokens than input tokens is refused.
   */
  cacheReadTokens?: number
  /** Input tokens that the provider wrote to its cache. A part of `inputTokens`, like `cacheReadTokens`. */
  cacheWriteTokens?: number
  /**
   * Output tokens that the model used to reason. A PART of `outputTokens`, never added to it. Google reports
   * output tokens WITHOUT the thinking tokens: add the two counts for `outputTokens`.
   */
  reasoningTokens?: number
  /** Time to first token: milliseconds from `startedAt` to the first piece of the answer. null: not known. */
  timeToFirstTokenMs?: number | null
  /**
   * The part of `cost` for the input tokens (cached ones too), US dollars. `cost` stays the total; when `cost` is
   * not given and a part is, `cost` is the sum of the parts.
   */
  inputCost?: number | null
  /** The part of `cost` for the output tokens (reasoning too). */
  outputCost?: number | null
  /** The cost was computed from a price table (`Options.prices`) when the span was written. */
  costComputed?: boolean
}

/** The fields of a span that are left out of every answer when they are 0, false or not set. */
export type UsageFields = 'cacheReadTokens' | 'cacheWriteTokens' | 'reasoningTokens' | 'timeToFirstTokenMs' | 'inputCost' | 'outputCost' | 'costComputed'

/** A span as `getTrace` returns it: every field is present, but the `UsageFields` that the span does not have. */
export type StoredSpan = Required<Omit<Span, UsageFields>> & { [K in UsageFields]?: NonNullable<Span[K]> }

/** number: any finite number (also when no type is given). boolean: 0 or 1; its average is the share of true. category: the label is the result; the value is not in an average. */
export type ScoreType = 'number' | 'boolean' | 'category'

/**
 * A number or a label on one target: a trace (`traceId`), a span of a trace (`traceId` and `spanId`), or a session
 * (`sessionId`, and no `traceId`). Scores with the same target, name, source, author and eval id replace each other.
 * Checked when it is written: one target; a boolean is 0 or 1; a category has a label.
 */
export interface Score {
  /** Left out for a score on a session. */
  traceId?: string | null
  /** null = the score is on the whole trace. */
  spanId?: string | null
  /**
   * The score is on this session, not on a trace. `getSessionScores` lists it. It goes with `deleteSession`, and
   * when a `deleteTraces` or a `dropBefore` removes the last trace of the session.
   */
  sessionId?: string | null
  name: string
  /** A finite number. A score with a label may have none: it is then a category, stored with the value 0. */
  value?: number | null
  label?: string | null
  /** The kind of giver: 'human', 'llm-judge', 'code', ... (free text). */
  source?: string | null
  /** A comment, or the reason a judge gave. */
  comment?: string | null
  /** Default: a number, or a category when the score has a label and no value. */
  type?: ScoreType | null
  /** Who gave it: a user id, or the name of a judge. Two authors can each have a score with one name on one target. */
  authorId?: string | null
  /** The eval that made it: an evaluator and its version, a score config, or one run of an experiment. Two runs keep one score each on the same target. */
  evalId?: string | null
  at: number
}

/**
 * A score as `getScores` and `getSessionScores` return it. `spanId`, `value`, `label`, `source` and `comment` are
 * always present (null: not set). `traceId` is absent for a score on a session; `sessionId`, `type`, `authorId` and
 * `evalId` are absent when not set.
 */
export interface StoredScore {
  traceId?: string
  spanId: string | null
  sessionId?: string
  name: string
  value: number
  label: string | null
  source: string | null
  comment: string | null
  type?: ScoreType
  authorId?: string
  evalId?: string
  at: number
}

/**
 * How a text is searched (`Filter.text`: in input or output). Pick one:
 *
 * - `words`: every part between spaces must occur. A part of several words (`e-mail`,
 *   `user@example.com`, a run of Thai or Chinese characters) is found together, in its order.
 * - `phrase`: the words next to each other, in order.
 * - `contains`: the string as typed for `LIKE '%...%'`, also inside words.
 * - `prefix`: as `phrase`, but the last word may go on: `refund pol` finds `refund policy`.
 *
 * How `contains` reads its string:
 *
 * - One piece is found anywhere in a word: `und` finds `refund`, `funding`, `REFUNDED`.
 * - With a space or a sign in it, the first piece is the end of a word, the last piece is the start of a word,
 *   and the pieces between are whole words, all next to each other: `fund pol` finds `refund policy`.
 * - Signs and spaces are not in the index: `a-b`, `a b` and `a,b` are the same.
 *
 * `contains` and `prefix` read the list of different words of the store, so a short piece is slower.
 *
 * These are errors:
 *
 * - several pieces that match more than 16,384 different words in one segment
 * - a phrase of 4,096 positions or more (a position is a word, or a word of 256 bytes or more between two words)
 * - a phrase with 64 or more words of 256 bytes or more in a row between two of its words
 *
 * `phrase`, `contains` and `prefix` are one phrase each; in `words`, each part between spaces is one.
 */
export type Text = { words: string } | { phrase: string } | { contains: string } | { prefix: string }

/**
 * Conditions on one span. All set conditions must hold. `{}` matches every span.
 * `and`, `or` and `not` hold filters of the same shape, so a filter is a tree:
 * `{ kind: 'tool_call', or: [{ name: 'a' }, { name: 'b' }], not: { hasError: true } }`.
 */
export interface Filter {
  /** Text to find in input or output. Each part of `words` may be in either; a `phrase` is in one of them. */
  text?: Text | null
  /** As `text`, but in the span's input only. With `outputText`: both must hold on the same span. Not taken by `deleteTraces`. */
  inputText?: Text | null
  /** As `text`, but in the span's output only. Not taken by `deleteTraces`. */
  outputText?: Text | null
  /** Text to find in the span's `error` message, by the rules of `text` (which looks in input and output only). */
  errorText?: Text | null
  traceId?: string | null
  kind?: string | null
  model?: string | null
  userId?: string | null
  sessionId?: string | null
  name?: string | null
  service?: string | null
  environment?: string | null
  /** The span has this tag. */
  tag?: string | null
  /** Failed spans, or spans that did not fail. */
  hasError?: boolean | null
  /** startedAt >= from */
  from?: number | null
  /** startedAt < to */
  to?: number | null
  /** Only spans with no parent. */
  rootOnly?: boolean | null
  /**
   * Exact match on attribute values: [path, value] pairs. `[['user.plan', 'pro']]` matches `{ user: { plan: 'pro' } }`.
   * An object of path: value (`{ 'user.plan': 'pro' }`) also works; this type keeps only the array, so code that
   * pushes to it still compiles.
   */
  attributes?: Array<[string, string | number | boolean]> | null
  /** Every one of these filters holds. For two conditions on one field: `{ and: [{ tag: 'a' }, { tag: 'b' }] }`. */
  and?: Filter[] | null
  /** At least one of these filters holds. An empty list matches no span. */
  or?: Filter[] | null
  /** This filter does not hold. `{ not: { model: 'x' } }` also matches the spans with no model. */
  not?: Filter | null
}

/** newest: startedAt descending. oldest: ascending. Ties: spanId, then traceId ascending (spans); traceId ascending (traces). */
export type Sort = 'newest' | 'oldest'

export interface SearchQuery {
  filter?: Filter | null
  sort?: Sort | null
  /** Default 50. */
  limit?: number | null
  /** The `nextCursor` of the page before: this page starts right after it. The rule while writes go on: `TraceQuery.cursor`. */
  cursor?: string | null
  /** Give each row the first `previewChars` characters of the span's input and output (each row reads its stored span). */
  previewChars?: number | null
}

export interface SpanRef {
  traceId: string
  spanId: string
  startedAt: number
  /** Only when the query has `previewChars`. */
  inputPreview?: string
  outputPreview?: string
}

/** One page of `searchPage`. */
export interface SpanList {
  spans: SpanRef[]
  /** Give it back as `cursor` for the next page. null: no row after this page (at the time of the call). */
  nextCursor: string | null
}

export interface TraceSpansQuery {
  traceId: string
  /** Default 50. 0: only the count. */
  limit?: number | null
  /** The `nextCursor` of the page before. */
  cursor?: string | null
}

/**
 * One span of a trace without its text: what a trace view needs for the tree and the timeline. The fields have the
 * names and the values of the same fields of a span.
 */
export interface TraceSpan {
  spanId: string
  parentSpanId: string | null
  /** '' when the span has no name. */
  name: string
  kind: string
  model: string | null
  startedAt: number
  endedAt: number | null
  /** `status` is 'error' or `error` is set. The status and the message are in the full span (`getSpan`). */
  hasError: boolean
  inputTokens: number
  outputTokens: number
  /** US dollars. */
  cost: number | null
  /** As in a span, and like there left out when 0 or not set. */
  cacheReadTokens?: number
  cacheWriteTokens?: number
  reasoningTokens?: number
  timeToFirstTokenMs?: number
  inputCost?: number
  outputCost?: number
}

/** One page of `traceSpans`. */
export interface TraceSpanList {
  /** All spans of the trace, not only the returned ones. */
  count: number
  spans: TraceSpan[]
  /** Give it back as `cursor` for the next page. null: no span after this page (at the time of the call). */
  nextCursor: string | null
}

export interface SpanKey {
  traceId: string
  spanId: string
}

/** The arguments of `diffTraces` (run diff). */
export interface DiffQuery {
  /** The trace id of the run to compare with (for example the run that worked). */
  a: string
  /** The trace id of the other run (for example the run that failed). */
  b: string
  /** Steps read of each run, the first by start time: 1 to 2000. Default 500. */
  maxSteps?: number | null
  /** Characters of each preview of a step's input, output and error: 0 to 1000. Default 200. The comparison reads the whole texts. */
  previewChars?: number | null
  /** When a time, a token count or a cost differs. Each left out: its default. */
  thresholds?: DiffThresholds | null
}

/**
 * When a time, a token count or a cost of two paired steps differs: the larger is at least the ratio times the
 * smaller, and larger by at least the floor. The answer gives every value used.
 */
export interface DiffThresholds {
  /** Default 2. */
  durationRatio?: number | null
  /** Default 250. */
  durationMs?: number | null
  /** Of input plus output tokens. Default 2. */
  tokenRatio?: number | null
  /** Default 100. */
  tokens?: number | null
  /** Default 2. */
  costRatio?: number | null
  /** US dollars. Default 0.001. */
  cost?: number | null
}

/** A pair with no difference that matters, a pair with one, a step of A with no pair, a step of B with no pair. */
export type DiffChange = 'same' | 'changed' | 'onlyA' | 'onlyB'

/** A field of a pair that differs. `name` is compared without the model and tool names; `duration`, `tokens`, `cost` by the thresholds. */
export type DiffField = 'kind' | 'name' | 'tool' | 'model' | 'input' | 'output' | 'error' | 'duration' | 'tokens' | 'cost'

/** One step (span) of a run of a diff, with previews of its texts. Fields that are 0, false or not set are left out. */
export interface DiffStep {
  /** Its place in `steps` (tree order: a parent before its children, siblings by start). */
  index: number
  spanId: string
  parentSpanId?: string
  /** 0 for a top step. */
  depth: number
  name: string
  kind: string
  /** The attribute `gen_ai.tool.name`. */
  tool?: string
  model?: string
  startedAt: number
  /** `startedAt` minus the start of the run's first step. */
  offsetMs: number
  endedAt?: number
  /** Left out when the span has no end. */
  durationMs?: number
  hasError?: boolean
  errorPreview?: string
  errorCut?: boolean
  inputTokens?: number
  outputTokens?: number
  /** US dollars. */
  cost?: number
  inputPreview: string
  /** The characters of the whole input. */
  inputChars: number
  /** The input is longer than its preview. */
  inputCut?: boolean
  outputPreview: string
  outputChars: number
  outputCut?: boolean
}

/** One run of a diff: its totals over the steps read, and the steps. */
export interface DiffRun {
  traceId: string
  /** Spans of the trace in the store (each copy of a span id counts). */
  spanCount: number
  stepCount: number
  /** Not every span was read (more than maxSteps, or more than 256 MiB of text): the steps are the first by start time. */
  truncated: boolean
  durationMs: number
  /** Steps that failed. */
  errors: number
  inputTokens?: number
  outputTokens?: number
  /** US dollars: the sum of the costs of the steps that have one. */
  cost?: number
  steps: DiffStep[]
}

/** A row of the alignment: a pair, or a step of one run only (the other index null). */
export interface DiffRow {
  /** The index of the step in `a.steps`. */
  a: number | null
  /** The index of the step in `b.steps`. */
  b: number | null
  depth: number
  change: DiffChange
  /** What differs and matters. */
  differs?: DiffField[]
  /** Texts that differ only in ids and times: not a difference. */
  sameExceptIds?: DiffField[]
  /** B's time over A's, when the time differs. */
  durationRatio?: number
  tokenRatio?: number
  costRatio?: number
}

/**
 * The first row of the alignment where something that matters differs. What a step starts with (kind, name, tool,
 * model, input; a step of one run only) counts at its row; its result (output, error, time, tokens, cost) after the
 * rows of its children.
 */
export interface FirstDifference {
  /** The index of the row in `alignment`. */
  row: number
  a: number | null
  b: number | null
  change: DiffChange
  differs?: DiffField[]
  at: 'start' | 'end'
  /** The difference in words: `A[2] and B[2], tool_call "lookup": failed only in B`. `A[i]` is `a.steps[i]`. */
  summary: string
}

/** The answer of `diffTraces`. */
export interface TraceDiff {
  /** null: the runs do the same steps (as far as they were read). */
  firstDifference: FirstDifference | null
  /** The first input of each run is the same (ids and times aside): every difference counts for `firstDifference`
   *  in order. false: other inputs, so `firstDifference` looks first at what the runs did (a step of one run only,
   *  another kind, name, tool or model, a failure of one run only), then at time, tokens and cost, texts last. */
  sameInput: boolean
  counts: { same: number; changed: number; onlyA: number; onlyB: number }
  a: DiffRun
  b: DiffRun
  /** Every step of both runs once, in tree order. */
  alignment: DiffRow[]
  /** The thresholds used. */
  thresholds: DiffThresholds
}

export interface ExportQuery {
  /** Every span that matches; left out: every span of the store. A time range is `{ from, to }`. */
  filter?: Filter | null
}

export interface ScoreExportQuery {
  /** at >= from (ms): the time of the score, not of its trace. */
  from?: number | null
  /** at < to (ms). */
  to?: number | null
}

/**
 * A range of one total of a trace: min <= value <= max; each end may be left out. A trace with no value for the
 * total (a duration, while no span has ended) is in no range, not even `{}`. min above max matches no trace.
 */
export interface NumRange {
  min?: number | null
  max?: number | null
}

/**
 * Conditions on a whole trace. All set conditions must hold. `and`, `or` and `not` hold filters of the same shape:
 * `{ or: [{ hasError: true }, { costNanos: { min: 1e9 } }] }` is the traces that failed or cost a dollar.
 */
export interface TraceFilter {
  traceId?: string | null
  /** The root span's user, or else the user of the earliest span that has one. */
  userId?: string | null
  sessionId?: string | null
  /** The name of the root span. */
  name?: string | null
  /** Traces with a failed span, or traces with none. */
  hasError?: boolean | null
  /** The trace started at or after this time. A trace starts when its earliest span starts. */
  from?: number | null
  /** The trace started before this time. */
  to?: number | null
  /** A span of the trace has this tag / service / environment. */
  tag?: string | null
  service?: string | null
  environment?: string | null
  /** Ranges of the totals of the trace: the fields of `TraceRef` with these names. */
  spanCount?: NumRange | null
  /** Failed spans. */
  errorCount?: NumRange | null
  inputTokens?: NumRange | null
  outputTokens?: NumRange | null
  /** Input plus output tokens. */
  totalTokens?: NumRange | null
  /** Cost in nano-dollars: one dollar is `{ min: 1e9 }`. */
  costNanos?: NumRange | null
  /** End of the latest span minus start of the earliest (ms). A trace with no ended span has no duration. */
  durationMs?: NumRange | null
  /** The root span of the trace (`TraceRef.rootSpanId`) meets these conditions. */
  root?: Filter | null
  /** For each entry, a span of the trace meets it. Different entries may be met by different spans. */
  anySpan?: Filter[] | null
  /** For each entry, a score of the trace meets it. */
  anyScore?: ScoreFilter[] | null
  /** Every one of these filters holds. */
  and?: TraceFilter[] | null
  /** At least one of these filters holds. An empty list matches no trace. */
  or?: TraceFilter[] | null
  /** This filter does not hold: `{ not: { anySpan: [{ kind: 'tool_call' }] } }` is the traces with no tool call. */
  not?: TraceFilter | null
}

/**
 * Conditions on a score; all set conditions must hold. In `anyScore`: on the scores of a trace (on the trace or on
 * one of its spans; a score on a session is no score of a trace). In `aggregateScores`: on the scores that are summed.
 */
export interface ScoreFilter {
  name: string
  /** value >= min */
  min?: number | null
  /** value <= max */
  max?: number | null
  label?: string | null
  source?: string | null
  authorId?: string | null
  evalId?: string | null
  /** at >= from (ms): the time of the score, not of its trace. */
  from?: number | null
  /** at < to (ms). */
  to?: number | null
}

/** A field of `Step.same`. */
export type SameField = 'name' | 'kind' | 'model' | 'userId' | 'sessionId' | 'service' | 'environment' | `attributes.${string}`

/**
 * One step of a step search (`TraceQuery.steps`).
 *
 * A plain step (no `count`, no `none`) takes one span; two plain steps never take the same span.
 *
 * A step with none of `after`, `before`, `childOf`, `parentOf`, `descendantOf`, `ancestorOf` comes after the last
 * plain step above it (if there is one). A step that names a relation has only the relations it names. A relation
 * names a plain step above it, by its `as`, and joins two different spans.
 *
 * The word refund, then a failed tool call:
 * `{ steps: [{ span: { text: { words: 'refund' } } }, { span: { kind: 'tool_call', hasError: true } }] }`
 */
export interface Step {
  /** A name of the step, for the relations of the steps below it. */
  as?: string | null
  /** The conditions on the span, as an entry of `anySpan`. Default: any span. */
  span?: Filter | null
  /** The span starts at or after the start of the span of this step. Two spans with one start are each after the other. */
  after?: string | null
  /** The span starts at or before the start of the span of this step. */
  before?: string | null
  /** The span of this step is the parent of the span. */
  childOf?: string | null
  /** The span is the parent of the span of this step. */
  parentOf?: string | null
  /** The span is inside the span of this step: its parent, the parent of its parent, and so on. */
  descendantOf?: string | null
  /** The span of this step is inside the span. */
  ancestorOf?: string | null
  /** The span has ended, at or before the start of the span of this step. */
  completedBefore?: string | null
  /** The span of this step has ended, at or before the start of the span. */
  completedAfter?: string | null
  /** These fields have a value, the same as in the span of each step that this step names. */
  same?: SameField[] | null
  /**
   * The number of different spans (span ids) that meet this step and its relations is in this range. Such a step
   * takes no one span, and no step may name it.
   */
  count?: NumRange | null
  /** No span meets this step: `count: { max: 0 }`. */
  none?: boolean | null
}

/**
 * Finds traces. A trace must meet every condition that is given: `filter`, `root`, each entry of `anySpan` and of
 * `anyScore`, and `steps`.
 *
 * Different entries of `anySpan` may match different spans. `root`, `anySpan` and `anyScore` mean the same as in
 * `TraceFilter`; here they are for the query with no `or` and no `not`.
 */
export interface TraceQuery {
  filter?: TraceFilter | null
  /**
   * The root span of the trace meets these conditions. The root is `TraceRef.rootSpanId`: the earliest span with no
   * parent, or the earliest span when every span has a parent. (`rootOnly` in `anySpan` is another question: some
   * span with no parent.)
   */
  root?: Filter | null
  anySpan?: Filter[] | null
  anyScore?: ScoreFilter[] | null
  /**
   * Step search: spans of the trace that meet these steps, in order, in the tree, in counts, and steps that must not
   * happen. At most 16 steps. Only here, not in `TraceFilter`.
   *
   * A query that is too big is an error that says how to narrow it: more than 50,000 traces to check, 200,000 spans
   * of the steps or 200,000 parents to read, or 20,000,000 steps of work.
   */
  steps?: Step[] | null
  /**
   * Branches of steps: the trace matches the steps of one branch at least. Not with `steps`.
   * The answer names the first branch that holds (`stepBranch`).
   */
  anyOf?: Step[][] | null
  /** By trace start; ties by trace id ascending. */
  sort?: Sort | null
  /** 0 = only the count. Default 50. */
  limit?: number | null
  /**
   * The `nextCursor` of the page before: this page starts right after it (no offset). A cursor of another sort or of
   * the other list is an error.
   *
   * A cursor is a position in the sort order, not a saved result: each page is read as of its own call. While writes
   * go on:
   *
   * - a trace whose start does not change is returned exactly once, in order
   * - a new trace that sorts before the position is not returned, and does not shift later pages
   * - a trace whose start moves during the walk can come twice or not at all
   */
  cursor?: string | null
  /**
   * Give each trace the first `previewChars` characters of its root span's input and output.
   *
   * - No input on the root: the input of the earliest span that has one (start, then span id).
   * - No output on the root: the output of the span that ended last among those that have one (ties: earlier start,
   *   then smaller span id).
   *
   * Up to 200 characters come from the trace's summary, and no stored span is read. With more, the stored span of
   * each longer text is read.
   */
  previewChars?: number | null
}

/** The arguments of `whyTraces`. */
export interface WhyQuery {
  /** The runs to explain: the failed ones, the new release. */
  a: WhyGroup
  /** The runs to compare with. Left out: every other run of the same time range, and when most runs of `a` failed (80%), only those that did not fail. */
  b?: WhyGroup | null
  /**
   * 'beforeFailure': of each failed run of `a` only what it had before its first failed step, with the whole runs of
   * `b`. 'auto' (the default): that, when at least 80% of the runs of `a` and at most 20% of `b` failed, else 'whole'.
   */
  compare?: 'auto' | 'whole' | 'beforeFailure' | null
  /** Facts in the answer: 1 to 20. Default 5. */
  limit?: number | null
  /** Runs read of each group: 10 to 10000. Default 2000. Of a bigger group a fixed random sample is read, and `sample` says so. */
  maxRuns?: number | null
  /** 100 to 60000. Default 10000. At the limit the answer has what was found until then, and `notLookedAt` says so. */
  timeLimitMs?: number | null
}

/** A group of runs: the conditions of a `TraceQuery`, or trace ids. All that are set must hold; at least one is set. */
export interface WhyGroup {
  /** These runs (at most 100000). An id that is not in the store is left out, and `notLookedAt` says so. */
  traceIds?: string[] | null
  filter?: TraceFilter | null
  root?: Filter | null
  anySpan?: Filter[] | null
  anyScore?: ScoreFilter[] | null
  steps?: Step[] | null
}

/**
 * 'word', 'phrase': in a text. 'value': a field of a step has a value. 'order': a step starts before another.
 * 'repeat': a step ran this often or more. 'more': more tokens, or a longer time. 'failedStep': the first step that
 * failed. 'together': two of these in one run.
 */
export type WhyKind = 'word' | 'phrase' | 'value' | 'order' | 'repeat' | 'more' | 'failedStep' | 'together'

/** One thing that a run has. */
export interface WhyPart {
  kind: WhyKind
  /**
   * Where. Words and phrases: 'input', 'output', 'error', 'toolResult' or 'attributes.<path>'. Values: 'name', 'kind',
   * 'model', 'userId', 'service', 'environment', 'tag', 'tool' or 'attributes.<path>'. Orders, repeats and the failed
   * step: 'step'. More: 'tokens' or 'durationMs'.
   */
  field: string
  /** The words (lower case, as the search takes them), the value, the name of the first step, or the number. */
  text: string
  /**
   * 'user': a user wrote these words. They are in the input of the first step of the run (a plain text, not of a tool
   * or a model call) or in a message with the role 'user'. Left out when that is not sure.
   */
  by?: 'user'
  /** Of 'toolResult': the tool. */
  tool?: string
  /** Of an order: the step that starts after it. */
  then?: string
  /** Of a repeat: this many times or more. */
  times?: number
  /** How many words the whole text has that goes with these words, when it is longer. */
  words?: number
  /** The start of that text, at most 240 characters. */
  longer?: string
}

/** Runs with a fact, of the runs that were counted. */
export interface WhyCount { with: number; of: number }

/** Something that the runs of `a` have more often than the runs of `b`. */
export interface WhyFact {
  /** In words: `an output has the word "quota"`. */
  fact: string
  kind: WhyKind
  /** One thing, or two that are in the same run. */
  parts: WhyPart[]
  a: WhyCount
  b: WhyCount
  /** true: counted on every run of both groups. false: on the runs that were read. */
  allRuns: boolean
  /** The index of another fact of the list: this one is in some of the runs of that one. Left out when it stands alone. */
  inside?: number
  /** Other things in the same runs. Left out when empty. */
  sameRuns?: WhyPart[]
  /** How many other words, phrases, values and steps go with this fact and say nothing more. */
  folded: number
  /** Two runs of `a` with it (one, when there is only one). No spanId: a total of the run. */
  examples: { traceId: string; spanId?: string }[]
}

export interface WhyRuns {
  /** How the sentences of the answer call the runs of the group: 'failed runs', 'good runs', 'runs with the tag "v2"'. */
  name: string
  /** The group in words. */
  what: string
  /** Runs in the group. */
  runs: number
  /** Of those, the runs that were read. */
  read: number
  /** Of `runs`, those with a failed step. */
  failed: number
  /** The middle run has this many steps. */
  steps: number
}

/** The answer of `whyTraces`. */
export interface WhyAnswer {
  /** The answer in one or two sentences. */
  summary: string
  /** How the runs of `a` fail: words of their errors, and the first step that failed. At most three. */
  errors: WhyFact[]
  /** The surest first. Empty: nothing that was compared separates the groups. */
  facts: WhyFact[]
  /** true: everything was looked at, and no other thing of these kinds separates the groups. false: see `notLookedAt`. */
  nothingElse: boolean
  /** What was cut, left out or not looked at, one sentence each. */
  notLookedAt: string[]
  /** What else to know about the groups: they have other lengths, other days. */
  notes: string[]
  /** What `facts` compared of a failed run of `a`. */
  compared: 'whole' | 'beforeFailure'
  a: WhyRuns
  b: WhyRuns
  /** On how many runs the answer stands. */
  sample: string
  /** What was compared, for a person. */
  lookedAt: string[]
  /** What the answer cost. */
  work: {
    spansLookedAt: number
    spansRead: number
    textBytes: number
    newTextBytes: number
    things: number
    pairs: number
    memoryBytes: number
    threads: number
    ms: number
  }
}

export interface TraceRef {
  traceId: string
  /** The span with no parent. If the trace has none, its earliest span. */
  rootSpanId: string
  /** Start of the earliest span. */
  startedAt: number
  /** End of the latest span. null while no span has ended. */
  endedAt: number | null
  name: string | null
  userId: string | null
  sessionId: string | null
  spanCount: number
  errorCount: number
  inputTokens: number
  outputTokens: number
  costNanos: number
  /** Parts of `inputTokens`, of `outputTokens` and of `costNanos`, summed over the spans. Left out when 0. */
  cacheReadTokens?: number
  cacheWriteTokens?: number
  reasoningTokens?: number
  inputCostNanos?: number
  outputCostNanos?: number
  /**
   * Time to first token of the trace: milliseconds from its start to the earliest first token of any of its spans
   * (the start of that span plus its `timeToFirstTokenMs`). Left out when no span has one.
   */
  timeToFirstTokenMs?: number
  /** Only when the query has `previewChars`. */
  inputPreview?: string
  outputPreview?: string
  /**
   * Only when the query has `steps`: for each step, the span ids of the match (the earliest). A plain step gives one
   * span, a `count` step the spans it counted (by start), a `none` step none.
   */
  stepSpans?: string[][]
  /** Only when the query has `anyOf`: the branch that matched, from 0. */
  stepBranch?: number
}

export interface TraceList {
  /** All matching traces, not only the returned ones (and not only those after the cursor). */
  count: number
  traces: TraceRef[]
  /** Give it back as `cursor` for the next page. null: no trace after this page (at the time of the call). */
  nextCursor: string | null
}

/** Conditions on a session. */
export interface SessionFilter {
  /** The user of the session: the user of its earliest trace that has one. */
  userId?: string | null
  /** The session started at or after this time. A session starts when its earliest trace starts. */
  from?: number | null
  /** The session started before this time. */
  to?: number | null
}

export interface SessionQuery {
  filter?: SessionFilter | null
  /** By session start; ties by session id ascending. Default newest. */
  sort?: Sort | null
  /** 0 = only the count. Default 50. */
  limit?: number | null
  /** The `nextCursor` of the page before: this page starts right after it. The rule while writes go on: `TraceQuery.cursor`. */
  cursor?: string | null
}

/**
 * One session: the traces with this `sessionId` (a trace's session is its root span's, or else its earliest span's
 * that has one). First trace: the earliest (start, then traceId). Last trace: the latest (start descending, then
 * traceId ascending).
 */
export interface SessionRef {
  sessionId: string
  /** The user of the earliest trace that has one. */
  userId: string | null
  /** Start of the first trace. */
  startedAt: number
  /** The latest end of a trace. null while no span has ended. */
  endedAt: number | null
  traceCount: number
  spanCount: number
  errorCount: number
  inputTokens: number
  outputTokens: number
  costNanos: number
  /** Parts of `inputTokens`, of `outputTokens` and of `costNanos`, summed over the traces. Left out when 0. */
  cacheReadTokens?: number
  cacheWriteTokens?: number
  reasoningTokens?: number
  inputCostNanos?: number
  outputCostNanos?: number
  firstTraceId: string
  lastTraceId: string
  /** The first 200 characters (Unicode code points) of the input of the first trace (the rule of `TraceQuery.previewChars`). */
  firstInput: string
  /** The first 200 characters of the output of the last trace (the same rule). */
  lastOutput: string
}

export interface SessionList {
  /** All matching sessions, not only the returned ones (and not only those after the cursor). */
  count: number
  sessions: SessionRef[]
  /** Give it back as `cursor` for the next page. null: no session after this page (at the time of the call). */
  nextCursor: string | null
}

/** A session and all its traces, oldest first (start, then traceId). For a very large session, page `findTraces` with `filter.sessionId`. */
export interface SessionTraces {
  session: SessionRef
  traces: TraceRef[]
}

/**
 * tag: one group per tag. A span with two tags is in both groups, so the counts of the groups add up to more than
 * the spans; a tag given twice on one span counts once; a span with no tag has the key null.
 */
export type StrField = 'traceId' | 'kind' | 'model' | 'userId' | 'sessionId' | 'name' | 'tag'

/**
 * What makes a group:
 *
 * - `'all'`: one group.
 * - `field`: one group per value.
 * - `time`: buckets of startedAt, `bucketMs` wide, from the Unix epoch (a bucket of a day is a UTC day). Only buckets
 *   with a span are returned.
 * - `attribute`: one group per value at this attribute path, read as in the attributes filter (`'user.plan'`).
 *
 * With `attribute`, the key keeps its type (text, number, true or false; 1.0 is 1). A span with a list there is in
 * the group of each value. A span with no value there (no such path, null, an object) has the key null. Attributes
 * have no column: a path with very many values is slow.
 */
export type GroupBy = 'all' | { field: StrField } | { attribute: string } | { time: { bucketMs: number } }

/**
 * A sum per group.
 *
 * - `costNanos`: cost in nano-dollars.
 * - `durationMs`: spans that have not ended count 0.
 * - `errorCount`: failed spans (status 'error' or an error message).
 * - `totalTokens`: input plus output tokens.
 * - `timeToFirstTokenMs`: the sum of the times (spans with none count 0); its percentile is the useful one.
 *
 * Some are a part of another one. Never add a part to its whole:
 *
 * - `cacheReadTokens` and `cacheWriteTokens` are parts of `inputTokens`
 * - `reasoningTokens` is a part of `outputTokens`
 * - `inputCostNanos` and `outputCostNanos` are parts of `costNanos`
 */
export type Metric =
  | 'inputTokens'
  | 'outputTokens'
  | 'totalTokens'
  | 'costNanos'
  | 'durationMs'
  | 'errorCount'
  | 'cacheReadTokens'
  | 'cacheWriteTokens'
  | 'reasoningTokens'
  | 'inputCostNanos'
  | 'outputCostNanos'
  | 'timeToFirstTokenMs'

/**
 * A percentile of one value of the spans of a group: the duration (ms), or the value `of` names.
 *
 * Spans with no value do not count: spans that have not ended (duration), spans with no such cost, spans with no time
 * to first token. A span always has its token counts, the cached and reasoning ones too: 0 when not given.
 *
 * - Exact: nearest rank, the value at rank ceil(p / 100 * n) of the n values (p 0 = smallest, p 100 = largest).
 * - `approx`: from a sketch, at most 1% off the exact value, small memory for any span count; p 0 and p 100 exact.
 */
export interface Percentile {
  /** 0 to 100, at most 4 decimals. */
  p: number
  /** Default false. */
  approx?: boolean | null
  /** Default 'durationMs'. 'errorCount' is an error. `{ p: 95, of: 'timeToFirstTokenMs' }`. */
  of?: Exclude<Metric, 'errorCount'> | null
}

/** count: the row's count. sum: its sums[i]. percentile: its percentiles[i]. */
export type GroupSortBy = 'count' | { sum: number } | { percentile: number }

/**
 * Ties: key ascending. Rows with no value (a percentile of a group where no span has a value) come last.
 * With thenBy the sort is of the series, not of the rows: see AggregateQuery.thenBy.
 */
export interface GroupSort {
  by: GroupSortBy
  /** Default 'desc'. */
  order?: 'desc' | 'asc' | null
}

export interface AggregateQuery {
  filter?: Filter | null
  /** Default 'all'. */
  groupBy?: GroupBy | null
  /**
   * A second key, for a time series per value. `groupBy` must be a time bucket; `thenBy` is a field or an attribute.
   * One row per bucket and value: `key` is the bucket, `key2` the value.
   *
   * Cost per model per hour:
   * `{ groupBy: { time: { bucketMs: 3600000 } }, thenBy: { field: 'model' }, metrics: ['costNanos'] }`
   *
   * A series is one value over all buckets, and `sort` and `limit` are about the series, not single rows:
   *
   * - the series are put in order by their count, sum or percentile over all matching spans (default: by key)
   * - the first `limit` series are kept, and every bucket of a kept series is returned
   *
   * Rows come by bucket (oldest first), and inside a bucket in the order of the series.
   */
  thenBy?: { field: StrField } | { attribute: string } | null
  metrics?: Metric[] | null
  percentiles?: Percentile[] | null
  /** Default: rows by key. */
  sort?: GroupSort | null
  /** Keep the first `limit` rows after sort (top-N). With thenBy: the first `limit` series. Default: every row. */
  limit?: number | null
}

/** The value; for an attribute also a number, true or false. null: groupBy 'all', or spans with no value. Rows by key: null, then text, then true and false, then numbers. */
export type GroupKey = string | number | boolean | null

export interface GroupRow {
  /** groupBy 'all': null. field or attribute: the value, or null for spans with no value. time: the bucket start. */
  key: GroupKey
  /** The value of thenBy (`key` is then the time bucket). Absent when the query has no thenBy. */
  key2?: GroupKey
  /** Number of spans in the group. */
  count: number
  /** One exact integer sum per requested metric, in the requested order. */
  sums: number[]
  /** One value per requested percentile, in the requested order (ms for a duration); null when no span of the group has a value. Absent when the query asks for none. */
  percentiles?: (number | null)[]
}

/**
 * A field of the trace of a score. model, tag, environment, service: every value that a span of the trace has (a
 * trace with two models is in both groups). userId, sessionId: of the trace. name: of its root span.
 */
export type TraceField = 'model' | 'userId' | 'sessionId' | 'name' | 'tag' | 'environment' | 'service'

/**
 * The key of a group of scores. time: buckets of the score's own time (`at`), aligned to the Unix epoch.
 * traceField: a field of the score's trace. rootAttribute: the value at an attribute path of the root span of the
 * score's trace (paths and values as in `GroupBy` attribute).
 *
 * The trace is read as it is when the query runs, not as it was when the score was written. A score with no trace
 * in the store (a score on a session, a score that came before its trace) and a trace with no value are in the
 * group with the key null.
 */
export type ScoreGroupBy = 'all' | { time: { bucketMs: number } } | { traceField: TraceField } | { rootAttribute: string }

/** Ties: key ascending. Rows with no average come last. With thenBy the sort is of the series. */
export interface ScoreSort {
  by: 'count' | 'avg'
  /** Default 'desc'. */
  order?: 'desc' | 'asc' | null
}

/**
 * Sums of the scores with one name. The average of `quality` per day:
 * `{ score: { name: 'quality' }, groupBy: { time: { bucketMs: 86400000 } } }`. Per model, for one environment:
 * `{ score: { name: 'quality' }, traces: { environment: 'prod' }, groupBy: { traceField: 'model' } }`.
 */
export interface ScoreAggregateQuery {
  /** Which scores: the name (it must be given) and conditions on the score. `from` and `to` are the time range of a chart. */
  score: ScoreFilter
  /**
   * Only the scores of the traces that meet this filter (the filter of `findTraces`). A score with no trace in the
   * store does not count then. To compare two groups of traces (two experiments, two environments), run the query
   * once per group.
   */
  traces?: TraceFilter | null
  /** Default 'all'. */
  groupBy?: ScoreGroupBy | null
  /**
   * A second key, for a time series per value. groupBy must be a time bucket; `key` is then the bucket and `key2`
   * the value. `sort` and `limit` are about the series (one value over all buckets), as in `AggregateQuery.thenBy`.
   */
  thenBy?: { traceField: TraceField } | { rootAttribute: string } | null
  /** Percentiles of the value, each 0 to 100 with at most 4 decimals. Exact (nearest rank): a value that occurred. */
  percentiles?: number[] | null
  /** Default: rows by key. */
  sort?: ScoreSort | null
  /** Keep the first `limit` rows after sort. With thenBy: the first `limit` series. Default: every row. */
  limit?: number | null
}

export interface ScoreRow {
  /** groupBy 'all': null. time: the bucket start. traceField or rootAttribute: the value, or null. */
  key: GroupKey
  /** The value of thenBy (`key` is then the time bucket). Absent when the query has no thenBy. */
  key2?: GroupKey
  /** Scores in the group, of every type. */
  count: number
  /**
   * The average value of the scores that are not a category: of numbers, and of booleans (the share of true). null
   * when the group has only categories. The same on every run: the exact sum, rounded once, divided by the count.
   */
  avg: number | null
  /** One value per requested percentile, of the same scores as `avg`. Absent when the query asks for none. */
  percentiles?: (number | null)[]
  /** The scores of the group that have a label, counted per label. */
  labels: Record<string, number>
}

/** What a write that returned survives. none: no write log. os: a crash of the process. disk: a crash of the machine. */
export type Durability = 'none' | 'os' | 'disk'

/** Doc store compression. zstd level: 1 to 22. A writer uses it for the files it writes: old files stay as they are and stay readable. */
export type Compression = 'lz4' | { zstd: number }

/** Every field is optional; absent fields take the magpiedb default (shown). */
export interface Options {
  /** Default 'disk'. */
  durability?: Durability
  /** Milliseconds from the first uncommitted write to an automatic commit. Default 500. null: no timer. */
  commitInterval?: number | null
  /** `write` waits when this many bytes are accepted but not yet indexed. Default 256 MiB. */
  maxQueuedBytes?: number
  /** Memory the writer may use before it flushes a segment. Default 256 MiB. */
  writerHeapBytes?: number
  /** Threads that build the index. Default 1. */
  indexingThreads?: number
  /** Default { zstd: 9 }. */
  compression?: Compression
  /**
   * Stored spans are compressed in blocks of about this many bytes. A bigger block makes the store smaller; a read
   * of one span decompresses its whole block. Like `compression`, for the files this writer writes. Default 1048576.
   * Trace summaries (with the previews), scores and session rows are in a second index that always has small blocks.
   */
  docstoreBlockBytes?: number
  /** Keep every segment sorted by trace. Chosen when the store is created. Default false. */
  clusterByTrace?: boolean
  /** A segment with more span text than this is not merged again. Default 1 GiB. */
  finalSegmentBytes?: number
  /** Spans of recent traces the writer remembers. Default 500000. */
  traceCacheSpans?: number
  /**
   * The memory a bulk load may use, in bytes. Default: a quarter of the memory of the machine or of its container, at
   * most 2 GiB. 0, fewer than 4 CPUs, or less than about 1.2 GB:
   * one thread, as for a small write.
   *
   * A store that takes 32 MB of spans with no commit in between builds its files on several threads side by side (2 to
   * 7 times as fast), until the first pause. For the most speed write in batches and call `commit()` once, at the end.
   *
   * In a bulk load the timer of `commitInterval` waits for a pause, 10 seconds at most: then the writes are searchable.
   * With no timer (`commitInterval: null`), only `commit()` and the size of the load count.
   */
  loadMemoryBytes?: number
  /** Open without a writer. Many read-only processes can open one store. Default false. */
  readOnly?: boolean
  /**
   * Keep spans this many milliseconds. Default: not set, keep everything.
   *
   * The writer calls `dropBefore(now - retentionMs)` when the store opens and then every 10 minutes. The cutoff is a
   * whole hour, so while the store is open a span is gone at most 1 hour and 10 minutes after it got too old (plus the
   * time of the drop).
   */
  retentionMs?: number
  /**
   * The tight pack: the texts of a trace go into a pack file when each of its spans started more than this many
   * milliseconds ago. Default: not set, no pack is made. 0 is refused.
   *
   * Old runs then take much less disk, and every query answers as before; a text search in old runs is slower. A
   * store that was opened with it keeps its packs when the option is left out again.
   */
  packAfterMs?: number
  /**
   * A price table. Default: not set, no cost is computed.
   *
   * With one, `write` and `upsert` compute the cost of a span that has a model of the table and tokens and comes with no
   * cost, and store it with the span (`costComputed: true`). A model that is not in the table gets no cost.
   *
   * The cost is computed once: a new table changes the cost of new spans only.
   */
  prices?: Prices | null
  /**
   * Mask private data. Default: not set, nothing is masked.
   *
   * With a policy, `write`, `upsert` and `writeScores` replace every match of its rules before the write goes into the
   * write log: no file of the store holds the original text, and no search finds it.
   *
   * - Masked: `input`, `output`, `error`, every string value in `attributes` and `events` (all depths), and the `label`
   *   and `comment` of a score.
   * - Not masked: ids, `name`, `kind`, `model`, `service`, `environment`, `tags`, attribute keys, numbers.
   *
   * A wrong rule rejects `open`. A new policy changes new writes only.
   */
  mask?: MaskPolicy | null
  /**
   * Keep a repeated piece of a long text once (a pointer). Default true; `false` writes every text whole.
   *
   * A text that has at least 1 KB, and one sixteenth of its length, in common with other texts of the same trace and
   * hour is cut into pieces of about 1 KB, and a piece that an earlier span of them holds is stored once.
   *
   * The writer may also cut a new text of a kind that often repeats. The other texts are written whole. Every read gives
   * the whole text back.
   *
   * Not a part of the file format: a store opens with either value.
   */
  pieces?: boolean
  /**
   * What `open` does with a store that an older release wrote (an older file format):
   *
   * - `'never'` (default): `open` fails with an error that names the upgrade (`upgrade.check`, `upgrade.run`), and
   *   changes nothing.
   * - `'auto'`: an open for writing upgrades the store in place first. No old copy is kept: there is no `upgrade.undo`,
   *   and the older release refuses the store from then on.
   *
   * A read-only open never upgrades.
   */
  upgrade?: 'never' | 'auto'
}

/** What `upgrade.check` says. Byte counts are numbers. */
export interface UpgradeCheck {
  /** The format number of the store, and of this package. */
  from: number
  to: number
  /** false: the store has the format of this package. */
  needed: boolean
  /** `'rebuild'` (every span and score is read and written again) or `'none'`. */
  kind: string
  /** 1: the files are in the store folder itself. 2 and up: in its folder `gen-<number>`, after an upgrade. */
  generation: number
  sourceBytes: number
  tailBytes: number
  /** The records of the write log that the upgrade applies; of those, the deletes by filter. */
  tailRecords: number
  deletesByFilter: number
  /** true: the upgrade changes what a query means, and no delete of the write log that runs a query is run. */
  queriesChange: boolean
  /** What the upgrade needs free on the volume of the store, and what is free (null: the volume gives no numbers). */
  needBytes: number | null
  freeBytes: number | null
  enoughRoom: boolean
  /** What it needs on a volume that makes no hard link, where it copies the files (null: it copies no file). */
  needBytesWithCopies: number | null
  /** The old copy of an earlier upgrade (0: none), and when that upgrade was done (ms). */
  oldCopyBytes: number
  oldCopySinceMs: number | null
  /** Folders of an upgrade that did not finish. The next `upgrade.run`, `finalize`, `undo` or open for writing removes them. */
  leftovers: string[]
}

/** What `upgrade.run`, `upgrade.finalize` and `upgrade.undo` say. */
export interface UpgradeReport {
  from: number
  to: number
  /** `'rebuild'`, `'none'` (the store had the format already), `'finalize'` or `'undo'`. */
  kind: string
  generation: number
  spans: number
  scores: number
  traces: number
  sourceBytes: number
  tailBytes: number
  tailRecords: number
  deletesByFilter: number
  /** Deletes of the write log that were not run, because the upgrade changes what a query means. Send them again. */
  deletesNotRun: number
  walSeq: number
  /** `run`: the bytes of the old copy that is kept. `finalize`: the bytes removed. `undo`: the bytes of the new files removed. */
  oldCopyBytes: number
  /** `undo`: the writes after the upgrade that are lost. */
  writesLost: number
}

/**
 * The upgrade in place of a store that an older release wrote. No
 * store may be open for writing on the folder (the calls but `check` take its writer lock).
 */
export declare const upgrade: {
  /** What an upgrade would do. It only reads: no lock, no file. */
  check(path: string, options?: Options): Promise<UpgradeCheck>
  /**
   * The upgrade. Until its last step the store is as it was (a failure changes nothing). After it the old files
   * stay in the store folder as the old copy, until `finalize`; `undo` goes back to them.
   */
  run(path: string, options?: Options): Promise<UpgradeReport>
  /** Removes the old copy. After it there is no `undo`. */
  finalize(path: string): Promise<UpgradeReport>
  /**
   * Goes back to the old copy. Writes after the upgrade are lost: the call fails when there is one, unless
   * `loseWrites`.
   */
  undo(path: string, options?: { loseWrites?: boolean }): Promise<UpgradeReport>
}

/** What to mask (`Options.mask`). `{ rules: [{ builtin: 'email' }], dropAttributes: ['user.address'] }` */
export interface MaskPolicy {
  /** Where two matches start at one place and are equally long, the first rule wins. */
  rules?: MaskRule[]
  /**
   * Attribute paths whose values are removed whole. A dot is a path step, as in an attribute filter, and a path
   * names everything below it.
   */
  dropAttributes?: string[]
}

/**
 * One rule: `builtin` or `pattern`. The built-in rules are narrow on purpose, and none finds names of people:
 * - `email`: ASCII addresses.
 * - `credit_card`: 13 to 19 digits (in one run, in four groups of four, or as 4-6-4 or 4-6-5 with spaces or
 *   dashes) that start with 2 to 6 and pass the Luhn check.
 * - `ipv4`: four numbers of 0 to 255 with dots.
 * - `phone`: `+` and 8 to 15 digits, with spaces, dots, dashes or brackets between them. No `+`: not found.
 * - `secret`: `sk-` keys (OpenAI and others), Stripe live keys, AWS access key ids, GitHub tokens, Slack tokens,
 *   Google API keys, JWTs, `Bearer <token>`, PEM private key blocks.
 */
export interface MaskRule {
  /** The name in `maskCounts` and in the default `replace`. Needed with `pattern`; default: the name of the built-in. */
  name?: string
  builtin?: 'email' | 'credit_card' | 'ipv4' | 'phone' | 'secret'
  /** A regex in the syntax of the Rust `regex` crate (no look-around, no back-references). */
  pattern?: string
  /** The text that goes in the place of a match, as it is. Not empty. Default: the name in upper case, `[EMAIL]`. */
  replace?: string
}

/** What the mask policy replaced since the store opened. Counts only, never a value. */
export interface MaskCounts {
  /** One row per rule, in the order of the policy: matches replaced. */
  rules: { name: string, masked: number }[]
  /** Attribute values that `dropAttributes` removed. */
  droppedAttributes: number
}

/**
 * What the tokens of each model cost, in US dollars per one million tokens (as the price pages of the providers
 * give them), by the exact model name of the spans. At most 6 decimals. No price list comes with magpiedb.
 * `{ perMillionTokens: { 'made-up-model': { input: 3, output: 15, cacheRead: 0.3, cacheWrite: 3.75 } } }`
 */
export interface Prices {
  perMillionTokens: Record<string, ModelPrice>
}

export interface ModelPrice {
  input: number
  output: number
  /** Input tokens read from the provider's cache. Default: the `input` price. */
  cacheRead?: number | null
  /** Input tokens written to the provider's cache. Default: the `input` price. */
  cacheWrite?: number | null
}

/** What `dropBefore` did. */
export interface DropReport {
  /** The cutoff used (ms): the given time, rounded down to a whole hour. */
  cutoff: number
  spansDropped: number
  /** Traces that lost all their spans: their summaries and their scores are gone too. */
  tracesDropped: number
  /** Traces that keep the spans from the cutoff on: their summaries were made again from those. */
  tracesCut: number
  /** Span segments that held old spans only: they went as whole files, with no merge. */
  segmentsRemoved: number
}

/**
 * Which traces `deleteTraces` removes. Exactly one of (the depth rule holds for the filter):
 * - `{ userId }`: every trace that has a span with this `userId`. A trace with spans of two users goes whole.
 * - `{ sessionId }`: every trace that has a span with this `sessionId`.
 * - `{ traceIds }`: these traces. Scores of a listed trace go also when the trace has no span.
 * - `{ filter }`: every trace that `findTraces` gives for this filter. A filter with no condition is an error: it
 *   matches every trace. A filter with `inputText` or `outputText` at any level is an error.
 */
export type DeleteTraces = { userId: string } | { sessionId: string } | { traceIds: string[] } | { filter: TraceFilter }

/** What `deleteTraces` did. When the promise resolves, the delete is committed. */
export interface DeleteReport {
  tracesDeleted: number
  spansDeleted: number
  scoresDeleted: number
  /** Span segments that held a deleted span. */
  segmentsTouched: number
  /**
   * Segments that hold deleted documents after this delete. Their bytes are still in the files of the store;
   * `purgeDeleted` brings this to 0.
   */
  segmentsWithDeleted: number
}

/** What `purgeDeleted` did. */
export interface PurgeReport {
  /** Segments written again without their deleted documents. Neighbours in time are written into one new segment where they fit, and such a group can hold a segment with no deleted document: it is counted too. */
  segmentsRewritten: number
  /** Live documents written again: the cost. */
  docsRewritten: number
  /** Deleted documents that left the files. */
  docsRemoved: number
  /** Segments that hold deleted documents when the call ends. 0 unless other writes ran during the call. */
  segmentsWithDeleted: number
  /** Bytes of all files of the store before and after. */
  bytesBefore: number
  bytesAfter: number
  /** Bytes of the old copy of an upgrade in place that the purge removed first. 0: the store had none. After
   *  an upgrade that copied no span the store uses the same files: these bytes were shared, and little room comes free. */
  oldCopyBytesRemoved: number
}

/** A trace store in one directory. One writer per directory; any number of read-only stores. */
/** A rule that the traces of a scope must keep. `scope` is required: `{}` is every trace. */
export interface Contract {
  version: 1
  scope: TraceFilter
  /** Fewer traces than this: UNKNOWN. Default 1. */
  minTraces?: number
  mode: 'forbid' | 'require'
  /** Ask the predicate once for each span that meets this span. */
  forEach?: { as: string, span: Filter } | null
  /** Exactly one of `steps`, `anyOf`, `costAbove`. */
  predicate: { steps: Step[] } | { anyOf: Step[][] } | { costAbove: { span: Filter, nanos: number } }
}

/** A contract, and the traces whose verdict is already known. */
export interface VerifyQuery {
  contract: Contract
  knownFailures: string[]
  knownSuccesses: string[]
  heldOut?: TraceFilter | null
}

/** One trace of a check: why it failed or is unknown. */
export interface Evidence {
  traceId: string
  code: string
  reason: string
  anchorSpanId: string | null
  branch: number | null
  stepSpans: string[][]
  costSpanIds: string[]
  missingSpanId: string | null
}

/** The answer of `checkContract`. */
export interface CheckReport {
  verdict: 'PASS' | 'FAIL' | 'UNKNOWN'
  scopedTraces: number
  checkedTraces: number
  passedTraces: number
  failedTraces: number
  unknownTraces: number
  truncated: boolean
  limitHit: string | null
  belowMinimum: boolean
  failures: Evidence[]
  unknowns: Evidence[]
  samplesOmitted: boolean
}

/** The answer of `verifyContract`. A PASS can hold a check that is FAIL: the contract caught the known failures. */
export interface VerifyReport {
  verdict: 'PASS' | 'FAIL' | 'UNKNOWN'
  check: CheckReport
  caught: string[]
  missed: string[]
  falsePositives: string[]
  trueNegatives: string[]
  missing: string[]
  outOfScope: string[]
  unknown: string[]
  falsePositiveCount: number
  recall: { numerator: number, denominator: number } | null
  cases: { traceId: string, expected: 'PASS' | 'FAIL' | 'UNKNOWN', actual: 'PASS' | 'FAIL' | 'UNKNOWN' | null, evidence: Evidence[] }[]
}

export declare class Store {
  private constructor()
  /** Opens or creates the store in `path`. */
  static open(path: string, options?: Options): Promise<Store>
  /** Adds spans (no check for an older version). Searchable after the next commit. Returns the count. */
  write(spans: Span[]): Promise<number>
  /** Adds spans, each replacing the stored span with the same traceId and spanId. */
  upsert(spans: Span[]): Promise<number>
  /** Adds scores. A score replaces the one with the same target (trace, span or session), name, source, author and eval id. A batch with one invalid score is refused whole. */
  writeScores(scores: Score[]): Promise<number>
  /** Removes a trace: its spans, scores and summary. Takes effect at the next commit. */
  deleteTrace(traceId: string): Promise<void>
  /**
   * Retention: removes every span with `startedAt` before `cutoffMs`, rounded DOWN to a whole hour. A trace with no
   * span left goes with its summary and its scores; a trace that keeps spans gets its summary made again from them.
   * Commits (first what was written so far, then the drop) and resolves when the drop is durable.
   */
  dropBefore(cutoffMs: number): Promise<DropReport>
  /**
   * Deletes whole traces for privacy: every trace that `what` matches, with all its spans, its summary and its scores.
   *
   * Commits (first what was written so far, then the delete). When the promise resolves, no query gives the deleted
   * data. A span written after the call stays: it starts the trace again.
   *
   * The bytes of the deleted spans stay in the files of the store until `purgeDeleted`.
   */
  deleteTraces(what: DeleteTraces): Promise<DeleteReport>
  /** All data of one user: `deleteTraces({ userId })`. */
  deleteUser(userId: string): Promise<DeleteReport>
  /** One session: `deleteTraces({ sessionId })`. The scores on the session go too. */
  deleteSession(sessionId: string): Promise<DeleteReport>
  /**
   * Takes the bytes of deleted documents off the disk: writes again every segment that holds one, and waits for it.
   * One call serves many deletes. The cost is the live documents of those segments (`docsRewritten`).
   *
   * Commits first, so the write log holds nothing from before the call. With `segmentsWithDeleted` 0 in the answer, no
   * file of the store holds a document that was deleted before the call.
   */
  purgeDeleted(): Promise<PurgeReport>
  /** Makes everything written so far durable and searchable. Returns the commit's operation stamp. */
  commit(): Promise<number>
  /** Matching spans, sorted by time: the rows of `searchPage`. */
  search(query: SearchQuery): Promise<SpanRef[]>
  /** One page of matching spans and the cursor of the next page. */
  searchPage(query: SearchQuery): Promise<SpanList>
  count(filter?: Filter): Promise<number>
  /** Every span of one trace with all fields, by startedAt, then spanId. */
  getTrace(traceId: string): Promise<StoredSpan[]>
  /** Every score of one trace (on the trace and on its spans), by time, then name. */
  getScores(traceId: string): Promise<StoredScore[]>
  /** Every score on one session itself (`sessionId` of the score), by time, then name. The scores of its traces are in `getScores`. */
  getSessionScores(sessionId: string): Promise<StoredScore[]>
  /**
   * Sums of the scores with one name: per group the count, the average, percentiles and the count per label.
   * Rows by key, or by `sort`, cut to `limit`. With `traces`, a trace field or a root attribute it is a join: it
   * also reads one trace summary per distinct trace of the matching scores.
   */
  aggregateScores(query: ScoreAggregateQuery): Promise<ScoreRow[]>
  /**
   * One page of the spans of a trace without their text, by startedAt, then spanId (the order of `getTrace`), with the
   * count of all its spans.
   *
   * For a trace that is too big for `getTrace`: the list draws the tree, `getSpan` gets the text of one step. Read from
   * columns; only the parent ids are read from the stored spans of the page.
   */
  traceSpans(query: TraceSpansQuery): Promise<TraceSpanList>
  /**
   * One span with all fields. null: no such span. Reads one stored span, not the trace. A span written more than
   * once with `write`: the copy that started last.
   */
  getSpan(key: SpanKey): Promise<StoredSpan | null>
  /**
   * Run diff: "It worked yesterday, it fails today, why?" in one call. Two traces lined up step by step, what differs at
   * each pair, and the first step where they differ (`firstDifference`, with the reason in words).
   *
   * A trace with no span is an error (`diff: trace a not found ...`). Reads at most `maxSteps` spans of each run.
   */
  diffTraces(query: DiffQuery): Promise<TraceDiff>
  /**
   * Why? Two groups of runs compared: what the runs of `a` have that the runs of `b` do not, as a short list of plain
   * facts, each with its counts and two example runs. The facts show what goes together, not what led to what.
   *
   * The failed runs against the others: `{ a: { filter: { hasError: true } } }`.
   *
   * Reads the texts of at most `maxRuns` runs of each group, with half of the CPUs, one question at a time in the
   * process.
   */
  whyTraces(query: WhyQuery): Promise<WhyAnswer>
  /**
   * Checks a JSON rule on the traces as they are now. The answer is PASS, FAIL or UNKNOWN, with the traces that failed.
   * Scope picks the traces. A missing value is UNKNOWN, not a pass. Counts are refused when they are larger than 2^53.
   */
  checkContract(contract: Contract): Promise<CheckReport>
  /** Checks a contract, then says whether it catches the known failures and leaves the known successes. */
  verifyContract(query: VerifyQuery): Promise<VerifyReport>
  /**
   * Every span that matches, oldest first, as JSON Lines: one span per line, in the shape that `write` takes.
   *
   * Each item is a string of whole lines (each ended by '\n'), at most a few MB. The next one is made when the loop asks
   * for it, so memory stays small for a store of any size. A line has no line break inside, also not U+2028 or U+2029.
   *
   * The export reads the commit of the moment it starts: later writes and deletes are not in it. It keeps the files of
   * that commit open until the loop ends; leave the loop (`break`) to give it up.
   */
  export(query?: ExportQuery | null): AsyncGenerator<string, void, void>
  /** Every score (with a time range on `at`, if given) as JSON Lines, in the shape that `writeScores` takes. In no promised order. */
  exportScores(query?: ScoreExportQuery | null): AsyncGenerator<string, void, void>
  findTraces(query: TraceQuery): Promise<TraceList>
  /** One page of sessions with their sums and previews, newest first by default. */
  findSessions(query: SessionQuery): Promise<SessionList>
  /** One session and its traces, oldest first. null: no trace has this session id. */
  getSession(sessionId: string): Promise<SessionTraces | null>
  /** Count, exact integer sums and duration percentiles per group, over matching spans. Rows by key, or by `sort`, cut to `limit`. */
  aggregate(query: AggregateQuery): Promise<GroupRow[]>
  /** What `Options.mask` replaced since this store opened. null: the store has no mask policy, or is read-only. */
  maskCounts(): Promise<MaskCounts | null>
  spanCount(): Promise<number>
  traceCount(): Promise<number>
  segmentCount(): Promise<number>
  /** Bytes of all files in the store directory. */
  diskBytes(): Promise<number>
  /** Picks up commits made by the writer process (read-only stores also do this on their own). */
  refresh(): Promise<void>
  /** Commits, waits for merges and releases the writer lock. Later calls are rejected. */
  close(): Promise<void>
}
