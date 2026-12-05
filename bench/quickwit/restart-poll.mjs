// The poll of bench/quickwit/restart-probe.sh. After one `docker start`: when do readyz, the all-spans count (metadata) and the pool count (start time after all data)
// first succeed; how often did the count succeed while the pool count failed; did a cache or leaf counter move during the
// waits; does a real search succeed right after them. usage: node poll.mjs <base> <want>  (prints one JSON line)
const [base, want] = [process.argv[2], Number(process.argv[3])];
const AFTER = 4102444800;
const t0 = Date.now(), ms = () => Date.now() - t0;
const sleep = n => new Promise(r => setTimeout(r, n));
const post = async body => { try { const r = await fetch(`${base}/api/v1/spans/search`, { method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify(body) }); const t = await r.text(); let j = null; try { j = JSON.parse(t); } catch {} return { status: r.status, j, searcherErr: /no available searcher/.test(t) }; } catch { return { status: 0, j: null, searcherErr: false }; } };
const metrics = async () => { const t = await (await fetch(`${base}/metrics`)).text(); return Object.fromEntries(t.split('\n').filter(l => /^quickwit_(cache_cache_(hits|misses)_total|search_leaf_search_request_duration_seconds_count|storage_.*(object_count|get_slice))/.test(l)).map(l => { const i = l.lastIndexOf(' '); return [l.slice(0, i), Number(l.slice(i + 1))]; })); };
const moved = (a, b) => Object.keys({ ...a, ...b }).filter(k => (a[k] ?? 0) !== (b[k] ?? 0));
let tReady = null;
while (tReady === null && ms() < 120000) { try { if ((await fetch(`${base}/health/readyz`)).status === 200) tReady = ms(); } catch {} if (tReady === null) await sleep(20); }
const mA = await metrics();
let tPlain = null, tPool = null, plainOkPoolFail = 0, poolSearcherErr = 0, polls = 0;
while ((tPlain === null || tPool === null) && ms() < 120000) {
  polls++;
  const [p, f] = await Promise.all([post({ query: '*', max_hits: 0 }), post({ query: '*', max_hits: 0, start_timestamp: AFTER })]);
  const pOk = p.status === 200 && p.j?.num_hits === want, fOk = f.status === 200 && f.j?.num_hits === 0;
  if (pOk && tPlain === null) tPlain = ms();
  if (fOk && tPool === null) tPool = ms();
  if (pOk && !fOk) plainOkPoolFail++;
  if (f.searcherErr) poolSearcherErr++;
  if (tPlain === null || tPool === null) await sleep(50);
}
const mB = await metrics();
const leaf = await post({ query: 'spanType:llm_call', max_hits: 1 });
const mC = await metrics();
console.log(JSON.stringify({ t_ready_ms: tReady, t_plain_ms: tPlain, t_pool_ms: tPool, polls, plain_ok_pool_fail: plainOkPoolFail, pool_searcher_errors: poolSearcherErr,
  moved_during_waits: moved(mA, mB), leaf_status: leaf.status, leaf_searcher_error: leaf.searcherErr, moved_by_leaf: moved(mB, mC).length }));
