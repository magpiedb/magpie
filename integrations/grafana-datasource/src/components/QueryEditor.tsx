import React, { ChangeEvent, KeyboardEvent, useEffect, useId, useState } from 'react';
import { CoreApp, QueryEditorProps, SelectableValue } from '@grafana/data';
import {
  Alert,
  Button,
  CodeEditor,
  Combobox,
  InlineField,
  InlineFieldRow,
  InlineSwitch,
  Input,
  RadioButtonGroup,
  Stack,
  Text,
} from '@grafana/ui';

import type { DataSource } from '../datasource';
import { EditorMode, MagpieOptions, MagpieQuery, MetricName, QueryType, SplitBy, withDefaults } from '../types';
import { FilterFields } from './FilterFields';

type Props = QueryEditorProps<DataSource, MagpieQuery, MagpieOptions>;

const LABEL = 14;

export const QUERY_TYPES: Array<SelectableValue<QueryType>> = [
  { label: 'Search', value: 'search', description: 'Spans that match, newest first: a table, or logs in Explore' },
  { label: 'Traces', value: 'traces', description: 'One row per trace: cost, tokens, duration, errors' },
  { label: 'Trace', value: 'trace', description: 'One trace as a waterfall' },
  { label: 'Metrics', value: 'metrics', description: 'A number over time: for time series panels and alert rules' },
  { label: 'Stats', value: 'stats', description: 'Totals of the traces in the range: for stat panels' },
];

const MODES: Array<SelectableValue<EditorMode>> = [
  { label: 'Builder', value: 'builder' },
  { label: 'Code', value: 'code', description: 'The JSON body of the Magpie API' },
];

export const METRICS: Array<{ label: string; value: MetricName; description: string; percentile?: boolean }> = [
  { label: 'Spans', value: 'count', description: 'The number of spans that match' },
  { label: 'Cost (USD)', value: 'cost', description: 'The sum of the cost of the spans' },
  { label: 'Input tokens', value: 'inputTokens', description: 'The sum of the input tokens' },
  { label: 'Output tokens', value: 'outputTokens', description: 'The sum of the output tokens' },
  { label: 'Tokens', value: 'totalTokens', description: 'The sum of all tokens' },
  { label: 'Failed spans', value: 'errors', description: 'The number of spans with an error' },
  { label: 'Error rate', value: 'errorRate', description: 'Failed spans / spans (0 to 1)' },
  { label: 'Duration', value: 'duration', description: 'A percentile of the span duration (ms)', percentile: true },
  {
    label: 'Time to first token',
    value: 'timeToFirstToken',
    description: 'A percentile of the time to the first token (ms)',
    percentile: true,
  },
  {
    label: 'Cost of a span',
    value: 'costPercentile',
    description: 'A percentile of the cost of one span',
    percentile: true,
  },
  {
    label: 'Tokens of a span',
    value: 'totalTokensPercentile',
    description: 'A percentile of the tokens of one span',
    percentile: true,
  },
];

const SPLITS: Array<{ label: string; value: SplitBy; description?: string }> = [
  { label: 'No split', value: 'none' },
  { label: 'Model', value: 'model' },
  { label: 'Kind', value: 'kind' },
  { label: 'Name', value: 'name' },
  { label: 'User', value: 'userId' },
  { label: 'Session', value: 'sessionId' },
  { label: 'Tag', value: 'tag' },
  { label: 'Trace', value: 'traceId' },
  { label: 'Attribute', value: 'attribute', description: 'An attribute of the span, for example user.plan' },
];

const SORTS: Array<SelectableValue<'newest' | 'oldest' | 'slowest' | 'cost'>> = [
  { label: 'Newest', value: 'newest' },
  { label: 'Oldest', value: 'oldest' },
  { label: 'Slowest', value: 'slowest', description: 'Traces above the p95 duration of the range, slowest first' },
  { label: 'Most expensive', value: 'cost', description: 'The traces of the range with the highest cost first' },
];

