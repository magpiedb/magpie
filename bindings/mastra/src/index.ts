// Mastra observability storage on Magpie: spans and traces (the tracing part of `ObservabilityStorage`).
// Mastra interface: packages/core/src/storage/domains/observability/base.ts in github.com/mastra-ai/mastra.
// README.md lists what maps, what does not, and which Mastra tests pass.

import { Store } from '@magpie/node';
import type { Filter, Options as MagpieOptions, Span as MagpieSpan, SpanRef, StoredSpan } from '@magpie/node';
import { ErrorCategory, ErrorDomain, MastraError } from '@mastra/core/error';
import {
  BRANCH_SPAN_TYPE_SET,
  MastraCompositeStore,
  ObservabilityStorage,
  buildSpanQueryResponse,
  buildStoredPreview,
  getStringAttribute,
  listBranchesArgsSchema,
  listTracesArgsSchema,
  spanRecordSchema,
  toTraceSpan,
  TraceStatus,
} from '@mastra/core/storage';
import type {
  BatchCreateSpansArgs,
  BatchDeleteTracesArgs,
  BatchUpdateSpansArgs,
  BatchUpdateUnendedSpansResponse,
  CreateSpanArgs,
  GetRootSpanArgs,
  GetRootSpanResponse,
  GetSpanArgs,
  GetSpanResponse,
  GetSpansArgs,
  GetSpansResponse,
  GetStructureResponse,
  GetTraceArgs,
  GetTraceResponse,
  ListBranchesArgs,
  ListBranchesResponse,
  ListTracesArgs,
  ListTracesResponse,
  ObservabilityStorageFeature,
  SpanQueryPayload,
  SpanQueryResponse,
  SpanQuerySelectedRow,
  SpanRecord,
  StorageDomains,
  TrustedSpanQueryPlan,
  TrustedTraceQueryScalarPredicate,
  UpdateSpanArgs,
} from '@mastra/core/storage';

export interface MagpieObservabilityConfig {
  /** The store folder. One writer process per folder. */
  path: string;
  /** `@magpie/node` options (durability, commitInterval, compression, ...). */
  options?: MagpieOptions;
}

/** The one Magpie span event that holds the Mastra record as written, for an exact read back. */
const RECORD_EVENT = 'mastra.span';

/** Mastra fields kept under `attributes.mastra` so that list filters can match them exactly. */
const ATTR_FIELDS = [
  'entityType', 'entityId', 'entityName', 'entityVersionId',
  'parentEntityType', 'parentEntityId', 'parentEntityName', 'parentEntityVersionId',
  'rootEntityType', 'rootEntityId', 'rootEntityName', 'rootEntityVersionId',
  'organizationId', 'resourceId', 'runId', 'threadId', 'requestId', 'source', 'experimentId',
  'provider', 'outcome', 'stopReason', 'spanId', 'parentSpanId',
] as const;

/** Mastra filter field -> Magpie Filter field. */
const NATIVE: Record<string, keyof Filter> = {
  traceId: 'traceId',
  spanType: 'kind',
  model: 'model',
  userId: 'userId',
  sessionId: 'sessionId',
  environment: 'environment',
  serviceName: 'service',
};

/** Longest metadata / scope value (as JSON) that is indexed for filters. */
const MAX_INDEXED_JSON = 1024;

type Residual = (span: SpanRecord) => boolean;
type Ref = { traceId: string; spanId: string };

function unsupported(what: string): MastraError {
  return new MastraError({
    id: 'MAGPIE_OBSERVABILITY_NOT_SUPPORTED',
    domain: ErrorDomain.MASTRA_OBSERVABILITY,
    category: ErrorCategory.USER,
    text: `The Magpie observability store does not support ${what}`,
  });
}

/** JSON text with sorted keys: equal values give equal text. */
function canonical(value: unknown): string {
  const sort = (v: unknown): unknown => {
    if (v != null && typeof (v as { toJSON?: unknown }).toJSON === 'function') v = (v as { toJSON(): unknown }).toJSON();
    if (Array.isArray(v)) return v.map(sort);
    if (v != null && typeof v === 'object') {
      return Object.fromEntries(Object.keys(v).sort().map(k => [k, sort((v as Record<string, unknown>)[k])]));
    }
    return v;
  };
  return JSON.stringify(sort(value)) ?? 'null';
}

