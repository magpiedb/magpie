"""gen.py <minute|same> <traces> <first number>: traces of one span as JSON lines. `minute`: every start is random in ONE minute, so every
segment overlaps every other in time and the first window holds every trace. `same`: every trace starts at one time."""
import json, random, sys

mode, n, first = sys.argv[1], int(sys.argv[2]), int(sys.argv[3])
r = random.Random(first)
for i in range(n):
    at = 1793000000000 + (r.randrange(60000) if mode == "minute" else 0)
    print(json.dumps({"traceId": "%032x" % r.getrandbits(128), "spanId": "s", "kind": "agent_run", "name": "run", "startedAt": at, "endedAt": at + r.randrange(9000), "inputTokens": r.randrange(1000), "outputTokens": 7, "cost": r.randrange(1000) * 1e-6, "status": "error" if r.random() < 0.02 else "ok"}))
