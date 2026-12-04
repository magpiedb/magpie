// Light or dark: the system setting (CSS `prefers-color-scheme`, no script needed), unless the toggle picked one.
// The pick is kept in localStorage and put on <html data-theme>.

import { useSyncExternalStore } from 'react';

export type Theme = 'system' | 'light' | 'dark';
const KEY = 'magpie.theme';

function read(): Theme {
  try {
    const v = window.localStorage.getItem(KEY);
    return v === 'light' || v === 'dark' ? v : 'system';
  } catch {
    return 'system';
  }
}

let current: Theme = typeof window === 'undefined' ? 'system' : read();
const listeners = new Set<() => void>();

export function applyTheme(t: Theme = current): void {
  const root = document.documentElement;
  if (t === 'system') root.removeAttribute('data-theme');
  else root.setAttribute('data-theme', t);
}

export function setTheme(t: Theme): void {
  current = t;
  try {
    if (t === 'system') window.localStorage.removeItem(KEY);
    else window.localStorage.setItem(KEY, t);
  } catch {
    /* private mode: for this page only */
  }
  applyTheme(t);
  listeners.forEach((l) => l());
}

/** The theme the page shows now (`system` resolved). */
export function shown(t: Theme = current): 'light' | 'dark' {
  if (t !== 'system') return t;
  return window.matchMedia?.('(prefers-color-scheme: dark)').matches ? 'dark' : 'light';
}

export function useTheme(): Theme {
  return useSyncExternalStore(
    (l) => {
      listeners.add(l);
      const mq = window.matchMedia?.('(prefers-color-scheme: dark)');
      mq?.addEventListener('change', l);
      return () => {
        listeners.delete(l);
        mq?.removeEventListener('change', l);
      };
    },
    () => current,
  );
}
