# Every question: each way it was asked, the SQL or the request, the time (median / p95)

Made by `bench/spurdb/report.py results/spurdb-2026-12-12 sql`.

## e/queries--magpie-s3--long.json

- One whole trace by id, GET /v1/traces/:id: right; warm 7.20 / 14.7 ms, 20 runs; cold 1,247 / 1,495 ms, 20 runs
  `["GET", "/v1/traces/565f577751e34cb11bb52442c267f974", null]`

- Count of the spans with a rare word, POST /v1/count: right; warm 0.17 / 0.21 ms, 20 runs; cold 3,146 / 3,873 ms, 20 runs
  `["POST", "/v1/count", {"filter": {"text": {"words": "zqrareword"}}}]`

- 50 newest spans with a common word, POST /v1/search: right; warm 2.93 / 3.09 ms, 20 runs; cold 543 / 606 ms, 20 runs
  `["POST", "/v1/search", {"filter": {"text": {"words": "zqcommonword"}}, "sort": "newest", "limit": 50}]`

- Count of an exact phrase, POST /v1/count: right; warm 0.48 / 0.53 ms, 20 runs; cold 3,739 / 4,267 ms, 20 runs
  `["POST", "/v1/count", {"filter": {"text": {"phrase": "zqalpha zqbeta zqgamma"}}}]`

- 50 newest traces of one user, POST /v1/traces/find: right; warm 2.38 / 2.51 ms, 20 runs; cold 223 / 247 ms, 20 runs
  `["POST", "/v1/traces/find", {"filter": {"userId": "user_7"}, "limit": 50}]`

- Tokens per model, last day, POST /v1/aggregate: right; warm 1.06 / 1.11 ms, 20 runs; cold 142 / 183 ms, 20 runs
  `["POST", "/v1/aggregate", {"filter": {"kind": "model_generation", "from": 1795910400000}, "groupBy": {"field": "model"}, "metrics": ["totalTokens"]}]`

- Traces: a tool failed and a given model ran, POST /v1/traces/find: right; warm 3.02 / 3.11 ms, 20 runs; cold 232 / 276 ms, 20 runs
  `["POST", "/v1/traces/find", {"anySpan": [{"kind": "tool_call", "hasError": true}, {"kind": "model_generation", "model": "claude-3-7-sonnet-20250219"}], "limit": 50}]`

- Count of tool calls with a common word, last day, POST /v1/count: right; warm 3.26 / 3.33 ms, 20 runs; cold 3,069 / 4,846 ms, 20 runs
  `["POST", "/v1/count", {"filter": {"text": {"words": "zqcommonword"}, "kind": "tool_call", "from": 1795910400000}}]`

## c/queries--spurdb-iceberg-local--long.json

- One whole trace by id, with the days of the trace: right; warm 204 / 280 ms, 20 runs; cold 270 / 331 ms, 20 runs
  `SELECT span_id, parent_span_id, name, type, user_id, provided_model_name, start_time, end_time, usage_input, usage_output, observation_level, input, output FROM traces WHERE trace_id = '565f577751e34cb11bb52442c267f974' AND start_time >= TIMESTAMP '2026-11-28 00:00:00' AND start_time < TIMESTAMP '2026-11-29 00:00:00'`

- One whole trace by id, no time filter: right; warm 249 / 300 ms, 20 runs; cold - / - ms, 0 runs
  `SELECT span_id, parent_span_id, name, type, user_id, provided_model_name, start_time, end_time, usage_input, usage_output, observation_level, input, output FROM traces WHERE trace_id = '565f577751e34cb11bb52442c267f974'`

- Count of the spans with a rare word, LIKE: right; warm 2,960 / 2,990 ms, 20 runs; cold 3,270 / 3,350 ms, 20 runs
  `SELECT count(*) AS n FROM traces WHERE (input LIKE '%zqrareword%' OR output LIKE '%zqrareword%')`

- Count of the spans with a rare word, whole word by a regular expression: right; warm 13,830 / 13,870 ms, 5 runs; cold - / - ms, 0 runs
  `SELECT count(*) AS n FROM traces WHERE (input ~ '\bzqrareword\b' OR output ~ '\bzqrareword\b')`

- 50 newest spans with a common word, LIKE, the last 24 hours: right; warm 500 / 510 ms, 20 runs; cold 640 / 650 ms, 20 runs
  `SELECT span_id AS id FROM traces WHERE (input LIKE '%zqcommonword%' OR output LIKE '%zqcommonword%') AND start_time >= TIMESTAMP '2026-11-30 00:04:37.686000' ORDER BY start_time DESC, span_id LIMIT 50`

- 50 newest spans with a common word, LIKE, no time filter: right; warm 530 / 540 ms, 20 runs; cold - / - ms, 0 runs
  `SELECT span_id AS id FROM traces WHERE (input LIKE '%zqcommonword%' OR output LIKE '%zqcommonword%') ORDER BY start_time DESC, span_id LIMIT 50`

- Count of an exact phrase, LIKE: right; warm 2,970 / 3,000 ms, 20 runs; cold 3,290 / 3,360 ms, 20 runs
  `SELECT count(*) AS n FROM traces WHERE (input LIKE '%zqalpha zqbeta zqgamma%' OR output LIKE '%zqalpha zqbeta zqgamma%')`

- 50 newest traces of one user, no time filter: right; warm 100.0 / 130 ms, 20 runs; cold 300 / 350 ms, 20 runs
  `SELECT trace_id AS id FROM traces WHERE user_id = 'user_7' AND is_app_root ORDER BY start_time DESC, trace_id LIMIT 50`

- Tokens per model, last day, the time filter of the question: right; warm 200 / 210 ms, 20 runs; cold 320 / 350 ms, 20 runs
  `SELECT provided_model_name AS m, CAST(sum(usage_input + usage_output) AS BIGINT) AS n FROM traces WHERE type = 'GENERATION' AND start_time >= TIMESTAMP '2026-11-29 00:00:00.000000' GROUP BY provided_model_name`

- Traces: a tool failed and a given model ran, one pass, grouped by trace: right; warm 180 / 190 ms, 20 runs; cold 380 / 410 ms, 20 runs
  `SELECT trace_id AS id, count(*) OVER () AS n FROM traces GROUP BY trace_id HAVING max(CASE WHEN type = 'TOOL' AND observation_level = 'ERROR' THEN 1 ELSE 0 END) = 1 AND max(CASE WHEN type = 'GENERATION' AND provided_model_name = 'claude-3-7-sonnet-20250219' THEN 1 ELSE 0 END) = 1 ORDER BY min(start_time) DESC, trace_id LIMIT 50`

- Traces: a tool failed and a given model ran, two lists of traces: right; warm 390 / 670 ms, 20 runs; cold - / - ms, 0 runs
  `SELECT trace_id AS id, count(*) OVER () AS n FROM traces WHERE is_app_root AND trace_id IN (SELECT trace_id FROM traces WHERE type = 'TOOL' AND observation_level = 'ERROR') AND trace_id IN (SELECT trace_id FROM traces WHERE type = 'GENERATION' AND provided_model_name = 'claude-3-7-sonnet-20250219') ORDER BY start_time DESC, trace_id LIMIT 50`

- Count of tool calls with a common word, last day, LIKE: right; warm 930 / 940 ms, 20 runs; cold 1,140 / 1,200 ms, 20 runs
  `SELECT count(*) AS n FROM traces WHERE (input LIKE '%zqcommonword%' OR output LIKE '%zqcommonword%') AND type = 'TOOL' AND start_time >= TIMESTAMP '2026-11-29 00:00:00.000000'`

## c/queries--spurdb-parquet-local--long.json

- One whole trace by id, with the days of the trace: right; warm 247 / 315 ms, 20 runs; cold 394 / 481 ms, 20 runs
  `SELECT span_id, parent_span_id, name, type, user_id, provided_model_name, start_time, end_time, usage_input, usage_output, observation_level, input, output FROM traces WHERE trace_id = '565f577751e34cb11bb52442c267f974' AND start_time >= TIMESTAMP '2026-11-28 00:00:00' AND start_time < TIMESTAMP '2026-11-29 00:00:00'`

- One whole trace by id, no time filter: right; warm 265 / 319 ms, 20 runs; cold - / - ms, 0 runs
  `SELECT span_id, parent_span_id, name, type, user_id, provided_model_name, start_time, end_time, usage_input, usage_output, observation_level, input, output FROM traces WHERE trace_id = '565f577751e34cb11bb52442c267f974'`

- Count of the spans with a rare word, LIKE: right; warm 2,970 / 2,980 ms, 20 runs; cold 3,270 / 3,360 ms, 20 runs
  `SELECT count(*) AS n FROM traces WHERE (input LIKE '%zqrareword%' OR output LIKE '%zqrareword%')`

- Count of the spans with a rare word, whole word by a regular expression: right; warm 13,740 / 13,760 ms, 5 runs; cold - / - ms, 0 runs
  `SELECT count(*) AS n FROM traces WHERE (input ~ '\bzqrareword\b' OR output ~ '\bzqrareword\b')`

- 50 newest spans with a common word, LIKE, the last 24 hours: right; warm 550 / 570 ms, 20 runs; cold 780 / 830 ms, 20 runs
  `SELECT span_id AS id FROM traces WHERE (input LIKE '%zqcommonword%' OR output LIKE '%zqcommonword%') AND start_time >= TIMESTAMP '2026-11-30 00:04:37.686000' ORDER BY start_time DESC, span_id LIMIT 50`

- 50 newest spans with a common word, LIKE, no time filter: right; warm 2,890 / 2,920 ms, 20 runs; cold - / - ms, 0 runs
  `SELECT span_id AS id FROM traces WHERE (input LIKE '%zqcommonword%' OR output LIKE '%zqcommonword%') ORDER BY start_time DESC, span_id LIMIT 50`

- Count of an exact phrase, LIKE: right; warm 3,000 / 3,090 ms, 20 runs; cold 3,210 / 3,300 ms, 20 runs
  `SELECT count(*) AS n FROM traces WHERE (input LIKE '%zqalpha zqbeta zqgamma%' OR output LIKE '%zqalpha zqbeta zqgamma%')`

- 50 newest traces of one user, no time filter: right; warm 130 / 140 ms, 20 runs; cold 280 / 340 ms, 20 runs
  `SELECT trace_id AS id FROM traces WHERE user_id = 'user_7' AND is_app_root ORDER BY start_time DESC, trace_id LIMIT 50`

- Tokens per model, last day, the time filter of the question: right; warm 240 / 260 ms, 20 runs; cold 380 / 450 ms, 20 runs
  `SELECT provided_model_name AS m, CAST(sum(usage_input + usage_output) AS BIGINT) AS n FROM traces WHERE type = 'GENERATION' AND start_time >= TIMESTAMP '2026-11-29 00:00:00.000000' GROUP BY provided_model_name`

- Traces: a tool failed and a given model ran, one pass, grouped by trace: right; warm 200 / 220 ms, 20 runs; cold 340 / 390 ms, 20 runs
  `SELECT trace_id AS id, count(*) OVER () AS n FROM traces GROUP BY trace_id HAVING max(CASE WHEN type = 'TOOL' AND observation_level = 'ERROR' THEN 1 ELSE 0 END) = 1 AND max(CASE WHEN type = 'GENERATION' AND provided_model_name = 'claude-3-7-sonnet-20250219' THEN 1 ELSE 0 END) = 1 ORDER BY min(start_time) DESC, trace_id LIMIT 50`

