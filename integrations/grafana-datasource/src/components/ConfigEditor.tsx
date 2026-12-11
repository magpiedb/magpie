import React, { ChangeEvent } from 'react';
import { DataSourcePluginOptionsEditorProps } from '@grafana/data';
import { Field, FieldSet, Input, SecretInput, SecretTextArea, Switch, TextLink } from '@grafana/ui';

import { MagpieOptions, MagpieSecureOptions } from '../types';

type Props = DataSourcePluginOptionsEditorProps<MagpieOptions, MagpieSecureOptions>;

const TENANT_RULE = /^[a-z0-9_-]{1,64}$/;

/** The settings of a Magpie data source. The API key and the CA certificate are secrets: the browser never gets them back. */
export function ConfigEditor({ options, onOptionsChange }: Props) {
  const { jsonData, secureJsonFields, secureJsonData } = options;
  const setJson = (patch: Partial<MagpieOptions>) =>
    onOptionsChange({ ...options, jsonData: { ...jsonData, ...patch } });
  const setSecret = (key: keyof MagpieSecureOptions, value: string) =>
    onOptionsChange({ ...options, secureJsonData: { ...secureJsonData, [key]: value } });
  const resetSecret = (key: keyof MagpieSecureOptions) =>
    onOptionsChange({
      ...options,
      secureJsonFields: { ...secureJsonFields, [key]: false },
      secureJsonData: { ...secureJsonData, [key]: '' },
    });
  const tenant = jsonData.tenant ?? '';
  const tenantBad = tenant !== '' && !TENANT_RULE.test(tenant);
  const url = options.url ?? '';
  const urlBad = url !== '' && !/^https?:\/\/[^/?#\s]+/.test(url);

  return (
    <>
      <FieldSet label="Connection">
        <Field
          label="URL"
          description="The HTTP address of magpie-server (its query API, port 4318 by default; not the gRPC port 4317). From Grafana in Docker, the host machine is host.docker.internal, not 127.0.0.1."
          required
          invalid={urlBad}
          error={
            urlBad ? 'Start with http:// or https:// and name a host, for example http://localhost:4318' : undefined
          }
        >
          <Input
            id="magpie-url"
            aria-label="URL"
            width={60}
            value={url}
            placeholder="http://localhost:4318"
            onChange={(e: ChangeEvent<HTMLInputElement>) =>
              onOptionsChange({ ...options, url: e.currentTarget.value.trim() })
            }
          />
        </Field>
      </FieldSet>

      <FieldSet label="Authentication">
        <Field
          label="API key"
          description="Needed when magpie-server runs with --auth keys. A key with the read right is enough (magpie-server keygen --tenant <tenant> --rights read). Kept encrypted by Grafana; queries run on Grafana's server, so the key never reaches a browser."
        >
          <SecretInput
            id="magpie-api-key"
            aria-label="API key"
            width={60}
            isConfigured={!!secureJsonFields?.apiKey}
            value={secureJsonData?.apiKey ?? ''}
            placeholder="mgp_..."
            onReset={() => resetSecret('apiKey')}
            onChange={(e: ChangeEvent<HTMLInputElement>) => setSecret('apiKey', e.currentTarget.value)}
          />
        </Field>
        <Field
          label="Tenant"
          description="Only for a server with tenants. With --auth trusted-header it names the tenant to read. With --auth keys leave it empty: the key decides the tenant (another tenant is refused). A server with one store takes no tenant."
          invalid={tenantBad}
          error={tenantBad ? '1 to 64 characters of a-z, 0-9, _ and - (lower case only)' : undefined}
        >
          <Input
            id="magpie-tenant"
            aria-label="Tenant"
            width={40}
            value={tenant}
            placeholder="(none)"
            onChange={(e: ChangeEvent<HTMLInputElement>) => setJson({ tenant: e.currentTarget.value.trim() })}
          />
        </Field>
      </FieldSet>

      <FieldSet label="TLS">
        <Field
          label="With CA certificate"
          description="For an https:// URL whose certificate is signed by your own CA (not one the system trusts)."
        >
          <Switch
            id="magpie-tls-ca"
            aria-label="With CA certificate"
            value={!!jsonData.tlsAuthWithCACert}
            onChange={(e: ChangeEvent<HTMLInputElement>) => setJson({ tlsAuthWithCACert: e.currentTarget.checked })}
          />
        </Field>
        {jsonData.tlsAuthWithCACert && (
          <Field label="CA certificate" description="The PEM text of the CA that signed the server's certificate.">
            <SecretTextArea
              id="magpie-ca-cert"
              aria-label="CA certificate"
              cols={60}
              rows={6}
              isConfigured={!!secureJsonFields?.tlsCACert}
              value={secureJsonData?.tlsCACert ?? ''}
              placeholder="-----BEGIN CERTIFICATE-----"
              onReset={() => resetSecret('tlsCACert')}
              onChange={(e: ChangeEvent<HTMLTextAreaElement>) => setSecret('tlsCACert', e.currentTarget.value)}
            />
          </Field>
        )}
      </FieldSet>

      <FieldSet label="Advanced">
        <Field label="Timeout" description="Seconds to wait for an answer of magpie-server (default 30).">
          <Input
            id="magpie-timeout"
            aria-label="Timeout"
            type="number"
            min={1}
            width={12}
            value={jsonData.timeout ?? ''}
            placeholder="30"
            onChange={(e: ChangeEvent<HTMLInputElement>) => {
              const v = parseInt(e.currentTarget.value, 10);
              setJson({ timeout: Number.isFinite(v) && v > 0 ? v : undefined });
            }}
          />
        </Field>
      </FieldSet>
      <TextLink href="https://docs.magpiedb.com/guides/grafana" external>
        How to set up the Magpie data source
      </TextLink>
    </>
  );
}
