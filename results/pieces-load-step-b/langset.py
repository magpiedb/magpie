# langset.py <out dir>: made-up chats in five scripts, for a count of instructions (D760), never for a timed claim.
# 40 traces a set, 24 model calls a trace; each call has the whole chat so far as its input. Words: 6,000 made of
# random letters of the script, the n-th word 1/n as often as the first. Thai: a space after every 6 words only.
import json, os, random, sys
R = lambda *r: [chr(c) for a, b in r for c in range(a, b + 1)]
SETS = {
    "thai": (R((0x0E01, 0x0E2E)), R((0x0E30, 0x0E3A), (0x0E48, 0x0E4B)), 6),
    "russian": (R((0x0430, 0x044F)), None, 1),
    "arabic": (R((0x0627, 0x063A), (0x0641, 0x064A)), None, 1),
    "hindi": (R((0x0915, 0x0939)), R((0x093E, 0x094D)), 1),
    "korean": (R((0xAC00, 0xAFFF)), None, 1),
}
for name, (letters, after, join) in SETS.items():
    rnd = random.Random(760)
    def word():
        w = ""
        for _ in range(rnd.randint(1, 3) if name == "korean" else rnd.randint(2, 8)):
            w += rnd.choice(letters) + (rnd.choice(after) if after and rnd.random() < 0.6 else "")
        return w
    vocabulary = [word() for _ in range(6000)]
    weights = [1 / (n + 1) for n in range(6000)]
    def text(n):
        ws = rnd.choices(vocabulary, weights, k=n)
        return " ".join("".join(ws[i:i + join]) for i in range(0, n, join))
    os.makedirs(f"{sys.argv[1]}/{name}", exist_ok=True)
    with open(f"{sys.argv[1]}/{name}/spans.ndjson", "w") as f:
        for t in range(40):
            trace, chat, at = f"{rnd.getrandbits(128):032x}", [], 1793098841877 + t * 1000
            for call in range(24):
                chat.append({"role": "user", "content": text(rnd.randint(30, 300))})
                out = text(rnd.randint(50, 500))
                f.write(json.dumps({"traceId": trace, "userId": f"user_{t}", "spanId": f"{rnd.getrandbits(64):016x}", "parentSpanId": None,
                    "name": "llm", "spanType": "model_generation", "model": "m", "startedAt": at + call, "endedAt": at + call + 1, "inputTokens": 1,
                    "outputTokens": 1, "error": None, "input": json.dumps(chat, ensure_ascii=False), "output": out}, ensure_ascii=False) + "\n")
                chat.append({"role": "assistant", "content": out})
