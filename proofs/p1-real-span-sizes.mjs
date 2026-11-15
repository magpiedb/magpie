// P1: measure real Mastra span payload sizes from local DuckDB files. Read-only.
import { DuckDBInstance } from '@duckdb/node-api';
const files = process.argv.slice(2);
for (const f of files) {
  try {
    const db = await DuckDBInstance.create(f, { access_mode: 'READ_ONLY' });
    const c = await db.connect();
    const t = (await c.runAndReadAll(`select table_name from information_schema.tables`)).getRows().flat();
    if (!t.includes('span_events')) { console.log(f, 'no span_events; tables:', t.join(',')); continue; }
    const q = `with s as (select spanType, coalesce(length(input::varchar),0)+coalesce(length(output::varchar),0)
        +coalesce(length(attributes::varchar),0)+coalesce(length(metadata::varchar),0) as b, traceId from span_events where eventType<>'start')
      select count(*) n, count(distinct traceId) traces, round(avg(b)) avg, quantile_cont(b,0.5) p50, quantile_cont(b,0.9) p90,
        quantile_cont(b,0.99) p99, max(b) max, sum(b) total from s`;
    console.log(f, JSON.stringify((await c.runAndReadAll(q)).getRowObjectsJson()[0]));
    const q2 = `select spanType, count(*) n, quantile_cont(coalesce(length(input::varchar),0)+coalesce(length(output::varchar),0),0.5) p50,
        max(coalesce(length(input::varchar),0)+coalesce(length(output::varchar),0)) max from span_events where eventType<>'start' group by 1 order by 2 desc limit 8`;
    console.table((await c.runAndReadAll(q2)).getRowObjectsJson());
    const q3 = `select quantile_cont(n,0.5) spans_per_trace_p50, max(n) spans_per_trace_max, quantile_cont(b,0.5) trace_bytes_p50, max(b) trace_bytes_max from
      (select traceId, count(*) n, sum(coalesce(length(input::varchar),0)+coalesce(length(output::varchar),0)) b from span_events where eventType<>'start' group by 1)`;
    console.log(JSON.stringify((await c.runAndReadAll(q3)).getRowObjectsJson()[0]));
  } catch (e) { console.log(f, 'ERR', String(e).slice(0,160)); }
}
