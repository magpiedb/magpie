"""ANU-131, a throwaway probe: puts own timestamps into a COPY of Tantivy 0.27.0 (from the cargo registry), the engine
and the bench of one checkout of the branch t3/anu131-try. usage: python3 probe.py <checkout>; then build magpie-bench
there. PROBE_OUT=<file> of `magpie-bench ingest` gets the stages (written after the clock of the load has stopped)."""
import glob, os, pathlib, shutil, sys
root = pathlib.Path(sys.argv[1])
home = os.environ.get('CARGO_HOME', os.path.expanduser('~/.cargo'))
[src] = glob.glob(home + '/registry/src/*/tantivy-0.27.0')
shutil.copytree(src, root / 'vendor/tantivy-0.27.0', ignore=shutil.ignore_patterns('.cargo-ok', '.cargo_vcs_info.json'))
shutil.copy(pathlib.Path(__file__).with_name('probe.rs'), root / 'vendor/tantivy-0.27.0/src/probe.rs')
V = root / 'vendor/tantivy-0.27.0/src'
def sub(path, pairs):
    s = path.read_text()
    for old, new in pairs:
        assert s.count(old) == 1, (str(path), s.count(old), old[:90])
        s = s.replace(old, new)
    path.write_text(s)

sub(V / 'lib.rs', [("pub mod query;\n", "pub mod probe;\npub mod query;\n")])

sub(V / 'indexer/index_writer.rs', [
 # worker thread: role, first wait
 (""".spawn(move || {
                loop {
                    let mut document_iterator""", """.spawn(move || {
                crate::probe::thread(if mem_budget > (100 << 20) || big { "idxS" } else { "idxT" });
                loop {
                    let wait_first = crate::probe::now();
                    let mut document_iterator"""),
 ("""                    if let Some(batch) = document_iterator.peek() {
                        assert!(!batch.is_empty());
                        delete_cursor.skip_to(batch[0].opstamp);
""", """                    let some = document_iterator.peek().is_some();
                    crate::probe::put_wait("ix.wait_first", wait_first, some as u64);
                    if let Some(batch) = document_iterator.peek() {
                        assert!(!batch.is_empty());
                        delete_cursor.skip_to(batch[0].opstamp);
"""),
 ("        let mem_budget = self.options.memory_budget_per_thread;\n", "        let mem_budget = self.options.memory_budget_per_thread;\n        let big = self.options.num_merge_threads > 2; // the span index (its merge threads: 4 on 16 CPUs)\n"),
 ("""    for document_group in grouped_document_iterator {
        for doc in document_group {
            segment_writer.add_document(doc)?;
        }
""", """    let seg_t0 = crate::probe::now();
    let mut full = 0u64;
    loop {
        let w0 = crate::probe::now();
        let Some(document_group) = grouped_document_iterator.next() else {
            crate::probe::put_wait("ix.wait", w0, 1);
            break;
        };
        crate::probe::put_wait("ix.wait", w0, 0);
        for doc in document_group {
            segment_writer.add_document(doc)?;
        }
"""),
 ("""                segment_writer.max_doc()
            );
            break;
""", """                segment_writer.max_doc()
            );
            full = 1;
            break;
"""),
 ("    let doc_opstamps: Vec<Opstamp> = segment_writer.finalize()?;\n", """    crate::probe::put("ix.docs", seg_t0, max_doc as u64, segment_writer.mem_usage() as u64);
    let [p, f, s] = segment_writer.probe;
    let at = crate::probe::now();
    crate::probe::put_at("acc.postings", at, at, p, max_doc as u64);
    crate::probe::put_at("acc.fast", at, at, f, max_doc as u64);
    crate::probe::put_at("acc.store", at, at, s, max_doc as u64);
    crate::probe::put_at("ix.full", at, at, full, max_doc as u64);
    let fin_t0 = crate::probe::now();
    let doc_opstamps: Vec<Opstamp> = segment_writer.finalize()?;
    crate::probe::put("ix.finalize", fin_t0, max_doc as u64, 0);
    let del_t0 = crate::probe::now();
"""),
 ("    segment_updater.schedule_add_segment(segment_entry).wait()?;\n    Ok(())", """    crate::probe::put("ix.deletes", del_t0, max_doc as u64, 0);
    let add_t0 = crate::probe::now();
    segment_updater.schedule_add_segment(segment_entry).wait()?;
    crate::probe::put("ix.add_segment", add_t0, max_doc as u64, 0);
    Ok(())"""),
 ("""            let indexing_worker_result = worker_handle
                .join()""", """            let join_t0 = crate::probe::now();
            let joined = worker_handle.join();
            crate::probe::put("w.join", join_t0, self.options.num_merge_threads as u64, 0);
            let indexing_worker_result = joined"""),
 ("        if self.index_writer_status.is_alive() && self.operation_sender.send(add_ops).is_ok() {\n            Ok(())", """        let send_t0 = crate::probe::now();
        if self.index_writer_status.is_alive() && self.operation_sender.send(add_ops).is_ok() {
            crate::probe::put_wait("w.send_wait", send_t0, self.options.num_merge_threads as u64);
            Ok(())"""),
])

