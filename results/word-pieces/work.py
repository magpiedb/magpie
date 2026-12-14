"""Instructions of one count of the filters of work.rs, for several builds on ONE store.

    python3 results/word-pieces/work.py <scratch folder> <label>=<test binary> ...

Each binary is `crates/core/tests/work.rs` (a copy of work.rs) of one build: `cargo test --release -p magpiedb --test
work --no-run` prints its path. The first one makes the store and is what the others are divided by. A number is the
difference of a run with 1+n counts and a run with one, divided by n; n until the difference is 400 million
instructions; two rounds, all builds in each. Every count is checked. Prints one line for each filter: work.jsonl."""
import json, os, pathlib, re, subprocess as sp, sys

CASES = re.findall(r'^        "([^"]+)" => \(', (pathlib.Path(__file__).parent / 'work.rs').read_text(), re.M)


def run(store, binary, case, times):
    env = dict(os.environ, CASE=case, TIMES=str(times), WORK_STORE=store)
    p = sp.run(['/usr/bin/time', '-l', binary, '--ignored', '--exact', 'count'], capture_output=True, text=True, env=env)
    assert p.returncode == 0 and '1 passed' in p.stdout, p.stdout + p.stderr
    return int(re.search(r'(\d+)\s+instructions retired', p.stderr)[1])


def one(store, binary, case):
    first, n = run(store, binary, case, 1), 4
    while (more := run(store, binary, case, 1 + n) - first) < 400_000_000 and n < 400_000:
        n = min(400_000, n * max(2, min(25, 500_000_000 // max(1, more) + 1)))
    return more // n


if __name__ == '__main__':
    store, builds = sys.argv[1] + '/store', dict(a.split('=') for a in sys.argv[2:])
    if not os.path.exists(store):
        binary = next(iter(builds.values()))
        sp.run([binary, '--ignored', '--exact', 'make'], check=True, capture_output=True, env=dict(os.environ, WORK_STORE=store))
    for case in CASES:
        row = {b: [] for b in builds}
        for _ in range(2):
            for b, binary in builds.items():
                row[b].append(one(store, binary, case))
        first = next(iter(row.values()))
        print(json.dumps(dict(filter=case, **row, **{f'{b}_ratio': [round(x / y, 3) for x, y in zip(v, first)] for b, v in row.items() if v is not first})), flush=True)
