//! Deletes for privacy: whole traces by user, by session, by filter or by id, and their bytes off the disk.
//!
//! `Store::delete_traces` removes every trace that matches, whole: all its spans, its summary and its scores. It is
//! a commit of its own, like a drop (`Store::drop_before`): the writes before it commit first, so the delete commit
//! holds the delete and nothing else.
//!
//! - Its place among the writes. The delete has a record in the write log and a place in the writer's queue. The
//!   writer finds the matching traces when the delete's turn comes, in the store as it is after every write before
//!   it. When the log is applied again after a crash, the same happens in the same order: a span written after the
//!   delete stays, also a span of the same user.
//! - A stop between the two commits (the traces index first, then the spans). The traces index has lost the
//!   summaries, the span index still has the spans. `repair` finishes the delete: it removes every span whose trace
//!   has no summary (`finish_delete`). So the commit record holds one flag and no list, however many traces went.
//!   (To take the delete back, the record would need every deleted summary and score.)
//! - A query that is refused (D322). A filter runs a query, and a query can be refused while it runs: the word
//!   limit of `contains` and `prefix` (contains.rs), which depends on the segments of that moment. The filter is
//!   tried at the call, before its record (`Store::delete_traces`), and the writer tries it again at its turn
//!   (`Writer::delete_traces`). A refusal at its turn changes no document, is committed past its record, and is the
//!   error of the call; it never fails the store, and no open applies that record again.
//! - Memory: one bit per trace number, one entry per saved-sum row that loses a span, the id of each session that
//!   loses a trace, and 50,000 trace ids at a time if the store has scores. No id string per span.
//!
//! A deleted document is in no answer from the commit on, but its bytes stay in its segment file until a merge
//! writes that segment again. `Store::purge_deleted` writes again, now, every segment that holds a deleted document.
//! It joins neighbours in time in one merge where the merge rule would join them after it, so every live document
//! is written at most once (`CappedMerges::purge_plan`).

use tantivy::query::{BitSetDocSet, ConstScorer, Explanation, Scorer};
use tantivy::{BitSet, FutureResult};

use super::*;
use crate::packs::At;
use crate::query::{term, DistinctNum, Plan};
use crate::TraceFilter;

/// Which traces `Store::delete_traces` removes. JSON: `{"userId": "u1"}`, `{"sessionId": "s1"}`,
/// `{"traceIds": ["a", "b"]}`, `{"filter": {"service": "checkout", "to": 1700000000000}}`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub enum DeleteTraces {
    /// Every trace that has a span with this `user_id`. (`TraceFilter::user_id` is less: the one user that the
    /// summary names.) A trace with spans of two users goes whole, with the spans of the other user.
    UserId(String),
    /// Every trace that has a span with this `session_id`, and every score on the session (`Score::session_id`).
    SessionId(String),
    /// These traces. Scores of a listed trace go also when the trace has no span.
    TraceIds(Vec<String>),
    /// Every trace that `Store::find_traces` gives for this filter (a tree: `and`, `or`, `not`, ranges of totals,
    /// `root`, `any_span`, `any_score`). A filter with no condition is refused: it matches every trace.
    Filter(TraceFilter),
}

/// The error of a delete that does not say which traces: `{}`, two of the fields, no JSON object (D591). The server
/// shows this text (`redact.rs`): it holds nothing of the request.
/// The refusal of a delete by a filter with `inputText` or `outputText` (`Store::delete_traces`).
pub(crate) const SIDE_TEXT: &str = "delete: inputText and outputText are only for reads. Check the matching traces before deleting by traceIds";
pub(crate) const WHICH_TRACES: &str = "say which traces to delete, with one of the fields userId, sessionId, traceIds or filter: {\"sessionId\": \"chat-1\"}";

impl DeleteTraces {
    /// The JSON of a caller (a request of the server, a call of a package). serde's own error for `{}` is "expected
    /// value at line 1 column 2": true, and no help.
    pub(crate) fn read(text: &[u8]) -> serde_json::Result<DeleteTraces> {
        use serde::de::{Error, IgnoredAny, MapAccess, Visitor};
        /// The count of the keys of an object.
        struct Keys(usize);
        impl<'de> Deserialize<'de> for Keys {
            fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Keys, D::Error> {
                struct V;
                impl<'de> Visitor<'de> for V {
                    type Value = Keys;
                    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                        f.write_str("an object")
                    }
                    fn visit_map<A: MapAccess<'de>>(self, mut m: A) -> std::result::Result<Keys, A::Error> {
                        let mut n = 0;
                        while m.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {
                            n += 1;
                        }
                        Ok(Keys(n))
                    }
                }
                d.deserialize_map(V)
            }
        }
        crate::json::read(text).map_err(|e| {
            let none = match crate::json::read::<Keys>(text) {
                Ok(Keys(n)) => n != 1, // one field: its own error (an unknown name, a bad value)
                // Too deep or no JSON: its own error, with the place. Another JSON value (`[]`) or no text: no field.
                Err(_) => text.trim_ascii().is_empty() || crate::json::read::<IgnoredAny>(text).is_ok(),
            };
            if none { serde_json::Error::custom(WHICH_TRACES) } else { e }
        })
    }
}

/// What `Store::delete_traces` did. When the call returns it, the delete is committed.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteReport {
    pub traces_deleted: u64,
    pub spans_deleted: u64,
    pub scores_deleted: u64,
    /// Span segments that held a deleted span.
    pub segments_touched: u64,
    /// Segments of both indexes that hold deleted documents after this delete (of this one or of earlier ones).
    /// The bytes of those documents are still in the segment files. 0: they are in no segment file.
    /// `Store::purge_deleted` brings it to 0.
    pub segments_with_deleted: u64,
}

