// The frame of every page: the top bar (brand, pages, the store's size, the API key, light or dark) and the key
// dialog. From the Paper artboards "Viewer — Trace list" and "Viewer — Trace detail": 56 px high, 32 px sides.

import { useEffect, useRef, useState, type FormEvent } from 'react';
import { Link, Outlet, useRouterState } from '@tanstack/react-router';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { domAnimation, LazyMotion, MotionConfig } from 'motion/react';
import { api, askKey, closeKeyDialog, forgetKey, hasKey, resetAnswers, setKey, useKeyState, validKey } from '../lib/api';
import { bytes, compact, int, plural } from '../lib/format';
import { setTheme, shown, useTheme, type Theme } from '../lib/theme';
import type { Storage } from '../lib/types';
import { Logo } from './ui';

export function Layout() {
  // A new or forgotten key makes the top bar and the page again from nothing (`key`): no component keeps an answer
  // that came with the old key. The key prompt stays.
  const { generation } = useKeyState();
  return (
    // LazyMotion with `m` components: only the animation features of Motion (domAnimation), not the whole library
    // (52 kB less script, F85); `strict` refuses a `motion.*` component that would bring it all back.
    <LazyMotion features={domAnimation} strict>
      <MotionConfig reducedMotion="user">
        <div key={generation} className="flex min-h-dvh flex-col bg-ground text-ink">
          <TopBar />
          <Outlet />
        </div>
        <KeyDialog />
      </MotionConfig>
    </LazyMotion>
  );
}

function TopBar() {
  const path = useRouterState({ select: (s) => s.location.pathname });
  const onTraces = path === '/' || path === '/why' || path.startsWith('/trace/');
  const onSessions = path.startsWith('/session');
  const nav = (active: boolean) => `text-[14px] leading-[18px] ${active ? 'font-semibold text-ink' : 'font-medium text-muted hover:text-ink'}`;
  return (
    <header className="flex h-14 shrink-0 items-center justify-between gap-4 border-b border-line px-4 sm:gap-6 sm:px-8">
      <div className="flex items-center gap-5 sm:gap-10">
        <Link to="/" className="flex items-center gap-2.5" aria-label="Magpie: traces">
          <Logo />
          <span className="font-display text-[19px] leading-6 font-extrabold tracking-[-0.02em]">magpie</span>
        </Link>
        <nav className="flex items-center gap-4 sm:gap-7" aria-label="Pages">
          <Link to="/" className={nav(onTraces)} aria-current={onTraces ? 'page' : undefined}>
            Traces
          </Link>
          <Link to="/sessions" className={nav(onSessions)} aria-current={onSessions ? 'page' : undefined}>
            Sessions
          </Link>
        </nav>
      </div>
      <div className="flex min-w-0 items-center gap-4">
        <StoreSize />
        <span className="hidden shrink-0 rounded-full border border-line-2 px-2.5 py-1 text-[12px] leading-4 font-medium sm:inline" title="The viewer never changes the store: it calls only the query routes of the API.">
          Read-only
        </span>
        <KeyButton />
        <ThemeButton />
      </div>
    </header>
  );
}

/** The size of the store, from `GET /v1/storage` (D231), every 15 s while the page is visible. */
function StoreSize() {
  const { data } = useQuery({ queryKey: ['storage'], queryFn: ({ signal }) => api<Storage>('/v1/storage', undefined, signal), refetchInterval: 15_000 });
  if (!data) return null;
  return (
    <span className="hidden min-w-0 items-center gap-2 truncate font-mono text-[12px] leading-4 text-muted sm:flex" data-testid="store-size">
      {data.mode && data.mode !== 'local' ? <span className="rounded border border-line-2 px-1.5 text-ink">{data.mode}</span> : null}
      <span title={`${int(data.traces)} ${plural(data.traces, 'trace')}, ${int(data.spans)} ${plural(data.spans, 'span')}, ${int(data.diskBytes)} ${plural(data.diskBytes, 'byte')} of store files on disk`} className="truncate">
        {compact(data.traces)} {plural(data.traces, 'trace')} · {compact(data.spans)} {plural(data.spans, 'span')} · {bytes(data.diskBytes)}
      </span>
    </span>
  );
}

function KeyButton() {
  const { needed } = useKeyState();
  const qc = useQueryClient();
  if (!needed) return null;
  const has = hasKey();
  return (
    <button
      type="button"
      className="rounded-full border border-line-2 px-2.5 py-1 text-[12px] leading-4 font-medium hover:bg-press"
      onClick={() => {
        if (has) {
          resetAnswers(qc);
          forgetKey();
        } else askKey('');
      }}
    >
      {has ? 'Forget key' : 'API key'}
    </button>
  );
}