sub(V / 'indexer/segment_writer.rs', [
 ("            schema,\n        })\n    }\n\n    /// Resolves", "            schema,\n            probe: [0; 3],\n        })\n    }\n\n    /// Resolves"),
 ("""        self.inverted_index.index_document(doc_id, &document)?;
        self.fast_fields.index_document(&document)?;
        self.store_writer.store(&document, &self.schema)?;
""", """        let t0 = crate::probe::now();
        self.inverted_index.index_document(doc_id, &document)?;
        let t1 = crate::probe::now();
        self.fast_fields.index_document(&document)?;
        let t2 = crate::probe::now();
        self.store_writer.store(&document, &self.schema)?;
        let t3 = crate::probe::now();
        self.probe[0] += t1 - t0;
        self.probe[1] += t2 - t1;
        self.probe[2] += t3 - t2;
"""),
 ("""        Box::new(self.inverted_index).serialize(segment, mapping)?;
        Box::new(self.fast_fields).serialize(segment, mapping)?;
        Box::new(self.store_writer).serialize(segment, mapping)?;
""", """        let t0 = crate::probe::now();
        Box::new(self.inverted_index).serialize(segment, mapping)?;
        crate::probe::put("fin.inverted", t0, 0, 0);
        let t0 = crate::probe::now();
        Box::new(self.fast_fields).serialize(segment, mapping)?;
        crate::probe::put("fin.fast", t0, 0, 0);
        let t0 = crate::probe::now();
        Box::new(self.store_writer).serialize(segment, mapping)?;
        crate::probe::put("fin.store", t0, 0, 0);
"""),
])
s = (V / 'indexer/segment_writer.rs').read_text()
i = s.index('pub struct SegmentWriter'); j = s.index('\n}\n', i)
s = s[:j] + '\n    pub(crate) probe: [u64; 3],' + s[j:]
(V / 'indexer/segment_writer.rs').write_text(s)

sub(V / 'postings/postings_writer.rs', [
 ("""    let mut term_offsets: Vec<(Field, OrderedPathId, &[u8], Addr)> =
        Vec::with_capacity(ctx.term_index.len());
""", """    let sort_t0 = crate::probe::now();
    let mut term_offsets: Vec<(Field, OrderedPathId, &[u8], Addr)> =
        Vec::with_capacity(ctx.term_index.len());
"""),
 ("    let field_offsets = make_field_partition(&term_offsets);\n    for (field, byte_offsets) in field_offsets {\n", """    let field_offsets = make_field_partition(&term_offsets);
    crate::probe::put("fin.sort_terms", sort_t0, term_offsets.len() as u64, 0);
    for (field, byte_offsets) in field_offsets {
        let field_t0 = crate::probe::now();
        let field_terms = byte_offsets.len() as u64;
"""),
 ("        field_serializer.close()?;\n    }\n    Ok(())\n}\n\n#[derive(Default)]", "        field_serializer.close()?;\n        crate::probe::put(\"fin.field\", field_t0, field.field_id() as u64, field_terms);\n    }\n    Ok(())\n}\n\n#[derive(Default)]") if False else ("        postings_writer.serialize(\n            &term_offsets[byte_offsets],", "        crate::probe::put_at(\"fin.field_start\", field_t0, field_t0, field.field_id() as u64, field_terms);\n        postings_writer.serialize(\n            &term_offsets[byte_offsets],"),
])