/// What `Store::purge_deleted` did.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PurgeReport {
    /// Segments written again without their deleted documents (a segment with no live document only goes).
    /// Neighbours in time are written into one new segment where they fit together, so fewer segments come out.
    /// Such a group can hold a segment with no deleted document: it is counted here too.
    pub segments_rewritten: u64,
    /// Live documents written again: the cost. Each is written once. The live documents of a neighbour with no
    /// deleted document, written again in a group, are counted here too.
    pub docs_rewritten: u64,
    /// Deleted documents that left the files.
    pub docs_removed: u64,
    /// Segments that hold deleted documents when the call returns. 0 unless other writes ran during the call: then
    /// these are documents deleted after the call began.
    pub segments_with_deleted: u64,
    /// Bytes of all files of the store before and after.
    pub bytes_before: u64,
    pub bytes_after: u64,
    /// Bytes of the old copy of an upgrade in place that this purge removed first. 0: the store had none.
    /// After a relink the store uses the same files, so these bytes were shared and little room comes free.
    ///
    /// The old copy holds the store as it was before the upgrade, with the text that was deleted since. A purge
    /// promises that the text is gone, so it is a finalize of the upgrade too, and `upgrade::undo` refuses after it.
    pub old_copy_bytes_removed: u64,
    /// The tight pack (docs/pack-design.md section 9): packs that were made again from
    /// their live rows, packs with no live row that were removed, rows that the new files hold empty, and the
    /// bytes of the files of those packs before and after.
    pub packs_made_again: u64,
    pub packs_removed: u64,
    pub pack_rows_emptied: u64,
    pub pack_bytes_before: u64,
    pub pack_bytes_after: u64,
}

/// One merge of a purge: the segments that it writes again, into one new segment.
pub(super) struct Rewrite {
    ids: Vec<SegmentId>,
    /// Live and deleted documents of those segments.
    docs: u64,
    dead: u64,
    /// The segment that replaces them (None: they had no live document).
    done: FutureResult<Option<tantivy::SegmentMeta>>,
}

/// Sessions per rebuild of session rows in a delete: bounds the rows held in memory.
const SESSION_CHUNK: usize = 10_000;

impl Store {
    /// Deletes whole traces for privacy: every trace that `what` matches, with all its spans, its summary and its
    /// scores.
    ///
    /// Returns what went. It commits: first everything written so far, then the delete as a commit of its own. A crash
    /// at any point leaves each store before the delete or after it, never between.
    ///
    /// When the call returns, no query gives the deleted data: no list, count, sum, session row, `get_trace`,
    /// `get_scores` or text search, on this store and (within about 0.5 s) on read-only stores. Saved sums and session
    /// rows are exact after it.
    ///
    /// What goes, and what stays:
    ///
    /// - Whole traces only. A trace that matches goes with every span, also spans of another user or session.
    /// - Scores on a session (`Score::session_id`) go when the delete names the session, and when it takes the last
    ///   trace of their session.
    /// - A span written after the call stays, also when it has the same user or trace id: it starts the trace again. To
    ///   keep a user out for good, refuse their spans before they reach the store.
    ///
    /// The bytes: a deleted span is hidden, but its text stays in its segment file until that segment is written again
    /// (`DeleteReport::segments_with_deleted`). `purge_deleted` does that now. No write-log file holds a deleted span
    /// when this call returns, unless another thread wrote to the same log file during the call (`purge_deleted` ends
    /// that too).
    ///
    /// A filter whose query is refused deletes nothing, and the store goes on. The call returns the
    /// `Error::InvalidQuery` that `find_traces` gives for the filter: for example, a `contains` or `prefix` text of
    /// several pieces that matches too many different words in one segment.
    // A session with no trace left has no row, so nothing would list its scores. The traces are found when the delete's
    // turn comes among the writes.
    //
    // The filter is tried at the call and again at that turn, because the segments can differ by then; either way the
    // error is the answer of this call, and no later open of the store runs that delete. The write log holds a span
    // only until the commit after it.
    pub fn delete_traces(&self, what: &DeleteTraces) -> Result<DeleteReport> {
        // An invalid delete is refused here, before its record. (A record whose query is refused at its turn no
        // longer stops an open, D322: but what can be refused now is refused now, with nothing in the log.)
        // The depth rule first, before every other reason to return, the same count as for the filter of a query
        // (`query::check_levels`), on the filter itself and before anything that calls itself for each level (a
        // serializer, the plan, the clone for the writer thread): a filter is a tree, and its JSON is a record of
        // the log. (The first rule here counted the levels of the JSON of the delete, AFTER it had made that
        // JSON: a filter of 20,000 `not` ended the process, and the count was not the count of a query. A filter
        // 126 levels deep was once taken, and a store that stopped before the commit of the delete did not open
        // again.)
        if let DeleteTraces::Filter(tf) = what {
            tf.check_depth("delete: ")?;
            // A text on one side (`inputText`, `outputText`, ANU-162) is for reads only: the record of a delete is
            // the JSON of its filter, and a build of before refuses a field that it does not know, so a store with
            // such a record would not open there. Refused here, at any level, before the record and before a trace
            // goes. (The server shows this message whole: `crates/server/src/redact.rs`.)
            if tf.has_side_text() {
                return Err(Error::InvalidQuery(SIDE_TEXT.into()));
            }
        }
        // Its record must read back as the request (the review of ANU-149). `serde_json` writes a number that is not
        // finite (infinity, NaN: a bound of `ScoreFilter`) as `null`, which reads back as "no bound": the first run
        // deleted nothing, and an open or a restore deleted the trace. Every finite number reads back the same
        // (`float_roundtrip`), so this refuses exactly such numbers, in every field, also in one that comes later.
        if serde_json::to_vec(what).ok().and_then(|b| serde_json::from_slice::<DeleteTraces>(&b).ok()).as_ref() != Some(what) {
            return Err(Error::InvalidQuery("delete: a number of the filter is not finite (infinity or NaN), and the write log cannot hold it".into()));
        }
        let f = self.front.as_ref().ok_or(Error::ReadOnly)?;
        match what {
            DeleteTraces::UserId(id) | DeleteTraces::SessionId(id) if id.is_empty() => {
                return Err(Error::InvalidQuery("delete: the id is empty".into()));
            }
            DeleteTraces::TraceIds(ids) if ids.is_empty() => return Ok(DeleteReport::default()),
            DeleteTraces::Filter(tf) => {
                if serde_json::to_value(tf).ok() == serde_json::to_value(TraceFilter::default()).ok() {
                    return Err(Error::InvalidQuery("delete: the filter has no condition, so it matches every trace".into()));
                }
                // Builds every query, and runs the joins of the filter on the last commit (D322): a query can be
                // refused while it runs (the word limit of `contains` and `prefix`), and a filter that is refused
                // now is refused here, with nothing in the log. This is the first door only: the delete finds its
                // traces at its turn, in other segments, and can be refused there too (`Writer::delete_traces`).
                let (spans, ts, packs) = self.all();
                self.joined(&At::new(&spans, &packs), &spans, &ts, tf)?;
            }
            _ => {}
        }
        let record = self.record(&OpRef::Delete(what))?;
        let (ack, answer) = mpsc::sync_channel(1);
        let seq = {
            let _room = f.sink_room(&record)?;
            // Under the log's lock, like a write: the delete is behind everything accepted before this call.
            let mut wal = f.wal.lock().unwrap();
            let tx = f.tx.lock().unwrap();
            let tx = tx.as_ref().ok_or_else(|| refuse("the store is closed".into()))?;
            let seq = f.append(&mut wal, record)?.seq;
            tx.send(Msg::Delete { seq, what: what.clone(), ack }).map_err(|_| refuse("the store's writer has stopped".into()))?;
            seq
        };
        let (report, last) = answer.recv().map_err(|_| refuse("the store's writer has stopped".into()))?;
        // After its commit, and after the log sink (`Options::log_sink`) has its record and the record of its outcome
        // (`last`, ANU-149): also for a refusal, so that a copy of the log never runs what the caller was told is
        // refused. A failure of the writer is the answer at once.
        if matches!(report, Ok(_) | Err(Error::InvalidQuery(_))) {
            f.kept(last.max(seq))?;
        }
        report
    }

