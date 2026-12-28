"""The planted bugs of gate 6b of the tight pack: search in a store with packs (ANU-157;
crates/core/docs/agent-pack-store-search.md).

    python3 results/pack-gate6b/plant.py <scratch folder> [a part of a name ..]

It makes a worktree of HEAD in the scratch folder, with a target folder of its own (docs/agents/lessons.md: never
plant in the tree you work in, and two checkouts never share a target folder). There it plants one bug at a time,
runs the tests of the gate in a release build of the test format, every test to its end, and says which tests fail
(`--test pack_store_search --test pack_store_search_l1`, with 4 seeds of the random test; other test files: `PLANT_TESTS=a,b`). A bug
that no test catches is NOT CAUGHT. It writes planted.json next to this file: with no name every bug, with names the
rows of those bugs in place of their old ones. First it runs the tests on the unchanged copy: they must all pass.
"""
import subprocess, sys, re, json, os
A='crates/core/src/packs/ask.rs'; Q='crates/core/src/query.rs'; D='crates/core/src/store/delete.rs'; G='crates/core/src/group.rs'
E='crates/core/src/export.rs'; SA='crates/core/src/score_agg.rs'; C='crates/core/src/contracts.rs'; W='crates/core/src/why.rs'
T='crates/core/src/query/trace_numbers.rs'; ST='crates/core/src/steps.rs'
NONE='&crate::packs::At::alone(&spans)'
bugs=[
 # query.rs: the two answers of a filter
 ("a filter with a text asks no pack", Q, "        if !at.has_packs() || !has_text(fl) {", "        if true {"),
 ("a text below `and`, `or` or `not` is not seen as a text", Q, "    fl.text.is_some() || fl.and.iter().chain(fl.or.iter().flatten()).chain(fl.not.as_deref()).any(has_text)", "    fl.text.is_some()"),
 ("the conditions on facts of the levels below the first are not built", Q, "        for c in fl.and.iter().chain(fl.or.iter().flatten()).chain(fl.not.as_deref()) {\n            self.pack_facts(c, out)?;\n        }", ""),
 ("the packs get the filter with no `not`", Q, "crate::packs::PackRows::new(at, self.fields, fl, facts)?", "crate::packs::PackRows::new(at, self.fields, &Filter { not: None, ..fl.clone() }, facts)?"),
 ("the packs get the filter with no time range", Q, "crate::packs::PackRows::new(at, self.fields, fl, facts)?", "crate::packs::PackRows::new(at, self.fields, &Filter { from: None, to: None, ..fl.clone() }, facts)?"),
 # packs/ask.rs: the glue
 ("the live query answers for packed documents too", A, "vec![Box::new(Unpacked(live)), Box::new(rows)]", "vec![live, Box::new(rows)]"),
 ("a deleted document keeps its row alive", A, "                if seg.is_deleted(doc) {\n                    continue;\n                }\n                let i = set.place(ids.first(doc))?;\n                let open", "                let i = set.place(ids.first(doc))?;\n                let open"),
 ("every row of a pack is dead", A, "                    dead.minus(&live);", ""),
 ("the last pack is not asked", A, "            let Some(&i) = order.get(next.fetch_add(1, Relaxed)) else { break };", "            let Some(&i) = order.get(next.fetch_add(1, Relaxed)).filter(|i| **i + 1 < set.packs.len() || set.packs.len() == 1) else { break };\n            let _ = &live;"),
 ("the answer of a pack is kept in the place of its turn, not of the pack", A, "            got.lock().unwrap_or_else(|e| e.into_inner())[i] = Some(r);", "            let turn = order.iter().position(|o| *o == i).map_or(i, |t| { let mut sorted = order.clone(); sorted.sort_unstable(); sorted[t] });\n            got.lock().unwrap_or_else(|e| e.into_inner())[turn] = Some(r);"),
 ("a pack that fails counts as a pack with no row", A, "                (Some(Err(e)), _) => return Err(through(e)),", "                (Some(Err(_)), _) => None,"),
 ("the rows of a condition on facts are those of the pack before", A, "        all.get(pack).and_then(|b| b.clone())", "        all.get(pack.saturating_sub(1)).and_then(|b| b.clone()).filter(|b| self.live.packs[pack].as_ref().is_some_and(|p| p.dead.0.len() == b.0.len())).or_else(|| all.get(pack).and_then(|b| b.clone()))"),
 ("a condition on facts takes the rows of deleted documents too, and of every document", A, "                if let (Some(row), false) = (rows.first(doc), seg.is_deleted(doc)) {", "                if let (Some(row), false) = (rows.first(doc), false) {"),
 ("the start of a row is the start of the row before", A, "        starts.get(row).copied().flatten()", "        starts.get(row.saturating_sub(1)).copied().flatten().or(Some(0))"),
 ("the start of a row is 0", A, "                    *slot = starts.first(doc);", "                    *slot = starts.first(doc).map(|_| 0);"),
 ("a document is found by its row in the first pack of the commit", A, "            if self.found.rows[i].as_ref()", "            if self.found.rows[i.min(0)].as_ref()"),
 ("a document is found by the row after its own", A, "is_some_and(|b| (row as usize) < b.0.len() * 64 && b.has(row as usize))", "is_some_and(|b| (row as usize + 1) < b.0.len() * 64 && b.has(row as usize + 1))"),
 # the callers: each with no packs
 ("count: the filter is built with no packs", Q, "        Ok(s.search(&*self.build(&At::new(&s, &packs), filter)?, &Count)? as u64)", "        let _ = &packs;\n        Ok(s.search(&*self.build(&At::alone(&s), filter)?, &Count)? as u64)"),
 ("search_query: the filter is built with no packs", Q, "        let query = self.build(&At::new(&s, &packs), &q.filter)?;", "        let query = self.build(&At::alone(&s), &q.filter)?;"),
 ("find_traces: the filter is built with no packs", Q, "self.trace_match(tq, &At::new(&spans, &packs), &spans, &s)?", "self.trace_match(tq, &At::alone(&spans), &spans, &s)?"),
 ("TraceReader: the filter is built with no packs", T, "        let at = crate::packs::At::new(&spans, &packs);", "        let at = crate::packs::At::alone(&spans);\n        let _ = &packs;"),
 ("the sums: the filter is built with no packs", G, "    let at = crate::packs::At::new(&s, &packs);", "    let at = crate::packs::At::alone(&s);\n    let _ = &packs;"),
 ("the export: the filter is built with no packs", E, "self.build(&crate::packs::At::new(&s, &packs), &q.filter)?", "self.build(&crate::packs::At::alone(&s), &q.filter)?"),
 ("scores by a filter: the filter is built with no packs", SA, "        let at = crate::packs::At::new(&spans, &packs);", "        let at = crate::packs::At::alone(&spans);\n        let _ = &packs;"),
 ("check_contract: the filters are built with no packs", C, "        Ok(self.run_contract(&At::new(&spans, &packs), &spans, &s, c, None, &HashSet::new())?.report)", "        let _ = &packs;\n        Ok(self.run_contract(&At::alone(&spans), &spans, &s, c, None, &HashSet::new())?.report)"),
 ("why: the groups are built with no packs", W, "        let at = crate::packs::At::new(&spans, &packs);\n        let packed", "        let at = crate::packs::At::alone(&spans);\n        let packed"),
 ("why counts a word of a text with the index, also with packs", W, "                if self.packed && field != fs.error {", "                if false && self.packed && field != fs.error {"),
 ("check_contracts: the filters are built with no packs", C, "        cs.iter().map(|c| Ok(self.run_contract(&At::new(&spans, &packs), &spans, &s, c, None, &HashSet::new())?.report)).collect()", "        let _ = &packs;\n        cs.iter().map(|c| Ok(self.run_contract(&At::alone(&spans), &spans, &s, c, None, &HashSet::new())?.report)).collect()"),
 ("verify_contract: the filters of the run are built with no packs", C, "        let mut run = self.run_contract(&At::new(&spans, &packs), &spans, &s, &v.contract, v.held_out.as_ref(), &ids)?;", "        let mut run = self.run_contract(&At::alone(&spans), &spans, &s, &v.contract, v.held_out.as_ref(), &ids)?;"),
 ("verify_contract: the population is built with no packs", C, "self.population(&At::new(&spans, &packs), &spans, &s, &v.contract,", "self.population(&At::alone(&spans), &spans, &s, &v.contract,"),
 ("a query with a text runs on another snapshot with the rows of its own", A, "        if !self.at.0.spans.segment_readers().iter().any(|s| s.segment_id() == seg.segment_id() && s.delete_opstamp() == seg.delete_opstamp()) {", "        if false {", ['--lib', 'packs::']),
 ("the delete by a filter: the filter is built with no packs", D, "DeleteTraces::Filter(tf) => match self.joined(&At::new(&spans, &packs), &spans, &ts, tf)? {", "DeleteTraces::Filter(tf) => match self.joined(&At::alone(&spans), &spans, &ts, tf)? {"),
 ("the steps of a trace list: the rows of a step are built with no packs", ST, "self.run(spans, &*self.build(at, &st.span)?, &c, true)?", "self.run(spans, &*self.build(&At::alone(spans), &st.span)?, &c, true)?"),
 ("no row of a pack is dead", A, "                    dead.minus(&live);", "                    dead.clear();"),
]
TESTS=os.environ.get('PLANT_TESTS','pack_store_search,pack_store_search_l1').split(',')
def main():
    here=os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
    scratch=os.path.abspath(sys.argv[1]); names=sys.argv[2:]
    wt=os.path.join(scratch,'wt'); os.makedirs(scratch,exist_ok=True)
    if not os.path.isdir(wt):
        subprocess.run(['git','-C',here,'worktree','add','--detach',wt,'HEAD'],check=True,stdout=subprocess.DEVNULL)
    else:
        head=subprocess.run(['git','-C',here,'rev-parse','HEAD'],capture_output=True,text=True).stdout.strip()
        subprocess.run(['git','-C',wt,'checkout','-q','--detach',head],check=True)
        subprocess.run(['git','-C',wt,'checkout','-q','--','.'],check=True)
    env=dict(os.environ,CARGO_TARGET_DIR=os.path.join(scratch,'target'),PACK_STORE_SEARCH_SEEDS=os.environ.get('PACK_STORE_SEARCH_SEEDS','0..4'))
    def run(only=None):
        # `only`: the bug has a test of its own in the library (its fifth part: the words for cargo).
        which=[only[0]] if only else [x for t in TESTS for x in ('--test',t)]
        cmd=['cargo','test','--release','--no-fail-fast','-p','magpiedb','--features','test-next-format']+which+['--']+(only[1:] if only else [])+['--test-threads=4']
        r=subprocess.run(cmd,cwd=wt,env=env,capture_output=True,text=True)
        out=r.stdout+r.stderr
        if 'could not compile' in out:
            return None, out[-3000:]
        return sorted(set(re.findall(r'^test (\S+) \.\.\. FAILED',out,re.M))), ''
    commit=subprocess.run(['git','-C',wt,'rev-parse','--short','HEAD'],capture_output=True,text=True).stdout.strip()
    failed,err=run()
    if failed is None or failed:
        sys.exit(f'the unchanged copy does not pass: {failed} {err}')
    rows=[]
    for n,(name,path,old,new,*more) in enumerate(bugs,1):
        if names and not any(x in name for x in names):
            continue
        full=os.path.join(wt,path); src=open(full).read()
        if src.count(old)!=1:
            sys.exit(f'bug {n} ({name}): its place is there {src.count(old)} times in {path}')
        open(full,'w').write(src.replace(old,new))
        try:
            failed,err=run(more[0] if more else None)
        finally:
            open(full,'w').write(src)
        row={'bug':n,'name':name,'file':path,'tests':' '.join(more[0]) if more else ' '.join(TESTS),'caught':bool(failed),'tests_that_fail':failed if failed is not None else 'DOES NOT COMPILE'}
        if failed is None: row['compiler']=err
        rows.append(row); print(json.dumps(row),flush=True)
    out=os.path.join(os.path.dirname(os.path.abspath(__file__)),'planted.json')
    old=[]
    if names and os.path.exists(out):
        old=[r for r in json.load(open(out))['bugs'] if r['bug'] not in {x['bug'] for x in rows}]
    allrows=sorted(old+rows,key=lambda r:r['bug'])
    json.dump({'commit':commit,'command':'python3 results/pack-gate6b/plant.py <scratch folder>','seeds':env['PACK_STORE_SEARCH_SEEDS'],'tests':TESTS,'caught':sum(1 for r in allrows if r['caught']),'of':len(allrows),'bugs':allrows},open(out,'w'),indent=1)
    print(f"{sum(1 for r in allrows if r['caught'])} of {len(allrows)} caught")
main()