- Traces: a tool failed and a given model ran, two lists of traces: right; warm 430 / 710 ms, 20 runs; cold - / - ms, 0 runs
  `SELECT trace_id AS id, count(*) OVER () AS n FROM traces WHERE is_app_root AND trace_id IN (SELECT trace_id FROM traces WHERE type = 'TOOL' AND observation_level = 'ERROR') AND trace_id IN (SELECT trace_id FROM traces WHERE type = 'GENERATION' AND provided_model_name = 'claude-3-7-sonnet-20250219') ORDER BY start_time DESC, trace_id LIMIT 50`

- Count of tool calls with a common word, last day, LIKE: right; warm 950 / 990 ms, 20 runs; cold 1,180 / 1,230 ms, 20 runs
  `SELECT count(*) AS n FROM traces WHERE (input LIKE '%zqcommonword%' OR output LIKE '%zqcommonword%') AND type = 'TOOL' AND start_time >= TIMESTAMP '2026-11-29 00:00:00.000000'`

## j/queries--magpie-c8-local--long.json

- One whole trace by id, GET /v1/traces/:id: right; warm 7.00 / 13.0 ms, 20 runs; cold - / - ms, 0 runs
  `["GET", "/v1/traces/565f577751e34cb11bb52442c267f974", null]`

- Count of the spans with a rare word, POST /v1/count: right; warm 0.16 / 0.18 ms, 20 runs; cold - / - ms, 0 runs
  `["POST", "/v1/count", {"filter": {"text": {"words": "zqrareword"}}}]`

- 50 newest spans with a common word, POST /v1/search: right; warm 1.35 / 1.40 ms, 20 runs; cold - / - ms, 0 runs
  `["POST", "/v1/search", {"filter": {"text": {"words": "zqcommonword"}}, "sort": "newest", "limit": 50}]`

- Count of an exact phrase, POST /v1/count: right; warm 0.43 / 0.46 ms, 20 runs; cold - / - ms, 0 runs
  `["POST", "/v1/count", {"filter": {"text": {"phrase": "zqalpha zqbeta zqgamma"}}}]`

- 50 newest traces of one user, POST /v1/traces/find: right; warm 1.74 / 1.81 ms, 20 runs; cold - / - ms, 0 runs
  `["POST", "/v1/traces/find", {"filter": {"userId": "user_7"}, "limit": 50}]`

- Tokens per model, last day, POST /v1/aggregate: right; warm 0.37 / 0.42 ms, 20 runs; cold - / - ms, 0 runs
  `["POST", "/v1/aggregate", {"filter": {"kind": "model_generation", "from": 1795910400000}, "groupBy": {"field": "model"}, "metrics": ["totalTokens"]}]`

- Traces: a tool failed and a given model ran, POST /v1/traces/find: right; warm 1.53 / 1.58 ms, 20 runs; cold - / - ms, 0 runs
  `["POST", "/v1/traces/find", {"anySpan": [{"kind": "tool_call", "hasError": true}, {"kind": "model_generation", "model": "claude-3-7-sonnet-20250219"}], "limit": 50}]`

- Count of tool calls with a common word, last day, POST /v1/count: right; warm 2.74 / 2.78 ms, 20 runs; cold - / - ms, 0 runs
  `["POST", "/v1/count", {"filter": {"text": {"words": "zqcommonword"}, "kind": "tool_call", "from": 1795910400000}}]`

## j/queries--magpie-pieces-c8-local--long.json

- One whole trace by id, GET /v1/traces/:id: right; warm 6.50 / 15.7 ms, 20 runs; cold - / - ms, 0 runs
  `["GET", "/v1/traces/565f577751e34cb11bb52442c267f974", null]`

- Count of the spans with a rare word, POST /v1/count: right; warm 0.21 / 0.24 ms, 20 runs; cold - / - ms, 0 runs
  `["POST", "/v1/count", {"filter": {"text": {"words": "zqrareword"}}}]`

- 50 newest spans with a common word, POST /v1/search: right; warm 1.24 / 1.27 ms, 20 runs; cold - / - ms, 0 runs
  `["POST", "/v1/search", {"filter": {"text": {"words": "zqcommonword"}}, "sort": "newest", "limit": 50}]`

- Count of an exact phrase, POST /v1/count: right; warm 1.19 / 1.28 ms, 20 runs; cold - / - ms, 0 runs
  `["POST", "/v1/count", {"filter": {"text": {"phrase": "zqalpha zqbeta zqgamma"}}}]`

- 50 newest traces of one user, POST /v1/traces/find: right; warm 1.76 / 1.86 ms, 20 runs; cold - / - ms, 0 runs
  `["POST", "/v1/traces/find", {"filter": {"userId": "user_7"}, "limit": 50}]`

- Tokens per model, last day, POST /v1/aggregate: right; warm 0.32 / 0.38 ms, 20 runs; cold - / - ms, 0 runs
  `["POST", "/v1/aggregate", {"filter": {"kind": "model_generation", "from": 1795910400000}, "groupBy": {"field": "model"}, "metrics": ["totalTokens"]}]`

- Traces: a tool failed and a given model ran, POST /v1/traces/find: right; warm 1.54 / 1.58 ms, 20 runs; cold - / - ms, 0 runs
  `["POST", "/v1/traces/find", {"anySpan": [{"kind": "tool_call", "hasError": true}, {"kind": "model_generation", "model": "claude-3-7-sonnet-20250219"}], "limit": 50}]`

- Count of tool calls with a common word, last day, POST /v1/count: right; warm 2.83 / 2.86 ms, 20 runs; cold - / - ms, 0 runs
  `["POST", "/v1/count", {"filter": {"text": {"words": "zqcommonword"}, "kind": "tool_call", "from": 1795910400000}}]`

## j/queries--spurdb-iceberg-c8-local--long.json

- One whole trace by id, with the days of the trace: right; warm 260 / 401 ms, 20 runs; cold - / - ms, 0 runs
  `SELECT span_id, parent_span_id, name, type, user_id, provided_model_name, start_time, end_time, usage_input, usage_output, observation_level, input, output FROM traces WHERE trace_id = '565f577751e34cb11bb52442c267f974' AND start_time >= TIMESTAMP '2026-11-28 00:00:00' AND start_time < TIMESTAMP '2026-11-29 00:00:00'`

- One whole trace by id, no time filter: right; warm 309 / 422 ms, 20 runs; cold - / - ms, 0 runs
  `SELECT span_id, parent_span_id, name, type, user_id, provided_model_name, start_time, end_time, usage_input, usage_output, observation_level, input, output FROM traces WHERE trace_id = '565f577751e34cb11bb52442c267f974'`

- Count of the spans with a rare word, LIKE: right; warm 1,550 / 1,570 ms, 20 runs; cold - / - ms, 0 runs
  `SELECT count(*) AS n FROM traces WHERE (input LIKE '%zqrareword%' OR output LIKE '%zqrareword%')`

- Count of the spans with a rare word, whole word by a regular expression: right; warm 6,980 / 7,030 ms, 5 runs; cold - / - ms, 0 runs
  `SELECT count(*) AS n FROM traces WHERE (input ~ '\bzqrareword\b' OR output ~ '\bzqrareword\b')`

- 50 newest spans with a common word, LIKE, the last 24 hours: right; warm 320 / 330 ms, 20 runs; cold - / - ms, 0 runs
  `SELECT span_id AS id FROM traces WHERE (input LIKE '%zqcommonword%' OR output LIKE '%zqcommonword%') AND start_time >= TIMESTAMP '2026-11-30 00:04:37.686000' ORDER BY start_time DESC, span_id LIMIT 50`

- 50 newest spans with a common word, LIKE, no time filter: right; warm 530 / 530 ms, 20 runs; cold - / - ms, 0 runs
  `SELECT span_id AS id FROM traces WHERE (input LIKE '%zqcommonword%' OR output LIKE '%zqcommonword%') ORDER BY start_time DESC, span_id LIMIT 50`

- Count of an exact phrase, LIKE: right; warm 1,550 / 1,560 ms, 20 runs; cold - / - ms, 0 runs
  `SELECT count(*) AS n FROM traces WHERE (input LIKE '%zqalpha zqbeta zqgamma%' OR output LIKE '%zqalpha zqbeta zqgamma%')`

- 50 newest traces of one user, no time filter: right; warm 100.0 / 100.0 ms, 20 runs; cold - / - ms, 0 runs
  `SELECT trace_id AS id FROM traces WHERE user_id = 'user_7' AND is_app_root ORDER BY start_time DESC, trace_id LIMIT 50`

- Tokens per model, last day, the time filter of the question: right; warm 100.0 / 140 ms, 20 runs; cold - / - ms, 0 runs
  `SELECT provided_model_name AS m, CAST(sum(usage_input + usage_output) AS BIGINT) AS n FROM traces WHERE type = 'GENERATION' AND start_time >= TIMESTAMP '2026-11-29 00:00:00.000000' GROUP BY provided_model_name`

- Traces: a tool failed and a given model ran, one pass, grouped by trace: right; warm 150 / 160 ms, 20 runs; cold - / - ms, 0 runs
  `SELECT trace_id AS id, count(*) OVER () AS n FROM traces GROUP BY trace_id HAVING max(CASE WHEN type = 'TOOL' AND observation_level = 'ERROR' THEN 1 ELSE 0 END) = 1 AND max(CASE WHEN type = 'GENERATION' AND provided_model_name = 'claude-3-7-sonnet-20250219' THEN 1 ELSE 0 END) = 1 ORDER BY min(start_time) DESC, trace_id LIMIT 50`

- Traces: a tool failed and a given model ran, two lists of traces: right; warm 370 / 390 ms, 20 runs; cold - / - ms, 0 runs
  `SELECT trace_id AS id, count(*) OVER () AS n FROM traces WHERE is_app_root AND trace_id IN (SELECT trace_id FROM traces WHERE type = 'TOOL' AND observation_level = 'ERROR') AND trace_id IN (SELECT trace_id FROM traces WHERE type = 'GENERATION' AND provided_model_name = 'claude-3-7-sonnet-20250219') ORDER BY start_time DESC, trace_id LIMIT 50`

- Count of tool calls with a common word, last day, LIKE: right; warm 510 / 520 ms, 20 runs; cold - / - ms, 0 runs
  `SELECT count(*) AS n FROM traces WHERE (input LIKE '%zqcommonword%' OR output LIKE '%zqcommonword%') AND type = 'TOOL' AND start_time >= TIMESTAMP '2026-11-29 00:00:00.000000'`

## c/queries--magpie-local--long.json

- One whole trace by id, GET /v1/traces/:id: right; warm 7.67 / 12.6 ms, 20 runs; cold 26.1 / 31.2 ms, 20 runs
  `["GET", "/v1/traces/565f577751e34cb11bb52442c267f974", null]`

- Count of the spans with a rare word, POST /v1/count: right; warm 0.16 / 0.18 ms, 20 runs; cold 29.8 / 47.3 ms, 20 runs
  `["POST", "/v1/count", {"filter": {"text": {"words": "zqrareword"}}}]`

- 50 newest spans with a common word, POST /v1/search: right; warm 1.14 / 1.18 ms, 20 runs; cold 8.35 / 8.45 ms, 20 runs
  `["POST", "/v1/search", {"filter": {"text": {"words": "zqcommonword"}}, "sort": "newest", "limit": 50}]`

