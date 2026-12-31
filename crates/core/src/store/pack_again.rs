//! Packs made again, packs that leave, and the purge of packs (ANU-157; docs/pack-design.md 3.12, 3.14 and section
//! 9, gate 8 of section 13; docs/agent-pack-purge.md). Only a build with the test feature `test-next-format` has
//! this file.
//!
//! A row of a pack is DEAD when no live document names it. Nobody writes that down: it follows from the documents.
//!
//! - `remake`: one pack, made again from its live rows (3.14). Every row keeps its number, so no document changes.
//!   The new file has the next generation and a new name. It is checked as a new pack is (5.3, steps 1 to 5),
//!   against the rows of the old file.
//! - `Writer::pack_again`: ONE commit of the span index alone names the new generations and leaves out the packs
//!   that have no live row. The old files go right after it. A stop between: the next open removes them
//!   (`clean_packs`).
//! - `tick`: the rule of the background (section 9: more than a third of the rows dead; 3.12: an older tokenizer).
//! - `purge`: the part of `Store::purge_deleted` (section 9, steps 3 and 4): every pack with a dead row.
//! - `Writer::packs_without_rows`, `Writer::packs_gone`: a drop by time lets a pack go at its own commit.
//!
//! WHY NO WATCH. A job that makes a NEW pack must be cancelled by a touch of its traces (5.2). A pack that is made
//! again needs none: a row that no document names at the snapshot is named by none later (only the publish of the
//! pack makes such documents, and a merge copies them). A row that dies after the snapshot keeps its text in the
//! new file: it belongs to the next round, as a delete during a purge does.

use std::collections::HashSet;
use std::io::{Read, Seek, SeekFrom};

use super::pack_job::{fault, Ctx};
use super::publish::step;
use super::*;
use crate::pack::format::Unpacked;
use crate::pack::write::{self, Shape, SHAPE};
use crate::pack::{check, util::Res};
use crate::packs::{self, Named, Set};

/// The steps where a test can stop the process (`testing::PACK_ABORT_AT`): of a pack that is made again, of the
/// purge, and of a drop that lets a pack go. Next to `publish::STEPS`.
pub const STEPS: [(u64, &str); 17] = [
    (21, "again: the packs are chosen, no file is written"),
    (22, "again: a new file is written and flushed"),
    (23, "again: the check of a new file passed"),
    (24, "again: every new file is made, the writer is not asked yet"),
    (25, "again commit: what waited is committed"),
    (26, "again commit: the new files are open"),
    (27, "again commit: the commit is prepared and not made"),
    (28, "again commit: the commit is made"),
    (29, "again commit: the snapshot is shown, the old files are still there"),
    (30, "again commit: the old files are removed"),
    (31, "purge: the pack job has ended, nothing else is done"),
    (32, "purge: the first round has committed, its merges run"),
    (33, "purge: the merges are done and the readers moved, no pack is made again yet"),
    (34, "purge: the packs are made again and committed"),
    (41, "drop: the packs with no live row are out of the list, the commit is not made"),
    (42, "drop: the commit is made, the files are still there"),
    (43, "drop: the files are removed"),
];

/// One change of the pack list: this pack, as the commit names it now, gets this new generation, or leaves (None).
pub(crate) struct Change {
    pub old: Named,
    pub new: Option<Named>,
}

/// The answer of the writer to `Msg::PackAgain`.
pub(crate) enum Changed {
    /// The commit is made. For each change: is it in the commit? (False: the commit no longer named the old
    /// generation; nothing of it changed, and its new file is not named.) Then a file that could not be removed.
    Done(Vec<bool>, Option<String>),
    /// No commit was made and nothing changed: no new file is named.
    Refused(String),
}

/// What one round did (`testing::pack_again`, the purge).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AgainReport {
    /// Packs with a new generation: (id, the new generation).
    pub again: Vec<(u64, u32)>,
    /// Packs with no live row that left the commit.
    pub let_go: Vec<u64>,
    /// Rows that the new generations hold empty and that the old ones held with a text or as dead rows.
    pub rows_emptied: u64,
    /// Bytes of the files of the changed packs before, and after.
    pub bytes_before: u64,
    pub bytes_after: u64,
    /// A pack that was chosen and not changed, with the reason: another commit changed it first, or the store closes.
    pub skipped: Vec<(u64, String)>,
}

