#!/usr/bin/env python3
"""ANU-72 build step 3, change 3a-1 (references into the write log, the mark wal/DAMAGED, the spool). Plants one bug
at a time, runs the tests, puts the files back. A bug is one or more edits: each replaces `code` with `planted` in
`file`. The unchanged code must pass first, and again at the end.
Bugs 1 to 13 are the twelve of docs/DESIGN-PIECES.md section 13, change 3a-1 (the twelfth is two bugs: masked again,
priced again). 14, 15 and 28 put back the code of `main` for three bugs that this change found in the code of `main`
(an append that fails; a span with `attributes: null`; a failed store that commits on its timer). 16 to 27 are
more bugs of the same code. 29 to 38 are the bugs of the review of change 3a-1: its four findings, each as the code
before its fix, and more bugs of the code that the fixes added. 39 to 50 are of the second review: the readers of
JSON of the server and of the packages, the depth rule, the retry of a read-back. A bug can name its runs (the
bugs in the code of the server run the tests of the server). 51 to 61 are of the third review: the depth rule for a
value that Rust code builds (the count after a step that calls itself, the count on the JSON, a query that is not
asked; 60 is gone with its code, the 200-level reader of the write log). 62 to 68 are of the fourth review: the
limit of a filter (32), the depth rule before every other return, the bound of 100 levels for a log record, the
thread that reads the log (a debug run), the stored events that cannot be read. 69 and 70 are of the fifth review:
a delete and a drop whose record is in the log and in no commit (the open must do them, not pass them by). A test of `depth` that overflows its
stack stops the test process: that run is then "stopped", not FAILED.
Usage: plant-3a1.py <repo> <out.json>   (ONLY=3,14 for some of the bugs)
Nothing else may build in the checkout while it runs. About 2.5 minutes for each bug."""
import json, os, re, subprocess, sys

repo, out = sys.argv[1], sys.argv[2]
env = dict(os.environ, SDKROOT="/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk")
for name in ["MAGPIE_TESTING_CUT_TEXTS", "MAGPIE_TESTING_SCAN_SEARCH"]:
    env.pop(name, None)
RUNS = [
    ("unit", ["cargo", "test", "--release", "-p", "magpiedb", "--lib", "--", "wal::", "json::", "span::tests::the_events"]),
    ("references", ["cargo", "test", "--release", "-p", "magpiedb", "--test", "references"]),
    ("model_small", ["cargo", "test", "--release", "-p", "magpiedb", "--test", "model", "model_small"]),
    ("model_json", ["cargo", "test", "--release", "-p", "magpiedb", "--test", "model", "model_json"]),
    ("server", ["cargo", "test", "--release", "-p", "magpie-server", "--lib", "--test", "server", "--test", "import"]),
    ("depth", ["cargo", "test", "--release", "-p", "magpiedb", "--test", "depth"]),
    ("http", ["cargo", "test", "--release", "-p", "magpie-server", "--test", "server", "--test", "examples"]),
    ("depth_debug", ["cargo", "test", "-p", "magpiedb", "--test", "depth"]),  # a debug build: it needs the most stack
]
CORE = ["unit", "references", "model_small", "model_json"]  # the runs of a bug that names none
DEPTH = ["unit", "references", "depth"]
EXPORT_RS = "crates/core/src/export.rs"
LIB, DELETE = "crates/core/src/lib.rs", "crates/core/src/store/delete.rs"
API, GENAI, IMPORT, LANGSMITH = "crates/server/src/api.rs", "crates/server/src/genai.rs", "crates/server/src/import.rs", "crates/server/src/import/langsmith.rs"
QUERY, JSON = "crates/core/src/query.rs", "crates/core/src/json.rs"
EARLY_EMPTY = "        crate::wal::empty_spool(&path)?;\n"
PROBE_ON = "    if same {\n        return Ok(());\n    }"
PROBE_OFF = "    if same || !same {\n        return Ok(());\n    }"
ATTRS = '    #[serde(default, deserialize_with = "crate::json::optional")]\n    pub attributes: Option<serde_json::Value>,'
EVENTS = '    #[serde(default, deserialize_with = "crate::json::optional")]\n    pub events: Option<serde_json::Value>,'
WAL, STORE, SPAN = "crates/core/src/wal.rs", "crates/core/src/store.rs", "crates/core/src/span.rs"
READ = "        let (got, again) = back.read(at);"
PARSED = '        let span = serde_json::from_slice::<Span>(&bytes).map_err(|e| refuse(format!("a pending span read back from {}, {range}, has a good checksum and cannot be read: {e}", path.display())))?;'
BROKEN = "        if let Some(why) = &self.broken {"
LOOK = """        if let Some(m) = self.shared.failed.lock().unwrap().clone() {
            return Err(refuse(format!("the store's writer failed earlier: {m}")));
        }
        wal.append(record).inspect_err(|e| {
            self.shared.failed.lock().unwrap().get_or_insert_with(|| e.to_string());
        })"""
