import React from 'react';
import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { DataSourceSettings } from '@grafana/data';

import { ConfigEditor } from './ConfigEditor';
import { MagpieOptions, MagpieSecureOptions } from '../types';

function options(p: Partial<DataSourceSettings<MagpieOptions, MagpieSecureOptions>> = {}) {
  return {
    id: 1,
    uid: 'magpie',
    orgId: 1,
    name: 'Magpie',
    type: 'magpiedb-magpie-datasource',
    typeName: 'Magpie',
    typeLogoUrl: '',
    access: 'proxy',
    url: '',
    user: '',
    basicAuth: false,
    basicAuthUser: '',
    isDefault: false,
    jsonData: {},
    secureJsonFields: {},
    readOnly: false,
    withCredentials: false,
    ...p,
  } as DataSourceSettings<MagpieOptions, MagpieSecureOptions>;
}

const last = (fn: jest.Mock) => fn.mock.calls[fn.mock.calls.length - 1][0];

describe('ConfigEditor', () => {
  it('sets the URL', async () => {
    const onOptionsChange = jest.fn();
    render(<ConfigEditor options={options()} onOptionsChange={onOptionsChange} />);
    await userEvent.type(screen.getByLabelText('URL'), 'h');
    expect(last(onOptionsChange).url).toBe('h');
  });

  it('a URL without http:// says what to write', () => {
    render(<ConfigEditor options={options({ url: 'localhost:4318' })} onOptionsChange={jest.fn()} />);
    expect(screen.getByText(/Start with http:\/\/ or https:\/\//)).toBeInTheDocument();
  });

  it('the API key goes to the secrets, never to jsonData', async () => {
    const onOptionsChange = jest.fn();
    render(<ConfigEditor options={options()} onOptionsChange={onOptionsChange} />);
    await userEvent.type(screen.getByLabelText('API key'), 'k');
    expect(last(onOptionsChange).secureJsonData).toEqual({ apiKey: 'k' });
    expect(last(onOptionsChange).jsonData).toEqual({});
  });

  it('a saved key shows as configured and can be reset', async () => {
    const onOptionsChange = jest.fn();
    render(
      <ConfigEditor options={options({ secureJsonFields: { apiKey: true } })} onOptionsChange={onOptionsChange} />
    );
    expect(screen.getByLabelText('API key')).toHaveValue('configured');
    await userEvent.click(screen.getByRole('button', { name: 'Reset' }));
    expect(last(onOptionsChange).secureJsonFields).toEqual({ apiKey: false });
    expect(last(onOptionsChange).secureJsonData).toEqual({ apiKey: '' });
  });

  it('a tenant in capitals is refused with the rule', () => {
    render(<ConfigEditor options={options({ jsonData: { tenant: 'Acme' } })} onOptionsChange={jest.fn()} />);
    expect(screen.getByText(/lower case only/)).toBeInTheDocument();
  });

  it('the CA certificate field shows when the switch is on', async () => {
    const onOptionsChange = jest.fn();
    const { rerender } = render(<ConfigEditor options={options()} onOptionsChange={onOptionsChange} />);
    expect(screen.queryByLabelText('CA certificate')).not.toBeInTheDocument();
    await userEvent.click(screen.getByLabelText('With CA certificate'));
    expect(last(onOptionsChange).jsonData).toEqual({ tlsAuthWithCACert: true });
    rerender(
      <ConfigEditor options={options({ jsonData: { tlsAuthWithCACert: true } })} onOptionsChange={onOptionsChange} />
    );
    await userEvent.type(screen.getByLabelText('CA certificate'), 'P');
    expect(last(onOptionsChange).secureJsonData).toEqual({ tlsCACert: 'P' });
  });
});
