# stress: `magpie-stress`

Read the root `AGENTS.md` first. Commands: `docs/agents/commands.md` in the repo root, section "Stress".

```
stress/             crash, concurrency, updates, big spans, soak
```

## The crash test

- `magpie-stress crash --tag X` replaces the durability in the name of the result file: use `--tag x-disk` and `--tag x-os`.
- `magpie-stress crash` overwrites `results/stress-crash-os.json` and `-disk.json`: copy them to a name of your own, then `git checkout` the two files.
- The spans of the crash test have attributes and events (`with_json`: nested values, numbers at the ends of 64 bits, texts with escapes, the two reserved keys of `serde_json`), made from the ids of the span, so the child and the model of the parent make the same; `verify` compares every field of every span while the store has fewer than 6,000 traces, and of a sample of the traces above that (`verify(.., 3000)`: every second trace from 6,000 on, and so on); the runs of 20 kills stay far under 6,000. The tool is built with the feature `raw_value` of `serde_json` on (`stress/Cargo.toml`), as the server is. The result says how many spans had them (`spans_written_with`). Without them a change of JSON handling passed the crash test.
- `magpie-stress crash` checks its store with a word count (`marker`, one for each span of `span()`). A new long text of the stress tool must not hold that word (`long`), or the model fails at every position and the result looks like lost writes.

## Memory readings

- The memory reading at the end of a `magpie-stress` run (`footprint_mb`) moved from 53 to 79 MB for the same run. Do not compare runs with it: the peak follows the pace of the run (merges).
