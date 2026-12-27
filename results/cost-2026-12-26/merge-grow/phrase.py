#!/usr/bin/env python3
"""Why the phrase of queries.py takes longer: copies a large store, makes the spans of a steady load, and runs phrase.rs.
usage: phrase.py <store, not changed> <work folder on the same disk> <commits> <name=example built from phrase.rs> ..."""
import sys
from lib import *
store, work, commits = sys.argv[1], sys.argv[2], int(sys.argv[3])
load, rows = Load(20), []
for _ in range(commits):
    t = int(time.time() * 1000)
    rows.append([{'traceId': s['traceId'], 'spanId': s['spanId'], 'name': 'chat', 'kind': 'model_generation', 'startedAt': t + len(rows) * 500, 'input': s['attributes'][-2]['value']['stringValue'],
                  'output': s['attributes'][-1]['value']['stringValue']} for s in load.take(10)])
json.dump(rows, open(f'{work}/phrase.json', 'w'))
for name, binary in sides(sys.argv[4:]):
    d = f'{work}/phrase-{name}'
    copy_store(store, d)
    r = subprocess.run([binary, d, f'{work}/phrase.json', f'{WORDS[1]} {WORDS[0]}'], capture_output=True, text=True, check=True)
    print(json.dumps({'side': name, **json.loads(r.stdout)}), flush=True)
    sys.stderr.write(r.stderr)
    shutil.rmtree(d)
os.remove(f'{work}/phrase.json')
