REVIEW IN WORK

# Review of gate 9a (the copies of a store in crates/core)

Notes. The diff is read whole. Seen fail in a test so far:

- an upgrade of a store that had packs and has no live span is refused (`verify`, `sums.spans == 0`);
- an upgrade is refused when one span id has three copies (the kept texts are found by the span id alone).

Seen hold: a hard link that fails for real (another file system), a disk that is full in the copy of a pack.