- Count of an exact phrase, POST /v1/count: right; warm 0.50 / 0.53 ms, 20 runs; cold 42.9 / 53.3 ms, 20 runs
  `["POST", "/v1/count", {"filter": {"text": {"phrase": "zqalpha zqbeta zqgamma"}}}]`

- 50 newest traces of one user, POST /v1/traces/find: right; warm 1.72 / 1.82 ms, 20 runs; cold 6.84 / 6.90 ms, 20 runs
  `["POST", "/v1/traces/find", {"filter": {"userId": "user_7"}, "limit": 50}]`

- Tokens per model, last day, POST /v1/aggregate: right; warm 0.33 / 0.36 ms, 20 runs; cold 2.22 / 2.34 ms, 20 runs
  `["POST", "/v1/aggregate", {"filter": {"kind": "model_generation", "from": 1795910400000}, "groupBy": {"field": "model"}, "metrics": ["totalTokens"]}]`

- Traces: a tool failed and a given model ran, POST /v1/traces/find: right; warm 1.55 / 1.59 ms, 20 runs; cold 3.91 / 3.97 ms, 20 runs
  `["POST", "/v1/traces/find", {"anySpan": [{"kind": "tool_call", "hasError": true}, {"kind": "model_generation", "model": "claude-3-7-sonnet-20250219"}], "limit": 50}]`

- Count of tool calls with a common word, last day, POST /v1/count: right; warm 1.87 / 1.89 ms, 20 runs; cold 54.8 / 54.9 ms, 20 runs
  `["POST", "/v1/count", {"filter": {"text": {"words": "zqcommonword"}, "kind": "tool_call", "from": 1795910400000}}]`

## c/queries--magpie-pieces-local--long.json

- One whole trace by id, GET /v1/traces/:id: right; warm 7.58 / 13.1 ms, 20 runs; cold 24.3 / 29.8 ms, 20 runs
  `["GET", "/v1/traces/565f577751e34cb11bb52442c267f974", null]`

- Count of the spans with a rare word, POST /v1/count: right; warm 0.19 / 0.23 ms, 20 runs; cold 125 / 125 ms, 20 runs
  `["POST", "/v1/count", {"filter": {"text": {"words": "zqrareword"}}}]`

- 50 newest spans with a common word, POST /v1/search: right; warm 1.36 / 1.39 ms, 20 runs; cold 13.5 / 19.0 ms, 20 runs
  `["POST", "/v1/search", {"filter": {"text": {"words": "zqcommonword"}}, "sort": "newest", "limit": 50}]`

- Count of an exact phrase, POST /v1/count: right; warm 1.09 / 1.15 ms, 20 runs; cold 393 / 394 ms, 20 runs
  `["POST", "/v1/count", {"filter": {"text": {"phrase": "zqalpha zqbeta zqgamma"}}}]`

- 50 newest traces of one user, POST /v1/traces/find: right; warm 1.59 / 1.68 ms, 20 runs; cold 7.23 / 7.28 ms, 20 runs
  `["POST", "/v1/traces/find", {"filter": {"userId": "user_7"}, "limit": 50}]`

- Tokens per model, last day, POST /v1/aggregate: right; warm 0.40 / 0.45 ms, 20 runs; cold 2.22 / 2.28 ms, 20 runs
  `["POST", "/v1/aggregate", {"filter": {"kind": "model_generation", "from": 1795910400000}, "groupBy": {"field": "model"}, "metrics": ["totalTokens"]}]`

- Traces: a tool failed and a given model ran, POST /v1/traces/find: right; warm 1.50 / 1.55 ms, 20 runs; cold 3.84 / 3.90 ms, 20 runs
  `["POST", "/v1/traces/find", {"anySpan": [{"kind": "tool_call", "hasError": true}, {"kind": "model_generation", "model": "claude-3-7-sonnet-20250219"}], "limit": 50}]`

- Count of tool calls with a common word, last day, POST /v1/count: right; warm 2.84 / 2.88 ms, 20 runs; cold 109 / 110 ms, 20 runs
  `["POST", "/v1/count", {"filter": {"text": {"words": "zqcommonword"}, "kind": "tool_call", "from": 1795910400000}}]`

## c/queries-latest--spurdb-iceberg-local--long.json

- One whole trace by id, with the days of the trace: right; warm 119 / 162 ms, 20 runs; cold - / - ms, 0 runs
  `SELECT span_id, parent_span_id, name, type, user_id, provided_model_name, start_time, end_time, usage_input, usage_output, observation_level, input, output FROM traces_latest WHERE trace_id = '565f577751e34cb11bb52442c267f974' AND start_time >= TIMESTAMP '2026-11-28 00:00:00' AND start_time < TIMESTAMP '2026-11-29 00:00:00'`

- One whole trace by id, no time filter: right; warm 170 / 187 ms, 20 runs; cold - / - ms, 0 runs
  `SELECT span_id, parent_span_id, name, type, user_id, provided_model_name, start_time, end_time, usage_input, usage_output, observation_level, input, output FROM traces_latest WHERE trace_id = '565f577751e34cb11bb52442c267f974'`

- Count of the spans with a rare word, LIKE: right; warm 14,810 / 16,150 ms, 20 runs; cold - / - ms, 0 runs
  `SELECT count(*) AS n FROM traces_latest WHERE (input LIKE '%zqrareword%' OR output LIKE '%zqrareword%')`

- Count of the spans with a rare word, whole word by a regular expression: FAIL: OperationalError: TIMEOUT: [FlightSQL] query exceeded the 60s limit (DeadlineExceeded; DoGet: endpoint 0: []); warm - / - ms, 0 runs; cold - / - ms, 0 runs
  `SELECT count(*) AS n FROM traces_latest WHERE (input ~ '\bzqrareword\b' OR output ~ '\bzqrareword\b')`

- 50 newest spans with a common word, LIKE, the last 24 hours: right; warm 1,060 / 1,150 ms, 20 runs; cold - / - ms, 0 runs
  `SELECT span_id AS id FROM traces_latest WHERE (input LIKE '%zqcommonword%' OR output LIKE '%zqcommonword%') AND start_time >= TIMESTAMP '2026-11-30 00:04:37.686000' ORDER BY start_time DESC, span_id LIMIT 50`

- 50 newest spans with a common word, LIKE, no time filter: right; warm 15,050 / 16,160 ms, 20 runs; cold - / - ms, 0 runs
  `SELECT span_id AS id FROM traces_latest WHERE (input LIKE '%zqcommonword%' OR output LIKE '%zqcommonword%') ORDER BY start_time DESC, span_id LIMIT 50`

- Count of an exact phrase, LIKE: right; warm 15,130 / 16,340 ms, 20 runs; cold - / - ms, 0 runs
  `SELECT count(*) AS n FROM traces_latest WHERE (input LIKE '%zqalpha zqbeta zqgamma%' OR output LIKE '%zqalpha zqbeta zqgamma%')`

- 50 newest traces of one user, no time filter: right; warm 730 / 750 ms, 20 runs; cold - / - ms, 0 runs
  `SELECT trace_id AS id FROM traces_latest WHERE user_id = 'user_7' AND is_app_root ORDER BY start_time DESC, trace_id LIMIT 50`

- Tokens per model, last day, the time filter of the question: right; warm 430 / 460 ms, 20 runs; cold - / - ms, 0 runs
  `SELECT provided_model_name AS m, CAST(sum(usage_input + usage_output) AS BIGINT) AS n FROM traces_latest WHERE type = 'GENERATION' AND start_time >= TIMESTAMP '2026-11-29 00:00:00.000000' GROUP BY provided_model_name`

- Traces: a tool failed and a given model ran, one pass, grouped by trace: right; warm 1,010 / 1,060 ms, 20 runs; cold - / - ms, 0 runs
  `SELECT trace_id AS id, count(*) OVER () AS n FROM traces_latest GROUP BY trace_id HAVING max(CASE WHEN type = 'TOOL' AND observation_level = 'ERROR' THEN 1 ELSE 0 END) = 1 AND max(CASE WHEN type = 'GENERATION' AND provided_model_name = 'claude-3-7-sonnet-20250219' THEN 1 ELSE 0 END) = 1 ORDER BY min(start_time) DESC, trace_id LIMIT 50`

- Traces: a tool failed and a given model ran, two lists of traces: right; warm 3,060 / 3,130 ms, 20 runs; cold - / - ms, 0 runs
  `SELECT trace_id AS id, count(*) OVER () AS n FROM traces_latest WHERE is_app_root AND trace_id IN (SELECT trace_id FROM traces_latest WHERE type = 'TOOL' AND observation_level = 'ERROR') AND trace_id IN (SELECT trace_id FROM traces_latest WHERE type = 'GENERATION' AND provided_model_name = 'claude-3-7-sonnet-20250219') ORDER BY start_time DESC, trace_id LIMIT 50`

- Count of tool calls with a common word, last day, LIKE: right; warm 2,200 / 2,270 ms, 20 runs; cold - / - ms, 0 runs
  `SELECT count(*) AS n FROM traces_latest WHERE (input LIKE '%zqcommonword%' OR output LIKE '%zqcommonword%') AND type = 'TOOL' AND start_time >= TIMESTAMP '2026-11-29 00:00:00.000000'`

## c/queries--magpie-t3-local--long.json

- One whole trace by id, GET /v1/traces/:id: right; warm 9.50 / 18.2 ms, 20 runs; cold 26.5 / 36.2 ms, 20 runs
  `["GET", "/v1/traces/565f577751e34cb11bb52442c267f974", null]`

- Count of the spans with a rare word, POST /v1/count: right; warm 0.16 / 0.21 ms, 20 runs; cold 24.2 / 38.3 ms, 20 runs
  `["POST", "/v1/count", {"filter": {"text": {"words": "zqrareword"}}}]`

- 50 newest spans with a common word, POST /v1/search: right; warm 1.26 / 1.32 ms, 20 runs; cold 9.84 / 10.0 ms, 20 runs
  `["POST", "/v1/search", {"filter": {"text": {"words": "zqcommonword"}}, "sort": "newest", "limit": 50}]`

- Count of an exact phrase, POST /v1/count: right; warm 0.45 / 0.47 ms, 20 runs; cold 35.3 / 35.4 ms, 20 runs
  `["POST", "/v1/count", {"filter": {"text": {"phrase": "zqalpha zqbeta zqgamma"}}}]`

- 50 newest traces of one user, POST /v1/traces/find: right; warm 1.58 / 1.65 ms, 20 runs; cold 6.03 / 6.07 ms, 20 runs
  `["POST", "/v1/traces/find", {"filter": {"userId": "user_7"}, "limit": 50}]`

- Tokens per model, last day, POST /v1/aggregate: right; warm 0.29 / 0.34 ms, 20 runs; cold 2.87 / 2.94 ms, 20 runs
  `["POST", "/v1/aggregate", {"filter": {"kind": "model_generation", "from": 1795910400000}, "groupBy": {"field": "model"}, "metrics": ["totalTokens"]}]`

- Traces: a tool failed and a given model ran, POST /v1/traces/find: right; warm 1.97 / 2.04 ms, 20 runs; cold 6.71 / 6.78 ms, 20 runs
  `["POST", "/v1/traces/find", {"anySpan": [{"kind": "tool_call", "hasError": true}, {"kind": "model_generation", "model": "claude-3-7-sonnet-20250219"}], "limit": 50}]`

- Count of tool calls with a common word, last day, POST /v1/count: right; warm 2.31 / 2.34 ms, 20 runs; cold 27.7 / 27.8 ms, 20 runs
  `["POST", "/v1/count", {"filter": {"text": {"words": "zqcommonword"}, "kind": "tool_call", "from": 1795910400000}}]`

