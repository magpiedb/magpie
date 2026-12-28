# difftest: the same random texts and stores for two builds

Made for the review of step B (`review/step-b.md`). All texts are made up by the program.

```sh
git worktree add --detach /tmp/before 2e87311e
git worktree add --detach /tmp/after a51553d2
for w in before after; do
  mkdir -p /tmp/dt-$w && cp -r review/difftest/src /tmp/dt-$w/ && cp Cargo.lock /tmp/dt-$w/
  sed "s#ENGINE#/tmp/$w/crates/core#" review/difftest/Cargo.toml.in > /tmp/dt-$w/Cargo.toml
  (cd /tmp/dt-$w && cargo build --release)
done
diff <(/tmp/dt-before/target/release/difftest cut 0 164) <(/tmp/dt-after/target/release/difftest cut 0 164)
diff <(/tmp/dt-before/target/release/difftest store 3 150 /tmp/s-b | grep -v ' file ') \
     <(/tmp/dt-after/target/release/difftest store 3 150 /tmp/s-a | grep -v ' file ')
```

No output of `diff`: no difference. A line `WRONG ANSWER` in an output: a store with pieces gave another answer than
a store with no pieces. `DIFF_BIG=1`: more writes of 512 KiB or more. The `file` lines (size and hash of each
segment file) differ between two runs of one build, so leave them out.
