# Real prompt data for the benchmark

`bench/gen.mjs` makes fake text: random words from a word list. Real prompts have JSON, code, long tool output,
repeated system prompts and many languages. This folder turns three public data sets into the same format
(`data/<profile>/spans.ndjson` + `truth.json`, see `bench/SPEC.md`), so every harness can run them unchanged:

| profile | source | traces | spans | size |
|---|---|---|---|---|
| `real-swe-smith` | coding-agent runs with tool calls | 6,026 | 341,370 | 1.20 GB |
| `real-wildchat` | chats between people and ChatGPT | 119,714 | 454,445 | 0.90 GB |
| `real-lmcache` | coding and research agent runs; each model call holds its whole message list, as recorded | 767 | 48,034 | 2.53 GB |
| `real-lmcache-new` | the same runs; each model call holds only its new messages | 767 | 48,034 | 0.18 GB |

Numbers in this file come from `truth.json` and `node bench/real/stats.mjs data/<profile>` (the first two data sets
made on 2026-11-29, the two LMCache ones on 2026-12-01, from the files below). The sections up to "Limits" are about
the first two. The LMCache data has a section of its own at the end:
[LMCache agentic traces](#lmcache-agentic-traces-real-lmcache-and-real-lmcache-new).

## Sources

Fetched 2026-11-29 from Hugging Face. Neither is gated (`"gated": false` in `https://huggingface.co/api/datasets/<id>`).
The data is not in git (`data/` is ignored); we convert it on the machine and do not pass it on.

**SWE-bench/SWE-smith-trajectories**, split `tool`, files `data/tool-00001-of-00008.parquet` and `data/tool-00002-of-00008.parquet`.
- URL: https://huggingface.co/datasets/SWE-bench/SWE-smith-trajectories (revision `08e109b4a59eaeebf80e4675cd125d42e7ac99a4`)
- License, from the card's metadata: `license: mit`. Code: https://github.com/SWE-bench/SWE-smith
- What it is: SWE-agent runs on bugs put into real Python repos. The model text and the tool output are real;
  the bugs are made by the SWE-smith tool. Models: claude-3-7-sonnet-20250219, claude-3-5-sonnet-20241022, gpt-4o-2024-08-06.

**allenai/WildChat-1M**, files `data/train-00000-of-00014.parquet` and `data/train-00001-of-00014.parquet` (April to May 2023).
- URL: https://huggingface.co/datasets/allenai/WildChat-1M (revision `7d6490e462285cf85d91eabea0f9a954fbddcd1f`)
- License, from the card: "**License:** [ODC-BY](https://opendatacommons.org/licenses/by/1-0/)" and
  "2024-06-26: License Change. We have updated the license of WildChat to ODC-BY." ODC-BY asks for attribution:
  WildChat, Zhao et al. 2024, https://arxiv.org/abs/2405.01470.
- What it is: real user conversations with GPT-3.5 and GPT-4. The card says the data "has been de-identified
  with Microsoft Presidio and hand-written rules". We do not use its hashed IPs, places or request headers.

Not chosen: `nebius/SWE-agent-trajectories` (CC-BY-4.0, but the card asks users of the model outputs to follow
the Llama 3.1 license), `nebius/SWE-rebench-openhands-trajectories` (CC-BY-4.0, one model only, so Q6 and Q7
would have one group), `lmsys/lmsys-chat-1m` (gated).

## Rerun

From the repo root (Node 24; the 4 files are 0.66 GB):

```sh
npm ci --prefix bench/real            # one dependency: hyparquet (parquet reader, no dependencies of its own)
S=https://huggingface.co/datasets/SWE-bench/SWE-smith-trajectories/resolve/08e109b4a59eaeebf80e4675cd125d42e7ac99a4/data
W=https://huggingface.co/datasets/allenai/WildChat-1M/resolve/7d6490e462285cf85d91eabea0f9a954fbddcd1f/data
mkdir -p data/raw/swe-smith data/raw/wildchat
for f in tool-00001-of-00008 tool-00002-of-00008; do curl -fL -o data/raw/swe-smith/$f.parquet $S/$f.parquet; done
for f in train-00000-of-00014 train-00001-of-00014; do curl -fL -o data/raw/wildchat/$f.parquet $W/$f.parquet; done
shasum -a 256 -c <<'EOF'
2d3a4fcdb89bf4ec4485a1abc41d92645a446d115705cbe882dd5fe148afec3a  data/raw/swe-smith/tool-00001-of-00008.parquet
13a95587cfc2fac8e2d6130b25167c02362add1cf969888574328a49dc8ad319  data/raw/swe-smith/tool-00002-of-00008.parquet
abec2a13129db8c0e6a2d3a51ff12644873c748205a6fdf6551fbcb34430e51c  data/raw/wildchat/train-00000-of-00014.parquet
f10fa35bb52703baad5e3177d3382d63b855fce9e9d1b9ab1fe2f0e762464f2a  data/raw/wildchat/train-00001-of-00014.parquet
EOF
node bench/real/convert.mjs swe-smith data/raw/swe-smith/tool-0000{1,2}-of-00008.parquet   # -> data/real-swe-smith/
node bench/real/convert.mjs wildchat data/raw/wildchat/train-0000{0,1}-of-00014.parquet  # -> data/real-wildchat/
node bench/real/stats.mjs data/real-swe-smith                         # the text stats below
bench/magpie/run.sh real-swe-smith zstd                               # must pass all 8 checks
```

The output is the same on every run from the same files (checked: same md5 for `spans.ndjson` and `truth.json`
on two runs). More files give a bigger data set: one SWE-smith file is about 0.6 GB of spans, one WildChat file
about 0.45 GB. The converter reads one parquet row group at a time (peak memory about 1 GB, measured with
`/usr/bin/time -l`).

## How the data maps to spans

One conversation or agent run = one trace:
- `agent_run` root span: input = `user: ` + the first user message; output = the first 400 characters of the last span's output (as in gen.mjs).
- one `model_generation` span per model reply. **input = the messages that are new to the model since its last
  reply**, one per line as `role: text` (first reply: system prompt + task; later: the tool results or the next user
  message). output = the reply text as it is. For function calls, each call is added as a line `[tool_call <name>] <arguments JSON>`.
- one `tool_call` span per tool call: name `tool: <function>`, input = the call (the arguments JSON, or the
  `<function=...>...</function>` block for runs without function calling), output = the observation as it is.
  The same text is also in the next `model_generation` input, because the model saw it.

The text is not changed. One exception in the file encoding only: U+2028 and U+2029 are written as `\u2028`/`\u2029`
JSON escapes, because Node's `readline` (used by several harnesses) splits lines on them. They decode to the same text.
111 WildChat spans have one.

Made up, because the data sets do not have it:
- users: `user_0`..`user_499`, random per trace (as in gen.mjs). WildChat's hashed IPs are not used.
- ids: random hex, as in gen.mjs.
- times: SWE-smith has none: trace starts are random in the 30 days before 2026-11-01 and span lengths are random
  (model 0.3 to 9 s, tool 20 ms to 3 s), as in gen.mjs. WildChat has the real time each reply arrived: that is
  `endedAt`; `startedAt` is 30 ms per output token before it (0.3 s to 120 s), never before the previous span ended.
- tokens: neither set has counts. outputTokens = reply characters / 4; inputTokens = characters of the whole
  conversation so far / 4 (what the model saw, not only the new messages in `input`).
- tool errors (SWE-smith): `error` = the first line of the observation when the tool itself failed: the
  observation (without `OBSERVATION:`) starts with "No replacement was performed", "Invalid `", "File already exists at:",
  "The path ... does not exist", "Parameter `...` is required" or "The command '...' was cancelled because it took more than"
  (`TOOL_ERROR` in `convert.mjs`). A failing test or a traceback from the agent's own script is not a tool error.
  4,374 of 162,421 tool spans (2.7%) match, in 1,859 of 6,026 traces.
- Q7_MODEL = the model with the most traces (`claude-3-7-sonnet-20250219`; `gpt-3.5-turbo-0301` for WildChat).
  END = 2026-11-01 for SWE-smith (as gen.mjs) and the last span end for WildChat (2023-05-21T21:40:01Z);
  AGG_FROM = END minus 7 days.

## Needles and truth

Same needles and rates as gen.mjs: each model reply and tool result gets ` zqrareword` (1 in 20,000),
` zqcommonword` (1 in 100), ` zqalpha zqbeta zqgamma` (1 in 5,000) or the decoy ` zqgamma zqbeta zqalpha`
(1 in 5,000) added at its end, with the gen.mjs random generator and seed. The converter stops with an error if any
needle word is in the real text (case-insensitive). Every truth value is computed from the lines as written, with
the store's word rules (a port of `crates/core/src/tokenizer.rs`: letters and digits, one word per CJK character,
words of 256+ bytes dropped, lowercase), so a needle copied into a later input counts there too.

