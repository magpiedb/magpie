VERDICT: GO ON AFTER THESE FIXES (first part of the report, the review is still running)

- The check before a publish passes files that the reader refuses (a run step near 2^64; a zstd header with a dictionary id field that says 0).
- The reader opens a file with a key in no run, which the check refuses.
- 1 MiB of escaped one-word lines takes 1,031 MiB in the writer and 1,285 MiB in the check. The stop rule is 512 MiB.
- 2,500 random packs came back right.
