#!/usr/bin/env python3
"""ANU-118 (the upgrade in place), the planted bugs of each gate (docs/DESIGN-UPGRADE.md B12). Plants one bug at a
time in a scratch worktree of the branch, runs the runs of the bug, puts the files back. A bug is one or more edits:
each replaces `code` with `planted` in `file`. The unchanged code must pass every run first, and again at the end.

Usage: plant.py <gate: L, R, N or C> <scratch worktree> <out.jsonl>   (ONLY=3,5 for some of the bugs; FEW=1: one run for each bug; CHECK=1: no run, only a
       look that the code of every bug is in its file once)
       MINIO_BIN=<the MinIO binary> for the runs with S3 (without it those runs are refused, not skipped).
Nothing else may build in that worktree while it runs. Every folder that the runs make is in the system's temporary
folder (the tests) or in the worktree (`target/`, `stress/work`)."""
import json, os, re, subprocess, sys

gate, repo, out = sys.argv[1], sys.argv[2], sys.argv[3]
env = dict(os.environ, SDKROOT="/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk", CARGO_BUILD_JOBS=os.environ.get("CARGO_BUILD_JOBS", "4"))
NICE = ["nice", "-n", "15"]
CORE = ["cargo", "test", "--release", "-p", "magpiedb"]
S3 = ["cargo", "test", "--release", "-p", "magpie-server", "--features", "magpiedb/test-gen-layout", "--target-dir", "target/test-feature-test-gen-layout", "--test", "s3"]
NEXT = ["--features", "test-next-format", "--target-dir", "target/test-feature-test-next-format"]
# (the command, more environment). GEN 1: every new store in a generation with a decoy old store in its store
# folder. GEN 2: in a generation with nothing else in the store folder (as after `--finalize`).
RUNS = {
    "generations": (CORE + ["--test", "generations", "--test", "compat", "--", "--test-threads=2"], {}),
    "gen_layout_core": (CORE + ["--test", "generations", "--test", "compat", "--test", "backup", "--test", "references", "--test", "disk_space", "--", "--test-threads=2"], {"MAGPIE_TESTING_GEN_LAYOUT": "1"}),
    # The crash test in the generation layout: 6 kills with the log in the page cache. Its status is its exit code.
    "gen_layout_crash": (["cargo", "run", "--release", "-p", "magpie-stress", "--features", "magpiedb/test-gen-layout", "--target-dir", "target/test-feature-test-gen-layout", "--", "crash", "--durability", "os", "--n", "6", "--tag", "plant-anu118"], {"MAGPIE_TESTING_GEN_LAYOUT": "1"}),
    "gen_layout_s3": (S3, {"MAGPIE_TESTING_GEN_LAYOUT": "1", "S3_TESTS": "require"}),
    "gen_layout_s3_no_old_store": (S3, {"MAGPIE_TESTING_GEN_LAYOUT": "2", "S3_TESTS": "require"}),
    # Gate R. The tests of the rebuild, on a store in its store folder and on a store in a generation.
    "upgrade": (CORE + ["--test", "upgrade", "--", "--test-threads=4"], {}),
    "upgrade_gen": (CORE + ["--test", "upgrade", "--", "--test-threads=4"], {"MAGPIE_TESTING_GEN_LAYOUT": "1"}),
    "replay_unit": (CORE + ["--lib", "--", "replay_carries"], {}),
    # On a small volume of its own (macOS: an APFS image).
    "upgrade_disk": (CORE + ["--test", "disk_space", "--", "--test-threads=2", "upgrade", "a_disk_that_fills_in_the_build"], {}),
    # Gate N. The build with the test format 15 (its own target folder), on the fixtures of format 14; and the unit
    # tests of the door and of the step table in both builds.
    "next": (CORE + NEXT + ["--test", "fixtures", "--test", "fixtures_more", "--", "--test-threads=4"], {}),
    "next_unit": (CORE + NEXT + ["--lib", "--", "door::tests", "upgrade::tests"], {}),
    "unit": (CORE + ["--lib", "--", "door::tests", "upgrade::tests"], {}),
    # Gate C. The command and the server through the real binary: in the build with the test format (the fixtures
    # of format 14 are the old stores), and in the normal build (a store that a server has open, the flags).
    "server_next": (["cargo", "test", "--release", "-p", "magpie-server"] + ["--features", "magpiedb/test-next-format", "--target-dir", "target/test-feature-test-next-format"] + ["--test", "upgrade", "--", "--test-threads=2"], {}),
    "server": (["cargo", "test", "--release", "-p", "magpie-server", "--test", "upgrade", "--", "--test-threads=2"], {}),
}
SRV_UP, MAIN, LOCAL, TENANTS = "crates/server/src/upgrade.rs", "crates/server/src/main.rs", "crates/server/src/local.rs", "crates/server/src/tenants.rs"
C = ["upgrade", "next", "server", "server_next"]
DOOR, STORE, UPGRADE, BACKUP, SPACE, S3W = "crates/core/src/door.rs", "crates/core/src/store.rs", "crates/core/src/upgrade.rs", "crates/core/src/backup.rs", "crates/core/src/space.rs", "crates/s3/src/writer.rs"
BOTH = ["generations", "gen_layout_core"]
UP, DELETE = "crates/core/src/store/upgrade.rs", "crates/core/src/store/delete.rs"
R = ["upgrade", "upgrade_gen"]
WAL, SPAN, OWNERS = "crates/core/src/wal.rs", "crates/core/src/span.rs", "crates/core/src/owners.rs"
N = ["upgrade", "next", "next_unit", "unit"]
NOT_RUN = "            Op::Delete(_) => {\n                not_run += 1;\n                OpRef::Delete(&nothing)\n            }"
REC = "        let mut record = self.record(&OpRef::Spans { replace: false, spans: &spans })?;"  # of `Store::replay`
# (the bug, its edits, the runs)
BUGS = {"L": [
    ("the door reads the commit payloads of the store folder, also for a store in a generation",
     [(DOOR, 'vec![live.join("meta.json"), live.join(crate::store::TRACES_DIR).join("meta.json")]', 'vec![path.join("meta.json"), path.join(crate::store::TRACES_DIR).join("meta.json")]')], BOTH),
    ("the write log is opened in the store folder", [(STORE, "Wal::open(&path, span_seq,", "Wal::open(&root, span_seq,")], BOTH + ["gen_layout_crash"]),
    ("the spool of the store folder is emptied, not the one of the generation",
     [(STORE, "                crate::wal::empty_spool(&live)?;", "                crate::wal::empty_spool(&root)?;")], BOTH),
    ("the leftover rule removes the generation below the live one too", [(UPGRADE, "is_some_and(|g| g > live_gen)", "is_some_and(|g| g != live_gen)")], BOTH),
    ("the leftover rule runs before the door",
     [(STORE, "        let look = match crate::door::look(&root, false) {",
       "        crate::upgrade::remove_leftovers(&root, &crate::door::live(&root).unwrap_or_else(|_| root.clone()))?;\n        let look = match crate::door::look(&root, false) {")], BOTH),
    ("the backup copies the files of the store folder", [(BACKUP, "let snap = snapshot(from, &live, waiting).map_err(|e| named(e, &live, from))?;", "let snap = snapshot(from, from, waiting)?;")], BOTH),
    ("disk_bytes counts the files of the store folder",
     [(STORE, "        let Some((_, path)) = &self.path else {\n            return Ok(self.follow", "        let Some((path, _)) = &self.path else {\n            return Ok(self.follow")], BOTH),
    ("the uploader opens the files of a commit in the store folder",
     [(S3W, "(magpiedb::internals::live_folder(&self.dir)?, uploaded.clone(), Feed(waiting.clone()), status.clone());", "(self.dir.clone(), uploaded.clone(), Feed(waiting.clone()), status.clone());")], ["gen_layout_s3"]),
    ("a record that names a generation with no folder becomes a new store", [(DOOR, "            if !live.is_dir() {", "            if false {")], BOTH),
    ("open_room reads the log and the segment files of the store folder",
     [(SPACE, "log_and_unfinished(&crate::door::live(dir).unwrap_or_else(|_| dir.to_path_buf()));", "log_and_unfinished(dir);")], BOTH),
    ("the S3 writer asks the store folder if it has a store (has_store)",
     [(S3W, 'let has_store = !restoring && magpiedb::internals::live_folder_of_any(dir)?.join("meta.json").exists();', 'let has_store = !restoring && dir.join("meta.json").exists();')], ["gen_layout_s3", "gen_layout_s3_no_old_store"]),
    ("the S3 writer reads the commit number of the store folder (local_seq)",
     [(S3W, 'std::fs::read(magpiedb::internals::live_folder_of_any(dir)?.join("meta.json"))?', 'std::fs::read(dir.join("meta.json"))?')], ["gen_layout_s3", "gen_layout_s3_no_old_store"]),
    ("an open of a generation folder is taken as an open of a store folder", [(DOOR, "Some(up) if is_gen && up.join(RECORD).exists() =>", "Some(up) if false && is_gen && up.join(RECORD).exists() =>")], BOTH),
    ("the backup looks in the store folder for writes that are only in the write log",
     [(BACKUP, "    all_committed(from, &live, snap.point.wal_seq)?;", "    all_committed(from, from, snap.point.wal_seq)?;")], BOTH),
], "R": [
    ("replay asks the rules of a write (a span that this build would refuse stops the upgrade)",
     [(STORE, "prepare_spans_how(&self.fields, spans, false, self.hasher.as_deref(), places, self.keep, false)?;", "prepare_spans_how(&self.fields, spans, false, self.hasher.as_deref(), places, self.keep, true)?;")], ["replay_unit"]),
    ("replay changes a score as a write does (normalized)",
     [(STORE, "scores.into_iter().map(|s| self.fields.score_doc_as_it_is(s))", "scores.into_iter().map(|s| self.fields.score_to_doc(s))")], ["replay_unit"]),
    ("the new store has pieces when the caller says so, not when the source has them",
     [(UP, "        pieces: source.next_piece > 0,\n        ..opts.clone()\n    };\n    // Every commit", "        pieces: opts.pieces,\n        ..opts.clone()\n    };\n    // Every commit")], R),
    ("the commits of the build store hold their own numbers, not the commit number of the source", [(UP, "Store::open_in(root, gen, build.clone(), Some(source.base_seq()))?;", "Store::open_in(root, gen, build.clone(), None)?;")], R),
    ("a source that stopped in a drop or a delete gets the commit number of its span index",
     [(UP, "            Some(Apart::Drop(_) | Apart::Delete(_)) => self.trace_seq,", "            Some(Apart::Drop(_) | Apart::Delete(_)) => self.span_seq,")], R),
    ("a drop that stopped is not finished: every span of the span index is carried",
     [(UP, "time_range(self.fields.started_at, Some(*cutoff), None)", "time_range(self.fields.started_at, Some(i64::MIN), None)")], R),
    ("a delete that stopped is not finished: every span of the span index is carried",
     [(UP, "Box::new(BooleanQuery::new(vec![(Occur::Must, all), (Occur::MustNot, Box::new(ByNum::new(live.clone(), false)))])),", "{\n                let _ = live;\n                all\n            }")], R),
    ("a plain commit that stopped: its scores are carried", [(UP, "is_some_and(|k| score_keys.contains(k))", "is_some_and(|k| score_keys.contains(k) && k.is_empty())")], R),
    ("a plain commit that stopped: the scores that it replaced do not come back", [(UP, "            for score in old_scores {", "            for score in old_scores.iter().take(0) {")], R),
    ("the check walks the source a second time, not the new generation", [(UP, "    let got = new.walk(&w, progress, |_| Ok(()), Ok)?;", "    let got = source.walk(&w, progress, |_| Ok(()), Ok)?;")], R),
    ("the check compares the counts only", [(UP, "    if got != *sums {", "    if (got.spans, got.scores) != (sums.spans, sums.scores) {")], R),
    ("the tail is a hard link of the log files of the source, not a copy",
     [(UP, "        let mut out = fs::OpenOptions::new().write(true).create_new(true).open(&to)?;\n        std::io::copy(&mut File::open(from)?, &mut out)?;\n        flushed(&out, &to)?;", "        fs::hard_link(from, &to)?;")], R),
    ("the tail is not copied", [(UP, 'steps.run("copy-tail", || copy_tail(&tail.files, &gen))?;', 'steps.run("copy-tail", || Ok(()))?;')], R),
    ("the tail is not applied before publish", [(UP, "            Store::open_in(root, &gen, opts, None)?.close()", "            let _ = opts;\n            Ok(())")], R),
    ("publish does not flush the generation folder", [(UP, 'steps.run("publish-flush-generation-folder", || flush(&gen))?;', 'steps.run("publish-flush-generation-folder", || Ok(()))?;')], R),
    ("publish does not flush the store folder after the rename", [(UP, 'steps.run("publish-flush-store-folder-again", || flush(root))?;\n    report.generation', 'steps.run("publish-flush-store-folder-again", || Ok(()))?;\n    report.generation')], R),
    ("the temporary record of publish is not flushed",
     [(UP, "            file.write_all(&door::record_of(Some(from_gen + 1)))?;\n            owner.gets(&root.join(door::RECORD_TMP_NAME));\n            flushed(&file, &root.join(door::RECORD_TMP_NAME))", "            file.write_all(&door::record_of(Some(from_gen + 1)))?;\n            owner.gets(&root.join(door::RECORD_TMP_NAME));\n            Ok(())")], R),
    ("a rebuild that fails leaves its generation folder", [(UP, "            return Err(match remove_build(&gen) {\n                Ok(()) => e,\n                Err(clean) => also(e, &clean),\n            });", "            return Err(e);")], R + ["upgrade_disk"]),
    ("the room check never refuses", [(UP, "    if free < need {", "    if free < need && need == 0 {")], R + ["upgrade_disk"]),
    ("the room check reads the volume of the temporary folder of the system", [(UP, "    let (free, total) = crate::space::volume(root).ok()?;", "    let (free, total) = crate::space::volume(&std::env::temp_dir()).ok()?;")], ["upgrade_disk"]),
    ("the checksums of the source are not looked at", [(UP, "        source.checksums(&live, &what, Workers::of(opts, &source, true).threads, progress, (1, [0, 100]))?;\n        Ok((source, tail, source_bytes))", "        Ok((source, tail, source_bytes))")], R),
    ("a second upgrade starts while the old copy of the first is there",
     [(UP, "    if !old.is_empty() {\n        let back", "    if !old.is_empty() && root.as_os_str().is_empty() {\n        let back")], R),
    ("finalize does not remove `meta.json` of the old copy first", [(UP, "            match fs::remove_file(&meta) {", "            match Ok::<(), std::io::Error>(drop(meta)) {")], R),
    ("undo does not look for writes after the upgrade", [(UP, "    if writes > 0 && !lose_writes {", "    if writes > u64::MAX - 1 && !lose_writes {")], R),
    ("undo counts the commits only, not the records of the write log", [(UP, "    let last = seq + wal::records_after(&live, seq)?;\n    let writes", "    let last = seq;\n    let writes")], R),
    ("undo goes back to an old copy that a finalize started to remove", [(UP, '    if !old.join("meta.json").exists() {', '    if !old.join("meta.json").exists() && !old.exists() {')], R),
    ("undo leaves the generation folder that it left", [(UP, 'steps.run("undo-remove-generation", || remove_build(&live))?;', 'steps.run("undo-remove-generation", || Ok(()))?;')], R),
    ("a reader does not look if the store moved to another generation", [(STORE, "        if now != *opened {", "        if now != *opened && self.what.is_empty() {")], R),
    ("a purge leaves the old copy", [(DELETE, "            report.old_copy_bytes_removed = super::upgrade::purge_old_copy(root, live)?;", "            let _ = (root, live);")], R),
    ("the old copy is every file of the store folder (a file that the store did not make is removed)", [(UP, "    segment || tmp || [", "    true || segment || tmp || [")], R),
    ("a generation folder is taken as a store folder by the upgrade", [(UP, "    door::not_a_generation(root)?;\n    let lock", "    let lock")], R),
    ("the log file that the build store made stays in the new generation", [(UP, "    for dir in [gen.join(\"wal\"), gen.join(wal::SPOOL_DIR)] {", "    for dir in [gen.join(\"wal\"), gen.join(wal::SPOOL_DIR)].into_iter().take(0) {")], R),
    ("the check adds the hashes with XOR (two equal copies of a span cancel)",
     [(UP, "sums.span_sum.wrapping_add(hash(&line))", "sums.span_sum ^ hash(&line)"), (UP, "sums.score_sum.wrapping_add(hash(&line))", "sums.score_sum ^ hash(&line)")], R),
    ("the last log file of the tail is copied with one byte less",
     [(UP, "        std::io::copy(&mut File::open(from)?, &mut out)?;", "        std::io::copy(&mut std::io::Read::take(File::open(from)?, fs::metadata(from)?.len().saturating_sub(1)), &mut out)?;")], R),
    ("the commits of the build store have the number 0 (the tail is applied on a store that holds it)", [(UP, "Store::open_in(root, gen, build.clone(), Some(source.base_seq()))?;", "Store::open_in(root, gen, build.clone(), Some(0))?;")], R),
    ("replay replaces a span of the same id (a second copy of a span is lost)",
     [(STORE, "prepare_spans_how(&self.fields, spans, false, self.hasher.as_deref(), places, self.keep, false)?;", "prepare_spans_how(&self.fields, spans, true, self.hasher.as_deref(), places, self.keep, false)?;")], R),
    ("replay runs `normalize`", [(STORE, REC, "        let mut spans = spans;\n        spans.iter_mut().for_each(Span::normalize);\n" + REC)], ["replay_unit"]),
    ("replay runs the mask of the store",
     [(STORE, REC, "        let mut spans = spans;\n        if let Some(m) = self.mask.as_ref() {\n            let mut tally = m.tally();\n            spans.iter_mut().for_each(|s| m.span(s, &mut tally));\n        }\n" + REC)], ["replay_unit"]),
    ("replay asks the price table for the cost", [(STORE, REC, "        let mut spans = spans;\n        spans.iter_mut().for_each(|s| s.settle_cost(self.prices.as_ref()));\n" + REC)], ["replay_unit"]),
    ("undo removes the old generation, not the one that it leaves", [(UP, 'steps.run("undo-remove-generation", || remove_build(&live))?;', 'steps.run("undo-remove-generation", || remove_build(&old))?;')], R),
    ("finalize removes the live generation too", [(UP, "                if g < live_gen {", "                if g <= live_gen {")], R),
    ("publish removes `meta.json` of the old store",
     [(UP, 'steps.run("publish-flush-store-folder-again", || flush(root))?;\n    report.generation', 'steps.run("publish-flush-store-folder-again", || flush(root))?;\n    let _ = fs::remove_file(live.join("meta.json"));\n    report.generation')], R),
    ("the build store is opened as a store of its own (`Store::open` on the generation folder)", [(UP, "Store::open_in(root, gen, build.clone(), Some(source.base_seq()))?;", "Store::open(gen, build.clone())?;")], R),
    # After the rebase onto the log sink (ANU-122).
    ("the build store gets the log sink of the caller", [(UP, "        log_sink: None,\n        strict_log: false,\n", "")], R),
    ("the open that applies the tail has no log sink (the copy of the sink gets a gap)",
     [(UP, "mask: None, prices: None, pieces: source.next_piece > 0, ..opts.clone() };\n            Store::open_in(root, &gen, opts, None)?.close()", "mask: None, prices: None, log_sink: None, pieces: source.next_piece > 0, ..opts.clone() };\n            Store::open_in(root, &gen, opts, None)?.close()")], R),
    ("a clean-up that fails hides the cause of the failed rebuild", [(UP, "                Err(clean) => also(e, &clean),", "                Err(clean) => clean,")], R),
], "N": [
    ("the door takes a store of a number below the oldest source as a store to upgrade",
     [(DOOR, "(u64::from(OLDEST_SOURCE)..u64::from(SCHEMA_VERSION)).contains(&n)", "(0..u64::from(SCHEMA_VERSION)).contains(&n)")], N),
    ("an open with no word about an upgrade (Never) upgrades an older store",
     [(STORE, "Err(Error::NeedsUpgrade { .. }) if opts.upgrade == Upgrade::Auto => {", "Err(Error::NeedsUpgrade { .. }) if opts.upgrade == Upgrade::Auto || !opts.read_only => {")], N),
    ("the source is read with the fields of the schema of the build, not of its own schema",
     [(UP, "        let fields = Fields::new(&index.schema())?;\n        let (spans, traces)", "        let fields = Fields::new(&crate::span::schema())?;\n        let (spans, traces)")], N),
    ("the schema of the build is asked of the source (check_schema)",
     [(UP, "            index.tokenizers().register(tokenizer::NAME, tokenizer::field_analyzer());\n            let seq = match", "            index.tokenizers().register(tokenizer::NAME, tokenizer::field_analyzer());\n            super::check_schema(&index, &what)?;\n            let seq = match")], N),
    ("the build asks the rules of this build for a span of the source",
     [(STORE, "prepare_spans_how(&self.fields, spans, false, self.hasher.as_deref(), places, self.keep, false)?;", "prepare_spans_how(&self.fields, spans, false, self.hasher.as_deref(), places, self.keep, true)?;")], N),
    ("a delete by user id of the tail is carried when queries change",
     [(WAL, NOT_RUN, "            Op::Delete(d @ DeleteTraces::UserId(_)) => OpRef::Delete(d),\n" + NOT_RUN)], N),
    ("a delete by filter of the tail is carried when queries change (its text is in the new log)",
     [(WAL, NOT_RUN, "            Op::Delete(d @ DeleteTraces::Filter(_)) => OpRef::Delete(d),\n" + NOT_RUN)], N),
    ("a delete by trace ids of the tail is carried when queries change",
     [(WAL, NOT_RUN, "            Op::Delete(d @ DeleteTraces::TraceIds(_)) => OpRef::Delete(d),\n" + NOT_RUN)], N),
    ("the record that does nothing is left out: the numbers of the new log have a gap",
     [(WAL, NOT_RUN, "            Op::Delete(_) => {\n                not_run += 1;\n                continue;\n            }")], N),
    ("the tail is copied byte for byte also when queries change", [(UP, "        if plan.queries_change {\n            // The step", "        if plan.queries_change && root.as_os_str().is_empty() {\n            // The step")], N),
    ("an undo puts back a record with the number of this build, not of the old copy",
     [(UP, "door::record_with(state.from_compat, (state.from_generation > 1)", "door::record_with(SCHEMA_VERSION, (state.from_generation > 1)")], N),
    ("the writer of the new format does not set its new column", [(SPAN, "            if m.contains_key(NEXT_ATTRIBUTE) {", "            if m.contains_key(NEXT_ATTRIBUTE) && m.is_empty() {")], N),
    ("the upgrade of an open (Auto) keeps the old files", [(UP, "    if !keep_old {\n        // The upgrade of an open", "    if !keep_old && root.as_os_str().is_empty() {\n        // The upgrade of an open")], N),
    ("a store whose commit payload has another number than its record is taken as a source",
     [(STORE, "    if info.schema_version != number {\n        if number == SCHEMA_VERSION {", "    if info.schema_version != number && number == SCHEMA_VERSION {\n        if number == SCHEMA_VERSION {")], N),
    ("the step table has no step for the test format", [(UPGRADE, "    #[cfg(feature = \"test-next-format\")]\n    Step { from: 14, kind: Kind::Rebuild, queries_change: false, rules_change: false },", "")], N),
    ("the texts of every store are read with the field numbers of the first store that the thread read",
     [(OWNERS, "        TEXT_FIELDS.set(Some([self.fs.input, self.fs.output, self.fs.attributes, self.fs.events]));", "        TEXT_FIELDS.set(TEXT_FIELDS.get().or(Some([self.fs.input, self.fs.output, self.fs.attributes, self.fs.events])));")], N),
], "C": [
    ("`--check` takes the writer lock", [(UP, "    door::not_a_generation(root)?;\n    let (live, from) = door::look_source(root)?;", "    door::not_a_generation(root)?;\n    let _lock = WriterLock::acquire(root)?;\n    let (live, from) = door::look_source(root)?;")], C),
    ("`--check` makes a file", [(UP, "    let (live, from) = door::look_source(root)?;\n    let generation", "    let (live, from) = door::look_source(root)?;\n    fs::write(root.join(\"checked\"), b\"\")?;\n    let generation")], C),
    ("a failed tenant ends the run", [(SRV_UP, "                failed.push(json!({\"tenant\": id, \"error\": e.to_string()}));", "                failed.push(json!({\"tenant\": id, \"error\": e.to_string()}));\n                break;")], ["server_next"]),
    ("exit code 0 after a failed tenant", [(SRV_UP, "    let ok = failed.is_empty() && not_begun.is_empty();", "    let ok = true;")], ["server_next"]),
    ("`--undo` without the count of the writes after the upgrade", [(UP, "    if writes > 0 && !lose_writes {", "    if writes > 0 && !lose_writes && root.as_os_str().is_empty() {")], C),
    ("the server upgrades without the flag",
     [(MAIN, "        upgrade: magpiedb::Upgrade::Never,\n", "        upgrade: magpiedb::Upgrade::Auto,\n")], ["server_next"]),
    ("the message of a refused start has no command",
     [(LOCAL, "            Err(e @ magpiedb::Error::NeedsUpgrade { .. }) => return Err(needs_upgrade(dir, &e)),", "            Err(magpiedb::Error::NeedsUpgrade { .. }) => return Err(format!(\"cannot open store {}: it needs an upgrade\", dir.display())),")], ["server_next"]),
    ("a tenant that needs an upgrade answers the error of the open (a path), not the fixed text",
     [(TENANTS, "            Err(magpiedb::Error::NeedsUpgrade { from, to, .. }) => return Err(self.needs_upgrade(id, &dir, from, to)),", "            Err(e @ magpiedb::Error::NeedsUpgrade { .. }) => return Err(unavailable(format!(\"cannot open the store of tenant {id:?}: {e}\"))),")], ["server_next"]),
    ("a tenant that needs an upgrade gets a log line at every request", [(TENANTS, "            if up.said.insert(id.to_string()) {", "            if up.said.insert(id.to_string()) || true {")], ["server_next"]),
    ("a read of a read-only store does not ask the record for the generation", [(STORE, "            Some(f) => f.still_live(),", "            Some(_) => Ok(()),")], C),
    ("finalize leaves the folder of a killed upgrade",
     [(UP, "    // What an upgrade that did not finish left (a full copy of the text of the store): every command removes it.\n    crate::upgrade::remove_leftovers(root, &live)?;\n", "")], C),
    ("undo leaves the folder of a killed upgrade", [(UP, "    let (lock, live, number) = enter(root)?;\n    crate::upgrade::remove_leftovers(root, &live)?;\n    let what = root.display().to_string();", "    let (lock, live, number) = enter(root)?;\n    let what = root.display().to_string();")], C),
    ("an undo that loses writes leaves no mark", [(UP, "    if writes > 0 {\n        // The lost records keep", "    if writes > 0 && root.as_os_str().is_empty() {\n        // The lost records keep")], C),
    ("an open with no sink removes the mark of the undo (the copy with the lost records is taken later)", [(UP, "        Some(_) if remove => {\n            fs::remove_file(&path)?;\n            flush(root)", "        _ if remove => {\n            fs::remove_file(&path)?;\n            flush(root)")], C),
    ("the sink is not asked in the first step of the upgrade", [(UP, "        sink_fits(root, &live, opts, &tail, source.base_seq(), plan.queries_change)?;\n", "")], C),
    ("after an undo to another format the refusal names the restore from the copy", [(UP, "    if mark.from_compat == mark.to_compat {\n        format!(\"Two ways out.", "    if mark.from_compat <= mark.to_compat || true {\n        format!(\"Two ways out.")], C),
    ("the old copy has no log line in the server", [(LOCAL, "    if let Ok(Some((bytes, since))) = store.old_copy() {", "    if let Ok(Some((bytes, since))) = store.old_copy().map(|_| None::<(u64, Option<i64>)>) {")], ["server_next"]),
    ("the upgrade of the command keeps no old copy", [(SRV_UP, "            magpiedb::upgrade::run_with(dir, opts, true, &progress)\n", "            magpiedb::upgrade::run_with(dir, opts, false, &progress)\n"), (SRV_UP, "            return magpiedb::upgrade::run_with(dir, opts, true, &progress);", "            return magpiedb::upgrade::run_with(dir, opts, false, &progress);")], ["server_next"]),
]}[gate]


