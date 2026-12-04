// The hit counters of Quickwit's two answer caches in GET /metrics (counter quickwit_cache_cache_hits_total with
// component_name "partial_request" and "predicate": quickwit-storage/src/metrics.rs at v0.9.3). Review M1: a counter
// that is missing, a failed or empty answer, or a value that is not a number is UNKNOWN, never 0 hits.
export const COMPONENTS = ['partial_request', 'predicate'];
export const cacheHits = (status, body) => {
  if (status !== 200 || typeof body !== 'string' || !body.trim()) return { hits: 'unknown', why: `GET /metrics answered ${status} with ${body ? body.length : 0} bytes` };
  const per = {};
  for (const l of body.split('\n')) {
    const m = /^quickwit_cache_cache_hits_total\{([^}]*)\}\s+(\S+)\s*$/.exec(l.trim());
    if (!m) continue;
    const c = /(?:^|,)component_name="([^"]*)"/.exec(m[1])?.[1];
    if (!COMPONENTS.includes(c)) continue;
    const v = Number(m[2]);
    if (!Number.isFinite(v) || v < 0) return { hits: 'unknown', why: `the hit counter of ${c} is not a count` };
    per[c] = (per[c] ?? 0) + v;
  }
  const missing = COMPONENTS.filter(c => !(c in per));
  if (missing.length) return { hits: 'unknown', why: `no hit counter for ${missing.join(', ')} in /metrics` };
  return { hits: COMPONENTS.reduce((n, c) => n + per[c], 0), per };
};
