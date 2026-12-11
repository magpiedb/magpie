import { CoreApp, DataQueryRequest, DataSourceInstanceSettings, ScopedVars } from '@grafana/data';
import { DataSourceWithBackend } from '@grafana/runtime';
import { of } from 'rxjs';

import { DataSource, interpolateList } from './datasource';
import { MagpieOptions, MagpieQuery } from './types';

// A small template service: $model is a multi-value variable (two values), $svc one value.
// $all is a variable on "All" with the custom all value * (Grafana gives a custom all value as it is, not as JSON).
const VARS: Record<string, string[]> = {
  model: ['gpt-4o', 'gpt-5'],
  svc: ['checkout-api'],
  quote: ['say "hi" \\ now'],
  shift: ['1d'],
  // A text box variable (the Service and Environment of the dashboards) with two values typed, and one left empty.
  typed: ['checkout-api, search-api'],
  empty: [''],
};

function replace(target: string, _scoped?: ScopedVars, format?: string | ((v: string | string[]) => string)): string {
  return target.replace(/\$(\w+)/g, (all, name: string) => {
    if (name === 'all') {
      return '*';
    }
    const v = VARS[name];
    if (!v) {
      return all;
    }
    if (typeof format === 'function') {
      return format(v.length === 1 ? v[0] : v);
    }
    if (format === 'json') {
      return JSON.stringify(v.length === 1 ? v[0] : v);
    }
    return v.length === 1 ? v[0] : `{${v.join(',')}}`;
  });
}

jest.mock('@grafana/runtime', () => ({
  ...jest.requireActual('@grafana/runtime'),
  getTemplateSrv: () => ({
    replace,
    containsTemplate: (s?: string) => !!s && /\$\w+/.test(s),
    getVariables: () => [],
  }),
}));

function ds() {
  return new DataSource({
    id: 1,
    uid: 'magpie',
    type: 'magpiedb-magpie-datasource',
    name: 'Magpie',
    jsonData: {},
    meta: { id: 'magpiedb-magpie-datasource' },
    access: 'proxy',
    readOnly: false,
  } as unknown as DataSourceInstanceSettings<MagpieOptions>);
}

describe('interpolateList', () => {
  it('a multi-value variable gives a list', () => {
    expect(interpolateList('$model', {})).toEqual(['gpt-4o', 'gpt-5']);
  });
  it('a one-value variable gives the value', () => {
    expect(interpolateList('$svc', {})).toBe('checkout-api');
  });
  it('a list keeps its plain values and opens its variables', () => {
    expect(interpolateList(['a', '$model'], {})).toEqual(['a', 'gpt-4o', 'gpt-5']);
  });
  it('the custom All value * gives no filter (so spans with no value stay in)', () => {
    expect(interpolateList('$all', {})).toBeUndefined();
    expect(interpolateList(['a', '$all'], {})).toBeUndefined();
  });
  it('a text box variable with commas gives a list, as a typed field of the editor; an empty one no filter', () => {
    expect(interpolateList('$typed', {})).toEqual(['checkout-api', 'search-api']);
    expect(interpolateList('$empty', {})).toBeUndefined();
  });
  it('a value of a multi-value variable is not split on its commas', () => {
    VARS.comma = ['a,b', 'c'];
    try {
      expect(interpolateList('$comma', {})).toEqual(['a,b', 'c']);
    } finally {
      delete VARS.comma;
    }
  });
  it('no value stays no value', () => {
    expect(interpolateList(undefined, {})).toBeUndefined();
  });
});

