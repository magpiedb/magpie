from measure import measure,w,json
# Separate controls. Fixed before these repeats. Keep every run.
with (w/'follow.jsonl').open('x') as f:
    for s in ('small','real-wildchat'):
        for k in ('word','word_trace','word_user','word_hour'):
            for i in (0,1):
                print(json.dumps(measure('serial',s,k,'newest50',i)),file=f,flush=True)
    for k in ('word_user','word_trace'):
        for pair in (('adaptive','base'),('base','adaptive'),('adaptive','base')):
            for b in pair:
                print(json.dumps(measure(b,'real-lmcache-new',k,'threaded_count',0)),file=f,flush=True)
