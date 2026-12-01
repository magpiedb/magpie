# Mistakes already made here (do not repeat)

From Rule 1 of the root `AGENTS.md`: no claim without proof. Each line is a mistake that happened, and its lesson.

- A commit message said "10 engines" when 8 were tested. Count from `results/`, not from memory.
- Three engines returned saved answers on repeat runs (result caches on by default), which looked 20x faster than real. Turn result caches off and say so.
- A doc line said a scale run was "not re-queried after the fixes" when it had been. Check the order of events in the logs before you write about them.
- A test script reused an old container with less memory than the script said.
- `for a in "x y"; do cmd $a; done` in zsh passes ONE argument. Use `${=a}` or an array.
- In zsh a glob that matches nothing stops the whole command: `rm -rf a b*` then deletes nothing, not even `a`. Use `setopt nullglob` or `find`.
- The first write-log version passed its own smoke test and still had 3 data-loss bugs. They were found only by tests that crash the store at random points and compare with a reference. New storage code is not done until the model test and `magpie-stress crash` cover it.
- Real text has U+2028/U+2029. They are legal inside JSON strings, but Node's `readline` splits lines on them, so a harness reads half a span. `bench/real/convert.mjs` writes them as `\u2028` escapes.
- `ps` RSS counts file cache from mmap. For memory limits use `phys_footprint` (see `bench/scale/src/main.rs` `rss_now`). The same holds for `peak_rss_mb` in the scale result files (`ru_maxrss`): it is not the engine's own memory.
- A ticket comment said what a profile showed before the profile file was read. The file did not exist (the run ended before the profiler started). Read the output first, then write about it.
- "A dropped store does not wait for its merges" was taken as harmless. It was not: Tantivy frees a dropped index writer's lock at once but still runs its queued tasks, so a merge ended after the drop and deleted files that the next store in the same process had just opened (F24). A flaky test is a bug report: find the cause before you call it noise.
- A helper reported a load 30x slower on real data; on a quiet machine it was not slower at all. Times from a busy machine are not even good for comparisons between two runs.
- A test script step was `run && mv result ...; git checkout old-result`. The step's status was that of `git checkout`, so two failed crash runs showed as PASS. Only the missing result files gave it away. Take the status from the test command itself, and read the result file before you write "pass".
- Two helpers each wrote a rule for the same thing (the preview of a trace's output). After they were made one rule, the crash test failed on every kill: its reference still had the old rule. When a rule changes, search every reference copy of it: `crates/core/tests/model.rs`, `stress/src/main.rs`, `bench/SPEC.md`, the package READMEs.
- A helper reported a test that failed 1 time in 40 and guessed the cause. The guess was close but not the cause. Make the error print its reason, catch one failure, then widen the race with a switch until the old code fails often (F43).
- Our ClickHouse test made its text index without word positions, and we called its phrase time (86 ms) a result. The option that keeps positions was in the version we ran. Before you compare with another engine, read its docs for the index option that fits the query, and write the setting in the result file.
- A brief said the made-up text has few repeats. It was 72% repeats. Measure the data before you explain a size with it.
- A data set's card gave wrong counts (LMCache: 787 sessions on the card, 767 in the files). Count the rows before you write a number.
- A doc blamed battery power for a slower 100 M load, from one number (the one-core generator was slower on battery). On AC power the same loads were slower still; the cause was in the code (F21). Before you blame the machine, check the thing you blame on the same runs you explain.
- A ticket said that Thai text was "one long token". It was 12 pieces, cut at the tone marks. Print the tokens before you write what the tokenizer does.
- The model test's generator could make two query shapes (an `or` next to another field in a span condition; saved sums with a time range below the top of a tree), but made them too rarely: two planted bugs passed. A generator that can make a shape is not proof that it does. Plant the bug and see the test fail.
- Two merge rules gave the same counts in a measurement. The cause was a third thing (the merge limit after a reopen). When two variants give the same numbers, check that the switch works before you write about them.
- A smoke test said "the segment is not written again" and still passed with the rule turned off: its segments were too small to count as finished. Plant the bug to see the test fail.
- In zsh, `cmd 2>&1 >/dev/null | grep x` sends stdout to the pipe too (multios): 200 MB of text went into the tool output. Write to files: `( cmd > /dev/null ) 2> err.txt`.
- A load with a mask policy showed 0% more time on three data sets. The masking still costs CPU: it runs on the caller's thread, and the writer thread was the slow one. A wall time of a pipeline with two threads shows only the cost on the slower one (F55).
- A count of the steps of a search left out the look-ups of a term in a word list. The count said 2.0 to 3.6 times today's work for a word; the clock said 2.4 to 18 times (F51). A count predicts a time only when it holds every kind of work: time one case before you trust it.
- `git checkout <file>` was used to take back one edit. It took back every edit of the session in that file. Take one edit back with the editor.
- Two branches each added tests at the end of one file. Git put the last lines they share (`Ok(())` and `}`) after the conflict block, and "keep both sides" left the first test open. After a conflict, run `cargo check --workspace --all-targets` before the long test script.