| truth | real-swe-smith | real-wildchat |
|---|---|---|
| q1_rare_spans | 21 | 16 |
| q2_common_spans | 5,052 | 3,651 |
| q3_phrase_spans | 87 | 87 |
| q5 traces of user_7 | 15 | 50 (of more) |
| q6 models | 3 | 2 |
| q7_traces | 1,119 | 0 |
| q8_spans | 373 | 0 |

WildChat has no tool calls, so Q7 and Q8 are 0 there: they only check that an engine returns 0.

`bench/magpie/run.sh real-swe-smith zstd` and `... real-wildchat zstd` passed all 8 checks on 2026-11-29. Those
runs were on a busy machine, so their times are not results and the result files were deleted.

## Truth from the spans (`real-swe-smith-full-history`)

`real-swe-smith-full-history` is `real-swe-smith` with the input of each model call made the whole context before it
(`results/anu72-step3/full-history.py`): the same 341,370 spans, ids, times, tokens, outputs and tool spans; only the
model inputs are longer (12,645,921,903 bytes). It had no `truth.json`, because `convert.mjs` computes a truth while
it writes the spans, and this file is not written by `convert.mjs`.

`bench/real/truth-from-spans.mjs` computes a truth from a `spans.ndjson` alone, streaming (one line at a time; 91 s and
538 MB of memory on this file), with copies of the rules of `convert.mjs`. From the base truth it takes only what the
spans cannot say: `source`, `convert`, and `params.END`. A truth of another profile gets a `derived` key (the base,
the sha256 and bytes of the spans file).

