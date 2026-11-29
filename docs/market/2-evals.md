# Evals in the market: what a trace store must keep and answer (Magpie, ANU-55, part 2)

Read on 2026-11-29. Public sources only: official docs, public API specs, public GitHub repos. No product was run. No login, no trial. This file has no measured numbers of ours.

## How to read this file

- 15 products. The 10 of the fixed list: Langfuse, LangSmith, Braintrust, Datadog LLM Observability, Arize Phoenix, Opik (Comet), Helicone, Laminar, Weave (Weights & Biases), MLflow. Then 5 eval-first tools: Promptfoo, DeepEval (Confident AI), Ragas, OpenAI Evals, Inspect AI.
- 36 features in 4 areas (A scores, B datasets and experiments, C online evals, D human review). Area E is the data model of each product.
- Each area has one table with one word per cell, and below it the facts behind each cell with their sources.
- Cell words:
  - **yes**: a source says the product has it.
  - **partly**: it has a part of it, or only in a side product, or with a limit that changes the feature. The fact line says which.
  - **no**: a source says it does not have it (a docs sentence, or the schema has no place for it).
  - **not found**: I did not find it in the pages and files I read. It can still exist.
- Text in "double quotes" is copied from the source. A key such as [LF1] is a link; the full list is at the end.
- Counts in the tables are made by a script from the cells, so "7 / 3" always matches the row.
- Names: a "span" is called observation (Langfuse), run (LangSmith), call (Weave), request (Helicone). A "session" is called thread (LangSmith, Opik, Confident AI), conversation (Weave). A "score" is called feedback (LangSmith, Opik, Weave, MLflow), annotation (Phoenix), evaluation (Datadog), assessment (MLflow).

## Limits

- One day, one reader. Each repo was read at one commit; docs change.
- Closed products (LangSmith, Braintrust, Datadog, Confident AI, OpenAI): the storage tables are not public. Their "data model" here is the public API object, not the table.
- Weave: the trace server left the public repo on 2026-10-13 (FINDINGS F22). Its schema here is from the last public commit and can be old.
- The 5 eval-first tools are test tools. Most of them have no trace store, so many trace, online and human-review cells are "not found". That is a fact about my search, not a claim that the feature is missing.
- "not found" for a "no": I wrote "no" only with a source. I did not read every page of every product.


## A. Scores (the result of an eval)

Table A. Rows are features, columns are products. The last two columns count the cells of the row ("yes / partly" of the 10 fixed products, then of the 5 eval-first tools).

| # | Feature | Langfuse | LangSmith | Braintrust | Datadog LLM Observability | Arize Phoenix | Opik (Comet) | Helicone | Laminar | Weave (Weights & Biases) | MLflow | Promptfoo | DeepEval (Confident AI) | Ragas | OpenAI Evals | Inspect AI | 10 fixed: yes / partly | 5 eval-first: yes / partly |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| A1 | Score on a trace | yes | yes | yes | yes | yes | yes | partly | partly | partly | yes | partly | yes | not found | yes | not found | 7 / 3 | 2 / 1 |
| A2 | Score on a span | yes | yes | yes | yes | yes | yes | yes | yes | yes | yes | no | yes | not found | not found | not found | 10 / 0 | 1 / 0 |
| A3 | Score on a session (a conversation or thread) | yes | yes | partly | yes | yes | yes | partly | not found | partly | partly | not found | yes | partly | not found | not found | 5 / 4 | 1 / 1 |
| A4 | Score on a dataset run item (a row of an experiment) | partly | yes | yes | yes | yes | partly | no | yes | yes | yes | yes | yes | yes | yes | yes | 7 / 2 | 5 / 0 |
| A5 | Score type: number | yes | yes | yes | yes | yes | yes | partly | yes | yes | yes | yes | yes | yes | yes | yes | 9 / 1 | 5 / 0 |
| A6 | Score type: category | yes | yes | yes | yes | yes | yes | not found | partly | yes | yes | not found | partly | yes | yes | yes | 8 / 1 | 3 / 1 |
| A7 | Score type: boolean | yes | partly | partly | yes | partly | yes | yes | not found | yes | yes | yes | yes | partly | yes | yes | 6 / 3 | 4 / 1 |
| A8 | Free text (a text score, or a comment or reason on a score) | yes | yes | partly | partly | yes | partly | not found | not found | yes | yes | yes | yes | partly | partly | yes | 5 / 3 | 3 / 2 |
| A9 | Score config or schema | yes | yes | yes | partly | yes | yes | not found | partly | yes | yes | partly | yes | partly | yes | partly | 7 / 2 | 2 / 3 |
| A10 | Scores written by SDK or API | yes | yes | yes | yes | yes | yes | yes | yes | yes | yes | yes | yes | yes | yes | yes | 10 / 0 | 5 / 0 |
| A11 | Scores written by a user in the UI | yes | yes | yes | yes | yes | yes | yes | partly | yes | yes | yes | yes | not found | partly | not found | 9 / 1 | 2 / 1 |
| A12 | Scores written by an automatic judge | yes | yes | yes | yes | yes | yes | no | partly | yes | yes | yes | yes | yes | yes | yes | 8 / 1 | 5 / 0 |
| A13 | A score can arrive late and can be changed | yes | yes | yes | partly | yes | yes | yes | yes | partly | yes | yes | yes | not found | not found | yes | 8 / 2 | 3 / 0 |
| A14 | Score updates are versioned (history kept) | no | partly | partly | not found | no | no | no | not found | not found | yes | not found | not found | not found | not found | yes | 1 / 2 | 1 / 0 |
| A15 | Filter traces by score | yes | yes | yes | yes | yes | yes | not found | partly | yes | yes | yes | yes | not found | not found | not found | 8 / 1 | 2 / 0 |
| A16 | Charts by score; average score over time | yes | yes | yes | yes | partly | yes | yes | partly | yes | yes | not found | yes | not found | not found | not found | 8 / 2 | 1 / 0 |
| A17 | Score per prompt version or model | yes | partly | partly | partly | not found | partly | partly | not found | partly | not found | yes | partly | not found | partly | partly | 1 / 6 | 1 / 3 |

### A: the facts behind each cell

**A1. Score on a trace.**

What the store must be able to do: Keep a score with a trace id. Fast: "all scores of trace T"; "traces where score X < 0.5".

- Langfuse: yes [LF1]
- LangSmith: yes (feedback on the root run) [LS1] [LS5]
- Braintrust: yes: on the root span, or by a trace-scoped rule [BT8] [BT1]
- Datadog LLM Observability: yes: `eval_scope` "trace" [DD1]
- Arize Phoenix: yes: table `trace_annotations` [PX1]
- Opik (Comet): yes: `entity_type` trace [OP1]
- Helicone: partly: there is no trace object; a score is on one request [HE1] [HE6]
- Laminar: partly: no trace score table; Signals write a structured event per trace [LM12] [LM1]
- Weave (Weights & Biases): partly: feedback points to a call (`weave_ref`); newer rows also carry `span_trace_id` [WV1] [WV3]
- MLflow: yes: `assessments.trace_id` [ML1] [ML2]
- Promptfoo: partly: a trace can be linked to a test case of an eval (`traces.evaluation_id`, `test_case_id`); the score stays on the result row [PF1] [PF7]
- DeepEval (Confident AI): yes (Confident AI): metrics and annotations on a trace [DE10] [DE5]
- Ragas: not found: Ragas is a library with no trace store; it scores samples [RG1] [RG7]
- OpenAI Evals: yes: "Trace grading is the process of assigning structured scores or labels to an agent's trace" [OA6]
- Inspect AI: not found: there is no trace store; a sample of a run keeps its own `events` and `messages` [IN1]

**A2. Score on a span.**

What the store must be able to do: Keep a score with a trace id and a span id. Fast: "all scores of all spans of trace T" in one read.