## c/queries--magpie-pieces-t2-local--long.json

- One whole trace by id, GET /v1/traces/:id: right; warm 9.07 / 16.8 ms, 20 runs; cold 32.0 / 39.5 ms, 20 runs
  `["GET", "/v1/traces/565f577751e34cb11bb52442c267f974", null]`

- Count of the spans with a rare word, POST /v1/count: right; warm 0.22 / 0.27 ms, 20 runs; cold 108 / 164 ms, 20 runs
  `["POST", "/v1/count", {"filter": {"text": {"words": "zqrareword"}}}]`

- 50 newest spans with a common word, POST /v1/search: right; warm 1.28 / 1.34 ms, 20 runs; cold 12.8 / 12.9 ms, 20 runs
  `["POST", "/v1/search", {"filter": {"text": {"words": "zqcommonword"}}, "sort": "newest", "limit": 50}]`

- Count of an exact phrase, POST /v1/count: right; warm 1.21 / 1.28 ms, 20 runs; cold 433 / 433 ms, 20 runs
  `["POST", "/v1/count", {"filter": {"text": {"phrase": "zqalpha zqbeta zqgamma"}}}]`

- 50 newest traces of one user, POST /v1/traces/find: right; warm 1.56 / 1.60 ms, 20 runs; cold 7.62 / 8.77 ms, 20 runs
  `["POST", "/v1/traces/find", {"filter": {"userId": "user_7"}, "limit": 50}]`

- Tokens per model, last day, POST /v1/aggregate: right; warm 0.31 / 0.33 ms, 20 runs; cold 2.92 / 2.98 ms, 20 runs
  `["POST", "/v1/aggregate", {"filter": {"kind": "model_generation", "from": 1795910400000}, "groupBy": {"field": "model"}, "metrics": ["totalTokens"]}]`

- Traces: a tool failed and a given model ran, POST /v1/traces/find: right; warm 1.96 / 1.98 ms, 20 runs; cold 6.54 / 6.58 ms, 20 runs
  `["POST", "/v1/traces/find", {"anySpan": [{"kind": "tool_call", "hasError": true}, {"kind": "model_generation", "model": "claude-3-7-sonnet-20250219"}], "limit": 50}]`

- Count of tool calls with a common word, last day, POST /v1/count: right; warm 2.59 / 2.63 ms, 20 runs; cold 91.1 / 91.4 ms, 20 runs
  `["POST", "/v1/count", {"filter": {"text": {"words": "zqcommonword"}, "kind": "tool_call", "from": 1795910400000}}]`

## j/queries--spurdb-parquet-c8-local--long.json

- One whole trace by id, with the days of the trace: right; warm 305 / 390 ms, 20 runs; cold - / - ms, 0 runs
  `SELECT span_id, parent_span_id, name, type, user_id, provided_model_name, start_time, end_time, usage_input, usage_output, observation_level, input, output FROM traces WHERE trace_id = '565f577751e34cb11bb52442c267f974' AND start_time >= TIMESTAMP '2026-11-28 00:00:00' AND start_time < TIMESTAMP '2026-11-29 00:00:00'`

- One whole trace by id, no time filter: right; warm 336 / 410 ms, 20 runs; cold - / - ms, 0 runs
  `SELECT span_id, parent_span_id, name, type, user_id, provided_model_name, start_time, end_time, usage_input, usage_output, observation_level, input, output FROM traces WHERE trace_id = '565f577751e34cb11bb52442c267f974'`

- Count of the spans with a rare word, LIKE: right; warm 1,580 / 1,590 ms, 20 runs; cold - / - ms, 0 runs
  `SELECT count(*) AS n FROM traces WHERE (input LIKE '%zqrareword%' OR output LIKE '%zqrareword%')`

- Count of the spans with a rare word, whole word by a regular expression: right; warm 7,080 / 7,130 ms, 5 runs; cold - / - ms, 0 runs
  `SELECT count(*) AS n FROM traces WHERE (input ~ '\bzqrareword\b' OR output ~ '\bzqrareword\b')`

- 50 newest spans with a common word, LIKE, the last 24 hours: right; warm 370 / 390 ms, 20 runs; cold - / - ms, 0 runs
  `SELECT span_id AS id FROM traces WHERE (input LIKE '%zqcommonword%' OR output LIKE '%zqcommonword%') AND start_time >= TIMESTAMP '2026-11-30 00:04:37.686000' ORDER BY start_time DESC, span_id LIMIT 50`

- 50 newest spans with a common word, LIKE, no time filter: right; warm 1,580 / 1,610 ms, 20 runs; cold - / - ms, 0 runs
  `SELECT span_id AS id FROM traces WHERE (input LIKE '%zqcommonword%' OR output LIKE '%zqcommonword%') ORDER BY start_time DESC, span_id LIMIT 50`

- Count of an exact phrase, LIKE: right; warm 1,600 / 1,610 ms, 20 runs; cold - / - ms, 0 runs
  `SELECT count(*) AS n FROM traces WHERE (input LIKE '%zqalpha zqbeta zqgamma%' OR output LIKE '%zqalpha zqbeta zqgamma%')`

- 50 newest traces of one user, no time filter: right; warm 120 / 140 ms, 20 runs; cold - / - ms, 0 runs
  `SELECT trace_id AS id FROM traces WHERE user_id = 'user_7' AND is_app_root ORDER BY start_time DESC, trace_id LIMIT 50`

- Tokens per model, last day, the time filter of the question: right; warm 180 / 180 ms, 20 runs; cold - / - ms, 0 runs
  `SELECT provided_model_name AS m, CAST(sum(usage_input + usage_output) AS BIGINT) AS n FROM traces WHERE type = 'GENERATION' AND start_time >= TIMESTAMP '2026-11-29 00:00:00.000000' GROUP BY provided_model_name`

- Traces: a tool failed and a given model ran, one pass, grouped by trace: right; warm 140 / 180 ms, 20 runs; cold - / - ms, 0 runs
  `SELECT trace_id AS id, count(*) OVER () AS n FROM traces GROUP BY trace_id HAVING max(CASE WHEN type = 'TOOL' AND observation_level = 'ERROR' THEN 1 ELSE 0 END) = 1 AND max(CASE WHEN type = 'GENERATION' AND provided_model_name = 'claude-3-7-sonnet-20250219' THEN 1 ELSE 0 END) = 1 ORDER BY min(start_time) DESC, trace_id LIMIT 50`

- Traces: a tool failed and a given model ran, two lists of traces: right; warm 390 / 400 ms, 20 runs; cold - / - ms, 0 runs
  `SELECT trace_id AS id, count(*) OVER () AS n FROM traces WHERE is_app_root AND trace_id IN (SELECT trace_id FROM traces WHERE type = 'TOOL' AND observation_level = 'ERROR') AND trace_id IN (SELECT trace_id FROM traces WHERE type = 'GENERATION' AND provided_model_name = 'claude-3-7-sonnet-20250219') ORDER BY start_time DESC, trace_id LIMIT 50`

- Count of tool calls with a common word, last day, LIKE: right; warm 560 / 570 ms, 20 runs; cold - / - ms, 0 runs
  `SELECT count(*) AS n FROM traces WHERE (input LIKE '%zqcommonword%' OR output LIKE '%zqcommonword%') AND type = 'TOOL' AND start_time >= TIMESTAMP '2026-11-29 00:00:00.000000'`

## j/queries--spurdb-iceberg-s3--long.json

- One whole trace by id, with the days of the trace: right; warm 249 / 290 ms, 20 runs; cold 911 / 1,182 ms, 20 runs
  `SELECT span_id, parent_span_id, name, type, user_id, provided_model_name, start_time, end_time, usage_input, usage_output, observation_level, input, output FROM traces WHERE trace_id = '565f577751e34cb11bb52442c267f974' AND start_time >= TIMESTAMP '2026-11-28 00:00:00' AND start_time < TIMESTAMP '2026-11-29 00:00:00'`

- One whole trace by id, no time filter: right; warm 273 / 322 ms, 20 runs; cold - / - ms, 0 runs
  `SELECT span_id, parent_span_id, name, type, user_id, provided_model_name, start_time, end_time, usage_input, usage_output, observation_level, input, output FROM traces WHERE trace_id = '565f577751e34cb11bb52442c267f974'`

- Count of the spans with a rare word, LIKE: right; warm 3,410 / 3,530 ms, 20 runs; cold 6,800 / 7,150 ms, 20 runs
  `SELECT count(*) AS n FROM traces WHERE (input LIKE '%zqrareword%' OR output LIKE '%zqrareword%')`

- Count of the spans with a rare word, whole word by a regular expression: right; warm 14,360 / 14,760 ms, 5 runs; cold - / - ms, 0 runs
  `SELECT count(*) AS n FROM traces WHERE (input ~ '\bzqrareword\b' OR output ~ '\bzqrareword\b')`

- 50 newest spans with a common word, LIKE, the last 24 hours: right; warm 540 / 550 ms, 20 runs; cold 1,230 / 1,680 ms, 20 runs
  `SELECT span_id AS id FROM traces WHERE (input LIKE '%zqcommonword%' OR output LIKE '%zqcommonword%') AND start_time >= TIMESTAMP '2026-11-30 00:04:37.686000' ORDER BY start_time DESC, span_id LIMIT 50`

- 50 newest spans with a common word, LIKE, no time filter: right; warm 550 / 580 ms, 20 runs; cold - / - ms, 0 runs
  `SELECT span_id AS id FROM traces WHERE (input LIKE '%zqcommonword%' OR output LIKE '%zqcommonword%') ORDER BY start_time DESC, span_id LIMIT 50`

- Count of an exact phrase, LIKE: right; warm 3,430 / 3,530 ms, 20 runs; cold 6,839 / 7,120 ms, 20 runs
  `SELECT count(*) AS n FROM traces WHERE (input LIKE '%zqalpha zqbeta zqgamma%' OR output LIKE '%zqalpha zqbeta zqgamma%')`

- 50 newest traces of one user, no time filter: right; warm 150 / 160 ms, 20 runs; cold 930 / 1,120 ms, 20 runs
  `SELECT trace_id AS id FROM traces WHERE user_id = 'user_7' AND is_app_root ORDER BY start_time DESC, trace_id LIMIT 50`

- Tokens per model, last day, the time filter of the question: right; warm 210 / 220 ms, 20 runs; cold 520 / 570 ms, 20 runs
  `SELECT provided_model_name AS m, CAST(sum(usage_input + usage_output) AS BIGINT) AS n FROM traces WHERE type = 'GENERATION' AND start_time >= TIMESTAMP '2026-11-29 00:00:00.000000' GROUP BY provided_model_name`

- Traces: a tool failed and a given model ran, one pass, grouped by trace: right; warm 200 / 220 ms, 20 runs; cold 1,080 / 1,350 ms, 20 runs
  `SELECT trace_id AS id, count(*) OVER () AS n FROM traces GROUP BY trace_id HAVING max(CASE WHEN type = 'TOOL' AND observation_level = 'ERROR' THEN 1 ELSE 0 END) = 1 AND max(CASE WHEN type = 'GENERATION' AND provided_model_name = 'claude-3-7-sonnet-20250219' THEN 1 ELSE 0 END) = 1 ORDER BY min(start_time) DESC, trace_id LIMIT 50`

