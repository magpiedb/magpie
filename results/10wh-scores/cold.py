# T=<the test binary score_joins> python3 cold.py <store> <score name> <user>   Reads of the disk of one call after a cold open.
# Every file of the store leaves the page cache first. The open of the store is in every number.
import os, resource, subprocess, sys
store, score, user = sys.argv[1:]
def forget():
    for d, _, names in os.walk(store):
        for n in names:
            f = os.open(os.path.join(d, n), os.O_RDONLY); os.fsync(f); os.posix_fadvise(f, 0, 0, os.POSIX_FADV_DONTNEED); os.close(f)
def run(case, way):
    forget()
    a = resource.getrusage(resource.RUSAGE_CHILDREN)
    out = subprocess.run([os.environ['T'], '--ignored', '--nocapture', 'count'], env={**os.environ, 'STORE': store, 'SCORE': score, 'USER': user, 'CASE': case, 'WAY': way, 'COLD': '1', 'N': '0'}, capture_output=True, text=True).stdout
    b = resource.getrusage(resource.RUSAGE_CHILDREN)
    assert 'answer' in out, out
    return b.ru_majflt - a.ru_majflt, (b.ru_inblock - a.ru_inblock) // 2
for case in ('plain', 'one-trace', 'one-user', 'sum-user', 'all'):
    for way in ('before', 'all', 'few', 'product'):
        r = sorted(run(case, way) for _ in range(3))
        print(f'{os.path.basename(store)} {case} {way}: faults that waited for the disk {[x[0] for x in r]}, KiB read {[x[1] for x in r]}', flush=True)
