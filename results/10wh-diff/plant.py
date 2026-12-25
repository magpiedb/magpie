import sys,shutil
R='/home/user/wt/diff/crates/core/src/'; W='/tmp/hunt/agents/fixdiff/'
if sys.argv[1]=='back':
    for f in('diff','export'): shutil.copy(W+f+'.rs.good',R+f+'.rs')
    sys.exit()
for f in('diff','export'): shutil.copy(R+f+'.rs',W+f+'.rs.good')
def ed(f,*rs):
    s=open(R+f).read()
    for a,b in rs:
        assert s.count(a)==1,(a,s.count(a)); s=s.replace(a,b)
    open(R+f,'w').write(s)
ed('diff.rs',("            let span = spans.span(&places[i])?;","            let span = if crate::export::plant(1) { self.get_span(trace_id, &hits[i].id)?.unwrap() } else { spans.span(&places[i])? };"),
 ("        for (i, done) in done.into_iter().enumerate() {\n            if bytes >= budget {","        for (i, done) in done.into_iter().enumerate() {\n            if bytes >= budget || (crate::export::plant(4) && done.is_none()) {"))
ed('export.rs',("                    if t == *at {","                    if t == *at && !(plant(2) && !places.is_empty()) {"),
 (".filter(|_| !seg.is_deleted(doc))",".filter(|_| plant(3) || !seg.is_deleted(doc))"),
 ("                    false => Some(ids","                    false if plant(5) => None,\n                    false => Some(ids"),
 ("self.doc(i % OPEN_READERS, *a)","self.doc(if plant(6) { 0 } else { i % OPEN_READERS }, *a)"),
 ("                    if t > *at {","                    if t > *at && !plant(7) {"),
 ("/// The readers of stored spans that","pub(crate) fn plant(n: u32) -> bool {\n    std::env::var(\"PLANT\").is_ok_and(|v| v == n.to_string())\n}\n\n/// The readers of stored spans that"))