    /// Deletes all data of one user: `delete_traces` with `DeleteTraces::UserId`.
    pub fn delete_user(&self, user_id: &str) -> Result<DeleteReport> {
        self.delete_traces(&DeleteTraces::UserId(user_id.to_string()))
    }

    /// Deletes one session: `delete_traces` with `DeleteTraces::SessionId`. The scores on the session go too.
    pub fn delete_session(&self, session_id: &str) -> Result<DeleteReport> {
        self.delete_traces(&DeleteTraces::SessionId(session_id.to_string()))
    }

    /// Takes the bytes of deleted documents off the disk, and waits until that is done.
    ///
    /// It writes again every segment of both indexes that holds a deleted document: deleted by `delete_traces`,
    /// `delete_trace` or `drop_before`, or replaced by `upsert`. Writes and queries go on meanwhile.
    ///
    /// It commits first, so no write-log file holds a span that was deleted before this call. When it returns with
    /// `segments_with_deleted` 0, no file of the store holds a document that was deleted before the call: not its text,
    /// not its ids, not its words in the dictionaries.
    ///
    /// The folder then holds no file of a segment that a commit no longer names, and this store holds none open. The
    /// call waits for that, also for a merge of the store that still read an old segment.
    ///
    /// Four limits:
    ///
    /// - The files are unlinked, not overwritten: what the file system and the drive do with freed blocks is theirs.
    /// - A read-only store in another process, and a query that is running, hold the old files open until they move on
    ///   (about 0.5 s).
    /// - An `Export` that began before the delete is not stopped. It still gives the deleted spans, and the bytes of
    ///   its files stay on the disk until it is dropped. Drop every export before a purge that must be complete.
    /// - Copies outside the store folder (backups, files uploaded to S3) are not touched.
    ///
    /// The cost is the live documents of those segments (`docs_rewritten`), however few were deleted. A user with
    /// traces all over the time range has a deleted span in every segment, so the whole store is written again: on 10 M
    /// spans, 9.98 M to remove 799 (`docs/FINDINGS.md` F41).
    ///
    /// So delete everything of a privacy request first, then purge once: one call serves many deletes.
    // Segments that are neighbours in time go into one new segment where the merge rule would join them after the
    // purge, so each live document is written once, not twice. A segment with no deleted document is not touched,
    // unless it is such a neighbour. A log file goes at the first commit that holds all its records.
    pub fn purge_deleted(&self) -> Result<PurgeReport> {
        if self.front.is_none() {
            return Err(Error::ReadOnly);
        }
        let mut report = PurgeReport { bytes_before: self.disk_bytes()?, ..Default::default() };
        // The packs (docs/pack-design.md section 9, step 1): the pack job that runs is cancelled, and the purge waits
        // for its end. So its files are gone, and no job and no pack that is made again runs next to this purge: a
        // pack made before a purge is never published after it.
        let _packs = self.front.as_ref().and_then(|f| f.pack.alone("a purge of deleted spans"));
        super::publish::step(31);
        // The old copy of an upgrade in place first (docs/DESIGN-UPGRADE.md B10): this store holds the writer lock.
        if let Some((root, live)) = &self.path {
            report.old_copy_bytes_removed = super::upgrade::purge_old_copy(root, live)?;
        }
        // Round 1 starts its merges right after a commit: every segment with deleted documents is in one of them,
        // alone or with neighbours (`purge_round`). Such a merge can lose against a merge of the merge rule that
        // holds one of its segments: then nothing of the purge's merge counts, and the rule's merge made a new
        // segment. If that one began before the commit, it copied documents that the commit deleted, so its segment
        // holds them, as deleted documents. Round 2 writes again, each alone, what still has deleted documents:
        // those segments, and the other segments of a group that lost.
        //
        // Why nothing is left after round 2. A segment that a merge from before the commit holds is alone in round
        // 1 (the rule knows that it is held). The call waits for that round: so each such merge has ended, or one
        // of its segments is gone and it will fail. In round 2 a merge of one segment can then lose only against a
        // merge that began after the commit, and that one copies no deleted document.
        //
        // Both rounds after the first, and the last check, read the segments from `meta.json` only after Tantivy's
        // running step has ended (`Writer::settle`): a merge that has just ended takes its segments out of the
        // list before it saves the file, and a plan made from the file in between would miss the new segment.
        let mut clean: HashSet<SegmentId> = HashSet::new();
        let mut tried: Vec<SegmentId> = Vec::new();
        let mut why = String::new();
        for round in 0..2 {
            let jobs = self.ask(|ack| Msg::Purge { first: round == 0, clean: clean.clone(), ack })?;
            tried = jobs.iter().flat_map(|j| j.ids.iter().copied()).collect();
            if round == 0 {
                super::publish::step(32);
            }
            let mut lost = false;
            for job in jobs {
                match job.done.wait() {
                    Ok(new) => {
                        report.segments_rewritten += job.ids.len() as u64;
                        report.docs_rewritten += job.docs;
                        report.docs_removed += job.dead;
                        clean.extend(new.map(|m| m.id())); // deleted documents in it later are new ones
                    }
                    Err(e) => {
                        lost = true;
                        why = format!("round {}: the merge of {:?} failed: {e}", round + 1, job.ids.iter().map(|i| i.short_uuid_string()).collect::<Vec<_>>());
                        testing::PURGE_LOST.fetch_add(1, Relaxed);
                    }
                }
            }
            if !lost {
                tried.clear();
                break;
            }
        }
        // A merge of the merge rule that held a segment of a merge of this purge, and lost: it cannot be taken, and
        // until it ends it keeps the files of that old segment in the folder and writes a new segment that no commit
        // will name. Both can hold the deleted text. The end waits for each such merge (`Writer::purge_end`), on this
        // thread: the writer thread goes on with the writes.
        let first_wait = Duration::from_millis(1);
        let mut wait = first_wait;
        let left = loop {
            match self.ask(Msg::Purged)? {
                Some(left) => break left,
                None => std::thread::sleep(wait),
            }
            wait = (wait * 2).min(Duration::from_millis(50));
        };
        testing::PURGE_WAITED.fetch_add(u64::from(wait > first_wait), Relaxed);
        // A segment of the last round that is still there was not written again by anyone: a real failure.
        if let Some(id) = tried.iter().find(|id| left.contains(id)) {
            return Err(refuse(format!("purge: segment {} could not be written again; its deleted documents are still on disk ({why})", id.uuid_string())));
        }
        report.segments_with_deleted = left.len() as u64;
        // Steps 3 and 4 of section 9: every pack with a dead row is made again, in one commit.
        self.purge_packs(&mut report, _packs.is_some())?;
        report.bytes_after = self.disk_bytes()?;
        Ok(report)
    }

