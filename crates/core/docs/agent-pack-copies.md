# The tight pack, gate 9a: the copies of a store in `crates/core` (ANU-157)

Read `pack-design.md` first: 3.12, 3.14, sections 4, 5.4, 5.5, 9, 10, 12 and 13. Then `agent-pack-job.md` (gate 5)
and `agent-pack-purge.md` (gate 8). This page is in work: its facts and decisions come with the code.

All of it is only in a build with the test feature `test-next-format`.

## Report

GATE 9A PARTLY (in work)

- **Built, with first tests:** `CommitPoint::files`, the backup, `Store::disk_bytes`, the upgrade that carries packs.
- **NOT done yet:** the stops of an upgrade, the races of a backup, the planted bugs, the four whole modes, the proof
  of the bytes of a normal build, this page.
