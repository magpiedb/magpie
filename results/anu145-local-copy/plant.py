"""Puts one bug at a time into the source (a string for another one) and runs the one test that must see it.
One JSON line per bug: python3 results/anu145-local-copy/plant.py <out.jsonl> [names of bugs]
From the root of the repo, in a worktree where nothing else builds. Needs MINIO_BIN. The source is put back after each."""
import json,os,re,subprocess,sys,time
out=sys.argv[1]; only=sys.argv[2:]
env=dict(os.environ,S3_TESTS="require",S3_SYNC_KILLS="25")
S,C,W='crates/s3/src/sync.rs','crates/s3/src/copy.rs','crates/s3/src/writer.rs'
D,X,R='crates/core/src/dir.rs','crates/core/src/switch.rs','crates/core/src/store.rs'
BUGS=[
("del-by-its-name",S,' && (!name.ends_with(".del") || self.dels.get(name) == Some(&at.key))',' && (!name.ends_with(".del") || self.dels.get(name) == Some(&at.key) || true)',"sync_takes_a_delete_file","a delete file is kept by its name and size"),
("old-files-stay",S,'    deleted += folder.sweep(|n| m.files.contains_key(n))?;\n    step("delete old files");','    step("delete old files");',"sync_takes_only_what","the files of the old state are never deleted"),
("old-files-stay-purge",S,'    deleted += folder.sweep(|n| m.files.contains_key(n))?;\n    step("delete old files");','    step("delete old files");',"sync_an_open_reader","the same: a purged text stays in the folder"),
("log-stays",S,'    drop_log(&folder.live)?;\n    step("drop log");','    step("drop log");',"sync_never_drops","the write log of the old state stays next to the new one"),
("log-not-read",S,'        Ok(true) => Some(format!("it holds writes after write {seq}, the last one of it that is in the bucket")),','        Ok(true) => None,',"sync_never_drops","writes after the last one in the bucket are dropped with no word"),
("store-id-not-compared",S,'(Some(_), Some(_)) => return Some("the bucket holds another store than the one that this folder knows".into()),','(Some(_), Some(_)) => {}',"sync_never_drops","another store under the same prefix is taken for the same one"),
("older-manifest-taken",S,'    if m.n < n || m.wal_seq < seq {','    if false && (m.n < n || m.wal_seq < seq) {',"sync_takes_only_what","a folder goes back to an older manifest with no word"),
("mark-goes-first",S,'    folder.write_metas()?;\n    write_note(dir, &new_note, true)?;\n    flush_folder(dir)?;\n    step("write note");\n    internals::end_switch(dir)?;','    internals::end_switch(dir)?;\n    folder.write_metas()?;\n    write_note(dir, &new_note, true)?;\n    flush_folder(dir)?;\n    step("write note");',"sync_killed_at_each","the mark goes before both meta.json are there"),
("switch-with-no-token",S,'    internals::begin_switch(dir)?;\n    step("begin switch");','    File::create(dir.join(RESTORING))?.sync_all()?;\n    step("begin switch");',"sync_takes_a_delete_file","the switch makes no new token"),
("in-place",S,'old.contains(name) && folder.live.join(name).exists()','false && old.contains(name)',"sync_killed_at_each","a file of the new state replaces one of the old state before the switch"),
("full-disk-keeps-files",S,'            let _ = std::fs::remove_file(live.join(name));','            let _ = live.join(name);',"sync_needs_room","what was fetched stays when the disk is full"),
("no-room-check",S,' if need > 0 && free < need.saturating_add(reserve) =>',' if false && need > 0 && free < need.saturating_add(reserve) =>',"sync_needs_room","the room on the disk is not checked"),
("no-restart",S,'const RESTARTS: u64 = 5;','const RESTARTS: u64 = 0;',"sync_starts_again","a file that the cleanup deleted ends the sync"),
("generation-forgotten",S,'    let live = internals::live_folder_of_any(dir)?;\n    // Never a delete file','    let live = dir.to_path_buf();\n    // Never a delete file',"sync_keeps_the_gen","after a stop the files go into the store folder, not into its generation"),
("old-copy-ignored",S,'        if let Some(bytes) = internals::old_copy_bytes(dir)? {','        if let (Some(bytes), false) = (internals::old_copy_bytes(dir)?, true) {',"sync_keeps_the_gen","the old files of an upgrade do not stop the sync"),
("end-not-checked",S,'            && internals::file_ok(&path, self.read_all)','            && (internals::file_ok(&path, self.read_all) || !self.read_all)',"sync_finds_lost","a file whose end was never written is kept"),
("format-not-checked",S,'    m.check(&bucket.url)?;\n    std::fs::create_dir_all(dir)?;','    std::fs::create_dir_all(dir)?;',"sync_refuses","the folder is made before the manifest is checked"),
("catch-up-without-lease",W,'            if (!owner || behind) && age <','            if (!owner && !behind) && age <',"a_folder_and_its","a folder that is behind does not wait for the lease"),
("back-in-time",C,' || now.n >= r.shown() {',' || true {',"copy_answers_never","the copy takes over with an older state than the one shown"),
("never-impatient",C,'            return behind.is_none_or(|t| t < patience);','            return true;',"copy_that_cannot_follow","a copy that cannot follow answers for ever"),
("damage-not-checked",C,'check_bytes: check,','check_bytes: false,',"copy_that_is_damaged","a damaged copy is not read against its checksums"),
("any-folder",C,'        sync::may_hold_a_copy(dir, &bucket.url, &newest)?;','        let _ = sync::may_hold_a_copy(dir, &bucket.url, &newest);',"copy_a_server_answers","a folder of somebody else is taken for the copy"),
("no-copy-lock",C,'        lock.try_lock().map_err(','        Ok::<(), ()>(()).map_err(',"copy_a_server_answers","two servers keep their copy in one folder"),
# The switch in the core: how an open read-only store sees it. (These run `cargo test -p magpiedb --test switch`.)
("maps-kept",D,'        *self.reads.lock().unwrap_or_else(|e| e.into_inner()) = again;','        let _ = again;',"reader","the memory maps of replaced files are not forgotten"),
("token-not-read-again",X,'    Ok(token(root)? == *before)','    Ok(token(root)? == *before || true)',"a_switch_in_the_middle","a reader does not ask if a switch came while it opened its files"),
("token-not-news",R,'metas == at.0 && token == at.2','metas == at.0',"reader","a switch to a state with the same two meta.json is no news for an open reader"),
("mark-not-read",X,'    Ok((!root.join(UNFINISHED_DOWNLOAD).exists()).then_some(t))','    Ok(Some(t))',"reader","a reader opens files while the mark of a switch is there"),
]
for name,f,a,b,test,what in BUGS:
    if only and name not in only: continue
    src=open(f).read(); n=src.count(a)
    if n!=1: print(name,"does not fit the source:",n); continue
    what_runs=["-p","magpiedb","--test","switch"] if "crates/core" in f else ["-p","magpie-server","--test","s3"]
    open(f,'w').write(src.replace(a,b))
    try:
        t=time.time()
        r=subprocess.run(["nice","-n","15","cargo","test","--release",*what_runs,"--",test],env=env,capture_output=True,text=True)
        o=r.stdout+r.stderr
    finally:
        open(f,'w').write(src)
    failed=re.findall(r"^test (\w+) \.\.\. FAILED$",o,re.M)
    why=re.findall(r"^(?:---- \w+ ----|thread .* panicked at .*)\n(.*)",o,re.M)
    built="error: could not compile" not in o
    if not built: why=re.findall(r"^error.*",o,re.M)[:3]
    why=[re.sub(r"/\S*/magpie-[^/\s]*/","<work>/",w)[:240] for w in why]
    line={"bug":name,"what":what,"test":test,"caught":bool(failed) and built,"failed":failed,"why":why,"built":built}
    open(out,'a').write(json.dumps(line)+"\n"); print(json.dumps(line),round(time.time()-t),"s",flush=True)
