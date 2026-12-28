//! The TEST-ONLY publish of a pack (ANU-157; docs/pack-design.md section 13, gate 3: "a test-only publish into a store
//! with no traffic"). Only a build with the test feature `test-next-format` has this file.
//!
//! It gives the tests of gate 3 a store with packed spans: every reader of a stored text is then compared with a
//! control store (docs/agent-pack-docs.md). It is NOT the publish of the product (gate 5): no job on a thread, no
//! candidates, no touched rule, no ready segment, no clean-up after a crash. What it keeps of 5.2 to 5.4:
//!
//! - the texts are read WHOLE, through `owners::Texts`, from one snapshot (6.2, step 1);
//! - the row of a document comes from the document that gave it, never from a look by id (section 0, rule 1);
//! - the file is checked against the same texts before anything is published (5.3, steps 1 to 5);
//! - every live document of a trace goes in ONE commit of the span index, at the same write-log number (5.4);
//! - the writer forgets the facts and the tables of the packed traces before its next write (6.2, step 5).

use std::borrow::Cow;

use tantivy::store::StoreReader;
use tantivy::DocAddress;

use super::*;
use crate::owners::{Texts, CALL_CACHE};
use crate::pack::util::Fault;
use crate::pack::write::{Over, Shape, SHAPE};
use crate::pack::{check, write};
use crate::packs::{self, Named, Set};

/// What one test publish did (`testing::publish_packs`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Published {
    /// The id of the new pack. None: no document was packed, and nothing changed.
    pub pack: Option<u64>,
    /// Its file name in `packs/`.
    pub file: String,
    /// The traces that have a document in it.
    pub traces: Vec<String>,
    /// The traces that stay live, each with the limit of the writer that it is over (`pack::write::Over`).
    pub over: Vec<(String, String)>,
    /// Rows of the pack: one for each document.
    pub rows: u32,
    /// Bytes of the file, and of its new text.
    pub bytes: u64,
    pub new_text: u64,
}

/// `testing::PUBLISH_WRONG`: the next publish of this thread's stores writes documents against rule I4, so that a test
/// sees the rule and the readers refuse them. No file of a pack is wrong: only the documents. 0: a right publish.
///
/// 1: the first document keeps a text of its own. 2: the second document names the row of the first. 3: the last
/// document names a row after the last one of the pack. 4: the first document has `pk_row` and no `pk_pack`. 5: the
/// first document has a word of a words field. 6: the first document has an own piece in a column.
pub(crate) static WRONG: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn fault(e: Fault) -> Error {
    match e {
        Fault::Io(e) => Error::Io(e),
        other => refuse(format!("the pack was not published: {other}")),
    }
}

/// The whole input and output of a stored span document, and nothing else of it.
fn texts_of(fs: &Fields, texts: &mut Texts<'_>, s: &Searcher, a: DocAddress) -> Result<(String, String)> {
    let d = texts.whole(s.segment_reader(a.segment_ord), a.doc_id, s.doc(a)?)?;
    Ok((fs.text(&d, 0).into_owned(), fs.text(&d, 1).into_owned()))
}

