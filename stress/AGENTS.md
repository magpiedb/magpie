# stress: `magpie-stress`

Read the root `AGENTS.md` first. Commands: `docs/agents/commands.md` in the repo root, section "Stress".

```
stress/             crash, concurrency, updates, big spans, soak
```

## The crash test

- `magpie-stress crash --tag X` replaces the durability in the name of the result file: use `--tag x-disk` and `--tag x-os`.
- `magpie-stress crash` overwrites `results/stress-crash-os.json` and `-disk.json`: copy them to a name of your own, then `git checkout` the two files.
- `magpie-stress crash` checks its store with a word count (`marker`, one for each span of `span()`). A new long text of the stress tool must not hold that word (`long`), or the model fails at every position and the result looks like lost writes.

## Memory readings

- The memory reading at the end of a `magpie-stress` run (`footprint_mb`) moved from 53 to 79 MB for the same run. Do not compare runs with it: the peak follows the pace of the run (merges).
