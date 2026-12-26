# Made-up agent runs, one JSON span per line: python3 gen.py <short|loops|long|mixed>
#   short: 600 runs of 4 to 14 turns (9 to 29 spans); the words are in one tool result of every second run.
#   loops: 60 runs of 40 turns; every model call carries the conversation, so the words match in every later step.
#   long:  as loops, with one run of 2,000 turns.
#   mixed: 300 short runs for the check of the row text: words, tags, users, errors, two spans with one start.
import json, random, sys, time

kind = sys.argv[1]
R = random.Random(7)
W = [''.join(R.choices('etaoinshrdlucmfwyp', k=R.randint(3, 9))) for _ in range(4000)]
now = int(time.time() * 1000)


def tx(n):
    return ' '.join(R.choices(W, k=n))


def w(**k):
    print(json.dumps(k))


if kind == 'short':
    for t in range(600):
        at = now - (600 - t) * 36_000
        b = dict(traceId=f'{t + 1:032x}', service=f's{t % 3}', userId=f'u{t % 40}', sessionId=f'se{t // 30}')
        q, n = tx(80), R.randint(4, 14)
        conv = 'system: ' + tx(300) + '\nuser: ' + q
        w(**b, spanId='r', name='support-agent', kind='agent_run', startedAt=at, endedAt=at + n * 900, input=q, output=tx(80))
        for i in range(n):
            a = tx(60)
            w(**b, spanId=f'm{i}', parentSpanId='r', name='chat', kind='model_generation', model=['model-a', 'model-b'][t % 2], startedAt=at + i * 900, endedAt=at + i * 900 + 500, input=conv, output=a)
            res = tx(400) + (' chargeback dispute ' if t % 2 == 0 and i == 1 else ' ') + tx(100)
            w(**b, spanId=f't{i}', parentSpanId='r', name='lookup', kind='tool_call', startedAt=at + i * 900 + 500, endedAt=at + i * 900 + 800, input=tx(5), output=res)
            conv += '\nassistant: ' + a + '\ntool: ' + res[:300]
elif kind in ('loops', 'long'):
    for t in range(60):
        at = now - (60 - t) * 600_000
        b = dict(traceId=f'{t + 1:032x}')
        q, n = tx(60), 2000 if kind == 'long' and t == 40 else 40
        w(**b, spanId='r', name='agent', kind='agent_run', startedAt=at, endedAt=at + n * 20, input=q, output=tx(60))
        conv = q
        for i in range(n):
            w(**b, spanId=f'm{i}', parentSpanId='r', name='chat', kind='model_generation', model='model-a', startedAt=at + i * 20, endedAt=at + i * 20 + 9, input=conv[-6000:] + (' tool: chargeback dispute' if i else ''), output=tx(20))
            res = tx(60) + (' chargeback dispute ' if i == 0 else '')
            w(**b, spanId=f't{i}', parentSpanId='r', name='lookup', kind='tool_call', startedAt=at + i * 20 + 10, endedAt=at + i * 20 + 15, input='{}', output=res)
            conv += '\n' + res
else:
    V = ['refund', 'refunds', 'refused', 'policy', 'kettle', 'gpt-4', 'gpt', 'Müller', 'chargeback', 'dispute', 'window', 'unfunded']
    for t in range(300):
        at = now - (300 - t) * 60_000
        b = dict(traceId=f'{t + 1:032x}', userId=f'u{t % 5}', service=f's{t % 3}', environment='prod', tags=[f'g{t % 4}'])
        w(**b, spanId='r', name=f'run {t % 7}', kind='agent_run', startedAt=at, endedAt=at + 9000, input=tx(20) + (' ' + R.choice(V) if t % 6 == 0 else ''), output=tx(400))
        for i in range(R.randint(1, 60)):
            near = ' '.join(R.sample(V, R.randint(1, 4))) if R.random() < 0.15 else ''
            text = tx(R.randint(3, 90)) + ' ' + near + ' ' + tx(R.randint(0, 90))
            e = dict(error='step failed') if R.random() < 0.03 else {}
            # Every second step starts with the step before it: a tie of the order.
            w(**b, spanId=f'{R.randrange(16**8):08x}', parentSpanId='r', name=R.choice(['chat', 'lookup', 'guard']), kind=R.choice(['tool_call', 'model_generation']), model='model-a', startedAt=at + i // 2 * 10, endedAt=at + i // 2 * 10 + 5, **(dict(input=text) if i % 3 else dict(input='{}', output=text)), **e)