/// Which packs a round takes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Which {
    /// The rule of the background (section 9): more than a third of the rows dead, or an older tokenizer (3.12).
    Rule,
    /// The purge: every pack with a dead row.
    EveryDead,
}

/// The live rows of ONE pack: for each row, the start of the span whose document names it.
fn live_rows(fs: &Fields, s: &Searcher, id: u64, rows: usize) -> Result<Vec<Option<i64>>> {
    let mut out = vec![None; rows];
    for seg in s.segment_readers() {
        let Some(row_of) = packs::row_column(fs, seg)? else { continue };
        let ff = seg.fast_fields();
        let (pack_of, time) = (crate::packs::column(seg, f::PK_PACK)?, ff.i64(f::STARTED_AT)?);
        if pack_of.min_value() > id || pack_of.max_value() < id {
            continue;
        }
        for doc in (0..seg.max_doc()).filter(|d| !seg.is_deleted(*d)) {
            if pack_of.first(doc) != Some(id) {
                continue;
            }
            let row = row_of.first(doc).and_then(|r| usize::try_from(r).ok()).filter(|r| *r < rows);
            let Some(row) = row else {
                return Err(refuse(format!("pack {id} was not made again: a document names a row that it does not have ({rows} rows)")));
            };
            if out[row].replace(time.first(doc).unwrap_or(0)).is_some() {
                return Err(refuse(format!("pack {id} was not made again: two live documents name its row {row}")));
            }
        }
    }
    Ok(out)
}

/// The packs of a snapshot that a round changes: each with "it has no live row, it leaves" (true) or "it is made
/// again" (false).
fn chosen(ctx: &Ctx, s: &Searcher, set: &Set, which: Which) -> Result<Vec<(Named, bool)>> {
    let live = ctx.live_counts(s)?;
    let mut out = Vec::new();
    for n in set.named() {
        let alive = live.get(&n.id).copied().unwrap_or(0);
        if alive == 0 {
            out.push((n, true));
            continue;
        }
        // From the footer alone: the rule must not load every pack of the store.
        let (rows, old_words) = set.get(n.id)?.footer_facts()?;
        // Rows that an earlier round emptied are not dead, or it never ends (section 9).
        let dead = rows.saturating_sub(alive).saturating_sub(u64::from(n.emptied));
        let again = match which {
            Which::EveryDead => dead > 0,
            Which::Rule => dead * 3 > rows || old_words,
        };
        if again {
            out.push((n, false));
        }
    }
    Ok(out)
}

