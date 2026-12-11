import {
  CoreApp,
  CustomVariableSupport,
  DataQueryRequest,
  DataQueryResponse,
  DataSourceInstanceSettings,
  ScopedVars,
  TimeRange,
} from '@grafana/data';
import { DataSourceWithBackend, getTemplateSrv } from '@grafana/runtime';
import { Observable } from 'rxjs';

import { VariableQueryEditor } from './components/VariableQueryEditor';
import {
  BodyResponse,
  DEFAULT_QUERY,
  LIST_FIELDS,
  MagpieOptions,
  MagpieQuery,
  ValuesField,
  ValuesResponse,
  withDefaults,
} from './types';

/** The custom "All" value of a variable that means "any value": the filter is left out. */
export const ANY_VALUE = '*';

/** "a, b" -> ["a", "b"]; the empty parts are dropped. */
function commaList(s: string): string[] {
  return s
    .split(',')
    .map((p) => p.trim())
    .filter((p) => p !== '');
}

/**
 * A filter value after template variables: a multi-value variable gives a list (the backend makes an `or` of it).
 * `$model` with gpt-4o and gpt-5 selected is ["gpt-4o", "gpt-5"]; text around a variable keeps the plain form.
 * A variable whose value is `*` (its custom "All" value) gives no filter: "All" then also keeps the spans with no
 * value (a list of every value would leave them out). A variable of one value (a text box: Service, Environment of
 * the dashboards) is split on commas, as a typed field of the editor; an empty one gives no filter. The values of a
 * multi-value variable are not split.
 */
export function interpolateList(
  v: string | string[] | undefined,
  scopedVars: ScopedVars
): string | string[] | undefined {
  if (v === undefined || v === null) {
    return undefined;
  }
  const srv = getTemplateSrv();
  const out: string[] = [];
  for (const one of Array.isArray(v) ? v : [v]) {
    if (!srv.containsTemplate(one)) {
      out.push(one);
      continue;
    }
    const json = srv.replace(one, scopedVars, 'json');
    let vals: string[];
    try {
      const parsed: unknown = JSON.parse(json);
      vals = Array.isArray(parsed) ? parsed.map(String) : commaList(String(parsed));
    } catch {
      vals = commaList(srv.replace(one, scopedVars));
    }
    if (vals.includes(ANY_VALUE)) {
      return undefined;
    }
    out.push(...vals);
  }
  if (out.length === 0) {
    return undefined;
  }
  return out.length === 1 ? out[0] : out;
}

/**
 * The format of a variable in the JSON body of code mode: its value escaped for a JSON string, so a `"` or `\` in
 * it keeps the body valid. A list keeps Grafana's default form `{a,b}`; `${var:json}` (an explicit format wins)
 * gives a JSON value instead.
 */
export function jsonStringFormat(value: unknown): string {
  const one = (v: unknown) => JSON.stringify(String(v)).slice(1, -1);
  if (Array.isArray(value)) {
    return value.length === 1 ? one(value[0]) : `{${value.map(one).join(',')}}`;
  }
  return one(value);
}

export class DataSource extends DataSourceWithBackend<MagpieQuery, MagpieOptions> {
  constructor(instanceSettings: DataSourceInstanceSettings<MagpieOptions>) {
    super(instanceSettings);
    this.variables = new MagpieVariableSupport(this);
  }

  /**
   * A query with no type runs as the editor shows it: with the default of the place (a panel query that Grafana or a
   * hand-written dashboard keeps as {refId}). An alert rule runs on the backend, which does the same (parseQuery).
   */
  query(request: DataQueryRequest<MagpieQuery>): Observable<DataQueryResponse> {
    const defaults = this.getDefaultQuery(request.app as CoreApp);
    const targets = request.targets.map((t) => (t.queryType === undefined ? withDefaults(t, defaults) : t));
    return super.query({ ...request, targets });
  }

