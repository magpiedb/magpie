# Lists, the work limit and the memory of packs (ANU-157, gate 7)

Read `pack-design.md` first: sections 7, 8 and 13. Then `agent-pack-search.md` (gate 6a) and
`agent-pack-store-search.md` (gate 6b). This page has the facts of the code of gate 7, its decisions, and at its
end the report.

Packs exist only in a build with the feature `test-next-format`.

**This page is not complete yet.** The code of the first push is described in the heads of `src/packs/ask.rs`
and `src/packs/account.rs`.

## Report

GATE 7 PARTLY (first push)

- **Built, first form:** lists of spans that stop early over packs, the two rounds of a count, the work limit, the
  memory account, the live part at the same time as the packs.
- **Ran:** `pack_docs` (15), `pack_pages` (14), `pack_store_search` (9), `pack_store_search_l1` (2) with the test
  format: all pass. One cloud machine, 4 CPUs, as root.
- **Not done:** the tests of gate 7, the planted bugs, the four whole modes, this page.