sub(V / 'index/inverted_index_plugin.rs', [
 ("        if field_entry.is_indexed() {\n            write_postings_for_field(", "        if field_entry.is_indexed() {\n            let field_t0 = crate::probe::now();\n            write_postings_for_field("),
 ("                fieldnorm_reader,\n                doc_id_mapping,\n            )?;\n", "                fieldnorm_reader,\n                doc_id_mapping,\n            )?;\n            crate::probe::put(\"mg.field\", field_t0, field.field_id() as u64, 0);\n"),
])

sub(V / 'indexer/merger.rs', [
 ("            debug!(\"merge-plugin: {:?}\", plugin.extensions());\n", "            debug!(\"merge-plugin: {:?}\", plugin.extensions());\n            let plug_t0 = crate::probe::now();\n            let plug = match plugin.extensions().first().copied() {\n                Some(\"store\") => \"mg.store\",\n                Some(\"fast\") => \"mg.fast\",\n                _ => \"mg.inverted\",\n            };\n"),
 ("                settings: &self.index_settings,\n            })?;\n        }\n\n        Ok(self.max_doc)", "                settings: &self.index_settings,\n            })?;\n            crate::probe::put(plug, plug_t0, self.max_doc as u64, 0);\n        }\n\n        Ok(self.max_doc)"),
])

sub(V / 'store/store_compressor.rs', [
 ("            .spawn(move || {\n                while let Ok(packet) = rx.recv() {\n", "            .spawn(move || {\n                crate::probe::thread(\"zcmp\");\n                while let Ok(packet) = rx.recv() {\n                    let t0 = crate::probe::now();\n"),
 ("                                .compress_block_and_write(&block_data[..], num_docs_in_block)?;\n                        }\n                        BlockCompressorMessage::Stack", "                                .compress_block_and_write(&block_data[..], num_docs_in_block)?;\n                            crate::probe::put(\"zc.block\", t0, block_data.len() as u64, 0);\n                        }\n                        BlockCompressorMessage::Stack"),
 ("                            block_compressor.stack(store_reader)?;\n                        }\n                    }\n                }\n                block_compressor.close()?;\n", "                            block_compressor.stack(store_reader)?;\n                            crate::probe::put(\"zc.stack\", t0, 0, 0);\n                        }\n                    }\n                }\n                let t0 = crate::probe::now();\n                block_compressor.close()?;\n                crate::probe::put(\"zc.close\", t0, 0, 0);\n"),
 ("        if self.tx.send(msg).is_err() {\n", "        let t0 = crate::probe::now();\n        let sent = self.tx.send(msg);\n        crate::probe::put_wait(\"st.send_wait\", t0, 0);\n        if sent.is_err() {\n"),
 ("        drop(self.tx);\n        harvest_thread_result(self.join_handle)\n", "        drop(self.tx);\n        let t0 = crate::probe::now();\n        let res = harvest_thread_result(self.join_handle);\n        crate::probe::put(\"st.join\", t0, 0, 0);\n        res\n"),
])