    /// The numbers of the traces that `what` names, at the commit this store shows.
    fn matching(&self, what: &DeleteTraces) -> Result<NumSet> {
        // The packs of the same commit: a text condition of the filter asks them too (gate 6b, finding L1).
        let (spans, ts, packs) = self.all();
        let fs = &self.fields;
        match what {
            // From the spans: the summary names only one user and one session of a trace.
            DeleteTraces::UserId(id) => self.run(&spans, &*term(fs.user_id, id), &DistinctNum, true),
            DeleteTraces::SessionId(id) => self.run(&spans, &*term(fs.session_id, id), &DistinctNum, true),
            DeleteTraces::TraceIds(ids) => self.run(&ts, &TermSetQuery::new(ids.iter().map(|t| Term::from_field_text(fs.tr_id, t))), &DistinctNum, true),
            DeleteTraces::Filter(tf) => match self.joined(&At::new(&spans, &packs), &spans, &ts, tf)? {
                Some(q) => self.run(&ts, &*q, &DistinctNum, true),
                None => Ok(NumSet::default()),
            },
        }
    }

    /// The query on the traces index for the traces of a filter (None: no trace): every query of the filter built,
    /// and its joins run on these two searchers. A join can be refused while it runs (`Error::InvalidQuery`: the
    /// word limit, contains.rs); nothing here changes the store.
    fn joined(&self, at: &At, spans: &Searcher, ts: &Searcher, tf: &TraceFilter) -> Result<Option<Box<dyn Query>>> {
        let mut all = Vec::new();
        self.plan_filter(at, tf, &mut all)?;
        self.resolve(spans, ts, Plan::All(all))
    }
}

