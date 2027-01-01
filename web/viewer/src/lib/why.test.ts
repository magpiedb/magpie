// The question and the words of "Why did it break?" (ANU-135): the JSON of POST /v1/traces/why from a search, and
// each kind of fact, count and state in short words.

import { describe, expect, it } from 'vitest';
import answer from '../test/why-answer.json';
import real from '../test/why-real-answer.json';
import { ApiError } from './api';
import { questionOf } from './search';
import type { WhyAnswer, WhyFact, WhyPart } from './types';
import { answerTitle, bitsText, clip, countText, emptyText, errorBits, factBits, factKind, filterTexts, labelWidth, markOf, notLookedAt, ordered, rangeText, sampleText, share, whyProblem, whyQuery } from './why';

const NOW = 1_800_000_000_000;
const A = answer as WhyAnswer;
/** The answer of the real route to the made-up runs of scripts/why-example.py (2026-12-12). */
const REAL = real as WhyAnswer;
const factText = (f: WhyFact) => bitsText(factBits(f));
const part = (p: Partial<WhyPart>): WhyPart => ({ kind: 'word', field: 'input', text: 'quota', ...p });
const fact = (...parts: Partial<WhyPart>[]): WhyFact => ({ ...A.facts[0], fact: 'the words of the engine', kind: parts.length > 1 ? 'together' : (parts[0]?.kind ?? 'word'), parts: parts.map(part) });

describe('the question', () => {
  it('is the failed runs of a search against the good runs of the same search', () => {
    const q = whyQuery({ q: 'refund model:gpt-5', range: '24h', service: 'support' }, NOW);
    const same = { from: NOW - 86_400_000, service: 'support' };
    const anySpan = [{ text: { words: 'refund' } }, { model: 'gpt-5' }];
    expect(q).toEqual({ a: { filter: { ...same, hasError: true }, anySpan }, b: { filter: { ...same, hasError: false }, anySpan }, compare: 'beforeFailure', limit: 20 });
  });
  it('is the same with and without "failed only" in the search', () => {
    expect(questionOf({ errors: true, range: '7d', tag: 'v2' })).toEqual({ range: '7d', tag: 'v2' });
    expect(whyQuery({ q: 'is:error' }, NOW)).toMatchObject({ a: { filter: { hasError: true } }, b: { filter: { hasError: false } } });
  });
  it('is in words', () => {
    expect(rangeText({})).toBe('');
    expect(rangeText({ range: '24h' })).toBe('last 24 hours');
    expect(rangeText({ range: 'custom', from: '2026-12-01T10:00', to: '2026-12-02T10:30' })).toBe('2026-12-01 10:00 to 2026-12-02 10:30');
    expect(rangeText({ range: 'custom', from: '2026-12-01T10:00', to: 'x' })).toBe('since 2026-12-01 10:00');
    expect(rangeText({ range: 'custom', to: '2026-12-02T10:30' })).toBe('until 2026-12-02 10:30');
    expect(filterTexts({ q: ' "gift card" ', env: 'prod', range: '1h' })).toEqual([{ label: '', value: '"gift card"' }, { label: 'environment', value: 'prod' }]);
    expect(filterTexts({ q: 'gift', in: 'input' })).toEqual([{ label: 'input only', value: 'gift' }]);
  });
});

