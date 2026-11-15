// P8: is SQLite slow on Q5/Q6/Q7 because of SQLite, or because the harness indexes were generic?
// Adds query-specific covering indexes to the small database and reruns the same SQL. Checks against truth.
import { DatabaseSync } from 'node:sqlite';
import fs from 'node:fs';
const profile = process.argv[2] ?? 'small';
const truth = JSON.parse(fs.readFileSync(`data/${profile}/truth.json`, 'utf8'));
const { AGG_FROM, Q5_USER, Q7_MODEL } = truth.params;
const db = new DatabaseSync(`bench/sqlite/.data/${profile}-fts5.db`);
const t0 = performance.now();
db.exec(`create index if not exists t_q5 on spans(spanType, userId, startedAt desc, traceId);
  create index if not exists t_q6 on spans(spanType, startedAt, model, inputTokens, outputTokens);
  create index if not exists t_q7a on spans(traceId) where spanType = 'tool_call' and error is not null;
  create index if not exists t_q7b on spans(spanType, model, traceId);
  create index if not exists t_q7c on spans(spanType, startedAt desc, traceId);
  analyze;`);
console.log('index build s', ((performance.now() - t0) / 1000).toFixed(1));
const same = (a, b) => JSON.stringify(a) === JSON.stringify(b);
const m = `from spans r where r.spanType = 'agent_run'
  and r.traceId in (select traceId from spans where spanType = 'tool_call' and error is not null)
  and r.traceId in (select traceId from spans where spanType = 'model_generation' and model = ?)`;
const Q = {
  Q5: () => same(db.prepare(`select traceId from spans where spanType = 'agent_run' and userId = ? order by startedAt desc, traceId limit 50`).all(Q5_USER).map(x => x.traceId), truth.q5_newest50),
  Q6: () => { const r = db.prepare(`select model, sum(inputTokens + outputTokens) n from spans where spanType = 'model_generation' and startedAt >= ? group by 1`).all(AGG_FROM);
    return r.length === 4 && r.every(x => truth.q6_tokens_by_model[x.model] === x.n); },
  Q7: () => db.prepare(`select count(*) n ${m}`).get(Q7_MODEL).n === truth.q7_traces &&
    same(db.prepare(`select r.traceId ${m} order by r.startedAt desc, r.traceId limit 50`).all(Q7_MODEL).map(x => x.traceId), truth.q7_newest50),
};
for (const [id, fn] of Object.entries(Q)) {
  const t = []; let ok = true;
  for (let i = 0; i < 8; i++) { const s = performance.now(); ok &&= fn(); t.push(performance.now() - s); }
  console.log(id, ok ? 'ok' : 'FAIL', 'cold', t[0].toFixed(2), 'warm_med', t.slice(1).sort((a, b) => a - b)[3].toFixed(2));
}