def run(names, keep=None):
    """-> ({run name: [failed tests] or None when the run passed}, compile error). `keep`: the output of a run that
    failed goes to the file `<out>.<keep>.<run name>.txt` (a failure of the unchanged code must be read)."""
    res = {}
    for name in names:
        cmd, more = RUNS[name]
        if "S3_TESTS" in more:
            assert os.path.isfile(env.get("MINIO_BIN", "")), "MINIO_BIN must be the MinIO binary for the runs with S3"
        try:
            r = subprocess.run(NICE + cmd, cwd=repo, env=dict(env, **more), capture_output=True, text=True, timeout=2400)
        except subprocess.TimeoutExpired:
            res[name] = ["(the run did not end in 40 minutes: a test hangs)"]
            continue
        text = r.stdout + r.stderr
        if "error: could not compile" in text or "error[E" in text:
            return None, text[-3000:]
        if name.endswith("_crash"):
            res[name] = None if r.returncode == 0 else [text[-600:]]
            continue
        failed = sorted(set(re.findall(r"^test (\S+) \.\.\. FAILED", text, re.M)))
        if keep and r.returncode != 0:
            open(f"{out}.{keep}.{name}.txt", "w").write(text)
        assert (r.returncode == 0) == (not failed), f"{name}: exit {r.returncode} with failed tests {failed}:\n{text[-2000:]}"
        res[name] = failed or None
    return res, ""