const FORMATS: Array<SelectableValue<'timeseries' | 'table'>> = [
  { label: 'Time series', value: 'timeseries' },
  { label: 'Table', value: 'table', description: 'The whole range: one row per value of the split' },
];

const STATS_SPLITS: Array<SelectableValue<'none' | 'name'>> = [
  { label: 'No split', value: 'none' },
  {
    label: 'Name (agent)',
    value: 'name',
    description: 'One row per name of the root span (the agent of a run): traces, tokens, cost, share of the cost',
  },
];

/** In an alert rule the backend answers a metric with one point per series (runMetrics, alert). */
const ALERT_HELP =
  'In an alert rule each series is one value: the metric over the whole time range of the rule (for example the failed spans of the last 10 minutes). Reduce Last, Max and Sum give that value.';
const ALERT_CODE_HELP =
  'In an alert rule a code body runs as it is written: with time buckets, Reduce Last reads only the newest bucket.';

const CODE_HELP: Record<QueryType, string> = {
  search: 'The body of POST /v1/search. The plugin adds the time range to "filter".',
  traces: 'The body of POST /v1/traces/find. The plugin adds the time range to "filter".',
  trace: '',
  metrics:
    'The body of POST /v1/aggregate. The plugin adds the time range to "filter", and groupBy {"time":{"bucketMs": <interval>}} when you leave groupBy out.',
  stats: 'The body of POST /v1/traces/stats. The plugin adds the time range to "query.filter".',
  values: 'The body of POST /v1/aggregate.',
};

function num(s: string): number | undefined {
  if (s.trim() === '') {
    return undefined;
  }
  const v = Number(s);
  return Number.isFinite(v) ? v : undefined;
}

/** A query as sorted JSON without the fields that Grafana sets on its own: to compare two queries. */
function canonical(q: MagpieQuery | undefined): string {
  const sorted = (v: unknown): unknown => {
    if (Array.isArray(v)) {
      return v.map(sorted);
    }
    if (v && typeof v === 'object') {
      return Object.fromEntries(
        Object.entries(v)
          .filter(([k, x]) => x !== undefined && k !== 'key' && k !== 'datasource')
          .sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0))
          .map(([k, x]) => [k, sorted(x)])
      );
    }
    return v;
  };
  return q ? JSON.stringify(sorted(q)) : '';
}

