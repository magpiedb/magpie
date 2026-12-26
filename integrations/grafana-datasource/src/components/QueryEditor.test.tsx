import React, { useRef, useState } from 'react';
import { CoreApp, PanelData } from '@grafana/data';
import { render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';

import { giveElementsASize, linkedLabel } from '../testUtils';

import { QueryEditor } from './QueryEditor';
import type { DataSource } from '../datasource';
import { MagpieQuery } from '../types';

// Monaco does not run in jsdom: a plain text area stands for the code editor.
jest.mock('@grafana/ui', () => ({
  ...jest.requireActual('@grafana/ui'),
  CodeEditor: ({ value, onBlur }: { value: string; onBlur: (v: string) => void }) => (
    <textarea aria-label="JSON body" defaultValue={value} onBlur={(e) => onBlur(e.currentTarget.value)} />
  ),
}));

jest.mock('@grafana/runtime', () => ({
  ...jest.requireActual('@grafana/runtime'),
  getTemplateSrv: () => ({ getVariables: () => [{ name: 'model' }] }),
}));

beforeAll(giveElementsASize);

/** The editor inside a panel that keeps the query, as Grafana does. */
function setup(query: Partial<MagpieQuery>, ds: Partial<DataSource> = {}, app: CoreApp = CoreApp.Explore) {
  const datasource = {
    getDefaultQuery: (a: CoreApp) =>
      a === CoreApp.Explore
        ? { queryType: 'search', editorMode: 'builder' }
        : { queryType: 'metrics', editorMode: 'builder', metric: 'count' },
    fetchValues: jest.fn().mockResolvedValue(['model-alpha', 'model-beta']),
    codeBody: jest
      .fn()
      .mockResolvedValue({ route: 'POST /v1/search', body: { filter: { model: 'model-alpha' }, limit: 100 } }),
    ...ds,
  } as unknown as DataSource;
  const onChange = jest.fn();
  const onRunQuery = jest.fn();
  function Panel() {
    const [q, setQ] = useState<MagpieQuery>({ refId: 'A', ...query });
    // The query of the last run, as Grafana gives it (data.request): the panel ran its query when it opened.
    const latest = useRef(q);
    const [ran, setRan] = useState<MagpieQuery>(q);
    return (
      <QueryEditor
        datasource={datasource}
        query={q}
        data={{ request: { targets: [ran] } } as unknown as PanelData}
        onChange={(next) => {
          onChange(next);
          latest.current = next;
          setQ(next);
        }}
        onRunQuery={() => {
          onRunQuery();
          setRan(latest.current);
        }}
        app={app}
      />
    );
  }
  const utils = render(<Panel />);
  return { ...utils, datasource, onChange, onRunQuery };
}

/** The last query given to onChange. */
const last = (fn: jest.Mock): MagpieQuery => fn.mock.calls[fn.mock.calls.length - 1][0];

describe('QueryEditor', () => {
  it('a new query is a search with the filters, and the type changes on one click', async () => {
    const { onChange, onRunQuery } = setup({});
    expect(screen.getByRole('radio', { name: 'Search' })).toBeChecked();
    expect(screen.getByLabelText('Search words')).toBeInTheDocument();
    expect(screen.getByLabelText('Service')).toBeInTheDocument();
    await userEvent.click(screen.getByRole('radio', { name: 'Traces' }));
    expect(last(onChange).queryType).toBe('traces');
    expect(onRunQuery).toHaveBeenCalled();
  });

  it('the first query of a new panel (only a refId) takes the default of the panel: a metric', async () => {
    const { onChange } = setup({}, {}, CoreApp.PanelEditor);
    await waitFor(() => expect(onChange).toHaveBeenCalled());
    expect(last(onChange)).toMatchObject({ refId: 'A', queryType: 'metrics', metric: 'count' });
    expect(screen.getByRole('radio', { name: 'Metrics' })).toBeChecked();
  });

  it('a trace id runs on Enter', async () => {
    const { onRunQuery } = setup({ queryType: 'trace' });
    await userEvent.type(screen.getByLabelText('Trace ID'), 'abc{Enter}');
    expect(onRunQuery).toHaveBeenCalledTimes(1);
  });

  it('in an alert rule, a metric says that it is one value for the whole range of the rule', () => {
    const alert = setup({ queryType: 'metrics', metric: 'errors' }, {}, CoreApp.UnifiedAlerting);
    expect(screen.getByText(/one value: the metric over the whole time range of the rule/)).toBeInTheDocument();
    alert.unmount();
    setup({ queryType: 'metrics', metric: 'errors' }, {}, CoreApp.Dashboard);
    expect(screen.queryByText(/one value: the metric over the whole time range of the rule/)).not.toBeInTheDocument();
  });

  it('every combobox is named by a label linked to its id (Grafana 12.3 reads no aria-label on a Combobox)', () => {
    setup({ queryType: 'metrics' }, {}, CoreApp.Dashboard);
    for (const name of ['Metric', 'Split by', 'Model', 'Kind']) {
      expect(linkedLabel(screen.getByRole('combobox', { name }))).toContain(name);
    }
  });

  it('a blur runs the trace id or the search words only when they changed since the last run', async () => {
    // A click on a span after Enter moves the focus out of the box: a second run would draw the trace again and
    // close the span that was opened.
    const trace = setup({ queryType: 'trace' });
    const id = screen.getByLabelText('Trace ID');
    await userEvent.type(id, 'abc{Enter}');
    await userEvent.tab();
    expect(trace.onRunQuery).toHaveBeenCalledTimes(1);
    await userEvent.type(id, 'd');
    await userEvent.tab();
    expect(trace.onRunQuery).toHaveBeenCalledTimes(2);
    trace.unmount();

    const search = setup({ queryType: 'search' });
    const words = screen.getByLabelText('Search words');
    await userEvent.click(words);
    await userEvent.tab();
    expect(search.onRunQuery).not.toHaveBeenCalled();
    await userEvent.type(words, 'refund{Enter}');
    await userEvent.tab();
    expect(search.onRunQuery).toHaveBeenCalledTimes(1);
  });

  // Every other box of the editor: a click in and out of it runs nothing, a change runs the query once.
  it.each<[string, string, Partial<MagpieQuery>, Partial<MagpieQuery>]>([
    ['search', 'Limit', { queryType: 'search' }, { limit: 7 }],
    ['traces', 'Limit', { queryType: 'traces' }, { limit: 7 }],
    ['traces', 'Min duration', { queryType: 'traces' }, { minDurationMs: 7 }],
    ['traces', 'Min cost', { queryType: 'traces' }, { minCostUsd: 7 }],
    ['stats', 'Compare with', { queryType: 'stats' }, { compareTo: '7' }],
    ['stats', 'Split limit', { queryType: 'stats', splitBy: 'name' }, { splitLimit: 7 }],
    ['metrics', 'Percentile', { queryType: 'metrics', metric: 'duration' }, { percentile: 7 }],
    ['metrics', 'Split attribute', { queryType: 'metrics', splitBy: 'attribute' }, { splitAttribute: '7' }],
    ['metrics', 'Split limit', { queryType: 'metrics', splitBy: 'model' }, { splitLimit: 7 }],
  ])('%s, %s: a blur runs the query only when the box changed', async (_type, label, query, changed) => {
    const { onChange, onRunQuery } = setup(query);
    await userEvent.click(screen.getByLabelText(label));
    await userEvent.tab();
    expect(onRunQuery).toHaveBeenCalledTimes(0);
    await userEvent.type(screen.getByLabelText(label), '7');
    await userEvent.tab();
    expect(last(onChange)).toMatchObject(changed);
    expect(onRunQuery).toHaveBeenCalledTimes(1);
    // The changed query ran: a second click in and out runs nothing.
    await userEvent.click(screen.getByLabelText(label));
    await userEvent.tab();
    expect(onRunQuery).toHaveBeenCalledTimes(1);
  });

  it('search words run on Enter', async () => {
    const { onChange, onRunQuery } = setup({ queryType: 'search' });
    await userEvent.type(screen.getByLabelText('Search words'), 'r{Enter}');
    expect(last(onChange).q).toBe('r');
    expect(onRunQuery).toHaveBeenCalled();
  });

  it('a trace query has only the trace id, and runs only with an id', async () => {
    const { onChange, onRunQuery } = setup({ queryType: 'trace' });
    expect(screen.getByLabelText('Trace ID')).toBeInTheDocument();
    expect(screen.queryByLabelText('Service')).not.toBeInTheDocument();
    expect(screen.queryByRole('radio', { name: 'Code' })).not.toBeInTheDocument();
    await userEvent.type(screen.getByLabelText('Trace ID'), 'a');
    expect(last(onChange).traceId).toBe('a');
    expect(onRunQuery).not.toHaveBeenCalled();
  });

  it('stats take no search words (magpie-server refuses q there)', () => {
    setup({ queryType: 'stats' });
    expect(screen.queryByLabelText('Search words')).not.toBeInTheDocument();
    expect(screen.getByLabelText('Model')).toBeInTheDocument();
  });

  it('traces: root spans only is not offered (a trace filter has no such field)', async () => {
    setup({ queryType: 'traces' });
    await userEvent.click(screen.getByRole('button', { name: /More filters/ }));
    expect(screen.queryByLabelText('Root spans only')).not.toBeInTheDocument();
    expect(screen.getByLabelText('Min duration')).toBeInTheDocument();
  });

  it('spans: root spans only is offered under more filters', async () => {
    const { onChange, onRunQuery } = setup({ queryType: 'search' });
    expect(screen.queryByLabelText('Root spans only')).not.toBeInTheDocument();
    await userEvent.click(screen.getByRole('button', { name: /More filters/ }));
    await userEvent.click(screen.getByLabelText('Root spans only'));
    expect(last(onChange).rootOnly).toBe(true);
    expect(onRunQuery).toHaveBeenCalled();
  });

  it('errors only sets the flag and runs', async () => {
    const { onChange, onRunQuery } = setup({ queryType: 'search' });
    await userEvent.click(screen.getByLabelText('Errors only'));
    expect(last(onChange).errorsOnly).toBe(true);
    expect(onRunQuery).toHaveBeenCalled();
  });

  it('a text filter with commas gives a list (an or)', async () => {
    const { onChange } = setup({ queryType: 'search' });
    await userEvent.type(screen.getByLabelText('Service'), 'a,b');
    expect(last(onChange).service).toEqual(['a', 'b']);
  });

  it('a provisioned list in a value-list field is shown with commas', () => {
    setup({ queryType: 'search', model: ['m1', 'm2'] });
    expect(screen.getByLabelText('Model')).toHaveValue('m1, m2');
  });

  it('the model list offers the values of the server and the variables', async () => {
    const { datasource, onChange, onRunQuery } = setup({ queryType: 'search' });
    await userEvent.click(screen.getByLabelText('Model'));
    expect(await screen.findByRole('option', { name: 'model-beta' })).toBeInTheDocument();
    expect(screen.getByRole('option', { name: '$model' })).toBeInTheDocument();
    expect(datasource.fetchValues).toHaveBeenCalledWith({ field: 'model' }, undefined);
    await userEvent.click(screen.getByRole('option', { name: 'model-beta' }));
    expect(last(onChange).model).toBe('model-beta');
    expect(onRunQuery).toHaveBeenCalled();
  });

  it('attributes: add a row, fill it, remove it', async () => {
    const { onChange, onRunQuery } = setup({ queryType: 'search' });
    await userEvent.click(screen.getByRole('button', { name: /More filters/ }));
    await userEvent.click(screen.getByRole('button', { name: 'Attribute' }));
    expect(last(onChange).attributes).toEqual([{ key: '', value: '' }]);
    await userEvent.type(screen.getByLabelText('Attribute 1 key'), 'user.plan');
    await userEvent.type(screen.getByLabelText('Attribute 1 value'), 'pro');
    expect(last(onChange).attributes).toEqual([{ key: 'user.plan', value: 'pro' }]);
    await userEvent.click(screen.getByRole('button', { name: 'Remove this attribute' }));
    expect(last(onChange).attributes).toBeUndefined();
    expect(onRunQuery).toHaveBeenCalled();
  });

  it('metrics: the percentile field shows only for a percentile metric', async () => {
    const { onChange } = setup({ queryType: 'metrics', metric: 'cost' });
    expect(screen.getByLabelText('Metric')).toHaveValue('Cost (USD)');
    expect(screen.queryByLabelText('Percentile')).not.toBeInTheDocument();
    await userEvent.click(screen.getByLabelText('Metric'));
    await userEvent.click(await screen.findByRole('option', { name: /^Duration/ }));
    expect(last(onChange).metric).toBe('duration');
    expect(screen.getByLabelText('Percentile')).toBeInTheDocument();
  });

  it('spans: steps only (no root span) is offered, and it turns root spans only off', async () => {
    // A set switch opens the more filters by itself.
    const { onChange, onRunQuery } = setup({ queryType: 'metrics', rootOnly: true });
    await userEvent.click(screen.getByLabelText('Steps only'));
    expect(last(onChange).stepsOnly).toBe(true);
    expect(last(onChange).rootOnly).toBeUndefined();
    expect(onRunQuery).toHaveBeenCalled();
    await userEvent.click(screen.getByLabelText('Root spans only'));
    expect(last(onChange).rootOnly).toBe(true);
    expect(last(onChange).stepsOnly).toBeUndefined();
  });

  it('traces: sort by cost, the most expensive first', async () => {
    const { onChange, onRunQuery } = setup({ queryType: 'traces' });
    await userEvent.click(screen.getByRole('radio', { name: 'Most expensive' }));
    expect(last(onChange).sort).toBe('cost');
    expect(onRunQuery).toHaveBeenCalled();
  });

  it('metrics: the format table gives one row per value of the split over the whole range', async () => {
    const { onChange, onRunQuery } = setup({ queryType: 'metrics', metric: 'errors', splitBy: 'name' });
    expect(screen.getByRole('radio', { name: 'Time series' })).toBeChecked();
    await userEvent.click(screen.getByRole('radio', { name: 'Table' }));
    expect(last(onChange).format).toBe('table');
    expect(onRunQuery).toHaveBeenCalled();
    await userEvent.click(screen.getByRole('radio', { name: 'Time series' }));
    expect(last(onChange).format).toBeUndefined();
  });

  it('stats: split by name (one row per agent), or compare with an earlier range', async () => {
    const { onChange, onRunQuery } = setup({ queryType: 'stats' });
    await userEvent.type(screen.getByLabelText('Compare with'), '1d');
    expect(last(onChange).compareTo).toBe('1d');
    await userEvent.click(screen.getByRole('radio', { name: 'Name (agent)' }));
    expect(last(onChange).splitBy).toBe('name');
    expect(onRunQuery).toHaveBeenCalled();
    expect(screen.getByLabelText('Split limit')).toBeInTheDocument();
    expect(screen.queryByLabelText('Compare with')).not.toBeInTheDocument();
  });

  it('metrics: split by attribute asks for the attribute and the top count', () => {
    setup({ queryType: 'metrics', splitBy: 'attribute' });
    expect(screen.getByLabelText('Split attribute')).toBeInTheDocument();
    expect(screen.getByLabelText('Split limit')).toBeInTheDocument();
  });

  it('code mode starts from the body of the builder', async () => {
    const { datasource, onChange } = setup({ queryType: 'search', model: 'model-alpha' });
    await userEvent.click(screen.getByRole('radio', { name: 'Code' }));
    await waitFor(() => expect(onChange).toHaveBeenCalled());
    expect(datasource.codeBody).toHaveBeenCalledWith(
      expect.objectContaining({ model: 'model-alpha', editorMode: 'builder' })
    );
    const q = last(onChange);
    expect(q.editorMode).toBe('code');
    expect(JSON.parse(q.rawBody!)).toEqual({ filter: { model: 'model-alpha' }, limit: 100 });
  });

  it('code mode: the edited body is kept and run', async () => {
    const { onChange, onRunQuery } = setup({ queryType: 'search', editorMode: 'code', rawBody: '{}' });
    expect(screen.queryByLabelText('Service')).not.toBeInTheDocument();
    const code = screen.getByLabelText('JSON body');
    await userEvent.clear(code);
    await userEvent.type(code, '{{"limit":5}');
    await userEvent.tab();
    expect(last(onChange).rawBody).toBe('{"limit":5}');
    expect(onRunQuery).toHaveBeenCalled();
  });

  it('code mode: another query type takes the body of its own route', async () => {
    const { datasource, onChange } = setup({ queryType: 'search', editorMode: 'code', rawBody: '{"limit":5}' });
    await userEvent.click(screen.getByRole('radio', { name: 'Stats' }));
    await waitFor(() => expect(onChange).toHaveBeenCalled());
    expect(datasource.codeBody).toHaveBeenCalledWith(
      expect.objectContaining({ queryType: 'stats', rawBody: undefined })
    );
    expect(last(onChange).queryType).toBe('stats');
  });

  it('code mode: when the new type cannot take the builder query, the body of the old route is not kept', async () => {
    const codeBody = jest.fn().mockRejectedValue({ data: { error: 'stats take no search words' } });
    const { onChange } = setup({ queryType: 'search', editorMode: 'code', rawBody: '{"limit":5}', q: 'refund' }, {
      codeBody,
    } as Partial<DataSource>);
    await userEvent.click(screen.getByRole('radio', { name: 'Stats' }));
    expect(await screen.findByText('stats take no search words')).toBeInTheDocument();
    expect(last(onChange)).toMatchObject({ queryType: 'stats', editorMode: 'code', rawBody: '{}' });
  });

  it('code mode: a builder query that cannot be shown says why', async () => {
    const codeBody = jest.fn().mockRejectedValue({ data: { error: 'magpie-server cannot split by service yet' } });
    setup({ queryType: 'metrics', splitBy: 'service' as never }, { codeBody } as Partial<DataSource>);
    await userEvent.click(screen.getByRole('radio', { name: 'Code' }));
    expect(await screen.findByText('magpie-server cannot split by service yet')).toBeInTheDocument();
  });
});
