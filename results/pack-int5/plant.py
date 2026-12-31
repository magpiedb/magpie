#!/usr/bin/env python3
"""The planted bugs of the fifth integration of the packs (review/pack-int5.md).

    python3 results/pack-int5/plant.py <scratch folder> [the number of a bug .. | places]

One bug at a time in a worktree of HEAD, with a target folder of its own: a quick build, for counts and answers and never
for a time. It writes planted-*.json into the scratch folder. `places`: only looks if each place is there one time.
"""
import json, os, re, subprocess, sys
AG="crates/core/src/store/pack_again.rs"; J="crates/core/src/store/pack_job.rs"; P="crates/core/src/packs.rs"; U="crates/core/src/store/upgrade.rs"; DI="crates/core/src/dir.rs"; D="crates/core/src/store/delete.rs"; Y="crates/s3/src/sync.rs"; R="crates/s3/src/reader.rs"
C5=["magpiedb",["--test","pack_int5"],[]]
C4=["magpiedb",["--test","pack_int4","--test","pack_gate8_review","--test","pack_fixes78"],["a_purge","an_upgrade_and_a_backup"]]
CF=["magpiedb",["--lib","--test","disk_space"],["a_save_that_may","folder_flush","cannot_flush"]]
CK=["magpiedb",["--test","pack_int5","--test","pack_review_gate7"],["do_not_share"]]
S3=["magpie-s3",["--lib"],["packs_tests"]]
BUGS=[
 ("B1: a purge sweeps packs/ after its commit of packs failed",AG," && !front.pack.unsure.load(Relaxed) {"," {",C5),
 ("B1: a round removes its new files after a commit that failed",AG,"    let answer = ctx.ask_writer(|ack| Msg::PackAgain { changes, ack }).inspect_err(|_| ctx.unsure.store(true, Relaxed))?;","    let answer = ctx.ask_writer(|ack| Msg::PackAgain { changes, ack }).inspect_err(|_| {\n        ctx.unsure.store(true, Relaxed);\n        for (_, new) in &sent {\n            let _ = new.as_ref().map(|n| fs::remove_file(folder.join(&n.file)));\n        }\n    })?;",C5),
 ("B1: a job removes its pack after a publish that failed",J,"    left.keep = true;\n","",C5),
 ("B1: a commit whose folder flush failed is told as good",DI,"                return Err(e);\n            }\n        }\n        if path == Path::new(META)","            }\n        }\n        if path == Path::new(META)",C5),
 ("B1: the failed flush does not close the fence and does not fail the writer",DI,"                    c.fence().fail(&e);","                    let _ = c;",CF),
 ("B2: the cache does not let go of a pack that no manifest names",R,"        self.named = m.files.values().map(|at| block_prefix(&at.key)).collect();","        self.named.extend(m.files.values().map(|at| block_prefix(&at.key)));\n        self.named.extend(self.blocks.keys().filter(|n| n.contains(\"_packs_\")).filter_map(|n| Some(n.rsplit_once('@')?.0.to_string())).collect::<Vec<_>>());",S3),
 ("B2: a pack that is closed late keeps its blocks",R,"            (0..blocks).for_each(|b| self.remove(&format!(\"{file}@{b}\")));","            if !file.contains(\"_packs_\") {\n                (0..blocks).for_each(|b| self.remove(&format!(\"{file}@{b}\")));\n            }",S3),
 ("B2: a reader that starts does not look at the blocks of an earlier one",R,"        cache.keep(&m, false); // the blocks of an earlier reader, of files that are gone since\n","",S3),
 ("B2: a pack is open under another name than its blocks",R,"        *self.r.cache.lock().unwrap().open.entry(cached.clone()).or_default() += 1;\n","        *self.r.cache.lock().unwrap().open.entry(cached.clone()).or_default() += 1 + usize::from(name.starts_with(\"packs/\"));\n",S3),
 ("B3: one table of kept segments for all stores of the process",P,"(Arc::default(), KeptSegments::new())","(Arc::default(), { static T: OnceLock<Arc<KeptSegments>> = OnceLock::new(); T.get_or_init(KeptSegments::new).clone() })",CK),
 ("B3: the source of an upgrade reads its packs through the account",U,"packs::Set::apart(&IndexDir::open(live).map_err(tantivy::TantivyError::from)?, &named)?","packs::Set::open(&IndexDir::open(live).map_err(tantivy::TantivyError::from)?, &named, &packs::Set::none())?",C4),
 ("B4: the sweep of a purge takes the list of before the purge",AG,"                let named = front.pack.snap.lock().unwrap().2.named();","                let named: Vec<Named> = front.pack.snap.lock().unwrap().2.named().into_iter().filter(|n| n.generation == 0).collect();",C4),
 ("B4: no sweep, and the old file of a pack stays",AG,"        let swept = match turn &&","        let swept = match false && turn &&",C4),
 ("B4: the end of a purge does not wait for a merge that lost",D,"        if self.lost_merges()? {\n            return Ok(None);\n        }","        let _ = self.lost_merges()?;",C4),
 ("9a.5: an old state that cannot be read has no file",Y,".map(|n| n.into_iter().collect()).ok(),",".map(|n| n.into_iter().collect()).ok().or_else(|| Some(HashSet::new())),",S3),
 ("9a.5: the half written files of such a state stay",Y,"map_or(!half_written(name.rsplit('/').next().unwrap_or(name)), |old|","map_or(true, |old|",S3),
]
scratch,here=os.path.abspath(sys.argv[1]),os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__)))); wt=scratch+"/wt"
git=lambda *a: subprocess.run(["git",*a],check=True,capture_output=True,text=True).stdout.strip()
head=git("-C",here,"rev-parse","HEAD")
for b in BUGS:
    n=open(here+"/"+b[1]).read().count(b[2])
    if n!=1: print("PLACE",n,b[0])
