import React, { ChangeEvent, useCallback, useId, useRef, useState } from 'react';
import { TimeRange } from '@grafana/data';
import { getTemplateSrv } from '@grafana/runtime';
import {
  Button,
  Combobox,
  ComboboxOption,
  IconButton,
  InlineField,
  InlineFieldRow,
  InlineSwitch,
  Input,
  RadioButtonGroup,
  Stack,
} from '@grafana/ui';

import type { DataSource } from '../datasource';
import { AttributeCondition, ListField, MagpieQuery, TextMode, ValuesField } from '../types';

interface Props {
  datasource: DataSource;
  query: MagpieQuery;
  range?: TimeRange;
  /** Trace filters (traces, stats): no "root spans only"; name is the root span's name. */
  traceLevel: boolean;
  onChange: (q: MagpieQuery) => void;
  onRunQuery: () => void;
  /** A text box lost the focus (default: onRunQuery). */
  onBlur?: () => void;
}

const LABEL = 14;

const TEXT_MODES: Array<{ label: string; value: TextMode; description: string }> = [
  { label: 'Words', value: 'words', description: 'Every word, anywhere in the input or output' },
  { label: 'Phrase', value: 'phrase', description: 'The words next to each other' },
  { label: 'Contains', value: 'contains', description: 'A piece of a word, as LIKE %...%' },
  { label: 'Prefix', value: 'prefix', description: 'The last word may go on' },
];

/** A list value as the text of an input: a list (from a provisioned query) is shown with commas. */
export function asText(v: string | string[] | undefined): string {
  return Array.isArray(v) ? v.join(', ') : (v ?? '');
}

export function fromText(s: string): string | string[] | undefined {
  const parts = s
    .split(',')
    .map((p) => p.trim())
    .filter((p) => p !== '');
  if (parts.length === 0) {
    return undefined;
  }
  return parts.length === 1 ? parts[0] : parts;
}

function sameList(a: string | string[] | undefined, b: string | string[] | undefined): boolean {
  return JSON.stringify(a ?? null) === JSON.stringify(b ?? null);
}

/**
 * A text input for a field that takes one value or a list: "a, b" is the list [a, b] (an `or`). It keeps the text as
 * typed (a comma at the end stays while the user types the next value) and takes a new value from outside.
 */
function ListInput(props: {
  label: string;
  value: string | string[] | undefined;
  placeholder: string;
  onChange: (v: string | string[] | undefined) => void;
  onBlur: () => void;
}) {
  const { label, value, placeholder, onChange, onBlur } = props;
  const [text, setText] = useState(asText(value));
  const [seen, setSeen] = useState(value);
  if (!sameList(seen, value)) {
    // A new value from outside (another editor, Explore, a provisioned query): show it, unless it is what the text says.
    setSeen(value);
    if (!sameList(fromText(text), value)) {
      setText(asText(value));
    }
  }
  return (
    <Input
      aria-label={label}
      width={24}
      value={text}
      placeholder={placeholder}
      onChange={(e: ChangeEvent<HTMLInputElement>) => {
        setText(e.currentTarget.value);
        onChange(fromText(e.currentTarget.value));
      }}
      onBlur={onBlur}
    />
  );
}

/** The values of a field for a Combobox, once per field and time range, with the dashboard's variables. */
function useValues(datasource: DataSource, range?: TimeRange) {
  const cache = useRef(new Map<string, Promise<string[]>>());
  const key = range ? `${range.from.valueOf()}-${range.to.valueOf()}` : '';
  return useCallback(
    (field: ValuesField) =>
      async (input: string): Promise<Array<ComboboxOption<string>>> => {
        const k = `${field}|${key}`;
        if (!cache.current.has(k)) {
          cache.current.set(
            k,
            datasource.fetchValues({ field }, range).catch(() => [])
          );
        }
        const vals = await cache.current.get(k)!;
        const vars = getTemplateSrv()
          .getVariables()
          .map((v) => `$${v.name}`);
        const needle = input.toLowerCase();
        return [...vars, ...vals]
          .filter((v) => v.toLowerCase().includes(needle))
          .slice(0, 200)
          .map((v) => ({ label: v, value: v }));
      },
    [datasource, range, key]
  );
}

