import React, { ChangeEvent, useId, useState } from 'react';
import { QueryEditorProps } from '@grafana/data';
import { Combobox, InlineField, InlineFieldRow, Input, Stack } from '@grafana/ui';

import type { DataSource } from '../datasource';
import { MagpieOptions, MagpieQuery, ValuesField } from '../types';
import { FilterFields } from './FilterFields';

type Props = QueryEditorProps<DataSource, MagpieQuery, MagpieOptions>;

type Choice = ValuesField | 'attribute';

const CHOICES: Array<{ label: string; value: Choice; description?: string }> = [
  { label: 'Model', value: 'model' },
  { label: 'Kind', value: 'kind' },
  { label: 'Name', value: 'name', description: 'The span name' },
  { label: 'User', value: 'userId' },
  { label: 'Session', value: 'sessionId' },
  { label: 'Tag', value: 'tag' },
  { label: 'Trace ID', value: 'traceId' },
  { label: 'Attribute', value: 'attribute', description: 'The values of a span attribute, for example user.plan' },
];

/**
 * A query variable: the values of a field or an attribute in the dashboard's time range, most spans first.
 * Filters narrow it (for example only the models of one service).
 */
export function VariableQueryEditor({ datasource, query, onChange, onRunQuery, range }: Props) {
  const choice: Choice = query.attribute !== undefined ? 'attribute' : (query.field ?? 'model');
  const [attr, setAttr] = useState(query.attribute ?? '');
  const emit = (q: MagpieQuery) => onChange({ ...q, queryType: 'values' });
  // Grafana 12.3 names a Combobox only by the InlineField label linked to its id.
  const uid = useId().replace(/[^\w-]/g, '');

  return (
    <Stack direction="column" gap={1}>
      <InlineFieldRow>
        <InlineField label="Values of" labelWidth={14}>
          <Combobox<Choice>
            id={`${uid}values-of`}
            aria-label="Values of"
            width={20}
            options={CHOICES}
            value={choice}
            onChange={(o) => {
              if (o.value === 'attribute') {
                emit({ ...query, field: undefined, attribute: attr });
              } else {
                emit({ ...query, field: o.value, attribute: undefined });
              }
            }}
          />
        </InlineField>
        {choice === 'attribute' && (
          <InlineField label="Attribute">
            <Input
              aria-label="Attribute"
              width={24}
              value={attr}
              placeholder="user.plan"
              onChange={(e: ChangeEvent<HTMLInputElement>) => setAttr(e.currentTarget.value)}
              onBlur={() => emit({ ...query, field: undefined, attribute: attr.trim() })}
            />
          </InlineField>
        )}
        <InlineField label="Limit" tooltip="Values to list (default 1000)">
          <Input
            aria-label="Limit"
            type="number"
            width={10}
            value={query.limit ?? ''}
            placeholder="1000"
            onChange={(e: ChangeEvent<HTMLInputElement>) => {
              const v = parseInt(e.currentTarget.value, 10);
              onChange({ ...query, queryType: 'values', limit: Number.isFinite(v) && v > 0 ? v : undefined });
            }}
          />
        </InlineField>
      </InlineFieldRow>
      <FilterFields
        datasource={datasource}
        query={query}
        range={range}
        traceLevel={false}
        onChange={emit}
        onRunQuery={onRunQuery ?? (() => {})}
      />
    </Stack>
  );
}
