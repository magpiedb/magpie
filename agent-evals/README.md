# Agent evals

Real failures of coding agents in this repo, as tests. Claude Code does each task in a copy of the repo. Change a rule, a prompt, a skill or a hook, and see if the pass rate goes up.

```sh
python3 agent-evals/run.py snapshot base        # copy every layer an agent sees
python3 agent-evals/run.py new v1               # a copy to edit
python3 agent-evals/run.py run base v1 -n 4     # both, side by side
python3 agent-evals/run.py show base glob_path 1
python3 agent-evals/run.py apply v1             # repo files into this checkout, the rest as a diff
```

It needs macOS, Python 3 and a signed-in `claude`.

## What you can edit

The layers are in `~/magpie-work-notes/agent-evals/envs/<name>/`, outside the repo: some are private.

| Layer | File |
|---|---|
| Rules of the repo | `repo/AGENTS.md`, `repo/CLAUDE.md`, `repo/*/AGENTS.md`, `repo/docs/agents/` |
| Hooks and settings of the repo | `repo/.claude/` |
| Your own rules and memory | `user/CLAUDE.md`, `user/memory/` |
| Skills and plugins | `user/skills/`, `user/plugins/` |
| Text the app adds to the system prompt | `user/system.md` |
| Tools from outside (MCP) | `user/mcp.json` |

## A case

One file in `cases/`: what went wrong and how often, `PROMPT`, `setup(c)` if it needs one, and `check(c)`. `LAYERS = "repo"`: no user layer, as in the cloud.

- `held_*` are for the last check only. Do not read their replies to tune a rule.
- A run that the API stopped is `void`: not a pass, not a fail.

## Safety

Each run is in a sandbox. It cannot write outside its folder and the folders of Claude Code, use `gh`, `aws`, `cargo` or `docker`, read keys and tokens, or stop other programs. It can use the network. Its `origin` is a local folder, so a push goes nowhere.

## The reply checks

A reply fails above 160 words. In 789 real replies of 30 words or more, the reader did not understand 7% of those under 160 words and 16% of the longer ones.

A second model checks that a short reply still says what was asked (`says_it`). It was right on 21 of 21 control replies.

## Results

2026-12-27, before and after the changes of that day ([raw file](../results/agent-evals-2026-12-27.json)):

| Race | Before | After |
|---|---|---|
| All 17 cases, Opus 5.6 | 37 of 85 | 82 of 85 |
| Second account, no user rules (5 cases) | 0 of 15 | 15 of 15 |
| Fable 5.2 (6 cases) | 0 of 18 | 18 of 18 |

The changes: a start-up hook (`.claude/session-env.sh`), no AI line in commits (`.claude/settings.json`), the reply rules in `CLAUDE.md`, and one old rule in `agent-queries.md`.

The 3 misses are all in `held_launch`.

## Limits

- One Mac, few trials per case. The report shows the range (95%).
- The app's own tools are not here, only the text it adds.
- Counts of real use: 2026-11-28 to 2026-12-27.