export function FilterFields({ datasource, query, range, traceLevel, onChange, onRunQuery, onBlur }: Props) {
  // A text box that loses the focus: the query editor runs only a changed query.
  const blur = onBlur ?? onRunQuery;
  // An id on each Combobox: Grafana 12.3 names it only by the InlineField label linked to its id.
  const uid = useId().replace(/[^\w-]/g, '');
  const values = useValues(datasource, range);
  const [more, setMore] = useState(
    () =>
      !!(
        query.name ||
        query.userId ||
        query.sessionId ||
        query.tag ||
        query.text ||
        query.attributes?.length ||
        query.rootOnly ||
        query.stepsOnly
      )
  );
  const set = (patch: Partial<MagpieQuery>, run = false) => {
    onChange({ ...query, ...patch });
    if (run) {
      onRunQuery();
    }
  };

  const textField = (field: ListField, label: string, placeholder: string, tooltip?: string) => (
    <InlineField label={label} labelWidth={LABEL} tooltip={tooltip}>
      <ListInput
        label={label}
        value={query[field]}
        placeholder={placeholder}
        onChange={(v) => set({ [field]: v })}
        onBlur={blur}
      />
    </InlineField>
  );

  const comboField = (field: ListField & ValuesField, label: string, tooltip?: string) => {
    const v = query[field];
    if (Array.isArray(v)) {
      return textField(field, label, '', tooltip);
    }
    return (
      <InlineField label={label} labelWidth={LABEL} tooltip={tooltip}>
        <Combobox<string>
          id={`${uid}${field}`}
          aria-label={label}
          width={24}
          isClearable
          createCustomValue
          placeholder="any"
          value={v ?? null}
          options={values(field)}
          onChange={(o) => set({ [field]: o?.value || undefined }, true)}
        />
      </InlineField>
    );
  };

  const attrs = query.attributes ?? [];
  const setAttrs = (next: AttributeCondition[], run = false) =>
    set({ attributes: next.length ? next : undefined }, run);

  return (
    <Stack direction="column" gap={0}>
      <InlineFieldRow>
        {textField('service', 'Service', 'any', "The service.name of the span's resource")}
        {comboField('model', 'Model')}
        {textField('environment', 'Environment', 'any', 'deployment.environment.name of the resource')}
        {comboField('kind', 'Kind', 'model_generation, tool_call, agent_run, ...')}
        <InlineField
          label="Errors only"
          labelWidth={LABEL}
          tooltip={traceLevel ? 'Traces with a failed span' : 'Failed spans'}
        >
          <InlineSwitch
            aria-label="Errors only"
            value={!!query.errorsOnly}
            onChange={(e: ChangeEvent<HTMLInputElement>) =>
              set({ errorsOnly: e.currentTarget.checked || undefined }, true)
            }
          />
        </InlineField>
        <Button
          variant="secondary"
          fill="text"
          size="sm"
          icon={more ? 'angle-up' : 'angle-down'}
          onClick={() => setMore(!more)}
          aria-expanded={more}
        >
          {more ? 'Fewer filters' : 'More filters'}
        </Button>
      </InlineFieldRow>
      {more && (
        <>
          <InlineFieldRow>
            {comboField('name', 'Name', traceLevel ? 'The name of the root span' : 'The name of the span')}
            {textField('userId', 'User', 'any')}
            {textField('sessionId', 'Session', 'any')}
            {textField('tag', 'Tag', 'any')}
            {!traceLevel && (
              <>
                <InlineField label="Root spans only" labelWidth={LABEL} tooltip="Spans with no parent: one per run">
                  <InlineSwitch
                    aria-label="Root spans only"
                    value={!!query.rootOnly}
                    onChange={(e: ChangeEvent<HTMLInputElement>) =>
                      set({ rootOnly: e.currentTarget.checked || undefined, stepsOnly: undefined }, true)
                    }
                  />
                </InlineField>
                <InlineField
                  label="Steps only"
                  tooltip="Spans with a parent: the model calls, tools and other steps of a run"
                >
                  <InlineSwitch
                    aria-label="Steps only"
                    value={!!query.stepsOnly}
                    onChange={(e: ChangeEvent<HTMLInputElement>) =>
                      set({ stepsOnly: e.currentTarget.checked || undefined, rootOnly: undefined }, true)
                    }
                  />
                </InlineField>
              </>
            )}
          </InlineFieldRow>
          <InlineFieldRow>
            <InlineField
              label="Text"
              labelWidth={LABEL}
              tooltip={
                traceLevel
                  ? 'Text in the input or output of some span of the trace'
                  : 'Text in the input or output of the span'
              }
            >
              <Input
                aria-label="Text"
                width={40}
                value={query.text ?? ''}
                placeholder="refund policy"
                onChange={(e: ChangeEvent<HTMLInputElement>) => set({ text: e.currentTarget.value || undefined })}
                onBlur={blur}
              />
            </InlineField>
            <RadioButtonGroup<TextMode>
              size="sm"
              options={TEXT_MODES}
              value={query.textMode ?? 'words'}
              onChange={(v) => set({ textMode: v === 'words' ? undefined : v }, !!query.text)}
            />
          </InlineFieldRow>
          {attrs.map((a, i) => (
            <InlineFieldRow key={i}>
              <InlineField
                label={i === 0 ? 'Attribute' : ''}
                labelWidth={LABEL}
                tooltip='Exact match. A dot is a path step. A number, true and false match by type; "42" in quotes is the text 42.'
              >
                <Input
                  aria-label={`Attribute ${i + 1} key`}
                  width={24}
                  value={a.key}
                  placeholder="user.plan"
                  onChange={(e: ChangeEvent<HTMLInputElement>) =>
                    setAttrs(attrs.map((x, j) => (j === i ? { ...x, key: e.currentTarget.value } : x)))
                  }
                  onBlur={blur}
                />
              </InlineField>
              <InlineField label="=">
                <Input
                  aria-label={`Attribute ${i + 1} value`}
                  width={24}
                  value={a.value}
                  placeholder="pro"
                  onChange={(e: ChangeEvent<HTMLInputElement>) =>
                    setAttrs(attrs.map((x, j) => (j === i ? { ...x, value: e.currentTarget.value } : x)))
                  }
                  onBlur={blur}
                />
              </InlineField>
              <IconButton
                name="trash-alt"
                tooltip="Remove this attribute"
                onClick={() =>
                  setAttrs(
                    attrs.filter((_, j) => j !== i),
                    true
                  )
                }
              />
            </InlineFieldRow>
          ))}
          <InlineFieldRow>
            <Button
              variant="secondary"
              size="sm"
              icon="plus"
              onClick={() => setAttrs([...attrs, { key: '', value: '' }])}
            >
              Attribute
            </Button>
          </InlineFieldRow>
        </>
      )}
    </Stack>
  );
}