/// The test switches of the search for the traces of a delete (`Writer::find`): none (the product, and every record
/// that an open applies again), `testing::refuse_deletes`, `testing::fail_deletes`.
#[derive(Clone, Copy)]
pub(super) enum Hook {
    None,
    Refuse,
    FailRead,
}

/// What a delete of traces did on the writer thread (`Writer::delete_traces`).
pub(super) enum Deleted {
    Done(DeleteReport),
    /// Its query was refused (D322): no document changed, and a commit holds the number of its record. The error
    /// is the answer of the call. It is not a failure of the writer: the store goes on.
    Refused(Error),
}

impl Writer {
    /// `Store::delete_traces` on the writer thread. `seq` is the number of the delete's log record. What was
    /// written before it is committed first, so the traces are found in the store as it is at the delete's turn,
    /// and the delete commit holds nothing else (module doc).
    ///
    /// Two parts (D322, docs/agent-storage.md "A delete whose query is refused"). Part 1 finds the traces and
    /// changes nothing (`find`). Its query can be REFUSED (`Error::InvalidQuery`: the word limit of `contains` and
    /// `prefix`, which depends on the segments of this moment): that is an outcome of the delete, `Deleted::Refused`,
    /// and never an error of this function. The record of a refused delete must not be applied again by a later
    /// open, where other segments could let the same filter pass and delete what the caller was told is still
    /// there: so a commit holds the number of the record BEFORE this returns, and the caller is answered after.
    /// Part 2 changes both indexes and commits (`delete_inner`). `Err`: a failure of the writer, of either part
    /// (D68); the next open applies the record again.
    ///
    /// The outcome (ANU-149, D699): once part 1 has decided, and before the commit of either answer, the writer
    /// appends a record that says it (`Op::DeleteOutcome`): every kind of delete, as the rule of D322 holds for every
    /// kind. A log sink gets it as every record, and the caller is answered only when the sink has it
    /// (`Store::delete_traces`). So a restore from a copy of the log gives the outcome of the first run, on other
    /// segments: a replay skips a delete that the log says was refused, and runs one that ran with no word limit.
    /// Returns the number of the outcome record too: the last record that the caller waits for (`seq` with no log).
    ///
    /// `Store::open` calls this too, for a record that it applies again: a refused record changes nothing there,
    /// and the open goes on. `logged`: the outcome that the log holds for this delete (`Replay::outcome`; None for a
    /// call). With one, the delete gives that outcome and appends none: "ran" searches with no word limit, "refused"
    /// changes nothing. With none, this decides, and appends the outcome before the commit of either answer, in an
    /// open too (`outcome`): every decision is in the log before a commit holds it. `hook`: a test switch (`Hook`).
    pub(super) fn delete_traces(&mut self, what: &DeleteTraces, seq: u64, hook: Hook, logged: Option<bool>) -> Result<(Deleted, u64)> {
        if self.dirty {
            self.commit()?;
        }
        (self.applied_seq, self.dirty) = (seq, true); // with nothing to delete, the next commit holds the record
        let found = match logged {
            None => self.find(what, hook),
            // The same traces as in the first run: the same documents (every record before it is applied), and no
            // refusal by the segments of this replay. The limit bounds the memory of one query (contains.rs): the
            // first run kept it, on its own segments.
            Some(true) => {
                // The work limit of a search in packs is lifted for the same reason (docs/pack-design.md 8.4).
                self.view.word_limit = u32::MAX;
                let scan = std::mem::replace(&mut self.view.pack_scan, u64::MAX);
                let found = self.find(what, hook);
                self.view.word_limit = crate::contains::MAX_WORDS;
                self.view.pack_scan = scan;
                found
            }
            Some(false) => Err(Error::InvalidQuery("the write log says that this delete was refused in its first run".into())),
        };
        let nums = match found {
            Ok(nums) => nums,
            Err(why @ Error::InvalidQuery(_)) => {
                let last = if logged.is_none() { self.outcome(seq, false)? } else { seq };
                // Nothing changed since the commit above. The number of this commit is the one of the record, or of
                // its outcome (`applied_seq`), and it is higher than the one of the last commit, as `repair` needs it.
                self.commit()?;
                return Ok((Deleted::Refused(why), last));
            }
            Err(e) => return Err(e),
        };
        let last = if logged.is_none() { self.outcome(seq, true)? } else { seq };
        let res = self.delete_inner(what, nums);
        if res.is_err() {
            self.forget();
        }
        res.map(|report| (Deleted::Done(report), last))
    }

