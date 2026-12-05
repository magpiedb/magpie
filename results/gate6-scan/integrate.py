#!/usr/bin/env python3
"""Gate 6 step 4 (ANU-72): makes the edits of `docs/gate6/scan-integration.patch` in a scratch copy of the checkout
(`git worktree add --detach <dir> <commit of the branch>`), so the patch is the `git diff` of a tree that was built
and tested, not a text written by hand. Each edit replaces `code` (in the file once) with `new`.

The edits are for main after gates 4 and 5 (`scan.rs` `ScanWeight::answer` asks the word limit, the fast prefix and
the fast search first; the scan is what is left): the streaming scan takes the place of the scan there, and the scan
of scan.rs stays behind a test switch as the reference.

Usage: integrate.py <scratch repo>
Then, in the scratch copy: build and run the suites (through `~/magpie-work-notes/slot.sh`), and
`git diff > docs/gate6/scan-integration.patch` (with the explanation in front of it)."""
import os, sys

repo = sys.argv[1]
STREAM = "crates/core/src/scan_stream.rs"
SCAN = "crates/core/src/scan.rs"
STORE = "crates/core/src/store.rs"
QUERY = "crates/core/src/query.rs"
CONTAINS = "crates/core/src/contains.rs"
BLOCKS = "crates/core/src/store_stream.rs"
OWNERS = "crates/core/tests/owners.rs"
PIECES = "crates/core/tests/pieces.rs"

