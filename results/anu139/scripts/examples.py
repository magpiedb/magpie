"""examples.py <query-examples.json of v0.1.0> <out folder>: its spans and scores as writes (w.jsonl), its read examples as questions (q.jsonl)."""
import json, sys
d = json.load(open(sys.argv[1])); R = "search searchPage count findTraces aggregate aggregateScores findSessions getSession getSessionScores getScores getTrace getSpan traceSpans".split()
open(sys.argv[2] + "/w.jsonl", "w").write("".join(json.dumps(x) + "\n" for x in ({"call": "upsert", "arg": d["spans"]}, {"call": "writeScores", "arg": d["scores"]}, {"call": "commit"})))
q = [{"call": e["call"], "arg": e["arg"]} for e in d["examples"] if e["call"] in R]
open(sys.argv[2] + "/q.jsonl", "w").write("".join(json.dumps(x) + "\n" for x in q)); print(len(q), "read examples")
