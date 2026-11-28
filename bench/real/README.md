# Real prompt data for the benchmark

`bench/gen.mjs` makes fake text: random words from a word list. Real prompts have JSON, code, long tool output,
repeated system prompts and many languages. This folder turns two public data sets into the same format
(`data/<profile>/spans.ndjson` + `truth.json`, see `bench/SPEC.md`), so every harness can run them unchanged:

| profile | source | traces | spans | size |
|---|---|---|---|---|
| `real-swe-smith` | coding-agent runs with tool calls | 6,026 | 341,370 | 1.20 GB |
| `real-wildchat` | chats between people and ChatGPT | 119,714 | 454,445 | 0.90 GB |

Numbers in this file come from `truth.json` and `node bench/real/stats.mjs data/<profile>` (both data sets
made on 2026-11-29 from the files below).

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

The text is not changed. One exception in the file encoding only: U+2028 and U+2029 are written as ` `/` `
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

- `input` holds only the new messages of each turn. Tracers that log the whole history per call make much bigger
  spans (gen.mjs does that). Not tested here.
- SWE-smith: 2 of 8 files of one split; all tasks are Python repos. WildChat: 2 of 14 files, so only April to May 2023
  and 2 models (gpt-3.5-turbo-0301, gpt-4-0314).
- Times, users, token counts and tool span lengths are made up (see above). SWE-smith tool errors come from a text rule.