# FEW=1 (gates N and C): each bug runs only the run whose test is made for it (one build in place of four). A bug
# that this run does not catch counts as NOT CAUGHT; the row names the run.
FEW = {
    "N": {1: "next_unit", 2: "next", 3: "next", 4: "next", 5: "upgrade", 6: "upgrade", 7: "upgrade", 8: "upgrade", 9: "upgrade", 10: "upgrade", 11: "next", 12: "next", 13: "next", 14: "next", 15: "next_unit", 16: "next"},
    "C": {1: "server", 2: "next", 3: "server_next", 4: "server_next", 5: "upgrade", 6: "server_next", 7: "server_next", 8: "server_next", 9: "server_next", 10: "upgrade", 11: "upgrade", 12: "upgrade", 13: "upgrade",
          14: "upgrade", 15: "upgrade", 16: "next", 17: "server_next", 18: "server_next"},
}
if os.environ.get("FEW"):
    BUGS = [(bug, edits, [FEW[gate][n]]) for n, (bug, edits, _) in enumerate(BUGS, 1)]
only = [int(x) for x in os.environ.get("ONLY", "").split(",") if x]
if os.environ.get("CHECK"):
    for n, (bug, edits, names) in enumerate(BUGS, 1):
        for file, code, _ in edits:
            assert open(os.path.join(repo, file)).read().count(code) == 1, f"bug {n}: the code is not once in {file}:\n{code}"
        assert all(name in RUNS for name in names), f"bug {n}: {names}"
    sys.exit(print(f"{len(BUGS)} bugs: the code of each is in its file once"))