impl Writer {
    /// `testing::publish_packs`. The error says if the index was changed before it: (false, ..) is an answer, and
    /// nothing of the store changed; (true, ..) is a failure of the writer.
    pub(super) fn publish_packs(&mut self, traces: &[String], shape: Option<Shape>) -> std::result::Result<Published, (bool, Error)> {
        let before = |e: Error| (false, e);
        let fs = self.fields;
        let Some([pk_pack, pk_row]) = fs.pk else {
            return Err(before(refuse("the schema of this store has no columns for a packed span".into())));
        };
        // 1. What waits is committed first: the swap commit holds the swap and nothing else (5.4, step 1).
        if self.dirty {
            self.commit_now(false).map_err(|e| (true, e))?;
        }
        let (s, set) = (self.reader.searcher(), self.pack_set.clone());
        let folder = self.pack_dir.1.join(packs::DIR);
        let first = !folder.exists();
        fs::create_dir_all(&folder).map_err(|e| before(e.into()))?;

        // 2. Every live document of each trace that is not packed, in the order of its start, with its whole texts.
        let mut ids: Vec<&String> = traces.iter().collect();
        ids.sort_unstable();
        ids.dedup();
        let mut out = Published::default();
        let mut writer = write::Writer::new(&folder, shape.unwrap_or(SHAPE)).map_err(|e| before(fault(e)))?;
        let mut texts = Texts::new(fs, Cow::Borrowed(s.segment_readers()), CALL_CACHE, self.view.owner_counts.clone(), set.clone());
        let mut rows_of: Vec<(DocAddress, u32, i64)> = Vec::new();
        let mut nums = NumSet::default();
        for id in ids {
            let found = s.search(&TermQuery::new(Term::from_field_text(fs.trace_id, id), IndexRecordOption::Basic), &DocSetCollector).map_err(|e| before(e.into()))?;
            let mut docs: Vec<(i64, DocAddress)> = Vec::new();
            for a in found {
                let seg = s.segment_reader(a.segment_ord);
                if packs::row_column(&fs, seg).map_err(before)?.is_some_and(|rows| rows.first(a.doc_id).is_some()) {
                    continue; // packed already: its row stays in its pack
                }
                let ff = seg.fast_fields();
                docs.push((ff.i64(f::STARTED_AT).map_err(|e| before(e.into()))?.first(a.doc_id).unwrap_or(0), a));
                if let Some(n) = ff.u64(f::TRACE_NUM).map_err(|e| before(e.into()))?.first(a.doc_id) {
                    nums.insert(n);
                }
            }
            if docs.is_empty() {
                continue;
            }
            docs.sort_unstable();
            let mut over = None;
            for (start, a) in &docs {
                let (input, output) = texts_of(&fs, &mut texts, &s, *a).map_err(before)?;
                over = writer.row(&input, &output, *start).map_err(|e| before(fault(e)))?;
                if over.is_some() {
                    break;
                }
            }
            if let Some(why) = over {
                out.over.push((id.clone(), format!("{why:?}")));
                if why == Over::Pack {
                    break; // the pack is full: the traces after this one stay live too
                }
                continue;
            }
            let rows = writer.end_trace().map_err(|e| before(fault(e)))?;
            if rows.len() != docs.len() {
                return Err(before(refuse(format!("the pack writer gave {} rows for the {} documents of trace {id:?}", rows.len(), docs.len()))));
            }
            rows_of.extend(docs.iter().zip(rows).map(|((start, a), row)| (*a, *row, *start)));
            out.traces.push(id.clone());
        }
        if rows_of.is_empty() {
            return Ok(out);
        }

        // 3. The file, flushed; then the folder `packs/`, and the folder above it the first time (5.2).
        let (id, generation) = (self.next_pack, 0);
        let name = packs::file_name(id, generation);
        let path = folder.join(&name);
        let made = writer.finish(&path, id, generation).map_err(|e| before(fault(e)))?;
        // 4. The check before a publish (5.3, steps 1 to 5), against the texts of the same snapshot. A failure from
        // here to the first change of the index removes the file.
        let checked = (|| -> Result<Arc<Set>> {
            crate::dir::to_disk(&fs::File::open(&folder)?)?;
            if first {
                crate::dir::to_disk(&fs::File::open(&self.pack_dir.1)?)?;
            }
            let mut by_row: Vec<Option<(DocAddress, i64)>> = vec![None; made.rows as usize];
            for (a, row, start) in &rows_of {
                match by_row.get_mut(*row as usize) {
                    Some(slot @ None) => *slot = Some((*a, *start)),
                    _ => return Err(refuse(format!("the pack writer gave the row {row} twice, or a row that the pack does not have ({} rows)", made.rows))),
                }
            }
            let mut source = |row: u32| -> crate::pack::util::Res<Option<check::Text>> {
                let Some((a, started_at)) = by_row[row as usize] else { return Ok(None) };
                let (input, output) = texts_of(&fs, &mut texts, &s, a).map_err(|e| Fault::Io(std::io::Error::other(e.to_string())))?;
                Ok(Some(check::Text { input, output, started_at }))
            };
            // The rows that this job packed: a row of the job that the pack has not is a fault of the check.
            let packed = u32::try_from(rows_of.len()).map_err(|_| refuse("the job packed more rows than a pack can have".into()))?;
            check::check(&path, &folder, id, generation, packed, &mut source).map_err(fault)?;
            let bytes = fs::read(&path)?;
            let tail = &bytes[bytes.len() - crate::pack::format::TAIL..];
            let named = Named { id, generation, file: name.clone(), len: bytes.len() as u64, crc: u32::from_le_bytes(tail[4..8].try_into().expect("4 bytes")) };
            let mut list = self.packs.clone();
            list.push(named);
            // Open as a file BEFORE the commit that names it: a snapshot is never shown with a pack that is not open.
            Set::open(&self.pack_dir.0, &list, &set)
        })();
        let new_set = match checked {
            Ok(set) => set,
            Err(e) => {
                let _ = fs::remove_file(&path);
                return Err(before(e));
            }
        };
        drop(texts);

        // 5. The swap. One delete: "a span of one of these traces AND the document has no `pk_row`". Then the facts of
        // each document, in the order of the rows, with its two numbers.
        let after = |e: Error| (true, e);
        self.bulk.settle(&self.index).map_err(after)?;
        let gone = TermSetQuery::new(out.traces.iter().map(|t| Term::from_field_text(fs.trace_id, t)));
        self.bulk.delete_now(&self.index, Box::new(packs::Unpacked(Box::new(gone)))).map_err(after)?;
        rows_of.sort_unstable_by_key(|(_, row, _)| *row);
        let wrong = WRONG.load(Relaxed);
        let (first_row, rows) = (rows_of[0].1, made.rows);
        let mut open: Option<(u32, StoreReader, CopyColumns)> = None;
        for (i, (a, row, _)) in rows_of.iter().enumerate() {
            if open.as_ref().is_none_or(|o| o.0 != a.segment_ord) {
                let seg = s.segment_reader(a.segment_ord);
                open = Some((a.segment_ord, seg.get_store_reader(1).map_err(|e| after(e.into()))?, CopyColumns::open(seg).map_err(after)?));
            }
            let (_, stored, columns) = open.as_ref().expect("opened above");
            let d: TantivyDocument = stored.get(a.doc_id).map_err(|e| after(e.into()))?;
            let mut new = facts_document(&fs, &d, columns, a.doc_id);
            // (A wrong document, for a test of rule I4: `WRONG`.)
            let row = match (wrong, i) {
                (2, 1) => first_row,
                (3, _) if i + 1 == rows_of.len() => rows,
                _ => *row,
            };
            match (wrong, i) {
                (1, 0) => new.add_text(fs.input, "a text that a packed document must not have"),
                (5, 0) => new.add_text(fs.w[0], "stray"),
                (6, 0) => new.add_u64(fs.p[0], 7),
                _ => {}
            }
            if (wrong, i) != (4, 0) {
                new.add_u64(pk_pack, id);
            }
            new.add_u64(pk_row, u64::from(row));
            self.index.add_document(new).map_err(|e| after(e.into()))?;
        }
        drop(open);

        // 6. One commit of the span index alone, at the write-log number of the last commit of both indexes, with the
        // pack in its payload. The traces index does not change: no summary changes.
        (|| -> Result<()> {
            let seq = match self.index.index().load_metas()?.payload {
                Some(p) => payload_seq(&p, "the span index")?,
                None => return Err(refuse("the span index has no commit to publish a pack at".into())),
            };
            self.packs = new_set.named();
            self.next_pack = id + 1;
            let committing = testing::Committing::new();
            let payload = self.span_payload(seq);
            let mut prepared = self.index.prepare_commit()?;
            prepared.set_payload(&payload);
            self.last_opstamp = prepared.commit()?;
            drop(committing);
            self.reader.reload()?;
            Ok(())
        })()
        .map_err(after)?;
        // 7. The cache of the writer still has tables with pieces whose owners have left: the next span of such a
        // trace would point to nothing (6.2, step 5). Then the new snapshot: the searcher and its packs in one step.
        self.cache.forget_nums(&nums);
        self.pack_set = new_set;
        self.show();
        out.pack = Some(id);
        out.file = name;
        (out.rows, out.bytes, out.new_text) = (made.rows, made.bytes, made.new_text);
        Ok(out)
    }
}
