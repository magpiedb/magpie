REVIEW IN WORK

# Review of gate 9a (the copies of a store in crates/core)

Notes. Done: the diff read whole; the tests of part 2 in both modes; the bytes of a normal store. In work: planted bugs, three of the four whole modes.

- F1 (will be MUST FIX): an upgrade of a store that ever had a pack and has no live span is refused, always. One line of `verify` is the cause; with that line changed the test passes.
- F2 (SHOULD): an upgrade is refused when one span id has three copies of a certain form.
- No wrong and no lost text was seen: 600 backups, 600 children (403 killed before their end), 500 random stores.