describe('DataSource', () => {
  it('applies the variables to the filters, the text fields and the attributes', () => {
    const q = ds().applyTemplateVariables(
      {
        refId: 'A',
        model: '$model',
        service: '$svc',
        q: 'refund $svc',
        attributes: [{ key: 'service', value: '$svc' }],
        compareTo: '$shift',
      },
      {}
    );
    expect(q.compareTo).toBe('1d');
    expect(q.model).toEqual(['gpt-4o', 'gpt-5']);
    expect(q.service).toBe('checkout-api');
    expect(q.q).toBe('refund checkout-api');
    expect(q.attributes).toEqual([{ key: 'service', value: 'checkout-api' }]);
  });

  it('code mode: a variable goes into the JSON body escaped (a " or \\ in its value keeps the body valid)', () => {
    const q = ds().applyTemplateVariables(
      {
        refId: 'A',
        editorMode: 'code',
        rawBody: '{"filter":{"text":{"words":"$quote"},"service":"$svc","model":"$model"}}',
      },
      {}
    );
    const body = JSON.parse(q.rawBody ?? '');
    expect(body.filter.text.words).toBe('say "hi" \\ now');
    expect(body.filter.service).toBe('checkout-api');
    // A multi-value variable keeps Grafana's default form; ${model:json} gives a JSON list.
    expect(body.filter.model).toBe('{gpt-4o,gpt-5}');
  });

  it('a trace query without an id and a hidden query are not sent', () => {
    const d = ds();
    expect(d.filterQuery({ refId: 'A', queryType: 'trace' })).toBe(false);
    expect(d.filterQuery({ refId: 'A', queryType: 'trace', traceId: ' ' })).toBe(false);
    expect(d.filterQuery({ refId: 'A', queryType: 'trace', traceId: 'abc' })).toBe(true);
    expect(d.filterQuery({ refId: 'A', hide: true })).toBe(false);
    expect(d.filterQuery({ refId: 'A' })).toBe(true);
  });

  it('the default query fits the place: search in Explore, a metric in a panel and in an alert', () => {
    const d = ds();
    expect(d.getDefaultQuery(CoreApp.Explore).queryType).toBe('search');
    expect(d.getDefaultQuery(CoreApp.Dashboard)).toMatchObject({ queryType: 'metrics', metric: 'count' });
    expect(d.getDefaultQuery(CoreApp.UnifiedAlerting)).toMatchObject({ queryType: 'metrics', metric: 'errors' });
  });

  it('a query with no type runs as the editor shows it: the default of the place, the fields it has stay', () => {
    const seen: Array<DataQueryRequest<MagpieQuery>> = [];
    const spy = jest.spyOn(DataSourceWithBackend.prototype, 'query').mockImplementation((r) => {
      seen.push(r as DataQueryRequest<MagpieQuery>);
      return of({ data: [] });
    });
    const d = ds();
    const req = (app: string, targets: MagpieQuery[]) =>
      ({ app, targets, scopedVars: {} }) as unknown as DataQueryRequest<MagpieQuery>;
    d.query(
      req(CoreApp.Dashboard, [{ refId: 'A' }, { refId: 'B', metric: 'cost' }, { refId: 'C', queryType: 'stats' }])
    );
    d.query(req(CoreApp.Explore, [{ refId: 'A' }]));
    spy.mockRestore();
    expect(seen[0].targets).toEqual([
      { refId: 'A', queryType: 'metrics', editorMode: 'builder', metric: 'count' },
      { refId: 'B', queryType: 'metrics', editorMode: 'builder', metric: 'cost' },
      { refId: 'C', queryType: 'stats' },
    ]);
    expect(seen[1].targets[0]).toMatchObject({ refId: 'A', queryType: 'search' });
  });

  it('shows a query as a short line (query history)', () => {
    const d = ds();
    expect(
      d.getQueryDisplayText({ refId: 'A', queryType: 'metrics', model: ['a', 'b'], errorsOnly: true, metric: 'cost' })
    ).toBe('metrics model=a|b errors only cost');
    expect(d.getQueryDisplayText({ refId: 'A', queryType: 'trace', traceId: 't1' })).toBe('trace t1');
  });

  it('a query that moves to Explore takes the values of the variables', () => {
    const d = ds();
    const [q] = d.interpolateVariablesInQueries([{ refId: 'A', model: '$model' }], {});
    expect(q.model).toEqual(['gpt-4o', 'gpt-5']);
    expect(q.datasource).toEqual({ type: 'magpiedb-magpie-datasource', uid: 'magpie' });
  });

  it('template variables are values queries', () => {
    const v = ds().variables as unknown as { getDefaultQuery: () => object };
    expect(v.getDefaultQuery()).toEqual({ queryType: 'values', field: 'model' });
  });
});