describe('a fact in words', () => {
  it('has the sentence of the design for words of a tool and for two steps', () => {
    expect(factBits(A.facts[0])).toEqual([{ as: 'name', text: 'search_orders' }, { as: 'name', text: 'said' }, { as: 'found', text: 'rate limit exceeded' }]);
    expect(factKind(A.facts[0])).toBe('words in a tool answer');
    expect(factText(A.facts[1])).toBe('send_refund ran before check_policy');
    expect(factKind(A.facts[1])).toBe('order of two steps');
  });
  it('says that the user wrote an input only when the route says it', () => {
    expect(factText(A.facts[2])).toBe('An input has gift card');
    expect(factKind(A.facts[2])).toBe('words in an input');
    const user = fact({ ...A.facts[2].parts[0], by: 'user' });
    expect(factText(user)).toBe('The user wrote gift card');
    expect(factKind(user)).toBe('words in what the user wrote');
    expect(factText(fact({ ...A.facts[2].parts[0], by: 'tool' }))).toBe('An input has gift card');
  });
  it.each<[Partial<WhyPart>, string, string]>([
    [{ field: 'output' }, 'An output has quota', 'a word in an output'],
    [{ kind: 'phrase', field: 'error', text: 'no card on', longer: 'refund refused: no card on this payment', words: 7 }, 'An error says refund refused: no card on this payment', 'words in an error'],
    [{ kind: 'phrase', text: 'card on this', longer: 'Cause:\n  no card   on this payment\nstatus', words: 7 }, 'An input has no card on this payment', 'words in an input'],
    [{ kind: 'phrase', text: 'refused no card', longer: 'refund refused:\nno card', words: 4 }, 'An input has refund refused: no card', 'words in an input'],
    [{ kind: 'phrase', longer: 'You are a helpful agent', words: 300 }, 'An input has You are a helpful agent', 'a text of 300 words in an input'],
    [{ field: 'attributes.prompt.version', text: 'v12' }, 'prompt.version has v12', 'a word in an attribute'],
    [{ kind: 'value', field: 'model', text: 'gpt-x' }, 'Model is gpt-x', 'value of a field'],
    [{ kind: 'value', field: 'attributes.tier', text: 'gold' }, 'tier is gold', 'value of an attribute'],
    [{ kind: 'value', field: 'tool', text: 'search' }, 'search was called', 'a tool call'],
    [{ kind: 'value', field: 'name', text: 'plan' }, 'plan ran', 'a step'],
    [{ kind: 'repeat', field: 'step', text: 'search', times: 5 }, 'search ran 5 times or more', 'the same step again'],
    [{ kind: 'failedStep', field: 'step', text: 'issue_refund' }, 'issue_refund failed first', 'the first step that failed'],
    [{ kind: 'more', field: 'tokens', text: '80000' }, 'More than 80,000 tokens', 'tokens of the run'],
    [{ kind: 'more', field: 'durationMs', text: '12300' }, 'Took more than 12.3 s', 'time of the run'],
  ])('%o', (p, text, kind) => {
    expect(factText(fact(p))).toBe(text);
    expect(factKind(fact(p))).toBe(kind);
  });
  it('joins two things, and takes the words of the engine for a kind that it does not know', () => {
    const two = fact({ kind: 'value', field: 'model', text: 'gpt-x' }, { kind: 'value', field: 'tool', text: 'search' });
    expect(factText(two)).toBe('Model is gpt-x and search was called');
    expect(factKind(two)).toBe('two things in the same run');
    expect(factText(fact({ kind: 'newKind' }))).toBe('the words of the engine');
    expect(factText(fact({ kind: 'more', field: 'cost' }))).toBe('the words of the engine');
    expect(factText(fact())).toBe('the words of the engine');
  });
  it('of a stored text with more lines shows the line with the words, never two lines as one', () => {
    expect(factText(fact({ text: 'gift', tool: 'lookup_order', longer: 'paid_with: gift card\nstatus', words: 5 }))).toBe('lookup_order said paid_with: gift card');
    expect(factText(REAL.facts[0])).toBe('lookup_order said paid_with: gift card');
  });
  it('shows a way to fail as the text of its error, and the step that the same runs have', () => {
    expect(errorBits(A.errors[0])).toEqual({ error: 'order not found', step: [] });
    const r = errorBits(REAL.errors[0]);
    expect([r.error, bitsText(r.step)]).toEqual(['refund refused: no card on this payment', 'issue_refund failed first']);
    // The other way round, with no error text, and two things as one fact.
    const [step, error] = [part({ kind: 'failedStep', field: 'step', text: 'pay' }), part({ field: 'error', text: 'timeout' })];
    const turned = errorBits({ ...fact(error), sameRuns: [step] });
    expect([turned.error, bitsText(turned.step)]).toEqual(['timeout', 'pay failed first']);
    const only = errorBits(fact(step));
    expect([only.error, bitsText(only.step)]).toEqual([undefined, 'pay failed first']);
    expect(errorBits({ ...fact(step), sameRuns: [part({ field: 'output', text: 'sorry' })] }).error).toBeUndefined();
    expect(errorBits({ ...fact(step, { kind: 'value', field: 'model', text: 'm' }), sameRuns: [error] }).error).toBeUndefined();
  });
  it('cuts a long text between characters', () => {
    expect(clip('abc', 3)).toBe('abc');
    expect(clip('😀'.repeat(5), 5)).toBe('😀'.repeat(5));
    expect(clip('😀'.repeat(6), 5)).toBe(`${'😀'.repeat(5)}…`);
    expect(factText(fact({ text: 'x'.repeat(5000) })).length).toBeLessThan(200);
  });
  it('gives the search that marks its words in a run', () => {
    expect(markOf(A.facts[0])).toBe('"rate limit exceeded"');
    expect(markOf(A.facts[1])).toBeUndefined();
    expect(markOf(fact({ field: 'attributes.x' }))).toBeUndefined();
    expect(markOf(fact({ text: 'a "b" c' }))).toBe('"a  b  c"');
  });
  it('puts a fact that is inside another one under it, and loses none', () => {
    const at = (inside?: number) => ({ ...A.facts[0], inside });
    const list = [at(), at(3), at(0), at(), at(0), at(2), at(99), at(7)];
    const out = ordered(list);
    expect(out.map((o) => o.at)).toEqual([0, 2, 4, 3, 1, 5, 6, 7]);
    expect(out.filter((o) => o.inside).map((o) => o.at)).toEqual([2, 4, 1]);
    expect(factKind({ ...A.facts[0], inside: 0 })).toBe('words in a tool answer, in some of the runs above');
  });
});