    /// Appends the outcome of the delete of record `of` to the log (`Op::DeleteOutcome`). The locks in the order of
    /// the callers, as the retention timer (`retention_tick`). An append that fails fails the store under the lock of
    /// the log (`Front::append`). Not with no log. Returns its number (`of`: no record).
    ///
    /// In an open (the review of ANU-149): the open decided a delete that has no outcome in the log (its process
    /// stopped before the outcome), or finishes one (`finish_delete`). The outcome gets the next number, after the
    /// last record of the log (`Wal::append_at_open`: on the disk, and to the log sink with the records that it lacks
    /// after the replay, before anything else can append). `opened_to` keeps its number: the commit at the end of
    /// the replay holds it (`Store::open`). Without it, a copy of the log decided again on its own segments, and a
    /// later delete with an outcome "ran" took a span that the store had accepted after the open.
    ///
    /// The commit of the delete holds the outcome too when it comes right after the delete (no caller appended
    /// between the two: the usual case): `applied_seq` is its number. So the log file of the delete is covered
    /// when the call returns, and goes, with the deleted text in it (the promise of `Store::delete_traces`). Else
    /// the outcome goes into the queue of this thread behind the records before it, as a record that changes
    /// nothing, and a later commit holds it: a commit holds a number only when it holds every record before it.
    fn outcome(&mut self, of: u64, ran: bool) -> Result<u64> {
        if self.opts.durability == Durability::None {
            return Ok(of);
        }
        let record = Wal::encode(&OpRef::DeleteOutcome { of, ran }, false)?;
        if self.replaying {
            let at = self.wal.lock().unwrap().append_at_open(record)?;
            self.opened_to = at.seq;
            if at.seq == of + 1 {
                self.applied_seq = at.seq; // the delete is the last record of the log: its commit holds both
            }
            return Ok(at.seq);
        }
        let mut wal = self.wal.lock().unwrap();
        let tx = self.tx.lock().unwrap();
        let at = wal.append(Some(record)).inspect_err(|e| {
            self.shared.failed.lock().unwrap().get_or_insert_with(|| e.to_string());
        })?;
        if at.seq == of + 1 {
            self.applied_seq = at.seq;
        } else if let Some(tx) = tx.as_ref() {
            let _ = tx.send(Msg::Op { at, bytes: 0, op: Prepared::Nothing, ahead: false });
        }
        // (No queue: the store is closing. The record stays in the log, and the next open applies it: it changes
        // nothing.)
        Ok(at.seq)
    }

    /// Part 1 of a delete: the numbers of its traces, at the last commit. It reads only.
    fn find(&self, what: &DeleteTraces, hook: Hook) -> Result<NumSet> {
        match hook {
            Hook::None => self.view.matching(what),
            Hook::Refuse => Err(Error::InvalidQuery("testing::refuse_deletes: the delete is refused at its turn".into())),
            Hook::FailRead => Err(refuse("testing::fail_deletes: a read failed in the search for the traces of a delete".into())),
        }
    }

    /// Part 2 of a delete: `nums` go, from both indexes, in a commit of their own.
    fn delete_inner(&mut self, what: &DeleteTraces, nums: NumSet) -> Result<DeleteReport> {
        let fs = self.fields;
        let (spans, ts) = self.view.both();
        let nums = Arc::new(nums);
        let mut report = DeleteReport { traces_deleted: nums.len, ..Default::default() };
        let has_scores = ts.search(&TermQuery::new(Term::from_field_u64(fs.doc_type, DOC_SCORE), IndexRecordOption::Basic), &Count)? > 0;
        // Scores of listed traces go by the ids given: a trace with scores and no span has no summary to find.
        let listed = match what {
            DeleteTraces::TraceIds(ids) => Some(ids),
            _ => None,
        };
        if let (true, Some(ids)) = (has_scores, listed) {
            for chunk in ids.chunks(SCORE_DELETE_IDS) {
                report.scores_deleted += self.delete_scores(&ts, chunk.iter().map(|t| Term::from_field_text(fs.trace_id, t)).collect())?;
            }
        }
        // Sessions that lose the scores on them (`Score::session_id`): the named session, and every session that has
        // no trace left after this delete.
        let mut emptied: BTreeSet<String> = BTreeSet::new();
        if let DeleteTraces::SessionId(id) = what {
            emptied.insert(id.clone());
        }
        // The touched rule of a pack job (docs/pack-design.md 5.2): a delete of a candidate cancels the job.
        self.pack_touch_nums(&nums);
        let gone = ByNum::new(nums.clone(), true);
        // What the spans take from the saved sums: one pass over the columns of the spans that go.
        let (taken, touched) = if nums.len > 0 { self.view.run(&spans, &gone, &rollup::Taken, true)? } else { Default::default() };
        report.spans_deleted = taken.values().map(|d| d.count().unsigned_abs()).sum();
        report.segments_touched = touched;
        if nums.len > 0 {
            self.bulk.delete_now(&self.index, Box::new(gone.clone()))?;
            self.traces.delete_query(Box::new(gone.clone()))?; // only summaries have a trace number there
            // One pass over the summaries that go: their sessions, and their ids if there are scores to find.
            // ponytail: holds the id of every session that loses a trace (about 60 bytes each). Merge the sorted
            // session columns of the segments chunk by chunk if a delete over millions of sessions needs less.
            let mut sessions: BTreeSet<String> = BTreeSet::new();
            let mut ids: Vec<Term> = Vec::new();
            for seg in ts.segment_readers() {
                let ff = seg.fast_fields();
                let num = ff.u64(f::TRACE_NUM)?;
                if num.max_value() < gone.lo || num.min_value() > gone.hi {
                    continue;
                }
                let (id, session) = (ff.str(f::TRACE_ID)?.expect("the schema has a trace id column"), ff.str(f::TR_SESSION)?);
                let mut ords: BTreeSet<u64> = BTreeSet::new();
                for doc in 0..seg.max_doc() {
                    if seg.is_deleted(doc) || !num.first(doc).is_some_and(|n| nums.contains(n)) {
                        continue;
                    }
                    ords.extend(session.as_ref().and_then(|s| s.term_ords(doc).next()));
                    if has_scores && listed.is_none() {
                        ids.extend(column_text(&id, doc)?.map(|t| Term::from_field_text(fs.trace_id, &t)));
                        if ids.len() >= SCORE_DELETE_IDS {
                            report.scores_deleted += self.delete_scores(&ts, std::mem::take(&mut ids))?;
                        }
                    }
                }
                for ord in ords {
                    let mut text = String::new();
                    session.as_ref().expect("an ordinal came from it").ord_to_str(ord, &mut text)?;
                    sessions.insert(text);
                }
            }
            if !ids.is_empty() {
                report.scores_deleted += self.delete_scores(&ts, ids)?;
            }
            // The session rows of those sessions, made again from the summaries that stay.
            let skip = |n: u64| nums.contains(n);
            let mut left = sessions.into_iter().peekable();
            while left.peek().is_some() {
                let chunk: BTreeSet<String> = left.by_ref().take(SESSION_CHUNK).collect();
                for (id, row) in session::rebuild(&ts, &fs, &chunk, &skip, HashMap::new())? {
                    self.traces.delete_term(Term::from_field_text(fs.ss_id, &id));
                    match row {
                        Some(doc) => drop(self.traces.add_document(doc)?),
                        None => drop(emptied.insert(id)),
                    }
                }
            }
            self.cache.forget_nums(&nums);
        }
        if has_scores {
            let emptied: Vec<String> = emptied.into_iter().collect();
            for chunk in emptied.chunks(SCORE_DELETE_IDS) {
                report.scores_deleted += self.delete_scores(&ts, chunk.iter().map(|s| Term::from_field_text(fs.sc_session, s)).collect())?;
            }
        }
        if nums.len == 0 && report.scores_deleted == 0 {
            report.segments_with_deleted = self.dead_segments()?.len() as u64;
            return Ok(report);
        }
        self.commit_inner(false, Some(Alone::Delete(&nums, taken)))?;
        report.segments_with_deleted = self.dead_segments()?.len() as u64;
        Ok(report)
    }