- Traces: a tool failed and a given model ran, two lists of traces: right; warm 420 / 590 ms, 20 runs; cold - / - ms, 0 runs
  `SELECT trace_id AS id, count(*) OVER () AS n FROM traces WHERE is_app_root AND trace_id IN (SELECT trace_id FROM traces WHERE type = 'TOOL' AND observation_level = 'ERROR') AND trace_id IN (SELECT trace_id FROM traces WHERE type = 'GENERATION' AND provided_model_name = 'claude-3-7-sonnet-20250219') ORDER BY start_time DESC, trace_id LIMIT 50`

- Count of tool calls with a common word, last day, LIKE: right; warm 980 / 1,070 ms, 20 runs; cold 1,950 / 2,090 ms, 20 runs
  `SELECT count(*) AS n FROM traces WHERE (input LIKE '%zqcommonword%' OR output LIKE '%zqcommonword%') AND type = 'TOOL' AND start_time >= TIMESTAMP '2026-11-29 00:00:00.000000'`

## c/queries-compacted--spurdb-iceberg-local--long.json

- One whole trace by id, with the days of the trace: right; warm 464 / 588 ms, 20 runs; cold 561 / 741 ms, 20 runs
  `SELECT span_id, parent_span_id, name, type, user_id, provided_model_name, start_time, end_time, usage_input, usage_output, observation_level, input, output FROM traces WHERE trace_id = '565f577751e34cb11bb52442c267f974' AND start_time >= TIMESTAMP '2026-11-28 00:00:00' AND start_time < TIMESTAMP '2026-11-29 00:00:00'`

- One whole trace by id, no time filter: right; warm 479 / 629 ms, 20 runs; cold - / - ms, 0 runs
  `SELECT span_id, parent_span_id, name, type, user_id, provided_model_name, start_time, end_time, usage_input, usage_output, observation_level, input, output FROM traces WHERE trace_id = '565f577751e34cb11bb52442c267f974'`

- Count of the spans with a rare word, LIKE: right; warm 9,910 / 9,930 ms, 20 runs; cold 10,220 / 10,260 ms, 20 runs
  `SELECT count(*) AS n FROM traces WHERE (input LIKE '%zqrareword%' OR output LIKE '%zqrareword%')`

- Count of the spans with a rare word, whole word by a regular expression: right; warm 21,200 / 21,230 ms, 5 runs; cold - / - ms, 0 runs
  `SELECT count(*) AS n FROM traces WHERE (input ~ '\bzqrareword\b' OR output ~ '\bzqrareword\b')`

- 50 newest spans with a common word, LIKE, the last 24 hours: right; warm 1,640 / 1,650 ms, 20 runs; cold 1,830 / 1,870 ms, 20 runs
  `SELECT span_id AS id FROM traces WHERE (input LIKE '%zqcommonword%' OR output LIKE '%zqcommonword%') AND start_time >= TIMESTAMP '2026-11-30 00:04:37.686000' ORDER BY start_time DESC, span_id LIMIT 50`

- 50 newest spans with a common word, LIKE, no time filter: right; warm 2,390 / 2,450 ms, 20 runs; cold - / - ms, 0 runs
  `SELECT span_id AS id FROM traces WHERE (input LIKE '%zqcommonword%' OR output LIKE '%zqcommonword%') ORDER BY start_time DESC, span_id LIMIT 50`

- Count of an exact phrase, LIKE: right; warm 9,920 / 9,990 ms, 20 runs; cold 10,210 / 10,250 ms, 20 runs
  `SELECT count(*) AS n FROM traces WHERE (input LIKE '%zqalpha zqbeta zqgamma%' OR output LIKE '%zqalpha zqbeta zqgamma%')`

- 50 newest traces of one user, no time filter: right; warm 110 / 130 ms, 20 runs; cold 190 / 200 ms, 20 runs
  `SELECT trace_id AS id FROM traces WHERE user_id = 'user_7' AND is_app_root ORDER BY start_time DESC, trace_id LIMIT 50`

- Tokens per model, last day, the time filter of the question: right; warm 220 / 220 ms, 20 runs; cold 280 / 280 ms, 20 runs
  `SELECT provided_model_name AS m, CAST(sum(usage_input + usage_output) AS BIGINT) AS n FROM traces WHERE type = 'GENERATION' AND start_time >= TIMESTAMP '2026-11-29 00:00:00.000000' GROUP BY provided_model_name`

- Traces: a tool failed and a given model ran, one pass, grouped by trace: right; warm 190 / 200 ms, 20 runs; cold 250 / 260 ms, 20 runs
  `SELECT trace_id AS id, count(*) OVER () AS n FROM traces GROUP BY trace_id HAVING max(CASE WHEN type = 'TOOL' AND observation_level = 'ERROR' THEN 1 ELSE 0 END) = 1 AND max(CASE WHEN type = 'GENERATION' AND provided_model_name = 'claude-3-7-sonnet-20250219' THEN 1 ELSE 0 END) = 1 ORDER BY min(start_time) DESC, trace_id LIMIT 50`

- Traces: a tool failed and a given model ran, two lists of traces: right; warm 390 / 400 ms, 20 runs; cold - / - ms, 0 runs
  `SELECT trace_id AS id, count(*) OVER () AS n FROM traces WHERE is_app_root AND trace_id IN (SELECT trace_id FROM traces WHERE type = 'TOOL' AND observation_level = 'ERROR') AND trace_id IN (SELECT trace_id FROM traces WHERE type = 'GENERATION' AND provided_model_name = 'claude-3-7-sonnet-20250219') ORDER BY start_time DESC, trace_id LIMIT 50`

- Count of tool calls with a common word, last day, LIKE: right; warm 3,130 / 3,160 ms, 20 runs; cold 3,440 / 3,480 ms, 20 runs
  `SELECT count(*) AS n FROM traces WHERE (input LIKE '%zqcommonword%' OR output LIKE '%zqcommonword%') AND type = 'TOOL' AND start_time >= TIMESTAMP '2026-11-29 00:00:00.000000'`

## j/queries--magpie-s3--long.json

- One whole trace by id, GET /v1/traces/:id: right; warm 6.80 / 14.9 ms, 20 runs; cold 1,279 / 1,548 ms, 20 runs
  `["GET", "/v1/traces/565f577751e34cb11bb52442c267f974", null]`

- Count of the spans with a rare word, POST /v1/count: right; warm 0.17 / 0.19 ms, 20 runs; cold 3,202 / 4,235 ms, 20 runs
  `["POST", "/v1/count", {"filter": {"text": {"words": "zqrareword"}}}]`

- 50 newest spans with a common word, POST /v1/search: right; warm 2.95 / 3.06 ms, 20 runs; cold 565 / 684 ms, 20 runs
  `["POST", "/v1/search", {"filter": {"text": {"words": "zqcommonword"}}, "sort": "newest", "limit": 50}]`

- Count of an exact phrase, POST /v1/count: right; warm 0.49 / 0.54 ms, 20 runs; cold 3,673 / 4,121 ms, 20 runs
  `["POST", "/v1/count", {"filter": {"text": {"phrase": "zqalpha zqbeta zqgamma"}}}]`

- 50 newest traces of one user, POST /v1/traces/find: right; warm 2.46 / 2.60 ms, 20 runs; cold 217 / 267 ms, 20 runs
  `["POST", "/v1/traces/find", {"filter": {"userId": "user_7"}, "limit": 50}]`

- Tokens per model, last day, POST /v1/aggregate: right; warm 1.04 / 1.10 ms, 20 runs; cold 157 / 210 ms, 20 runs
  `["POST", "/v1/aggregate", {"filter": {"kind": "model_generation", "from": 1795910400000}, "groupBy": {"field": "model"}, "metrics": ["totalTokens"]}]`

- Traces: a tool failed and a given model ran, POST /v1/traces/find: right; warm 3.10 / 3.17 ms, 20 runs; cold 226 / 278 ms, 20 runs
  `["POST", "/v1/traces/find", {"anySpan": [{"kind": "tool_call", "hasError": true}, {"kind": "model_generation", "model": "claude-3-7-sonnet-20250219"}], "limit": 50}]`

- Count of tool calls with a common word, last day, POST /v1/count: right; warm 3.26 / 3.34 ms, 20 runs; cold 3,060 / 3,368 ms, 20 runs
  `["POST", "/v1/count", {"filter": {"text": {"words": "zqcommonword"}, "kind": "tool_call", "from": 1795910400000}}]`

## c/queries-sorted--spurdb-iceberg-local--long.json

- One whole trace by id, with the days of the trace: right; warm 199 / 206 ms, 20 runs; cold 206 / 260 ms, 20 runs
  `SELECT span_id, parent_span_id, name, type, user_id, provided_model_name, start_time, end_time, usage_input, usage_output, observation_level, input, output FROM traces WHERE trace_id = '565f577751e34cb11bb52442c267f974' AND start_time >= TIMESTAMP '2026-11-28 00:00:00' AND start_time < TIMESTAMP '2026-11-29 00:00:00'`

- One whole trace by id, no time filter: right; warm 200 / 209 ms, 20 runs; cold - / - ms, 0 runs
  `SELECT span_id, parent_span_id, name, type, user_id, provided_model_name, start_time, end_time, usage_input, usage_output, observation_level, input, output FROM traces WHERE trace_id = '565f577751e34cb11bb52442c267f974'`

- 50 newest traces of one user, no time filter: right; warm 110 / 110 ms, 20 runs; cold 170 / 180 ms, 20 runs
  `SELECT trace_id AS id FROM traces WHERE user_id = 'user_7' AND is_app_root ORDER BY start_time DESC, trace_id LIMIT 50`

- Tokens per model, last day, the time filter of the question: right; warm 220 / 220 ms, 20 runs; cold 270 / 270 ms, 20 runs
  `SELECT provided_model_name AS m, CAST(sum(usage_input + usage_output) AS BIGINT) AS n FROM traces WHERE type = 'GENERATION' AND start_time >= TIMESTAMP '2026-11-29 00:00:00.000000' GROUP BY provided_model_name`

- Traces: a tool failed and a given model ran, one pass, grouped by trace: right; warm 160 / 160 ms, 20 runs; cold 210 / 220 ms, 20 runs
  `SELECT trace_id AS id, count(*) OVER () AS n FROM traces GROUP BY trace_id HAVING max(CASE WHEN type = 'TOOL' AND observation_level = 'ERROR' THEN 1 ELSE 0 END) = 1 AND max(CASE WHEN type = 'GENERATION' AND provided_model_name = 'claude-3-7-sonnet-20250219' THEN 1 ELSE 0 END) = 1 ORDER BY min(start_time) DESC, trace_id LIMIT 50`

- Traces: a tool failed and a given model ran, two lists of traces: right; warm 260 / 270 ms, 20 runs; cold - / - ms, 0 runs
  `SELECT trace_id AS id, count(*) OVER () AS n FROM traces WHERE is_app_root AND trace_id IN (SELECT trace_id FROM traces WHERE type = 'TOOL' AND observation_level = 'ERROR') AND trace_id IN (SELECT trace_id FROM traces WHERE type = 'GENERATION' AND provided_model_name = 'claude-3-7-sonnet-20250219') ORDER BY start_time DESC, trace_id LIMIT 50`

## c/queries--spurdb-iceberg-local--swe.json