/** One key of an attribute path: dots and backslashes in the key are not path separators. */
const pathKey = (key: string) => key.replace(/\\/g, '\\\\').replace(/\./g, '\\.');

/** { key: canonical(value) } for the keys whose value is short enough to index. */
function indexedJson(obj: Record<string, unknown> | null | undefined) {
  if (obj == null || typeof obj !== 'object') return undefined;
  const out: Record<string, string> = {};
  for (const [k, v] of Object.entries(obj)) {
    if (v === undefined) continue;
    const c = canonical(v);
    if (c.length <= MAX_INDEXED_JSON) out[k] = c;
  }
  return out;
}

/** Readable text of a payload, for the Magpie input / output words (same rules as magpie-server `to_text`). */
const SKIP = new Set(['type', 'id', 'index', 'finish_reason']);
const BODY = new Set(['content', 'parts', 'text', 'response', 'result', 'arguments', 'value', 'message', 'messages', 'prompt', 'output', 'input']);
export function toText(value: unknown): string {
  let out = '';
  const parse = (s: string): object | undefined => {
    const t = s.trimStart();
    if (!t.startsWith('{') && !t.startsWith('[')) return undefined;
    try {
      const j: unknown = JSON.parse(s);
      return j != null && typeof j === 'object' ? j : undefined;
    } catch {
      return undefined;
    }
  };
  const write = (v: unknown): void => {
    if (v == null) return;
    if (typeof v === 'string') {
      const j = parse(v);
      if (j !== undefined) return write(j);
      out += `${v}\n`;
      return;
    }
    if (v instanceof Date) return void (out += `${v.toISOString()}\n`);
    if (typeof v !== 'object') return void (out += `${String(v)}\n`);
    if (Array.isArray(v)) return v.forEach(write);
    const m = v as Record<string, unknown>;
    if (typeof m.role === 'string') out += `${m.role}: `;
    // A message or a message part. Other objects (tool arguments) keep every key.
    const wrapper = typeof m.role === 'string' || Object.keys(m).some(k => BODY.has(k));
    for (const [k, x] of Object.entries(m)) {
      if (k === 'role' || (wrapper && SKIP.has(k))) continue;
      const scalar = !(x == null || typeof x === 'object' || (typeof x === 'string' && parse(x) !== undefined));
      if (scalar && !BODY.has(k)) out += `${k}: `;
      write(x);
    }
    if (out && !out.endsWith('\n')) out += '\n';
  };
  write(value);
  return out.trimEnd();
}

function errorText(error: unknown): string {
  if (typeof error === 'string') return error;
  const message = (error as { message?: unknown } | null)?.message;
  if (typeof message === 'string' && message) return message;
  return canonical(error);
}

const ms = (d: Date | string | number | null | undefined) => (d == null ? null : new Date(d).getTime());

/** Mastra span record -> Magpie span. */
function toMagpie(span: SpanRecord): MagpieSpan {
  const mastra: Record<string, unknown> = {
    isEvent: span.isEvent === true,
    ended: span.endedAt != null,
    branch: BRANCH_SPAN_TYPE_SET.has(span.spanType),
  };
  for (const f of ATTR_FIELDS) {
    const v = (span as Record<string, unknown>)[f];
    if (typeof v === 'string') mastra[f] = v;
  }
  if (span.tags?.length) mastra.tags = span.tags;
  const metadata = indexedJson(span.metadata);
  if (metadata) mastra.metadata = metadata;
  const scope = indexedJson(span.scope);
  if (scope) mastra.scope = scope;

  const record = {
    ...span,
    startedAt: ms(span.startedAt),
    endedAt: ms(span.endedAt),
    createdAt: ms(span.createdAt),
    updatedAt: ms(span.updatedAt),
  };
  return {
    traceId: span.traceId,
    spanId: span.spanId,
    parentSpanId: span.parentSpanId ?? null,
    name: span.name,
    kind: span.spanType,
    model: span.model ?? null,
    userId: span.userId ?? null,
    sessionId: span.sessionId ?? null,
    service: span.serviceName ?? null,
    environment: span.environment ?? null,
    tags: span.tags ?? [],
    startedAt: ms(span.startedAt)!,
    endedAt: ms(span.endedAt),
    status: span.error != null ? 'error' : span.endedAt != null ? 'ok' : 'unset',
    error: span.error != null ? errorText(span.error) : null,
    input: toText(span.input),
    output: toText(span.output),
    attributes: { mastra },
    events: [{ name: RECORD_EVENT, record }],
  };
}

