import React, { useState } from 'react';
import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';

import { giveElementsASize, linkedLabel } from '../testUtils';

import { VariableQueryEditor } from './VariableQueryEditor';
import type { DataSource } from '../datasource';
import { MagpieQuery } from '../types';

jest.mock('@grafana/runtime', () => ({
  ...jest.requireActual('@grafana/runtime'),
  getTemplateSrv: () => ({ getVariables: () => [] }),
}));

const last = (fn: jest.Mock): MagpieQuery => fn.mock.calls[fn.mock.calls.length - 1][0];

beforeAll(giveElementsASize);

function setup(query: Partial<MagpieQuery>) {
  const datasource = { fetchValues: jest.fn().mockResolvedValue([]) } as unknown as DataSource;
  const onChange = jest.fn();
  function Editor() {
    const [q, setQ] = useState<MagpieQuery>({ refId: 'A', ...query });
    return (
      <VariableQueryEditor
        datasource={datasource}
        query={q}
        onChange={(next) => {
          onChange(next);
          setQ(next);
        }}
        onRunQuery={jest.fn()}
      />
    );
  }
  render(<Editor />);
  return { onChange };
}

describe('VariableQueryEditor', () => {
  it('lists the models by default', () => {
    setup({ queryType: 'values' });
    expect(screen.getByLabelText('Values of')).toHaveValue('Model');
  });

  it('"Values of" is named by a label linked to its id (Grafana 12.3 reads no aria-label on a Combobox)', () => {
    setup({});
    expect(linkedLabel(screen.getByRole('combobox', { name: 'Values of' }))).toContain('Values of');
  });

  it('another field', async () => {
    const { onChange } = setup({ queryType: 'values', field: 'model' });
    await userEvent.click(screen.getByLabelText('Values of'));
    await userEvent.click(await screen.findByRole('option', { name: 'User' }));
    expect(last(onChange)).toMatchObject({ queryType: 'values', field: 'userId', attribute: undefined });
  });

  it('an attribute', async () => {
    const { onChange } = setup({ queryType: 'values', attribute: '' });
    await userEvent.type(screen.getByLabelText('Attribute'), 'user.plan');
    await userEvent.tab();
    expect(last(onChange)).toMatchObject({ queryType: 'values', field: undefined, attribute: 'user.plan' });
  });

  it('a filter narrows the values', async () => {
    const { onChange } = setup({ queryType: 'values', field: 'model' });
    await userEvent.type(screen.getByLabelText('Service'), 'svc');
    expect(last(onChange)).toMatchObject({ queryType: 'values', field: 'model', service: 'svc' });
  });
});