- One whole trace by id, with the days of the trace: right; warm 131 / 166 ms, 20 runs; cold 161 / 190 ms, 20 runs
  `SELECT span_id, parent_span_id, name, type, user_id, provided_model_name, start_time, end_time, usage_input, usage_output, observation_level, input, output FROM traces WHERE trace_id = '543364f6c6cbe404ffa9fea15d96f94f' AND start_time >= TIMESTAMP '2026-10-08 00:00:00' AND start_time < TIMESTAMP '2026-10-09 00:00:00'`

- One whole trace by id, no time filter: right; warm 201 / 210 ms, 20 runs; cold - / - ms, 0 runs
  `SELECT span_id, parent_span_id, name, type, user_id, provided_model_name, start_time, end_time, usage_input, usage_output, observation_level, input, output FROM traces WHERE trace_id = '543364f6c6cbe404ffa9fea15d96f94f'`

- Count of the spans with a rare word, LIKE: right; warm 390 / 410 ms, 20 runs; cold 600 / 680 ms, 20 runs
  `SELECT count(*) AS n FROM traces WHERE (input LIKE '%zqrareword%' OR output LIKE '%zqrareword%')`

- Count of the spans with a rare word, whole word by a regular expression: right; warm 1,290 / 1,310 ms, 5 runs; cold - / - ms, 0 runs
  `SELECT count(*) AS n FROM traces WHERE (input ~ '\bzqrareword\b' OR output ~ '\bzqrareword\b')`

- 50 newest spans with a common word, LIKE, the last 24 hours: right; warm 50.0 / 100.0 ms, 20 runs; cold 110 / 120 ms, 20 runs
  `SELECT span_id AS id FROM traces WHERE (input LIKE '%zqcommonword%' OR output LIKE '%zqcommonword%') AND start_time >= TIMESTAMP '2026-10-30 23:49:15.447000' ORDER BY start_time DESC, span_id LIMIT 50`

- 50 newest spans with a common word, LIKE, no time filter: right; warm 410 / 420 ms, 20 runs; cold - / - ms, 0 runs
  `SELECT span_id AS id FROM traces WHERE (input LIKE '%zqcommonword%' OR output LIKE '%zqcommonword%') ORDER BY start_time DESC, span_id LIMIT 50`

- Count of an exact phrase, LIKE: right; warm 400 / 410 ms, 20 runs; cold 629 / 680 ms, 20 runs
  `SELECT count(*) AS n FROM traces WHERE (input LIKE '%zqalpha zqbeta zqgamma%' OR output LIKE '%zqalpha zqbeta zqgamma%')`

- 50 newest traces of one user, no time filter: right; warm 100.0 / 120 ms, 20 runs; cold 310 / 350 ms, 20 runs
  `SELECT trace_id AS id FROM traces WHERE user_id = 'user_7' AND is_app_root ORDER BY start_time DESC, trace_id LIMIT 50`

- Tokens per model, last day, the time filter of the question: right; warm 50.0 / 69.9 ms, 20 runs; cold 110 / 120 ms, 20 runs
  `SELECT provided_model_name AS m, CAST(sum(usage_input + usage_output) AS BIGINT) AS n FROM traces WHERE type = 'GENERATION' AND start_time >= TIMESTAMP '2026-10-25 00:00:00.000000' GROUP BY provided_model_name`

- Traces: a tool failed and a given model ran, one pass, grouped by trace: right; warm 100 / 150 ms, 20 runs; cold 330 / 370 ms, 20 runs
  `SELECT trace_id AS id, count(*) OVER () AS n FROM traces GROUP BY trace_id HAVING max(CASE WHEN type = 'TOOL' AND observation_level = 'ERROR' THEN 1 ELSE 0 END) = 1 AND max(CASE WHEN type = 'GENERATION' AND provided_model_name = 'claude-3-7-sonnet-20250219' THEN 1 ELSE 0 END) = 1 ORDER BY min(start_time) DESC, trace_id LIMIT 50`

- Traces: a tool failed and a given model ran, two lists of traces: right; warm 340 / 600 ms, 20 runs; cold - / - ms, 0 runs
  `SELECT trace_id AS id, count(*) OVER () AS n FROM traces WHERE is_app_root AND trace_id IN (SELECT trace_id FROM traces WHERE type = 'TOOL' AND observation_level = 'ERROR') AND trace_id IN (SELECT trace_id FROM traces WHERE type = 'GENERATION' AND provided_model_name = 'claude-3-7-sonnet-20250219') ORDER BY start_time DESC, trace_id LIMIT 50`

- Count of tool calls with a common word, last day, LIKE: right; warm 150 / 150 ms, 20 runs; cold 200 / 220 ms, 20 runs
  `SELECT count(*) AS n FROM traces WHERE (input LIKE '%zqcommonword%' OR output LIKE '%zqcommonword%') AND type = 'TOOL' AND start_time >= TIMESTAMP '2026-10-25 00:00:00.000000'`

## c/queries--spurdb-parquet-local--swe.json

- One whole trace by id, with the days of the trace: right; warm 182 / 225 ms, 20 runs; cold 274 / 370 ms, 20 runs
  `SELECT span_id, parent_span_id, name, type, user_id, provided_model_name, start_time, end_time, usage_input, usage_output, observation_level, input, output FROM traces WHERE trace_id = '543364f6c6cbe404ffa9fea15d96f94f' AND start_time >= TIMESTAMP '2026-10-08 00:00:00' AND start_time < TIMESTAMP '2026-10-09 00:00:00'`

- One whole trace by id, no time filter: right; warm 190 / 239 ms, 20 runs; cold - / - ms, 0 runs
  `SELECT span_id, parent_span_id, name, type, user_id, provided_model_name, start_time, end_time, usage_input, usage_output, observation_level, input, output FROM traces WHERE trace_id = '543364f6c6cbe404ffa9fea15d96f94f'`

- Count of the spans with a rare word, LIKE: right; warm 400 / 410 ms, 20 runs; cold 560 / 620 ms, 20 runs
  `SELECT count(*) AS n FROM traces WHERE (input LIKE '%zqrareword%' OR output LIKE '%zqrareword%')`

- Count of the spans with a rare word, whole word by a regular expression: right; warm 1,300 / 1,310 ms, 5 runs; cold - / - ms, 0 runs
  `SELECT count(*) AS n FROM traces WHERE (input ~ '\bzqrareword\b' OR output ~ '\bzqrareword\b')`

- 50 newest spans with a common word, LIKE, the last 24 hours: right; warm 130 / 140 ms, 20 runs; cold 320 / 370 ms, 20 runs
  `SELECT span_id AS id FROM traces WHERE (input LIKE '%zqcommonword%' OR output LIKE '%zqcommonword%') AND start_time >= TIMESTAMP '2026-10-30 23:49:15.447000' ORDER BY start_time DESC, span_id LIMIT 50`

- 50 newest spans with a common word, LIKE, no time filter: right; warm 420 / 430 ms, 20 runs; cold - / - ms, 0 runs
  `SELECT span_id AS id FROM traces WHERE (input LIKE '%zqcommonword%' OR output LIKE '%zqcommonword%') ORDER BY start_time DESC, span_id LIMIT 50`

- Count of an exact phrase, LIKE: right; warm 400 / 410 ms, 20 runs; cold 552 / 630 ms, 20 runs
  `SELECT count(*) AS n FROM traces WHERE (input LIKE '%zqalpha zqbeta zqgamma%' OR output LIKE '%zqalpha zqbeta zqgamma%')`

- 50 newest traces of one user, no time filter: right; warm 130 / 140 ms, 20 runs; cold 300 / 390 ms, 20 runs
  `SELECT trace_id AS id FROM traces WHERE user_id = 'user_7' AND is_app_root ORDER BY start_time DESC, trace_id LIMIT 50`

- Tokens per model, last day, the time filter of the question: right; warm 130 / 140 ms, 20 runs; cold 300 / 380 ms, 20 runs
  `SELECT provided_model_name AS m, CAST(sum(usage_input + usage_output) AS BIGINT) AS n FROM traces WHERE type = 'GENERATION' AND start_time >= TIMESTAMP '2026-10-25 00:00:00.000000' GROUP BY provided_model_name`

- Traces: a tool failed and a given model ran, one pass, grouped by trace: right; warm 130 / 140 ms, 20 runs; cold 310 / 360 ms, 20 runs
  `SELECT trace_id AS id, count(*) OVER () AS n FROM traces GROUP BY trace_id HAVING max(CASE WHEN type = 'TOOL' AND observation_level = 'ERROR' THEN 1 ELSE 0 END) = 1 AND max(CASE WHEN type = 'GENERATION' AND provided_model_name = 'claude-3-7-sonnet-20250219' THEN 1 ELSE 0 END) = 1 ORDER BY min(start_time) DESC, trace_id LIMIT 50`

- Traces: a tool failed and a given model ran, two lists of traces: right; warm 290 / 320 ms, 20 runs; cold - / - ms, 0 runs
  `SELECT trace_id AS id, count(*) OVER () AS n FROM traces WHERE is_app_root AND trace_id IN (SELECT trace_id FROM traces WHERE type = 'TOOL' AND observation_level = 'ERROR') AND trace_id IN (SELECT trace_id FROM traces WHERE type = 'GENERATION' AND provided_model_name = 'claude-3-7-sonnet-20250219') ORDER BY start_time DESC, trace_id LIMIT 50`

- Count of tool calls with a common word, last day, LIKE: right; warm 200 / 200 ms, 20 runs; cold 380 / 450 ms, 20 runs
  `SELECT count(*) AS n FROM traces WHERE (input LIKE '%zqcommonword%' OR output LIKE '%zqcommonword%') AND type = 'TOOL' AND start_time >= TIMESTAMP '2026-10-25 00:00:00.000000'`

## c/queries--magpie-local--swe.json

- One whole trace by id, GET /v1/traces/:id: right; warm 2.98 / 4.87 ms, 20 runs; cold 8.87 / 12.0 ms, 20 runs
  `["GET", "/v1/traces/543364f6c6cbe404ffa9fea15d96f94f", null]`

- Count of the spans with a rare word, POST /v1/count: right; warm 0.13 / 0.16 ms, 20 runs; cold 14.5 / 14.6 ms, 20 runs
  `["POST", "/v1/count", {"filter": {"text": {"words": "zqrareword"}}}]`

- 50 newest spans with a common word, POST /v1/search: right; warm 1.05 / 1.08 ms, 20 runs; cold 7.01 / 7.11 ms, 20 runs
  `["POST", "/v1/search", {"filter": {"text": {"words": "zqcommonword"}}, "sort": "newest", "limit": 50}]`

- Count of an exact phrase, POST /v1/count: right; warm 0.18 / 0.19 ms, 20 runs; cold 19.9 / 20.1 ms, 20 runs
  `["POST", "/v1/count", {"filter": {"text": {"phrase": "zqalpha zqbeta zqgamma"}}}]`

- 50 newest traces of one user, POST /v1/traces/find: right; warm 0.73 / 0.79 ms, 20 runs; cold 2.55 / 2.60 ms, 20 runs
  `["POST", "/v1/traces/find", {"filter": {"userId": "user_7"}, "limit": 50}]`

- Tokens per model, last day, POST /v1/aggregate: right; warm 0.56 / 0.58 ms, 20 runs; cold 2.92 / 2.98 ms, 20 runs
  `["POST", "/v1/aggregate", {"filter": {"kind": "model_generation", "from": 1792886400000}, "groupBy": {"field": "model"}, "metrics": ["totalTokens"]}]`