    /// Deletes the scores of these traces (terms of the trace id field) or on these sessions (terms of the score's
    /// session field). Returns how many there were.
    fn delete_scores(&mut self, ts: &Searcher, traces: Vec<Term>) -> Result<u64> {
        let scores = BooleanQuery::intersection(vec![
            Box::new(TermSetQuery::new(traces)) as Box<dyn Query>,
            Box::new(TermQuery::new(Term::from_field_u64(self.fields.doc_type, DOC_SCORE), IndexRecordOption::Basic)),
        ]);
        let n = ts.search(&scores, &Count)? as u64;
        if n > 0 {
            self.traces.delete_query(Box::new(scores))?;
        }
        Ok(n)
    }

    /// A delete stopped between its two commits: the traces index has it, the span index still has the spans of
    /// the deleted traces. Finish it. The delete was a commit of its own and every span has a summary with its
    /// trace number at every whole commit, so the spans to delete are exactly those whose number has no summary
    /// now. One bit per trace, no list in the commit record.
    ///
    /// `log_ran`: the log has no outcome for it (a log of an older build, or one that lost the outcome with the
    /// machine). The first run decided "ran" (the traces index has the delete): that goes into the log before the
    /// commit that finishes it (`outcome`), so that a copy of the log gives it too (ANU-149).
    pub(super) fn finish_delete(&mut self, seq: u64, log_ran: bool) -> Result<()> {
        if log_ran {
            self.wal.lock().unwrap().used_up_to(seq); // after the delete, also when the log lost its record
            self.outcome(seq, true)?;
        }
        let mut live = NumSet::default();
        for seg in self.treader.searcher().segment_readers() {
            let num = seg.fast_fields().u64(f::TRACE_NUM)?;
            for doc in 0..seg.max_doc() {
                if let Some(n) = num.first(doc).filter(|_| !seg.is_deleted(doc)) {
                    live.insert(n);
                }
            }
        }
        self.bulk.delete_now(&self.index, Box::new(ByNum::new(Arc::new(live), false)))?;
        self.finish_spans(seq)
    }

    /// The committed segments of both indexes that hold deleted documents.
    fn dead_segments(&self) -> Result<Vec<SegmentId>> {
        let mut out = Vec::new();
        for w in [&self.index, &self.traces] {
            out.extend(w.index().searchable_segment_metas()?.into_iter().filter(|m| m.num_deleted_docs() > 0).map(|m| m.id()));
        }
        Ok(out)
    }

    /// Waits until `meta.json` of both indexes names the segments that Tantivy holds now (ANU-66). When a merge
    /// ends, Tantivy takes the old segments out of its list first and saves the file after, in one step of its
    /// one updater thread. In between, the file still names a segment that is gone: a merge of it fails at once,
    /// and a check that reads the file still sees it. A garbage collection is a step of the same thread, so it
    /// ends after the step that runs now. (A commit is such a step too: the first round needs no wait.)
    fn settle(&self) -> Result<()> {
        self.index.garbage_collect_files().wait()?;
        self.traces.garbage_collect_files().wait()?;
        Ok(())
    }