  getDefaultQuery(app: CoreApp): Partial<MagpieQuery> {
    switch (app) {
      case CoreApp.Explore:
        return DEFAULT_QUERY;
      case CoreApp.UnifiedAlerting:
      case CoreApp.CloudAlerting:
        return { queryType: 'metrics', editorMode: 'builder', metric: 'errors' };
      default:
        return { queryType: 'metrics', editorMode: 'builder', metric: 'count' };
    }
  }

  applyTemplateVariables(query: MagpieQuery, scopedVars: ScopedVars): MagpieQuery {
    const srv = getTemplateSrv();
    const text = (v?: string) => (v === undefined ? undefined : srv.replace(v, scopedVars));
    const out: MagpieQuery = {
      ...query,
      rawBody: query.rawBody === undefined ? undefined : srv.replace(query.rawBody, scopedVars, jsonStringFormat),
      q: text(query.q),
      text: text(query.text),
      traceId: text(query.traceId),
      splitAttribute: text(query.splitAttribute),
      compareTo: text(query.compareTo),
      attribute: text(query.attribute),
      attributes: query.attributes?.map((a) => ({
        key: srv.replace(a.key, scopedVars),
        value: srv.replace(a.value, scopedVars),
      })),
    };
    for (const f of LIST_FIELDS) {
      out[f] = interpolateList(query[f], scopedVars);
    }
    return out;
  }

  /** Grafana calls it when a query moves to Explore: the variables of the dashboard become their values. */
  interpolateVariablesInQueries(queries: MagpieQuery[], scopedVars: ScopedVars): MagpieQuery[] {
    return queries.map((q) => ({ ...this.applyTemplateVariables(q, scopedVars), datasource: this.getRef() }));
  }

  filterQuery(query: MagpieQuery): boolean {
    if (query.hide) {
      return false;
    }
    if (query.queryType === 'trace') {
      return !!query.traceId?.trim();
    }
    return true;
  }

  getQueryDisplayText(query: MagpieQuery): string {
    const type = query.queryType ?? 'search';
    if (type === 'trace') {
      return `trace ${query.traceId ?? ''}`;
    }
    if (query.editorMode === 'code') {
      return `${type}: ${query.rawBody ?? '{}'}`;
    }
    const parts: string[] = [type];
    if (query.q) {
      parts.push(query.q);
    }
    for (const f of LIST_FIELDS) {
      const v = query[f];
      if (v !== undefined && v !== '' && !(Array.isArray(v) && v.length === 0)) {
        parts.push(`${f}=${Array.isArray(v) ? v.join('|') : v}`);
      }
    }
    if (query.errorsOnly) {
      parts.push('errors only');
    }
    if (type === 'metrics') {
      parts.push(query.metric ?? 'count');
    }
    return parts.join(' ');
  }

  /** The values of a field or an attribute in the time range, most spans first (for the lists of the editor). */
  async fetchValues(what: { field?: ValuesField; attribute?: string }, range?: TimeRange): Promise<string[]> {
    const params: Record<string, string> = { limit: '200' };
    if (what.attribute) {
      params.attribute = what.attribute;
    } else if (what.field) {
      params.field = what.field;
    }
    if (range) {
      params.from = String(range.from.valueOf());
      params.to = String(range.to.valueOf());
    }
    const res: ValuesResponse = await this.getResource('values', params);
    return res.values.map((v) => v.value);
  }

  /** The body that a builder query sends, for code mode. */
  async codeBody(query: MagpieQuery): Promise<BodyResponse> {
    return this.postResource('body', { query });
  }
}

/** Query variables: the values of a field or an attribute (POST /v1/aggregate grouped by it). */
export class MagpieVariableSupport extends CustomVariableSupport<DataSource, MagpieQuery> {
  editor = VariableQueryEditor;

  constructor(private readonly datasource: DataSource) {
    super();
  }

  getDefaultQuery(): Partial<MagpieQuery> {
    return { queryType: 'values', field: 'model' };
  }

  query(request: DataQueryRequest<MagpieQuery>): Observable<DataQueryResponse> {
    const targets = request.targets.map((t) => ({ ...t, queryType: 'values' as const, refId: t.refId || 'variable' }));
    return this.datasource.query({ ...request, targets });
  }
}