const NULLABLE_FIELDS = Object.keys(spanRecordSchema.shape).filter(
  k => !['traceId', 'spanId', 'name', 'spanType', 'isEvent', 'startedAt', 'createdAt'].includes(k),
);

/** Magpie span -> Mastra span record. */
function fromMagpie(s: StoredSpan): SpanRecord {
  const event = (s.events ?? []).find(e => (e as { name?: unknown })?.name === RECORD_EVENT) as
    | { record: Record<string, unknown> }
    | undefined;
  // A span this adapter did not write (for example one that came through magpie-server): map the columns.
  const r: Record<string, unknown> = event?.record ?? {
    traceId: s.traceId,
    spanId: s.spanId,
    parentSpanId: s.parentSpanId,
    name: s.name,
    spanType: s.kind,
    isEvent: false,
    userId: s.userId,
    sessionId: s.sessionId,
    serviceName: s.service,
    environment: s.environment,
    model: s.model,
    tags: s.tags.length ? s.tags : null,
    input: s.input || null,
    output: s.output || null,
    error: s.error != null ? { message: s.error } : null,
    attributes: s.attributes,
    createdAt: s.startedAt,
  };
  const out: Record<string, unknown> = { ...r };
  for (const k of NULLABLE_FIELDS) if (out[k] === undefined) out[k] = null;
  out.startedAt = new Date(s.startedAt);
  out.endedAt = s.endedAt == null ? null : new Date(s.endedAt);
  out.createdAt = new Date((r.createdAt as number | null) ?? s.startedAt);
  out.updatedAt = r.updatedAt == null ? null : new Date(r.updatedAt as number);
  out.isEvent = r.isEvent === true;
  // Mastra rule: model and provider fall back to the attributes of rows written before the columns existed.
  out.model ??= getStringAttribute(out.attributes, 'model');
  out.provider ??= getStringAttribute(out.attributes, 'provider');
  return out as SpanRecord;
}

/** Mastra list filters (`tracesFilterSchema`, `branchesFilterSchema`) -> Magpie filter + conditions Magpie cannot check. */
function listFilter(filters: Record<string, unknown> | undefined, root: boolean) {
  const f: Filter = { attributes: [] };
  if (root) f.rootOnly = true;
  const attrs = f.attributes!;
  const residual: Residual[] = [];
  const attr = (path: string, value: string | number | boolean) => attrs.push([`mastra.${path}`, value]);
  const setNative = (field: keyof Filter, value: string) => {
    (f as unknown as Record<string, unknown>)[field] = value;
  };

  for (const [key, value] of Object.entries(filters ?? {})) {
    if (value === undefined) continue;
    if (key === 'startedAt') {
      const r = value as { start?: Date; end?: Date; startExclusive?: boolean; endExclusive?: boolean };
      if (r.start) f.from = r.start.getTime() + (r.startExclusive ? 1 : 0);
      if (r.end) f.to = r.end.getTime() + (r.endExclusive ? 0 : 1);
    } else if (key === 'endedAt') {
      const r = value as { start?: Date; end?: Date; startExclusive?: boolean; endExclusive?: boolean };
      attr('ended', true);
      residual.push(s => {
        const t = s.endedAt!.getTime();
        if (r.start && (r.startExclusive ? t <= r.start.getTime() : t < r.start.getTime())) return false;
        if (r.end && (r.endExclusive ? t >= r.end.getTime() : t > r.end.getTime())) return false;
        return true;
      });
    } else if (key === 'status') {
      if (value === TraceStatus.ERROR) f.hasError = true;
      else {
        f.hasError = false;
        attr('ended', value === TraceStatus.SUCCESS);
      }
    } else if (key === 'hasChildError') {
      // Handled as a trace condition by the caller.
    } else if (key === 'tags') {
      for (const tag of (value as string[] | null) ?? []) attr('tags', tag);
    } else if (key === 'metadata' || key === 'scope') {
      const obj = value as Record<string, unknown> | null;
      if (obj === null) continue; // Mastra: a null metadata / scope filter is no condition.
      const entries = Object.entries(obj).filter(([, v]) => v !== undefined);
      // Mastra: a metadata filter never matches a span without metadata, even an empty filter.
      if (!entries.length) residual.push(s => (s as Record<string, unknown>)[key] != null);
      for (const [k, v] of entries) {
        const c = canonical(v);
        if (c.length > MAX_INDEXED_JSON) throw unsupported(`${key} filter values longer than ${MAX_INDEXED_JSON} characters as JSON`);
        attr(`${key}.${pathKey(k)}`, c);
      }
    } else if (value === null) {
      // "Field is not set": Magpie has no filter for a missing value.
      residual.push(s => (s as Record<string, unknown>)[key] == null);
    } else if (typeof value !== 'string') {
      throw unsupported(`the list filter ${key}`);
    } else if (NATIVE[key]) {
      setNative(NATIVE[key], value);
    } else if ((ATTR_FIELDS as readonly string[]).includes(key)) {
      attr(key, value);
    } else {
      // A filter from a newer Mastra: refuse it rather than return a wider result.
      throw unsupported(`the list filter ${key}`);
    }
  }
  const check: Residual | undefined = residual.length ? s => residual.every(r => r(s)) : undefined;
  return { filter: f, residual: check, hasChildError: filters?.hasChildError as boolean | undefined };
}