sub(V / 'indexer/segment_updater.rs', [
 ('            .thread_name(|_| "segment_updater".to_string())\n            .num_threads(1)\n', '            .thread_name(|_| "segment_updater".to_string())\n            .start_handler(move |_| crate::probe::thread(if num_merge_threads > 2 { "updS" } else { "updT" }))\n            .num_threads(1)\n'),
 ('            .thread_name(|i| format!("merge_thread_{i}"))\n', '            .thread_name(|i| format!("merge_thread_{i}"))\n            .start_handler(move |_| crate::probe::thread(if num_merge_threads > 2 { "mrgS" } else { "mrgT" }))\n'),
 ("            segment_updater.segment_manager.add_segment(segment_entry);\n            segment_updater.consider_merge_options();\n            Ok(())", "            let t0 = crate::probe::now();\n            segment_updater.segment_manager.add_segment(segment_entry);\n            segment_updater.consider_merge_options();\n            crate::probe::put(\"up.add_segment\", t0, 0, 0);\n            Ok(())"),
 ("            let segment_entries = segment_updater.purge_deletes(opstamp)?;\n            segment_updater.segment_manager.commit(segment_entries);\n            segment_updater.save_metas(opstamp, payload)?;\n            let _ = garbage_collect_files(segment_updater.clone());\n            segment_updater.consider_merge_options();\n", "            let t0 = crate::probe::now();\n            let segment_entries = segment_updater.purge_deletes(opstamp)?;\n            segment_updater.segment_manager.commit(segment_entries);\n            crate::probe::put(\"up.purge\", t0, 0, 0);\n            let t0 = crate::probe::now();\n            segment_updater.save_metas(opstamp, payload)?;\n            crate::probe::put(\"up.save_metas\", t0, 0, 0);\n            let t0 = crate::probe::now();\n            let _ = garbage_collect_files(segment_updater.clone());\n            crate::probe::put(\"up.gc\", t0, 0, 0);\n            let t0 = crate::probe::now();\n            segment_updater.consider_merge_options();\n            crate::probe::put(\"up.consider\", t0, 0, 0);\n"),
 ("            let merge_panic_res = std::panic::catch_unwind(", "            let merge_t0 = crate::probe::now();\n            let merge_docs: u64 = segment_entries.iter().map(|s| s.meta().num_docs() as u64).sum();\n            let merge_parts = segment_entries.len() as u64;\n            let merge_panic_res = std::panic::catch_unwind("),
 ("            let merge_res = match merge_panic_res {\n", "            crate::probe::put(\"mg.merge\", merge_t0, merge_docs, merge_parts);\n            let end_t0 = crate::probe::now();\n            let merge_res = match merge_panic_res {\n"),
 ("                    let res = segment_updater.end_merge(merge_operation, after_merge_segment_entry);\n", "                    let res = segment_updater.end_merge(merge_operation, after_merge_segment_entry);\n                    crate::probe::put(\"mg.end_wait\", end_t0, merge_docs, 0);\n"),
 ("""        self.schedule_task(move || {
            debug!(
                "End merge {:?}",""", """        self.schedule_task(move || {
            let end_t0 = crate::probe::now();
            debug!(
                "End merge {:?}","""),
 ("            let _ = garbage_collect_files(segment_updater);\n            Ok(())", "            let _ = garbage_collect_files(segment_updater);\n            crate::probe::put(\"up.end_merge\", end_t0, 0, 0);\n            Ok(())"),
])

