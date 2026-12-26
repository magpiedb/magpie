# Made-up agent runs, one JSON span per line: python3 gen.py <ids160k|ids160k-10|loops-ids|loops|worst>
#   ids160k:   10,000 runs of 16 spans, 40 ids that no other span has in 15 of them (6 million different words);
#              the words of the search are in one deep step of every second run.
#   ids160k-10: as ids160k, 10 ids (1.5 million different words).
#   loops-ids: 60 runs of 40 turns (81 spans); each model call carries the conversation, so the words match in every
#              later step; 40 ids in the output of each tool.
#   loops:     as loops-ids, with no ids: about 4,000 different words.
#   worst:     as loops, 99 turns (199 spans): two runs fill one shared search.
import json, random, sys, time

kind = sys.argv[1]
R = random.Random(7)
W = [''.join(R.choices('etaoinshrdlucmfwyp', k=R.randint(3, 9))) for _ in range(4000)]
now = int(time.time() * 1000)
tx = lambda n: ' '.join(R.choices(W, k=n))
ids = lambda n=40: ' '.join('%012x' % R.getrandbits(48) for _ in range(n))
w = lambda **k: print(json.dumps(k))

if kind.startswith('ids160k'):
    for t in range(10_000):
        at = now - (10_000 - t) * 2000
        b = dict(traceId=f'{R.getrandbits(128):032x}')
        w(**b, spanId='r', name='agent', kind='agent_run', startedAt=at, endedAt=at + 1600, input=tx(30), output=tx(30))
        for i in range(15):
            hit = ' chargeback dispute ' if t % 2 == 0 and i == 7 else ' '
            w(**b, spanId=f't{i}', parentSpanId='r', name='lookup', kind='tool_call' if i % 2 else 'model_generation', model='model-a', startedAt=at + i * 100, endedAt=at + i * 100 + 90, input=tx(20), output=tx(30) + hit + ids(10 if kind == 'ids160k-10' else 40) + ' ' + tx(20))
else:
    n = 99 if kind == 'worst' else 40
    for t in range(60):
        at = now - (60 - t) * 600_000
        b = dict(traceId=f'{t + 1:032x}')
        w(**b, spanId='r', name='agent', kind='agent_run', startedAt=at, endedAt=at + n * 20, input=tx(60), output=tx(60))
        conv = tx(60)
        for i in range(n):
            w(**b, spanId=f'm{i}', parentSpanId='r', name='chat', kind='model_generation', model='model-a', startedAt=at + i * 20, endedAt=at + i * 20 + 9, input=conv[-6000:] + (' tool: chargeback dispute' if i else ''), output=tx(20))
            w(**b, spanId=f't{i}', parentSpanId='r', name='lookup', kind='tool_call', startedAt=at + i * 20 + 10, endedAt=at + i * 20 + 15, input='{}', output=(ids() + ' ' + tx(20) if kind == 'loops-ids' else tx(60)) + (' chargeback dispute ' if i == 0 else ''))
            conv += '\n' + tx(60)