```sh
node bench/real/truth-from-spans.mjs data/real-swe-smith-full-history/spans.ndjson data/real-swe-smith/truth.json \
  data/real-swe-smith-full-history/truth.json real-swe-smith-full-history
node bench/q4-ref.mjs real-swe-smith-full-history
node bench/real/truth-from-spans-test.mjs     # hand-made file with known answers, and the refusals
```

How it was checked (2026-12-11):

1. **Same rules as `convert.mjs`**: run on the spans of each of the four other real data sets with its own truth as
   the base, it writes that `truth.json` again byte for byte (same md5: `real-swe-smith`
   `3f7155fd38679ea4847c9e280e19d037`, `real-wildchat` `d94f143fec53bb46cbc84e4b46ace6cd`, `real-lmcache`
   `9e9ddd3ae37a08cc61dd7f8c1819f21c`, `real-lmcache-new` `46deddabb76bc55181179c398529fdaa`).
2. **A second computation**, in Python with another method (no tokenizer: each needle word found by a search and kept
   when no letter, digit or mark touches it; a phrase = the three words with only other characters between them). It
   gives the same values for all 17 keys of the truth on all five data sets. On the full-history file it also checked
   that each of its 341,370 lines equals the full-history transform of the `real-swe-smith` line (0 differ). The script
   and its logs are kept outside the repo (the work notes of 2026-12-11).
3. **The store**: `MAGPIE_BENCH_RUNS=1 RESULTS=<a folder outside results/> bench/magpie/run.sh
   real-swe-smith-full-history zstd9-b1048576` passed all 8 checks with `PIECES=0` and with `PIECES=1` (untimed; other
   jobs ran on the machine, so no time of these runs is a result, and the result files are not in `results/`).

| truth | real-swe-smith | real-swe-smith-full-history |
|---|---|---|
| q1_rare_spans | 21 | 295 |
| q2_common_spans | 5,052 | 51,719 |
| q3_phrase_spans | 87 | 1,070 |
| q5, q6, q7 (1,119 traces), q8 (373 spans) | | the same as `real-swe-smith` |

A needle in an output or a tool result is also in every later model input of its trace, so the text counts grow.
spans.ndjson sha256 `db8ba8d008cf404e519ab76177a89387b61bbf88ce53feee7fa6e27a4345492d`.

## Text stats

From `node bench/real/stats.mjs data/<profile>` on the produced `spans.ndjson`. Span bytes = UTF-8 bytes of the line.