if len(sys.argv)>2 and sys.argv[2]=="places": sys.exit()
if os.path.isdir(wt): git("-C",wt,"checkout","-q","-f","--detach",head)
else: git("-C",here,"worktree","add","--detach",wt,head)
env=dict(os.environ,CARGO_TARGET_DIR=scratch+"/target",CARGO_INCREMENTAL="1",CARGO_PROFILE_RELEASE_OPT_LEVEL="1",CARGO_PROFILE_RELEASE_LTO="off",CARGO_PROFILE_RELEASE_CODEGEN_UNITS="64",PACK_TESTS="require")
def tests(w):
    f="test-next-format" if w[0]=="magpiedb" else "magpiedb/test-next-format"
    try: r=subprocess.run(["cargo","test","--release","--no-fail-fast","-p",w[0],"--features",f,*w[1],"--","--test-threads=2",*w[2]],cwd=wt,env=env,capture_output=True,text=True,timeout=900)
    except subprocess.TimeoutExpired: return ["(no end after 15 minutes)"]
    out=r.stdout+r.stderr
    if "could not compile" in out: return ["BUILD FAILED "+"; ".join(l for l in out.splitlines() if l.startswith("error"))[:400]]
    return sorted(set(re.findall(r"^    ([\w:]+)$",out,re.M))) or (["(process ended)"] if r.returncode else [])
rows=[]
only=[int(x) for x in sys.argv[2:]]
if not only:
    for w in (C5,C4,CK,S3): print("unchanged",w,tests(w),flush=True)
for i,(name,path,old,new,w) in enumerate(BUGS,1):
    if only and i not in only: continue
    full=wt+"/"+path; src=open(full).read(); open(full,"w").write(src.replace(old,new,1))
    fails=tests(w); open(full,"w").write(src)
    rows.append({"bug":i,"name":name,"file":path,"tests_that_fail":fails}); print(json.dumps(rows[-1]),flush=True)
    json.dump({"commit":head,"bugs":rows},open(scratch+"/planted-%s.json"%("all" if not only else "-".join(map(str,only))),"w"),indent=1)