WRITER_MARK = """        // and before anything reads or changes the log. (`Wal::open` looks again.)
        crate::wal::refuse_damaged(&path)?;
"""
WAL_OPEN = "            let (wal, replay) = Wal::open(&path, span_seq, opts.durability == Durability::Disk, refs, refs && opts.durability == Durability::None)?;\n"

BUGS = [
    # the twelve of the design
    ("a reference points to the record, not to the span", [
        (STORE, "                        let r = place.in_file(at.file, at.at);",
         "                        let r = Ref { file: at.file, at: at.at, len: place.len, crc: place.crc };")]),
    ("the checksum of a span read back is not checked", [
        (WAL, "        if crc32fast::hash(&bytes) != r.crc {", "        if crc32fast::hash(&bytes) != r.crc && r.len == u32::MAX {")]),
    ("the read uses the handle that appends (a seek on it: the next record goes to the place where the read ended)", [
        (WAL, "    OpenOptions::new().create(true).write(true).truncate(true).open(path)", "    OpenOptions::new().create(true).read(true).write(true).truncate(true).open(path)"),
        (WAL, "    /// The reader of the references that this log gives.\n",
         "    pub fn seek_read(&mut self, r: &Ref) -> Option<Vec<u8>> {\n"
         "        use std::io::Seek;\n"
         "        if r.file != self.current_num {\n            return None;\n        }\n"
         "        let mut bytes = vec![0u8; r.len as usize];\n"
         "        (&*self.file).seek(std::io::SeekFrom::Start(r.at)).ok()?;\n"
         "        (&*self.file).read_exact(&mut bytes).ok()?;\n"
         "        Some(bytes)\n    }\n\n"
         "    /// The reader of the references that this log gives.\n"),
        (STORE, READ, "        let (got, again) = match self.wal.lock().unwrap().seek_read(at) {\n            Some(bytes) => (Ok(bytes), false),\n            None => back.read(at),\n        };")]),
    ("a reference into a file that `committed` already deleted: the file of a queued tail goes with the commit before it", [
        (WAL, "            self.sealed.push((old, self.next_seq - 1));", "            self.sealed.push((old, committed_seq));")]),
    ("the mark is written and not flushed (the file)", [
        (WAL, "        flushed(&mark, 0)?;\n", "")]),
    ("`open` looks for the mark after `Wal::open` (which then does not look itself)", [
        (STORE, WRITER_MARK, "        // and before anything reads or changes the log. (`Wal::open` looks again.)\n"),
        (STORE, WAL_OPEN, WAL_OPEN + "            crate::wal::refuse_damaged(&path)?;\n"),
        (WAL, "        refuse_damaged(store_dir)?;\n        let dir = store_dir.join(\"wal\");", "        let dir = store_dir.join(\"wal\");")]),
    ("a read-only open ignores the mark", [
        (STORE, "            // The mark of a damaged write log (wal.rs): a read-only open reads it and refuses. It changes nothing.\n            crate::wal::refuse_damaged(&path)?;\n", "")]),
    ("a failed read call writes the mark", [
        (WAL, "            (Err(Bad::Call(e)), Bad::Call(_)) => Err(Bad::Call(e)),",
         "            (Err(Bad::Call(e)), Bad::Call(_)) => Err(Bad::Bytes(e.to_string())),")]),
    ("with `Durability::None` no spool is written", [
        (STORE, "        if f.durability == Durability::None && !(self.refs && matches!(op, OpRef::Spans { .. })) {", "        if f.durability == Durability::None {")]),
    ("the spool is replayed at `open`", [
        (WAL, "        files.sort();\n        // The records are read on a thread",
         "        files.extend(fs::read_dir(store_dir.join(SPOOL_DIR)).into_iter().flatten().filter_map(|e| e.ok().map(|e| e.path())));\n        files.sort();\n        // The records are read on a thread"),
        (STORE, EARLY_EMPTY, "")]),
    ("a second writer that is refused empties the spool (the spool is emptied before the writer lock)", [
        (STORE, "        let mut lock = WriterLock::acquire(&path)?;", "        let _ = crate::wal::empty_spool(&path);\n        let mut lock = WriterLock::acquire(&path)?;")]),
    ("a span read back is masked again", [
        (STORE, PARSED, PARSED + "\n        let mut span = span;\n        if let Some(m) = self.opts.mask.as_ref().and_then(|p| Mask::new(p).ok()) {\n            let mut tally = m.tally();\n            m.span(&mut span, &mut tally);\n        }")]),
    ("the cost of a span read back is settled again", [
        (STORE, PARSED, PARSED + "\n        let mut span = span;\n        span.settle_cost(self.opts.prices.as_ref());")]),
    # the two bugs of `main` that this change found: the code before
    ("the code of `main`: an append that fails does not fail the store, and the next record goes into the file after the cut one", [
        (STORE, LOOK, "        wal.append(record)"),
        (WAL, BROKEN, "        if let (Some(why), true) = (&self.broken, false) {")]),
    ("the code of `main`: `attributes: null` and `events: null` stay Some(null) for the writer, and the log record holds None", [
        (SPAN, "            if v.as_ref().is_some_and(serde_json::Value::is_null) {", "            if v.as_ref().is_some_and(serde_json::Value::is_null) && false {")]),
    # more
    ("no second look at the failed state under the lock of the log (the failed state is set, but a caller that waited does not see it)", [
        (STORE, LOOK, "        wal.append(record).inspect_err(|e| {\n            self.shared.failed.lock().unwrap().get_or_insert_with(|| e.to_string());\n        })"),
        (WAL, BROKEN, "        if let (Some(why), true) = (&self.broken, false) {")]),
    ("the mark is written and its folder is not flushed", [
        (WAL, "        flushed(&File::open(&self.dir)?, 1)?; // the name of the mark\n", "")]),
    ("a read-only open empties the spool", [
        (STORE, "            // The mark of a damaged write log (wal.rs): a read-only open reads it and refuses. It changes nothing.\n",
         "            let _ = crate::wal::empty_spool(&path);\n            // The mark of a damaged write log (wal.rs): a read-only open reads it and refuses. It changes nothing.\n")]),
    ("a writer `open` does not empty the spool", [
        (WAL, "        empty_spool(store_dir)?;\n        // Start a new file for new records.", "        // Start a new file for new records."),
        (STORE, EARLY_EMPTY, "")]),
    ("a commit deletes log files while the mark is there", [
        (WAL, "        if self.damaged {\n            return Ok(()); // the mark is there: every file of the log stays as it is\n        }\n", "")]),
    ("damaged bytes in the spool leave the mark", [
        (STORE, "            Err(Bad::Bytes(why)) if spool => {", "            Err(Bad::Bytes(why)) if spool && self.opts.durability != Durability::None => {")]),
    ("a reference does not count the place of its record in the file (right for the first record of a file only)", [
        (WAL, "        Ref { file, at: record_at + self.at, len: self.len, crc: self.crc }", "        Ref { file, at: self.at + record_at * 0, len: self.len, crc: self.crc }")]),
    ("the place of the next record is not set back to 0 in a new file", [
        (WAL, "            (self.current_num, self.current_len) = (self.next_seq, 0);", "            self.current_num = self.next_seq;")]),
    ("the spans of a batch get the references of the batch in the other order", [
        (STORE, "                let mut places = places.into_iter();", "                let mut places = places.into_iter().rev();")]),
    ("in a replay the place of a span does not count the header of its record", [
        (WAL, "            places.push(Place { at: (HEADER + at) as u64, len: u32::try_from(end - at).ok()?, crc: crc32fast::hash(&body[at..end]) });",
         "            places.push(Place { at: at as u64, len: u32::try_from(end - at).ok()?, crc: crc32fast::hash(&body[at..end]) });")]),
    ("a replayed record gets the place of the record after it", [
        (WAL, "                replay.push(Replayed { seq, op, file: num.unwrap_or(0), at: record_at, spans });", "                replay.push(Replayed { seq, op, file: num.unwrap_or(0), at, spans });")]),
    ("the reference of a span stays on its fact after the commit (it goes into the cache)", [
        (STORE, "                x.at = None; // the reference goes at the commit: the index holds the span from here on\n", "")]),
    ("a failed store commits on the commit timer (the code of `main`)", [
        (STORE, "                None if deadline.is_some_and(|d| Instant::now() >= d) && shared.failed.lock().unwrap().is_none() => {", "                None if deadline.is_some_and(|d| Instant::now() >= d) => {")]),
    # the review of change 3a-1
    ("finding 1, the code of `main`: the attributes of a span are read with the reader of `serde_json::Value` (the check of the build at `open` is on: it refuses every store)", [
        (SPAN, ATTRS, "    #[serde(default)]\n    pub attributes: Option<serde_json::Value>,")]),
    ("finding 1, the code of `main`: the attributes of a span are read with the reader of `serde_json::Value`, and no open checks the build", [
        (SPAN, ATTRS, "    #[serde(default)]\n    pub attributes: Option<serde_json::Value>,"),
        (JSON, PROBE_ON, PROBE_OFF)]),
    ("finding 1, the code of `main`: the events of a span are read with the reader of `serde_json::Value`, and no open checks the build", [
        (SPAN, EVENTS, "    #[serde(default)]\n    pub events: Option<serde_json::Value>,"),
        (JSON, PROBE_ON, PROBE_OFF)]),
    ("finding 1, the code of `main`: the stored events of a span are read with the reader of `serde_json::Value` at every read", [
        (SPAN, "            Some(text) => Some(crate::json::from_str(text).map_err(|e| {", "            Some(text) => Some(serde_json::from_str(text).map_err(|e| {")]),
    ("finding 1: the values of a filter on attributes, in its list form, are read with the reader of `serde_json::Value`", [
        (QUERY, "                        let value = p.pop().expect(\"two values\");", "                        let value = serde_json::from_value::<serde_json::Value>(p.pop().expect(\"two values\")).expect(\"a value\");")]),
    ("finding 1: a replay with references reads only the first span of a record", [
        (WAL, "                b',' => at = end + 1,", "                b',' => break,")]),
    ("finding 1: in a replay the checksum of a span is of its bytes and of all the bytes after it in the record", [
        (WAL, "crc: crc32fast::hash(&body[at..end]) });", "crc: crc32fast::hash(&body[at..]) });")]),
    ("finding 2, the code before: a read call that fails in one try hides the wrong bytes of the other try (no mark)", [
        (WAL, "            (Err(Bad::Bytes(what)), _) | (Err(Bad::Call(_)), Bad::Bytes(what)) => Err(Bad::Bytes(what)),\n            (Err(Bad::Call(e)), Bad::Call(_)) => Err(Bad::Call(e)),",
         "            (Err(Bad::Bytes(what)), Bad::Bytes(_)) => Err(Bad::Bytes(what)),\n            (Err(Bad::Call(e)), _) | (Err(Bad::Bytes(_)), Bad::Call(e)) => Err(Bad::Call(e)),")]),
    ("finding 3, the code before: a writer open goes on when it cannot empty the spool", [
        (STORE, EARLY_EMPTY, "        let _ = crate::wal::empty_spool(&path);\n"),
        (WAL, "        empty_spool(store_dir)?;\n        // Start a new file for new records.", "        let _ = empty_spool(store_dir);\n        // Start a new file for new records.")]),
    ("finding 3: a commit drops the error of a log file that it cannot delete", [
        (WAL, "        failed.map_or(Ok(()), |why| Err(refuse(why)))", "        failed.map_or(Ok(()), |_| Ok(()))")]),
    # the second review of change 3a-1
    ("second review 1, the code before: the JSON text columns of a LangSmith run are read with the reader of `serde_json::Value`", [
        (LANGSMITH, "magpiedb::internals::plain_json(s).unwrap_or_else(|_| Value::String(s.clone()))", "serde_json::from_str(s).unwrap_or_else(|_| Value::String(s.clone()))")], ["server"]),
    ("the code of `main`: a line of a LangSmith import is read with the reader of `serde_json::Value`", [
        (IMPORT, 'let run: Value = magpiedb::internals::plain_json(line).map_err(|e| format!("not JSON: {e}"))?;', 'let run: Value = serde_json::from_str(line).map_err(|e| format!("not JSON: {e}"))?;')], ["server"]),
    ("the code of `main`: a JSON string of an OTLP attribute is read with the reader of `serde_json::Value`", [
        (GENAI, "    magpiedb::internals::plain_json(s).ok().filter(|v| v.is_object() || v.is_array())", "    serde_json::from_str::<Value>(s).ok().filter(|v| v.is_object() || v.is_array())")], ["server"]),
    ("second review 3, the code before: the body of /v1/scores is read into `serde_json::Value`", [
        (API, '    #[serde(deserialize_with = "score_objects")]\n', "    #[allow(dead_code)]\n"),
        (API, "fn score_objects<'de, D: serde::Deserializer<'de>>", "#[allow(dead_code)]\nfn score_objects<'de, D: serde::Deserializer<'de>>")], ["server"]),
    ("second review 2, the code of the Node package before: the spans of a `write` are read into `serde_json::Value` first", [
        (LIB, "        let err = match serde_json::from_str::<Vec<T>>(arg) {\n            Ok(items) => return Ok(items),\n            Err(e) => e.to_string(),\n        };",
         "        let through = serde_json::from_str::<Vec<serde_json::Value>>(arg).map_err(|e| e.to_string()).and_then(|v| v.into_iter().map(|v| serde_json::from_value::<T>(v).map_err(|e| e.to_string())).collect::<Result<Vec<T>, String>>());\n        let err = match through {\n            Ok(items) => return Ok(items),\n            Err(e) => e,\n        };")], ["unit"]),
    ("second review 5: the depth rule lets 65 levels in", [
        (SPAN, "crate::json::deeper_than(v, crate::json::MAX_JSON_DEPTH))", "crate::json::deeper_than(v, crate::json::MAX_JSON_DEPTH + 1))")], DEPTH),
    ("second review 5: the depth rule is asked when a record of the write log is applied again (a record of an older build stops the open)", [
        (SPAN, "        s.rules()?; // not `validate`: this is also the way of a record that is applied again (`check_depth`)", "        s.validate()?;")], DEPTH),
    ("second review 5, the code of `main`: `Store::add` does not ask the depth rule", [
        (STORE, "        if let Err(e) = spans.iter().try_for_each(Span::check_depth) {", "        if let (Err(e), true) = (spans.iter().try_for_each(Span::check_depth), false) {")], DEPTH),
    ("second review 5: the depth rule does not look at `events`", [
        (SPAN, '        for (name, value) in [("attributes", &self.attributes), ("events", &self.events)] {', '        for (name, value) in [("attributes", &self.attributes)] {')], DEPTH),
    ("second review 5, the code of `main`: a delete by a filter of any depth goes into the log", [
        (DELETE, '            tf.check_depth("delete: ")?;', "            let _ = tf;")], DEPTH),
    ("second review 5: the depth of a value does not count what is inside an object", [
        (JSON, "            Value::Object(object) if level <= max => todo.extend(object.values().filter(inside).map(|c| (c, level + 1))),", "            Value::Object(object) if level <= max => drop(object),")], ["unit"]),
    ("second review 7: wrong bytes in the first try leave the mark though the second try read the span", [
        (WAL, "            (Ok(bytes), _) => Ok(bytes),\n            (Err(Bad::Bytes(what)), _)", "            (Ok(bytes), Bad::Call(_)) => Ok(bytes),\n            (Ok(_), Bad::Bytes(what)) => Err(Bad::Bytes(what)),\n            (Err(Bad::Bytes(what)), _)")]),
    # the third review of change 3a-1
    ("third review, the code before: the depth of a delete is counted after the delete was made into JSON (a step that calls itself for each level)", [
        (DELETE, '            tf.check_depth("delete: ")?;', '            let _ = serde_json::to_value(what);\n            tf.check_depth("delete: ")?;')], DEPTH),
    ("third review, the code before: the levels of a delete are counted on its JSON, where an `and` is two levels and the envelope three more", [
        (DELETE, '            tf.check_depth("delete: ")?;', '            let json = serde_json::to_value(what).map_err(|e| Error::InvalidQuery(format!("delete: {e}")))?;\n            if crate::json::deeper_than(&json, crate::json::MAX_FILTER_DEPTH) {\n                return Err(Error::InvalidQuery("delete: the filter is nested deeper than 32 levels".into()));\n            }\n            let _ = tf;')], DEPTH),
    ("third review, the code of `main`: the filter of a query is not asked (`count`)", [
        (QUERY, "    pub fn count(&self, filter: &Filter) -> Result<u64> {\n        filter.check_depth()?;\n", "    pub fn count(&self, filter: &Filter) -> Result<u64> {\n")], DEPTH),
    ("third review: `search` copies the filter (a step that calls itself) before the depth is asked", [
        (QUERY, "        filter.check_depth()?; // before the clone, which calls itself for each level\n", "")], DEPTH),
    ("third review: the span conditions of a trace query itself (`root`, `any_span`) are not counted", [
        (QUERY, "check_levels([(Levels::Trace(&tq.filter), 0)].into_iter().chain(tq.root.iter().chain(&tq.any_span).map(|c| (Levels::Span(c), 1))), \"\")?;", "check_levels([(Levels::Trace(&tq.filter), 0)], \"\")?;")], DEPTH),
    ("third review: a span condition of a trace filter is no level", [
        (QUERY, "                todo.extend(t.root.iter().chain(&t.any_span).map(|c| (Levels::Span(c), level + 1)));", "                todo.extend(t.root.iter().chain(&t.any_span).map(|c| (Levels::Span(c), level)));")], DEPTH),
    ("third review: a value of an attribute condition is not counted", [
        (QUERY, "                f.attributes.iter().any(|(_, v)| crate::json::deeper_than(v, max - level))", "                f.attributes.iter().any(|(_, v)| crate::json::deeper_than(v, max - level) && false)")], DEPTH),
    ("third review: the count of the levels of a filter starts at 1 (64 levels are refused)", [
        (QUERY, "            _ if level > max => true,", "            _ if level >= max => true,")], DEPTH),
    ("third review, the code before: a span that the store refuses for its depth is dropped as it is (its drop calls itself for each level)", [
        (STORE, "                [s.attributes.take(), s.events.take()].into_iter().flatten().for_each(crate::json::drop_flat);", "                let _ = &s;")], DEPTH),
    ("(no bug: bug 60 was in the 200-level reader of the write log, which was taken out after the fourth review)", [], []),
    ("third review, the code before: the filter of a query is not counted (`count`, `find_traces`): the server answers a filter of 65 levels", [
        (QUERY, "    pub fn count(&self, filter: &Filter) -> Result<u64> {\n        filter.check_depth()?;\n", "    pub fn count(&self, filter: &Filter) -> Result<u64> {\n"),
        (QUERY, "        check_levels([(Levels::Trace(&tq.filter), 0)].into_iter().chain(tq.root.iter().chain(&tq.any_span).map(|c| (Levels::Span(c), 1))), \"\")?;\n", "")], ["http"]),
    ("fourth review, the code before: the limit of a filter is 64 levels (a delete by 64 `and` is a log record of 133 levels)", [
        (JSON, "pub const MAX_FILTER_DEPTH: usize = 32;", "pub const MAX_FILTER_DEPTH: usize = 64;")], DEPTH),
    ("fourth review, the code before and of `main`: `write` and `upsert` answer `ReadOnly` before they ask the depth (the drop of the span they took over then calls itself)", [
        (STORE, "        let mut spans: Vec<Span> = spans.into_iter().collect();\n        // The depth rule, for every way a span comes in, before the log record", "        if self.front.is_none() {\n            return Err(Error::ReadOnly);\n        }\n        let mut spans: Vec<Span> = spans.into_iter().collect();\n        // The depth rule, for every way a span comes in, before the log record")], DEPTH),
    ("fourth review: the deepest record is over the bound: a span may have 97 levels (a record of 101)", [
        (JSON, "pub const MAX_JSON_DEPTH: usize = 64;", "pub const MAX_JSON_DEPTH: usize = 97;")], DEPTH),
    ("fourth review: the deepest record is over the bound: a filter may have 48 levels (a delete of 101)", [
        (JSON, "pub const MAX_FILTER_DEPTH: usize = 32;", "pub const MAX_FILTER_DEPTH: usize = 48;")], DEPTH),
    ("fourth review, the code of `main`: the records of the log are read on the thread that calls `open` (a debug build: 128 levels of `not` are more than a stack of 1 MiB)", [
        (WAL, "        let (replay, last_seq) = on_stack(REPLAY_STACK, || read_files(&dir, &files, committed_seq, refs))??;", "        let (replay, last_seq) = read_files(&dir, &files, committed_seq, refs)?;")], ["depth_debug"]),
    ("fourth review, the code before and of `main`: a stored text of events that cannot be read gives a span with no events", [
        (SPAN, "        let events = match d.get_first(self.events).and_then(|v| v.as_str()) {", "        let events = match d.get_first(self.events).and_then(|v| v.as_str()).filter(|t| crate::json::from_str(t).is_ok()) {")], ["unit"]),
    ("fourth review: a delete answers `ReadOnly` before it asks the depth of its filter", [
        (DELETE, '        if let DeleteTraces::Filter(tf) = what {\n            tf.check_depth("delete: ")?;\n        }\n        let f = self.front.as_ref().ok_or(Error::ReadOnly)?;', '        let f = self.front.as_ref().ok_or(Error::ReadOnly)?;\n        if let DeleteTraces::Filter(tf) = what {\n            tf.check_depth("delete: ")?;\n        }')], DEPTH),
    ("fifth review: the open passes by the record of a delete that no commit knows (a crash before the first commit of the delete)", [
        (STORE, "                        w.delete_traces(&what, seq)?;\n                        continue;", "                        let _ = &what;\n                        continue;")], ["depth"]),
    ("fifth review: the open passes by the record of a drop by time that no commit knows", [
        (STORE, "                        w.drop_old(cutoff, seq)?;\n                        continue;", "                        let _ = cutoff;\n                        continue;")], ["depth"]),
]