export function QueryEditor(props: Props) {
  const { datasource, query, onChange, onRunQuery, range, app, data } = props;
  // A query with no type (the first query of a new panel, which Grafana makes as {refId}) takes the default of the
  // place: a metric in a panel and an alert rule, a search in Explore. The editor shows it so, and it runs so
  // (DataSource.query; parseQuery on the backend for an alert), also when Grafana keeps only the {refId}.
  const shown =
    query.queryType === undefined ? withDefaults(query, datasource.getDefaultQuery(app ?? CoreApp.Unknown)) : query;
  const type: QueryType = shown.queryType ?? 'search';
  useEffect(() => {
    if (query.queryType === undefined) {
      onChange(shown);
    }
    // Only when the editor opens on a query with no type.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [query.queryType]);
  const mode: EditorMode = shown.editorMode ?? 'builder';
  // An id on each Combobox: Grafana 12.3 names a Combobox only by the InlineField label linked to its id (it reads no
  // aria-label there).
  const uid = useId().replace(/[^\w-]/g, '');
  // A box runs the query on blur only when the query is not the one of the last run (data.request). Trace ID and
  // Search words (boxRun) also run it on Enter.
  // A click on a span or a log line after Enter moves the focus out of the box: a second run would draw the result
  // again and close what was open.
  const runIfChanged = () => {
    const ran = data?.request?.targets?.find((t) => t.refId === query.refId) as MagpieQuery | undefined;
    if (!ran || canonical(ran) !== canonical(query)) {
      onRunQuery();
    }
  };
  const boxRun = {
    onKeyDown: (e: KeyboardEvent<HTMLInputElement>) => {
      if (e.key === 'Enter') {
        onRunQuery();
      }
    },
    onBlur: runIfChanged,
  };
  const [codeError, setCodeError] = useState<string>();

  const set = (patch: Partial<MagpieQuery>, run = false) => {
    onChange({ ...query, ...patch });
    if (run) {
      onRunQuery();
    }
  };

  /** Code mode starts with the body that the builder sends, so the user edits a working query. */
  const fromBuilder = async (patch: Partial<MagpieQuery> = {}) => {
    setCodeError(undefined);
    try {
      const res = await datasource.codeBody({ ...query, ...patch, editorMode: 'builder' });
      onChange({ ...query, ...patch, editorMode: 'code', rawBody: JSON.stringify(res.body, null, 2) });
    } catch (e: unknown) {
      const msg = (e as { data?: { error?: string }; message?: string })?.data?.error ?? (e as Error)?.message;
      setCodeError(msg ?? String(e));
      // A new query type starts from an empty body: the old one is of another route.
      onChange({
        ...query,
        ...patch,
        editorMode: 'code',
        rawBody: 'rawBody' in patch ? '{}' : (query.rawBody ?? '{}'),
      });
    }
  };

  const setMode = (m: EditorMode) => {
    if (m === 'code' && !query.rawBody) {
      void fromBuilder();
      return;
    }
    set({ editorMode: m }, true);
  };

  const setType = (t: QueryType) => {
    const patch: Partial<MagpieQuery> = { queryType: t };
    if (t === 'trace') {
      patch.editorMode = 'builder';
    } else if (mode === 'code') {
      // A body of one route does not fit another: start from the builder again.
      void fromBuilder({ ...patch, rawBody: undefined });
      return;
    }
    set(patch, t !== 'trace' || !!query.traceId);
  };

  const metric = METRICS.find((m) => m.value === (shown.metric ?? 'count')) ?? METRICS[0];
  const showQ = type !== 'trace' && type !== 'stats' && mode === 'builder';

  return (
    <Stack direction="column" gap={1}>
      <InlineFieldRow>
        <InlineField label="Query type" labelWidth={LABEL}>
          <RadioButtonGroup<QueryType> options={QUERY_TYPES} value={type} onChange={setType} />
        </InlineField>
        {type !== 'trace' && (
          <InlineField label="Editor" transparent>
            <RadioButtonGroup<EditorMode> size="sm" options={MODES} value={mode} onChange={setMode} />
          </InlineField>
        )}
      </InlineFieldRow>

      {type === 'trace' && (
        <InlineFieldRow>
          <InlineField label="Trace ID" labelWidth={LABEL} grow>
            <Input
              aria-label="Trace ID"
              value={query.traceId ?? ''}
              placeholder="4bf92f3577b34da6a3ce929d0e0e4736"
              onChange={(e: ChangeEvent<HTMLInputElement>) => set({ traceId: e.currentTarget.value.trim() })}
              {...boxRun}
            />
          </InlineField>
        </InlineFieldRow>
      )}

      {showQ && (
        <InlineFieldRow>
          <InlineField
            label="Search"
            labelWidth={LABEL}
            grow
            tooltip="The search words of the Magpie viewer, for example: refund model:gpt-4o is:error. magpie-server reads them in 0.2.0 or newer; with 0.1.0 use the filters."
          >
            <Input
              aria-label="Search words"
              value={query.q ?? ''}
              placeholder="refund model:gpt-4o is:error"
              onChange={(e: ChangeEvent<HTMLInputElement>) => set({ q: e.currentTarget.value || undefined })}
              {...boxRun}
            />
          </InlineField>
        </InlineFieldRow>
      )}

      {type !== 'trace' && mode === 'builder' && (
        <FilterFields
          datasource={datasource}
          query={query}
          range={range}
          traceLevel={type === 'traces' || type === 'stats'}
          onChange={onChange}
          onRunQuery={onRunQuery}
          onBlur={runIfChanged}
        />
      )}

      {type !== 'trace' && mode === 'code' && (
        <Stack direction="column" gap={1}>
          <Text color="secondary" variant="bodySmall">
            {CODE_HELP[type]}
          </Text>
          {codeError && (
            <Alert severity="warning" title="The builder query cannot be shown as JSON">
              {codeError}
            </Alert>
          )}
          <CodeEditor
            language="json"
            height={200}
            value={query.rawBody ?? '{}'}
            showLineNumbers
            showMiniMap={false}
            onBlur={(v: string) => set({ rawBody: v }, true)}
            onSave={(v: string) => set({ rawBody: v }, true)}
          />
          <div>
            <Button variant="secondary" size="sm" icon="sync" onClick={() => void fromBuilder()}>
              Body from the builder
            </Button>
          </div>
        </Stack>
      )}

      {type === 'search' && mode === 'builder' && (
        <InlineFieldRow>
          <InlineField label="Limit" labelWidth={LABEL} tooltip="Spans to show (default 100, at most 1000)">
            <Input
              aria-label="Limit"
              type="number"
              width={12}
              value={query.limit ?? ''}
              placeholder="100"
              onChange={(e: ChangeEvent<HTMLInputElement>) => set({ limit: num(e.currentTarget.value) })}
              onBlur={runIfChanged}
            />
          </InlineField>
        </InlineFieldRow>
      )}

      {type === 'traces' && mode === 'builder' && (
        <InlineFieldRow>
          <InlineField label="Sort" labelWidth={LABEL}>
            <RadioButtonGroup
              size="sm"
              options={SORTS}
              value={query.sort ?? 'newest'}
              onChange={(v) => set({ sort: v === 'newest' ? undefined : v }, true)}
            />
          </InlineField>
          <InlineField label="Limit" tooltip="Traces to show (default 50, at most 1000)">
            <Input
              aria-label="Limit"
              type="number"
              width={10}
              value={query.limit ?? ''}
              placeholder="50"
              onChange={(e: ChangeEvent<HTMLInputElement>) => set({ limit: num(e.currentTarget.value) })}
              onBlur={runIfChanged}
            />
          </InlineField>
          <InlineField label="Min duration (ms)">
            <Input
              aria-label="Min duration"
              type="number"
              width={12}
              value={query.minDurationMs ?? ''}
              onChange={(e: ChangeEvent<HTMLInputElement>) => set({ minDurationMs: num(e.currentTarget.value) })}
              onBlur={runIfChanged}
            />
          </InlineField>
          <InlineField label="Min cost (USD)">
            <Input
              aria-label="Min cost"
              type="number"
              width={12}
              step="0.0001"
              value={query.minCostUsd ?? ''}
              onChange={(e: ChangeEvent<HTMLInputElement>) => set({ minCostUsd: num(e.currentTarget.value) })}
              onBlur={runIfChanged}
            />
          </InlineField>
        </InlineFieldRow>
      )}

      {type === 'stats' && mode === 'builder' && (
        <InlineFieldRow>
          <InlineField label="Split by" labelWidth={LABEL}>
            <RadioButtonGroup
              size="sm"
              options={STATS_SPLITS}
              value={query.splitBy === 'name' ? 'name' : 'none'}
              onChange={(v) => set({ splitBy: v === 'name' ? 'name' : undefined }, true)}
            />
          </InlineField>
          {query.splitBy === 'name' ? (
            <InlineField label="Top" tooltip="Names to keep, the most runs first (default 10, at most 100)">
              <Input
                aria-label="Split limit"
                type="number"
                width={8}
                value={query.splitLimit ?? ''}
                placeholder="10"
                onChange={(e: ChangeEvent<HTMLInputElement>) => set({ splitLimit: num(e.currentTarget.value) })}
                onBlur={runIfChanged}
              />
            </InlineField>
          ) : (
            <InlineField
              label="Compare with"
              tooltip="Also the cost of the same range moved back by this duration, and the change: 1d is the day before"
            >
              <Input
                aria-label="Compare with"
                width={10}
                value={query.compareTo ?? ''}
                placeholder="1d"
                onChange={(e: ChangeEvent<HTMLInputElement>) =>
                  set({ compareTo: e.currentTarget.value.trim() || undefined })
                }
                onBlur={runIfChanged}
              />
            </InlineField>
          )}
        </InlineFieldRow>
      )}

      {type === 'metrics' && (app === CoreApp.UnifiedAlerting || app === CoreApp.CloudAlerting) && (
        <Text color="secondary" variant="bodySmall">
          {mode === 'builder' ? ALERT_HELP : ALERT_CODE_HELP}
        </Text>
      )}

      {type === 'metrics' && mode === 'builder' && (
        <InlineFieldRow>
          <InlineField label="Metric" labelWidth={LABEL}>
            <Combobox<MetricName>
              id={`${uid}metric`}
              aria-label="Metric"
              width={26}
              options={METRICS}
              value={metric.value}
              onChange={(o) => set({ metric: o.value }, true)}
            />
          </InlineField>
          {metric.percentile && (
            <>
              <InlineField label="Percentile" tooltip="0 to 100 (default 95)">
                <Input
                  aria-label="Percentile"
                  type="number"
                  width={8}
                  min={0}
                  max={100}
                  value={query.percentile ?? ''}
                  placeholder="95"
                  onChange={(e: ChangeEvent<HTMLInputElement>) => set({ percentile: num(e.currentTarget.value) })}
                  onBlur={runIfChanged}
                />
              </InlineField>
              <InlineField label="Approximate" tooltip="A t-digest: faster on many spans, a small error">
                <InlineSwitch
                  aria-label="Approximate"
                  value={!!query.approx}
                  onChange={(e: ChangeEvent<HTMLInputElement>) =>
                    set({ approx: e.currentTarget.checked || undefined }, true)
                  }
                />
              </InlineField>
            </>
          )}
          <InlineField label="Format" tooltip="Time series per bucket, or a table of the whole range">
            <RadioButtonGroup
              size="sm"
              options={FORMATS}
              value={query.format ?? 'timeseries'}
              onChange={(v) => set({ format: v === 'timeseries' ? undefined : v }, true)}
            />
          </InlineField>
          <InlineField label="Split by" tooltip="One series per value, the largest first">
            <Combobox<SplitBy>
              id={`${uid}split`}
              aria-label="Split by"
              width={18}
              options={SPLITS}
              value={query.splitBy ?? 'none'}
              onChange={(o) => set({ splitBy: o.value === 'none' ? undefined : o.value }, o.value !== 'attribute')}
            />
          </InlineField>
          {query.splitBy === 'attribute' && (
            <InlineField label="Attribute">
              <Input
                aria-label="Split attribute"
                width={20}
                value={query.splitAttribute ?? ''}
                placeholder="user.plan"
                onChange={(e: ChangeEvent<HTMLInputElement>) =>
                  set({ splitAttribute: e.currentTarget.value.trim() || undefined })
                }
                onBlur={runIfChanged}
              />
            </InlineField>
          )}
          {query.splitBy && query.splitBy !== 'none' && (
            <InlineField label="Top" tooltip="Series to keep (default 10, at most 100)">
              <Input
                aria-label="Split limit"
                type="number"
                width={8}
                value={query.splitLimit ?? ''}
                placeholder="10"
                onChange={(e: ChangeEvent<HTMLInputElement>) => set({ splitLimit: num(e.currentTarget.value) })}
                onBlur={runIfChanged}
              />
            </InlineField>
          )}
        </InlineFieldRow>
      )}
    </Stack>
  );
}