const THEMES: Theme[] = ['system', 'light', 'dark'];

function ThemeButton() {
  const theme = useTheme();
  const next = THEMES[(THEMES.indexOf(theme) + 1) % THEMES.length];
  const dark = shown(theme) === 'dark';
  return (
    <button
      type="button"
      onClick={() => setTheme(next)}
      className="flex h-7 w-7 shrink-0 items-center justify-center rounded-full border border-line-2 hover:bg-press"
      title={`Colors: ${theme === 'system' ? 'as the system' : theme}. Click for ${next === 'system' ? 'the system setting' : next}.`}
      aria-label={`Colors: ${theme}`}
      data-testid="theme"
    >
      <svg width="14" height="14" viewBox="0 0 14 14" aria-hidden="true">
        {theme === 'system' ? (
          <>
            <circle cx="7" cy="7" r="5.5" fill="none" className="stroke-ink" strokeWidth="1.4" />
            <path d="M7 1.5 A5.5 5.5 0 0 1 7 12.5 Z" className="fill-ink" />
          </>
        ) : dark ? (
          <path d="M11.5 8.6 A5 5 0 1 1 5.4 2.5 A4 4 0 0 0 11.5 8.6 Z" fill="none" className="stroke-ink" strokeWidth="1.4" strokeLinejoin="round" />
        ) : (
          <>
            <circle cx="7" cy="7" r="2.6" fill="none" className="stroke-ink" strokeWidth="1.4" />
            <path d="M7 0.8v1.6M7 11.6v1.6M0.8 7h1.6M11.6 7h1.6M2.6 2.6l1.1 1.1M10.3 10.3l1.1 1.1M2.6 11.4l1.1-1.1M10.3 3.7l1.1-1.1" className="stroke-ink" strokeWidth="1.3" strokeLinecap="round" />
          </>
        )}
      </svg>
    </button>
  );
}

/** Asks for an API key when the API answers 401 (`--auth keys`). */
function KeyDialog() {
  const { asking, message } = useKeyState();
  const ref = useRef<HTMLDialogElement>(null);
  const [value, setValue] = useState('');
  const [problem, setProblem] = useState('');
  const qc = useQueryClient();
  useEffect(() => {
    const d = ref.current;
    if (!d) return;
    if (asking && !d.open) d.showModal();
    if (!asking && d.open) d.close();
  }, [asking]);
  useEffect(() => setProblem(message), [message]);
  const submit = (e: FormEvent) => {
    e.preventDefault();
    const key = value.trim();
    if (!validKey(key)) {
      setProblem('A key is one word of visible ASCII characters (mgp_ and 64 hex characters).');
      return;
    }
    resetAnswers(qc);
    setKey(key);
    setValue('');
  };
  return (
    // Only the user's Esc (`cancel`, sent at once) changes the state. Not `close`: the browser queues that event, so the
    // close() of a submitted key could arrive after a refused key opened the prompt again, and close it (seen in
    // Chromium, e2e/viewer.mjs; test keys.test.tsx).
    <dialog ref={ref} onCancel={closeKeyDialog} className="m-auto w-[min(440px,92vw)] rounded-xl border border-line-2 bg-ground p-6 text-ink" aria-labelledby="key-title">
      <form onSubmit={submit} className="flex flex-col gap-3">
        <h2 id="key-title" className="font-display text-[22px] leading-7 font-extrabold tracking-[-0.02em]">
          API key
        </h2>
        <p className="text-[13px] leading-5">
          This server asks for an API key (<code className="font-mono">--auth keys</code>). Give a key with the <code className="font-mono">read</code> right.
        </p>
        <p className="text-[13px] leading-5 text-muted">The key stays in this browser tab only (sessionStorage) and goes to the server as Authorization: Bearer. It is never put in a URL, and it is gone when the tab closes.</p>
        <input
          type="password"
          value={value}
          onChange={(e) => setValue(e.target.value)}
          autoComplete="off"
          spellCheck={false}
          placeholder="mgp_…"
          aria-label="API key"
          className="h-10 rounded-lg border border-edge bg-ground px-3 font-mono text-[13px] outline-none"
          data-testid="key-input"
        />
        <p className="min-h-4 text-[13px] text-fail" aria-live="polite">
          {problem}
        </p>
        <div className="flex justify-end">
          <button type="submit" className="h-9 rounded-lg bg-chip px-4 text-[13px] font-medium text-chip-ink">
            Use this key
          </button>
        </div>
      </form>
    </dialog>
  );
}