describe('the counts', () => {
  it.each([
    [412, 638, '65%'],
    [31, 17764, '0.2%'],
    [178, 17764, '1.0%'],
    [0, 400, '0%'],
    [400, 400, '100%'],
    [1, 9_000_000, '<0.1%'],
    [637, 638, '>99%'],
    [996, 10_000, '10%'],
    [0, 0, '0%'],
  ])('%i of %i is %s', (n, of, text) => {
    expect(share({ with: n, of })).toBe(text);
  });
  it('have their separators, and a longer text takes more room', () => {
    expect(countText({ with: 31, of: 17764 })).toBe('31 of 17,764');
    expect(labelWidth({ with: 31, of: 17764 })).toBeLessThanOrEqual(172); // 580 px of 696 + 56 stay for the bar
    expect(labelWidth({ with: 9_000_000, of: 9_876_543 })).toBeGreaterThan(labelWidth({ with: 31, of: 17764 }));
  });
});

describe('the answer in one line', () => {
  const runs = (a: Partial<WhyAnswer['a']>, b: Partial<WhyAnswer['b']>, more: Partial<WhyAnswer> = {}): WhyAnswer => ({ ...A, facts: [], a: { ...A.a, ...a }, b: { ...A.b, ...b }, ...more });
  it('names both groups', () => {
    expect(answerTitle(A, { range: '24h' }).join('')).toBe('638 failed runs against 17,764 good ones, last 24 hours');
    expect(answerTitle(runs({ runs: 1 }, { runs: 1 }), {}).join('')).toBe('1 failed run against 1 good one');
  });
  it('says why there is nothing to show', () => {
    expect(emptyText(A)).toBeNull();
    expect(emptyText(runs({ runs: 0, read: 0 }, {}))).toBe('No failed runs here.');
    expect(emptyText(runs({}, { runs: 0, read: 0 }))).toBe('No good runs here to compare with.');
    expect(emptyText(runs({ read: 0 }, {}))).toBe('No run could be read.');
    expect(emptyText(runs({ runs: 4, read: 4 }, {}))).toBe('Only 4 failed runs. It takes about 10 to tell.');
    expect(emptyText(runs({}, { runs: 1, read: 1 }))).toBe('Only 1 good run. It takes about 10 to tell.');
    expect(emptyText(runs({}, {}))).toBe('Nothing before the failure separates these runs from the good ones.');
  });
  it('says what was read, once', () => {
    expect(sampleText(A)).toBeNull();
    const some = runs({ runs: 18_402, read: 2000 }, { read: 2000 }, { notLookedAt: ['A sample was read, not every run. Counted on ...', 'More.'] });
    expect(sampleText(some)).toBe('Read 2,000 of 18,402 failed and 2,000 of 17,764 good runs.');
    expect(sampleText(runs({}, { read: 2000 }))).toBe('Read 2,000 of 17,764 good runs.');
    expect(notLookedAt(some)).toEqual(['More.']);
  });
});

describe('an answer that did not come', () => {
  it.each<[unknown, string, boolean]>([
    [new ApiError(429, 'BUSY: one question of this kind runs and 3 wait'), 'Another question is running. Try again in a few seconds.', true],
    [new ApiError(400, 'invalid query: why: another question of this kind is running, and the time limit ended.'), 'Another question is running. Try again in a few seconds.', true],
    [new ApiError(400, 'invalid query: why: the time or memory limit ended before the first runs were read.'), 'This took too long. Try a shorter time range.', true],
    [new ApiError(405, '405 Method Not Allowed'), 'This server cannot answer this yet. It needs a newer magpie-server.', false],
    [new ApiError(404, '404 Not Found'), 'This server cannot answer this yet. It needs a newer magpie-server.', false],
    [new ApiError(403, 'this API key may not read'), 'This API key may not read.', false],
    [new ApiError(503, 'x'), 'The server could not answer.', true],
    [new ApiError(400, 'bad request body'), 'The server refused the question: bad request body', false],
    [new TypeError('Failed to fetch'), 'No answer from the server.', true],
  ])('%s', (error, text, again) => {
    expect(whyProblem(error)).toEqual({ text, again });
  });
});
