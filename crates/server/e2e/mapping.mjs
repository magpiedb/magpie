// A span of the benchmark data (bench/gen.mjs, bench/SPEC.md) as an OpenTelemetry span with GenAI attributes, and
// the span that magpie-server's GenAI mapping (crates/server/src/genai.rs) makes of it. Used by replay.mjs (send)
// and check.mjs (compare what the server holds with the data). docs/FINDINGS.md, the section of the EC2 run.
import { createHash } from 'node:crypto';
import { SpanKind, SpanStatusCode } from '@opentelemetry/api';

// The 14 fields of bench/SPEC.md (bench/fair.mjs FIELDS). The server calls `spanType` `kind`.
export const FIELDS = ['traceId', 'userId', 'spanId', 'parentSpanId', 'name', 'spanType', 'model', 'startedAt', 'endedAt',
  'inputTokens', 'outputTokens', 'error', 'input', 'output'];

const OPERATION = { agent_run: 'invoke_agent', model_generation: 'chat', tool_call: 'execute_tool' };
const KIND = { agent_run: SpanKind.INTERNAL, model_generation: SpanKind.CLIENT, tool_call: SpanKind.INTERNAL };

/** The attributes an instrumented app would set: GenAI semantic conventions, `user.id`, the texts as the SDKs send them. */
export function attributesOf(s) {
  const op = OPERATION[s.spanType];
  if (!op) throw new Error(`a span type this replay does not know: ${s.spanType}`);
  const a = { 'gen_ai.operation.name': op };
  if (s.userId != null) a['user.id'] = s.userId;
  if (s.model != null) a['gen_ai.request.model'] = s.model;
  if (s.spanType === 'model_generation') {
    a['gen_ai.usage.input_tokens'] = s.inputTokens;
    a['gen_ai.usage.output_tokens'] = s.outputTokens;
    a['gen_ai.prompt'] = s.input; // OpenLLMetry: the prompt and the answer as text
    a['gen_ai.completion'] = s.output;
  } else if (s.spanType === 'tool_call') {
    a['gen_ai.tool.name'] = s.name.replace(/^tool: /, '');
    a['gen_ai.tool.call.arguments'] = s.input; // the arguments as the JSON text the model wrote
    a['gen_ai.tool.call.result'] = s.output;
  } else {
    a['input.value'] = s.input; // OpenInference
    a['output.value'] = s.output;
  }
  return a;
}

const hr = (ms) => [Math.floor(ms / 1000), (ms % 1000) * 1e6];

/** One data span as the SDK's ReadableSpan (what a span processor hands to an exporter). */
export function readableSpan(s, resource, instrumentationScope) {
  if (s.endedAt == null) throw new Error('a span with no end: the replay does not model it');
  const ctx = { traceId: s.traceId, spanId: s.spanId, traceFlags: 1 };
  return {
    name: s.name,
    kind: KIND[s.spanType],
    spanContext: () => ctx,
    parentSpanContext: s.parentSpanId ? { traceId: s.traceId, spanId: s.parentSpanId, traceFlags: 1, isRemote: false } : undefined,
    startTime: hr(s.startedAt),
    endTime: hr(s.endedAt),
    duration: hr(s.endedAt - s.startedAt),
    ended: true,
    status: s.error ? { code: SpanStatusCode.ERROR, message: s.error } : { code: SpanStatusCode.UNSET },
    attributes: attributesOf(s),
    links: [],
    events: [],
    droppedAttributesCount: 0,
    droppedEventsCount: 0,
    droppedLinksCount: 0,
    resource,
    instrumentationScope,
  };
}

/** What the mapping makes of a text attribute (genai.rs `to_text`), for the shapes of the benchmark data only: a
 * plain text loses its trailing white space; a JSON object `{"query": "..."}` (the tool arguments) becomes
 * `query: ...`. Any other JSON text throws: this check does not model it. */
export function mappedText(t) {
  if (t == null) return '';
  const s = t.trimStart();
  if (s.startsWith('{') || s.startsWith('[')) {
    let v;
    try {
      v = JSON.parse(t);
    } catch {
      v = undefined;
    }
    if (v !== null && typeof v === 'object') {
      const keys = Object.keys(v);
      if (!Array.isArray(v) && keys.length === 1 && keys[0] === 'query' && typeof v.query === 'string' && !/^\s*[[{]/.test(v.query)) {
        return `query: ${v.query}`.trimEnd();
      }
      throw new Error('a JSON text of a shape this check does not model');
    }
  }
  return t.trimEnd();
}

/** The span the server should hold for a data span: the 14 fields, as the mapping makes them. */
export function expectedSpan(s) {
  const model = s.spanType === 'model_generation';
  return {
    traceId: s.traceId,
    userId: s.userId ?? null,
    spanId: s.spanId,
    parentSpanId: s.parentSpanId ?? null,
    name: s.name,
    spanType: s.spanType,
    model: s.model ?? null,
    startedAt: s.startedAt,
    endedAt: s.endedAt,
    inputTokens: model ? s.inputTokens : 0, // tokens are read from model calls only (genai.rs)
    outputTokens: model ? s.outputTokens : 0,
    error: s.error ? s.error : null,
    input: mappedText(s.input),
    output: mappedText(s.output),
  };
}

/** A span of the server's answer (`kind`, not `spanType`) in the same 14 fields. */
export function servedSpan(x) {
  return {
    traceId: x.traceId,
    userId: x.userId ?? null,
    spanId: x.spanId,
    parentSpanId: x.parentSpanId ?? null,
    name: x.name,
    spanType: x.kind,
    model: x.model ?? null,
    startedAt: x.startedAt,
    endedAt: x.endedAt ?? null,
    inputTokens: x.inputTokens ?? 0,
    outputTokens: x.outputTokens ?? 0,
    error: x.error ?? null,
    input: x.input ?? '',
    output: x.output ?? '',
  };
}

/** A digest of the 14 fields: equal digests, equal values (strings byte for byte, numbers exactly). */
export const digest = (span) => createHash('sha256').update(JSON.stringify(FIELDS.map((f) => span[f]))).digest('hex').slice(0, 32);

/** The data span changed by the mapping? (counted, so a reader sees how much of the data the check models) */
export function changedByMapping(s, e) {
  return { input: e.input !== s.input, output: e.output !== s.output, tokens: e.inputTokens !== s.inputTokens || e.outputTokens !== s.outputTokens };
}
