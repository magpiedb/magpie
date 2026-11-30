// ANU-72 counts for docs/DESIGN-PIECES.md. Counts and bytes only, no times.
//   node --max-old-space-size=14000 cut.mjs <spans.ndjson> <out.json> [full-history]
// For each text (input, output) of each span: cut it into pieces under several rules, and count what is left when a
// piece is kept once inside a scope (trace+hour, trace, hour, day, store). Also: recipes (refs, runs), words, zstd
// bytes, the simple alternative (zstd with a long window over the text of one trace), and the fan-out of some words.
// The word rules are a short copy of the store's rules (ASCII letters and digits; Han and kana one word each; other
// non-ASCII bytes continue a word): close to the store's counts, not equal.
import fs from 'node:fs';
import zlib from 'node:zlib';
import crypto from 'node:crypto';

const [file, outFile, mode] = process.argv.slice(2);
const FULL = mode === 'full-history';
const INLINE = 256; // a text under this many bytes stays inline
const W = 8; // a piece that is not the last of its text has at least this many words
const HOUR = 3_600_000;

// ---- classes of bytes ----
const CLS = new Uint8Array(256); // 0 separator, 1 ASCII letter or digit, 2 backslash, 3 other non-ASCII, 4 lead byte of Han/kana
for (let c = 0; c < 256; c++) {
  if ((c >= 48 && c <= 57) || (c >= 65 && c <= 90) || (c >= 97 && c <= 122)) CLS[c] = 1;
  else if (c === 92) CLS[c] = 2;
  else if (c >= 0xe3 && c <= 0xe9) CLS[c] = 4;
  else if (c >= 128) CLS[c] = 3;
}
// A border between b[i-1] and b[i] that changes no word: after an ASCII separator that is not a backslash, or
// between two Han/kana characters.
function safe(b, i) {
  const p = b[i - 1];
  if (p < 128) return CLS[p] === 0;
  const q = b[i];
  return q >= 0xe3 && q <= 0xe9 && i >= 3 && b[i - 3] >= 0xe3 && b[i - 3] <= 0xe9;
}
// The same for a known piece put before b[i]: its last byte and the next byte must not join.
function joins(b, i) {
  const p = b[i - 1], q = b[i];
  if (p === 92) return true;
  const pw = CLS[p] === 1 || p >= 128, qw = CLS[q] === 1 || q >= 128;
  if (!(pw && qw)) return false;
  return !(q >= 0xe3 && q <= 0xe9 && i >= 3 && b[i - 3] >= 0xe3 && b[i - 3] <= 0xe9);
}

const GEAR = new Uint32Array(256);
{
  let s = 0x9e3779b9;
  for (let i = 0; i < 256; i++) {
    s = (s + 0x6d2b79f5) | 0;
    let t = Math.imul(s ^ (s >>> 15), 1 | s);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    GEAR[i] = (t ^ (t >>> 14)) >>> 0;
  }
}

// The end of the piece that starts at s. Returns [end, words].
function cutAt(b, s, n, cfg) {
  const shift = 32 - cfg.bits, min = cfg.min, max = cfg.max;
  let h = 0, tok = 0, prev = 0, trig = false, trigAt = 0;
  for (let i = s; i < n; i++) {
    const c = b[i];
    h = ((h << 1) + GEAR[c]) | 0;
    const cls = CLS[c];
    if (cls === 1) {
      if (prev !== 1 && prev !== 3) tok++;
      prev = 1;
    } else if (cls === 4) {
      tok++;
      prev = 4;
    } else if (cls === 3) {
      if ((c & 0xc0) !== 0x80) {
        if (prev !== 1 && prev !== 3) tok++;
        prev = 3;
      }
    } else prev = cls;
    const len = i - s + 1;
    if (!trig && ((len >= min && h >>> shift === 0) || len >= max)) (trig = true, trigAt = i);
    if (trig && tok >= W && i + 1 < n && safe(b, i + 1) && (!cfg.lineFirst || c === 10 || i - trigAt >= cfg.lineFirst)) return [i + 1, tok];
  }
  return [n, tok];
}