/// One pack made again (3.14): a new file with the next generation, from the rows that a live document of the
/// snapshot names. The file is written, flushed and checked. No commit names it yet. None: the store closes.
fn remake(ctx: &Ctx, s: &Searcher, set: &Set, old: &Named, shape: Shape) -> Result<Option<Named>> {
    let open = set.get(old.id)?;
    // Its own reader, never one of the searches: with no room that one holds the lane of the account.
    let pack = open.apart(&set.counts)?;
    let rows = pack.rows();
    let live = live_rows(&ctx.fields, s, old.id, rows)?;
    let folder = ctx.dir.join(packs::DIR);
    let generation = old.generation.checked_add(1).ok_or_else(|| refuse(format!("pack {} has no generation left", old.id)))?;
    let name = packs::file_name(old.id, generation);
    let path = folder.join(&name);
    // The file goes when anything below fails: no commit names it.
    struct Unmade<'a>(&'a Path, bool);
    impl Drop for Unmade<'_> {
        fn drop(&mut self) {
            if !self.1 {
                let _ = fs::remove_file(self.0);
            }
        }
    }
    let mut unmade = Unmade(&path, false);
    let mut writer = write::Writer::new(&folder, shape).map_err(fault)?;
    for frame in 0..pack.frames().len() {
        if ctx.closing() {
            return Ok(None);
        }
        let texts = pack.frame(frame).map_err(fault)?;
        let mut row = texts.rows().start;
        while row < texts.rows().end {
            let run = pack.run_of(row).ok_or_else(|| refuse(format!("pack {}: row {row} is in no run", old.id)))?;
            let of = pack.run_rows(run);
            writer.again_run(&texts, of.clone(), &mut |r| live[r]).map_err(fault)?;
            row = of.end;
        }
    }
    let made = writer.finish(&path, old.id, generation).map_err(fault)?;
    crate::dir::to_disk(&fs::File::open(&folder)?)?;
    step(22);
    if made.rows as usize != rows {
        return Err(refuse(format!("pack {} was not made again: the new file has {} rows for {rows}", old.id, made.rows)));
    }
    // The check before a publish (5.3, steps 1 to 5): the closed file is opened again, as any reader does. Its source
    // is the OLD file: a live row has the two texts of before, a dead row has no text.
    let mut kept: Option<(usize, Unpacked)> = None;
    let mut source = |row: u32| -> Res<Option<check::Text>> {
        let at = row as usize;
        let Some(started_at) = live.get(at).copied().flatten() else { return Ok(None) };
        let frame = pack.frame_of(at).ok_or_else(|| crate::pack::util::Fault::Wrong(format!("row {row} is in no frame")))?;
        if kept.as_ref().is_none_or(|k| k.0 != frame) {
            kept = Some((frame, pack.frame(frame)?));
        }
        let texts = &kept.as_ref().expect("set above").1;
        let mut input = Vec::new();
        let utf8 = || crate::pack::util::Fault::Wrong(format!("a text of row {row} is not UTF-8, or the row is not in its frame"));
        if !texts.input(at, &mut input) {
            return Err(utf8());
        }
        let output = texts.output(at).ok_or_else(utf8)?;
        Ok(Some(check::Text { input: String::from_utf8(input).map_err(|_| utf8())?, output: std::str::from_utf8(output).map_err(|_| utf8())?.to_string(), started_at }))
    };
    check::check(&path, &folder, old.id, generation, rows as u32, &mut source).map_err(fault)?;
    step(23);
    let mut file = fs::File::open(&path)?;
    let len = file.metadata()?.len();
    let mut tail = [0u8; crate::pack::format::TAIL];
    file.seek(SeekFrom::Start(len - tail.len() as u64))?;
    file.read_exact(&mut tail)?;
    let emptied = live.iter().filter(|l| l.is_none()).count() as u32;
    unmade.1 = true;
    Ok(Some(Named { id: old.id, generation, file: name, len, crc: u32::from_le_bytes(tail[4..8].try_into().expect("4 bytes")), emptied }))
}