- Langfuse: yes ("observation") [LF1]
- LangSmith: yes: "ANY intermediate run (span) of the trace" [LS4]
- Braintrust: yes: `scores` is a map on every span row [BT1]
- Datadog LLM Observability: yes: `eval_scope` "span" (the default) [DD1]
- Arize Phoenix: yes: table `span_annotations`; also `document_annotations` for one retrieved document of a span [PX1]
- Opik (Comet): yes: `entity_type` span [OP1]
- Helicone: yes: on a request (the unit of Helicone) by request id [HE12]
- Laminar: yes: `evaluator_scores` has `span_id`, `name`, `score` [LM1] [LM3]
- Weave (Weights & Biases): yes: feedback on a call (Weave's span) [WV1] [WV5]
- MLflow: yes: optional `span_id` [ML1] [ML2]
- Promptfoo: no score on a span; "Trace-aware assertions" read spans and write to the result row [PF7] [PF1]
- DeepEval (Confident AI): yes (Confident AI): on a span [DE10] [DE5]
- Ragas: not found [RG7]
- OpenAI Evals: not found
- Inspect AI: not found

**A3. Score on a session (a conversation or thread).**

What the store must be able to do: Keep a score with a session id and no trace id. Fast: "all scores of session S"; "sessions where score X = fail".

- Langfuse: yes [LF1]
- LangSmith: yes, on a thread (a conversation): `feedback_thread_id`; multi-turn evaluators score whole threads [LS2] [LS18]
- Braintrust: partly: no session object; a "group" rule scores traces that share a key such as `metadata.session_id` and writes the score on a trace [BT8]
- Datadog LLM Observability: yes: `eval_scope` "session" with `session_id` [DD1]
- Arize Phoenix: yes: table `project_session_annotations` [PX1]
- Opik (Comet): yes: `entity_type` thread (a conversation) [OP2]
- Helicone: partly: only a boolean `rating` on a session (`POST /v1/session/{sessionId}/feedback`) [HE3]
- Laminar: not found
- Weave (Weights & Biases): partly: signal feedback can target a conversation (`span_conversation_id`); "Only `turn` is supported" as the scored type in the Signals table [WV3] [WV9]
- MLflow: partly: session-level judges exist; the `assessments` table has `trace_id` and `span_id` but no session column [ML8] [ML1]
- Promptfoo: not found
- DeepEval (Confident AI): yes (Confident AI): on a thread (a conversation) [DE11] [DE5]
- Ragas: partly: a `MultiTurnSample` (a whole conversation) is scored as one sample [RG1]
- OpenAI Evals: not found
- Inspect AI: not found

**A4. Score on a dataset run item (a row of an experiment).**

What the store must be able to do: Keep a score that names a run and an item, or the trace of that item. Fast: "all scores of run R, item by item".

- Langfuse: partly: a score can point to a dataset run (`datasetRunId`) or to the trace of a run item; no run-item id on the score [LF1] [LF13]
- LangSmith: yes: an experiment row is a run in an experiment project; the feedback sits on that run [LS20] [LS2]
- Braintrust: yes: an experiment row is a span with `scores` (ExperimentEvent) [BT1]
- Datadog LLM Observability: yes: an experiment Metric points to the `span_id` of the experiment row [DD11]
- Arize Phoenix: yes: table `experiment_run_annotations` [PX1]
- Opik (Comet): partly: an experiment item points to a trace; the score sits on that trace. Run-level `experiment_scores` exist [OP1] [OP7]
- Helicone: no: Experiments "will be removed from the platform on September 1st, 2025" [HE5]
- Laminar: yes: `scores` on each row of `evaluation_datapoints` [LM2]
- Weave (Weights & Biases): yes: an evaluation row is a call; scorer results are stored with it [WV13]
- MLflow: yes: an evaluation run makes traces; assessments carry `run_id` [ML1]
- Promptfoo: yes: `eval_results.score`, `success`, `named_scores`, `grading_result` [PF1]
- DeepEval (Confident AI): yes: metric data belongs to a test case of a test run [DE1]
- Ragas: yes: `EvaluationResult.scores` is one map of scores per sample [RG1]
- OpenAI Evals: yes: each run output item has `results[]` (name, passed, score) [OA3]
- Inspect AI: yes: `EvalSample.scores` is a map scorer name -> Score [IN1]

**A5. Score type: number.**

What the store must be able to do: Keep a float. Fast: average, min, max and percentiles of score X over a filter.

- Langfuse: yes [LF2]
- LangSmith: yes: "continuous" with min and max [LS3]
- Braintrust: yes, but only "numeric values (between 0 and 1)" [BT1]
- Datadog LLM Observability: yes: `metric_type` "score" [DD1]
- Arize Phoenix: yes: `score` float; config type "Continuous" [PX1] [PX3]
- Opik (Comet): yes: `value` decimal; definition type "numerical" [OP2] [OP8]
- Helicone: partly: "Integer values required"; a float must be multiplied first [HE1]
- Laminar: yes: "A number" or "A dict of numbers" [LM5]
- Weave (Weights & Biases): yes: annotation type `integer` or number; signal "Rating: A numeric score between 0.0 and 1.0" [WV5] [WV9]
- MLflow: yes: "Numeric scores" [ML2]
- Promptfoo: yes: `score` real; UI "Set custom score (0-1)" [PF1] [PF3]
- DeepEval (Confident AI): yes: `score` float with a `threshold` [DE2]
- Ragas: yes: "Numeric Metrics" [RG3]
- OpenAI Evals: yes: `score` float; graders return "a grade in the range from 0 to 1" [OA3] [OA5]
- Inspect AI: yes: `Value` can be int or float [IN2]

**A6. Score type: category.**

What the store must be able to do: Keep a text label (and its number, when the config gives one). Fast: count per label of score X.

- Langfuse: yes [LF2]
- LangSmith: yes: categories, each maps to a score; multi-select possible [LS3]
- Braintrust: yes: categorical review score (each option stored as 0 to 1); classifiers write labels to `classifications` [BT3] [BT7]
- Datadog LLM Observability: yes: "categorical" [DD1]
- Arize Phoenix: yes: `label` string; config type "Categorical" [PX1] [PX3]
- Opik (Comet): yes: `category_name` plus a numeric `value`; definition type "categorical" [OP2] [OP8]
- Helicone: not found
- Laminar: partly: not as a score; tags are string labels on spans; signal events have schema fields [LM13] [LM12]
- Weave (Weights & Biases): yes: annotation type `enum`; signal tags ("At most 10 tags are kept per result") [WV5] [WV9]
- MLflow: yes: "Categorical labels (e.g., \"PASS\", \"FAIL\", \"EXCELLENT\")" [ML2]
- Promptfoo: not found
- DeepEval (Confident AI): partly: annotation forms have "choices"; a metric result is a number plus pass or fail [DE7] [DE2]
- Ragas: yes: "Discrete Metrics ... a single value from a predefined list of categorical classes" [RG3]
- OpenAI Evals: yes: label model grader (`label_model`) [OA5]
- Inspect AI: yes: `Value` can be a string [IN2]

**A7. Score type: boolean.**

What the store must be able to do: Keep true or false and know that it is a boolean. Fast: pass rate of score X.

- Langfuse: yes [LF2]
- LangSmith: partly: the API takes a boolean `score`; the feedback tag types are only continuous, categorical, freeform [LS2] [LS3]
- Braintrust: partly: no boolean type; thumbs up/down is "1 or 0" [BT2]
- Datadog LLM Observability: yes: "boolean" [DD1]
- Arize Phoenix: partly: no boolean type; a two-label categorical is used [PX3]
- Opik (Comet): yes as a definition type (migration 000032); stored as a number [OP8]
- Helicone: yes: "Booleans supported" [HE1]
- Laminar: not found (scores are numbers) [LM5]
- Weave (Weights & Biases): yes: annotation type `boolean` [WV5]
- MLflow: yes: "Boolean values" [ML2]
- Promptfoo: yes: `success` (pass or fail) [PF1]
- DeepEval (Confident AI): yes: `success` boolean; "yes/no" form fields [DE2] [DE7]
- Ragas: partly: pass/fail as a discrete metric; `binary_columns` in the result [RG3] [RG1]
- OpenAI Evals: yes: `passed` boolean [OA3]
- Inspect AI: yes: `Value` can be a bool [IN2]

**A8. Free text (a text score, or a comment or reason on a score).**

What the store must be able to do: Keep a text next to the score. It must stay out of the sums. Text search in it is a bonus.

- Langfuse: yes: type `TEXT` "1-500 characters", plus a `comment` on every score. Text scores are "not supported in experiments, LLM-as-a-Judge, or score analytics" [LF2]
- LangSmith: yes: "freeform" type, plus `comment` on each record [LS3] [LS1]
- Braintrust: partly: "Free-form input" is written to `metadata` or `expected`, not to a score; `comment` in feedback [BT3] [BT1]
- Datadog LLM Observability: partly: `text` type "is supported only for feedback events"; evaluations have a `reasoning` text and a "json" type [DD1]
- Arize Phoenix: yes: config type "Freeform"; `explanation` text on every annotation [PX3] [PX1]
- Opik (Comet): partly: no text score; each score has a `reason` text; comments are a separate table [OP2]
- Helicone: not found
- Laminar: not found
- Weave (Weights & Biases): yes: notes; "The maximum number of characters in a feedback note is 1024" [WV5]
- MLflow: yes: free text in review queues; `rationale` on each feedback; structured data values [ML5] [ML2]
- Promptfoo: yes: "Comment: Add notes"; grading result with a reason [PF3] [PF1]
- DeepEval (Confident AI): yes: `reason` on metric data; `explanation` and free-text fields on annotations [DE2] [DE5] [DE7]
- Ragas: partly: `reason` text on a `MetricResult` [RG2]
- OpenAI Evals: partly: an `output_feedback` column in dashboard datasets; no text score in the API result [OA7] [OA3]
- Inspect AI: yes: `answer` and `explanation` text on every Score [IN2]

**A9. Score config or schema.**

What the store must be able to do: Keep one small record per score name: type, min, max, allowed labels. Check a new score against it (or let the caller check).

- Langfuse: yes: ScoreConfig (name, data type, min, max, categories); "immutable but can be archived" [LF1]
- LangSmith: yes: feedback config (type, min, max, categories); "enforced feedback tags" per workspace [LS3] [LS2]
- Braintrust: yes: ProjectScore with `score_type` slider, categorical, weighted, minimum, maximum, online, free-form [BT1] [BT3]
- Datadog LLM Observability: partly: a label schema per annotation queue (boolean, categorical, score, text); no project-wide score config found [DD8]
- Arize Phoenix: yes: `annotation_configs` (Categorical, Continuous, Freeform; optimization direction), linked to projects [PX3] [PX1]
- Opik (Comet): yes: `feedback_definitions` per workspace (name, type, details) [OP8] [OP11]
- Helicone: not found in the docs (the schema has a `score_attribute` table with `value_type`) [HE7]
- Laminar: partly: a Signal has a JSON schema; a labeling queue has an `annotation_schema`; no score config found [LM12] [LM3]
- Weave (Weights & Biases): yes: a human annotation scorer (`AnnotationSpec`) with name, description, type [WV5]
- MLflow: yes: `label_schemas` (name, type, instruction) per experiment, used by review queues [ML1] [ML5]
- Promptfoo: partly: the assertion in the config file is the schema (`type`, `threshold`, `weight`, `metric`) [PF2]
- DeepEval (Confident AI): yes: metric settings in a metric collection (threshold, strictness, reasoning); annotation form per project [DE1] [DE7]
- Ragas: partly: the metric definition is the schema (`allowed_values`) [RG3]
- OpenAI Evals: yes: an eval has `data_source_config` (a JSON schema of the item) and `testing_criteria` (graders with `pass_threshold`) [OA1]
- Inspect AI: partly: the scorer and its metrics in the task are the schema (`EvalScore`: name, scorer, reducer, metrics) [IN1]

**A10. Scores written by SDK or API.**

What the store must be able to do: One write call for one score that needs only the id of its target. The span must not be written again.

- Langfuse: yes [LF3]
- LangSmith: yes [LS5]
- Braintrust: yes: `logFeedback()` / feedback endpoints [BT2] [BT1]
- Datadog LLM Observability: yes: `POST /api/intake/llm-obs/v2/eval-metric` and the SDK [DD1]
- Arize Phoenix: yes: REST `/v1/span_annotations` and the clients [PX4]
- Opik (Comet): yes: `logTracesFeedbackScores`, `logSpansFeedbackScores` [OP10]
- Helicone: yes: `POST /v1/request/{requestId}/score` [HE12]
- Laminar: yes: `evaluate()` and the manual evaluation API [LM8]
- Weave (Weights & Biases): yes: `call.feedback.add...` in the SDK [WV5]
- MLflow: yes: `mlflow.log_feedback()` [ML3]
- Promptfoo: yes: assertions run by the CLI or the library [PF2]
- DeepEval (Confident AI): yes: DeepEval SDK and the Confident API [DE6]
- Ragas: yes: it is a library [RG1]
- OpenAI Evals: yes: Evals API [OA4]
- Inspect AI: yes: scorers in the task; log file API [IN1]

**A11. Scores written by a user in the UI.**

What the store must be able to do: Keep who wrote the score (a user id) and that the source is a person.

- Langfuse: yes (needs a score config first) [LF5]
- LangSmith: yes: inline notes and annotation queues [LS4]
- Braintrust: yes: review mode on logs, experiments and dataset rows [BT6]
- Datadog LLM Observability: yes: in annotation queues [DD8]
- Arize Phoenix: yes [PX3]
- Opik (Comet): yes: "Annotate" on traces and spans [OP10]
- Helicone: yes: "add scores directly in the Helicone dashboard on the request details page" [HE1]
- Laminar: partly: people edit the target of queue items; a score by hand in the UI was not found [LM11]
- Weave (Weights & Biases): yes: reactions, notes and annotations in the UI [WV5]
- MLflow: yes: "add, edit, and manage feedback directly on traces" [ML3]
- Promptfoo: yes: thumbs up "score = 1.0", thumbs down "score = 0.0", custom score, comment [PF3]
- DeepEval (Confident AI): yes: "Annotate" on a trace, span, thread or test case [DE7]
- Ragas: not found [RG7]
- OpenAI Evals: partly: annotate outputs in a dashboard dataset ("rating" and "output_feedback" columns) [OA7]
- Inspect AI: not found in the pages read

**A12. Scores written by an automatic judge.**

What the store must be able to do: Keep the source kind (judge, code), the evaluator name and version, and a link to the judge's own trace.

- Langfuse: yes: LLM judge, code evaluator, decision model [LF6] [LF8] [LF23]
- LangSmith: yes: online and offline evaluators [LS1]
- Braintrust: yes: online scoring rules [BT8]
- Datadog LLM Observability: yes: LLM judge, code and managed evaluators [DD2]
- Arize Phoenix: yes: `annotator_kind` LLM, CODE, HUMAN, DECISION, AGENT [PX1]
- Opik (Comet): yes: `source` "online_scoring" [OP2] [OP12]
- Helicone: no: "Helicone doesn't run evaluations for you - we're not an evaluation framework" (the schema still has an `online_evaluators` table) [HE1] [HE7]
- Laminar: partly: the Signals agent writes events, not scores [LM12]
- Weave (Weights & Biases): yes: monitors with scorers; signals [WV8] [WV9]
- MLflow: yes: source types `HUMAN`, `LLM_JUDGE`, `CODE` [ML2]
- Promptfoo: yes: model-graded assertions [PF2]
- DeepEval (Confident AI): yes: metric collections run server-side [DE10]
- Ragas: yes: "LLM-based metrics" [RG3]
- OpenAI Evals: yes: graders run by the platform [OA5]
- Inspect AI: yes: model graded scorers [IN6]

**A13. A score can arrive late and can be changed.**

What the store must be able to do: Accept a score for a trace written hours or days before. Replace a score by its id (or by target + name + author) with no rewrite of the trace.

- Langfuse: yes: "at any time"; a new score replaces the old one only when `id`, `name` and the date match [LF2] [LF4]
- LangSmith: yes: `update_feedback` changes score, value, comment, correction; `modified_at` [LS2] [LS7]
- Braintrust: yes: feedback scores "will be merged into the existing scores" of the event [BT1]
- Datadog LLM Observability: partly: an evaluation is joined later by span id + trace id or by a tag; an update rule for one evaluation was not found [DD1]
- Arize Phoenix: yes: "The API will **overwrite** span annotations of the same name, unless they have different \"identifier\" values" [PX4]
- Opik (Comet): yes: a new row with the same key replaces the old one (ReplacingMergeTree by `last_updated_at`) [OP1] [OP2]
- Helicone: yes: scores come later by request id; "processed with a **10 minute delay** by default" [HE1]
- Laminar: yes for evaluations: "write scores from another [process] (for example, an async judge that posts results back later)" [LM8]
- Weave (Weights & Biases): partly: feedback is added later and can be deleted (`purge`); an update call was not found [WV5]
- MLflow: yes: update in place, or override [ML3]
- Promptfoo: yes: "Ratings and comments persist"; `eval_results.updated_at` [PF3] [PF1]
- DeepEval (Confident AI): yes for annotations: created and "last updated" dates; an update endpoint exists [DE8] [DE17]
- Ragas: not found
- OpenAI Evals: not found
- Inspect AI: yes: a Score can be edited after the run [IN2]

**A14. Score updates are versioned (history kept).**

What the store must be able to do: Keep the old value when a score changes, or a pointer "this score replaces that one". Query: "the history of score S".

- Langfuse: no: "scores can be overwritten"; the table keeps the last row (ReplacingMergeTree) [LF4] [LF20]
- LangSmith: partly: a `correction` is kept next to the first score; no version history found [LS7] [LS1]
- Braintrust: partly: each event has `audit_data` ("list of audit entries") and a transaction id `_xact_id` that gives "a versioned snapshot"; the docs show no score history view [BT1]
- Datadog LLM Observability: not found (for scores). Evaluator definitions are versioned, and each result records the evaluator version [DD17]
- Arize Phoenix: no: overwrite; the table has one row per (name, span, identifier) with `updated_at` [PX4] [PX1]
- Opik (Comet): no: the last row wins; but one row per `author` is kept, so two people do not overwrite each other [OP2]
- Helicone: no: `scores` is a map column of the request row (ReplacingMergeTree by `updated_at`) [HE6]
- Laminar: not found (`evaluation_datapoints` keeps the last row; `evaluator_scores` only appends rows) [LM2] [LM1]
- Weave (Weights & Biases): not found
- MLflow: yes: `override_feedback` "preserves original for audit trails"; columns `overrides` and `valid` [ML3] [ML1]
- Promptfoo: not found
- DeepEval (Confident AI): not found (form fields have versions) [DE8]
- Ragas: not found
- OpenAI Evals: not found
- Inspect AI: yes: `Score.history` is a list of `ScoreEdit` (value, answer, explanation, metadata, `provenance`) [IN2]

**A15. Filter traces by score.**

What the store must be able to do: Fast: "traces (or spans) where score X > 0.8 and tag = Y, newest first, by cursor".

- Langfuse: yes: "Filter traces by score" [LF17]
- LangSmith: yes: `eq(feedback_key, "user_score")`, `eq(feedback_score, 1)` in the filter language [LS9]
- Braintrust: yes: `scores.Factuality > 0.8` in SQL and filters [BT18]
- Datadog LLM Observability: yes for evaluations: `@evaluation.user_satisfaction.value:>5`. Not for feedback: "Support for filtering spans, traces, or sessions by feedback is not available" [DD15] [DD1]
- Arize Phoenix: yes: `annotations['hallucination'].score > 0.5` [PX6]
- Opik (Comet): yes: `feedback_scores.user_rating is_not_empty`; "filter by error status or low feedback scores" [OP21] [OP16]
- Helicone: not found
- Laminar: partly: by tag in the UI; scores and signal events by SQL [LM13] [LM12]
- Weave (Weights & Biases): yes for signals: "Filter bar to narrow results by scorer, agent, score range, or time period" [WV9]
- MLflow: yes: `feedback.rating = 'positive'`, `expectation.<name>` (operators `=`, `!=`, `LIKE`, `ILIKE`, `RLIKE`) [ML14]
- Promptfoo: yes in the viewer: "By metrics, metadata, pass/fail. Operators: `=`, `contains`, `>`, `<`" [PF3]
- DeepEval (Confident AI): yes for annotations: "filters (annotator, field, rating, failure mode, and the item's own properties)" [DE8]
- Ragas: not found
- OpenAI Evals: not found
- Inspect AI: not found

**A16. Charts by score; average score over time.**

What the store must be able to do: Fast: "average of score X per hour or day for traces with filter F"; "count per label per day". A saved sum per (day, score name) helps; a late score must correct it.

- Langfuse: yes: "Trend Over Time" in score analytics; scores are a data source of dashboards [LF9] [LF10]
- LangSmith: yes: "average score for numerical feedback and category counts for categorical feedback"; prebuilt charts show "the top 5 most frequently occurring types" [LS8]
- Braintrust: yes: time series charts with avg and percentile of a measure [BT17]
- Datadog LLM Observability: yes: metrics `ml_obs.evaluation.count` and `ml_obs.evaluation.score` for dashboards and monitors [DD16]
- Arize Phoenix: partly: the project dashboard has "Average Span annotation scores" and "Average trace annotation scores"; no custom charts found [PX7]
- Opik (Comet): yes: "feedback scores, trace count, latency, and cost over time" [OP19] [OP18]
- Helicone: yes: "Visualize how accuracy, hallucination rates, and other metrics evolve" [HE1]
- Laminar: partly: a "progression chart" per evaluation group; dashboards chart traces, spans and signal events [LM6] [LM14]
- Weave (Weights & Biases): yes for signals: a "Trend" chart per signal and a "Score volume" timeline; alerts on scorer metrics [WV9] [WV14]
- MLflow: yes: Quality tab, "a dedicated chart for each assessment type", with a time range and time unit; table `sql_assessment_daily_rollups` [ML13] [ML1]
- Promptfoo: not found
- DeepEval (Confident AI): yes: "Annotation Scores charts each form field over time"; dashboards with "metric data by metric" [DE8] [DE10]
- Ragas: not found
- OpenAI Evals: not found
- Inspect AI: not found

**A17. Score per prompt version or model.**

What the store must be able to do: Fast: "average of score X grouped by a field of the span or trace" (model, prompt version, a metadata key). So a score must join to the facts of its trace, or carry a copy of them.

- Langfuse: yes for prompt versions: "Median score value" per prompt version in the prompt Metrics tab. Per model: not found [LF11]
- LangSmith: partly: any chart can be grouped by a run tag or metadata key; no prompt-version chart found [LS8]
- Braintrust: partly: charts group by any SQL dimension "such as `metadata.model`"; no built-in prompt-version chart found [BT17]
- Datadog LLM Observability: partly: the evaluation metrics have tags `version`, `evaluation_name`, `ml_app`, but no model or prompt tag; "Other tags set on spans are not available" [DD16]
- Arize Phoenix: not found
- Opik (Comet): partly: experiments keep `prompt_versions` and an Experiments dashboard compares scores across runs; a production chart per prompt version or model was not found [OP7] [OP18]
- Helicone: partly: "Evaluate different prompts, models, or configurations with consistent metrics"; the row sort key has `model` [HE1] [HE6]
- Laminar: not found
- Weave (Weights & Biases): partly: feedback rows copy `span_agent_name` and `span_agent_version` for grouping; a chart per prompt version or model was not found [WV3]
- MLflow: not found
- Promptfoo: yes: every result row has a `prompt_idx` and a `provider`; the viewer is a grid of prompts and models [PF1] [PF3]
- DeepEval (Confident AI): partly: experiments compare "prompt variants"; a production chart per prompt version or model was not found [DE13]
- Ragas: not found
- OpenAI Evals: partly: a run records its `model` and `per_model_usage`; you compare runs of one eval [OA2]
- Inspect AI: partly: each log records its model and task args; you compare logs yourself ("compare across runs" by the log API) [IN5] [IN1]


## B. Datasets and experiments (offline evals)

Table B. Rows are features, columns are products. The last two columns count the cells of the row ("yes / partly" of the 10 fixed products, then of the 5 eval-first tools).

| # | Feature | Langfuse | LangSmith | Braintrust | Datadog LLM Observability | Arize Phoenix | Opik (Comet) | Helicone | Laminar | Weave (Weights & Biases) | MLflow | Promptfoo | DeepEval (Confident AI) | Ragas | OpenAI Evals | Inspect AI | 10 fixed: yes / partly | 5 eval-first: yes / partly |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| B1 | Dataset items with input and expected output | yes | yes | yes | yes | yes | yes | partly | yes | yes | yes | yes | yes | yes | yes | yes | 9 / 1 | 5 / 0 |
| B2 | Dataset versions | yes | yes | yes | yes | yes | yes | not found | not found | yes | partly | not found | not found | partly | not found | not found | 7 / 1 | 0 / 1 |
| B3 | Dataset items made from production traces | yes | yes | yes | yes | yes | yes | yes | yes | yes | yes | not found | yes | not found | yes | not found | 10 / 0 | 2 / 0 |
| B4 | Experiments or runs: run a task over a dataset, keep outputs and scores | yes | yes | yes | yes | yes | yes | no | yes | yes | yes | yes | yes | yes | yes | yes | 9 / 0 | 5 / 0 |
| B5 | Compare two or more runs side by side | yes | yes | yes | partly | yes | yes | no | yes | yes | yes | yes | yes | partly | partly | partly | 8 / 1 | 2 / 3 |
| B6 | Per-item diff; regression view | yes | yes | yes | not found | partly | not found | no | yes | yes | partly | yes | yes | not found | not found | not found | 5 / 2 | 2 / 0 |
| B7 | CI use (a test fails when a score drops) | yes | yes | yes | yes | yes | partly | not found | partly | not found | yes | yes | yes | not found | not found | not found | 6 / 2 | 2 / 0 |

### B: the facts behind each cell

**B1. Dataset items with input and expected output.**

What the store must be able to do: Keep items: id, dataset id, input, expected output, metadata. Fast: "the items of dataset D", page by page.

- Langfuse: yes: `input`, `expectedOutput`, `metadata` [LF13]
- LangSmith: yes: Example `inputs`, `outputs`, `metadata` [LS2]
- Braintrust: yes: `input`, `expected`, `metadata`, `tags` [BT9] [BT1]
- Datadog LLM Observability: yes: record `input`, `expected_output`, `metadata` [DD11]
- Arize Phoenix: yes: `input`, `output` (the reference), `metadata` [PX11] [PX1]
- Opik (Comet): yes: `input`, `expected_output`, `metadata`, later a free `data` map [OP1] [OP4]
- Helicone: partly: a dataset row is a saved request and response; no expected-output field found [HE4] [HE8]
- Laminar: yes: datapoint `data`, `target`, `metadata` [LM9] [LM1]
- Weave (Weights & Biases): yes: a `Dataset` is a versioned object with free row fields [WV11]
- MLflow: yes: record `inputs`, `expectations`, optional `outputs`, `tags`, `source` [ML1] [ML6]
- Promptfoo: yes: test cases with `vars` and `assert` [PF4]
- DeepEval (Confident AI): yes: Golden with `input`, `expected_output`, `context`, `expected_tools`, `additional_metadata` [DE4]
- Ragas: yes: `user_input`, `response`, `reference`, `retrieved_contexts`, `reference_contexts` [RG1]
- OpenAI Evals: yes: items with input columns and "ground truth columns"; schema in `data_source_config` [OA7] [OA1]
- Inspect AI: yes: Sample `input`, `target`, `choices`, `id`, `metadata` [IN3]

**B2. Dataset versions.**

What the store must be able to do: Keep old item values. Query: "the items of dataset D as they were at version V (or at time T)".

- Langfuse: yes: each add, update, delete or archive of an item makes a version, by timestamp; "items only, not dataset schemas" [LF12]
- LangSmith: yes: every add, update or delete of examples makes a version; a version is a timestamp (`as_of`) and can have tags [LS10] [LS2]
- Braintrust: yes: "Every change is tracked"; named snapshots (Pro and Enterprise only); "A restore fails if more than 20,000 rows changed" [BT9] [BT10]
- Datadog LLM Observability: yes: integer versions from 0; "Previous versions ... are retained for 90 days"; the active version "3 years" [DD10]
- Arize Phoenix: yes: "Every insert, update, and delete is versioned" (`dataset_versions`, `dataset_example_revisions`) [PX11] [PX1]
- Opik (Comet): yes: "immutable snapshots"; "Every time you modify a dataset ... a new version is automatically created"; version tags [OP15] [OP5]
- Helicone: not found
- Laminar: not found
- Weave (Weights & Biases): yes: datasets are versioned objects ("track, and version examples") [WV11]
- MLflow: partly: a content `digest` per dataset; numbered versions were not found [ML6] [ML1]
- Promptfoo: not found (the config file lives in git; a `datasets` table holds the tests of each eval) [PF1]
- DeepEval (Confident AI): not found
- Ragas: partly: datasets are files (backend `local/csv` and others) that you version yourself [RG4]
- OpenAI Evals: not found
- Inspect AI: not found (`task_version` is on the run) [IN1]

**B3. Dataset items made from production traces.**

What the store must be able to do: Keep on the item the id of its source trace and span. Query: "which items came from trace T". Copy input and output from a span into an item.

- Langfuse: yes: "Add from trace"; `sourceTraceId`, `sourceObservationId` [LF12] [LF13]
- LangSmith: yes: "Add to Dataset" from runs, threads ("at most **100** threads in a single action"), rules and queues; `source_run_id` on the example [LS11] [LS2]
- Braintrust: yes: "Add to dataset" from a log span; the row keeps an `origin` reference [BT11] [BT1]
- Datadog LLM Observability: yes: by hand in the UI or by automation rules (new traces only; "20,000 records per dataset") [DD10] [DD9]
- Arize Phoenix: yes: "add to dataset" from a span; the example keeps `span_rowid` [PX12] [PX1]
- Opik (Comet): yes: from the traces table; the item keeps `source`, `trace_id`, `span_id` [OP15] [OP1]
- Helicone: yes: select requests on the Requests page; the row keeps `origin_request_id` [HE4] [HE8]
- Laminar: yes: "Add to dataset" from a span (input to `data`, output to `target`) [LM10]
- Weave (Weights & Biases): yes: "Add selected rows to a dataset" from the Traces table [WV11]
- MLflow: yes: select traces in the UI and export to a dataset; `source_type`, `source_id` on the record [ML7] [ML1]
- Promptfoo: not found
- DeepEval (Confident AI): yes: "Ingesting goldens from production traces, spans, and threads" [DE15]
- Ragas: not found
- OpenAI Evals: yes: a run can take stored responses as its data source (filter by model, time, metadata, users); "Grade all" on traces [OA2] [OA6]
- Inspect AI: not found

**B4. Experiments or runs: run a task over a dataset, keep outputs and scores.**

What the store must be able to do: Keep a run (id, dataset, dataset version, metadata) and one row per (run, item, repeat) with the output or a trace id. Fast: "all rows of run R with their scores".

- Langfuse: yes: DatasetRun and DatasetRunItem point to a trace; scores sit on the trace. Limit: "experiments do not contain repetitions" [LF13]
- LangSmith: yes: "captures outputs, evaluator scores, and execution traces for every example"; repetitions with `num_repetitions` [LS20] [LS22]
- Braintrust: yes: Experiment with `dataset_id`, `dataset_version`; rows hold output and scores; trials (repeats) [BT1] [BT12]
- Datadog LLM Observability: yes: Experiment with `dataset_id`, `dataset_version`; spans hold output, metrics hold scores; traces "retained for 90 days" [DD11] [DD12]
- Arize Phoenix: yes: `experiments` (with `dataset_version_id`, `repetitions`) and `experiment_runs` (`output`, `trace_id`, `error`) [PX1]
- Opik (Comet): yes: `experiments` and `experiment_items` (experiment, dataset item, trace) [OP1]
- Helicone: no (Experiments deprecated) [HE5]
- Laminar: yes: an evaluation with datapoints (`executor_output`, `scores`, `trace_id`); trials (repeats) [LM2] [LM5]
- Weave (Weights & Biases): yes: `weave.Evaluation` (dataset + scorers) logs each run and its rows as calls [WV13]
- MLflow: yes: `mlflow.genai.evaluate()` makes a run with one trace per row and assessments [ML9] [ML1]
- Promptfoo: yes: `evals` (config, prompts) and `eval_results` (response, score, latency, cost) [PF1]
- DeepEval (Confident AI): yes: Test Run -> Test Case -> Metric Data [DE1]
- Ragas: yes: results are "stored under the `experiments` directory" [RG4] [RG5]
- OpenAI Evals: yes: eval -> run -> output item (datasource item, sample, results) [OA2] [OA3]
- Inspect AI: yes: one log file per run with every sample, its output, events and scores [IN1] [IN4]

**B5. Compare two or more runs side by side.**

What the store must be able to do: Fast: "the rows of run A and run B of dataset D, joined by item id, with all scores"; "average of each score per run".

- Langfuse: yes: pick runs, choose a baseline [LF14]
- LangSmith: yes: "Select two or more experiments and then click **Compare**" [LS12]
- Braintrust: yes: baseline experiment, score deltas per row; summary table of all experiments [BT12]
- Datadog LLM Observability: partly: "Compare offline experiments" is stated; the docs read here show filters and group-by, not a side-by-side screen [DD12] [DD14]
- Arize Phoenix: yes: compare view with a saved baseline experiment [PX13]
- Opik (Comet): yes: "compare them side-by-side"; experiment dashboards with a leaderboard [OP16] [OP18]
- Helicone: no (Experiments deprecated) [HE5]
- Laminar: yes: "Select compared evaluation" picks a baseline run of the same group [LM6]
- Weave (Weights & Biases): yes: "inspect two or more logged evaluations side by side"; the leftmost is the baseline [WV12]
- MLflow: yes: `compare_evaluations()` pairs the rows of two runs and tests the differences; "experimental in MLflow 3.18.0" [ML9]
- Promptfoo: yes: "Compare - Diff against another eval" [PF3]
- DeepEval (Confident AI): yes: "compare two or more versions of your AI app side-by-side, using the same dataset and metrics" [DE13]
- Ragas: partly: "stored in an organized manner for easy comparison"; no compare screen found [RG5]
- OpenAI Evals: partly: each run has a `report_url` and result counts; a side-by-side screen was not found in the pages read [OA2]
- Inspect AI: partly: by code on log files; no side-by-side screen found in the pages read [IN5]

**B6. Per-item diff; regression view.**

What the store must be able to do: Fast: "items where score X of run B is lower than score X of run A", sorted by the difference.

- Langfuse: yes: "inspect the baseline and candidate outputs side by side"; score thresholds narrow the list [LF14]
- LangSmith: yes: red = regressed, green = improved against the source experiment; text diff "only supported for 2 experiments at a time" [LS12]
- Braintrust: yes: "improvements highlighted in green and regressions in red"; diff mode [BT12]
- Datadog LLM Observability: not found
- Arize Phoenix: partly: a baseline that "comparisons are measured against"; a per-item regression filter was not found in the pages read [PX13]
- Opik (Comet): not found
- Helicone: no (Experiments deprecated) [HE5]
- Laminar: yes: every row shows `old → new` per score; rows match by task id [LM6]
- Weave (Weights & Biases): yes: "A per-example results table for comparing outputs row by row"; colored difference badges; "Diff only" [WV12]
- MLflow: partly: paired per-row differences in the API; `insufficient_pairs` "when fewer than six rows could be compared" [ML9]
- Promptfoo: yes: display mode "Different"; "green = added, red = removed" [PF3]
- DeepEval (Confident AI): yes: test cases side by side with "metric scores with deltas" [DE13]
- Ragas: not found
- OpenAI Evals: not found
- Inspect AI: not found

**B7. CI use (a test fails when a score drops).**

What the store must be able to do: A small, fast API query right after the run ends: "average and pass count of each score of run R". The reader must see its own writes.

- Langfuse: yes: GitHub Action `langfuse/experiment-action`; the script raises `RegressionError` [LF15]
- LangSmith: yes: pytest and Vitest/Jest plugins; pass or fail goes to LangSmith under the `pass` feedback key [LS13]
- Braintrust: yes: GitHub Action `braintrustdata/eval-action` posts a PR comment; `bt eval` returns non-zero only "if any eval throws an exception", pass/fail rules need a custom reporter [BT13]
- Datadog LLM Observability: yes: a GitHub Actions template in the docs; pass or fail logic is in the user's script [DD13]
- Arize Phoenix: yes: pytest plugin; "the exit code of the test run becomes your CI gate" [PX14]
- Opik (Comet): partly: test suites with assertions and a pass rule (`runs_per_item`, `pass_threshold`) run from the SDK; no CI action found [OP17]
- Helicone: not found
- Laminar: partly: `lmnr eval` runs the eval files "in CI"; a fail-on-score rule was not found [LM7]
- Weave (Weights & Biases): not found [WV15]
- MLflow: yes: `@mlflow.test` pytest functions; `assert result.passed` [ML10]
- Promptfoo: yes: `promptfoo eval --fail-on-error`; a GitHub Action posts a before and after comparison on the pull request [PF5] [PF6]
- DeepEval (Confident AI): yes: `deepeval` with `pytest`; "only **end-to-end testing** is supported in CI/CD" [DE14]
- Ragas: not found [RG7]
- OpenAI Evals: not found [OA9]
- Inspect AI: not found [IN10]


## C. Online evals (on live traffic)

Table C. Rows are features, columns are products. The last two columns count the cells of the row ("yes / partly" of the 10 fixed products, then of the 5 eval-first tools).

| # | Feature | Langfuse | LangSmith | Braintrust | Datadog LLM Observability | Arize Phoenix | Opik (Comet) | Helicone | Laminar | Weave (Weights & Biases) | MLflow | Promptfoo | DeepEval (Confident AI) | Ragas | OpenAI Evals | Inspect AI | 10 fixed: yes / partly | 5 eval-first: yes / partly |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| C1 | Automatic LLM judge on new traces | yes | yes | yes | yes | not found | yes | no | partly | yes | yes | not found | yes | not found | not found | not found | 7 / 1 | 1 / 0 |
| C2 | Sampling rate | yes | yes | yes | yes | not found | yes | no | yes | yes | yes | not found | yes | not found | not found | not found | 8 / 0 | 1 / 0 |
| C3 | Filters on which traces are judged | yes | yes | yes | yes | not found | yes | no | yes | yes | yes | not found | yes | not found | partly | not found | 8 / 0 | 1 / 1 |
| C4 | Choice of the judge model | yes | yes | yes | yes | partly | yes | no | partly | not found | yes | yes | not found | yes | yes | yes | 6 / 2 | 4 / 0 |
| C5 | Cost control for judges | partly | yes | partly | partly | not found | yes | no | yes | not found | partly | not found | partly | not found | not found | not found | 3 / 4 | 0 / 1 |
| C6 | Code or rule evaluators | yes | yes | yes | yes | partly | yes | no | partly | yes | partly | yes | not found | yes | yes | yes | 6 / 3 | 4 / 0 |
| C7 | Built-in evaluator library | yes | yes | yes | yes | yes | yes | no | not found | yes | yes | yes | yes | yes | yes | yes | 8 / 0 | 5 / 0 |
| C8 | Guardrails that act in the request path | partly | partly | not found | partly | not found | yes | yes | not found | yes | yes | partly | not found | not found | partly | partly | 4 / 3 | 0 / 3 |

### C: the facts behind each cell

**C1. Automatic LLM judge on new traces.**

What the store must be able to do: Tell a worker about new or finished traces (a change feed, or "traces since cursor C"), then take the score as a late write.

- Langfuse: yes, on observations. Trace-level evaluators are deprecated (Cloud: they stop on 2026-11-16) [LF6] [LF7]
- LangSmith: yes, on runs and on threads [LS14] [LS18]
- Braintrust: yes [BT8]
- Datadog LLM Observability: yes, on spans, traces or sessions [DD3]
- Arize Phoenix: not found. Server evaluators run on experiments ("whenever you execute experiments via the Playground"); traces are scored by your own SDK job that logs annotations [PX8] [PX5]
- Opik (Comet): yes, on traces, threads or spans [OP12]
- Helicone: no: "Helicone doesn't run evaluations for you" [HE1]
- Laminar: partly: Signals: an agent reads each finished trace and writes a structured event, not a score [LM12]
- Weave (Weights & Biases): yes: monitors on ops; signals on agent turns [WV8] [WV9]
- MLflow: yes, on traces and on sessions [ML8]
- Promptfoo: not found (runs start from the CLI, CI or the library) [PF9]
- DeepEval (Confident AI): yes (Confident AI), on traces, spans and threads [DE10] [DE11]
- Ragas: not found [RG7]
- OpenAI Evals: not found (evals run when you start a run; "Grade all" on stored traces) [OA6] [OA9]
- Inspect AI: not found [IN10]

**C2. Sampling rate.**

What the store must be able to do: Nothing to keep but the rate in the rule. A stable sample needs a hash of the trace id.

- Langfuse: yes: "sampling rate" per rule (0 to 1 in the schema) [LF7] [LF19]
- LangSmith: yes: "sampling rate" (`sampling_rate`) [LS14] [LS2]
- Braintrust: yes: `sampling_rate` [BT8] [BT1]
- Datadog LLM Observability: yes: "Sampling Rate ... (for example, 10%)" [DD3]
- Arize Phoenix: not found
- Opik (Comet): yes: "a sampling rate" (0 to 1 in the schema) [OP12] [OP6]
- Helicone: no [HE1]
- Laminar: yes for Signals: "sample rate" [LM12]
- Weave (Weights & Biases): yes: "each monitor's filter and sampling rate" [WV8]
- MLflow: yes: "Sample rate" (`ScorerSamplingConfig(sample_rate=0.5)`) [ML8]
- Promptfoo: not found
- DeepEval (Confident AI): yes: "a sample rate (say 5% of production traffic and 100% of staging)" [DE10]
- Ragas: not found
- OpenAI Evals: not found
- Inspect AI: not found

**C3. Filters on which traces are judged.**

What the store must be able to do: The filter of a rule is the filter language of the trace query. It must be cheap to test on one new trace.

- Langfuse: yes: observation type, name, metadata, plus trace userId, sessionId, tags, version [LF6]
- LangSmith: yes: the trace filter language (`filter`, `trace_filter`, `tree_filter`, `thread_filter`) [LS14] [LS2]
- Braintrust: yes: SQL filter (`btql_filter`), span names, scope trace / span / group; "do not support the `!=` operator" [BT8] [BT1]
- Datadog LLM Observability: yes: application plus a query in Datadog query syntax [DD3]
- Arize Phoenix: not found
- Opik (Comet): yes: filters, for example trace name or span type [OP12]
- Helicone: no [HE1]
- Laminar: yes for Signals: "triggers and trace filters"; backfill [LM12]
- Weave (Weights & Biases): yes: monitor filter on the op and its calls [WV8]
- MLflow: yes: "Filter string" [ML8]
- Promptfoo: not found
- DeepEval (Confident AI): yes: filters, span type [DE11]
- Ragas: not found
- OpenAI Evals: partly: a run on stored responses filters by model, date range, metadata, tools [OA2] [OA6]
- Inspect AI: not found

**C4. Choice of the judge model.**

What the store must be able to do: Keep the evaluator name and version on each score, so the scores of two judge versions stay apart.

- Langfuse: yes: project default model or one per evaluator [LF6]
- LangSmith: yes: "Select the desired model from the provided options" [LS23]
- Braintrust: yes: the judge model is chosen per scorer [BT16]
- Datadog LLM Observability: yes: provider account and model per evaluator (your own provider key) [DD3]
- Arize Phoenix: partly: only for dataset evaluators and SDK evals [PX9]
- Opik (Comet): yes: model settings per evaluator [OP12]
- Helicone: no [HE1]
- Laminar: partly: "On Laminar Cloud, Signals run on Laminar's own model" [LM12]
- Weave (Weights & Biases): not found in the pages read
- MLflow: yes: the judge runs through an AI Gateway endpoint [ML8]
- Promptfoo: yes for evals: the grader model is set in the config [PF2]
- DeepEval (Confident AI): not found in the pages read
- Ragas: yes for evals: you pass the judge LLM to the metric [RG3]
- OpenAI Evals: yes: the grader model is set in the grader [OA5]
- Inspect AI: yes for evals: the grader model of `model_graded_qa()` can be set [IN6]

**C5. Cost control for judges.**

What the store must be able to do: Keep the cost and tokens of the judge call (its own trace). Fast: "sum of judge cost per rule per day".

- Langfuse: partly: estimated cost is shown; backfill "up to six months" and "up to 25,000 observations" [LF7] [LF22]
- LangSmith: yes: weekly spend cap per evaluator; "available for OpenAI, Anthropic, and Gemini models"; sampling; OpenAI flex tier [LS15] [LS14]
- Braintrust: partly: sampling and a "Flex" service level; scores are billed (Starter "10k / month", then "$2.50/1k"); no spend cap found [BT8] [BT19]
- Datadog LLM Observability: partly: sampling only; "Span fields used in evaluations are limited to 250 KB each" [DD3]
- Arize Phoenix: not found
- Opik (Comet): yes: "Cost limit (USD) caps the spend of one evaluation"; "not available for span scope"; adaptive truncation [OP12]
- Helicone: no [HE1]
- Laminar: yes for Signals: "usage warnings and hard limits"; "$3.5 on average to process 1k traces of 100k tokens each" (their number) [LM12]
- Weave (Weights & Biases): not found
- MLflow: partly: sample rate; a new judge evaluates only traces "at most one hour old" [ML8]
- Promptfoo: not found
- DeepEval (Confident AI): partly: sample rate per collection and per metric; metric data keeps `evaluation_cost` [DE12] [DE2]
- Ragas: not found
- OpenAI Evals: not found
- Inspect AI: not found

**C6. Code or rule evaluators.**

What the store must be able to do: The same as for a judge: give the span data to the evaluator, take a score back.

- Langfuse: yes: Python or TypeScript; "must complete within 2 seconds"; no network [LF8]
- LangSmith: yes: Python or JavaScript in LangSmith; "You cannot access the internet from a code evaluator" [LS16]
- Braintrust: yes: TypeScript or Python scorers pushed to Braintrust; inline code timeout "240 seconds" [BT15] [BT19]
- Datadog LLM Observability: yes: a JavaScript function on spans, traces or sessions [DD4]
- Arize Phoenix: partly: code evaluators on datasets and in the SDK, not on live traces [PX8]
- Opik (Comet): yes: Python code evaluator, "only appears when Python evaluators are enabled on your Opik deployment" [OP12]
- Helicone: no [HE1]
- Laminar: partly: the schema has `evaluators` and `evaluator_span_paths` tables (an evaluator bound to a span path); no current docs page found [LM3]
- Weave (Weights & Biases): yes: remote scorer (your HTTPS endpoint) and code scorers [WV8]
- MLflow: partly: code scorers run automatically only on a self-hosted server with job containers (experimental) [ML8]
- Promptfoo: yes for evals: `javascript`, `python`, `ruby` assertions [PF2]
- DeepEval (Confident AI): not found (online evals run a metric collection) [DE10]
- Ragas: yes for evals: "Non-LLM-based metrics ... string similarity, BLEU score" [RG3]
- OpenAI Evals: yes: Python graders; "limited to 2 minutes", "2GB of memory", code "less than `256kB`", no network [OA5]
- Inspect AI: yes for evals: custom scorers in Python [IN6]

**C7. Built-in evaluator library.**

What the store must be able to do: Not a store feature. The store needs only free score names.

- Langfuse: yes: a template gallery. Names seen in the docs: "Classify Input Topic", "Detect Out-of-Scope Request", "Detect User Frustration (ALL CAPS)". No full list found [LF6] [LF8] [LF22]
- LangSmith: yes (prompts from the open-source `openevals`): PII Leakage, Prompt Injection, Code Injection, Toxicity, Bias & Fairness, Hallucination, Correctness, Assertions, Conciseness, Code Checker, Answer Relevance, Exact Match, Perceived Error, Language, Support Intent, User Satisfaction, Tone, Task Completion, Knowledge Retention, Plan Adherence, Tool Selection, Trajectory Accuracy [LS17]
- Braintrust: yes (`autoevals`, open source): Factuality, Semantic, Levenshtein, JSON, SQL are named on the page; the full list is in the SDK reference [BT14]
- Datadog LLM Observability: yes. Templates: Failure to Answer, Hallucination, Prompt Injection, Sentiment, Topic Relevancy, Toxicity, Goal Completeness, Tool Selection, Tool Argument Correctness. Managed: Language Mismatch, Sensitive Data Scanning [DD5] [DD6]
- Arize Phoenix: yes: Completeness, Conciseness, Correctness, Exact Match, Faithfulness, Hallucination, Matches Regex, PII Detection, Precision / Recall / F-Score, Refusal, Retrieval Relevance, Tool Invocation, Tool Response Handling, Tool Selection, Toxicity, User Friction [PX10]
- Opik (Comet): yes. Rule templates: Task completion, Hallucination, Moderation, Answer relevance, Tool correctness, Conversational coherence, User frustration. SDK: Equals, Contains, RegexMatch, IsJson, Levenshtein, ROUGE, BLEU, BERTScore, G-Eval, Context Precision, Context Recall, Usefulness, Trajectory Accuracy and more [OP12] [OP20]
- Helicone: no [HE1]
- Laminar: not found
- Weave (Weights & Biases): yes. Scorers: HallucinationFreeScorer, SummarizationScorer, OpenAIModerationScorer, EmbeddingSimilarityScorer, ValidJSONScorer, ValidXMLScorer, PydanticScorer, ContextEntityRecallScorer, ContextRelevancyScorer. Signal presets: User Frustration, Malicious Intent, NSFW, Low Quality Response, User Satisfaction, User Good Intent, Safe-for-Work, Response Quality [WV10] [WV9]
- MLflow: yes: RelevanceToQuery, Correctness, Completeness, Fluency, Safety, Equivalence, Summarization, Guidelines, ExpectationsGuidelines, RetrievalRelevance, RetrievalGroundedness, RetrievalSufficiency, ToolCallCorrectness, ToolCallEfficiency, ConversationCompleteness, ConversationalGuidelines, ConversationalRoleAdherence, ConversationalSafety, ConversationalToolCallEfficiency [ML11]
- Promptfoo: yes: equals, contains, regex, is-json, levenshtein, similar, cost, latency, llm-rubric, factuality, answer-relevance, context-faithfulness, context-recall, context-relevance, g-eval, select-best, moderation, classifier and more [PF2]
- DeepEval (Confident AI): yes (DeepEval): G-Eval, DAG, Task Completion, Step Efficiency, Argument Correctness, Tool Correctness, Plan Adherence, Plan Quality, Answer Relevancy, Faithfulness, Contextual Precision, Contextual Recall, Contextual Relevancy, Turn Relevancy, Role Adherence, Knowledge Retention, Conversation Completeness, Goal Accuracy, Topic Adherence, Hallucination and more [DE16]
- Ragas: yes: Faithfulness, Response Relevancy, Context Precision, Context Recall, Context Entities Recall, Noise Sensitivity, Answer Correctness, Factual Correctness, Semantic Similarity, Aspect Critique, Rubric-based, Summarization, SQL, agent and tool use metrics, traditional NLP metrics [RG6]
- OpenAI Evals: yes (grader types): string_check, text_similarity, score_model, label_model, python, multi [OA5]
- Inspect AI: yes: includes(), match(), pattern(), answer(), exact(), f1(), choice(), math(), model_graded_qa(), model_graded_fact() [IN6]

**C8. Guardrails that act in the request path.**

What the store must be able to do: Not a store feature: it runs before the trace is stored. The store keeps the result as a span or a score with pass or fail.

- Langfuse: partly: only in the AI Gateway (public beta): block, redact or log; "up to 20 guardrails" per organization [LF18]
- LangSmith: partly: only in the LLM Gateway: spend, rate, model access and data protection policies "can block the request"; these are not evaluators [LS21]
- Braintrust: not found
- Datadog LLM Observability: partly: not in LLM Observability; the separate product AI Guard "runs inline" and can block ("Block unsafe" mode) [DD18]
- Arize Phoenix: not found: no built-in guardrail page; the docs index has only a cookbook and a Guardrails AI integration [PX15] [PX16]
- Opik (Comet): yes: "real-time checks that run inline"; five rule types (PII, topics, prompt injection, LLM judge, custom classifier); results in table `guardrails` [OP13] [OP9]
- Helicone: yes, in the gateway by a request header: LLM Security (Meta Prompt Guard, Llama Guard) "Blocks detected threats and returns an error response"; Moderations for "OpenAI models only" [HE10] [HE11]
- Laminar: not found [LM15]
- Weave (Weights & Biases): yes, in your code: guardrails "run in real time before outputs reach users and can block or modify responses"; Python only [WV7]
- MLflow: yes, in the AI Gateway: an LLM judge "either **blocks** the traffic or **sanitizes** (redacts) it"; Pre-LLM or Post-LLM stage [ML12]
- Promptfoo: partly: Enterprise "Adaptive Guardrails": policies made from red team findings; "Your application can use these policies to check requests before calling an LLM" [PF8]
- DeepEval (Confident AI): not found [DE17]
- Ragas: not found [RG7]
- OpenAI Evals: partly: not in Evals; the Agents SDK has input and output guardrails that "Block disallowed user requests before the main model runs" [OA8]
- Inspect AI: partly, inside an eval run only: approvers decide if a tool call may run; reviewers can `terminate` a sample on a tool result [IN8] [IN9]


## D. Human review

Table D. Rows are features, columns are products. The last two columns count the cells of the row ("yes / partly" of the 10 fixed products, then of the 5 eval-first tools).

| # | Feature | Langfuse | LangSmith | Braintrust | Datadog LLM Observability | Arize Phoenix | Opik (Comet) | Helicone | Laminar | Weave (Weights & Biases) | MLflow | Promptfoo | DeepEval (Confident AI) | Ragas | OpenAI Evals | Inspect AI | 10 fixed: yes / partly | 5 eval-first: yes / partly |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| D1 | Annotation queues | yes | yes | partly | yes | not found | yes | not found | yes | yes | yes | not found | yes | not found | not found | not found | 7 / 1 | 1 / 0 |
| D2 | Review tasks and assignments | yes | yes | yes | yes | not found | partly | not found | not found | partly | yes | not found | yes | not found | not found | not found | 5 / 2 | 1 / 0 |
| D3 | End-user feedback (thumbs up/down) linked to a trace | yes | yes | yes | yes | yes | yes | yes | not found | yes | yes | not found | yes | not found | not found | not found | 9 / 0 | 1 / 0 |
| D4 | Inter-annotator features | partly | yes | partly | yes | partly | partly | not found | not found | partly | partly | not found | partly | not found | not found | not found | 2 / 6 | 0 / 1 |

### D: the facts behind each cell

**D1. Annotation queues.**

What the store must be able to do: Keep a queue (name, the score configs to fill) and its items (target kind, target id, status). Fast: "next pending item of queue Q"; "count per status".

- Langfuse: yes: traces, observations or sessions as items [LF16]
- LangSmith: yes: single-run and pairwise queues; items are runs or threads [LS19]
- Braintrust: partly: no named queue object; review mode works on a filtered table and on assigned rows [BT6] [BT5]
- Datadog LLM Observability: yes: "up to 1,000 records" per queue [DD8]
- Arize Phoenix: not found (the docs index has no "queue" page) [PX16]
- Opik (Comet): yes: queues of traces or threads [OP14] [OP3]
- Helicone: not found [HE13]
- Laminar: yes: labeling queues; items have the shape of a dataset datapoint (`data`, `target`, `metadata`) [LM11]
- Weave (Weights & Biases): yes [WV6] [WV4]
- MLflow: yes: review queues, "experimental (added in MLflow 3.14.0)" [ML5]
- Promptfoo: not found [PF9]
- DeepEval (Confident AI): yes: queues of traces, spans, threads or test cases [DE7]
- Ragas: not found [RG7]
- OpenAI Evals: not found [OA9]
- Inspect AI: not found [IN10]

**D2. Review tasks and assignments.**

What the store must be able to do: Keep who an item is assigned to or locked by, and who completed it. Fast: "pending items of user U".

- Langfuse: yes: "Assign users to the queue (optional)"; table `annotation_queue_assignments` [LF16] [LF19]
- LangSmith: yes: "Use assigned reviewers", "Number of reviewers per run", reservations [LS19]
- Braintrust: yes: "assign rows in logs, experiments, and datasets to team members"; email and Slack notice [BT5]
- Datadog LLM Observability: yes: reviewer list and assignments by the queue owner; email on assignment [DD8]
- Arize Phoenix: not found
- Opik (Comet): partly: "Annotators per item" and a "Lock timeout"; no assignment of one item to one named person found [OP14]
- Helicone: not found
- Laminar: not found ("multiple people can label in parallel") [LM11]
- Weave (Weights & Biases): partly: per-annotator progress and work claiming (`annotator_queue_items_progress`); naming one person for one item was not found [WV4]
- MLflow: yes: "pick one or more reviewers"; needs server authentication [ML5]
- Promptfoo: not found
- DeepEval (Confident AI): yes: "assign a team member to annotate the items you're queueing"; the "Annotators" tab shows assigned items [DE7]
- Ragas: not found
- OpenAI Evals: not found
- Inspect AI: not found

**D3. End-user feedback (thumbs up/down) linked to a trace.**

What the store must be able to do: Take a score from a browser with only a trace id, with a key that can do nothing else. A score should also find its span by a tag value (the app's own message id).

- Langfuse: yes: the browser SDK sends a score with the trace id [LF17]
- LangSmith: yes: `create_feedback` with the run or trace id; presigned URLs for browsers [LS5] [LS6]
- Braintrust: yes: `logFeedback()` with the span id; scores, expected value, comment [BT2]
- Datadog LLM Observability: yes: `event_kind` "feedback" with `submitter.id`, joined by span, trace, session or a `feedback_join_key` [DD1] [DD7]
- Arize Phoenix: yes: an annotation on the span id from your app [PX4]
- Opik (Comet): yes: a feedback score on the trace id from the SDK [OP10]
- Helicone: yes: a boolean `rating` by request id [HE2] [HE9]
- Laminar: not found [LM15]
- Weave (Weights & Biases): yes: reactions (thumbs up/down), notes and custom payloads on a call; `creator` can be an end user [WV5] [WV1]
- MLflow: yes: `log_feedback` on the trace id with source `HUMAN` [ML3] [ML2]
- Promptfoo: not found
- DeepEval (Confident AI): yes: thumbs or 5-star `rating` with `trace_uuid`, `span_uuid` or `thread_id` [DE6] [DE5]
- Ragas: not found
- OpenAI Evals: not found
- Inspect AI: not found

**D4. Inter-annotator features.**

What the store must be able to do: Keep one score per (target, name, author), not one per (target, name). Query: "all values of score X on target T, by author".

- Langfuse: partly: score analytics compares two scores (Cohen's Kappa, F1, overall agreement). No view per annotator found [LF9]
- LangSmith: yes: several reviewers per item; the API gives per-key reviews with a state `agreed` / `disagreed` / `none` and a `final` answer [LS19] [LS2]
- Braintrust: partly: each reviewer's scores are kept apart as "review spans"; numeric scores are averaged; a hover shows how many reviews match or diverge. No agreement statistic found [BT4]
- Datadog LLM Observability: yes: "Final scores": "Compare individual annotator responses, resolve disagreements"; no agreement statistic found [DD8]
- Arize Phoenix: partly: several annotations of one name on one span with different `identifier` values and a `user_id`; no agreement view found [PX4] [PX1]
- Opik (Comet): partly: one score row per author; "Use 2 or more when you need agreement between experts"; no agreement statistic found [OP14] [OP2]
- Helicone: not found
- Laminar: not found
- Weave (Weights & Biases): partly: "Multi-annotator support with work claiming and expiration"; no agreement statistic found [WV4] [WV15]
- MLflow: partly: source id per annotator; status is shared, "the first to finish a trace clears it for the whole team"; no agreement view found [ML5] [ML2]
- Promptfoo: not found
- DeepEval (Confident AI): partly: "Alignment" compares metric results with human answers (confusion matrix); it is judge against human, not human against human [DE9]
- Ragas: not found
- OpenAI Evals: not found
- Inspect AI: not found


## E. The data model behind it, per product

Open-source products: tables read in the schema files at the commit named. Closed products: the objects of the public API. Field names are copied as written.

### Langfuse

Read at commit `969a060` and in the docs on 2026-11-29.

- **Score** (ClickHouse table `scores` [LF20]): `id`, `timestamp`, `project_id`, `trace_id` (nullable since migration 0014), `session_id`, `dataset_run_id`, `observation_id`, `name`, `value` Float64, `string_value`, `long_string_value`, `data_type`, `source` (`API`, `EVAL`, `ANNOTATION` [LF1]), `comment`, `metadata` map, `author_user_id`, `config_id`, `queue_id`, `execution_trace_id` (the trace of the judge call), `created_at`, `updated_at`, `event_ts`, `is_deleted`. Engine: ReplacingMergeTree(event_ts, is_deleted). Sort key: (`project_id`, `toDate(timestamp)`, `name`, `id`). Bloom filter indexes on `id` and on (project, trace, observation). "Each Score references **exactly one** of `Trace`, `Observation`, `Session`, or `DatasetRun`" [LF1].
- **ScoreConfig** (Postgres `score_configs` [LF19]): `id`, `project_id`, `name`, `data_type` (CATEGORICAL, NUMERIC, BOOLEAN, TEXT), `is_archived`, `min_value`, `max_value`, `categories` JSON, `description`.
- **Dataset** (Postgres `datasets` [LF19]): `id`, `project_id`, `name` (unique per project), `description`, `metadata`, `input_schema`, `expected_output_schema`, remote experiment webhook fields.
- **DatasetItem** (Postgres `dataset_items` [LF19]): key (`id`, `project_id`, `valid_from`); `status` (ACTIVE, ARCHIVED), `input`, `expected_output`, `metadata`, `source_trace_id`, `source_observation_id`, `dataset_id`, `valid_from`, `valid_to`, `is_deleted`. The version of a dataset is a timestamp: an item row is live at time T when `valid_from <= T < valid_to`.
- **DatasetRun** (Postgres `dataset_runs` [LF19]): `id`, `project_id`, `name` (unique per dataset), `description`, `metadata`, `dataset_id`.
- **DatasetRunItem** (ClickHouse `dataset_run_items_rmt` [LF21]): `id`, `project_id`, `dataset_run_id`, `dataset_item_id`, `dataset_id`, `trace_id`, `observation_id`, `error`, plus copies of the run (`dataset_run_name`, `dataset_run_metadata`, `dataset_run_created_at`) and of the item (`dataset_item_input`, `dataset_item_expected_output`, `dataset_item_metadata`, `dataset_item_version`). Sort key: (`project_id`, `dataset_id`, `dataset_run_id`, `id`). The outputs of a run are not copied: they are the trace.
- **AnnotationQueue** (Postgres [LF19]): `annotation_queues` (`id`, `name`, `description`, `score_config_ids[]`, `project_id`); `annotation_queue_items` (`queue_id`, `object_id`, `object_type` TRACE / OBSERVATION / SESSION, `status` PENDING / COMPLETED, `locked_at`, `locked_by_user_id`, `annotator_user_id`, `completed_at`); `annotation_queue_assignments` (`queue_id`, `user_id`).
- **Online evaluators** (Postgres [LF19]): `EvaluationRule` (`target_object`, `filter` JSON, `sampling` decimal, `delay` ms, `time_scope`), `Evaluator` / `EvaluatorVersion`, `EvalTemplate`, `JobExecution` (one row per judge run).

### LangSmith

Closed product. Read in the docs and the public OpenAPI spec [LS2] on 2026-11-29. The storage tables are not public; these are the API objects.

- **Feedback** (`FeedbackSchema` [LS2], [LS1]): `id`, `key`, `score` (number, integer or boolean), `value` (number, boolean, string or object), `comment`, `correction` (object or string), `run_id`, `trace_id`, `session_id` (the tracing project or experiment), `start_time` (of the run; "lets LangSmith process the feedback quicker" [LS1]), `is_root`, `feedback_thread_id`, `feedback_group_id`, `comparative_experiment_id`, `feedback_source` (`type` such as `api`, `app`, `evaluator`; `user_id`; `metadata`), `extra`, `created_at`, `modified_at`. Create also takes `feedback_config`, `feedback_config_id`, `error`, `extend_trace_retention`.
- **FeedbackConfig** [LS2]: `type` (`continuous`, `categorical`, `freeform`), `min`, `max`, `categories` (`value` number, `label`), `allows_multiple_categories`. Stored per workspace as `FeedbackConfigSchema`: `feedback_key`, `feedback_config`, `is_lower_score_better`, `is_enforced`, `is_deleted`.
- **Dataset** [LS2]: `id`, `name`, `description`, `data_type`, `inputs_schema_definition`, `outputs_schema_definition`, `transformations`, `metadata`, `example_count`, `session_count` (number of experiments), `baseline_experiment_id`, `modified_at`. **DatasetVersion**: `as_of` (timestamp), `tags`.
- **Example** (the dataset item) [LS2]: `id`, `dataset_id`, `inputs`, `outputs`, `metadata`, `name`, `source_run_id`, `source_trace_id`, `source_session_id`, `source_thread_id`, `attachment_urls`, `created_at`, `modified_at`.
- **Experiment** = a `TracerSession` (the same object as a tracing project) with `reference_dataset_id` [LS2]. It carries rollups: `run_count`, `latency_p50`, `latency_p99`, `total_tokens`, `total_cost`, `error_rate`, `feedback_stats`, `session_feedback_stats`, `test_run_number`. Each row of an experiment is a run (trace) with a reference to its example; scores are Feedback on that run [LS20].
- **ComparativeExperiment** (pairwise) [LS2]: `id`, `name`, `reference_dataset_id`, `experiments_info[]`, `feedback_stats`.
- **AnnotationQueue** [LS2]: `id`, `name`, `description`, `queue_type` (`single`, `pairwise`), `num_reviewers_per_item`, `enable_reservations`, `reservation_minutes`, `reviewer_access_mode`, `assigned_reviewers[]`, `default_dataset`, `source_rule_id`, rubric items (`feedback_key`, `description`, `is_required`, `required_if`, `visible_if`, `feedback_config`). **Queue item**: `id`, `queue_id`, `item_type` (`RUN`, `THREAD`), `run_id`, `thread_id`, `added_at`, `last_reviewed_time`. **Reviews per key**: `reviews[]` (`answer`, `ls_user_id`), `state` (`agreed`, `disagreed`, `none`), `final`, `final_set_by`.
- **Rule / online evaluator** (`RunRulesSchema` [LS2]): `sampling_rate`, `filter`, `trace_filter`, `tree_filter`, `thread_filter`, `evaluators[]`, `code_evaluators[]`, `add_to_dataset_id`, `add_to_annotation_queue_id`, `webhooks[]`, `backfill_from`, `spend_limit` (`limit_usd`, `window`), `group_by` (`thread_id`, `trajectory_id`).

### Braintrust

Closed product. Read in the docs and the public OpenAPI spec [BT1] on 2026-11-29. The engine tables (Brainstore) are not public; these are the API objects.

- **There is no score table.** A score is a field of a span row. All three row types have the same shape [BT1]:
  - **ProjectLogsEvent** (a production span): `id`, `_xact_id`, `created`, `org_id`, `project_id`, `input`, `output`, `expected`, `error`, `scores` (map name -> number 0..1), `metadata`, `tags`, `metrics`, `context`, `span_id`, `span_parents`, `root_span_id`, `is_root`, `span_attributes`, `origin`, `comments[]`, `audit_data[]`, `classifications`, `facets`, `_async_scoring_state`.
  - **ExperimentEvent** (a row of an experiment): the same fields with `experiment_id`.
  - **DatasetEvent** (a dataset row): `id`, `_xact_id`, `created`, `project_id`, `dataset_id`, `input`, `expected`, `metadata`, `tags`, `span_id`, `root_span_id`, `origin` (`object_type`, `object_id`, `id`, `_xact_id` of the source row), `comments[]`, `audit_data[]`.
- **Feedback** [BT1]: a merge into an existing row by `id`: `scores`, `expected`, `comment`, `metadata`, `tags`, `source` (`app`, `api`, `external`). "These scores will be merged into the existing scores".
- **Human review with several people** [BT4]: "Braintrust stores each reviewer's scores independently as dedicated review spans attached to the parent span"; the parent span holds the average.
- **ProjectScore** (the score config) [BT1]: `id`, `project_id`, `name`, `description`, `score_type` (`slider`, `categorical`, `weighted`, `minimum`, `maximum`, `online`, `free-form`), `categories` (`name`, `value`), `config` (`multi_select`, `destination`, `online`, `condition`, `object_types`).
- **Versions** [BT1]: every row has a transaction id `_xact_id`; "Transaction ids are monotonically increasing over time and can be used to retrieve a versioned snapshot". **DatasetSnapshot**: `id`, `dataset_id`, `name`, `xact_id`.
- **Experiment** [BT1]: `id`, `project_id`, `name`, `repo_info`, `commit`, `base_exp_id` (the default baseline), `dataset_id`, `dataset_version`, `parameters_id`, `metadata`, `tags`.
- **Online rule** (`OnlineScoreConfig` [BT1]): `sampling_rate`, `scorers[]`, `btql_filter`, `apply_to_root_span`, `apply_to_span_names`, `scope` (span, trace or group), `service_tier` (`standard`, `flex`), `skip_logging`. Each scorer run is logged as a score span in the trace [BT8].
- **Annotation queue**: no object found. Assignment is a field of the row (the "Assigned to" column [BT5]).

### Datadog LLM Observability

Closed product. Read in the public docs repo at commit `aff325a` on 2026-11-29. The storage is not public; these are the API objects.

- **EvalMetric** (evaluation or feedback) [DD1]: `id`, `event_kind` (`evaluation`, `feedback`), `eval_scope` (`span`, `trace`, `session`, `external`), `join_on` (a `span` with `span_id` + `trace_id`, or a `tag` key and value), `span_id` / `trace_id` / `session_id` / `feedback_join_key` (feedback targets), `submitter` (`id`, `type`), `timestamp_ms`, `ml_app`, `metric_type` (`categorical`, `score`, `boolean`, `json`, `text`), `label` (the name), `categorical_value`, `score_value`, `boolean_value`, `json_value`, `text_value`, `status` (`OK`, `WARN`, `ERROR`), `error`, `assessment` (`pass`, `fail`), `reasoning`, `tags`.
- **Join by tag**: an evaluation can find its span by a tag key and value (for example `msg_id`), so the app does not need to keep the span id [DD1].
- **Aggregates** [DD16]: two metrics, `ml_obs.evaluation.count` and `ml_obs.evaluation.score` (a distribution), with tags `assessment`, `env`, `evaluation_name`, `evaluation_source`, `evaluation_version`, `is_feedback`, `metric_type`, `ml_app`, `service`, `value`, `version`. Metrics are kept "15 months".
- **Dataset** [DD11]: `id`, `name`, `description`, `metadata`, `current_version` (int), `created_at`, `updated_at`. **Record**: `id`, `dataset_id`, `input`, `expected_output`, `metadata`, `created_at`, `updated_at`. "Maximum field size is 10MB" [DD10].
- **Experiment** [DD11]: `id`, `project_id`, `dataset_id`, `dataset_version`, `name`, `description`, `metadata`, `config`, `aggregate_data` ("Pre-computed aggregate metrics for this experiment run (eval score distributions, token costs, error rates)").
- **Experiment events** [DD11]: `spans[]` (`trace_id`, `span_id`, `project_id`, `dataset_id`, `name`, `start_ns`, `duration`, `tags`, `status`, `meta.input`, `meta.output`, `meta.expected_output`, `meta.error`) and `metrics[]` (`span_id`, `metric_type`, `timestamp_ms`, `label`, `score_value` / `categorical_value` / `boolean_value` / `json_value`, `metadata`, `metric_source` `custom` or `summary`, `reasoning`, `assessment`, `tags`).
- **Annotation queue** [DD8]: name, project, description, a label schema (each label: type, required, pass/fail "assessment criteria", reasoning), a reviewer list, assignments, "final scores" per interaction. The API object was not read.

### Arize Phoenix

Open source (Postgres or SQLite). Read at commit `2676de0` [PX1] and in the docs on 2026-11-29.

- **Four annotation tables with one shape** [PX1]: `span_annotations` (`span_rowid`), `trace_annotations` (`trace_rowid`), `project_session_annotations` (`project_session_id`), `document_annotations` (`span_rowid`, `document_position`). Fields: `name`, `label` (string, nullable), `score` (float, nullable), `explanation`, `metadata`, `annotator_kind` (`LLM`, `CODE`, `HUMAN`, `DECISION`, `AGENT`), `identifier`, `source` (`API`, `APP`), `user_id`, `created_at`, `updated_at`. Unique key: (`name`, target row, `identifier`). So one name can have many values on one span if the identifiers differ.
- **AnnotationConfig** [PX1]: `annotation_configs` (`name` unique, `config` JSON: categorical, continuous or freeform) and `project_annotation_configs` (project to config).
- **Dataset** [PX1]: `datasets` (`name` unique, `description`, `metadata`, `user_id`); `dataset_versions` (`dataset_id`, `description`, `metadata`, `created_at`); `dataset_examples` (`dataset_id`, `span_rowid` nullable = the source span, `external_id`); `dataset_example_revisions` (`dataset_example_id`, `dataset_version_id`, `input`, `output`, `metadata`, `content_hash`, `revision_kind`). An example at version V is its last revision with version <= V. Also `dataset_splits`.
- **Experiment** [PX1]: `experiments` (`dataset_id`, `dataset_version_id`, `name`, `description`, `repetitions`, `metadata`, `project_name`); `experiment_runs` (`experiment_id`, `dataset_example_id`, `repetition_number`, `trace_id`, `output`, `start_time`, `end_time`, `prompt_token_count`, `completion_token_count`, `error`); `experiment_run_annotations` (`experiment_run_id`, `name`, `annotator_kind`, `label`, `score`, `explanation`, `trace_id` of the evaluator call, `error`, `metadata`, `start_time`, `end_time`).
- **Evaluators** [PX1]: tables `Evaluator`, `LLMEvaluator`, `CodeEvaluator`, `BuiltinEvaluator`, `DatasetEvaluators` (an evaluator attached to a dataset).
- **Annotation queue**: no table found in `models.py`.

### Opik (Comet)

Open source (ClickHouse for data, MySQL for settings). Read at commit `ae3af5e` and in the docs on 2026-11-29.

- **feedback_scores** (ClickHouse [OP1]): `entity_id`, `entity_type` (`span`, `trace`, later `thread`), `project_id`, `workspace_id`, `name`, `category_name`, `value` decimal, `reason`, `source` (`sdk`, `ui`, later `online_scoring`), `created_at`, `last_updated_at`. Engine ReplacingMergeTree(`last_updated_at`); sort key (`workspace_id`, `project_id`, `entity_type`, `entity_id`, `name`). So there is one live value per (entity, name).
- **authored_feedback_scores** (ClickHouse [OP2]): the same plus `author`, `created_by`, `last_updated_by`; sort key ends in (`entity_id`, `author`, `name`). One live value per (entity, author, name). A later migration (000090) adds a source queue id to scores and comments.
- **feedback_definitions** (MySQL [OP8]): `id`, `name` (unique per workspace), `type` (`numerical`, `categorical`, later `boolean`), `details` JSON, `workspace_id`.
- **datasets** (MySQL) and **dataset_items** (ClickHouse [OP1]): `workspace_id`, `dataset_id`, `id`, `source` (`sdk`, `manual`, `span`, `trace`), `trace_id`, `span_id`, `input`, `expected_output`, `metadata`.
- **Versions**: `dataset_versions` (MySQL [OP5]: `id`, `dataset_id`, `version_hash`, `items_total`, `items_added`, `items_modified`, `items_deleted`, `change_description`, `metadata`), `dataset_version_tags`, and `dataset_item_versions` (ClickHouse [OP4]: a full copy of each item per version: `dataset_item_id`, `dataset_version_id`, `data` map, `metadata`, `source`, `trace_id`, `span_id`, `tags`, `data_hash`).
- **experiments** (ClickHouse [OP1], later columns): `workspace_id`, `dataset_id`, `id`, `name`, `metadata`, `prompt_versions`, `dataset_version_id`, `type`, `status`, `experiment_scores`, `tags`. **experiment_items**: `id`, `experiment_id`, `dataset_item_id`, `trace_id`. The output and the scores of an item are the trace and its feedback scores.
- **experiment_aggregates** (ClickHouse [OP7]): saved sums per experiment: `trace_count`, `experiment_items_count`, `duration_percentiles`, `feedback_scores_percentiles`, `feedback_scores_avg`, `total_estimated_cost_sum`, `usage_avg`, later `pass_rate`.
- **annotation_queues** (ClickHouse [OP3]): `id`, `project_id`, `name`, `description`, `instructions`, `scope` (`trace`, `thread`), `comments_enabled`, `feedback_definitions[]`, later `annotators_per_item`, `lock_timeout_seconds`. **annotation_queue_items**: (`queue_id`, `item_id`). **annotation_queue_item_history**.
- **automation_rules** (MySQL [OP6]): `project_id`, `action`, `name`, `sampling_rate` (0 to 1), later `enabled`, filters, scope; `automation_rule_evaluators` (`type`, `code` JSON).
- **guardrails** (ClickHouse [OP9]): `entity_id`, `entity_type`, `secondary_entity_id`, `name`, `result` (`passed`, `failed`), `config`, `details`.

### Helicone

Open source (ClickHouse for requests, Postgres for settings). Read at commit `9254d10` and in the docs on 2026-11-29. Helicone logs one row per LLM request; it has no span tree (F22).

- **Scores** (ClickHouse `request_response_rmt` [HE6]): a column `scores Map(LowCardinality(String), Int64)` on the request row, with bloom filter indexes on the map keys and values. Engine ReplacingMergeTree(`updated_at`); sort key (`organization_id`, `provider`, `model`, `user_id`, `request_created_at`, `request_id`). A new score rewrites the request row.
- **Score names** (Postgres `score_attribute` [HE7]): has `value_type` and `evaluator_id`. The create statement was not read.
- **Feedback** (Postgres `feedback` [HE9]): `id`, `response_id` (unique), `rating` boolean, `created_at`. One rating per response.
- **Dataset** (Postgres [HE8]): `helicone_dataset` (the dataset, soft delete with `deleted_at`) and `helicone_dataset_row` (`id`, `origin_request_id`, `organization_id`, `dataset_id`, `created_at`). A row is a pointer to a request.
- **Evaluators** (Postgres [HE7]): `evaluator` (`scoring_type`, `llm_template`, `name`), `online_evaluators` (`evaluator`, `config`). The docs now say Helicone does not run evaluations [HE1].
- **Experiments, annotation queues**: experiments are deprecated [HE5]; no queue table or page found.

### Laminar

Open source (ClickHouse and Postgres). Read at commit `95cc998` and in the docs on 2026-11-29.

- **evaluator_scores** (ClickHouse [LM1], also in Postgres [LM3]): `id`, `span_id`, `project_id`, `name`, `source`, `evaluator_id`, `score` Float64, `created_at`. MergeTree; sort key (`project_id`, `name`, `created_at`). A score on a span, numbers only.
- **evaluation_scores** (ClickHouse [LM1]): `project_id`, `group_id`, `timestamp`, `evaluation_id`, `evaluation_datapoint_id`, `name`, `value` Float64, `trace_id`. Sort key (`project_id`, `group_id`, `timestamp`, `evaluation_id`, `name`): made for "score X of group G over time".
- **evaluations** (Postgres [LM3]): `id`, `project_id`, `name`, `group_id` (default "default"), `metadata`, `created_at`. A group is the line that links runs for comparison.
- **evaluation_datapoints** (ClickHouse [LM2]): `id`, `evaluation_id`, `project_id`, `trace_id`, `updated_at`, `data`, `target`, `metadata`, `executor_output`, `index`, `dataset_id`, `dataset_datapoint_id`, `dataset_datapoint_created_at`, `group_id`, `scores` (a JSON string). ReplacingMergeTree(`updated_at`); sort key (`project_id`, `evaluation_id`, `id`). The row copies input, target and output, and also points to the trace.
- **dataset_datapoints** (ClickHouse [LM1]): `id`, `dataset_id`, `project_id`, `created_at`, `data`, `target`, `metadata`. Sort key (`project_id`, `dataset_id`, `created_at`). No version column.
- **tags** (ClickHouse [LM4]): `project_id`, `class_id`, `span_id`, `name`, `label_source`, `created_at`; `tag_classes` in Postgres [LM3].
- **labeling_queues** (Postgres [LM3]): `id`, `name`, `project_id`, `annotation_schema`. Items hold `data`, `target`, `metadata` and a state: new, modified, approved [LM11].
- **Signals** [LM12]: an instruction plus a JSON schema; each run on a trace can write one signal event with the schema fields. Events are queried by SQL.

### Weave (Weights & Biases)

The trace server left the public repo on 2026-10-13 (F22). Schema read at commit `a1dfc3a`, the last public one; the live schema can differ. Docs read on 2026-11-29 (they now live at docs.coreweave.com).

- **feedback** (ClickHouse [WV1]): `id`, `project_id`, `weave_ref` (the object or call the feedback is about), `wb_user_id`, `creator` (free text, "for feedback that originated with end users"), `created_at`, `feedback_type`, `payload_dump` (JSON; its shape depends on the type). Engine ReplacingMergeTree; sort key (`project_id`, `weave_ref`, `wb_user_id`, `id`).
- **Feedback types**: `wandb.reaction.1`, `wandb.note.1`, custom types, `wandb.annotation.*` (human, with `annotation_ref`), `wandb.runnable.*` (machine scorer, with `runnable_ref`, `call_ref` = the scorer's own call, `trigger_ref`) [WV2].
- **Typed score columns added later** [WV3]: `scorer_tags` Array(String), `scorer_tag_reasons`, `scorer_tag_confidences`, `scorer_ratings` Map(String, Float64), `scorer_rating_reasons`, `scorer_rating_confidences`; copies of span facts for fast grouping (`span_agent_name`, `span_agent_version`, `span_status_code`, `span_conversation_id`, `span_trace_id`) and `scorer_trace_id` (the judge's own trace, used to price the judge call). The migration says why: "allows for efficient queries on agent data ... `spans` remains the source of truth".
- **Score config**: an `AnnotationSpec` object (a versioned Weave object) with a JSON field schema [WV5].
- **Datasets, evaluations**: no own tables. A `Dataset` is a versioned object with table rows; an evaluation run is a tree of calls (the run, then one predict-and-score call per row) [WV11] [WV13].
- **annotation_queues** (ClickHouse [WV4]): `id`, `project_id`, `name`, `description`, `scorer_refs[]`, `created_by`, `deleted_at`. **annotation_queue_items**: `id`, `queue_id`, `call_id`, `call_started_at`, `call_ended_at`, `call_op_name`, `call_trace_id`, `display_fields[]`, `added_by`. **annotator_queue_items_progress**: `queue_item_id`, `queue_id`, `annotator_id`, `annotation_state`. "same call can be in multiple queues".

### MLflow

Open source (any SQL database). Read at commit `c5d9a5b` [ML1] and in the docs on 2026-11-29.

- **assessments** (one table for feedback and expectations [ML1]): `assessment_id`, `trace_id`, `span_id` (nullable), `run_id` (nullable), `experiment_id`, `name`, `assessment_type` (feedback or expectation), `value` (text), `aggregate_value` (float) and `is_numeric_value` (for sums), `error`, `rationale`, `source_type` (`HUMAN`, `LLM_JUDGE`, `CODE`), `source_id`, `overrides` (the id of the assessment this one replaces), `valid` (false on the replaced one), `assessment_metadata`, `created_timestamp`, `last_updated_timestamp`, `trace_timestamp_ms`. Indexes: (`trace_id`, `created_timestamp`), (`run_id`, `created_timestamp`), `last_updated_timestamp`, `assessment_type`.
- **sql_assessment_daily_rollups** [ML1]: `experiment_id`, `rollup_day`, `metric_name`, `grouping_set`, `sample_count`, `sum_value`, `min_value`, `max_value`. A saved sum per day and name. There is also a rebuild queue (`sql_trace_rollup_rebuild_queue`): a late score marks its day for a new sum.
- **evaluation_datasets** [ML1]: `dataset_id`, `workspace`, `name`, `schema`, `profile`, `digest`. **evaluation_dataset_records**: `dataset_record_id`, `dataset_id`, `inputs`, `outputs`, `expectations`, `tags`, `source`, `source_id`, `source_type`, `created_time`, `last_update_time`.
- **Runs**: no run-item table was found. An assessment carries both `trace_id` and `run_id` [ML1], so the rows of an evaluation run are traces, and `compare_evaluations()` pairs the rows of two runs [ML9].
- **Scorers** [ML1]: `scorers`, `scorer_versions`, and `online_scoring_configs` (`scorer_id`, `sample_rate`, `experiment_id`, `filter_string`).
- **Review queues** [ML1]: `label_schemas` (`schema_id`, `experiment_id`, `name`, `type`, `instruction`, `enable_comment`), `review_queues` (`queue_id`, `experiment_id`, `name`, `queue_type`, `created_by`), `review_queue_users` (`queue_id`, `user_id`), `review_queue_items` (`queue_id`, `item_type`, `item_id`, `status`, `completed_by`, `completed_time_ms`), `review_queue_label_schemas`.
- **Gateway guardrails** [ML1]: `SqlGatewayGuardrail`, `SqlGatewayGuardrailConfig`.

### Promptfoo

Open source test tool (SQLite on the user's machine). Read at commit `42ee857` [PF1] and in the docs on 2026-11-29.

- **evals**: `id`, `created_at`, `author`, `description`, `results` (JSON summary), `config` (the full config), `prompts`, `vars`, `runtime_options`, `is_redteam`.
- **eval_results** (one row per prompt x test x provider): `id`, `eval_id`, `prompt_idx`, `test_idx`, `test_case` (JSON), `prompt` (JSON), `prompt_id`, `provider` (JSON), `latency_ms`, `cost`, `response` (JSON), `error`, `failure_reason`, `success` (boolean), `score` (real), `grading_result` (JSON: per-assertion results), `named_scores` (JSON map name -> number), `metadata`, `created_at`, `updated_at`.
- **datasets**: `id`, `tests` (JSON), `created_at`; link table `evals_to_datasets`. **prompts**: `id`, `prompt`. **tags** and link tables.
- **traces** / **spans** (for evals, OTLP in): `traces` (`trace_id`, `evaluation_id`, `test_case_id`, `metadata`), `spans` (`trace_id`, `span_id`, `parent_span_id`, `name`, `start_time`, `end_time`, `attributes`, `status_code`).
- The whole model is: a run is a grid; each cell keeps its input, output, pass/fail, one total score, and a map of named scores.

### DeepEval (open source) and Confident AI (the closed platform)

DeepEval code read at commit `1257139`; Confident AI docs read on 2026-11-29. The platform tables are not public. The SDK types below are what the SDK sends.

- **MetricData** (one result of one metric [DE2]): `name`, `threshold`, `success` (boolean), `score` (float), `reason`, `strict_mode`, `evaluation_model`, `error`, `evaluation_cost`, `input_tokens`, `output_tokens`, `verbose_logs`. A result is a number, a threshold and a pass flag together.
- **Test run -> test case -> metric data** [DE1] [DE3]: a test case holds `name`, `input`, `actual_output`, `expected_output`, `context`, `retrieval_context`, `tools_called`, `expected_tools`, `token_cost`, token counts, `completion_time`, `tags`, plus `success`, `metrics_data`, `run_duration`, `evaluation_cost`. A conversational test case holds `turns[]`, `scenario`, `expected_outcome`.
- **Dataset -> golden** [DE1] [DE4]: `input`, `actual_output`, `expected_output`, `context`, `retrieval_context`, `additional_metadata`, `comments`, `tools_called`, `expected_tools`, `source_file`, `name`, `custom_column_key_values`. "a golden does not contain the outcome/output of a particular interaction".
- **Metric collection** [DE1] [DE12]: a named group of metrics with settings per metric (threshold, strict mode, reasoning, sample rate), single-turn or multi-turn. It is the unit that an online evaluation task runs.
- **Annotation** [DE5]: `rating` (int), `type` (`THUMBS_RATING`, `FIVE_STAR_RATING`), `trace_uuid` / `span_uuid` / `thread_id`, `expected_output`, `expected_outcome`, `explanation`, `user_id`.
- **Annotation queue** [DE7]: items are traces, spans, threads or test cases; item states: in progress, draft, deferred, completed; assignment to a team member.

### Ragas

Open source library. No server and no database: data lives in Python objects and in files. Read at commit `8c63f10` and in the docs on 2026-11-29.

- **SingleTurnSample** [RG1]: `user_input`, `retrieved_contexts`, `reference_contexts`, `retrieved_context_ids`, `reference_context_ids`, `response`, `multi_responses`, `reference`, `rubrics`.
- **MultiTurnSample** [RG1]: `user_input` (a list of human, AI and tool messages), `reference`, `reference_tool_calls`, `rubrics`, `reference_topics`.
- **EvaluationDataset** [RG1]: a list of samples with `name` and `backend`.
- **EvaluationResult** [RG1]: `scores` (a list with one map metric -> value per sample), `dataset`, `binary_columns`, `cost_cb`, `traces`, `run_id`.
- **MetricResult** [RG2]: `value` (string for discrete, number for numeric, list for ranking), `reason`, `traces` (only `input` and `output`).
- **Storage** [RG4]: "Evaluation Datasets ... stored under the `datasets` directory", "Evaluation Results ... stored under the `experiments` directory", through a backend such as `local/csv`.
- What it shows for a store: the RAG fields (`retrieved_contexts`, `reference_contexts`) are first-class inputs of the common metrics.

### OpenAI Evals (the platform's Evals API and dashboard)

Closed product. Read in the guides and in the public SDK types (commit `f2b2399`) on 2026-11-29.

- **eval** [OA1]: `id`, `name`, `created_at`, `metadata`, `data_source_config` (a JSON schema for the items, or `logs` / stored completions with a metadata filter), `testing_criteria[]` (graders, each with a name and a `pass_threshold`).
- **eval.run** [OA2]: `id`, `eval_id`, `name`, `model`, `status`, `created_at`, `metadata`, `data_source` (a file, inline rows, or stored responses picked by `created_after`, `created_before`, `model`, `metadata`, `users`, `tools`, text search), `result_counts` (`total`, `passed`, `failed`, `errored`), `per_testing_criteria_results[]` (`testing_criteria`, `passed`, `failed`), `per_model_usage[]`, `report_url`, `error`.
- **eval.run.output_item** [OA3]: `id`, `run_id`, `eval_id`, `datasource_item` (the row), `datasource_item_id`, `status`, `sample` (`input[]`, `output[]`, `model`, `usage`, `finish_reason`, `temperature`, `seed`, `error`), `results[]` (`name`, `passed`, `score`, `type`, `sample`).
- The shape is the same as the others: a definition, a run, and one row per item that keeps the input, the output and one result per grader. The run keeps saved counts per grader.

### Inspect AI (UK AI Security Institute)

Open source framework. No database: one log file per run (`.eval`, a binary format, or `.json`) [IN4]. Read at commit `32f7dfe` on 2026-11-29.

- **EvalLog** (the file [IN1]): `version`, `status`, `eval` (EvalSpec), `plan`, `results`, `stats`, `error`, `invalidated`, `log_updates`, `tags`, `metadata`, `samples[]`, `reductions[]`.
- **EvalSpec** [IN1]: `eval_set_id`, `eval_id`, `run_id`, `created`, `task`, `task_id`, `task_version`, `task_args`, `solver`, model and dataset facts, `tags`.
- **EvalSample** [IN1]: `id`, `epoch` (the repeat number), `input`, `choices`, `target`, `messages[]`, `output`, `scores` (map scorer -> Score), `metadata`, `store`, `events[]` (the full transcript of model and tool calls), `model_usage`, times, `error`.
- **Score** [IN2]: `value` (string, int, float, bool, or a list or map of these), `answer`, `explanation`, `reason`, `metadata`, `history` (list of **ScoreEdit**: the changed `value`, `answer`, `explanation`, `metadata`, and `provenance`).
- **EvalResults** [IN1]: `total_samples`, `completed_samples`, `scores[]` (EvalScore: `name`, `scorer`, `reducer`, `scored_samples`, `unscored_samples`, `metrics` map).
- **Sample** (dataset item [IN3]): `input`, `choices`, `target`, `id`, `metadata`, `sandbox`, `files`, `setup`.
- What it shows for a store: repeats are first-class (`epoch`, reducers), and a score keeps its edit history inside the score.


## What the tables say (facts, with counts of the 10 fixed products)

Each count below is a count of cells or of the data-model notes above.

1. **Target of a score.** 10 of 10 can put a score on a span-level unit (A2). 7 of 10 have the trace as its own target, 3 partly (A1). 5 of 10 have the session as its own target (Langfuse, LangSmith, Datadog, Phoenix, Opik), 4 partly (A3). 7 of 10 score a row of an experiment directly, 2 partly through the trace of the row (A4).
2. **Where a score lives.** 8 of 10 keep a score as its own record with the id of its target: Langfuse `scores`, LangSmith feedback, Datadog EvalMetric, Phoenix annotation tables, Opik `feedback_scores`, Laminar `evaluator_scores`, Weave `feedback`, MLflow `assessments`. 2 of 10 keep scores as a map on the span row: Braintrust (`scores`), Helicone (`scores` column).
3. **Shape of the value.** 5 of 10 keep a number and a text label in one record (Langfuse `value` + `string_value`, LangSmith `score` + `value`, Phoenix `score` + `label`, Opik `value` + `category_name`, MLflow `value` + `aggregate_value`). 3 keep only a number (Braintrust 0 to 1, Helicone integers, Laminar floats). Datadog has one field per type. Weave has a JSON payload per type and, later, typed columns for tags and ratings.
4. **Text.** 7 of the 8 record-style products have a text next to the value: `comment` (Langfuse, LangSmith), `explanation` (Phoenix), `reason` (Opik), `reasoning` (Datadog), `rationale` (MLflow), `scorer_rating_reasons` and notes (Weave). Laminar's `evaluator_scores` has none. A text as the score value itself is rarer and has limits: Langfuse "1-500 characters", Weave notes 1024 characters, Datadog `text` "only for feedback events".
5. **Late and changed scores.** 8 of 10 take a late score and let it change, 2 partly (A13). Only 1 of 10 keeps the history as a feature (MLflow: `override_feedback`, columns `overrides` and `valid`); 2 partly (LangSmith `correction`, Braintrust `audit_data`); 4 say or show overwrite: Langfuse, Phoenix, Opik, Helicone (A14). Of the 5 eval-first tools, Inspect AI keeps an edit list inside each score.
6. **The replace key differs.** Langfuse: `id` + `name` + date. Phoenix: (name, target, `identifier`). Opik: (target, name), and (target, author, name) in the newer table. MLflow: the assessment id. Braintrust and Helicone: the name inside the map of the row.
7. **Two people, one score name.** 5 of 10 can keep one value per person: Phoenix (`identifier`), Opik (`author` in the key), Braintrust ("review spans"), Weave (`wb_user_id` in the key), LangSmith (reviews per key and user). 2 of 10 show agreement or disagreement to the user (LangSmith, Datadog); Langfuse compares two score names with Cohen's Kappa (D4).
8. **Charts.** 8 of 10 chart scores over time, 2 partly (A16). 4 keep saved sums for it: MLflow (`sql_assessment_daily_rollups`, with a rebuild queue), Opik (`experiment_aggregates`), Datadog (metrics `ml_obs.evaluation.*`, experiment `aggregate_data`), LangSmith (`feedback_stats` on the project object).
9. **Score by model or prompt version.** 1 of 10 has it as a named feature (Langfuse, per prompt version); 6 give it through a general "group by a tag or metadata key" or through experiments; 3 not found (A17). Weave copies `span_agent_name` and `span_agent_version` onto each feedback row "for efficient queries".
10. **Datasets.** 9 of 10 have items with an input and an expected output, Helicone partly (B1). 10 of 10 make items from production traces, and keep the source id on the item (B3). 7 of 10 have versions (B2), in two ways: by time or transaction (Langfuse `valid_from` / `valid_to`, LangSmith `as_of`, Braintrust `_xact_id`), or by version rows (Phoenix revisions, Opik a full copy per version, Datadog integers, Weave object versions).
11. **Experiments.** 9 of 10 have them; Helicone removed its own (B4). In all 9, a row of a run is a trace or points to one: `trace_id` on the row (Langfuse, Phoenix, Opik, Laminar), or the row is a span or run (LangSmith, Braintrust, Datadog, Weave), or the score carries `trace_id` and `run_id` (MLflow). Phoenix and Laminar also copy the output into the row; Langfuse and Laminar copy the item's input and expected output.
12. **Repeats.** 6 of 10 document repeats of one item in one run (LangSmith `num_repetitions`, Braintrust trials, Phoenix `repetitions`, Laminar trials, Opik `runs_per_item`, Datadog multiple runs). Langfuse says: "experiments do not contain repetitions".
13. **Compare.** 8 of 10 compare runs side by side, Datadog partly (B5). 5 of 10 show which items got worse (B6). 6 of 10 document a CI path, 2 partly (B7). Rows are matched by the dataset item (or a task id), not by position.
14. **Online judges.** 7 of 10 run a judge on new traces (C1). The docs of Langfuse, Braintrust, Opik and Weave say that a worker runs it after the trace is stored and writes the score later; no product read here runs the judge inside the store. 8 of 10 have a sampling rate (C2) and a filter (C3). 3 of 10 have a money limit (LangSmith weekly cap, Opik cost limit per evaluation, Laminar usage limits) (C5).
15. **Judges on whole sessions need a "quiet" signal.** LangSmith waits for an "idle time", Braintrust for an "Idle timeout" ("Defaults to 30 seconds"), Opik for a "cooldown period" ("default ... is 15 minutes").
16. **The judge call is a trace too.** 4 products link a score to the trace of the judge that made it: Langfuse (`execution_trace_id`), Braintrust ("score span"), Weave (`scorer_trace_id`, `call_ref`), Phoenix (`experiment_run_annotations.trace_id`). Datadog can trace its evaluators ("Trace Evaluations").
17. **Guardrails.** 4 of 10 yes, 3 partly (C8). All of them run in a gateway or in the app code, before or beside the model call. None runs in the trace store.
18. **Queues.** 7 of 10 have annotation queues, Braintrust partly (D1); 5 of 10 assign work to a named person (D2). Queue data is small and lives in the settings database or in small tables (Langfuse and MLflow in SQL; Opik and Weave in ClickHouse tables with updates).
19. **End-user feedback.** 9 of 10 take it as a score with a trace or span id (D3). Datadog also joins by a tag value or a "feedback join key", so the app does not need the span id.
20. **Limits seen in the docs** (their words): Braintrust scores "between 0 and 1"; Helicone "Integer values required" and a "10 minute delay"; Langfuse text scores "1-500 characters", backfill "up to 25,000 observations", code evaluators "within 2 seconds"; Datadog queues "up to 1,000 records", queue sampling "Up to 5%", fields for judges "limited to 250 KB each", no filter by feedback; Weave "At most 10 tags are kept per result"; LangSmith "at most **100** threads in a single action"; Braintrust "A restore fails if more than 20,000 rows changed"; OpenAI Python graders "limited to 2 minutes".


## What I could not find

- **Storage tables of the closed products** (LangSmith, Braintrust, Datadog, Confident AI, OpenAI). Only API objects are public.
- **Weave's schema of today.** The public repo no longer has the trace server; the tables here are from commit `a1dfc3a`.
- **Score history** (A14) for Datadog, Laminar and Weave; it is rare everywhere.
- **Score by model or prompt version as a named feature** (A17): only Langfuse (prompt versions). Not found for Phoenix, Laminar, MLflow.
- **Datadog:** how one evaluation is updated or replaced; a side-by-side screen for experiments; the per-item regression view; the API object of an annotation queue.
- **Braintrust:** guardrails; a named queue object; a money cap for online scoring.
- **Phoenix:** judges on live traces run by the server (the docs show them on experiments and in your own SDK job); annotation queues; a built-in guardrail.
- **Helicone:** category scores, a filter by score, score configs in the docs, dataset versions, queues. The create statement of `score_attribute` was not read.
- **Laminar:** scores on sessions, dataset versions, end-user feedback, a docs page for span evaluators (the tables exist), built-in evaluators, guardrails.
- **Weave:** how to choose the judge model for a signal, a cost limit, a CI path, an update call for feedback.
- **Opik:** a per-item regression view; a CI action.
- **MLflow:** numbered dataset versions; where a session-level score is stored (the table has no session column).
- **The 5 eval-first tools:** most cells for traces, online evals and human review (see the limits at the top). Dataset versions were not found for any of the 5 as a product feature.
- **Agreement statistics between two human annotators:** not found in any product. LangSmith and Datadog show agree or disagree per item; Langfuse compares two score names.
- **Search inside score comments:** not found in any product.
- **Prices of evals:** not in scope; only Braintrust's score price and Laminar's own cost number are quoted.
- **No "docs unclear" case** (two pages that disagree) was found.
- **Nothing was run.** No number in this file is a measurement of ours.


## Sources per product

All read on 2026-11-29. A key such as [LF1] in the text above is a link to the source below.

### Langfuse

- LF1: Scores data model (Score and ScoreConfig objects). <https://langfuse.com/docs/evaluation/scores/data-model>
- LF2: Scores overview (types, ways to create). <https://langfuse.com/docs/evaluation/scores/overview>
- LF3: Scores via API/SDK (idempotency key). <https://langfuse.com/docs/evaluation/evaluation-methods/scores-via-sdk>
- LF4: FAQ: how to update traces, observations and scores. <https://langfuse.com/faq/all/tracing-data-updates>
- LF5: Scores via UI. <https://langfuse.com/docs/evaluation/evaluation-methods/scores-via-ui>
- LF6: LLM-as-a-Judge. <https://langfuse.com/docs/evaluation/evaluation-methods/llm-as-a-judge>
- LF7: Evaluation concepts (evaluators, rules, backfill). <https://langfuse.com/docs/evaluation/core-concepts>
- LF8: Code evaluators. <https://langfuse.com/docs/evaluation/evaluation-methods/code-evaluators>
- LF9: Score analytics. <https://langfuse.com/docs/evaluation/scores/score-analytics>
- LF10: Custom dashboards. <https://langfuse.com/docs/metrics/features/custom-dashboards>
- LF11: Link prompts to traces (metrics per prompt version). <https://langfuse.com/docs/prompt-management/features/link-to-traces>
- LF12: Datasets (add from trace, versioning). <https://langfuse.com/docs/evaluation/experiments/datasets>
- LF13: Experiments data model. <https://langfuse.com/docs/evaluation/experiments/data-model>
- LF14: Compare experiments. <https://langfuse.com/docs/evaluation/experiments/compare-experiments>
- LF15: Experiments in CI/CD. <https://langfuse.com/docs/evaluation/experiments/experiments-ci-cd>
- LF16: Annotation queues. <https://langfuse.com/docs/evaluation/evaluation-methods/annotation-queues>
- LF17: User feedback. <https://langfuse.com/docs/observability/features/user-feedback>
- LF18: AI Gateway guardrails (beta). <https://langfuse.com/docs/gateway/features/guardrails>
- LF19: Postgres schema (Prisma), commit 969a060. <https://github.com/langfuse/langfuse/blob/969a060d200e6a6b9edd133dd1c3d9ff3fbffc99/packages/shared/prisma/schema.prisma>
- LF20: ClickHouse `scores` table (later columns in 0010, 0012, 0017, 0030, 0034 of the same folder). <https://github.com/langfuse/langfuse/blob/969a060d200e6a6b9edd133dd1c3d9ff3fbffc99/packages/shared/clickhouse/migrations/canonical/0003_scores.up.sql>
- LF21: ClickHouse `dataset_run_items_rmt` table. <https://github.com/langfuse/langfuse/blob/969a060d200e6a6b9edd133dd1c3d9ff3fbffc99/packages/shared/clickhouse/migrations/canonical/0024_dataset_run_items.up.sql>
- LF22: Evaluate production traffic. <https://langfuse.com/docs/evaluation/get-started/online>
- LF23: Decision model evaluators. <https://langfuse.com/docs/evaluation/evaluation-methods/decision-models>
- LF24: Experiments via UI. <https://langfuse.com/docs/evaluation/experiments/experiments-via-ui>

### LangSmith

- LS1: Feedback data format. <https://docs.langchain.com/langsmith/feedback-data-format>
- LS2: LangSmith OpenAPI spec (schemas FeedbackSchema, FeedbackCreateSchema, FeedbackUpdateSchema, FeedbackConfig, Dataset, DatasetVersion, Example, TracerSession, ComparativeExperiment, AnnotationQueueSchema, annotationqueues.*, RunRulesSchema). <https://api.smith.langchain.com/openapi.json>
- LS3: Set up feedback criteria (feedback tags). <https://docs.langchain.com/langsmith/set-up-feedback-criteria>
- LS4: Annotate traces and runs inline. <https://docs.langchain.com/langsmith/annotate-traces-inline>
- LS5: Log user feedback using the SDK. <https://docs.langchain.com/langsmith/attach-user-feedback>
- LS6: Collect feedback with presigned URLs. <https://docs.langchain.com/langsmith/presigned-feedback-tokens>
- LS7: How to audit evaluator scores (corrections). <https://docs.langchain.com/langsmith/audit-evaluator-scores>
- LS8: Dashboards. <https://docs.langchain.com/langsmith/dashboards>
- LS9: Filter traces. <https://docs.langchain.com/langsmith/filter-traces-in-application>
- LS10: Manage datasets (versions). <https://docs.langchain.com/langsmith/manage-datasets>
- LS11: Create and manage datasets in the UI. <https://docs.langchain.com/langsmith/manage-datasets-in-application>
- LS12: How to compare experiment results. <https://docs.langchain.com/langsmith/compare-experiment-results>
- LS13: How to run evaluations with pytest. <https://docs.langchain.com/langsmith/pytest>
- LS14: Set up LLM-as-a-judge online evaluators. <https://docs.langchain.com/langsmith/online-evaluations-llm-as-judge>
- LS15: Track and limit evaluator spend. <https://docs.langchain.com/langsmith/evaluator-spend>
- LS16: Set up online code evaluators. <https://docs.langchain.com/langsmith/online-evaluations-code>
- LS17: Manage evaluators (prebuilt templates). <https://docs.langchain.com/langsmith/evaluators>
- LS18: Set up multi-turn online evaluators. <https://docs.langchain.com/langsmith/online-evaluations-multi-turn>
- LS19: Use annotation queues. <https://docs.langchain.com/langsmith/annotation-queues>
- LS20: Evaluation concepts. <https://docs.langchain.com/langsmith/evaluation-concepts>
- LS21: How the LLM Gateway works. <https://docs.langchain.com/langsmith/llm-gateway-how-it-works>
- LS22: How to evaluate with repetitions. <https://docs.langchain.com/langsmith/repetition>
- LS23: How to define an LLM-as-a-judge evaluator. <https://docs.langchain.com/langsmith/llm-as-judge>

### Braintrust

- BT1: Braintrust OpenAPI spec, commit d6f6172 (schemas ProjectLogsEvent, ExperimentEvent, DatasetEvent, ProjectScore, Feedback*Item, Experiment, Dataset, DatasetSnapshot, OnlineScoreConfig). <https://github.com/braintrustdata/braintrust-openapi/blob/d6f6172b011e2d9a92415592e9d7c98b8a68c1af/openapi/spec.json>
- BT2: Capture user feedback. <https://docs.braintrust.dev/instrument/user-feedback>
- BT3: Set up human review (review score types). <https://docs.braintrust.dev/annotate/human-review/index>
- BT4: Review with multiple reviewers. <https://docs.braintrust.dev/annotate/human-review/multiple-reviewers>
- BT5: Manage review work (assign rows). <https://docs.braintrust.dev/annotate/human-review/manage-review-work>
- BT6: Score traces and datasets. <https://docs.braintrust.dev/annotate/human-review/score-traces>
- BT7: Scorers and classifiers. <https://docs.braintrust.dev/evaluate/write-scorers>
- BT8: Score production traces (online scoring). <https://docs.braintrust.dev/evaluate/score-online>
- BT9: Datasets. <https://docs.braintrust.dev/annotate/datasets/index>
- BT10: Manage datasets (snapshots). <https://docs.braintrust.dev/annotate/datasets/manage>
- BT11: Create datasets (promote traces from logs). <https://docs.braintrust.dev/annotate/datasets/create>
- BT12: Compare experiments. <https://docs.braintrust.dev/evaluate/compare-experiments>
- BT13: Run experiments in CI/CD. <https://docs.braintrust.dev/evaluate/run-in-ci>
- BT14: Autoevals. <https://docs.braintrust.dev/evaluate/autoevals>
- BT15: Custom code evaluators. <https://docs.braintrust.dev/evaluate/custom-code>
- BT16: LLM-as-a-judge evaluators. <https://docs.braintrust.dev/evaluate/llm-as-a-judge>
- BT17: Build charts. <https://docs.braintrust.dev/observe/dashboards/build-charts>
- BT18: Filter and search logs. <https://docs.braintrust.dev/observe/filter>
- BT19: Plans and limits. <https://docs.braintrust.dev/plans-and-limits>
- BT20: Track dataset performance. <https://docs.braintrust.dev/annotate/datasets/track-performance>

### Datadog LLM Observability

- DD1: HTTP API reference: Evaluations API, object EvalMetric (docs repo, commit aff325a; live page: https://docs.datadoghq.com/llm_observability/instrument/api/). <https://github.com/DataDog/documentation/blob/aff325a0ac5b4fbe1bec98c18eb0b7a099766765/hugo/content/en/llm_observability/instrument/api.md>
- DD2: Evaluations overview. <https://github.com/DataDog/documentation/blob/aff325a0ac5b4fbe1bec98c18eb0b7a099766765/hugo/content/en/llm_observability/investigate/evaluations/_index.md>
- DD3: Custom LLM-as-a-judge evaluators. <https://github.com/DataDog/documentation/blob/aff325a0ac5b4fbe1bec98c18eb0b7a099766765/hugo/content/en/llm_observability/investigate/evaluations/llm_as_a_judge_evaluations/_index.md>
- DD4: Code evaluators. <https://github.com/DataDog/documentation/blob/aff325a0ac5b4fbe1bec98c18eb0b7a099766765/hugo/content/en/llm_observability/investigate/evaluations/code_evaluations.md>
- DD5: LLM-as-a-judge evaluator templates. <https://github.com/DataDog/documentation/blob/aff325a0ac5b4fbe1bec98c18eb0b7a099766765/hugo/content/en/llm_observability/investigate/evaluations/llm_as_a_judge_evaluations/template_evaluations.md>
- DD6: Managed evaluators. <https://github.com/DataDog/documentation/blob/aff325a0ac5b4fbe1bec98c18eb0b7a099766765/hugo/content/en/llm_observability/investigate/evaluations/managed_evaluations/_index.md>
- DD7: End-user feedback. <https://github.com/DataDog/documentation/blob/aff325a0ac5b4fbe1bec98c18eb0b7a099766765/hugo/content/en/llm_observability/investigate/evaluations/end_user_feedback.md>
- DD8: Annotation queues. <https://github.com/DataDog/documentation/blob/aff325a0ac5b4fbe1bec98c18eb0b7a099766765/hugo/content/en/llm_observability/investigate/annotation_queues.md>
- DD9: Automation rules. <https://github.com/DataDog/documentation/blob/aff325a0ac5b4fbe1bec98c18eb0b7a099766765/hugo/content/en/llm_observability/configure/automation_rules.md>
- DD10: Datasets. <https://github.com/DataDog/documentation/blob/aff325a0ac5b4fbe1bec98c18eb0b7a099766765/hugo/content/en/llm_observability/improve/datasets.md>
- DD11: Offline experiments API (objects Dataset, Record, Experiment, Span, Metric). <https://github.com/DataDog/documentation/blob/aff325a0ac5b4fbe1bec98c18eb0b7a099766765/hugo/content/en/llm_observability/guide/offline_experiments_api.md>
- DD12: Offline experiments guide. <https://github.com/DataDog/documentation/blob/aff325a0ac5b4fbe1bec98c18eb0b7a099766765/hugo/content/en/llm_observability/guide/offline_experiments.md>
- DD13: Advanced experiment runs (multiple runs, CI/CD). <https://github.com/DataDog/documentation/blob/aff325a0ac5b4fbe1bec98c18eb0b7a099766765/hugo/content/en/llm_observability/guide/advanced_experiment_runs.md>
- DD14: Analyzing experiment results. <https://github.com/DataDog/documentation/blob/aff325a0ac5b4fbe1bec98c18eb0b7a099766765/hugo/content/en/llm_observability/guide/analyzing_experiment_results.md>
- DD15: Querying spans and traces. <https://github.com/DataDog/documentation/blob/aff325a0ac5b4fbe1bec98c18eb0b7a099766765/hugo/content/en/llm_observability/investigate/querying.md>
- DD16: Metrics (evaluation metrics). <https://github.com/DataDog/documentation/blob/aff325a0ac5b4fbe1bec98c18eb0b7a099766765/hugo/content/en/llm_observability/investigate/metrics.md>
- DD17: Evaluator versions. <https://github.com/DataDog/documentation/blob/aff325a0ac5b4fbe1bec98c18eb0b7a099766765/hugo/content/en/llm_observability/investigate/evaluations/llm_as_a_judge_evaluations/evaluator_versions.md>
- DD18: AI Guard (a separate security product). <https://github.com/DataDog/documentation/blob/aff325a0ac5b4fbe1bec98c18eb0b7a099766765/hugo/content/en/security/ai_guard/_index.md>
- DD19: Prompt tracking. <https://github.com/DataDog/documentation/blob/aff325a0ac5b4fbe1bec98c18eb0b7a099766765/hugo/content/en/llm_observability/instrument/prompt_tracking.md>

### Arize Phoenix

- PX1: Database models (SQLAlchemy), commit 2676de0: span_annotations, trace_annotations, document_annotations, project_session_annotations, annotation_configs, datasets, dataset_versions, dataset_examples, dataset_example_revisions, experiments, experiment_runs, experiment_run_annotations. <https://github.com/Arize-ai/phoenix/blob/2676de0e37cf14b50c41061a9e2c0922c974eff8/src/phoenix/db/models.py>
- PX2: Annotating traces (concept). <https://arize.com/docs/phoenix/tracing/llm-traces/how-to-annotate-traces>
- PX3: Annotating in the UI (annotation configs). <https://arize.com/docs/phoenix/tracing/how-to-tracing/feedback-and-annotations/annotating-in-the-ui>
- PX4: Capture feedback (REST /v1/span_annotations). <https://arize.com/docs/phoenix/tracing/how-to-tracing/feedback-and-annotations/capture-feedback>
- PX5: Evaluating traces (SDK, then log the results). <https://arize.com/docs/phoenix/tracing/how-to-tracing/feedback-and-annotations/evaluating-phoenix-traces>
- PX6: Filter expressions. <https://arize.com/docs/phoenix/tracing/how-to-tracing/filter-expressions>
- PX7: Metrics dashboard. <https://arize.com/docs/phoenix/tracing/llm-traces/metrics>
- PX8: Server evals (dataset evaluators). <https://arize.com/docs/phoenix/evaluation/server-evals/overview>
- PX9: Server LLM evaluators. <https://arize.com/docs/phoenix/evaluation/server-evals/llm-evaluators>
- PX10: Pre-built metrics. <https://arize.com/docs/phoenix/evaluation/pre-built-metrics>
- PX11: Datasets concepts. <https://arize.com/docs/phoenix/datasets-and-experiments/concepts-datasets>
- PX12: Creating datasets (from spans). <https://arize.com/docs/phoenix/datasets-and-experiments/how-to-datasets/creating-datasets>
- PX13: Run experiments (baseline, repetitions, resume). <https://arize.com/docs/phoenix/datasets-and-experiments/how-to-experiments/running-experiments>
- PX14: Eval CI with pytest. <https://arize.com/docs/phoenix/datasets-and-experiments/how-to-experiments/eval-ci-with-pytest>
- PX15: Cookbook: designing realtime guardrails. <https://arize.com/docs/phoenix/cookbook/guardrails/designing-realtime-guardrails>
- PX16: Docs index (searched for "queue", "online", "guardrail"). <https://arize.com/docs/phoenix/llms.txt>

### Opik (Comet)

- OP1: ClickHouse init, commit ae3af5e: feedback_scores, dataset_items, experiments, experiment_items. <https://github.com/comet-ml/opik/blob/ae3af5e1cf31bb9b471d3476849976acd066b0f1/apps/opik-backend/src/main/resources/liquibase/db-app-analytics/migrations/000001_init_script.sql>
- OP2: ClickHouse `authored_feedback_scores` (one row per author). <https://github.com/comet-ml/opik/blob/ae3af5e1cf31bb9b471d3476849976acd066b0f1/apps/opik-backend/src/main/resources/liquibase/db-app-analytics/migrations/000035_add_authored_feedback_scores_table.sql>
- OP3: ClickHouse `annotation_queues` (items: 000039; annotators per item: 000085; item history: 000124). <https://github.com/comet-ml/opik/blob/ae3af5e1cf31bb9b471d3476849976acd066b0f1/apps/opik-backend/src/main/resources/liquibase/db-app-analytics/migrations/000037_add_annotation_queues_table.sql>
- OP4: ClickHouse `dataset_item_versions`. <https://github.com/comet-ml/opik/blob/ae3af5e1cf31bb9b471d3476849976acd066b0f1/apps/opik-backend/src/main/resources/liquibase/db-app-analytics/migrations/000047_add_dataset_item_versions_table.sql>
- OP5: MySQL `dataset_versions`, `dataset_version_tags`. <https://github.com/comet-ml/opik/blob/ae3af5e1cf31bb9b471d3476849976acd066b0f1/apps/opik-backend/src/main/resources/liquibase/db-app-state/migrations/000036_add_dataset_versions_tables.sql>
- OP6: MySQL `automation_rules`, `automation_rule_evaluators`. <https://github.com/comet-ml/opik/blob/ae3af5e1cf31bb9b471d3476849976acd066b0f1/apps/opik-backend/src/main/resources/liquibase/db-app-state/migrations/000009_add_automation_rule_tables.sql>
- OP7: ClickHouse `experiment_aggregates`, `experiment_item_aggregates`. <https://github.com/comet-ml/opik/blob/ae3af5e1cf31bb9b471d3476849976acd066b0f1/apps/opik-backend/src/main/resources/liquibase/db-app-analytics/migrations/000060_create_experiment_stats_tables.sql>
- OP8: MySQL init: `feedback_definitions` (boolean type added in 000032). <https://github.com/comet-ml/opik/blob/ae3af5e1cf31bb9b471d3476849976acd066b0f1/apps/opik-backend/src/main/resources/liquibase/db-app-state/migrations/000001_init_script.sql>
- OP9: ClickHouse `guardrails`. <https://github.com/comet-ml/opik/blob/ae3af5e1cf31bb9b471d3476849976acd066b0f1/apps/opik-backend/src/main/resources/liquibase/db-app-analytics/migrations/000018_add_guardrails.sql>
- OP10: Log user feedback. <https://www.comet.com/docs/opik/tracing/advanced/annotate_traces>
- OP11: Feedback definitions. <https://www.comet.com/docs/opik/administration/workspace-settings/feedback_definitions>
- OP12: Online evaluation rules. <https://www.comet.com/docs/opik/production/online-evaluation/rules>
- OP13: Guardrails overview. <https://www.comet.com/docs/opik/guardrails/overview>
- OP14: Annotation queues. <https://www.comet.com/docs/opik/evaluation/annotation_queues>
- OP15: Manage datasets (versions). <https://www.comet.com/docs/opik/evaluation/advanced/manage_datasets>
- OP16: Evaluation concepts. <https://www.comet.com/docs/opik/evaluation/concepts>
- OP17: Building test suites. <https://www.comet.com/docs/opik/evaluation/advanced/building-test-suites>
- OP18: Dashboards. <https://www.comet.com/docs/opik/tracing/dashboards/dashboards>
- OP19: Production monitoring. <https://www.comet.com/docs/opik/tracing/dashboards/production_monitoring>
- OP20: Metrics overview (built-in metrics). <https://www.comet.com/docs/opik/evaluation/metrics/overview>
- OP21: Export data (filter strings). <https://www.comet.com/docs/opik/tracing/advanced/export-data>

### Helicone

- HE1: Eval scores. <https://docs.helicone.ai/features/advanced-usage/scores>
- HE2: User feedback. <https://docs.helicone.ai/features/advanced-usage/feedback>
- HE3: REST: add session feedback. <https://docs.helicone.ai/rest/session/post-v1session-feedback>
- HE4: Datasets. <https://docs.helicone.ai/features/datasets>
- HE5: Experiments (deprecated). <https://docs.helicone.ai/features/experiments>
- HE6: ClickHouse `request_response_rmt` (column `scores`), commit 9254d10. <https://github.com/Helicone/helicone/blob/9254d10e5f11af76912f050e6198f274abc2f005/clickhouse/migrations/schema_41_request_response_replacing_merge_tree.sql>
- HE7: Postgres `online_evaluators`, `score_attribute.evaluator_id`. <https://github.com/Helicone/helicone/blob/9254d10e5f11af76912f050e6198f274abc2f005/supabase/migrations/20241212204905_online_evaluators.sql>
- HE8: Postgres `helicone_dataset`, `helicone_dataset_row`. <https://github.com/Helicone/helicone/blob/9254d10e5f11af76912f050e6198f274abc2f005/supabase/migrations/20240813035740_helicone-dataset-row.sql>
- HE9: Postgres `feedback`. <https://github.com/Helicone/helicone/blob/9254d10e5f11af76912f050e6198f274abc2f005/supabase/migrations/20230907215107_feedback_init.sql>
- HE10: LLM security. <https://docs.helicone.ai/features/advanced-usage/llm-security>
- HE11: Moderations. <https://docs.helicone.ai/features/advanced-usage/moderations>
- HE12: REST: submit score. <https://docs.helicone.ai/rest/request/post-v1request-score>
- HE13: Docs index (searched for "annotation", "queue", "review"). <https://docs.helicone.ai/llms.txt>

### Laminar

- LM1: ClickHouse tables, commit 95cc998: evaluator_scores, evaluation_scores, dataset_datapoints, evaluation_datapoints, labels. <https://github.com/lmnr-ai/lmnr/blob/95cc998f7ea7d3f37d3174146f332061f0c3ac3c/frontend/lib/clickhouse/migrations/1_squashed.sql>
- LM2: ClickHouse `evaluation_datapoints` (new sort key). <https://github.com/lmnr-ai/lmnr/blob/95cc998f7ea7d3f37d3174146f332061f0c3ac3c/frontend/lib/clickhouse/migrations/32_evaluation_datapoints_order_key.sql>
- LM3: Postgres schema (Drizzle): evaluations, evaluators, evaluator_scores, labeling_queues, datasets, tag_classes. <https://github.com/lmnr-ai/lmnr/blob/95cc998f7ea7d3f37d3174146f332061f0c3ac3c/frontend/lib/db/migrations/schema.ts>
- LM4: ClickHouse `tags`. <https://github.com/lmnr-ai/lmnr/blob/95cc998f7ea7d3f37d3174146f332061f0c3ac3c/frontend/lib/clickhouse/migrations/2_labels-to-tags.sql>
- LM5: Evaluation concepts. <https://laminar.sh/docs/evaluations/concepts>
- LM6: Compare evaluation runs. <https://laminar.sh/docs/evaluations/comparing-runs>
- LM7: LLM evaluations (CLI, CI). <https://laminar.sh/docs/evaluations/introduction>
- LM8: Manual evaluation API. <https://laminar.sh/docs/evaluations/manual-evaluation>
- LM9: Datasets. <https://laminar.sh/docs/datasets/introduction>
- LM10: Adding data to datasets. <https://laminar.sh/docs/datasets/adding-data>
- LM11: Labeling queues. <https://laminar.sh/docs/queues/quickstart>
- LM12: Signals. <https://laminar.sh/docs/signals/introduction>
- LM13: Tags. <https://laminar.sh/docs/tracing/structure/tags>
- LM14: Dashboards. <https://laminar.sh/docs/platform/dashboards>
- LM15: Docs index (searched for "guardrail", "feedback", "online"). <https://laminar.sh/docs/llms.txt>

### Weave (Weights & Biases)

- WV1: ClickHouse `feedback` table, commit a1dfc3a (the last public commit with the trace server, see F22). <https://github.com/wandb/weave/blob/a1dfc3a29cd04a83d63ddab6e3087d476ad4cf7a/weave/trace_server/migrations/003_feedback.up.sql>
- WV2: feedback: annotation_ref, runnable_ref, call_ref, trigger_ref. <https://github.com/wandb/weave/blob/a1dfc3a29cd04a83d63ddab6e3087d476ad4cf7a/weave/trace_server/migrations/007_add_refs_to_feedback.up.sql>
- WV3: feedback: scorer_tags, scorer_ratings and reasons (also 033, 038, 039: agent, conversation and judge trace columns). <https://github.com/wandb/weave/blob/a1dfc3a29cd04a83d63ddab6e3087d476ad4cf7a/weave/trace_server/migrations/031_add_scorer_feedback_columns.up.sql>
- WV4: ClickHouse annotation_queues, annotation_queue_items, annotator_queue_items_progress. <https://github.com/wandb/weave/blob/a1dfc3a29cd04a83d63ddab6e3087d476ad4cf7a/weave/trace_server/migrations/023_add_annotation_queues.up.sql>
- WV5: Collect feedback and use annotations. <https://docs.coreweave.com/products/wandb/weave/guides/tracking/feedback>
- WV6: Set up annotation queues. <https://docs.coreweave.com/products/wandb/weave/guides/tracking/annotation-queues>
- WV7: Set up guardrails. <https://docs.coreweave.com/products/wandb/weave/guides/evaluation/guardrails>
- WV8: Score Calls with remote scorers (monitors). <https://docs.coreweave.com/products/wandb/weave/guides/evaluation/remote-scorers>
- WV9: Monitor your agents with signals. <https://docs.coreweave.com/products/wandb/weave/guides/tracking/view-agent-signals>
- WV10: Built-in scorers. <https://docs.coreweave.com/products/wandb/weave/guides/evaluation/builtin_scorers>
- WV11: Datasets. <https://docs.coreweave.com/products/wandb/weave/guides/core-types/datasets>
- WV12: Compare evaluations. <https://docs.coreweave.com/products/wandb/weave/guides/evaluation/compare_evals>
- WV13: Evaluations overview. <https://docs.coreweave.com/products/wandb/weave/guides/core-types/evaluations>
- WV14: Automations (alerts). <https://docs.coreweave.com/products/wandb/weave/guides/evaluation/automations>
- WV15: Docs index (searched for "CI", "pytest", "agreement"). <https://docs.coreweave.com/_llms/en/forge/weights-and-biases.txt>

### MLflow

- ML1: SQL models, commit c5d9a5b: assessments, sql_assessment_daily_rollups, evaluation_datasets, evaluation_dataset_records, scorers, online_scoring_configs, label_schemas, review_queues, review_queue_users, review_queue_items. <https://github.com/mlflow/mlflow/blob/c5d9a5b5795280a71fe1314c69dbea79af068a67/mlflow/store/tracking/dbmodels/models.py>
- ML2: Feedback concepts (the Feedback object). <https://mlflow.org/docs/latest/genai/concepts/feedback>
- ML3: Feedback collection (UI, log_feedback, override_feedback). <https://mlflow.org/docs/latest/genai/assessments/feedback>
- ML4: Ground truth expectations. <https://mlflow.org/docs/latest/genai/assessments/expectations>
- ML5: Review queues (experimental, since 3.14.0). <https://mlflow.org/docs/latest/genai/assessments/review-queues>
- ML6: Evaluation dataset concepts. <https://mlflow.org/docs/latest/genai/concepts/evaluation-datasets>
- ML7: Building evaluation datasets (from traces). <https://mlflow.org/docs/latest/genai/datasets>
- ML8: Automatic evaluation (online judges). <https://mlflow.org/docs/latest/genai/eval-monitor/automatic-evaluations>
- ML9: Comparing evaluation runs (experimental in 3.18.0). <https://mlflow.org/docs/latest/genai/eval-monitor/comparing-evaluation-runs>
- ML10: Regression testing and CI/CD. <https://mlflow.org/docs/latest/genai/eval-monitor/regression-testing>
- ML11: Built-in LLM judges. <https://mlflow.org/docs/latest/genai/eval-monitor/scorers/llm-judge/predefined>
- ML12: AI Gateway guardrails. <https://mlflow.org/docs/latest/genai/governance/ai-gateway/guardrails>
- ML13: Dashboard (Overview tab). <https://mlflow.org/docs/latest/genai/tracing/observe-with-traces/dashboard>
- ML14: Search traces. <https://mlflow.org/docs/latest/genai/tracing/search-traces>
- ML15: Evaluate conversations. <https://mlflow.org/docs/latest/genai/eval-monitor/running-evaluation/multi-turn>

### Promptfoo

- PF1: SQLite schema (Drizzle), commit 42ee857: evals, eval_results, prompts, datasets, traces, spans. <https://github.com/promptfoo/promptfoo/blob/42ee857e75b63b8423b58beaa24ba0bc9f07602c/src/database/tables.ts>
- PF2: Assertions and metrics. <https://www.promptfoo.dev/docs/configuration/expected-outputs/>
- PF3: Web viewer (ratings, comments, compare). <https://www.promptfoo.dev/docs/usage/web-ui/>
- PF4: Test cases. <https://www.promptfoo.dev/docs/configuration/test-cases/>
- PF5: CI/CD. <https://www.promptfoo.dev/docs/integrations/ci-cd/>
- PF6: GitHub Action. <https://www.promptfoo.dev/docs/integrations/github-action/>
- PF7: Tracing (OTLP receiver, trace-aware assertions). <https://www.promptfoo.dev/docs/tracing/>
- PF8: Adaptive guardrails (Enterprise). <https://www.promptfoo.dev/docs/enterprise/guardrails/>
- PF9: Docs index (searched for "queue", "annotation", "feedback", "online"). <https://www.promptfoo.dev/llms.txt>

### DeepEval (Confident AI)

- DE1: Confident AI data models (trace, span, thread, metric, metric collection, test run, test case, metric data, dataset, golden). <https://www.confident-ai.com/docs/reference/api/data-models>
- DE2: DeepEval open code, commit 1257139: class MetricData (the stored result of one metric). <https://github.com/confident-ai/deepeval/blob/125713992704a3c556166c72aae71298326a30e8/deepeval/tracing/api.py>
- DE3: DeepEval open code: LLMApiTestCase, ConversationalApiTestCase. <https://github.com/confident-ai/deepeval/blob/125713992704a3c556166c72aae71298326a30e8/deepeval/test_run/api.py>
- DE4: DeepEval open code: Golden. <https://github.com/confident-ai/deepeval/blob/125713992704a3c556166c72aae71298326a30e8/deepeval/dataset/golden.py>
- DE5: DeepEval open code: APIAnnotation, AnnotationType. <https://github.com/confident-ai/deepeval/blob/125713992704a3c556166c72aae71298326a30e8/deepeval/annotation/api.py>
- DE6: Collect feedback. <https://www.confident-ai.com/docs/human-in-the-loop/collect-feedback>
- DE7: Annotation queues. <https://www.confident-ai.com/docs/human-in-the-loop/annotation-queues>
- DE8: Annotations (history, charts). <https://www.confident-ai.com/docs/human-in-the-loop/annotation-history>
- DE9: Eval alignment. <https://www.confident-ai.com/docs/human-in-the-loop/eval-alignment>
- DE10: Evaluate traces and spans (online evals). <https://www.confident-ai.com/docs/llm-tracing/online-evals>
- DE11: Evaluation task. <https://www.confident-ai.com/docs/llm-tracing/workflows/evaluation>
- DE12: Metric collections. <https://www.confident-ai.com/docs/metrics/metric-collections>
- DE13: Experiments. <https://www.confident-ai.com/docs/llm-evaluation/experiments>
- DE14: Unit testing in CI/CD. <https://www.confident-ai.com/docs/llm-evaluation/unit-testing-cicd>
- DE15: Manage datasets. <https://www.confident-ai.com/docs/llm-evaluation/dataset-management/manage-datasets>
- DE16: DeepEval docs index (metric names). <https://deepeval.com/llms.txt>
- DE17: Confident AI docs index (searched for "guardrail"). <https://www.confident-ai.com/docs/llms.txt>

### Ragas

- RG1: Ragas code, commit 8c63f10: SingleTurnSample, MultiTurnSample, EvaluationDataset, EvaluationResult. <https://github.com/explodinggradients/ragas/blob/8c63f10d500c44efbf24fdb9e2920de2104c321c/src/ragas/dataset_schema.py>
- RG2: Ragas code: MetricResult. <https://github.com/explodinggradients/ragas/blob/8c63f10d500c44efbf24fdb9e2920de2104c321c/src/ragas/metrics/result.py>
- RG3: Metrics overview (discrete, numeric, ranking; LLM-based and not). <https://docs.ragas.io/en/stable/concepts/metrics/overview/>
- RG4: Datasets (storage backends). <https://docs.ragas.io/en/stable/concepts/datasets/>
- RG5: Experiments. <https://docs.ragas.io/en/stable/concepts/experimentation/>
- RG6: List of available metrics. <https://docs.ragas.io/en/stable/concepts/metrics/available_metrics/>
- RG7: Docs index (searched for "queue", "feedback", "online", "guardrail", "CI"). <https://docs.ragas.io/en/stable/llms.txt>

### OpenAI Evals

- OA1: OpenAI Python SDK types, commit f2b2399: the `eval` object. <https://github.com/openai/openai-python/blob/f2b2399c8615bcc667660b5a014b8f34792e37c5/src/openai/types/eval_retrieve_response.py>
- OA2: SDK types: the `eval.run` object. <https://github.com/openai/openai-python/blob/f2b2399c8615bcc667660b5a014b8f34792e37c5/src/openai/types/evals/run_retrieve_response.py>
- OA3: SDK types: the `eval.run.output_item` object. <https://github.com/openai/openai-python/blob/f2b2399c8615bcc667660b5a014b8f34792e37c5/src/openai/types/evals/runs/output_item_retrieve_response.py>
- OA4: Working with evals (Evals API). <https://developers.openai.com/api/docs/guides/evals>
- OA5: Graders. <https://developers.openai.com/api/docs/guides/graders>
- OA6: Trace grading. <https://developers.openai.com/api/docs/guides/trace-grading>
- OA7: Getting started with datasets (dashboard). <https://developers.openai.com/api/docs/guides/evaluation-getting-started>
- OA8: Guardrails and human review (Agents SDK). <https://developers.openai.com/api/docs/guides/agents/guardrails-approvals>
- OA9: Docs index (searched for "queue", "annotation", "online", "CI"). <https://developers.openai.com/api/docs/llms.txt>

### Inspect AI

- IN1: Inspect AI code, commit 32f7dfe: EvalLog, EvalSpec, EvalSample, EvalResults, EvalScore. <https://github.com/UKGovernmentBEIS/inspect_ai/blob/32f7dfe48b891157f24d459e4bc875580b650edc/src/inspect_ai/log/_log.py>
- IN2: Inspect AI code: Score, ScoreEdit, Value. <https://github.com/UKGovernmentBEIS/inspect_ai/blob/32f7dfe48b891157f24d459e4bc875580b650edc/src/inspect_ai/scorer/_metric.py>
- IN3: Inspect AI code: Sample. <https://github.com/UKGovernmentBEIS/inspect_ai/blob/32f7dfe48b891157f24d459e4bc875580b650edc/src/inspect_ai/dataset/_dataset.py>
- IN4: Log files (.eval and .json formats). <https://inspect.aisi.org.uk/eval-logs.html>
- IN5: Log viewer. <https://inspect.aisi.org.uk/log-viewer.html>
- IN6: Standard scorers. <https://inspect.aisi.org.uk/standard-scorers.html>
- IN7: Eval sets (retries). <https://inspect.aisi.org.uk/eval-sets.html>
- IN8: Tool approval. <https://inspect.aisi.org.uk/approval.html>
- IN9: Tool result review. <https://inspect.aisi.org.uk/review.html>
- IN10: Docs index (searched for "queue", "feedback", "online", "CI"). <https://inspect.aisi.org.uk/llms.txt>


## PROPOSAL (not a fact): the smallest data model that covers 80% of these features

This part is my reasoning from the tables. It is a proposal. Nothing in it was built or measured. Every time is OPEN.

### What Magpie has today

Read in `crates/core/src/score.rs` and `query.rs` on 2026-11-29: a `Score` has `trace_id`, `span_id` (optional), `name`, `value` (f64, required), `label` (optional), `source` (optional, one string such as `human` or `eval:v2`), `comment` (optional), `at`. Scores "with the same trace, span, name and source replace each other". A trace query can filter by score name, min, max, label and source.

That is already the shape of the 8 record-style products (finding 2), with number + label in one record (finding 3).

### The proposal: 4 parts

**Part 1. One score record, a little wider.** Keep one record type for every kind of score. Add 6 things to what Magpie has:

| add | why (which products do it) | features |
|---|---|---|
| a session as a target: `session_id`, with no `trace_id` | Langfuse, LangSmith, Datadog, Phoenix, Opik have it (A3: 5 yes, 4 partly) | A3 |
| `value` may be empty when there is a label or a text | categories without a number (Datadog), text scores (Langfuse) | A6, A8 |
| a `type`: number, category, boolean, text | so a pass rate and an average are not mixed (Langfuse, Datadog, Phoenix configs) | A7, A9 (part) |
| split `source` in two: the kind (`api`, `human`, `judge`, `code`, `user`) and the author (a user id, or the evaluator name + version) | MLflow `source_type` + `source_id`; Phoenix `annotator_kind` + `identifier`; Opik `source` + `author` | A11, A12, C4, D4 |
| `judge_trace_id` (optional) | finding 16; it gives the cost of a judge without a new table | A12, C5 |
| `replaces` (optional): the id of the score that this one replaces | MLflow `overrides` + `valid`; Inspect AI `history` | A14 |

Keep the replace rule that Magpie has (target + name + author). It is the rule that keeps two reviewers apart (finding 7). A caller id as a second replace key is optional (Langfuse and Phoenix have one).

Queries that must be fast on this record (they are the "store must" lines of area A): all scores of one trace or session; traces where score X passes a filter, with other filters, by cursor; average and count per label of score X per hour or day; the same, grouped by a field of the trace (model, prompt version, a metadata key).

**Part 2. A row of an experiment is a trace with three facts.** Do not make a "run item" record. In all 9 products with experiments, a row of a run is a trace or points to one (finding 11). So keep on the trace: `run_id`, `item_id`, `repeat`. The scores of the row are the scores of the trace. The run itself (name, dataset, dataset version, metadata) is one small record, or the app keeps it.

Queries that must be fast: all traces of run R with their scores; average and pass count of each score per run; the traces of run A and run B joined by `item_id` with the difference of score X (this is the compare screen of 8 products and the regression view of 5).

**Part 3. A feed of traces for evaluators.** No judge runs in the store (finding 14). The store gives: "traces finished since cursor C that match filter F", with the same filter language as the trace query, and "sessions with no new trace for N seconds" (finding 15). Sampling and the rule itself stay in the app.

**Part 4. Dataset items with time versions.** A small record: `dataset_id`, `item_id`, `input`, `expected`, `metadata`, `source_trace_id`, `source_span_id`, `valid_from`, `valid_to`. A version of a dataset is a time (Langfuse, LangSmith, Braintrust do this). The run keeps the time it used.

### What stays out of the store

- Score configs (A9), sampling rules (C2), annotation queues and assignments (D1, D2): small, edited in place, and kept in a settings database by Langfuse and MLflow. A user of Magpie can keep them where they keep users and projects. Two products (Opik, Weave) keep queues in the trace database; that is possible later with small records.
- Evaluator libraries (C7) and guardrails (C8): not store features (finding 17).

### How much it covers

Count of the 36 features, by part:

| part | features | count |
|---|---|---|
| 1. score record | A1, A2, A3, A5, A6, A7, A8, A10, A11, A12, A13, A14, A15, A16, A17, C4, C5, D3, D4 | 19 |
| 2. experiment facts on traces | A4, B4, B5, B6, B7 | 5 |
| 3. feed for evaluators | C1, C3, C6 | 3 |
| 4. dataset items | B1, B2, B3 | 3 |
| left to the app | A9, C2, D1, D2 | 4 |
| not a store feature | C7, C8 | 2 |

Parts 1 to 3: 27 of 36 = 75%. Parts 1 to 4: 30 of 36 = 83%. So the smallest model above 80% is the four parts. If only one part is built first, it is part 1: it is 19 of the 36, and 11 of those 19 (A1, A2, A5, A6, A10, A11, A12, A13, A15, A16, D3) are features that at least 7 of the 10 fixed products have.

### Open questions for the main plan (not answered here)

1. A score for a trace that is not in the store yet (the score comes first). Datadog joins by tag; the others need the trace id. Not checked for Magpie.
2. A late score and the saved sums: MLflow has a rebuild queue for its daily rollups. Magpie has saved-sum rows per (hour, kind, model); a score sum per (hour, name) with late scores is not designed here.
3. Group a score by a trace field (A17) needs a join or a copy. Weave copies fields onto the score row; Braintrust and Helicone avoid the question because the score is on the span row. Which one fits Magpie is OPEN.
4. Retention: a score is often younger than its trace. LangSmith lets feedback extend the life of a trace (`extend_trace_retention`). Not designed here.
5. A text score (free text) in the text index: no product read here documents search inside score comments. Not found.


[LF1]: https://langfuse.com/docs/evaluation/scores/data-model
[LF2]: https://langfuse.com/docs/evaluation/scores/overview
[LF3]: https://langfuse.com/docs/evaluation/evaluation-methods/scores-via-sdk
[LF4]: https://langfuse.com/faq/all/tracing-data-updates
[LF5]: https://langfuse.com/docs/evaluation/evaluation-methods/scores-via-ui
[LF6]: https://langfuse.com/docs/evaluation/evaluation-methods/llm-as-a-judge
[LF7]: https://langfuse.com/docs/evaluation/core-concepts
[LF8]: https://langfuse.com/docs/evaluation/evaluation-methods/code-evaluators
[LF9]: https://langfuse.com/docs/evaluation/scores/score-analytics
[LF10]: https://langfuse.com/docs/metrics/features/custom-dashboards
[LF11]: https://langfuse.com/docs/prompt-management/features/link-to-traces
[LF12]: https://langfuse.com/docs/evaluation/experiments/datasets
[LF13]: https://langfuse.com/docs/evaluation/experiments/data-model
[LF14]: https://langfuse.com/docs/evaluation/experiments/compare-experiments
[LF15]: https://langfuse.com/docs/evaluation/experiments/experiments-ci-cd
[LF16]: https://langfuse.com/docs/evaluation/evaluation-methods/annotation-queues
[LF17]: https://langfuse.com/docs/observability/features/user-feedback
[LF18]: https://langfuse.com/docs/gateway/features/guardrails
[LF19]: https://github.com/langfuse/langfuse/blob/969a060d200e6a6b9edd133dd1c3d9ff3fbffc99/packages/shared/prisma/schema.prisma
[LF20]: https://github.com/langfuse/langfuse/blob/969a060d200e6a6b9edd133dd1c3d9ff3fbffc99/packages/shared/clickhouse/migrations/canonical/0003_scores.up.sql
[LF21]: https://github.com/langfuse/langfuse/blob/969a060d200e6a6b9edd133dd1c3d9ff3fbffc99/packages/shared/clickhouse/migrations/canonical/0024_dataset_run_items.up.sql
[LF22]: https://langfuse.com/docs/evaluation/get-started/online
[LF23]: https://langfuse.com/docs/evaluation/evaluation-methods/decision-models
[LF24]: https://langfuse.com/docs/evaluation/experiments/experiments-via-ui
[LS1]: https://docs.langchain.com/langsmith/feedback-data-format
[LS2]: https://api.smith.langchain.com/openapi.json
[LS3]: https://docs.langchain.com/langsmith/set-up-feedback-criteria
[LS4]: https://docs.langchain.com/langsmith/annotate-traces-inline
[LS5]: https://docs.langchain.com/langsmith/attach-user-feedback
[LS6]: https://docs.langchain.com/langsmith/presigned-feedback-tokens
[LS7]: https://docs.langchain.com/langsmith/audit-evaluator-scores
[LS8]: https://docs.langchain.com/langsmith/dashboards
[LS9]: https://docs.langchain.com/langsmith/filter-traces-in-application
[LS10]: https://docs.langchain.com/langsmith/manage-datasets
[LS11]: https://docs.langchain.com/langsmith/manage-datasets-in-application
[LS12]: https://docs.langchain.com/langsmith/compare-experiment-results
[LS13]: https://docs.langchain.com/langsmith/pytest
[LS14]: https://docs.langchain.com/langsmith/online-evaluations-llm-as-judge
[LS15]: https://docs.langchain.com/langsmith/evaluator-spend
[LS16]: https://docs.langchain.com/langsmith/online-evaluations-code
[LS17]: https://docs.langchain.com/langsmith/evaluators
[LS18]: https://docs.langchain.com/langsmith/online-evaluations-multi-turn
[LS19]: https://docs.langchain.com/langsmith/annotation-queues
[LS20]: https://docs.langchain.com/langsmith/evaluation-concepts
[LS21]: https://docs.langchain.com/langsmith/llm-gateway-how-it-works
[LS22]: https://docs.langchain.com/langsmith/repetition
[LS23]: https://docs.langchain.com/langsmith/llm-as-judge
[BT1]: https://github.com/braintrustdata/braintrust-openapi/blob/d6f6172b011e2d9a92415592e9d7c98b8a68c1af/openapi/spec.json
[BT2]: https://docs.braintrust.dev/instrument/user-feedback
[BT3]: https://docs.braintrust.dev/annotate/human-review/index
[BT4]: https://docs.braintrust.dev/annotate/human-review/multiple-reviewers
[BT5]: https://docs.braintrust.dev/annotate/human-review/manage-review-work
[BT6]: https://docs.braintrust.dev/annotate/human-review/score-traces
[BT7]: https://docs.braintrust.dev/evaluate/write-scorers
[BT8]: https://docs.braintrust.dev/evaluate/score-online
[BT9]: https://docs.braintrust.dev/annotate/datasets/index
[BT10]: https://docs.braintrust.dev/annotate/datasets/manage
[BT11]: https://docs.braintrust.dev/annotate/datasets/create
[BT12]: https://docs.braintrust.dev/evaluate/compare-experiments
[BT13]: https://docs.braintrust.dev/evaluate/run-in-ci
[BT14]: https://docs.braintrust.dev/evaluate/autoevals
[BT15]: https://docs.braintrust.dev/evaluate/custom-code
[BT16]: https://docs.braintrust.dev/evaluate/llm-as-a-judge
[BT17]: https://docs.braintrust.dev/observe/dashboards/build-charts
[BT18]: https://docs.braintrust.dev/observe/filter
[BT19]: https://docs.braintrust.dev/plans-and-limits
[BT20]: https://docs.braintrust.dev/annotate/datasets/track-performance
[DD1]: https://github.com/DataDog/documentation/blob/aff325a0ac5b4fbe1bec98c18eb0b7a099766765/hugo/content/en/llm_observability/instrument/api.md
[DD2]: https://github.com/DataDog/documentation/blob/aff325a0ac5b4fbe1bec98c18eb0b7a099766765/hugo/content/en/llm_observability/investigate/evaluations/_index.md
[DD3]: https://github.com/DataDog/documentation/blob/aff325a0ac5b4fbe1bec98c18eb0b7a099766765/hugo/content/en/llm_observability/investigate/evaluations/llm_as_a_judge_evaluations/_index.md
[DD4]: https://github.com/DataDog/documentation/blob/aff325a0ac5b4fbe1bec98c18eb0b7a099766765/hugo/content/en/llm_observability/investigate/evaluations/code_evaluations.md
[DD5]: https://github.com/DataDog/documentation/blob/aff325a0ac5b4fbe1bec98c18eb0b7a099766765/hugo/content/en/llm_observability/investigate/evaluations/llm_as_a_judge_evaluations/template_evaluations.md
[DD6]: https://github.com/DataDog/documentation/blob/aff325a0ac5b4fbe1bec98c18eb0b7a099766765/hugo/content/en/llm_observability/investigate/evaluations/managed_evaluations/_index.md
[DD7]: https://github.com/DataDog/documentation/blob/aff325a0ac5b4fbe1bec98c18eb0b7a099766765/hugo/content/en/llm_observability/investigate/evaluations/end_user_feedback.md
[DD8]: https://github.com/DataDog/documentation/blob/aff325a0ac5b4fbe1bec98c18eb0b7a099766765/hugo/content/en/llm_observability/investigate/annotation_queues.md
[DD9]: https://github.com/DataDog/documentation/blob/aff325a0ac5b4fbe1bec98c18eb0b7a099766765/hugo/content/en/llm_observability/configure/automation_rules.md
[DD10]: https://github.com/DataDog/documentation/blob/aff325a0ac5b4fbe1bec98c18eb0b7a099766765/hugo/content/en/llm_observability/improve/datasets.md
[DD11]: https://github.com/DataDog/documentation/blob/aff325a0ac5b4fbe1bec98c18eb0b7a099766765/hugo/content/en/llm_observability/guide/offline_experiments_api.md
[DD12]: https://github.com/DataDog/documentation/blob/aff325a0ac5b4fbe1bec98c18eb0b7a099766765/hugo/content/en/llm_observability/guide/offline_experiments.md
[DD13]: https://github.com/DataDog/documentation/blob/aff325a0ac5b4fbe1bec98c18eb0b7a099766765/hugo/content/en/llm_observability/guide/advanced_experiment_runs.md
[DD14]: https://github.com/DataDog/documentation/blob/aff325a0ac5b4fbe1bec98c18eb0b7a099766765/hugo/content/en/llm_observability/guide/analyzing_experiment_results.md
[DD15]: https://github.com/DataDog/documentation/blob/aff325a0ac5b4fbe1bec98c18eb0b7a099766765/hugo/content/en/llm_observability/investigate/querying.md
[DD16]: https://github.com/DataDog/documentation/blob/aff325a0ac5b4fbe1bec98c18eb0b7a099766765/hugo/content/en/llm_observability/investigate/metrics.md
[DD17]: https://github.com/DataDog/documentation/blob/aff325a0ac5b4fbe1bec98c18eb0b7a099766765/hugo/content/en/llm_observability/investigate/evaluations/llm_as_a_judge_evaluations/evaluator_versions.md
[DD18]: https://github.com/DataDog/documentation/blob/aff325a0ac5b4fbe1bec98c18eb0b7a099766765/hugo/content/en/security/ai_guard/_index.md
[DD19]: https://github.com/DataDog/documentation/blob/aff325a0ac5b4fbe1bec98c18eb0b7a099766765/hugo/content/en/llm_observability/instrument/prompt_tracking.md
[PX1]: https://github.com/Arize-ai/phoenix/blob/2676de0e37cf14b50c41061a9e2c0922c974eff8/src/phoenix/db/models.py
[PX2]: https://arize.com/docs/phoenix/tracing/llm-traces/how-to-annotate-traces
[PX3]: https://arize.com/docs/phoenix/tracing/how-to-tracing/feedback-and-annotations/annotating-in-the-ui
[PX4]: https://arize.com/docs/phoenix/tracing/how-to-tracing/feedback-and-annotations/capture-feedback
[PX5]: https://arize.com/docs/phoenix/tracing/how-to-tracing/feedback-and-annotations/evaluating-phoenix-traces
[PX6]: https://arize.com/docs/phoenix/tracing/how-to-tracing/filter-expressions
[PX7]: https://arize.com/docs/phoenix/tracing/llm-traces/metrics
[PX8]: https://arize.com/docs/phoenix/evaluation/server-evals/overview
[PX9]: https://arize.com/docs/phoenix/evaluation/server-evals/llm-evaluators
[PX10]: https://arize.com/docs/phoenix/evaluation/pre-built-metrics
[PX11]: https://arize.com/docs/phoenix/datasets-and-experiments/concepts-datasets
[PX12]: https://arize.com/docs/phoenix/datasets-and-experiments/how-to-datasets/creating-datasets
[PX13]: https://arize.com/docs/phoenix/datasets-and-experiments/how-to-experiments/running-experiments
[PX14]: https://arize.com/docs/phoenix/datasets-and-experiments/how-to-experiments/eval-ci-with-pytest
[PX15]: https://arize.com/docs/phoenix/cookbook/guardrails/designing-realtime-guardrails
[PX16]: https://arize.com/docs/phoenix/llms.txt
[OP1]: https://github.com/comet-ml/opik/blob/ae3af5e1cf31bb9b471d3476849976acd066b0f1/apps/opik-backend/src/main/resources/liquibase/db-app-analytics/migrations/000001_init_script.sql
[OP2]: https://github.com/comet-ml/opik/blob/ae3af5e1cf31bb9b471d3476849976acd066b0f1/apps/opik-backend/src/main/resources/liquibase/db-app-analytics/migrations/000035_add_authored_feedback_scores_table.sql
[OP3]: https://github.com/comet-ml/opik/blob/ae3af5e1cf31bb9b471d3476849976acd066b0f1/apps/opik-backend/src/main/resources/liquibase/db-app-analytics/migrations/000037_add_annotation_queues_table.sql
[OP4]: https://github.com/comet-ml/opik/blob/ae3af5e1cf31bb9b471d3476849976acd066b0f1/apps/opik-backend/src/main/resources/liquibase/db-app-analytics/migrations/000047_add_dataset_item_versions_table.sql
[OP5]: https://github.com/comet-ml/opik/blob/ae3af5e1cf31bb9b471d3476849976acd066b0f1/apps/opik-backend/src/main/resources/liquibase/db-app-state/migrations/000036_add_dataset_versions_tables.sql
[OP6]: https://github.com/comet-ml/opik/blob/ae3af5e1cf31bb9b471d3476849976acd066b0f1/apps/opik-backend/src/main/resources/liquibase/db-app-state/migrations/000009_add_automation_rule_tables.sql
[OP7]: https://github.com/comet-ml/opik/blob/ae3af5e1cf31bb9b471d3476849976acd066b0f1/apps/opik-backend/src/main/resources/liquibase/db-app-analytics/migrations/000060_create_experiment_stats_tables.sql
[OP8]: https://github.com/comet-ml/opik/blob/ae3af5e1cf31bb9b471d3476849976acd066b0f1/apps/opik-backend/src/main/resources/liquibase/db-app-state/migrations/000001_init_script.sql
[OP9]: https://github.com/comet-ml/opik/blob/ae3af5e1cf31bb9b471d3476849976acd066b0f1/apps/opik-backend/src/main/resources/liquibase/db-app-analytics/migrations/000018_add_guardrails.sql
[OP10]: https://www.comet.com/docs/opik/tracing/advanced/annotate_traces
[OP11]: https://www.comet.com/docs/opik/administration/workspace-settings/feedback_definitions
[OP12]: https://www.comet.com/docs/opik/production/online-evaluation/rules
[OP13]: https://www.comet.com/docs/opik/guardrails/overview
[OP14]: https://www.comet.com/docs/opik/evaluation/annotation_queues
[OP15]: https://www.comet.com/docs/opik/evaluation/advanced/manage_datasets
[OP16]: https://www.comet.com/docs/opik/evaluation/concepts
[OP17]: https://www.comet.com/docs/opik/evaluation/advanced/building-test-suites
[OP18]: https://www.comet.com/docs/opik/tracing/dashboards/dashboards
[OP19]: https://www.comet.com/docs/opik/tracing/dashboards/production_monitoring
[OP20]: https://www.comet.com/docs/opik/evaluation/metrics/overview
[OP21]: https://www.comet.com/docs/opik/tracing/advanced/export-data
[HE1]: https://docs.helicone.ai/features/advanced-usage/scores
[HE2]: https://docs.helicone.ai/features/advanced-usage/feedback
[HE3]: https://docs.helicone.ai/rest/session/post-v1session-feedback
[HE4]: https://docs.helicone.ai/features/datasets
[HE5]: https://docs.helicone.ai/features/experiments
[HE6]: https://github.com/Helicone/helicone/blob/9254d10e5f11af76912f050e6198f274abc2f005/clickhouse/migrations/schema_41_request_response_replacing_merge_tree.sql
[HE7]: https://github.com/Helicone/helicone/blob/9254d10e5f11af76912f050e6198f274abc2f005/supabase/migrations/20241212204905_online_evaluators.sql
[HE8]: https://github.com/Helicone/helicone/blob/9254d10e5f11af76912f050e6198f274abc2f005/supabase/migrations/20240813035740_helicone-dataset-row.sql
[HE9]: https://github.com/Helicone/helicone/blob/9254d10e5f11af76912f050e6198f274abc2f005/supabase/migrations/20230907215107_feedback_init.sql
[HE10]: https://docs.helicone.ai/features/advanced-usage/llm-security
[HE11]: https://docs.helicone.ai/features/advanced-usage/moderations
[HE12]: https://docs.helicone.ai/rest/request/post-v1request-score
[HE13]: https://docs.helicone.ai/llms.txt
[LM1]: https://github.com/lmnr-ai/lmnr/blob/95cc998f7ea7d3f37d3174146f332061f0c3ac3c/frontend/lib/clickhouse/migrations/1_squashed.sql
[LM2]: https://github.com/lmnr-ai/lmnr/blob/95cc998f7ea7d3f37d3174146f332061f0c3ac3c/frontend/lib/clickhouse/migrations/32_evaluation_datapoints_order_key.sql
[LM3]: https://github.com/lmnr-ai/lmnr/blob/95cc998f7ea7d3f37d3174146f332061f0c3ac3c/frontend/lib/db/migrations/schema.ts
[LM4]: https://github.com/lmnr-ai/lmnr/blob/95cc998f7ea7d3f37d3174146f332061f0c3ac3c/frontend/lib/clickhouse/migrations/2_labels-to-tags.sql
[LM5]: https://laminar.sh/docs/evaluations/concepts
[LM6]: https://laminar.sh/docs/evaluations/comparing-runs
[LM7]: https://laminar.sh/docs/evaluations/introduction
[LM8]: https://laminar.sh/docs/evaluations/manual-evaluation
[LM9]: https://laminar.sh/docs/datasets/introduction
[LM10]: https://laminar.sh/docs/datasets/adding-data
[LM11]: https://laminar.sh/docs/queues/quickstart
[LM12]: https://laminar.sh/docs/signals/introduction
[LM13]: https://laminar.sh/docs/tracing/structure/tags
[LM14]: https://laminar.sh/docs/platform/dashboards
[LM15]: https://laminar.sh/docs/llms.txt
[WV1]: https://github.com/wandb/weave/blob/a1dfc3a29cd04a83d63ddab6e3087d476ad4cf7a/weave/trace_server/migrations/003_feedback.up.sql
[WV2]: https://github.com/wandb/weave/blob/a1dfc3a29cd04a83d63ddab6e3087d476ad4cf7a/weave/trace_server/migrations/007_add_refs_to_feedback.up.sql
[WV3]: https://github.com/wandb/weave/blob/a1dfc3a29cd04a83d63ddab6e3087d476ad4cf7a/weave/trace_server/migrations/031_add_scorer_feedback_columns.up.sql
[WV4]: https://github.com/wandb/weave/blob/a1dfc3a29cd04a83d63ddab6e3087d476ad4cf7a/weave/trace_server/migrations/023_add_annotation_queues.up.sql
[WV5]: https://docs.coreweave.com/products/wandb/weave/guides/tracking/feedback
[WV6]: https://docs.coreweave.com/products/wandb/weave/guides/tracking/annotation-queues
[WV7]: https://docs.coreweave.com/products/wandb/weave/guides/evaluation/guardrails
[WV8]: https://docs.coreweave.com/products/wandb/weave/guides/evaluation/remote-scorers
[WV9]: https://docs.coreweave.com/products/wandb/weave/guides/tracking/view-agent-signals
[WV10]: https://docs.coreweave.com/products/wandb/weave/guides/evaluation/builtin_scorers
[WV11]: https://docs.coreweave.com/products/wandb/weave/guides/core-types/datasets
[WV12]: https://docs.coreweave.com/products/wandb/weave/guides/evaluation/compare_evals
[WV13]: https://docs.coreweave.com/products/wandb/weave/guides/core-types/evaluations
[WV14]: https://docs.coreweave.com/products/wandb/weave/guides/evaluation/automations
[WV15]: https://docs.coreweave.com/_llms/en/forge/weights-and-biases.txt
[ML1]: https://github.com/mlflow/mlflow/blob/c5d9a5b5795280a71fe1314c69dbea79af068a67/mlflow/store/tracking/dbmodels/models.py
[ML2]: https://mlflow.org/docs/latest/genai/concepts/feedback
[ML3]: https://mlflow.org/docs/latest/genai/assessments/feedback
[ML4]: https://mlflow.org/docs/latest/genai/assessments/expectations
[ML5]: https://mlflow.org/docs/latest/genai/assessments/review-queues
[ML6]: https://mlflow.org/docs/latest/genai/concepts/evaluation-datasets
[ML7]: https://mlflow.org/docs/latest/genai/datasets
[ML8]: https://mlflow.org/docs/latest/genai/eval-monitor/automatic-evaluations
[ML9]: https://mlflow.org/docs/latest/genai/eval-monitor/comparing-evaluation-runs
[ML10]: https://mlflow.org/docs/latest/genai/eval-monitor/regression-testing
[ML11]: https://mlflow.org/docs/latest/genai/eval-monitor/scorers/llm-judge/predefined
[ML12]: https://mlflow.org/docs/latest/genai/governance/ai-gateway/guardrails
[ML13]: https://mlflow.org/docs/latest/genai/tracing/observe-with-traces/dashboard
[ML14]: https://mlflow.org/docs/latest/genai/tracing/search-traces
[ML15]: https://mlflow.org/docs/latest/genai/eval-monitor/running-evaluation/multi-turn
[PF1]: https://github.com/promptfoo/promptfoo/blob/42ee857e75b63b8423b58beaa24ba0bc9f07602c/src/database/tables.ts
[PF2]: https://www.promptfoo.dev/docs/configuration/expected-outputs/
[PF3]: https://www.promptfoo.dev/docs/usage/web-ui/
[PF4]: https://www.promptfoo.dev/docs/configuration/test-cases/
[PF5]: https://www.promptfoo.dev/docs/integrations/ci-cd/
[PF6]: https://www.promptfoo.dev/docs/integrations/github-action/
[PF7]: https://www.promptfoo.dev/docs/tracing/
[PF8]: https://www.promptfoo.dev/docs/enterprise/guardrails/
[PF9]: https://www.promptfoo.dev/llms.txt
[DE1]: https://www.confident-ai.com/docs/reference/api/data-models
[DE2]: https://github.com/confident-ai/deepeval/blob/125713992704a3c556166c72aae71298326a30e8/deepeval/tracing/api.py
[DE3]: https://github.com/confident-ai/deepeval/blob/125713992704a3c556166c72aae71298326a30e8/deepeval/test_run/api.py
[DE4]: https://github.com/confident-ai/deepeval/blob/125713992704a3c556166c72aae71298326a30e8/deepeval/dataset/golden.py
[DE5]: https://github.com/confident-ai/deepeval/blob/125713992704a3c556166c72aae71298326a30e8/deepeval/annotation/api.py
[DE6]: https://www.confident-ai.com/docs/human-in-the-loop/collect-feedback
[DE7]: https://www.confident-ai.com/docs/human-in-the-loop/annotation-queues
[DE8]: https://www.confident-ai.com/docs/human-in-the-loop/annotation-history
[DE9]: https://www.confident-ai.com/docs/human-in-the-loop/eval-alignment
[DE10]: https://www.confident-ai.com/docs/llm-tracing/online-evals
[DE11]: https://www.confident-ai.com/docs/llm-tracing/workflows/evaluation
[DE12]: https://www.confident-ai.com/docs/metrics/metric-collections
[DE13]: https://www.confident-ai.com/docs/llm-evaluation/experiments
[DE14]: https://www.confident-ai.com/docs/llm-evaluation/unit-testing-cicd
[DE15]: https://www.confident-ai.com/docs/llm-evaluation/dataset-management/manage-datasets
[DE16]: https://deepeval.com/llms.txt
[DE17]: https://www.confident-ai.com/docs/llms.txt
[RG1]: https://github.com/explodinggradients/ragas/blob/8c63f10d500c44efbf24fdb9e2920de2104c321c/src/ragas/dataset_schema.py
[RG2]: https://github.com/explodinggradients/ragas/blob/8c63f10d500c44efbf24fdb9e2920de2104c321c/src/ragas/metrics/result.py
[RG3]: https://docs.ragas.io/en/stable/concepts/metrics/overview/
[RG4]: https://docs.ragas.io/en/stable/concepts/datasets/
[RG5]: https://docs.ragas.io/en/stable/concepts/experimentation/
[RG6]: https://docs.ragas.io/en/stable/concepts/metrics/available_metrics/
[RG7]: https://docs.ragas.io/en/stable/llms.txt
[OA1]: https://github.com/openai/openai-python/blob/f2b2399c8615bcc667660b5a014b8f34792e37c5/src/openai/types/eval_retrieve_response.py
[OA2]: https://github.com/openai/openai-python/blob/f2b2399c8615bcc667660b5a014b8f34792e37c5/src/openai/types/evals/run_retrieve_response.py
[OA3]: https://github.com/openai/openai-python/blob/f2b2399c8615bcc667660b5a014b8f34792e37c5/src/openai/types/evals/runs/output_item_retrieve_response.py
[OA4]: https://developers.openai.com/api/docs/guides/evals
[OA5]: https://developers.openai.com/api/docs/guides/graders
[OA6]: https://developers.openai.com/api/docs/guides/trace-grading
[OA7]: https://developers.openai.com/api/docs/guides/evaluation-getting-started
[OA8]: https://developers.openai.com/api/docs/guides/agents/guardrails-approvals
[OA9]: https://developers.openai.com/api/docs/llms.txt
[IN1]: https://github.com/UKGovernmentBEIS/inspect_ai/blob/32f7dfe48b891157f24d459e4bc875580b650edc/src/inspect_ai/log/_log.py
[IN2]: https://github.com/UKGovernmentBEIS/inspect_ai/blob/32f7dfe48b891157f24d459e4bc875580b650edc/src/inspect_ai/scorer/_metric.py
[IN3]: https://github.com/UKGovernmentBEIS/inspect_ai/blob/32f7dfe48b891157f24d459e4bc875580b650edc/src/inspect_ai/dataset/_dataset.py
[IN4]: https://inspect.aisi.org.uk/eval-logs.html
[IN5]: https://inspect.aisi.org.uk/log-viewer.html
[IN6]: https://inspect.aisi.org.uk/standard-scorers.html
[IN7]: https://inspect.aisi.org.uk/eval-sets.html
[IN8]: https://inspect.aisi.org.uk/approval.html
[IN9]: https://inspect.aisi.org.uk/review.html
[IN10]: https://inspect.aisi.org.uk/llms.txt