- Traces: a tool failed and a given model ran, POST /v1/traces/find: right; warm 1.43 / 1.46 ms, 20 runs; cold 3.11 / 3.22 ms, 20 runs
  `["POST", "/v1/traces/find", {"anySpan": [{"kind": "tool_call", "hasError": true}, {"kind": "model_generation", "model": "claude-3-7-sonnet-20250219"}], "limit": 50}]`

- Count of tool calls with a common word, last day, POST /v1/count: right; warm 0.58 / 0.62 ms, 20 runs; cold 17.0 / 17.1 ms, 20 runs
  `["POST", "/v1/count", {"filter": {"text": {"words": "zqcommonword"}, "kind": "tool_call", "from": 1792886400000}}]`

## c/queries--magpie-pieces-local--swe.json

- One whole trace by id, GET /v1/traces/:id: right; warm 3.45 / 5.91 ms, 20 runs; cold 11.5 / 14.2 ms, 20 runs
  `["GET", "/v1/traces/543364f6c6cbe404ffa9fea15d96f94f", null]`

- Count of the spans with a rare word, POST /v1/count: right; warm 0.16 / 0.22 ms, 20 runs; cold 35.8 / 49.9 ms, 20 runs
  `["POST", "/v1/count", {"filter": {"text": {"words": "zqrareword"}}}]`

- 50 newest spans with a common word, POST /v1/search: right; warm 0.99 / 1.04 ms, 20 runs; cold 8.14 / 8.27 ms, 20 runs
  `["POST", "/v1/search", {"filter": {"text": {"words": "zqcommonword"}}, "sort": "newest", "limit": 50}]`

- Count of an exact phrase, POST /v1/count: right; warm 0.29 / 0.33 ms, 20 runs; cold 59.5 / 59.8 ms, 20 runs
  `["POST", "/v1/count", {"filter": {"text": {"phrase": "zqalpha zqbeta zqgamma"}}}]`

- 50 newest traces of one user, POST /v1/traces/find: right; warm 0.58 / 0.63 ms, 20 runs; cold 2.22 / 2.29 ms, 20 runs
  `["POST", "/v1/traces/find", {"filter": {"userId": "user_7"}, "limit": 50}]`

- Tokens per model, last day, POST /v1/aggregate: right; warm 0.41 / 0.43 ms, 20 runs; cold 2.31 / 2.35 ms, 20 runs
  `["POST", "/v1/aggregate", {"filter": {"kind": "model_generation", "from": 1792886400000}, "groupBy": {"field": "model"}, "metrics": ["totalTokens"]}]`

- Traces: a tool failed and a given model ran, POST /v1/traces/find: right; warm 1.48 / 1.50 ms, 20 runs; cold 3.53 / 3.61 ms, 20 runs
  `["POST", "/v1/traces/find", {"anySpan": [{"kind": "tool_call", "hasError": true}, {"kind": "model_generation", "model": "claude-3-7-sonnet-20250219"}], "limit": 50}]`

- Count of tool calls with a common word, last day, POST /v1/count: right; warm 0.37 / 0.42 ms, 20 runs; cold 32.6 / 32.7 ms, 20 runs
  `["POST", "/v1/count", {"filter": {"text": {"words": "zqcommonword"}, "kind": "tool_call", "from": 1792886400000}}]`

## c/queries--spurdb-iceberg-local--heavy.json

- One whole trace by id, with the days of the trace: right; warm 230 / 270 ms, 20 runs; cold 255 / 284 ms, 20 runs
  `SELECT span_id, parent_span_id, name, type, user_id, provided_model_name, start_time, end_time, usage_input, usage_output, observation_level, input, output FROM traces WHERE trace_id = '13ebc4c62399eed47b30d20a19a6190f' AND start_time >= TIMESTAMP '2026-10-10 00:00:00' AND start_time < TIMESTAMP '2026-10-11 00:00:00'`

- One whole trace by id, no time filter: right; warm 252 / 297 ms, 20 runs; cold - / - ms, 0 runs
  `SELECT span_id, parent_span_id, name, type, user_id, provided_model_name, start_time, end_time, usage_input, usage_output, observation_level, input, output FROM traces WHERE trace_id = '13ebc4c62399eed47b30d20a19a6190f'`

- Count of the spans with a rare word, LIKE: right; warm 1,260 / 1,290 ms, 20 runs; cold 1,540 / 1,600 ms, 20 runs
  `SELECT count(*) AS n FROM traces WHERE (input LIKE '%zqrareword%' OR output LIKE '%zqrareword%')`

- Count of the spans with a rare word, whole word by a regular expression: right; warm 5,390 / 5,410 ms, 5 runs; cold - / - ms, 0 runs
  `SELECT count(*) AS n FROM traces WHERE (input ~ '\bzqrareword\b' OR output ~ '\bzqrareword\b')`

- 50 newest spans with a common word, LIKE, the last 24 hours: right; warm 110 / 120 ms, 20 runs; cold 190 / 200 ms, 20 runs
  `SELECT span_id AS id FROM traces WHERE (input LIKE '%zqcommonword%' OR output LIKE '%zqcommonword%') AND start_time >= TIMESTAMP '2026-10-30 23:58:25.801000' ORDER BY start_time DESC, span_id LIMIT 50`

- 50 newest spans with a common word, LIKE, no time filter: right; warm 1,390 / 1,430 ms, 20 runs; cold - / - ms, 0 runs
  `SELECT span_id AS id FROM traces WHERE (input LIKE '%zqcommonword%' OR output LIKE '%zqcommonword%') ORDER BY start_time DESC, span_id LIMIT 50`

- Count of an exact phrase, LIKE: right; warm 1,280 / 1,300 ms, 20 runs; cold 1,540 / 1,590 ms, 20 runs
  `SELECT count(*) AS n FROM traces WHERE (input LIKE '%zqalpha zqbeta zqgamma%' OR output LIKE '%zqalpha zqbeta zqgamma%')`

- 50 newest traces of one user, no time filter: right; warm 100.0 / 100 ms, 20 runs; cold 270 / 320 ms, 20 runs
  `SELECT trace_id AS id FROM traces WHERE user_id = 'user_7' AND is_app_root ORDER BY start_time DESC, trace_id LIMIT 50`

- Tokens per model, last day, the time filter of the question: right; warm 50.0 / 50.1 ms, 20 runs; cold 110 / 120 ms, 20 runs
  `SELECT provided_model_name AS m, CAST(sum(usage_input + usage_output) AS BIGINT) AS n FROM traces WHERE type = 'GENERATION' AND start_time >= TIMESTAMP '2026-10-25 00:00:00.000000' GROUP BY provided_model_name`

- Traces: a tool failed and a given model ran, one pass, grouped by trace: right; warm 100.0 / 110 ms, 20 runs; cold 280 / 330 ms, 20 runs
  `SELECT trace_id AS id, count(*) OVER () AS n FROM traces GROUP BY trace_id HAVING max(CASE WHEN type = 'TOOL' AND observation_level = 'ERROR' THEN 1 ELSE 0 END) = 1 AND max(CASE WHEN type = 'GENERATION' AND provided_model_name = 'gpt-6-luna' THEN 1 ELSE 0 END) = 1 ORDER BY min(start_time) DESC, trace_id LIMIT 50`

- Traces: a tool failed and a given model ran, two lists of traces: right; warm 190 / 200 ms, 20 runs; cold - / - ms, 0 runs
  `SELECT trace_id AS id, count(*) OVER () AS n FROM traces WHERE is_app_root AND trace_id IN (SELECT trace_id FROM traces WHERE type = 'TOOL' AND observation_level = 'ERROR') AND trace_id IN (SELECT trace_id FROM traces WHERE type = 'GENERATION' AND provided_model_name = 'gpt-6-luna') ORDER BY start_time DESC, trace_id LIMIT 50`

- Count of tool calls with a common word, last day, LIKE: right; warm 370 / 390 ms, 20 runs; cold 460 / 480 ms, 20 runs
  `SELECT count(*) AS n FROM traces WHERE (input LIKE '%zqcommonword%' OR output LIKE '%zqcommonword%') AND type = 'TOOL' AND start_time >= TIMESTAMP '2026-10-25 00:00:00.000000'`

## j/queries--spurdb-parquet-s3--long.json

- One whole trace by id, with the days of the trace: right; warm 840 / 1,020 ms, 20 runs; cold 1,436 / 1,731 ms, 20 runs
  `SELECT span_id, parent_span_id, name, type, user_id, provided_model_name, start_time, end_time, usage_input, usage_output, observation_level, input, output FROM traces WHERE trace_id = '565f577751e34cb11bb52442c267f974' AND start_time >= TIMESTAMP '2026-11-28 00:00:00' AND start_time < TIMESTAMP '2026-11-29 00:00:00'`

- One whole trace by id, no time filter: right; warm 915 / 1,022 ms, 20 runs; cold - / - ms, 0 runs
  `SELECT span_id, parent_span_id, name, type, user_id, provided_model_name, start_time, end_time, usage_input, usage_output, observation_level, input, output FROM traces WHERE trace_id = '565f577751e34cb11bb52442c267f974'`

- Count of the spans with a rare word, LIKE: right; warm 3,780 / 3,850 ms, 20 runs; cold 7,150 / 7,270 ms, 20 runs
  `SELECT count(*) AS n FROM traces WHERE (input LIKE '%zqrareword%' OR output LIKE '%zqrareword%')`

- Count of the spans with a rare word, whole word by a regular expression: right; warm 14,720 / 14,750 ms, 5 runs; cold - / - ms, 0 runs
  `SELECT count(*) AS n FROM traces WHERE (input ~ '\bzqrareword\b' OR output ~ '\bzqrareword\b')`

- 50 newest spans with a common word, LIKE, the last 24 hours: right; warm 990 / 1,050 ms, 20 runs; cold 1,830 / 2,770 ms, 20 runs
  `SELECT span_id AS id FROM traces WHERE (input LIKE '%zqcommonword%' OR output LIKE '%zqcommonword%') AND start_time >= TIMESTAMP '2026-11-30 00:04:37.686000' ORDER BY start_time DESC, span_id LIMIT 50`

- 50 newest spans with a common word, LIKE, no time filter: right; warm 3,480 / 3,760 ms, 20 runs; cold - / - ms, 0 runs
  `SELECT span_id AS id FROM traces WHERE (input LIKE '%zqcommonword%' OR output LIKE '%zqcommonword%') ORDER BY start_time DESC, span_id LIMIT 50`

- Count of an exact phrase, LIKE: right; warm 3,820 / 3,870 ms, 20 runs; cold 7,170 / 7,410 ms, 20 runs
  `SELECT count(*) AS n FROM traces WHERE (input LIKE '%zqalpha zqbeta zqgamma%' OR output LIKE '%zqalpha zqbeta zqgamma%')`

- 50 newest traces of one user, no time filter: right; warm 550 / 570 ms, 20 runs; cold 1,370 / 1,510 ms, 20 runs
  `SELECT trace_id AS id FROM traces WHERE user_id = 'user_7' AND is_app_root ORDER BY start_time DESC, trace_id LIMIT 50`

- Tokens per model, last day, the time filter of the question: right; warm 620 / 670 ms, 20 runs; cold 990 / 1,180 ms, 20 runs
  `SELECT provided_model_name AS m, CAST(sum(usage_input + usage_output) AS BIGINT) AS n FROM traces WHERE type = 'GENERATION' AND start_time >= TIMESTAMP '2026-11-29 00:00:00.000000' GROUP BY provided_model_name`