/// One round: the packs that `which` takes are made again or leave, in one commit. The caller holds the turn of the
/// pack work (`Ctx::turn`, `Ctx::alone`).
pub(crate) fn round(ctx: &Ctx, which: Which, shape: Shape) -> Result<AgainReport> {
    let mut report = AgainReport::default();
    if ctx.fields.pk.is_none() {
        return Ok(report);
    }
    let (s, set) = {
        let snap = ctx.snap.lock().unwrap();
        (snap.0.clone(), snap.2.clone())
    };
    if set.is_empty() {
        return Ok(report);
    }
    let picked = chosen(ctx, &s, &set, which)?;
    if picked.is_empty() {
        return Ok(report);
    }
    step(21);
    let folder = ctx.dir.join(packs::DIR);
    let mut changes: Vec<Change> = Vec::new();
    // A pack that cannot be made again (a damaged file) does not stop the others (the review of gate 8, finding 3):
    // they are made and committed, and then the round fails with the error of that pack.
    let mut failed: Vec<(u64, Error)> = Vec::new();
    // The new files of this round go when the commit does not name them.
    let unnamed = |changes: &[Change], keep: &dyn Fn(usize) -> bool| {
        for (i, c) in changes.iter().enumerate() {
            if let Some(new) = c.new.as_ref().filter(|_| !keep(i)) {
                let _ = fs::remove_file(folder.join(&new.file));
            }
        }
    };
    for (old, leaves) in picked {
        if leaves {
            changes.push(Change { old, new: None });
            continue;
        }
        match remake(ctx, &s, &set, &old, shape) {
            Ok(Some(new)) => changes.push(Change { old, new: Some(new) }),
            Ok(None) => {
                report.skipped.push((old.id, "the store closes".into()));
                break;
            }
            Err(e) => failed.push((old.id, e)),
        }
    }
    // The error of the round: of one pack as it came, of several with their ids and the first one.
    let failure = |failed: Vec<(u64, Error)>| -> Option<Error> {
        let ids: Vec<u64> = failed.iter().map(|f| f.0).collect();
        let mut failed = failed.into_iter();
        match (failed.next(), ids.len()) {
            (None, _) => None,
            (Some((_, e)), 1) => Some(e),
            (Some((_, e)), n) => Some(refuse(format!("{n} packs were not made again (packs {ids:?}). The first: {e}"))),
        }
    };
    if changes.is_empty() {
        return failure(failed).map_or(Ok(report), Err);
    }
    step(24);
    let sent: Vec<(Named, Option<Named>)> = changes.iter().map(|c| (c.old.clone(), c.new.clone())).collect();
    // With no answer of the writer, nobody knows if the commit names the files: they stay, and the next open of a
    // writer removes those that no commit names (`clean_packs`).
    let answer = ctx.ask_writer(|ack| Msg::PackAgain { changes, ack }).inspect_err(|_| ctx.unsure.store(true, Relaxed))?;
    let (applied, not_removed) = match answer {
        Changed::Done(applied, not_removed) => (applied, not_removed),
        Changed::Refused(why) => {
            let all: Vec<Change> = sent.into_iter().map(|(old, new)| Change { old, new }).collect();
            unnamed(&all, &|_| false);
            return Err(refuse(format!("the packs were not made again: {why}")));
        }
    };
    let all: Vec<Change> = sent.into_iter().map(|(old, new)| Change { old, new }).collect();
    unnamed(&all, &|i| applied[i]);
    for (c, applied) in all.iter().zip(&applied) {
        if !applied {
            report.skipped.push((c.old.id, "another commit changed the pack first".into()));
            continue;
        }
        report.bytes_before += c.old.len;
        match &c.new {
            Some(new) => {
                report.again.push((new.id, new.generation));
                report.rows_emptied += u64::from(new.emptied.saturating_sub(c.old.emptied));
                report.bytes_after += new.len;
            }
            None => report.let_go.push(c.old.id),
        }
    }
    {
        let mut st = ctx.status.lock().unwrap_or_else(|e| e.into_inner());
        st.packs_again += report.again.len() as u64;
        if which == Which::Rule {
            st.packs_again_rule += report.again.len() as u64;
        }
        st.packs_let_go += report.let_go.len() as u64;
    }
    if let Some(e) = failure(failed) {
        return Err(e);
    }
    if let Some(why) = not_removed {
        return Err(refuse(why));
    }
    Ok(report)
}

/// The rule of the background, on the thread of the jobs, after each job: one round. An error is the last error of
/// the status; the packs stay as they are, and the next round tries again.
pub(crate) fn tick(ctx: &Ctx, shape: Shape) {
    if ctx.closing() || ctx.shared.failed.lock().unwrap().is_some() {
        return;
    }
    // After a round that failed the thread waits before the next one (the review of gate 8, finding 3): a pack that
    // cannot be made again would be read, and every other due pack made and thrown away, after each job.
    if WAIT.get().1.is_some_and(|until| std::time::Instant::now() < until) {
        return;
    }
    // A new file needs free disk, as a job does (section 11).
    if ctx.space.low(pending(&ctx.shared)).is_some() {
        return;
    }
    let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _turn = ctx.turn();
        round(ctx, Which::Rule, shape)
    }));
    let error = match ran {
        Ok(Ok(_)) => return WAIT.set((0, None)),
        Ok(Err(e)) => format!("a pack was not made again: {e}"),
        Err(_) => "the work that makes packs again panicked".to_string(),
    };
    // (A store that closes or fails under the round is no failure of the round.)
    if ctx.closing() || ctx.shared.failed.lock().unwrap().is_some() {
        return;
    }
    // One minute after the first failure, then twice as long each time, to about an hour.
    let failures = WAIT.get().0.saturating_add(1);
    let wait = Duration::from_millis(testing::PACK_AGAIN_WAIT_MS.load(Relaxed)) * (1 << (failures - 1).min(6));
    WAIT.set((failures, Some(std::time::Instant::now() + wait)));
    {
        let mut st = ctx.status.lock().unwrap_or_else(|e| e.into_inner());
        st.again_failed += 1;
        st.last_error = Some(error.clone());
    }
    ctx.tell(&error);
}