C = root / 'crates/core/src/store.rs'
sub(C, [
 ("""    pub(crate) fn add_time(at: usize, since: std::time::Instant) {
""", """    pub(crate) fn add_time(at: usize, since: std::time::Instant) {
        // ANU-131 probe: every part of a commit as a stage too.
        const PARTS: [&str; 17] = ["", "w.commit", "w.rebuild", "w.facts", "w.previews", "w.sessions", "w.rows", "w.undo", "w.traces_prepare", "w.traces_commit", "w.spans_prepare", "w.spans_commit", "w.reload_spans", "w.reload_traces", "w.after", "w.apply", "w.trace_nums"];
        if let Some(name) = PARTS.get(at) {
            let t1 = tantivy::probe::now();
            tantivy::probe::put_at(name, t1 - since.elapsed().as_nanos() as u64, t1, 0, 0);
        }
"""),
 ("        let mut deadline: Option<Instant> = None;\n        // The retention timer: when", "        tantivy::probe::thread(\"writer\");\n        let mut deadline: Option<Instant> = None;\n        // The retention timer: when"),
 ("                None => match rx.recv() {\n                    Ok(m) => Some(m),\n                    Err(_) => break,\n                },\n            };\n            match msg {\n                Some(Msg::Op { at, bytes, op }) => {", "                None => {\n                    let idle = tantivy::probe::now();\n                    let got = rx.recv();\n                    tantivy::probe::put_wait(\"w.idle\", idle, 0);\n                    match got {\n                        Ok(m) => Some(m),\n                        Err(_) => break,\n                    }\n                }\n            };\n            match msg {\n                Some(Msg::Op { at, bytes, op }) => {"),
 ("                    if let Err(e) = self.index.wait() {\n                        res = res.and(Err(e.into()));\n                    }\n                    if let Err(e) = self.traces.wait() {\n", "                    let t0 = tantivy::probe::now();\n                    if let Err(e) = self.index.wait() {\n                        res = res.and(Err(e.into()));\n                    }\n                    tantivy::probe::put(\"w.wait_merges_spans\", t0, 0, 0);\n                    let t0 = tantivy::probe::now();\n                    let waited = self.traces.wait();\n                    tantivy::probe::put(\"w.wait_merges_traces\", t0, 0, 0);\n                    if let Err(e) = waited {\n"),
 ("            let mut queued = f.shared.queued.lock().unwrap();\n            while *queued > 0 && *queued + bytes > f.max_queued_bytes {", "            let t0 = tantivy::probe::now();\n            let mut queued = f.shared.queued.lock().unwrap();\n            while *queued > 0 && *queued + bytes > f.max_queued_bytes {"),
 ("                queued = f.shared.space.wait(queued).unwrap();\n            }\n            *queued += bytes;\n", "                queued = f.shared.space.wait(queued).unwrap();\n            }\n            tantivy::probe::put_wait(\"c.room_wait\", t0, 0);\n            *queued += bytes;\n"),
 ("            let at = f.append(&mut wal, record)?;\n            let tx = f.tx.lock().unwrap();\n            tx.as_ref()", "            let t0 = tantivy::probe::now();\n            let at = f.append(&mut wal, record)?;\n            tantivy::probe::put_wait(\"c.wal_append\", t0, 0);\n            let tx = f.tx.lock().unwrap();\n            tx.as_ref()"),
 ("                    flusher.wait_synced(seq, &f.wal)?;\n                }\n                f.kept(seq)", "                    let t0 = tantivy::probe::now();\n                    flusher.wait_synced(seq, &f.wal)?;\n                    tantivy::probe::put_wait(\"c.sync_wait\", t0, 0);\n                }\n                f.kept(seq)"),
 ("        let mut record = self.record(&OpRef::Spans { replace, spans: &spans })?;\n        let places = record.as_mut().map(|r| std::mem::take(&mut r.spans)).unwrap_or_default();\n        let (bytes, op) = prepare_spans(&self.fields, spans, replace, self.hasher.as_deref(), places, self.keep)?;\n        // The reserve: new data", "        let t0 = tantivy::probe::now();\n        let mut record = self.record(&OpRef::Spans { replace, spans: &spans })?;\n        tantivy::probe::put_wait(\"c.record\", t0, 0);\n        let t0 = tantivy::probe::now();\n        let places = record.as_mut().map(|r| std::mem::take(&mut r.spans)).unwrap_or_default();\n        let (bytes, op) = prepare_spans(&self.fields, spans, replace, self.hasher.as_deref(), places, self.keep)?;\n        tantivy::probe::put_wait(\"c.prepare\", t0, 0);\n        // The reserve: new data"),
])

B = root / 'bench/magpie/src/main.rs'
s = B.read_text()
i = s.index('fn ingest('); j = s.index('const SCORE_NAME', i)
f = s[i:j]
def r(old, new):
    global f
    assert f.count(old) == 1, (f.count(old), old)
    f = f.replace(old, new)