    /// One round of `Store::purge_deleted`: starts merges of its own, so that every committed segment that holds
    /// deleted documents and is not in `clean` is in one of them. A merge writes its segments again without the
    /// deleted documents. The caller waits for the merges; this thread goes on with the writes.
    ///
    /// The first round asks the merge rule of each index which neighbours to put into one merge
    /// (`CappedMerges::purge_plan`): a segment written again alone can be small enough for the rule to join it
    /// with its neighbours right after, and then it is written twice. The second round is for what lost a race
    /// in the first; each segment alone (`Store::purge_deleted` says why).
    ///
    /// The first round commits first, also with nothing to write. The log files of everything written so far go
    /// with that commit. And the commit record of the commit before becomes a deleted document, which this purge
    /// removes: the record of a commit with a `delete_trace` names the trace and holds its scores as they were.
    // ponytail: the commit lets the merge rule start merges too, and a merge here can hold the same segment as one
    // of those. One of the two is then thrown away (Tantivy keeps the first that ends). Hold the rule during the
    // commit if a purge on a busy store shows much double work.
    pub(super) fn purge_round(&mut self, first: bool, clean: &HashSet<SegmentId>) -> Result<Vec<Rewrite>> {
        if first {
            // A pack made before a purge is never published after it (docs/pack-design.md section 9, step 1).
            self.pack_cancel("a purge of deleted spans");
            self.dirty = true;
            self.commit()?;
        } else {
            self.settle()?;
        }
        let mut plan = Vec::new();
        for (w, rule) in [(&mut self.index, &self.span_rule), (&mut self.traces, &self.trace_rule)] {
            let groups = if first && !testing::PURGE_ALONE.load(Relaxed) {
                rule.purge_plan()
            } else {
                let dead = w.index().searchable_segment_metas()?.into_iter().filter(|m| m.num_deleted_docs() > 0 && !clean.contains(&m.id()));
                dead.map(|m| vec![m]).collect()
            };
            plan.push((w, groups));
        }
        let pause = testing::PURGE_PAUSE_MS.load(Relaxed);
        if pause > 0 {
            std::thread::sleep(Duration::from_millis(pause));
        }
        let mut jobs = Vec::new();
        for (w, groups) in plan {
            for group in groups {
                let ids: Vec<SegmentId> = group.iter().map(|m| m.id()).collect();
                let (docs, dead) = group.iter().fold((0, 0), |(docs, dead), m| (docs + m.num_docs() as u64, dead + m.num_deleted_docs() as u64));
                jobs.push(Rewrite { done: w.merge(&ids), ids, docs, dead });
            }
        }
        Ok(jobs)
    }

    /// The end of a purge. None: a merge still runs that cannot be taken (`lost_merges`); the caller asks again.
    ///
    /// First no such merge runs: each has ended, and removed the files of its new segment and of the old segments
    /// that it kept (`SegmentUpdater::end_merge` of our Tantivy). A merge loses when another merge of one of its
    /// segments ends first, or when a commit takes out one of its segments that has no live document left. This
    /// call holds the writer, so no commit comes between this look and the collection below, and the purge has
    /// waited for its own merges. A merge of another purge can end between the two: its files are of a segment
    /// that the other purge writes again, and that purge waits for it.
    /// Then one garbage collection more, and this store's readers move to the segments as they are now, so the
    /// files of the old segments are held by no one here and their bytes are free. (Between commits the readers
    /// stay on the segments of the last commit; a merge alone does not move them.) Returns the segments with
    /// deleted documents.
    pub(super) fn purge_end(&mut self) -> Result<Option<Vec<SegmentId>>> {
        if self.lost_merges()? {
            return Ok(None);
        }
        self.settle()?;
        self.reader.reload()?;
        self.treader.reload()?;
        self.show();
        self.known.let_go();
        self.dead_segments().map(Some)
    }

    /// Says if a merge of either index runs that cannot be taken: another merge of one of its segments ended first,
    /// or a commit took one of its segments out. Both indexes: a file of `traces/` was left without the second half.
    fn lost_merges(&self) -> Result<bool> {
        Ok(self.index.lost_merges().wait()? || self.traces.lost_merges().wait()?)
    }
}

/// The documents with a trace number in the set (`inside`), or with a trace number that is not in it.
#[derive(Clone)]
pub(super) struct ByNum {
    set: Arc<NumSet>,
    inside: bool,
    /// The smallest and the largest number in the set (an empty set: `lo > hi`).
    lo: u64,
    hi: u64,
}

impl std::fmt::Debug for ByNum {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ByNum({} numbers, inside: {})", self.set.len, self.inside)
    }
}

impl ByNum {
    pub(super) fn new(set: Arc<NumSet>, inside: bool) -> ByNum {
        let lo = set.words.iter().position(|w| *w != 0).map_or(u64::MAX, |i| i as u64 * 64 + set.words[i].trailing_zeros() as u64);
        let hi = set.words.iter().rposition(|w| *w != 0).map_or(0, |i| i as u64 * 64 + 63 - set.words[i].leading_zeros() as u64);
        ByNum { set, inside, lo, hi }
    }

    fn has(&self, n: u64) -> bool {
        self.set.contains(n) == self.inside
    }
}

impl Query for ByNum {
    fn weight(&self, _: EnableScoring<'_>) -> tantivy::Result<Box<dyn Weight>> {
        Ok(Box::new(self.clone()))
    }
}

impl Weight for ByNum {
    fn scorer(&self, seg: &SegmentReader, boost: tantivy::Score) -> tantivy::Result<Box<dyn Scorer>> {
        let col = seg.fast_fields().u64(f::TRACE_NUM)?;
        let mut docs = BitSet::with_max_value(seg.max_doc());
        // A segment with no number of the set (the range is in the column header) is not read.
        if !self.inside || (col.max_value() >= self.lo && col.min_value() <= self.hi) {
            for doc in 0..seg.max_doc() {
                if col.first(doc).is_some_and(|n| self.has(n)) {
                    docs.insert(doc);
                }
            }
        }
        Ok(Box::new(ConstScorer::new(BitSetDocSet::from(docs), boost)))
    }

    fn explain(&self, seg: &SegmentReader, doc: DocId) -> tantivy::Result<Explanation> {
        match seg.fast_fields().u64(f::TRACE_NUM)?.first(doc).is_some_and(|n| self.has(n)) {
            true => Ok(Explanation::new("trace number", 1.0)),
            false => Err(tantivy::TantivyError::InvalidArgument(format!("doc {doc} does not match"))),
        }
    }
}