thread_local! {
    /// For the thread of the jobs of ONE store (`tick` runs on no other thread): the rounds that failed in a row,
    /// and the moment before which it starts no round.
    static WAIT: std::cell::Cell<(u32, Option<std::time::Instant>)> = const { std::cell::Cell::new((0, None)) };
}

/// The shape of the packs that the purge and a test make again: `SHAPE`, or the small frames of the tests of the
/// thread (`testing::PACK_THREAD`, its fourth number).
pub(crate) fn shape() -> Shape {
    match testing::PACK_THREAD[3].load(Relaxed) {
        1 => Shape { frame: 2 << 10, cut: 6 << 10, page: 1 << 10, level: 3, ..SHAPE },
        _ => SHAPE,
    }
}

impl Writer {
    /// The commit of packs that are made again or that leave (section 9): ONE commit of the span index alone, at
    /// the write-log number of the last commit, with the new list in its payload. No document changes. The error
    /// says if the index writer was changed before it: (false, ..) is an answer, (true, ..) fails the writer (D68).
    pub(super) fn pack_again(&mut self, changes: Vec<Change>) -> std::result::Result<Changed, (bool, Error)> {
        let after = |e: Error| (true, e);
        // 1. What waits is committed first: this commit holds the new list and nothing else.
        if self.dirty {
            self.commit().map_err(after)?;
        }
        step(25);
        // 2. A change holds only while the commit still names the pack as the round read it. (A drop can have let it
        // go since.)
        let mut list = self.packs.clone();
        let mut applied = Vec::with_capacity(changes.len());
        let mut gone: Vec<String> = Vec::new();
        for c in &changes {
            let at = list.iter().position(|n| *n == c.old);
            applied.push(at.is_some());
            let Some(at) = at else { continue };
            gone.push(c.old.file.clone());
            match &c.new {
                Some(new) => list[at] = new.clone(),
                None => drop(list.remove(at)),
            }
        }
        if gone.is_empty() {
            return Ok(Changed::Done(applied, None));
        }
        self.bulk.settle(&self.index).map_err(after)?;
        // 3. The new files are open BEFORE the commit that names them (7.1).
        let new_set = match Set::open(&self.pack_dir.0, &list, &self.pack_set) {
            Ok(set) => set,
            Err(e) => return Ok(Changed::Refused(e.to_string())),
        };
        let seq = match self.index.index().load_metas().map_err(|e| after(e.into()))?.payload {
            Some(p) => match payload_seq(&p, "the span index") {
                Ok(seq) => seq,
                Err(e) => return Ok(Changed::Refused(e.to_string())),
            },
            None => return Ok(Changed::Refused("the span index has no commit".into())),
        };
        step(26);
        // 4. The commit.
        (|| -> Result<()> {
            self.packs = new_set.named();
            let committing = testing::Committing::new();
            let payload = self.span_payload(seq);
            let mut prepared = self.index.prepare_commit()?;
            prepared.set_payload(&payload);
            step(27);
            self.last_opstamp = prepared.commit()?;
            drop(committing);
            step(28);
            self.reader.reload()?;
            Ok(())
        })()
        .map_err(after)?;
        // 5. The readers of this store move to the new files. A reader that still has the old snapshot keeps the old
        // files open (7.1).
        self.pack_set = new_set;
        self.show();
        step(29);
        // 6. A file goes only after the commit that does not name it (section 9).
        let not_removed = self.remove_packs(&gone).err().map(|e| e.to_string());
        step(30);
        Ok(Changed::Done(applied, not_removed))
    }

