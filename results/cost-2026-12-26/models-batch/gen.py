# python3 gen.py <out.ndjson>: made-up spans (24,400 traces, synthetic words, a fixed seed; times end now).
# Session `big`: the newest 500 traces, 6 models. `mid`: 200 traces, 25 models (the most a batch takes).
# `many`: 200 traces, a model each (too many: one request per row).
import json, random, sys, time
r = random.Random(1); now = int(time.time() * 1000); N = 24000
MODELS = ['gpt-4o', 'gpt-4o-mini', 'claude-sonnet', 'claude-haiku', 'gemini-pro', 'llama-70b']
WORDS = 'order refund policy customer ship return card email question answer invoice total check status agent tool'.split()
text = lambda n: ' '.join(r.choice(WORDS) for _ in range(n))
with open(sys.argv[1], 'w') as out:
    def trace(t, at, models, session=None):
        dur = r.randrange(500, 60000)
        c = dict(traceId=t, service='support', environment='prod', userId=f'u{r.randrange(50)}', status='ok')
        if session: c['sessionId'] = session
        out.write(json.dumps(dict(c, spanId='r', name='invoke_agent', kind='agent_run', startedAt=at, endedAt=at + dur, input=text(60), output=text(60))) + '\n')
        for j, m in enumerate(models):
            out.write(json.dumps(dict(c, spanId=f's{j}', parentSpanId='r', name='chat', kind='model_generation', startedAt=at + 10 + j, endedAt=at + dur - 5,
                                      input=text(80), output=text(40), inputTokens=300, outputTokens=50, cost=.001, **({'model': m} if m else {}))) + '\n')
    for i in range(200):
        trace(f'mid{i:03d}', now - 9 * 3600_000 + i, [f'mid-{i % 25:02d}', f'mid-{(i + 7) % 25:02d}'], 'mid')
        trace(f'many{i:03d}', now - 8 * 3600_000 + i, [f'many-{i:03d}'], 'many')
    for i in range(N):
        # 1 to 6 calls of 1 to 3 models (so counts differ and tie); every 9th trace has no model.
        ms = r.sample(MODELS, r.choice([1, 1, 1, 2, 3]))
        trace(f't{i:06d}', now - 6 * 3600_000 + i * (6 * 3600_000 - 60_000) // N, [None] if i % 9 == 0 else ms + r.choices(ms, k=r.randrange(4)), 'big' if i >= N - 500 else None)
