// Small parts used on every page. Every value from the API is a React child (a text node), never HTML.

import { useState, type ReactNode } from 'react';
import { ApiError } from '../lib/api';
import { segments, type Range } from '../lib/highlight';

/** The mark of Magpie: a circle, half filled. */
export function Logo({ size = 20 }: { size?: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 20 20" aria-hidden="true" className="shrink-0">
      <circle cx="10" cy="10" r="9" className="fill-ground stroke-ink" strokeWidth="2" />
      <path d="M10 1 A9 9 0 0 0 10 19 Z" className="fill-ink" />
    </svg>
  );
}

export function SearchIcon({ size = 18, stroke = 1.8 }: { size?: number; stroke?: number }) {
  return (
    <svg width={size} height={size} viewBox="0 0 18 18" aria-hidden="true" className="shrink-0">
      <circle cx="7.5" cy="7.5" r="5.75" fill="none" className="stroke-ink" strokeWidth={stroke} />
      <path d="M12 12 L16.5 16.5" className="stroke-ink" strokeWidth={stroke} strokeLinecap="round" />
    </svg>
  );
}

export function Chevron({ up = false, className = 'stroke-muted' }: { up?: boolean; className?: string }) {
  return (
    <svg width="10" height="10" viewBox="0 0 10 10" aria-hidden="true" className="shrink-0">
      <path d={up ? 'M2 6.5 L5 3.5 L8 6.5' : 'M2 3.5 L5 6.5 L8 3.5'} fill="none" className={className} strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  );
}

export function Cross({ className = 'stroke-chip-label' }: { className?: string }) {
  return (
    <svg width="10" height="10" viewBox="0 0 10 10" aria-hidden="true" className="shrink-0">
      <path d="M2.5 2.5 L7.5 7.5 M7.5 2.5 L2.5 7.5" className={className} strokeWidth="1.4" strokeLinecap="round" />
    </svg>
  );
}

/**
 * A text with the places of a search marked. `rs`: the ranges (from `lib/highlight`). `first`: the number of the
 * first hit of this text among all hits of the view (for "2 of 3"), and `current` the number of the hit to outline.
 */
export function Highlight({ text, rs, first = 0, current = -1 }: { text: string; rs: Range[]; first?: number; current?: number }) {
  if (!rs.length) return <>{text}</>;
  let n = first;
  return (
    <>
      {segments(text, rs).map((s, i) => {
        if (!s.hit) return <span key={i}>{s.text}</span>;
        const k = n++;
        return (
          <mark key={i} data-hit={k} data-current={k === current ? '' : undefined}>
            {s.text}
          </mark>
        );
      })}
    </>
  );
}

export function Problem({ error }: { error: unknown }) {
  const text = error instanceof ApiError ? `${error.status}: ${error.message}` : String((error as Error)?.message ?? error);
  return (
    <p role="alert" className="rounded-lg border border-fail/40 px-4 py-3 text-[13px] text-fail">
      {text}
    </p>
  );
}

export function Loading({ label = 'Loading…' }: { label?: string }) {
  return <p className="py-6 text-[13px] text-muted">{label}</p>;
}

export function Button({ children, onClick, disabled, title, strong = false }: { children: ReactNode; onClick?: () => void; disabled?: boolean; title?: string; strong?: boolean }) {
  return (
    <button
      type="button"
      onClick={onClick}
      disabled={disabled}
      title={title}
      className={`flex h-8 items-center rounded-lg border px-3 text-[13px] font-medium text-ink transition-colors hover:bg-press disabled:opacity-50 ${strong ? 'border-edge' : 'border-line-2'}`}
    >
      {children}
    </button>
  );
}

/** A button that copies a text to the clipboard and says for a moment what happened. */
export function CopyButton({ text, label, small = false }: { text: () => string; label: string; small?: boolean }) {
  const [said, setSaid] = useState<string | null>(null);
  const copy = async () => {
    try {
      await navigator.clipboard.writeText(text());
      setSaid('Copied');
    } catch {
      setSaid('Copy failed');
    }
    setTimeout(() => setSaid(null), 1200);
  };
  if (small) {
    return (
      <button type="button" onClick={copy} className="rounded px-1.5 text-[12px] text-muted hover:bg-press hover:text-ink">
        {said ?? label}
      </button>
    );
  }
  return <Button onClick={copy}>{said ?? label}</Button>;
}
