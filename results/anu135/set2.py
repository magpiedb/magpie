"""Sets 2 and 3 of "why?" (ANU-135): 3,200 short runs on the texts of a real data set. Pipes through the real bench loader. Never persist source lines or query output."""
import argparse
import hashlib
import itertools
import json
import os
from pathlib import Path
import random
import shutil
import subprocess
import tempfile

N = 3200
CASES = ("word", "phrase", "tool", "order", "pair", "rare", "template", "model", "tokens", "system")
BLOCK = " ".join(f"wqfolio{i:04d}" for i in range(2000))


def design():
    rng = random.Random(761)
    cols = []
    for _ in CASES:
        column = [True, False] * (N // 2)
        rng.shuffle(column)
        cols.append(column)
    # Within each arm make half carry X, half carry Y. Only A has both.
    x = [False] * N
    for label in [False, True]:
        rows = [r for r in range(N) if cols[4][r] == label]
        for r in rng.sample(rows, N // 4):
            x[r] = True
    rare = set(rng.sample([r for r in range(N) if cols[5][r]], N // 20))
    # The first word is noisy. Check denominators, the nonzero control count and repeated hits.
    noisy = set()
    for label, count in [(True, 1040), (False, 80)]:
        noisy.update(rng.sample([r for r in range(N) if cols[0][r] == label], count))
    skew = [True, False] * (N // 2)
    rng.shuffle(skew)
    a = rng.sample([r for r in range(N) if skew[r]], N // 20)
    b = rng.sample([r for r in range(N) if not skew[r]], N // 10)
    return cols, x, rare, noisy, skew, set(a + b[::2]), set(a + b[1::2])


def plants(row, last, n, i, plan, cut):
    cols, x, rare, noisy, _, sx, sy = plan
    _, phrase, tool, order, pair, _, block, model, tokens, system = [c[i] for c in cols]
    base = dict(traceId=row["traceId"], userId=row["userId"], parentSpanId=row["spanId"],
                model=None, inputTokens=0, outputTokens=0, input="", output="", error=None)
    steps = []

    def add(kind, name, **values):
        at = last + 1 + len(steps)
        steps.append(dict(base, name=name, spanId=f"why{len(steps)}", spanType=kind,
                          startedAt=at, endedAt=at + 1) | values)

    add("check", "once", input="wqhazel wqhazel" if i in noisy else "")
    # Every unigram and both target bigrams occur on both sides.
    add("check", "syntax", output="wqbrass wqelm wqkite" if phrase else
        "wqbrass wqelm wqbrass wqkite wqelm wqkite")
    for name, hit in [("search_orders", tool), ("lookup", not tool)]:
        add("tool_call", name, output="wqrate wqlimit" if hit else "")
    for name in (["accept", "refund"] if order else ["refund", "accept"]):
        add("tool_call", name)
    add("check", "joint", input="wqleft" if x[i] else "", output="wqright" if x[i] == pair else "")
    add("check", "rare", error="wqember" if i in rare else None)
    add("check", "boilerplate", input=BLOCK if block else "")
    add("model_generation", "model", model="wqsilver" if model else None,
        outputTokens=1000000000 if tokens else 0)
    add("system_prompt", "policy", input="wqpolicy" if system else "")
    add("check", "confounded", output="wqlong" if n > cut else "")
    add("check", "minor", input="wqport" if i in sx else "", error="wqstarboard" if i in sy else None)
    return steps


def load(source, root, target):
    # Sample *whole* traces without replacement. Only offsets, lengths and IDs are retained.
    population = []
    seen = set()
    sha = hashlib.sha256()
    offset = 0
    with source.open("rb") as f:
        for key, lines in itertools.groupby(f, key=lambda raw: json.loads(raw)["traceId"]):
            assert key not in seen, "input traces must be contiguous"
            seen.add(key)
            start = offset
            for n, raw in enumerate(lines, start=1):
                sha.update(raw)
                offset += len(raw)
            population.append((start, n))
    sample = sorted(random.Random(312).sample(population, N))
    lengths = [n for _, n in sample]
    cut = min(set(lengths), key=lambda v: (abs(sum(n > v for n in lengths) - N // 2), v))
    assert max(lengths) > cut
    print(json.dumps(dict(population=len(population), spans=sum(n for _, n in population),
                          bytes=offset, sha256=sha.hexdigest())), flush=True)
    plan = design()
    digest = hashlib.sha256()
    rows = []
    (root / "spans.ndjson").symlink_to("/dev/fd/0")
    args = [target / "magpie-bench", "ingest", root, root / "index", "zstd9-b1048576"]
    count = size = 0
    with source.open("rb") as f, subprocess.Popen(args, stdin=subprocess.PIPE,
            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL) as loader:
        with loader.stdin as pipe:
            for i, (start, length) in enumerate(sample):
                f.seek(start)
                if i % 64 == 0 and shutil.disk_usage(root).free < 65 * 1024**3:
                    raise RuntimeError("disk guard")
                last = 0
                for n, raw in enumerate(itertools.islice(f, length), start=1):
                    row = json.loads(raw)
                    if n == 1:
                        first = row
                        key = row["traceId"]
                    assert row["traceId"] == key
                    last = max(last, row["endedAt"])
                    count += 1
                    size += len(raw)
                    digest.update(raw)
                    pipe.write(raw)
                for span in plants(first, last, n, i, plan, cut):
                    pipe.write(json.dumps(span).encode() + b"\n")
                flags = [c[i] for c in plan[0]]
                rows.append((key, n, flags + [flags[1] == flags[7], plan[4][i]]))
        if loader.wait():
            raise RuntimeError("bench ingest failed")
    assert len(rows) == N and len(set(r[0] for r in rows)) == N
    for j, name in enumerate((*CASES, "phrase_model", "skew_pair", "length")):
        with (root / name).open("w") as out:
            for key, n, flags in rows:
                out.write(key + "\t" + ("A" if (flags + [n > cut])[j] else "B") + "\n")
    meta = json.loads((root / "index.ingest.json").read_bytes())
    assert meta["spans"] == count + N * 13
    print(json.dumps(dict(realSpans=count, realBytes=size, realHash=digest.hexdigest(),
                          runs=N, lengthCut=cut, loaded=meta["spans"], segments=meta["segments"],
                          diskBytes=meta["disk_bytes"])), flush=True)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("source", type=Path)
    parser.add_argument("--case", choices=(*CASES, "phrase_model", "skew_pair", "length", "shuffle", "all"), default="all")
    args = parser.parse_args()
    target = Path(os.environ["CARGO_TARGET_DIR"]) / "release"
    with tempfile.TemporaryDirectory(prefix="why-") as tmp:
        root = Path(tmp)
        load(args.source, root, target)
        # Force the actual binary and the default top-five path. Keep its JSON only in memory.
        if args.case in ("all", "pair"):
            out = subprocess.check_output([target / "examples/why", "--store", root / "index",
                                           "--groups", root / "pair"], stderr=subprocess.DEVNULL)
            result = json.loads(out)
            assert any({p["value"] for p in f["parts"]} == {"wqleft", "wqright"}
                       and f["a"] == {"with": 800, "of": 1600} and f["b"] == {"with": 0, "of": 1600}
                       for f in result["facts"]), "CLI failed to recover the interaction"
            print(json.dumps(dict(cliPair=True, work=result["work"])), flush=True)
        subprocess.run(["cargo", "test", "--locked", "--release", "-j", "3", "-p", "magpie-bench",
                        "--example", "why", "proof::real", "--", "--ignored", "--nocapture"],
                       env=dict(os.environ, WHY_ROOT=tmp, WHY_CASE=args.case), check=True)


if __name__ == "__main__":
    main()