const md5 = (b, a, e) => crypto.createHash('md5').update(b.subarray(a, e)).digest('latin1');

// Words of b[a..e): [positions, different words, first word, last word].
const wordSet = new Set();
function wordsOf(b, a, e, watch) {
  wordSet.clear();
  let pos = 0, i = a, mask = 0, first = null, last = null;
  while (i < e) {
    const c = b[i], cls = CLS[c];
    if (cls === 4) {
      const w = b.latin1Slice(i, Math.min(i + 3, e));
      wordSet.add(w);
      pos++;
      i += 3;
      first ??= w;
      last = w;
    } else if (cls === 1 || cls === 3) {
      let j = i + 1;
      while (j < e) {
        const d = CLS[b[j]];
        if (d === 1 || d === 3) j++;
        else break;
      }
      const w = b.latin1Slice(i, j).toLowerCase();
      wordSet.add(w);
      pos++;
      i = j;
      first ??= w;
      last = w;
    } else i++;
  }
  if (watch) for (const [w, k] of watch) if (wordSet.has(w)) mask |= 1 << k;
  return [pos, wordSet.size, mask, first, last];
}

class Z {
  constructor(level, block, long) {
    Object.assign(this, { level, block, long, parts: [], size: 0, out: 0, n: 0 });
    this.params = { [zlib.constants.ZSTD_c_compressionLevel]: level };
    if (long) {
      this.params[zlib.constants.ZSTD_c_enableLongDistanceMatching] = 1;
      this.params[zlib.constants.ZSTD_c_windowLog] = long;
    }
  }
  add(buf) {
    this.parts.push(buf);
    this.size += buf.length;
    if (this.size > this.block) this.end();
  }
  end() {
    if (!this.size) return;
    this.out += zlib.zstdCompressSync(this.parts.length === 1 ? this.parts[0] : Buffer.concat(this.parts), { params: this.params }).length;
    this.n++;
    this.parts = [];
    this.size = 0;
  }
  report() {
    this.end();
    return { zstd_level: this.level, block_bytes: this.block, long_window_log: this.long || undefined, blocks: this.n, bytes: this.out };
  }
}

const scope = zs => ({ pieces: 0, bytes: 0, positions: 0, entries: 0, zstd: zs.map(([l, bl]) => new Z(l, bl)) });
const mk = (name, target, matchFirst, main) => ({
  name, target, bits: Math.log2(target), min: target / 4, max: target * 8, matchFirst, main,
  T: scope([]), TH: scope([[9, 1 << 20]]), H: scope([]), D: scope([]), S: scope([]),
  mapT: new Map(), mapTH: new Map(), tails: new Map(), setH: new Set(), setD: new Set(), mapS: new Map(),
  nextOrd: 0, refs: 0, runs: 0, recipes: 0, glue: 0, tailPieces: 0, matched: 0, biggest: 0,
});
const CFGS = [mk('1k', 1024, true, true), Object.assign(mk('1k-line128', 1024, true, false), {lineFirst: 128}), Object.assign(mk('1k-line512', 1024, true, false), {lineFirst: 512}), Object.assign(mk('512-line128', 512, true, false), {lineFirst: 128})];

// ---- the words to watch: ranks 1, 10, 100, 1000, 10000 of the first spans, and the benchmark needles ----
const watch = new Map();
const names = [];
function pickWatch(sample) {
  const freq = new Map();
  for (const t of sample) {
    const b = Buffer.from(t);
    wordsOf(b, 0, b.length, null);
    for (const w of wordSet) freq.set(w, (freq.get(w) ?? 0) + 1);
  }
  const sorted = [...freq.entries()].sort((x, y) => y[1] - x[1]);
  for (const r of [0, 9, 99, 999, 9999]) if (sorted[r]) add(sorted[r][0], `rank ${r + 1} of the first spans`);
  for (const w of ['zqrareword', 'zqcommonword', 'zqalpha', 'zqbeta', 'zqgamma']) add(w, 'benchmark needle');
  function add(w, why) {
    if (!watch.has(w)) {
      watch.set(w, names.length);
      names.push({ word: Buffer.from(w, 'latin1').toString('utf8'), why });
    }
  }
}
const K = () => new Array(names.length).fill(0);
let fan; // made after pickWatch

