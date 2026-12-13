"""Made-up data that was not used to choose the rule of what is cut (ANU-72). Each kind from a fixed seed.

usage: holdout.py <folder> <MB of text per kind> [kind ...]
"""
import bisect, itertools, json, os, random, sys
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

HOUR = 3_600_000


class Words:
    """Text of made-up words, the common ones often (like a language), never the same twice."""

    def __init__(self, seed):
        self.r = random.Random(seed)
        a, b = "bcdfghjklmnprstvwz", "aeiou"
        seen = set()
        while len(seen) < 60_000:
            seen.add("".join(self.r.choice(a) + self.r.choice(b) for _ in range(self.r.randint(1, 4))) + self.r.choice(["", "n", "s", "r"]))
        self.v = sorted(seen)
        self.r.shuffle(self.v)
        self.w = list(itertools.accumulate(1 / (i + 3) for i in range(len(self.v))))

    def text(self, n):
        out, size = [], 0
        while size < n:
            for w in self.r.choices(self.v, cum_weights=self.w, k=max(8, (n - size) // 7)):
                w += self.r.choice([" "] * 12 + [", ", ". ", "\n", " = ", ": ", "/"])
                out.append(w)
                size += len(w)
        return "".join(out)[:n]

    def noise(self, n):
        return "".join(self.r.choices("ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/ ", k=n))


def chat(w, t, steps, size, start=""):
    """The steps of one chat: the input is everything until then, the output is the next message."""
    h = start
    for _ in range(steps):
        h += "\n\nuser: " + w.text(w.r.randint(*size))
        a = w.text(w.r.randint(*size))
        yield t, h, a
        h += "\n\nassistant: " + a


def side_by_side(w, many, at_once):
    """The steps of many chats in turns, `at_once` of them at a time."""
    many, live = iter(many), []
    while True:
        while len(live) < at_once and (c := next(many, None)) is not None:
            live.append(c)
        if not live:
            return
        i = w.r.randrange(len(live))
        s = next(live[i], None)
        if s is None:
            live[i] = live[-1]
            live.pop()
        else:
            yield s


def traces():
    return (f"t{i:07}" for i in itertools.count())


def mixed(w):  # every write has steps of many traces
    return side_by_side(w, (chat(w, t, w.r.randint(3, 30), (150, 1500)) for t in traces()), 400)


def pairs_split(w):  # every text is in two spans of its trace, and the two are in two writes
    wait = []
    for t in traces():
        x = w.text(w.r.randint(700, 8000))
        yield t, x, ""
        wait.append((t, x, ""))
        if len(wait) > 1500:
            yield wait.pop(0)


def pairs_split_long(w):  # the same with traces of 100 such texts
    wait = []
    for t in traces():
        for _ in range(100):
            x = w.text(w.r.randint(700, 4000))
            yield t, x, ""
            wait.append((t, x, ""))
            if len(wait) > 1500:
                yield wait.pop(0)


def noise(w):  # a shared start, then signs by chance
    for t in traces():
        start = w.text(w.r.randint(300, 3000))
        for _ in range(w.r.randint(2, 12)):
            yield t, start + w.noise(w.r.randint(500, 6000)), w.noise(w.r.randint(100, 1500))


def unique_short(w):  # no repeats, 1 to 3 spans in a trace
    for t in traces():
        for _ in range(w.r.randint(1, 3)):
            yield t, w.text(w.r.randint(300, 4000)), w.text(w.r.randint(100, 2000))


def unique_long(w):  # no repeats, 200 spans in a trace
    for t in traces():
        for _ in range(200):
            yield t, w.text(w.r.randint(300, 4000)), w.text(w.r.randint(100, 2000))


def unique_huge(w):  # no repeats, texts of 5 to 60 KB
    for t in traces():
        for _ in range(w.r.randint(1, 30)):
            yield t, w.text(w.r.randint(5_000, 60_000)), w.text(w.r.randint(100, 2000))


def short_starts(w):  # the same 520 to 700 bytes at the start, then new text: the least that counts as a repeat
    for t in traces():
        start = w.text(w.r.randint(520, 700))
        for _ in range(w.r.randint(2, 10)):
            yield t, start + w.text(w.r.randint(400, 2500)), w.text(w.r.randint(100, 600))


def middle(w):  # a document of 1 to 10 KB at another place of each prompt
    for t in traces():
        docs = [w.text(w.r.randint(1000, 10_000)) for _ in range(w.r.randint(1, 4))]
        for _ in range(w.r.randint(2, 12)):
            yield t, w.text(w.r.randint(100, 900)) + "\n" + w.r.choice(docs) + "\n" + w.text(w.r.randint(50, 400)), w.text(w.r.randint(100, 900))


def echo(w):  # only the new messages in each step: the output comes again inside the next input
    for t in traces():
        a = ""
        for _ in range(w.r.randint(5, 80)):
            x = "assistant: " + a + "\n\ntool: " + w.text(w.r.randint(200, 3000))
            a = w.text(w.r.randint(300, 2500))
            yield t, x, a


def agents(w):  # ten agents of one trace side by side, all with the same instructions
    for t in traces():
        start = w.text(3000)
        yield from side_by_side(w, (chat(w, t, w.r.randint(2, 12), (100, 900), start) for _ in range(10)), 10)


def just_enough(w):  # two texts of a trace have 1,100 to 1,500 bytes in common, and then each has new text
    for t in traces():
        start = w.text(w.r.randint(1100, 1500))
        for _ in range(2):
            yield t, start + "\n" + w.text(w.r.randint(1000, 9000)), w.text(w.r.randint(100, 600))


def just_enough_long(w):  # the same with texts of 20 to 30 KB, of which a tenth is in common
    for t in traces():
        start = w.text(w.r.randint(2400, 3000))
        for _ in range(2):
            yield t, start + "\n" + w.text(w.r.randint(18_000, 27_000)), w.text(w.r.randint(100, 600))


def few_come_again(w):  # one text in twelve comes again in a later write, the others never
    wait = []
    for i, t in enumerate(traces()):
        x = w.text(w.r.randint(700, 6000))
        yield t, x, ""
        if i % 12 == 0:
            wait.append((t, x, ""))
        if len(wait) > 100:
            yield wait.pop(0)


def one_trace(w):  # one run of hours: one trace, every text in two spans that follow each other
    x = w.text(w.r.randint(300, 3000))
    while True:
        y = w.text(w.r.randint(300, 3000))
        yield "t0000000", x, y
        x = y


KINDS = [mixed, pairs_split, pairs_split_long, noise, unique_short, unique_long, unique_huge, short_starts, middle, echo, agents, just_enough, just_enough_long, few_come_again, one_trace]


def make(a):
    out, mb, kind = a
    w = Words(KINDS.index(kind) + 1)
    p = Path(out) / kind.__name__.replace("_", "-")
    p.mkdir(parents=True, exist_ok=True)
    size = 0
    with open(p / "spans.ndjson", "w") as f:
        for i, (t, x, y) in enumerate(kind(w)):
            size += len(x) + len(y)
            at = 1_793_000_000_000 - 1_793_000_000_000 % HOUR + i // 4000 * 1000  # (a trace of these kinds is in one hour, nearly always)
            f.write(json.dumps({"traceId": t, "userId": f"user_{hash_of(t) % 300}", "spanId": f"s{i:09}", "parentSpanId": None, "name": "call", "spanType": "model_generation", "model": "m", "startedAt": at + i % 1000, "endedAt": at + i % 1000 + 5, "inputTokens": len(x) // 4, "outputTokens": len(y) // 4, "error": None, "input": x, "output": y}) + "\n")
            if size > mb * 1_000_000:
                break
    return f"{p.name}: {i + 1} spans, {size} bytes of text"


def hash_of(t):
    return int(t[1:]) * 2_654_435_761 % 2**32


if __name__ == "__main__":
    kinds = [k for k in KINDS if len(sys.argv) < 4 or k.__name__.replace("_", "-") in sys.argv[3:]]
    with ProcessPoolExecutor(min(len(kinds), os.cpu_count())) as p:
        for line in p.map(make, [(sys.argv[1], float(sys.argv[2]), k) for k in kinds]):
            print(line, flush=True)