| | real-swe-smith | real-wildchat |
|---|---|---|
| spans (root / model / tool) | 341,370 (6,026 / 172,923 / 162,421) | 454,445 (119,714 / 334,731 / 0) |
| span bytes avg / p50 / p90 / p99 / max | 3,502 / 1,987 / 7,593 / 19,755 / 180,984 | 1,979 / 1,342 / 3,776 / 12,042 / 51,189 |
| spans with JSON | 50.4% | 1.2% |
| spans with code | 18.3% | 13.9% |
| spans with JSON or code | 63.9% | 14.1% |
| spans mostly in another script | 0.02% | 38.9% |
| conversations not English (WildChat's own label) | - | 50.7% (58,971 of 119,714 are English) |
| same system prompt | 2 prompts in all 6,026 traces: one of 3,913 bytes in 3,020 traces, one of 77 bytes in 3,006 | no system prompts |

How the checks work (all in `stats.mjs`):
- JSON: the text has an object key, `/\{\s*"[^"\\\n]{1,80}"\s*:/`.
- code: a ```` ``` ```` fence, or 3+ lines that look like code (`def `, `import `, `return`, lines ending in `;` or `}`, ...).
- another script: more than 30% of the letters are not a-z/A-Z (Chinese, Russian, ...). Spanish or French text counts
  as Latin script, so this is a lower bound for "not English". The WildChat label comes from the data set
  (`truth.json` `convert.sourceLanguage`), not from our check.
- system prompt: the text between `system: ` and the first `\nuser: ` in the first model input of each trace.

## Limits

- `real-swe-smith` and `real-wildchat`: `input` holds only the new messages of each turn. Tracers that log the whole
  history per call make much bigger spans. `real-lmcache` (below) is the data set for that.
- SWE-smith: 2 of 8 files of one split; all tasks are Python repos. WildChat: 2 of 14 files, so only April to May 2023
  and 2 models (gpt-3.5-turbo-0301, gpt-4-0314).
- Times, users, token counts and tool span lengths are made up (see above). SWE-smith tool errors come from a text rule.

## LMCache agentic traces (`real-lmcache` and `real-lmcache-new`)

The two data sets above do not show what real instrumentation records: there a model call holds only the new
messages. This data set has one row per model call with the **whole message list that was sent**. We make two data
sets from the same rows, with the same ids, times, outputs and tool spans:

- `real-lmcache`: each model call holds its whole message list, as recorded. 2,525,562,750 bytes.
- `real-lmcache-new`: each model call holds only the messages that the call before did not have. 178,414,275 bytes.

So "as recorded" is 14.2 times the bytes of "new messages only" for the same 767 runs.

### Source, license, attribution

**sammshen/lmcache-agentic-traces**, all 5 files `data/train-0000{0..4}-of-00005.parquet` (2,370,186,947 bytes).
- URL: https://huggingface.co/datasets/sammshen/lmcache-agentic-traces (revision
  `6e043b9e89865df3aec19fd5679286b683bfd70e`, last change 2026-06-02). Fetched 2026-12-01 with `curl`, no login.
- Not gated: `"gated": false`, `"private": false` in `https://huggingface.co/api/datasets/sammshen/lmcache-agentic-traces`.
- License, from the card's metadata and its last section: `license: cc-by-4.0` and "## License CC-BY-4.0"
  (https://creativecommons.org/licenses/by/4.0/). CC BY 4.0 asks for attribution and a note of changes:
  **"LMCache Agentic Dataset: Multi-Turn LLM Agent Sessions for KV Cache Benchmarking", LMCache, 2026,
  https://huggingface.co/datasets/sammshen/lmcache-agentic-traces, CC BY 4.0. Changes made here: the rows are turned
  into spans; ids, users, trace starts and call lengths are made up; needle words are added (see below).**
- What it is, in the card's words: "real agent trajectories" for "benchmarking stateful LLM serving systems": the
  agent OpenHands CodeAct on SWE-bench Verified tasks, Inspect AI on GAIA tasks, and "WildClaw" tasks. The card
  names benchmarking as the intended use.
- What the card does not say: nothing about personal data, and nothing about the rights of what is inside the
  messages (code of the public repos of SWE-bench, GAIA questions, web pages that the agents read, model outputs).
  GAIA itself is gated on Hugging Face (`"gated": "auto"` in `https://huggingface.co/api/datasets/gaia-benchmark/GAIA`,
  checked 2026-12-01), and 94 sessions here are GAIA tasks. Read those terms before you pass on any of the text.
  We do not pass it on: `data/` is not in git, and no text of the data set is in this repo.
- The card's counts are not the counts of the files. The card says "787 sessions" and "24,881 total LLM iterations";
  its table has 669 + 85 + 10 = 764 sessions. The files have **767 sessions and 24,880 rows** (counted by
  `convert.mjs`, see `convert` in `truth.json`):

| source (start of `session_id`) | sessions | model calls | models (sessions) |
|---|---|---|---|
| `swebench` | 665 | 23,356 | minimax-m2.5 (490), claude-sonnet-4-6 (110), deepseek-v3.1 (65) |
| `gaia` | 94 | 1,377 | claude-sonnet-4-6 (94) |
| `wildclaw` | 8 | 147 | claude-opus-4-6 (8) |
| all | 767 | 24,880 | 4 models |

### Rerun

From the repo root (Node 24). The disk needs 2.4 GB for the files and 2.7 GB for the two data sets.

```sh
npm ci --prefix bench/real
L=https://huggingface.co/datasets/sammshen/lmcache-agentic-traces/resolve/6e043b9e89865df3aec19fd5679286b683bfd70e/data
mkdir -p data/raw/lmcache
for i in 0 1 2 3 4; do curl -fL -o data/raw/lmcache/train-0000$i-of-00005.parquet $L/train-0000$i-of-00005.parquet; done
shasum -a 256 -c <<'EOF'
7d8fde279e899c0cd97e1b4b73dd2a0d76132c533e77ac1cdd310494710d7447  data/raw/lmcache/train-00000-of-00005.parquet
594c934498c9d099e75f9d3332feaaed3587b8b0b8eeb5063e79514cc2aedc8f  data/raw/lmcache/train-00001-of-00005.parquet
476b661879f28732bf5c56af4887666194b4f489a1128af59e58bdbfdf6d1ccc  data/raw/lmcache/train-00002-of-00005.parquet
ca61176d73e4de62e273983a44531ceeacb251405f8db3b92a791d9343e2c66f  data/raw/lmcache/train-00003-of-00005.parquet
a59fe71cf84ae0beb460cabb4edfd3e04f7da945c5d6777ae5df18716eceab71  data/raw/lmcache/train-00004-of-00005.parquet
EOF
node bench/real/convert.mjs lmcache data/raw/lmcache/train-0000{0,1,2,3,4}-of-00005.parquet   # -> data/real-lmcache/ and data/real-lmcache-new/
node --max-old-space-size=8192 bench/real/check-lmcache.mjs data/raw/lmcache/train-0000{0,1,2,3,4}-of-00005.parquet   # the two data sets against the rows; exit 1 on a difference
bench/magpie/run.sh real-lmcache zstd                                 # must pass all 8 checks
bench/magpie/run.sh real-lmcache-new zstd
```

| file | bytes | rows |
|---|---|---|
| `train-00000-of-00005.parquet` | 502,376,957 | 4,976 |
| `train-00001-of-00005.parquet` | 555,802,662 | 4,976 |
| `train-00002-of-00005.parquet` | 476,154,555 | 4,976 |
| `train-00003-of-00005.parquet` | 437,652,845 | 4,976 |
| `train-00004-of-00005.parquet` | 398,199,928 | 4,976 |

The sha256 values are also the ones in the host's file list
(`https://huggingface.co/api/datasets/sammshen/lmcache-agentic-traces/tree/main?recursive=true`, field `lfs.oid`).
Give the files in order: 4 sessions go from one file into the next, and the converter stops when the rows of a
session are not together. The output is the same on every run (checked: the same md5 for the four output files on two
runs). One run took about 1 minute and 1.9 GB of memory (`/usr/bin/time -l`, not a benchmark).

`check-lmcache.mjs` has its own copy of the rules. It was run against four planted bugs in the converter (a new
message dropped, a wrong gap, the reply taken from the wrong message, the history cut to the last 20 messages): it
failed on each one.

### What a row is

Read from the files, not from the card:

- Fields: `session_id` (text), `model` (text), `input` (a list of messages), `pre_gap` (a number, seconds),
  `output_length` (a whole number).
- A message has `role`, `content` (always text, never a list of parts, never null), and sometimes `tool_calls`
  (`id`, `type` = `function`, `function.name`, `function.arguments` as JSON text), `tool_call_id`, `name`.
  Roles: `system`, `user`, `assistant`, `tool`.
- Two ways to call a tool. With function calling (claude-sonnet-4-6 and claude-opus-4-6, 212 sessions): the reply has
  `tool_calls`, and each result is a `tool` message with the same id. Without it (minimax-m2.5 and deepseek-v3.1,
  555 sessions): the reply text has one `<function=NAME>...</function>` block at its end, and the result is the next
  `user` message, which starts with the line `EXECUTION RESULT of [NAME]:`.
- **The reply text is not a field.** `output_length` is only the number of tokens of the reply. The reply of call N
  is the `assistant` message that call N+1 has right after the messages of call N.
- `pre_gap`: the card says "Seconds between the previous iteration's response completing (last streamed token) and
  this iteration's request being sent", and that it does not include the time of the model call. It is 0 for the
  first call of every session. Middle 0.71 s, 95% under 3.5 s, longest 1,511 s; 84 gaps are over 60 s.
- The rows of a session are together and in call order. 24,105 of the 24,113 calls that are not the first of their
  session have all messages of the call before and then new ones. The other 8 are in WildClaw sessions: a second
  conversation starts inside the session and the first one goes on later.
- Calls per session: 5 to 50, middle 34. Messages per call: 2 to 204, middle 41.
- No U+2028 or U+2029 in this data (the converter still writes them as escapes).

### How the rows map to spans

One session = one trace. 48,034 spans: 767 root, 24,880 model, 22,387 tool.

- **`model_generation`, one per row.** `input` = every message of the row, in order, with a line break between two
  messages. Nothing is cut. A message is written as the other two data sets write it, plus the ids:
  - `system: <content>`, `user: <content>`
  - `assistant: <content>`, and then one line per function call: `[tool_call <name> <call id>] <arguments JSON>`
  - `tool <name> <call id>: <content>` (the name is the one of the call with that id)
- **`output`** = the reply (the content, and the `[tool_call ...]` lines), taken from the first later call that has
  all messages of this call and then an `assistant` message. **22,332 calls have an output; 2,548 have none**
  (`output` is empty): the last call of each session (767), and 1,781 calls whose reply is in no later input (in
  1,779 of them the framework put a `user` message such as "Missing required parameters ..." in the place of the
  reply; for 2 no later call goes on from them). 22,326 outputs come from the next row, 6 from a later row (WildClaw).
- **`tool_call`, one per call whose result is in the data: 22,387.** Nothing is made up for their text: the name,
  the call and the result are in the messages. 3,924 come from function calls (input = the arguments JSON, output =
  the content of the `tool` message with the same id). 18,463 come from text blocks (input = the `<function=...>`
  block, output = the whole `user` message with its `EXECUTION RESULT of [NAME]:` line); every reply with one block
  had a result with the same name right after it. The same text is also in the reply before and in every later
  input, because the model saw it. Calls and results that are only in the first row of a session (history from
  before the first recorded call) have no span: they stay inside the messages.
- **`agent_run` root span**: input = `user: ` + the first user message. Output = the first 400 characters of the
  output of the last model call. That is empty in every trace, because the reply of a last call is not in the data.
- **`real-lmcache-new`**: the same spans, but the input of a model call holds only the messages after the ones it
  has in common with an earlier call (the earlier call with the most messages in common), and not the reply of that
  call, which is that call's output. This is the rule of `real-swe-smith`. `check-lmcache.mjs` shows for 24,105
  calls that the input "as recorded" is exactly: the input of the call before + its reply + the new messages.

### What is real and what is made up

Real, from the files: every message text and its role; the model; the order of the calls; the gap before each call
(`startedAt` of a call minus `endedAt` of the call before = `pre_gap`, to the millisecond); `outputTokens`
(= `output_length`); the tool names, calls and results.

Made up, because the data set does not have it:
- users: `user_0`..`user_499`, random per trace, as in gen.mjs. The data has no users. No trace got `user_7`, so
  `Q5_USER` is the user with the most traces (`user_110`, 7 traces).
- ids: random hex, as in gen.mjs. The session id of the data is not in the spans.
- **times**: the start of each session is random in the 30 days before 2026-11-01. The length of a model call is
  30 ms per token of its reply (0.3 s to 120 s), the rule of WildChat. So inside a trace: the gaps are real, the
  call lengths are not, and the date is not. Two traces never relate in time as the real runs did.
- tool span times: a tool span starts when its model call ends and ends when the call that first has its result
  starts. For 22,381 tool spans that is the next call, so the span is the real gap; 6 (WildClaw) end some calls
  later. When a reply has 2 or 3 calls (86 replies), each of their spans covers the whole gap: the data does not
  say how the gap splits.
- `inputTokens`: the data has no count. Characters of the whole input / 4, the same number in both data sets.
- tool errors: `error` = the first line after `ERROR:` when a result starts with a line that is only `ERROR:`. That
  is how the OpenHands file editor refuses a call ("Invalid `path` parameter ...", "No replacement was performed
  ..."). 124 of 22,387 tool spans, in 85 of 767 traces. A failing test, a traceback, or a line `ERROR: ...` printed
  by pytest or pip is not a tool error.
- Q7_MODEL = the model with the most traces (`minimax-m2.5`). END = 2026-11-01; AGG_FROM = END minus 7 days.

### Needles and truth

The needles and rates of the other data sets: every `assistant` message and every tool result gets one with the
same chance, once, at its end. In `real-lmcache` the planted message is then also in every later input that holds
it, as a tracer would record it. So one planted word is in many spans there.

| truth | real-lmcache | real-lmcache-new |
|---|---|---|
| q1_rare_spans | 47 | 9 |
| q2_common_spans | 8,349 | 713 |
| q3_phrase_spans | 146 | 10 |
| q5 traces of user_110 | 7 | 7 |
| q6 models | 4 | 4 |
| q7_traces | 26 | 26 |
| q8_spans | 60 | 60 |

`bench/magpie/run.sh` passed all 8 checks on 2026-12-01 for both data sets, each with `zstd` and with
`zstd9-b1048576`. Other agents used the machine, so the times are not results and those result files were deleted.

### Text stats

From `node bench/real/stats.mjs data/<profile>`, and from `results/disk-repeats-real-lmcache.json` and
`results/disk-repeats-real-lmcache-new.json` (`magpie-bench repeats`).

| | real-lmcache | real-lmcache-new |
|---|---|---|
| spans (root / model / tool) | 48,034 (767 / 24,880 / 22,387) | the same |
| bytes of the file / of the text (`input` + `output`) | 2,525,562,750 / 2,439,558,588 | 178,414,275 / 157,980,978 |
| span bytes avg / p50 / p90 / p99 / max | 52,579 / 25,179 / 137,076 / 210,318 / 360,572 | 3,714 / 1,842 / 6,438 / 39,075 / 319,620 |
| spans with JSON | 28.7% | 18.1% |
| spans with code | 58.6% | 22.7% |
| spans with JSON or code | 69.2% | 38.2% |
| spans mostly in another script | 0.01% | 0.02% |
| text that is a repeat: whole texts | 0.3% | 7.9% |
| text that is a repeat: lines | 98.2% (96.3% from an earlier span of the trace, 1.7% only in another trace) | 75.0% (46.0%, 26.3%) |
| text that is a repeat: chunks of about 1 KB | 95.7% (94.1%, 1.6%) | 49.5% (25.4%, 23.9%) |

System prompts (read on `real-lmcache-new`, where only the first call of a conversation has one): 12 different
prompts; the three most used start 552, 110 and 94 conversations. The different messages of all sessions together
(each message once per session) are 53,192 messages and 96,589,249 bytes: that is the text before a tracer repeats it.

### Limits of this data set

- **It is picked for long runs.** The card: "Every session exhibits at least 5 turns with prefix growth and builds to
  at least 10K tokens of context". Short runs are not in it, so the share of repeated text is higher than in a mix
  of real traffic. Do not read its numbers as "the average trace".
- **Benchmark runs, not production traffic**: 767 runs, 3 sources, 4 models, and 87% of the sessions are
  SWE-bench coding tasks on Python repos. No users, no real dates, no load from many users at once.
- No session has more than 50 model calls.
- 2,548 of 24,880 model calls have no output text, and no trace has its final answer (see above).
- The trace starts are random, and the file is not in time order: do not use it for anything about time order
  (retention, merges). Users, ids, input token counts and the lengths of calls are made up.
- The text form of a message (`role: text`, `[tool_call ...]`) is ours. A tracer that stores the message list as
  JSON writes more bytes (escapes, field names). Tool definitions are not in the data.
- The two data sets hold the same runs, so results on them are not two independent measurements.
