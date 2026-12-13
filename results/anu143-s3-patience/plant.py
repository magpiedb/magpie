import sys
W,S='crates/s3/src/wire.rs','crates/s3/src/lib.rs'
P={
 # one wait of 2 s for every try: a service that takes 3 s never answers
 'one-wait':(W,'let wait = WAITS[unanswered.min(WAITS.len() - 1)];','let wait = WAITS[0.min(unanswered)];'),
 # every request is small: a part of a big file is cut
 'all-small':(W,'if bytes <= SMALL_BYTES {','if bytes <= u64::MAX {'),
 # the wait is for the whole answer
 'whole-answer':(W,'while let Some(piece) = timeout(wait, pieces.try_next()).await.map_err(no_answer)?? {','let t0 = tokio::time::Instant::now();\n        while let Some(piece) = tokio::time::timeout_at(t0 + wait, pieces.try_next()).await.map_err(no_answer)?? {'),
 # our own tries on top of those of the client, for a 503 too
 'storm':(S,'Err(f) if f.unclear && tries','Err(f) if (f.unclear || f.status == Some(503)) && tries'),
 # a 409 is another writer's claim
 'no-409':('crates/s3/src/redact.rs','(None, status == Some(409));','(None, false);'),
 # a create that replaces: a late one writes over the claim
 'replace':(S,'PutMode::Overwrite } else { PutMode::Create };','PutMode::Overwrite } else { PutMode::Overwrite };'),
 # no answer = made
 'believe':('crates/s3/src/writer.rs','        (_, Some(e)) => Err(e),\n','        (_, Some(_)) => Ok(true),\n'),
 # a taken number is always another writer's
 'not-own':('crates/s3/src/writer.rs','(Ok(Some(stored)), _) => Ok(stored.same_publication(claim)),','(Ok(Some(_)), _) => Ok(false),'),
 # the pool for the second try
 'same-pool':(W,'let client = if unanswered == 0 { &self.inner } else { &self.fresh };','let client = &self.inner;'),
 # part 2
 'memory-resets':('crates/server/src/lib.rs','Admission::with_places(self.admission.running, self.admission.waiting, bytes)','Admission::new(bytes)'),
 'places-reset':('crates/server/src/lib.rs','Admission::with_places(running, waiting, u64::from(self.admission.memory_kib) * 1024)','Admission::with_places(running, waiting, INGEST_MEMORY)'),
 'old-text':('crates/server/src/lib.rs','self.running, self.waiting)','INGEST_SLOTS, INGEST_QUEUE)'),
}
Q={
 # no second try, and a lost answer counts as made
 'believe':[(S,'Err(f) if f.unclear && tries','Err(f) if false && f.unclear && tries'),(S,'        match made {\n','        match made {\n            Err(f) if f.unclear && f.status.is_none() => Ok(true),\n')],
 # a manifest replaces the one under its number
 'replace-manifest':[(S,'plant("no-if-none-match") && what == "PUT manifest"','what == "PUT manifest"')],
 # every request has the waits of a small one, the parts of a big file too
 'all-small':[(W,'Err(_) => self.inner.execute(req).await,','Err(_) => UNANSWERED.scope(Cell::new(0), self.small(req, 0)).await,')],
 # no new connection after a lost answer
 'same-pool':[P['same-pool']],
}
for f,a,b in Q.get(sys.argv[1]) or [P[sys.argv[1]]]:
    s=open(f).read(); assert s.count(a)==1,(sys.argv[1],s.count(a)); open(f,'w').write(s.replace(a,b))