def run(names=None):
    """-> ({run name: [failed tests] or None when the run passed}, compile error)."""
    res = {}
    for name, cmd in RUNS:
        if name not in (names or CORE):
            continue
        try:
            r = subprocess.run(cmd, cwd=repo, env=env, capture_output=True, text=True, timeout=900)
        except subprocess.TimeoutExpired:
            subprocess.run(["pkill", "-f", "target/release/deps/(references|model|magpiedb)-"])
            res[name] = ["(the run did not end in 15 minutes: a test hangs)"]
            continue
        text = r.stdout + r.stderr
        if "error: could not compile" in text or "error[E" in text:
            return None, text[-3000:]
        failed = sorted(set(re.findall(r"^test (\S+) \.\.\. FAILED", text, re.M)))
        if r.returncode != 0 and not failed and "overflowed its stack" in text:
            running = re.findall(r"thread '([^']+)' \(\d+\) has overflowed its stack", text)
            failed = [f"(the test process stopped: a stack overflow, thread {running[0] if running else '?'})"]
        assert (r.returncode == 0) == (not failed), f"{name}: exit {r.returncode} with failed tests {failed}:\n{text[-2000:]}"
        res[name] = failed or None
    return res, ""


only = [int(x) for x in os.environ.get("ONLY", "").split(",") if x]
ALL = sorted({name for n, bug in enumerate(BUGS, 1) if not only or n in only for name in (bug[2] if len(bug) > 2 else CORE)}, key=[r[0] for r in RUNS].index)
base, err = run(ALL)
assert base is not None and not any(base.values()), f"the unchanged code does not pass: {base} {err}"
rows = []
for n, entry in enumerate(BUGS, 1):
    if only and n not in only:
        continue
    bug, edits, names = entry[0], entry[1], (entry[2] if len(entry) > 2 else CORE)
    if not edits:
        continue
    before = {file: open(os.path.join(repo, file)).read() for file, _, _ in edits}
    after = dict(before)
    for file, code, planted in edits:
        assert after[file].count(code) == 1, f"bug {n}: the code is in {file} {after[file].count(code)} times:\n{code}"
        after[file] = after[file].replace(code, planted)
    try:
        for file, src in after.items():
            open(os.path.join(repo, file), "w").write(src)
        res, err = run(names)
    finally:
        for file, src in before.items():
            open(os.path.join(repo, file), "w").write(src)
    assert res is not None, f"bug {n} does not compile:\n{err}"
    caught_by = {name: failed for name, failed in res.items() if failed}
    rows.append({"step": "3a-1", "n": n, "bug": bug, "edits": [{"file": f, "code": c, "planted": p} for f, c, p in edits], "caught": bool(caught_by), "caught_by": caught_by,
                 "runs_that_passed": [name for name, failed in res.items() if not failed]})
    print(n, bug, "caught by " + ", ".join(caught_by) if caught_by else "NOT CAUGHT", flush=True)
    json.dump(rows, open(out, "w"), indent=1)
again, _ = run(ALL)
assert again is not None and not any(again.values()), "the code put back does not pass"
print("put back: pass")