r("    let t0 = Instant::now();\n    let mut store = Store::open(dir, o)?;\n", "    tantivy::probe::thread(\"main\");\n    tantivy::probe::reserve();\n    let load_t0 = tantivy::probe::now();\n    let t0 = Instant::now();\n    let mut store = Store::open(dir, o)?;\n    tantivy::probe::put(\"m.open\", load_t0, 0, 0);\n")
r("    while r.read_line(&mut line)? > 0 {\n", "    let mut read_t0 = tantivy::probe::now();\n    while r.read_line(&mut line)? > 0 {\n")
r("            spans += store.write(std::mem::take(&mut batch))? as u64;\n            if uncommitted >= commit_every {\n                if soon {", """            tantivy::probe::put("m.read", read_t0, 0, 0);
            let p = tantivy::probe::now();
            spans += store.write(std::mem::take(&mut batch))? as u64;
            tantivy::probe::put("m.write", p, 0, 0);
            if uncommitted >= commit_every {
                let p = tantivy::probe::now();
                if soon {""")
r("                    store.commit()?;\n                }\n                (commits, uncommitted) = (commits + 1, 0);\n            }\n", """                    store.commit()?;
                }
                tantivy::probe::put("m.commit", p, 0, 0);
                (commits, uncommitted) = (commits + 1, 0);
            }
            read_t0 = tantivy::probe::now();
""")
r("    spans += store.write(batch)? as u64;\n    store.commit()?;\n    commits += 1;\n", "    tantivy::probe::put(\"m.read\", read_t0, 0, 0);\n    let p = tantivy::probe::now();\n    spans += store.write(batch)? as u64;\n    tantivy::probe::put(\"m.write\", p, 0, 0);\n    let p = tantivy::probe::now();\n    store.commit()?;\n    tantivy::probe::put(\"m.commit\", p, 0, 0);\n    commits += 1;\n")
r("    store.close()?; // waits for merges\n    let secs = t0.elapsed().as_secs_f64();\n", "    let p = tantivy::probe::now();\n    store.close()?; // waits for merges\n    let secs = t0.elapsed().as_secs_f64();\n    tantivy::probe::put(\"m.close\", p, 0, 0);\n    tantivy::probe::put(\"m.load\", load_t0, 0, 0);\n    if let Ok(path) = std::env::var(\"PROBE_OUT\") {\n        tantivy::probe::dump(&path);\n    }\n")
B.write_text(s[:i] + f + s[j:])
s = B.read_text()
if 'fn ingest_many(' in s:   # several reader threads (TRY_READERS)
    sub(B, [
     ("            let (mut text, mut ends) = (Vec::new(), Vec::new());\n", "            tantivy::probe::thread(\"reader\");\n            let (mut text, mut ends) = (Vec::new(), Vec::new());\n"),
     ("                let mut at = 0;\n                let batch: Vec<_> = ends", "                let p = tantivy::probe::now();\n                let mut at = 0;\n                let batch: Vec<_> = ends"),
     ("                let k = if upsert { store.upsert(batch)? } else { store.write(batch)? } as u64;\n                if commit {\n                    store.commit()?;\n                }\n", "                tantivy::probe::put(\"m.read\", p, 0, 0);\n                let p = tantivy::probe::now();\n                let k = if upsert { store.upsert(batch)? } else { store.write(batch)? } as u64;\n                tantivy::probe::put(\"m.write\", p, 0, 0);\n                if commit {\n                    let p = tantivy::probe::now();\n                    store.commit()?;\n                    tantivy::probe::put(\"m.commit\", p, 0, 0);\n                }\n"),
    ])

sub(root / 'Cargo.toml', [
 ('exclude = ["bench/tantivy", "bench/tantivy-deep"]', 'exclude = ["bench/tantivy", "bench/tantivy-deep", "vendor/tantivy-0.27.0"]'),
 ('[profile.release]\ndebug = false\n', '[patch.crates-io]\ntantivy = { path = "vendor/tantivy-0.27.0" }\n\n[profile.release]\ndebug = false\n'),
])
print('patched')
