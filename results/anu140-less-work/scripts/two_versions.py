"""Stores of the new code and of the published 0.1.0 (PyPI), in both directions: each version opens, reads, goes on
writing, merges, deletes and purges a store of the other one, and gives the same answers.

usage: two_versions.py <python with this build of magpiedb> <python with magpiedb 0.1.0> <a folder that can go>
The spans are chats of made-up words: every step holds all steps before it. Prints one line of JSON; exit code 1: not the same."""
import hashlib
import json
import os
import random
import shutil
import subprocess
import sys

CHATS, STEPS = 60, 12
T0 = 1_760_000_000_000
WORDS = [f"w{i}" for i in range(400)] + ["École", "e\u0301cole", "東京", "🙂ok", "שלום", "don't", "a-b", "x" * 30, "y" * 70, "\\nnext", "C:\\temp", "3.14"]
JOINS = [" "] * 12 + ["\n", ". ", "\nuser: ", "\\n", "\t", "…", " 🙂 ", ""]


def spans():
    """By step: one span of each chat. The same for every caller."""
    r = random.Random(140)
    system = " ".join(r.choice(WORDS) for _ in range(300))
    chats = [f"{system if c % 3 else ''}\nchat {c}: " for c in range(CHATS)]
    out = []
    for step in range(STEPS):
        row = []
        for c in range(CHATS):
            answer = "".join(r.choice(WORDS) + r.choice(JOINS) for _ in range(r.randrange(5, 120)))
            row.append({"traceId": f"run-{c}", "spanId": f"s{step}", "kind": "model_generation", "name": f"step {step % 4}", "startedAt": T0 + step * 60_000 + c,
                        "sessionId": f"session-{c % 7}", "userId": f"user-{c % 11}", "input": chats[c], "output": answer, "inputTokens": len(chats[c]) // 4})
            chats[c] += answer
        out.append(row)
    return out


def write(store, first, last):
    """The steps `first` to `last - 1`: the first three of them in one commit, then a commit for each 25 spans."""
    rows = spans()[first:last]
    one = [s for row in rows[:3] for s in row]
    store.write(one)
    store.commit()
    rest = [s for row in rows[3:] for s in row]
    for i in range(0, len(rest), 25):
        store.upsert(rest[i:i + 25])
        store.commit()


def ask(store):
    r = random.Random(7)
    rows = spans()
    out = []
    for i in range(500):
        step, c = r.randrange(1, STEPS), r.randrange(CHATS)
        text, before = rows[step][c]["input"], len(rows[step - 1][c]["input"])
        # A phrase over the place where the step before ended, or from any place.
        at = before if i % 3 else r.randrange(len(text) - 20)
        words = text[max(0, at - r.randrange(4, 30)):at + r.randrange(4, 30)].split()
        phrase = " ".join(words[1:-1])
        if phrase:
            out.append([phrase, store.count({"text": {"phrase": phrase}}), store.search({"filter": {"text": {"phrase": phrase}}, "limit": 20})])
    for w in WORDS[::9] + WORDS[-12:]:
        out.append([w, store.count({"text": {"words": w}}), store.find_traces({"anySpan": [{"text": {"words": w}}], "limit": 30})])
    out.append(store.aggregate({"groupBy": {"field": "userId"}, "metrics": ["inputTokens"]}))
    out.append([store.get_trace(f"run-{c}") for c in range(CHATS)])
    out.append([store.span_count(), store.trace_count()])
    return out


def child(what, path, *args):
    from magpiedb import Store
    with Store.open(path) as store:
        if what == "write":
            write(store, int(args[0]), int(args[1]))
        elif what == "delete":
            store.delete_user("user-3")
            store.delete_session("session-2")
            store.purge_deleted()
        answer = ask(store) if what == "ask" else store.segment_count()
    print(json.dumps(answer, sort_keys=True, ensure_ascii=True))


def main():
    new, old, work = sys.argv[1:4]
    work = os.path.join(work, "two-versions")
    shutil.rmtree(work, ignore_errors=True)
    os.makedirs(work)

    def call(python, *args):
        return json.loads(subprocess.run([python, os.path.abspath(__file__), "--child", *args], check=True, stdout=subprocess.PIPE, text=True, env={**os.environ, "PYTHONUTF8": "1"}).stdout)

    # Both can say 0.1.0: the library files must not be the same.
    look = "import hashlib, glob, magpiedb, importlib.metadata as m; print(m.version('magpiedb'), hashlib.sha256(open(glob.glob(magpiedb.__path__[0] + '/*.so')[0], 'rb').read()).hexdigest())"
    versions = {p: subprocess.run([p, "-c", look], check=True, stdout=subprocess.PIPE, text=True).stdout.split() for p in (new, old)}
    assert versions[old][0] == "0.1.0" and versions[old][1] != versions[new][1], versions
    name = {new: "new", old: "0.1.0"}
    report, answers = {}, {}
    # Who writes the first half, who the second one.
    for a, b in [(old, old), (new, new), (new, old), (old, new)]:
        path, key = os.path.join(work, f"{name[a]}-{name[b]}"), f"{name[a]}, then {name[b]}"
        call(a, "write", path, "0", str(STEPS // 2))
        segments = call(b, "write", path, str(STEPS // 2), str(STEPS))
        full = [call(p, "ask", path) for p in (old, new)]
        call(a, "delete", path)
        less = [call(p, "ask", path) for p in (old, new)]
        answers[key] = [*full, *less]
        report[key] = {"segments": segments, "same_for_both_readers": full[0] == full[1] and less[0] == less[1]}
    want = answers["0.1.0, then 0.1.0"]
    phrases = [q for q in want[0] if isinstance(q[0], str)]
    ok = all(r["same_for_both_readers"] for r in report.values()) and all(a == want for a in answers.values()) and want[0] != want[2]
    print(json.dumps({"pass": ok, "stores": report, "the_same_answers_from_every_store": all(a == want for a in answers.values()), "questions": len(want[0]), "with_a_hit": sum(q[1] > 0 for q in phrases),
                      "sha256_of_the_libraries": {name[p]: v[1] for p, v in versions.items()}, "sha256_of_the_answers": hashlib.sha256(json.dumps(want, sort_keys=True).encode()).hexdigest()}))
    shutil.rmtree(work)
    sys.exit(0 if ok else 1)


if __name__ == "__main__":
    child(*sys.argv[2:]) if sys.argv[1] == "--child" else main()