// ---- totals ----
const tot = { spans: 0, traces: 0, file_bytes: 0, text_bytes: 0, texts: 0, positions: 0, entries: 0, inline: {}, texts_with_pieces: 0, bytes_in_pieces: 0 };
for (const t of [256, 512, 1024, 4096]) tot.inline[t] = { texts: 0, bytes: 0 };
const simple = { blocks: [new Z(3, 16384)], perTrace: new Z(1, Infinity, 0), perTrace3: new Z(1, Infinity, 0) };

// per trace state of the main rule
let trace = { masks: [], uses: [], spans: 0, spanSeen: new Set() };

function piece(cfg, b, a, e, tok, hour, day, isTail, ords) {
  const h = md5(b, a, e), n = e - a;
  if (n > cfg.biggest) cfg.biggest = n;
  let counts = cfg.mapS.get(h), wo = null;
  const newS = counts === undefined;
  if (newS) {
    wo = wordsOf(b, a, e, cfg.main ? watch : null);
    counts = wo[0] * 1048576 + wo[1];
    cfg.mapS.set(h, counts);
  }
  const pos = Math.floor(counts / 1048576), ent = counts % 1048576;
  const add = (sc, zs) => {
    sc.pieces++;
    sc.bytes += n;
    sc.positions += pos;
    sc.entries += ent;
    if (zs) for (const z of sc.zstd) z.add(b.subarray(a, e));
  };
  if (newS) add(cfg.S, true);
  if (!cfg.mapT.has(h)) (cfg.mapT.set(h, 1), add(cfg.T));
  const kh = hour + h, kd = day + h;
  if (!cfg.setH.has(kh)) (cfg.setH.add(kh), add(cfg.H));
  if (!cfg.setD.has(kd)) (cfg.setD.add(kd), add(cfg.D));
  let ord = cfg.mapTH.get(kh);
  if (ord === undefined) {
    ord = cfg.nextOrd++;
    cfg.mapTH.set(kh, ord);
    add(cfg.TH, true);
    if (isTail && cfg.matchFirst && n >= 16) {
      // a piece that the end of a text made: the next text of the trace can start a piece at the same place
      const k = hour + b.latin1Slice(a, a + 16);
      let list = cfg.tails.get(k);
      if (!list) cfg.tails.set(k, (list = []));
      if (list.length < 8) list.push({ len: n, hash: h, tok });
    }
    if (cfg.main) {
      wo ??= wordsOf(b, a, e, watch);
      trace.masks[ord] = wo[2];
      trace.uses[ord] = 0;
      for (let k = 0; k < names.length; k++) if (wo[2] & (1 << k)) fan.pieces[k]++;
      const f = watch.get(wo[3]), l = watch.get(wo[4]);
      if (f !== undefined) fan.pieces_that_start_with[f]++;
      if (l !== undefined) fan.pieces_that_end_with[l]++;
    }
  }
  ords.push(ord);
  return ord;
}