/** endedAt order with Mastra's rule: running spans first when descending, last when ascending. */
function byEndedAt(desc: boolean) {
  return (a: SpanRecord, b: SpanRecord) => {
    const x = a.endedAt?.getTime() ?? null;
    const y = b.endedAt?.getTime() ?? null;
    if (x === y) return 0;
    if (x === null) return desc ? -1 : 1;
    if (y === null) return desc ? 1 : -1;
    return desc ? y - x : x - y;
  };
}

/** UTF-8 byte order; null last. */
const bytes = (a: string, b: string) => Buffer.compare(Buffer.from(a), Buffer.from(b));
const nullLast = (a: string | null | undefined, b: string | null | undefined) =>
  a == null ? (b == null ? 0 : 1) : b == null ? -1 : bytes(a, b);
type Identity = { organizationId?: string | null; resourceId?: string | null; traceId: string; spanId: string };
const byIdentity = (a: Identity, b: Identity) =>
  nullLast(a.organizationId, b.organizationId) ||
  nullLast(a.resourceId, b.resourceId) ||
  bytes(a.traceId, b.traceId) ||
  bytes(a.spanId, b.spanId);

export class ObservabilityStorageMagpie extends ObservabilityStorage {
  readonly #path: string;
  readonly #options: MagpieOptions | undefined;
  #opening: Promise<Store> | undefined;
  /** Writes since the last commit. Reads commit first, so a read sees every write that returned. */
  #dirty = false;
  #committing: Promise<unknown> = Promise.resolve();
  /** Writes run one at a time: an update reads a span, merges, and writes it back. */
  #queue: Promise<unknown> = Promise.resolve();

  constructor(config: MagpieObservabilityConfig) {
    super();
    this.#path = config.path;
    this.#options = config.options;
  }

  override get persistenceLocation(): 'local' {
    return 'local';
  }

  override get observabilityStrategy() {
    return {
      preferred: 'batch-with-updates' as const,
      supported: ['batch-with-updates' as const, 'realtime' as const, 'insert-only' as const],
    };
  }

  /** No optional feature is declared: `querySpans` covers only a subset (README.md). */
  override getFeatures(): readonly ObservabilityStorageFeature[] {
    return [];
  }

  override async init(): Promise<void> {
    await this.#db();
  }

  /** Commits, and frees the folder for another writer. */
  async close(): Promise<void> {
    if (!this.#opening) return;
    const store = await this.#opening;
    this.#opening = undefined;
    await store.close();
  }

  #db(): Promise<Store> {
    this.#opening ??= Store.open(this.#path, this.#options);
    return this.#opening;
  }

