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
  /** Goes up when the key changes (given or forgotten): the pages are made again from nothing (Layout). */
  generation: number;
}

let state: KeyState = { asking: false, message: '', needed: hasKey(), generation: 0 };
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

/**
 * A new key. The caller first cancels and clears every cached answer (`resetAnswers`): the pages are made again
 * from nothing with the new key.
 */
export function setKey(key: string): void {
  storage()?.setItem(KEY, key);
  emit({ asking: false, message: '', needed: true, generation: state.generation + 1 });
}

/** Forgets the key, and asks for one. The caller first cancels and clears every cached answer (`resetAnswers`). */
export function forgetKey(): void {
  storage()?.removeItem(KEY);
  emit({ asking: true, message: '', needed: true, generation: state.generation + 1 });
}

/** Every request stops and every answer of the cache goes: nothing that came with the old key stays on a page. */
export function resetAnswers(qc: { cancelQueries: () => Promise<void>; clear: () => void }): void {
  void qc.cancelQueries();
  qc.clear();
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
  // A 200 whose body does not end (the connection dropped) is a failed request, not the answer `null`: a page would
  // break on it. The body of an error status is only for its text.
  const data = await res.json().catch((error: unknown) => {
    if (!res.ok) return null;
    if (signal?.aborted) throw error;
    throw new Error('The connection to the server dropped before the answer ended.', { cause: error });
  });
  // A 401 of a request sent with a key that is no longer the key (it was forgotten or replaced meanwhile) changes
  // nothing: it must not remove the new key.
  if (res.status === 401 && (storage()?.getItem(KEY) ?? null) === (key ?? null)) {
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