EDITS = [
    # 1. The rule "no longer word has this word in it" has one copy again.
    (CONTAINS, "fn closed(word: &str) -> bool {", "pub(crate) fn closed(word: &str) -> bool {"),
    (STREAM, """/// No longer word has this word in it (`contains::closed`, which is private there; integration makes that one
/// `pub(crate)` and removes this copy): a Han or kana character is a word of its own, and a pair of characters of a
/// pair script is never a part of a longer word.
fn closed(word: &str) -> bool {
    let mut cs = word.chars();
    cs.next().is_some_and(|c| crate::tokenizer::is_cjk(c) || crate::tokenizer::is_pair(c) && cs.next().is_some())
}

""", ""),
    (STREAM, "use crate::span::{f, Fields};\nuse crate::store::ScanState;", "use crate::contains::closed;\nuse crate::span::{f, Fields};\nuse crate::store::ScanState;"),
    # 2. The store holds the workspace of its scan, and a test switch for the reference.
    (STORE, """pub(crate) struct ScanState {
    pub on: AtomicBool,
""", """pub(crate) struct ScanState {
    pub on: AtomicBool,
    /// The byte lease of the streaming scan of this store (scan_stream.rs; gate 6 step 4, D-g6s-5): 64 MiB.
    pub stream: Arc<crate::scan_stream::Workspace>,
    /// `testing::scan_reference`: the scan of scan.rs (whole texts in a small index in memory) answers where the
    /// streaming scan would, as its reference. Never on in a store of the product.
    pub reference: AtomicBool,
"""),
    (STORE, """    /// What the scan search of one store read since the store was opened: [stored spans, the bytes of their""", """    /// Makes the queries that one open store builds from now on use the scan of scan.rs (whole texts in a small index
    /// in memory) where the streaming scan would answer: the reference of the streaming scan, with no byte bound.
    /// Returns what it was.
    pub fn scan_reference(store: &super::Store, on: bool) -> bool {
        store.scan.reference.swap(on, std::sync::atomic::Ordering::Relaxed)
    }
    /// The byte lease of the streaming scan of one store: its limit, what it holds, its counts.
    pub fn scan_workspace(store: &super::Store) -> std::sync::Arc<crate::scan_stream::Workspace> {
        store.scan.stream.clone()
    }
    /// What the scan search of one store read since the store was opened: [stored spans, the bytes of their"""),
    # 3. `Store::build` gives each scan the requirements of its part, and the switch.
    (QUERY, """                let fast = crate::fast::Part::new(&words, inside, ask.clone()).map(std::sync::Arc::new);
""", """                let fast = crate::fast::Part::new(&words, inside, ask.clone()).map(std::sync::Arc::new);
                // The same part for the streaming scan (scan_stream.rs, gate 6): what answers a text with a pointer
                // when the fast search does not.
                let needs = std::sync::Arc::new(crate::scan_stream::Needs::new(crate::scan_stream::needs_of(&words, inside)));
                let reference = self.scan.reference.load(std::sync::atomic::Ordering::Relaxed);
"""),
    (QUERY, "counts: self.owner_counts.clone(), fast: fast.clone(), pattern, ask: ask.clone() })", "counts: self.owner_counts.clone(), fast: fast.clone(), pattern, ask: ask.clone(), needs: needs.clone(), reference })"),
    # 4. scan.rs: where the weight scanned its candidates, the streaming scan answers.
    (SCAN, """    /// The call (its search budget holds the kept words).
    pub ask: Arc<crate::fast::Ask>,
}
""", """    /// The call (its search budget holds the kept words).
    pub ask: Arc<crate::fast::Ask>,
    /// The requirements of the part for the streaming scan (scan_stream.rs, gate 6): what scans the candidates.
    pub needs: Arc<crate::scan_stream::Needs>,
    /// The test switch `testing::scan_reference` when the query was built: the scan of THIS file scans the
    /// candidates (whole texts in a small index), as the reference of the streaming scan.
    pub reference: bool,
}
"""),
    (SCAN, """            pattern: self.pattern.clone(),
            ask: self.ask.clone(),
        }
    }""", """            pattern: self.pattern.clone(),
            ask: self.ask.clone(),
            needs: self.needs.clone(),
            reference: self.reference,
        }
    }"""),
    (SCAN, """            every: self.every,
            counts: self.counts.clone(),
        }))""", """            every: self.every,
            counts: self.counts.clone(),
            part: crate::scan_stream::Part { needs: self.needs.clone(), which: self.which, fields: self.fields, searcher: scoring.searcher().cloned(), state: self.state.clone(), every: self.every, ws: self.state.stream.clone() },
            reference: self.reference,
        }))"""),
    (SCAN, """    every: bool,
    counts: Counts,
}
""", """    every: bool,
    counts: Counts,
    /// The streaming scan of this part and field (gate 6): the scan of the product.
    part: crate::scan_stream::Part,
    reference: bool,
}
"""),
    (SCAN, """        match (self.candidates(seg)?, own) {
            (c, Some((own, lease))) if c.is_empty() => Ok(Some(self.kept(own, lease, boost))),
            (c, None) if c.is_empty() => Ok(None),
            (c, own) => Ok(Some(self.scan(seg, c, boost, own)?)),
        }""", """        // The scan of the candidates. The scan of this file (no byte bound) only as the reference of a test.
        if self.reference {
            return match (self.candidates(seg)?, own) {
                (c, Some((own, lease))) if c.is_empty() => Ok(Some(self.kept(own, lease, boost))),
                (c, None) if c.is_empty() => Ok(None),
                (c, own) => Ok(Some(self.scan(seg, c, boost, own)?)),
            };
        }
        // The streaming scan (scan_stream.rs): the candidates are asked from the columns, each text is read as a
        // stream under the byte lease of the store, and the scorer keeps the candidates that matched. Today's
        // answer first, for the spans that are no candidates (the word limit was asked above): from the kept words
        // of the count when it has them, else today's query, which refuses before a text is read.
        match (self.part.first(seg)?, own) {
            (None, Some((own, lease))) => Ok(Some(self.kept(own, lease, boost))),
            (None, None) => Ok(None),
            (Some((candidates, first)), own) => {
                let today: Box<dyn Scorer> = match own {
                    Some((own, lease)) => Box::new(Kept { docs: ConstScorer::new(BitSetDocSet::from(own), boost), _lease: lease }),
                    None => self.today().scorer(seg, boost)?,
                };
                Ok(Some(self.part.scorer(seg, candidates, first, today, boost)?))
            }
        }"""),
    # 5. The test hooks: the reference is the query of the store with its switch on.
    (STREAM, """    pub fn reference(store: &Store, filter: &Filter) -> Result<Box<dyn Query>> {
        let q = crate::store::testing::query(store, filter);
        Ok(plain(&*q?))
    }""", """    pub fn reference(store: &Store, filter: &Filter) -> Result<Box<dyn Query>> {
        let was = crate::store::testing::scan_reference(store, true);
        let q = crate::store::testing::query(store, filter);
        crate::store::testing::scan_reference(store, was);
        Ok(plain(&*q?))
    }"""),
    # 6. Four tests are tests of the scan of scan.rs itself (its batches, the map of its resolver): they turn the
    #    reference on. With the streaming scan wired in and no change of a test, the core suite fails these four and
    #    no other (results/gate6-scan/logs/integration-suite-plain-before-the-test-edits.log).
    (OWNERS, "    testing::scan_batch_bytes(&stores[0], 300);\n", "    testing::scan_batch_bytes(&stores[0], 300);\n    testing::scan_reference(&stores[0], true); // the batches of the scan of scan.rs, the reference of the streaming scan\n"),
    (OWNERS, "    testing::OWNER_CACHE.set(Some(1 << 10));\n    // The fast search (gate 4) has no room: the segment falls back to the scan of change 3b-1.\n",
     "    testing::OWNER_CACHE.set(Some(1 << 10));\n    testing::scan_reference(&stores[0], true); // the resolver of owners.rs with its cache: the scan of scan.rs\n    // The fast search (gate 4) has no room: the segment falls back to the scan of change 3b-1.\n"),
    (PIECES, "    testing::scan_search(&st, true);\n    testing::scan_batches(&st);\n", "    testing::scan_search(&st, true);\n    testing::scan_reference(&st, true); // the batches of the scan of scan.rs, the reference of the streaming scan\n    testing::scan_batches(&st);\n"),
    (PIECES, "    // an answered query: the three texts are in three small indexes, each with 6,000 of the words\n    testing::scan_batches(&st);\n",
     "    testing::scan_reference(&st, true); // the small indexes of the scan of scan.rs, the reference of the streaming scan\n    // an answered query: the three texts are in three small indexes, each with 6,000 of the words\n    testing::scan_batches(&st);\n"),
    # 7. The note on the zstd library in store_stream.rs says what is true on main since store number 14: the crate
    #    names `zstd` itself (for packed.rs). No change of a Cargo file is needed.
    (BLOCKS, """//! THE ZSTD LIBRARY. `magpiedb` has no dependency of its own on `zstd` today, and step 4 may not change a Cargo
//! file. The five functions of the C library are declared here by name (`mod ffi`); they are in every build of the
//! crate, because Tantivy's feature `zstd-compression` links `zstd-sys` (`cargo tree -p magpiedb -i zstd-sys`).
//! Integration replaces `mod ffi` by the same calls through `zstd-safe` as a named dependency
//! (`docs/gate6/scan-integration.patch`): no new code in the build, only a name for what is there.
""", """//! THE ZSTD LIBRARY. The five functions of the C library that the stream needs are declared here by name
//! (`mod ffi`). The library is the one that the crate's own dependency `zstd` links (Cargo.toml: since store number
//! 14, for packed.rs; before that only Tantivy's feature `zstd-compression` linked it). Four of the five are also in
//! the bindings of that crate (`zstd::zstd_safe::zstd_sys`); `ZSTD_createDCtx_advanced`, which gives the stream the
//! allocator that takes every byte from the lease, is in those bindings only with their feature `experimental`,
//! which the build does not ask for. So the declarations stay here, next to the one place that calls them.
"""),
]

for path, code, new in EDITS:
    full = os.path.join(repo, path)
    text = open(full).read()
    assert text.count(code) == 1, f"{path}: the code of an edit is there {text.count(code)} times:\n{code[:200]}"
    if os.environ.get("CHECK"):
        continue
    open(full, "w").write(text.replace(code, new, 1))
print(f"{len(EDITS)} edits {'checked' if os.environ.get('CHECK') else 'made'} in {repo}")
