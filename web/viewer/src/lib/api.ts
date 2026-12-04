// The calls to the JSON query API. Read-only: the viewer calls no route that writes.
//
// The API key (only with `--auth keys`): kept in sessionStorage of this tab (gone when the tab closes), never in a
// URL or a cookie, sent as `Authorization: Bearer`. A 401 forgets a key that was not taken and opens the key
// dialog (the same flow as the viewer before, D230).

import { useSyncExternalStore } from 'react';

const KEY = 'magpie.apiKey';

export class ApiError extends Error {
  readonly status: number;
  constructor(status: number, message: string) {
    super(message);
    this.status = status;
  }
}

// ---- the key, and whether the dialog asks for one ----

interface KeyState {
  asking: boolean;
  message: string;
  /** The server asked for a key once: the top bar shows the key button. */
  needed: boolean;
}

let state: KeyState = { asking: false, message: '', needed: hasKey() };
const listeners = new Set<() => void>();
const emit = (next: Partial<KeyState>) => {
  state = { ...state, ...next };
  listeners.forEach((l) => l());
};

export function useKeyState(): KeyState {
  return useSyncExternalStore(
    (l) => {
      listeners.add(l);
      return () => listeners.delete(l);
    },
    () => state,
  );
}

function storage(): Storage | null {
  try {
    return window.sessionStorage;
  } catch {
    return null;
  }
}

export function hasKey(): boolean {
  return !!storage()?.getItem(KEY);
}

/** A header value: visible ASCII only (anything else makes fetch throw). */
export function validKey(key: string): boolean {
  return /^[\x21-\x7e]+$/.test(key);
}

export function setKey(key: string): void {
  storage()?.setItem(KEY, key);
  emit({ asking: false, message: '', needed: true });
}

export function forgetKey(): void {
  storage()?.removeItem(KEY);
  emit({ needed: true });
}

export function askKey(message = ''): void {
  emit({ asking: true, message, needed: true });
}

export function closeKeyDialog(): void {
  emit({ asking: false });
}

// ---- the calls ----

export async function api<T>(path: string, body?: unknown, signal?: AbortSignal): Promise<T> {
  const headers: Record<string, string> = { accept: 'application/json' };
  const key = storage()?.getItem(KEY);
  if (key) headers.authorization = `Bearer ${key}`;
  if (body !== undefined) headers['content-type'] = 'application/json';
  const res = await fetch(path, {
    method: body === undefined ? 'GET' : 'POST',
    headers,
    body: body === undefined ? undefined : JSON.stringify(body),
    credentials: 'omit',
    cache: 'no-store',
    signal,
  });
  const data = await res.json().catch(() => null);
  if (res.status === 401) {
    if (key) storage()?.removeItem(KEY);
    askKey(key ? 'The server did not take this key.' : '');
  }
  if (!res.ok) throw new ApiError(res.status, (data as { error?: string } | null)?.error ?? `${res.status} ${res.statusText}`);
  return data as T;
}

export const enc = encodeURIComponent;

/** No retry for an answer of the server that a retry cannot change (4xx); twice for the rest. */
export function retry(failures: number, error: unknown): boolean {
  if (error instanceof ApiError && error.status >= 400 && error.status < 500 && error.status !== 429) return false;
  return failures < 2;
}