    /// Removes pack files that the last commit does not name, and flushes the folder.
    fn remove_packs(&self, files: &[String]) -> Result<()> {
        let folder = self.pack_dir.1.join(packs::DIR);
        let mut first: Option<Error> = None;
        for file in files {
            match fs::remove_file(folder.join(file)) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => {
                    let e = Error::Io(std::io::Error::new(e.kind(), format!("{}: a pack file that no commit names cannot be removed: {e}", folder.join(file).display())));
                    first.get_or_insert(e);
                }
            }
        }
        if !files.is_empty() {
            crate::dir::to_disk(&fs::File::open(&folder)?)?;
        }
        first.map_or(Ok(()), Err)
    }

    /// A drop by time (section 9): the packs of the commit that have no live row once every span before `cutoff` is
    /// gone. They leave the payload at the commit of the drop. `s`: the last commit, which holds every write.
    pub(super) fn packs_without_rows(&self, s: &Searcher, cutoff: i64) -> Result<Vec<Named>> {
        if self.packs.is_empty() || self.fields.pk.is_none() {
            return Ok(Vec::new());
        }
        let mut stay: HashSet<u64> = HashSet::new();
        for seg in s.segment_readers() {
            if packs::row_column(&self.fields, seg)?.is_none() {
                continue;
            }
            let ff = seg.fast_fields();
            let (pack_of, time) = (crate::packs::column(seg, f::PK_PACK)?, ff.i64(f::STARTED_AT)?);
            for doc in (0..seg.max_doc()).filter(|d| !seg.is_deleted(*d)) {
                // The drop takes a document whose start is before the cutoff; one with no start stays.
                if time.first(doc).is_none_or(|t| t >= cutoff) {
                    stay.extend(pack_of.first(doc));
                }
            }
        }
        Ok(self.packs.iter().filter(|n| !stay.contains(&n.id)).cloned().collect())
    }

    /// After the commit of a drop that no longer names these packs: the snapshot loses them, and their files go.
    pub(super) fn packs_gone(&mut self, gone: &[Named]) -> Result<()> {
        if gone.is_empty() {
            return Ok(());
        }
        self.pack_set = Set::open(&self.pack_dir.0, &self.packs, &self.pack_set)?;
        self.show();
        step(42);
        let files: Vec<String> = gone.iter().map(|n| n.file.clone()).collect();
        self.remove_packs(&files)?;
        step(43);
        Ok(())
    }
}

impl Store {
    /// The part of `purge_deleted` for the packs (section 9, steps 3 and 4), after its merges: every pack with a
    /// dead row is made again from its live rows, a pack with no live row leaves, and one commit names the new
    /// generations. The call waits for it. The caller holds the turn of the pack work.
    ///
    /// `turn`: the caller holds the turn (always, but for a purge from inside a job of a test). Then no pack work
    /// runs, and at the end every name in `packs/` that the commit does not name is removed, as at an open
    /// (`clean_packs`): the old file of an earlier purge or round that could not be removed, the new file of a round
    /// that failed. A name that cannot be removed is the error of the purge (the review of gate 8, finding 2): it
    /// may hold deleted text.
    ///
    /// NO SWEEP after a commit of packs that ended in an error (`Ctx::unsure`, D-pack-int5-1): its `meta.json` can be
    /// on the disk with the new list, and the snapshot has the old one (F230). A sweep by the snapshot would remove a
    /// pack that the store names. The writer has failed then, the purge is an error, and the next open sweeps by what
    /// the disk says.
    pub(super) fn purge_packs(&self, report: &mut PurgeReport, turn: bool) -> Result<()> {
        let Some(front) = &self.front else { return Ok(()) };
        step(33);
        let done = round(&front.pack, Which::EveryDead, shape());
        let swept = match turn && self.fields.pk.is_some() && !front.pack.unsure.load(Relaxed) {
            true => {
                let named = front.pack.snap.lock().unwrap().2.named();
                super::publish::clean_packs(&front.pack.dir, &named).map(drop)
            }
            false => Ok(()),
        };
        // The error of a pack that was not made again first: it says more than the file that it left.
        let done = done?;
        swept?;
        if let Some((id, why)) = done.skipped.first() {
            // Nothing was promised for a pack that another commit took away (a drop), but a pack that was not made
            // again still holds its dead rows.
            if why != "another commit changed the pack first" {
                return Err(refuse(format!("purge: pack {id} was not made again ({why}); its dead rows are still on disk")));
            }
        }
        report.packs_made_again = done.again.len() as u64;
        report.packs_removed = done.let_go.len() as u64;
        report.pack_rows_emptied = done.rows_emptied;
        (report.pack_bytes_before, report.pack_bytes_after) = (done.bytes_before, done.bytes_after);
        step(34);
        Ok(())
    }
}