used = sorted({n for i, (_, _, names) in enumerate(BUGS, 1) if not only or i in only for n in names})
base, err = run(used, "before")
assert base is not None and not any(base.values()), f"the unchanged code does not pass: {base} {err}"
rows = [{"what": f"Bugs planted one at a time in the code of gate {gate} of ANU-118 by results/anu118/plant.py: it replaces `code` with `planted` in `file`, runs the runs of the bug, and puts the file back. The runs: "
         + "; ".join(f"`{n}` ({' '.join(f'{k}={v}' for k, v in RUNS[n][1].items())} {' '.join(RUNS[n][0])})" for n in used) + ". The unchanged code passed all of them before the first bug and after the last."}]
for n, (bug, edits, names) in enumerate(BUGS, 1):
    if only and n not in only:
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
    rows.append({"step": f"ANU-118 gate {gate}", "n": n, "bug": bug, "edits": [{"file": f, "code": c, "planted": p} for f, c, p in edits], "caught": bool(caught_by), "caught_by": caught_by,
                 "runs_that_passed": [name for name, failed in res.items() if not failed]})
    print(n, bug, "caught by " + ", ".join(caught_by) if caught_by else "NOT CAUGHT", flush=True)
    with open(out, "w") as f:
        f.writelines(json.dumps(r, ensure_ascii=False) + "\n" for r in rows)
again, _ = run(used, "after")
assert again is not None and not any(again.values()), "the code put back does not pass"
print("put back: pass")