function cutText(cfg, b, hour, day) {
  const n = b.length;
  // the end of the text with no word in it stays in the recipe (at most 256 bytes)
  let end = n;
  if (cfg.matchFirst) {
    while (end > 0 && n - end < 256 && (CLS[b[end - 1]] === 0 || CLS[b[end - 1]] === 2)) end--;
    if (end === 0 || n - end >= 256) end = n;
    cfg.glue += n - end;
  }
  const ords = [];
  let s = 0;
  while (s < end) {
    if (cfg.matchFirst && end - s >= 16) {
      const list = cfg.tails.get(hour + b.latin1Slice(s, s + 16));
      let hit = null;
      if (list) {
        for (const c of list) {
          const e = s + c.len;
          if (e > end || (hit && c.len <= hit.len)) continue;
          if (e < end && (c.tok < W || joins(b, e))) continue;
          if (md5(b, s, e) === c.hash) hit = c;
        }
      }
      if (hit) {
        cfg.matched++;
        ords.push(cfg.mapTH.get(hour + hit.hash));
        s += hit.len;
        continue;
      }
    }
    const [e, tok] = cutAt(b, s, end, cfg);
    if (e === end) cfg.tailPieces++;
    piece(cfg, b, s, e, tok, hour, day, e === end, ords);
    s = e;
  }
  cfg.recipes++;
  cfg.refs += ords.length;
  let runs = 0;
  for (let i = 0; i < ords.length; i++) if (i === 0 || ords[i] !== ords[i - 1] + 1) runs++;
  cfg.runs += runs;
  return ords;
}

function endTrace() {
  if (!tot.traces) return;
  simple.perTrace.end();
  simple.perTrace3.end();
  // fan-out of the watched words in this trace
  for (let k = 0; k < names.length; k++) {
    let any = false, uses = 0;
    for (let o = 0; o < trace.masks.length; o++) {
      if (trace.masks[o] & (1 << k)) {
        any = true;
        uses += trace.uses[o];
      }
    }
    if (any) {
      fan.traces[k]++;
      fan.spans_of_those_traces[k] += trace.spans;
      fan.uses_of_those_pieces[k] += uses;
    }
  }
  for (const cfg of CFGS) {
    cfg.mapT.clear();
    cfg.mapTH.clear();
    cfg.tails.clear();
    cfg.nextOrd = 0;
  }
  trace = { masks: [], uses: [], spans: 0, spanSeen: new Set() };
}

function span(v, context) {
  tot.spans++;
  trace.spans++;
  let input = v.input ?? '';
  const output = v.output ?? '';
  if (FULL && v.spanType === 'model_generation') {
    context.s += input;
    input = context.s;
    context.s += '\n' + output + '\n';
  }
  const hour = String(Math.floor(v.startedAt / HOUR)) + ':', day = String(Math.floor(v.startedAt / (24 * HOUR))) + ':';
  let spanMask = 0;
  trace.spanSeen.clear();
  for (const text of [input, output]) {
    if (!text) continue;
    const b = Buffer.from(text);
    tot.texts++;
    tot.text_bytes += b.length;
    for (const z of simple.blocks) z.add(b);
    simple.perTrace.add(b);
    simple.perTrace3.add(b);
    const wo = wordsOf(b, 0, b.length, null);
    tot.positions += wo[0];
    tot.entries += wo[1];
    for (const t of [256, 512, 1024, 4096]) if (b.length < t) (tot.inline[t].texts++, (tot.inline[t].bytes += b.length));
    if (b.length < INLINE) {
      for (const [w, k] of watch) if (wordSet.has(w)) spanMask |= 1 << k;
      continue;
    }
    tot.texts_with_pieces++;
    tot.bytes_in_pieces += b.length;
    for (const cfg of CFGS) {
      const ords = cutText(cfg, b, hour, day);
      if (cfg.main) {
        for (const o of ords) {
          spanMask |= trace.masks[o];
          if (!trace.spanSeen.has(o)) (trace.spanSeen.add(o), trace.uses[o]++);
        }
      }
    }
  }
  for (let k = 0; k < names.length; k++) if (spanMask & (1 << k)) fan.spans_today[k]++;
}

// ---- read the file line by line (bytes: a line ends at 0x0A only) ----
function* lines() {
  const fd = fs.openSync(file, 'r');
  const chunk = Buffer.allocUnsafe(64 << 20);
  let rest = null;
  for (;;) {
    const n = fs.readSync(fd, chunk, 0, chunk.length, null);
    if (n === 0) break;
    let buf = rest ? Buffer.concat([rest, chunk.subarray(0, n)]) : chunk.subarray(0, n);
    let from = 0;
    for (;;) {
      const nl = buf.indexOf(10, from);
      if (nl < 0) break;
      tot.file_bytes += nl - from + 1;
      yield buf.toString('utf8', from, nl);
      from = nl + 1;
    }
    rest = from < buf.length ? Buffer.from(buf.subarray(from)) : null;
  }
  if (rest) {
    tot.file_bytes += rest.length;
    yield rest.toString('utf8');
  }
}