  #locked<T>(fn: () => Promise<T>): Promise<T> {
    const run = this.#queue.then(fn, fn);
    this.#queue = run.catch(() => {});
    return run;
  }

  /** The store, with every returned write committed. */
  async #read(): Promise<Store> {
    const store = await this.#db();
    if (this.#dirty) {
      this.#dirty = false;
      this.#committing = store.commit().catch(e => {
        this.#dirty = true;
        throw e;
      });
    }
    await this.#committing;
    return store;
  }

  async #put(spans: SpanRecord[]): Promise<void> {
    if (!spans.length) return;
    const store = await this.#db();
    await store.upsert(spans.map(toMagpie));
    this.#dirty = true;
  }

  async #trace(traceId: string): Promise<SpanRecord[]> {
    return (await (await this.#read()).getTrace(traceId)).map(fromMagpie);
  }

  /** Full records for refs, in ref order. One getTrace per trace. */
  async #hydrate(refs: Ref[]): Promise<SpanRecord[]> {
    const traces = new Map<string, Promise<SpanRecord[]>>();
    for (const r of refs) if (!traces.has(r.traceId)) traces.set(r.traceId, this.#trace(r.traceId));
    const out: SpanRecord[] = [];
    for (const r of refs) {
      const span = (await traces.get(r.traceId)!).find(s => s.spanId === r.spanId);
      if (span) out.push(span);
    }
    return out;
  }

  override async dangerouslyClearAll(): Promise<void> {
    await this.#locked(async () => {
      for (;;) {
        const store = await this.#read();
        const { traces } = await store.findTraces({ limit: 1000 });
        if (!traces.length) return;
        for (const t of traces) await store.deleteTrace(t.traceId);
        this.#dirty = true;
      }
    });
  }

  // ---- writes ------------------------------------------------------------------------------------------------

  override async createSpan(args: CreateSpanArgs): Promise<void> {
    await this.batchCreateSpans({ records: [args.span] });
  }

  /** `upsert`: a span sent again (at start and at end) replaces itself. */
  override async batchCreateSpans(args: BatchCreateSpansArgs): Promise<void> {
    for (const r of args.records) {
      if (!r.traceId || !r.spanId) {
        throw new MastraError({
          id: 'OBSERVABILITY_SPAN_ID_REQUIRED',
          domain: ErrorDomain.MASTRA_OBSERVABILITY,
          category: ErrorCategory.USER,
          text: 'traceId and spanId are required for creating a span',
        });
      }
    }
    const now = new Date();
    await this.#locked(() => this.#put(args.records.map(r => ({ ...r, createdAt: now, updatedAt: now }))));
  }

  /** Read, merge, write back. `onlyUnended`: skip spans that are missing or ended instead of failing. */
  async #update(records: BatchUpdateSpansArgs['records'], onlyUnended: boolean) {
    return this.#locked(async () => {
      const current = new Map<string, SpanRecord>();
      const loaded = new Set<string>();
      const updated: Ref[] = [];
      for (const { traceId, spanId, updates } of records) {
        if (!loaded.has(traceId)) {
          loaded.add(traceId);
          for (const s of await this.#trace(traceId)) current.set(`${traceId}\u0000${s.spanId}`, s);
        }
        const key = `${traceId}\u0000${spanId}`;
        const span = current.get(key);
        if (!span || (onlyUnended && span.endedAt != null)) {
          if (onlyUnended) continue;
          throw new MastraError({
            id: 'OBSERVABILITY_UPDATE_SPAN_NOT_FOUND',
            domain: ErrorDomain.MASTRA_OBSERVABILITY,
            category: ErrorCategory.USER,
            text: 'Span not found for update',
            details: { traceId, spanId },
          });
        }
        current.set(key, { ...span, ...updates, traceId, spanId, updatedAt: new Date() } as SpanRecord);
        if (!updated.some(u => u.traceId === traceId && u.spanId === spanId)) updated.push({ traceId, spanId });
      }
      await this.#put(updated.map(u => current.get(`${u.traceId}\u0000${u.spanId}`)!));
      return updated;
    });
  }

  override async updateSpan(args: UpdateSpanArgs): Promise<void> {
    await this.#update([args], false);
  }

  override async batchUpdateSpans(args: BatchUpdateSpansArgs): Promise<void> {
    await this.#update(args.records, false);
  }

  override async batchUpdateUnendedSpans(args: BatchUpdateSpansArgs): Promise<BatchUpdateUnendedSpansResponse> {
    return { updated: await this.#update(args.records, true) };
  }

  override async batchDeleteTraces(args: BatchDeleteTracesArgs): Promise<void> {
    this.assertUnscopedBatchDeleteTraces(args);
    await this.#locked(async () => {
      const store = await this.#db();
      for (const traceId of args.traceIds) await store.deleteTrace(traceId);
      this.#dirty = true;
    });
  }

  // ---- reads -------------------------------------------------------------------------------------------------

  override async getTrace(args: GetTraceArgs): Promise<GetTraceResponse | null> {
    const spans = await this.#trace(args.traceId);
    return spans.length ? { traceId: args.traceId, spans } : null;
  }

  override async getStructure(args: GetTraceArgs): Promise<GetStructureResponse | null> {
    const spans = await this.#trace(args.traceId);
    if (!spans.length) return null;
    return {
      traceId: args.traceId,
      spans: spans.map(s => ({
        traceId: s.traceId,
        spanId: s.spanId,
        parentSpanId: s.parentSpanId,
        name: s.name,
        spanType: s.spanType,
        isEvent: s.isEvent,
        startedAt: s.startedAt,
        endedAt: s.endedAt,
        error: s.error,
        entityType: s.entityType,
        entityId: s.entityId,
        entityName: s.entityName,
        createdAt: s.createdAt,
        updatedAt: s.updatedAt,
      })),
    };
  }

  override async getSpan(args: GetSpanArgs): Promise<GetSpanResponse | null> {
    const span = (await this.#trace(args.traceId)).find(s => s.spanId === args.spanId);
    return span ? { span } : null;
  }

  override async getSpans(args: GetSpansArgs): Promise<GetSpansResponse> {
    const wanted = new Set(args.spanIds);
    return { traceId: args.traceId, spans: (await this.#trace(args.traceId)).filter(s => wanted.has(s.spanId)) };
  }

  override async getRootSpan(args: GetRootSpanArgs): Promise<GetRootSpanResponse | null> {
    const span = (await this.#trace(args.traceId)).find(s => s.parentSpanId == null);
    return span ? { span } : null;
  }

  /**
   * One page of matching spans. Fast path: Magpie counts, sorts by start and cuts the page. Slow path (a condition
   * Magpie cannot check, or endedAt order): every match is read and checked here.
   * ponytail: slow path reads all matches; add an endedAt sort and "is null" filters to magpie-core when it matters.
   */
  async #page(
    filters: Record<string, unknown> | undefined,
    root: boolean,
    pagination: { page: number; perPage: number },
    orderBy: { field: 'startedAt' | 'endedAt'; direction: 'ASC' | 'DESC' },
    extra: (f: Filter) => void = () => {},
  ) {
    const { filter, residual, hasChildError } = listFilter(filters, root);
    extra(filter);
    const store = await this.#read();
    const sort = orderBy.direction === 'ASC' ? ('oldest' as const) : ('newest' as const);
    const { page, perPage } = pagination;
    const slow = residual !== undefined || orderBy.field === 'endedAt';

    // hasChildError is a condition on the whole trace: findTraces with the root as one required span.
    const refs = async (limit: number | 'all'): Promise<{ total: number; refs: Ref[] }> => {
      if (hasChildError === undefined) {
        const total = await store.count(filter);
        const n = limit === 'all' ? total : Math.min(limit, total);
        const found: SpanRef[] = n ? await store.search({ filter, sort, limit: n }) : [];
        return { total, refs: found };
      }
      const query = { filter: { hasError: hasChildError }, anySpan: [filter], sort };
      const total = (await store.findTraces({ ...query, limit: 0 })).count;
      const n = limit === 'all' ? total : Math.min(limit, total);
      const found = n ? (await store.findTraces({ ...query, limit: n })).traces : [];
      return { total, refs: found.map(t => ({ traceId: t.traceId, spanId: t.rootSpanId })) };
    };

    if (!slow) {
      const { total, refs: found } = await refs((page + 1) * perPage);
      return { total, rows: await this.#hydrate(found.slice(page * perPage)) };
    }
    let rows = await this.#hydrate((await refs('all')).refs);
    if (residual) rows = rows.filter(residual);
    if (orderBy.field === 'endedAt') rows.sort(byEndedAt(orderBy.direction === 'DESC'));
    return { total: rows.length, rows: rows.slice(page * perPage, (page + 1) * perPage) };
  }

  override async listTraces(args: ListTracesArgs): Promise<ListTracesResponse> {
    const { mode, filters, pagination, orderBy } = listTracesArgsSchema.parse(args);
    if (mode === 'delta') throw unsupported('observability delta polling');
    const { total, rows } = await this.#page(filters, true, pagination, orderBy);
    const { page, perPage } = pagination;
    return { pagination: { total, page, perPage, hasMore: (page + 1) * perPage < total }, spans: rows.map(toTraceSpan) };
  }

  override async listBranches(args: ListBranchesArgs): Promise<ListBranchesResponse> {
    const { mode, filters, pagination, orderBy } = listBranchesArgsSchema.parse(args);
    if (mode === 'delta') throw unsupported('observability delta polling');
    const { page, perPage } = pagination;
    if (filters?.spanType && !BRANCH_SPAN_TYPE_SET.has(filters.spanType)) {
      return { pagination: { total: 0, page, perPage, hasMore: false }, branches: [] };
    }
    const { total, rows } = await this.#page(filters, false, pagination, orderBy, f => {
      f.attributes!.push(['mastra.branch', true]);
    });
    return { pagination: { total, page, perPage, hasMore: (page + 1) * perPage < total }, branches: rows.map(toTraceSpan) };
  }

  /**
   * Completed spans that started in the time range, newest or oldest first, `limit` per page. Supports `and`, `eq` on
   * string fields, `status`, `error` exists / notExists, and `hasAllTokens` on input and output (Magpie full-text
   * search). Anything else is refused with an error. Not declared in `getFeatures()` (README.md says why).
   */
  override async querySpans(plan: TrustedSpanQueryPlan): Promise<SpanQueryResponse> {
    if (plan.orderBy.field !== 'startedAt') throw unsupported(`span queries ordered by ${plan.orderBy.field}`);
    const filter: Filter = {
      from: Date.parse(plan.timeRange.from),
      to: Date.parse(plan.timeRange.to),
      attributes: [['mastra.ended', true]],
    };
    const words: string[] = [];
    const eq = (field: string, value: string) => {
      if (field === 'status') {
        if (value !== 'error' && value !== 'success') throw unsupported(`status ${value}`);
        return setOnce('hasError', value === 'error');
      }
      if (NATIVE[field]) return setOnce(NATIVE[field], value);
      const path = field === 'executionSource' ? 'source' : field;
      if (!(ATTR_FIELDS as readonly string[]).includes(path)) throw unsupported(`span query field ${field}`);
      filter.attributes!.push([`mastra.${path}`, value]);
    };
    const setOnce = (field: keyof Filter, value: string | boolean) => {
      const f = filter as unknown as Record<string, unknown>;
      if (f[field] !== undefined && f[field] !== value) throw unsupported(`two different values for ${field}`);
      f[field] = value;
    };
    const add = (p: TrustedTraceQueryScalarPredicate): void => {
      if (p.type === 'boolean' && p.operator === 'and') return p.args.forEach(add);
      if (p.type === 'tokens' && p.field !== 'error') return void words.push(p.value);
      if (p.type === 'comparison' && p.operator === 'eq' && typeof p.value === 'string') return eq(p.field, p.value);
      if (p.type === 'presence' && p.field === 'error') return setOnce('hasError', p.operator === 'exists');
      if (p.type === 'presence' && p.field === 'parentSpanId' && p.operator === 'notExists') return void (filter.rootOnly = true);
      throw unsupported(`the span query predicate ${JSON.stringify(p)}`);
    };
    if (plan.where) add(plan.where);
    if (words.length) filter.text = { words: words.join(' ') };
    if (plan.scope) {
      if (plan.scope.organizationId == null || plan.scope.resourceId === null) throw unsupported('a null tenant scope');
      filter.attributes!.push(['mastra.organizationId', plan.scope.organizationId]);
      if (plan.scope.resourceId !== undefined) filter.attributes!.push(['mastra.resourceId', plan.scope.resourceId]);
    }

    const desc = plan.orderBy.direction === 'desc';
    const cursor = plan.cursor;
    if (cursor) {
      const t = Date.parse(String(cursor.sortValue));
      if (desc) filter.to = Math.min(filter.to!, t + 1);
      else filter.from = Math.max(filter.from!, t);
    }
    // Mastra order: start time, then organizationId, resourceId, traceId, spanId (bytes, ascending).
    const order = (a: SpanRecord, b: SpanRecord) =>
      (desc ? b.startedAt.getTime() - a.startedAt.getTime() : a.startedAt.getTime() - b.startedAt.getTime()) ||
      byIdentity(a, b);
    const afterCursor = (s: SpanRecord) => {
      if (!cursor) return true;
      const t = Date.parse(String(cursor.sortValue));
      const dt = desc ? t - s.startedAt.getTime() : s.startedAt.getTime() - t;
      return dt > 0 || (dt === 0 && byIdentity(s, cursor) > 0);
    };

    // Magpie breaks time ties by span id, Mastra by the full identity: read until the tie group at the page edge is complete.
    const store = await this.#read();
    const want = plan.limit + 1;
    let rows: SpanRecord[] = [];
    for (let n = want; ; n *= 2) {
      let refs: SpanRef[];
      try {
        refs = await store.search({ filter, sort: desc ? 'newest' : 'oldest', limit: n });
      } catch (e) {
        // Mastra: a token literal with no tokens matches nothing.
        if (String((e as Error)?.message).includes('no searchable words')) return buildSpanQueryResponse(plan, [], []);
        throw e;
      }
      rows = (await this.#hydrate(refs)).filter(afterCursor).sort(order);
      const edge = rows[want - 1]?.startedAt.getTime();
      const last = refs.at(-1)?.startedAt;
      if (refs.length < n || (edge !== undefined && last !== undefined && (desc ? edge > last : edge < last))) break;
    }
    const page = rows.slice(0, want);
    const selected: SpanQuerySelectedRow[] = page.map(s => ({
      organizationId: s.organizationId ?? null,
      resourceId: s.resourceId ?? null,
      traceId: s.traceId,
      spanId: s.spanId,
      parentSpanId: s.parentSpanId ?? null,
      name: s.name,
      spanType: s.spanType,
      status: (s.error != null ? 'error' : 'success') as 'error' | 'success',
      startedAt: s.startedAt.toISOString(),
      endedAt: s.endedAt!.toISOString(),
      durationMs: s.endedAt!.getTime() - s.startedAt.getTime(),
      entityType: s.entityType ?? null,
      entityId: s.entityId ?? null,
      entityName: s.entityName ?? null,
      entityVersionId: s.entityVersionId ?? null,
      parentEntityType: s.parentEntityType ?? null,
      parentEntityId: s.parentEntityId ?? null,
      parentEntityName: s.parentEntityName ?? null,
      parentEntityVersionId: s.parentEntityVersionId ?? null,
      rootEntityType: s.rootEntityType ?? null,
      rootEntityId: s.rootEntityId ?? null,
      rootEntityName: s.rootEntityName ?? null,
      rootEntityVersionId: s.rootEntityVersionId ?? null,
      threadId: s.threadId ?? null,
      runId: s.runId ?? null,
      sessionId: s.sessionId ?? null,
      userId: s.userId ?? null,
      requestId: s.requestId ?? null,
      serviceName: s.serviceName ?? null,
      experimentId: s.experimentId ?? null,
      environment: s.environment ?? null,
      executionSource: s.source ?? null,
      model: s.model ?? null,
      provider: s.provider ?? null,
      timeToFirstChunkMs: s.timeToFirstChunkMs ?? null,
      timeToFirstTokenMs: s.timeToFirstTokenMs ?? null,
      outcome: s.outcome ?? null,
      stopReason: s.stopReason ?? null,
      stopReasonContext: s.stopReasonContext ?? null,
    }));
    const payloads: SpanQueryPayload[] = page.map(s => ({
      organizationId: s.organizationId ?? null,
      resourceId: s.resourceId ?? null,
      traceId: s.traceId,
      spanId: s.spanId,
      inputPreview: buildStoredPreview(s.inputPreview, s.input),
      outputPreview: buildStoredPreview(s.outputPreview, s.output),
      errorPreview: buildStoredPreview(s.errorPreview, s.error),
    }));
    return buildSpanQueryResponse(plan, selected, payloads);
  }
}

/** A Mastra storage with only the observability domain, on one Magpie store folder. */
export class MagpieStore extends MastraCompositeStore {
  stores: StorageDomains;
  readonly observability: ObservabilityStorageMagpie;

  constructor(config: MagpieObservabilityConfig & { id?: string }) {
    super({ id: config.id ?? 'magpie', name: 'MagpieStore' });
    this.observability = new ObservabilityStorageMagpie(config);
    this.stores = { observability: this.observability };
  }

  /** Commits and frees the folder. Mastra calls it on shutdown. */
  async close(): Promise<void> {
    await this.observability.close();
  }
}
