STAGE 1 DONE ddbd7844

# The fourth integration of the packs: main, gate 9a and gate 9b

Stages 2 and 3 are in work. The whole report comes with the last commit.

| mode, on the code of stage 1 | passed | failed | ignored |
|---|---|---|---|
| plain | 1,164 | 2 | 64 |
| `--features pieces-off-default` | 1,164 | 2 | 64 |
| `--features test-next-format` | 1,304 | 4 | 64 |
| both features | in work | | |

- **2 failures** of each mode are the known ones of `tests/upgrade.rs` for root.
- **2 more** of `test-next-format` are of a busy machine: `thousands_of_words` compares two times, and
  `a_reader_over_a_purge_has_the_packs_of_its_commit` (gate 8) lost a race with a reader that moves on by itself.
