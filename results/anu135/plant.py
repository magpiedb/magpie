# Plants one bug at a time in the code of "why?", runs the tests that should see it, and puts the file back.
# usage: plant.py core|server [a part of a name, or k/n for one part of the list]   (writes out/mutate-*.txt)
import subprocess, sys, time, os, re
R=(os.environ.get('MUT_ROOT') or os.getcwd())+'/'
OUT=os.environ.get('OUT') or '/tmp'
W,RD,MI,SC,SV='crates/core/src/why.rs','crates/core/src/why/read.rs','crates/core/src/why/mine.rs','crates/core/src/why/score.rs','crates/server/src/why.rs'
T='--test why'
CORE=[
 ('inside a fact is dropped (the old rule)',W,'        } else if expected < 3.0 {\n            None\n','        } else if expected < 3.0 {\n            Some(false)\n',T,'a_'),
 ('the edge of a text is shown',W,'                    Edge::Edge => self.edges += 1,','                    Edge::Edge => continue,',T,'release'),
 ('no cut at the first failure',W,'|r| cut && runs[r].a)','|r| false && cut && runs[r].a)',T,'fail'),
 ('later outputs are kept',RD,'r.start <= at && !r.err && r.end.is_some_and(|e| e <= at)','r.start <= at',T,'fail'),
 ('the first failure by its start',RD,'(self.end.unwrap_or(self.start), self.start)','(self.start, self.start)',T,'fail'),
 ('nothingElse is always true',W,'out.nothing_else = out.not_looked_at.is_empty();','out.nothing_else = true;',T,''),
 ('another sample each time',W,'let h = read::fold(n ^ 0x2545_F491_4F6C_DD1D, 0x9E37_79B9_7F4A_7C15);','let h = read::fold(n ^ std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos() as u64, 0x9E37_79B9_7F4A_7C15);',T,'sample'),
 ('the bar is lower by 6 nats',SC,'let t = (asked as f64 / self.alpha).ln();','let t = (asked as f64 / self.alpha).ln() - 6.0;',T,'no_story'),
 ('nothing is compared inside strata',MI,'for (i, (what, s)) in self.strata.iter().enumerate() {','for (i, (what, s)) in self.strata.iter().enumerate().take(0) {',T,'no_story'),
 ('the sample is not counted again',W,'if let Some([x, y]) = recount.of(fact, &c.bits, errors)? {','if let Some([x, y]) = recount.of(fact, &c.bits, errors)?.filter(|_| false) {',T,'sample'),
 ('the recount does not cut',W,'let cuts = if self.cut && !errors { Some(self.cuts()?) } else { None };','let cuts = if false && !errors { Some(self.cuts()?) } else { None };',T,''),
 ('the sample is not said',W,'out.not_looked_at.push(format!("A sample was read, not every run. {}", out.sample));','',T,'sample'),
 ('deleted spans are read',RD,'if alive.is_some_and(|x| !x.is_alive(doc)) {','if false && alive.is_some_and(|x| !x.is_alive(doc)) {',T,''),
 ('a run of both groups counts in both',W,'if self.skip.as_ref().is_some_and(|s| s.contains(n)) {','if false && self.skip.as_ref().is_some_and(|s| s.contains(n)) {',T,'groups_by'),
 ('b never has failed runs',W,'has_error: mostly_failed.then_some(false),','has_error: Some(false),',T,'groups_by'),
 ('a pair needs not say more than each',MI,'if [i, j].iter().any(|&p| bound(x, k, k as f64 * x_of[p] as f64 / pool[p].k as f64) < bar) {','if false {',T,''),
 ('phrases are lost at a cut',RD,'    let end = reach(t, to);'.strip(),'let end = reach(t, to).map(|_| to);',T,''),
 ('split loses the words after the part',RD,'            if after > 2 {','            if after > 0 {',T+' --lib','parts_of_a_text'),
 ('a long run is not said',W,'            if g.long > 0 {','            if false && g.long > 0 {',T,'bound'),
 ('an order counts steps at one moment',MI,'x.0 != i && first < x.2','x.0 != i && first <= x.2',T,'order'),
 ('the result of any tool counts',MI,'Some(Class::Tool(_)) => [Some(OUTPUT), Some(field)],','Some(Class::Tool(_)) => [Some(OUTPUT), Some(ERROR + 1)],',T,'tool'),
]
CORE+=[
 ('b is only the time up to the last failed run',W,'let (from, to) = time_range(&q.a.filter);','let (from, _) = time_range(&q.a.filter);\n                let to = { let docs = self.find_traces(&crate::TraceQuery { filter: q.a.filter.clone(), limit: 1, ..Default::default() })?; docs.traces.first().map(|t| t.started_at + 1) };',T,'last_failure'),
 ('a loop is compared among runs of one length',MI,'loops.get(name)','loops.get(name).filter(|_| false)',T,'again_and_again'),
 ('any input of a first step is of the user',RD,'&& !others && (user || !call)','',T+' --lib','what_a_user_wrote'),
 ('what a user wrote again as a new fact',W,'if len > 1 || wide.is_some() || both * 10 >= c.k * 9 {','if len > 1 || both * 10 >= c.k * 9 {',T,'release'),
 ('a text goes over its line',W,'let block = phrases.map_or(block, |f| self.lines(t, text, block, (p, p + *len as usize), f));','',T,'lines'),
 ('good runs are called failed',W,'let [an, bn] = names(q, &a, &b);','let [bn, an] = names(q, &a, &b);',T,'names'),
 ('who wrote is not said',W,'(self.names[*field as usize] == mine::BY_USER).then_some("user")','None::<&str>',T,'user'),
 ('a fact is inside one with as many runs',W,'|| within && s.k * 10 > c.k * 9','',T,'nearly_the_same'),
 ('each limit of a measure is a fact',W,'s.whats.iter().all(|w| c.whats.iter().any(|x| w.same_measure(x)))','false',T,'one_measure'),
 ('only the first notes are used',MI,'        while next.load(Relaxed) < tasks.len() {','        while next.load(Relaxed) == 0 {',T+' --lib','small_room'),
 ('only the first parts are looked at',MI,"for pass in 0..passes {","for pass in 0..1 {",T+' --lib','small_room'),
 ('a limit with a word is a new fact',MI,'(What::Both(x, y), _) => x.same_measure(other) || y.same_measure(other),','',T,'one_measure'),
 # The fixes after the review (D584 to D588).
 ('a difference next to a release is hidden',W,'Beside::CannotTell => ask.push(i),','Beside::CannotTell => {\n                        self.along += 1;\n                        continue \'sets;\n                    }',T,'release'),
 ('next to a fact the share itself is enough',W,'let least = if seen == examples.len() { free as f64 / seen as f64 } else { score::at_least(free, seen) };','let least = free as f64 / seen as f64;',T,''),
 ('a common word next to a fact is new at once',W,'if len > 1 || wide.is_some() || both * 10 >= c.k * 9 {','if len > 1 || wide.is_some() {',T,'release'),
 ('what comes only with a fact is not said',W,'if teller.along > 0 {','if false && teller.along > 0 {',T,'only_goes'),
 ('what only goes with a fact is shown',W,'Beside::Less if !within => {','Beside::Less if false && !within => {',T,'a_fact'),
 ('two facts together are not asked',W,'if next_to > 1 && matches!','if next_to > 100 && matches!',T,'only_goes'),
 ('a purer thing does not go first',W,'if !std::mem::replace(&mut waited[at], true) {','if false && !std::mem::replace(&mut waited[at], true) {',T,'different'),
 ('a text waits for a word of it',W,'pure[i] > pure[at] && !text(s, t)','pure[i] > pure[at]',T,'different'),
 ('a word that one more run has goes before the text',W,'let long = text(t, s) && t.k - t.x <= s.k - s.x;','let long = false;',T,''),
 ('a word is shown together with a word of the release',W,'if let Some(i) = self.alone(s, &single, &mut chosen)? {','if let Some(i) = self.alone(s, &single, &mut chosen)?.filter(|_| false) {',T,'different'),
 ('two words of the release are a fact',W,'if a && (b || single.contains(&**y)) || b && single.contains(&**x) {','if a && !b && single.contains(&**y) || b && !a && single.contains(&**x) {',T,'different'),
 ('a sign inside a fact is not said',W,'self.unsure += u64::from(sure >= SOME_SIGN);','self.unsure += 0 * u64::from(sure >= SOME_SIGN);',T,'sign'),
 ('the runs that were read whole are lost',W,'done = if done == 0 { run(&rows[read]) } else { done };','',T,'sample'),
 ('a common word needs no proof of its own',W,'const ALONE: f64 = 11.5;','const ALONE: f64 = 0.0;',T,'release'),
 ('what a step asks for is a fact',W,'.chain(crate::steps::filters(&g.steps)).for_each(|f| of_span(f, &mut out));','.for_each(|f| of_span(f, &mut out));',T,'groups_by'),
 ('the value that A asks for is a fact',W,'What::Value { key } if asked.contains(key)','What::Value { key } if false && asked.contains(key)',T,''),
]
SERVER=[
 ('no places',SV,'const WAITING: usize = 3;','const WAITING: usize = 300;','--test why','many'),
 ('a question goes on when its client is gone',SV,'self.0.store(true, Ordering::Relaxed);','',"--test why",'goes_away'),
 ('the memory of the server is not used',SV,'memory_bytes: (srv.why_memory / 5 * 4) as usize,','',"--test why",'small_memory'),
 ('the memory is all of the machine',SV,'(t / 4).clamp(','t.clamp(',"--lib",'why'),
]
which=CORE if sys.argv[1]=='core' else SERVER
only=[a for a in sys.argv[2:] if '/' not in a]
lane=[a for a in sys.argv[2:] if '/' in a]
if lane: k,n=map(int,lane[0].split('/')); which=which[k::n]
pkg='magpiedb' if sys.argv[1]=='core' else 'magpie-server'
out=open(f'{OUT}/mutate-{sys.argv[1]}'+(lane[0].replace('/','of') if lane else '')+'.txt','w')
for name,f,old,new,tests,flt in which:
    if only and not any(o in name for o in only): continue
    p=R+f; s=open(p).read()
    if s.count(old)!=1: print(name,'| PATTERN',s.count(old),file=out,flush=True); continue
    t=time.time()
    try:
        open(p,'w').write(s.replace(old,new))
        r=subprocess.run(f'cargo test --release -p {pkg} {tests} -- --test-threads=4 {flt}',shell=True,cwd=R,capture_output=True,text=True)
    finally:
        open(p,'w').write(s)
    o=r.stdout+r.stderr
    failed=sorted(set(re.findall(r'^test (\S+) \.\.\. FAILED',o,re.M)))
    ran=sum(int(x) for x in re.findall(r'test result: \w+\. (\d+) passed',o))
    v='COMPILE ERROR' if 'could not compile' in o else ('CAUGHT by '+', '.join(failed) if failed else f'NOT CAUGHT ({ran} passed)')
    print(f'{name} | {v} | {time.time()-t:.0f}s',file=out,flush=True)
    if 'COMPILE' in v: print(o[-1500:],file=out,flush=True)