const started = Date.now();
let cur = null, context = { s: '' }, head = [], picked = false;
function take(v) {
  if (v.traceId !== cur) {
    endTrace();
    cur = v.traceId;
    tot.traces++;
    context = { s: '' };
  }
  span(v, context);
}
for (const line of lines()) {
  if (!line) continue;
  const v = JSON.parse(line);
  if (!picked) {
    head.push(v);
    if (head.length < 3000) continue;
    flushHead();
    continue;
  }
  take(v);
  if (tot.spans % 50000 === 0) console.error(`${tot.spans} spans, ${(tot.text_bytes / 1e9).toFixed(2)} GB text`);
}
function flushHead() {
  pickWatch(head.flatMap(v => [v.input ?? '', v.output ?? '']).filter(Boolean));
  fan = { spans_today: K(), pieces: K(), pieces_that_start_with: K(), pieces_that_end_with: K(), traces: K(), spans_of_those_traces: K(), uses_of_those_pieces: K() };
  picked = true;
  for (const v of head) take(v);
  head = [];
}
if (!picked) flushHead();
endTrace();

const rep = sc => ({ pieces: sc.pieces, bytes: sc.bytes, share_of_text_in_pieces_that_is_a_repeat: +(1 - sc.bytes / tot.bytes_in_pieces).toFixed(4), positions: sc.positions, span_list_entries: sc.entries, after_zstd: sc.zstd.length ? sc.zstd.map(z => z.report()) : undefined });
const result = {
  what: 'ANU-72 counts (/tmp/anu72/cut.mjs). No store, no times. Text under 256 bytes is inline. Rules: a gear hash over 32 bytes, a cut where its top bits are zero, moved to the next border that changes no word, a piece that is not the last has 8 words or more; pieces from target/4 to target*8 bytes. `1k-plain`: only that. The others also (a) keep the end of a text that has no word in it (up to 256 bytes) in the recipe, and (b) start a text piece with a known piece of the same trace and hour when one that the end of an earlier text made fits there. Scopes: a piece is kept once per trace and hour (TH), per trace (T), per hour over all traces (H), per day (D), per store (S). Words: a short copy of the store rules.',
  file, full_history: FULL, seconds_not_a_result: Math.round((Date.now() - started) / 1000),
  ...tot,
  simple_alternative: {
    what: 'All text in file order (the spans of a trace are together in the file), compressed with zstd. blocks: each block alone, as the doc store does. per_trace: one zstd frame per trace, long-distance matching, window 128 MB.',
    blocks: simple.blocks.map(z => z.report()),
    per_trace_zstd9_long27: simple.perTrace.report(),
    per_trace_zstd3_long27: simple.perTrace3.report(),
  },
  rules: CFGS.map(c => ({
    rule: c.name, target_bytes: c.target, biggest_piece: c.biggest,
    recipes: c.recipes, refs: c.refs, runs: c.runs, end_bytes_kept_in_recipes: c.glue, pieces_made_by_the_end_of_a_text: c.tailPieces, pieces_found_by_their_start: c.matched,
    trace_and_hour: rep(c.TH), trace: rep(c.T), hour: rep(c.H), day: rep(c.D), store: rep(c.S),
  })),
  fan_out: { what: 'Rule 1k, scope trace and hour. For each word: spans that have it today (one list entry each); different pieces that have it; pieces whose first/last word it is; traces with such a piece; all spans of those traces; and the sum over those pieces of the spans that use them.', words: names, ...fan },
};
fs.writeFileSync(outFile, JSON.stringify(result, null, 2) + '\n');
console.log(JSON.stringify(result, null, 2));