- Traces: a tool failed and a given model ran, one pass, grouped by trace: right; warm 570 / 620 ms, 20 runs; cold 1,570 / 2,030 ms, 20 runs
  `SELECT trace_id AS id, count(*) OVER () AS n FROM traces GROUP BY trace_id HAVING max(CASE WHEN type = 'TOOL' AND observation_level = 'ERROR' THEN 1 ELSE 0 END) = 1 AND max(CASE WHEN type = 'GENERATION' AND provided_model_name = 'claude-3-7-sonnet-20250219' THEN 1 ELSE 0 END) = 1 ORDER BY min(start_time) DESC, trace_id LIMIT 50`

- Traces: a tool failed and a given model ran, two lists of traces: right; warm 1,160 / 1,280 ms, 20 runs; cold - / - ms, 0 runs
  `SELECT trace_id AS id, count(*) OVER () AS n FROM traces WHERE is_app_root AND trace_id IN (SELECT trace_id FROM traces WHERE type = 'TOOL' AND observation_level = 'ERROR') AND trace_id IN (SELECT trace_id FROM traces WHERE type = 'GENERATION' AND provided_model_name = 'claude-3-7-sonnet-20250219') ORDER BY start_time DESC, trace_id LIMIT 50`

- Count of tool calls with a common word, last day, LIKE: right; warm 1,380 / 1,420 ms, 20 runs; cold 2,500 / 2,960 ms, 20 runs
  `SELECT count(*) AS n FROM traces WHERE (input LIKE '%zqcommonword%' OR output LIKE '%zqcommonword%') AND type = 'TOOL' AND start_time >= TIMESTAMP '2026-11-29 00:00:00.000000'`

## c/queries--spurdb-parquet-local--heavy.json

- One whole trace by id, with the days of the trace: right; warm 277 / 326 ms, 20 runs; cold - / - ms, 0 runs
  `SELECT span_id, parent_span_id, name, type, user_id, provided_model_name, start_time, end_time, usage_input, usage_output, observation_level, input, output FROM traces WHERE trace_id = '13ebc4c62399eed47b30d20a19a6190f' AND start_time >= TIMESTAMP '2026-10-10 00:00:00' AND start_time < TIMESTAMP '2026-10-11 00:00:00'`

- One whole trace by id, no time filter: right; warm 270 / 297 ms, 20 runs; cold 373 / 448 ms, 20 runs
  `SELECT span_id, parent_span_id, name, type, user_id, provided_model_name, start_time, end_time, usage_input, usage_output, observation_level, input, output FROM traces WHERE trace_id = '13ebc4c62399eed47b30d20a19a6190f'`

- Count of the spans with a rare word, LIKE: right; warm 1,280 / 1,300 ms, 20 runs; cold 1,540 / 1,640 ms, 20 runs
  `SELECT count(*) AS n FROM traces WHERE (input LIKE '%zqrareword%' OR output LIKE '%zqrareword%')`

- Count of the spans with a rare word, whole word by a regular expression: right; warm 5,450 / 5,460 ms, 5 runs; cold - / - ms, 0 runs
  `SELECT count(*) AS n FROM traces WHERE (input ~ '\bzqrareword\b' OR output ~ '\bzqrareword\b')`

- 50 newest spans with a common word, LIKE, the last 24 hours: right; warm 130 / 150 ms, 20 runs; cold 320 / 390 ms, 20 runs
  `SELECT span_id AS id FROM traces WHERE (input LIKE '%zqcommonword%' OR output LIKE '%zqcommonword%') AND start_time >= TIMESTAMP '2026-10-30 23:58:25.801000' ORDER BY start_time DESC, span_id LIMIT 50`

- 50 newest spans with a common word, LIKE, no time filter: right; warm 1,390 / 1,430 ms, 20 runs; cold - / - ms, 0 runs
  `SELECT span_id AS id FROM traces WHERE (input LIKE '%zqcommonword%' OR output LIKE '%zqcommonword%') ORDER BY start_time DESC, span_id LIMIT 50`

- Count of an exact phrase, LIKE: right; warm 1,250 / 1,280 ms, 20 runs; cold 1,540 / 1,589 ms, 20 runs
  `SELECT count(*) AS n FROM traces WHERE (input LIKE '%zqalpha zqbeta zqgamma%' OR output LIKE '%zqalpha zqbeta zqgamma%')`

- 50 newest traces of one user, no time filter: right; warm 80.0 / 120 ms, 20 runs; cold 250 / 350 ms, 20 runs
  `SELECT trace_id AS id FROM traces WHERE user_id = 'user_7' AND is_app_root ORDER BY start_time DESC, trace_id LIMIT 50`

- Tokens per model, last day, the time filter of the question: right; warm 80.0 / 120 ms, 20 runs; cold 280 / 350 ms, 20 runs
  `SELECT provided_model_name AS m, CAST(sum(usage_input + usage_output) AS BIGINT) AS n FROM traces WHERE type = 'GENERATION' AND start_time >= TIMESTAMP '2026-10-25 00:00:00.000000' GROUP BY provided_model_name`

- Traces: a tool failed and a given model ran, one pass, grouped by trace: right; warm 80.0 / 90.0 ms, 20 runs; cold 270 / 340 ms, 20 runs
  `SELECT trace_id AS id, count(*) OVER () AS n FROM traces GROUP BY trace_id HAVING max(CASE WHEN type = 'TOOL' AND observation_level = 'ERROR' THEN 1 ELSE 0 END) = 1 AND max(CASE WHEN type = 'GENERATION' AND provided_model_name = 'gpt-6-luna' THEN 1 ELSE 0 END) = 1 ORDER BY min(start_time) DESC, trace_id LIMIT 50`

- Traces: a tool failed and a given model ran, two lists of traces: right; warm 220 / 390 ms, 20 runs; cold - / - ms, 0 runs
  `SELECT trace_id AS id, count(*) OVER () AS n FROM traces WHERE is_app_root AND trace_id IN (SELECT trace_id FROM traces WHERE type = 'TOOL' AND observation_level = 'ERROR') AND trace_id IN (SELECT trace_id FROM traces WHERE type = 'GENERATION' AND provided_model_name = 'gpt-6-luna') ORDER BY start_time DESC, trace_id LIMIT 50`

- Count of tool calls with a common word, last day, LIKE: right; warm 390 / 410 ms, 20 runs; cold 620 / 700 ms, 20 runs
  `SELECT count(*) AS n FROM traces WHERE (input LIKE '%zqcommonword%' OR output LIKE '%zqcommonword%') AND type = 'TOOL' AND start_time >= TIMESTAMP '2026-10-25 00:00:00.000000'`

## c/queries--magpie-local--heavy.json

- One whole trace by id, GET /v1/traces/:id: right; warm 2.28 / 4.42 ms, 20 runs; cold 6.21 / 9.41 ms, 20 runs
  `["GET", "/v1/traces/13ebc4c62399eed47b30d20a19a6190f", null]`

- Count of the spans with a rare word, POST /v1/count: right; warm 0.13 / 0.14 ms, 20 runs; cold 7.48 / 9.55 ms, 20 runs
  `["POST", "/v1/count", {"filter": {"text": {"words": "zqrareword"}}}]`

- 50 newest spans with a common word, POST /v1/search: right; warm 1.02 / 1.06 ms, 20 runs; cold 4.77 / 4.83 ms, 20 runs
  `["POST", "/v1/search", {"filter": {"text": {"words": "zqcommonword"}}, "sort": "newest", "limit": 50}]`

- Count of an exact phrase, POST /v1/count: right; warm 0.17 / 0.20 ms, 20 runs; cold 7.96 / 8.03 ms, 20 runs
  `["POST", "/v1/count", {"filter": {"text": {"phrase": "zqalpha zqbeta zqgamma"}}}]`

- 50 newest traces of one user, POST /v1/traces/find: right; warm 0.90 / 0.92 ms, 20 runs; cold 3.29 / 3.53 ms, 20 runs
  `["POST", "/v1/traces/find", {"filter": {"userId": "user_7"}, "limit": 50}]`

- Tokens per model, last day, POST /v1/aggregate: right; warm 0.58 / 0.61 ms, 20 runs; cold 2.97 / 3.62 ms, 20 runs
  `["POST", "/v1/aggregate", {"filter": {"kind": "model_generation", "from": 1792886400000}, "groupBy": {"field": "model"}, "metrics": ["totalTokens"]}]`

- Traces: a tool failed and a given model ran, POST /v1/traces/find: right; warm 1.58 / 1.61 ms, 20 runs; cold 3.31 / 3.46 ms, 20 runs
  `["POST", "/v1/traces/find", {"anySpan": [{"kind": "tool_call", "hasError": true}, {"kind": "model_generation", "model": "gpt-6-luna"}], "limit": 50}]`

- Count of tool calls with a common word, last day, POST /v1/count: right; warm 0.36 / 0.38 ms, 20 runs; cold 7.62 / 14.4 ms, 20 runs
  `["POST", "/v1/count", {"filter": {"text": {"words": "zqcommonword"}, "kind": "tool_call", "from": 1792886400000}}]`

## c/queries--magpie-pieces-local--heavy.json

- One whole trace by id, GET /v1/traces/:id: right; warm 3.01 / 4.29 ms, 20 runs; cold 9.85 / 13.4 ms, 20 runs
  `["GET", "/v1/traces/13ebc4c62399eed47b30d20a19a6190f", null]`

- Count of the spans with a rare word, POST /v1/count: right; warm 0.14 / 0.17 ms, 20 runs; cold 35.7 / 42.5 ms, 20 runs
  `["POST", "/v1/count", {"filter": {"text": {"words": "zqrareword"}}}]`

- 50 newest spans with a common word, POST /v1/search: right; warm 1.21 / 1.26 ms, 20 runs; cold 17.3 / 19.7 ms, 20 runs
  `["POST", "/v1/search", {"filter": {"text": {"words": "zqcommonword"}}, "sort": "newest", "limit": 50}]`

- Count of an exact phrase, POST /v1/count: right; warm 0.28 / 0.33 ms, 20 runs; cold 90.6 / 92.9 ms, 20 runs
  `["POST", "/v1/count", {"filter": {"text": {"phrase": "zqalpha zqbeta zqgamma"}}}]`

- 50 newest traces of one user, POST /v1/traces/find: right; warm 0.86 / 0.91 ms, 20 runs; cold 3.29 / 3.41 ms, 20 runs
  `["POST", "/v1/traces/find", {"filter": {"userId": "user_7"}, "limit": 50}]`

- Tokens per model, last day, POST /v1/aggregate: right; warm 0.72 / 0.75 ms, 20 runs; cold 2.95 / 3.00 ms, 20 runs
  `["POST", "/v1/aggregate", {"filter": {"kind": "model_generation", "from": 1792886400000}, "groupBy": {"field": "model"}, "metrics": ["totalTokens"]}]`

- Traces: a tool failed and a given model ran, POST /v1/traces/find: right; warm 1.70 / 1.79 ms, 20 runs; cold 4.29 / 4.38 ms, 20 runs
  `["POST", "/v1/traces/find", {"anySpan": [{"kind": "tool_call", "hasError": true}, {"kind": "model_generation", "model": "gpt-6-luna"}], "limit": 50}]`

- Count of tool calls with a common word, last day, POST /v1/count: right; warm 0.36 / 0.39 ms, 20 runs; cold 25.0 / 25.3 ms, 20 runs
  `["POST", "/v1/count", {"filter": {"text": {"words": "zqcommonword"}, "kind": "tool_call", "from": 1792886400000}}]`
