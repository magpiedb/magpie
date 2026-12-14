import { DataSourceJsonData } from '@grafana/data';
import { DataQuery } from '@grafana/schema';

export type QueryType = 'search' | 'traces' | 'trace' | 'metrics' | 'stats' | 'values';
export type EditorMode = 'builder' | 'code';
export type TextMode = 'words' | 'phrase' | 'contains' | 'prefix';
export type MetricName =
  | 'count'
  | 'cost'
  | 'inputTokens'
  | 'outputTokens'
  | 'totalTokens'
  | 'errors'
  | 'errorRate'
  | 'duration'
  | 'timeToFirstToken'
  | 'costPercentile'
  | 'totalTokensPercentile';
export type SplitBy = 'none' | 'model' | 'kind' | 'name' | 'userId' | 'sessionId' | 'tag' | 'traceId' | 'attribute';
export type ValuesField = 'model' | 'kind' | 'name' | 'userId' | 'sessionId' | 'tag' | 'traceId';

export interface AttributeCondition {
  key: string;
  value: string;
}

/**
 * One query of the Magpie data source. The backend reads it (pkg/plugin/query.go, Query): keep the two in step.
 * A filter field holds one value, or a list after a multi-value template variable.
 */
export interface MagpieQuery extends DataQuery {
  queryType?: QueryType;
  editorMode?: EditorMode;
  /** Code mode: the JSON body of the route, as the Magpie API takes it. The time range is added on each run. */
  rawBody?: string;

  /** The search words of the Magpie viewer (`refund model:gpt-4o is:error`); magpie-server in 0.2.0 or newer. */
  q?: string;
  service?: string | string[];
  model?: string | string[];
  environment?: string | string[];
  kind?: string | string[];
  name?: string | string[];
  userId?: string | string[];
  sessionId?: string | string[];
  tag?: string | string[];
  errorsOnly?: boolean;
  text?: string;
  textMode?: TextMode;
  attributes?: AttributeCondition[];
  rootOnly?: boolean;
  /** The spans that have a parent (the steps of a run), not the root spans. */
  stepsOnly?: boolean;

  limit?: number;
  sort?: 'newest' | 'oldest' | 'slowest' | 'cost';
  minDurationMs?: number;
  minCostUsd?: number;

  traceId?: string;

  metric?: MetricName;
  percentile?: number;
  approx?: boolean;
  splitBy?: SplitBy;
  splitAttribute?: string;
  splitLimit?: number;
  /** A metric as time series (default), or as a table of the whole range: one row per value of the split. */
  format?: 'timeseries' | 'table';

  /** Stats: also the cost of the same range moved back by this duration (1d: the day before), and the change. */
  compareTo?: string;

  field?: ValuesField;
  attribute?: string;
}

export const DEFAULT_QUERY: Partial<MagpieQuery> = {
  queryType: 'search',
  editorMode: 'builder',
};

/** The query with a default (`getDefaultQuery` of the place) for each field it does not have. */
export function withDefaults(query: MagpieQuery, defaults: Partial<MagpieQuery>): MagpieQuery {
  const out: MagpieQuery = { ...query };
  for (const [k, v] of Object.entries(defaults)) {
    const key = k as keyof MagpieQuery;
    if (out[key] === undefined) {
      (out as unknown as Record<string, unknown>)[key] = v;
    }
  }
  return out;
}

/** The filter fields that take one value or a list. */
export const LIST_FIELDS = ['service', 'model', 'environment', 'kind', 'name', 'userId', 'sessionId', 'tag'] as const;
export type ListField = (typeof LIST_FIELDS)[number];

/** Settings of a data source (jsonData). tlsAuthWithCACert and timeout are Grafana's standard names. */
export interface MagpieOptions extends DataSourceJsonData {
  /** Sent as x-magpie-tenant: only for a server with --auth trusted-header (or the key's own tenant). */
  tenant?: string;
  tlsAuthWithCACert?: boolean;
  timeout?: number;
}

/** Secrets: Grafana keeps them encrypted and gives them only to the plugin's backend. */
export interface MagpieSecureOptions {
  apiKey?: string;
  tlsCACert?: string;
}

/** The answer of the resource GET values. */
export interface ValuesResponse {
  values: Array<{ value: string; count: number }>;
}

/** The answer of the resource POST body. */
export interface BodyResponse {
  route: string;
  body: Record<string, unknown>;
}
