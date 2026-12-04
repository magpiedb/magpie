// The JSON shapes of the query API that the viewer reads (crates/core/src/query.rs, export.rs, session.rs, span.rs,
// score.rs; crates/server/src/stats.rs). Only the fields the viewer uses; the API may send more.

export type Text = { words: string } | { phrase: string } | { contains: string } | { prefix: string };

/** Conditions on one span (`Filter`). */
export interface SpanFilter {
  text?: Text;
  traceId?: string;
  kind?: string;
  model?: string;
  name?: string;
  and?: SpanFilter[];
}

/** Conditions on a trace (`TraceFilter`). */
export interface TraceFilter {
  traceId?: string;
  userId?: string;
  sessionId?: string;
  name?: string;
  hasError?: boolean;
  from?: number;
  to?: number;
  tag?: string;
  service?: string;
  environment?: string;
  anySpan?: SpanFilter[];
}

export interface TraceQuery {
  filter?: TraceFilter;
  anySpan?: SpanFilter[];
  limit?: number;
  cursor?: string | null;
  previewChars?: number;
}

export interface TraceRef {
  traceId: string;
  rootSpanId: string;
  startedAt: number;
  endedAt?: number | null;
  name?: string | null;
  userId?: string | null;
  sessionId?: string | null;
  spanCount: number;
  errorCount: number;
  inputTokens: number;
  outputTokens: number;
  costNanos: number;
  cacheReadTokens?: number;
  cacheWriteTokens?: number;
  reasoningTokens?: number;
  timeToFirstTokenMs?: number;
  inputPreview?: string;
  outputPreview?: string;
}

export interface TraceList {
  count: number;
  traces: TraceRef[];
  nextCursor?: string | null;
}

export interface Bucket {
  at: number;
  count: number;
  failed: number;
}

export interface TraceStats {
  /** Every matching trace, when all were read (`complete`); null when the server stopped at its cap. */
  count: number | null;
  scanned: number;
  complete: boolean;
  failed: number;
  ended: number;
  durationP50Ms: number | null;
  durationP95Ms: number | null;
  inputTokens: number;
  outputTokens: number;
  costNanos: number;
  bucketMs: number | null;
  from: number | null;
  to: number | null;
  buckets: Bucket[];
}

/** One row of the light span list of a trace (`TraceSpan`). */
export interface TraceSpan {
  spanId: string;
  parentSpanId?: string | null;
  name: string;
  kind: string;
  model?: string | null;
  startedAt: number;
  endedAt?: number | null;
  hasError: boolean;
  inputTokens: number;
  outputTokens: number;
  cost?: number | null;
}

export interface TraceSpanList {
  count: number;
  spans: TraceSpan[];
  nextCursor?: string | null;
}

export interface SpanEvent {
  name?: string;
  time?: number;
  attributes?: unknown;
}

/** A whole span (`Span`). */
export interface Span {
  traceId: string;
  spanId: string;
  parentSpanId?: string | null;
  kind: string;
  name?: string;
  model?: string | null;
  startedAt: number;
  endedAt?: number | null;
  status?: string | null;
  error?: string | null;
  input?: string;
  output?: string;
  inputTokens?: number;
  outputTokens?: number;
  cacheReadTokens?: number;
  cacheWriteTokens?: number;
  reasoningTokens?: number;
  timeToFirstTokenMs?: number;
  cost?: number | null;
  inputCost?: number | null;
  outputCost?: number | null;
  costComputed?: boolean;
  userId?: string | null;
  sessionId?: string | null;
  service?: string | null;
  environment?: string | null;
  tags?: string[];
  attributes?: unknown;
  events?: SpanEvent[] | SpanEvent | null;
}

export interface SpanRef {
  traceId: string;
  spanId: string;
  startedAt: number;
}

export interface Score {
  name: string;
  value?: number;
  type?: string;
  label?: string | null;
  source?: string | null;
  comment?: string | null;
  traceId?: string | null;
  spanId?: string | null;
  sessionId?: string | null;
  at?: number;
}

export interface SessionRef {
  sessionId: string;
  userId?: string | null;
  startedAt: number;
  endedAt?: number | null;
  traceCount: number;
  spanCount: number;
  errorCount: number;
  inputTokens: number;
  outputTokens: number;
  costNanos: number;
  firstInput?: string | null;
  lastOutput?: string | null;
}

export interface SessionList {
  count: number;
  sessions: SessionRef[];
  nextCursor?: string | null;
}

export interface SessionTraces {
  session: SessionRef;
  traces: TraceRef[];
}

export interface Storage {
  mode?: string;
  spans: number;
  traces: number;
  diskBytes: number;
}

export interface GroupRow {
  key: unknown;
  count: number;
  sums: number[];
}

export interface SpanList {
  spans: SpanRef[];
  nextCursor?: string | null;
}
