#!/usr/bin/env python3
"""Planted bugs of H7 (ANU-128): each one changes crates/core/src/sink.rs, builds the test log_sink, runs it, and puts
the file back. Run from the root of the checkout: python3 results/anu128/plant.py. Outputs: results/anu128/planted/."""
import os, re, subprocess, sys, time, signal

SINK = 'crates/core/src/sink.rs'
OUT = 'results/anu128/planted'
PLANTS = {
    # The wait does not end at close: close and the drop wait for the moment of the sink.
    'no-close-cut': [
        ("        if st.closing || until <= now {\n            return st;\n        }", "        if until <= now {\n            return st;\n        }"),
        ("            if st.closing || now >= until {\n                break;", "            if now >= until {\n                break;"),
    ],
    # No bound: the store waits until the moment, however far.
    'no-bound': [
        ("let Some(until) = at.and_then(|at| Some(at.min(now.checked_add(MAX_SINK_READY_WAIT)?))) else { return st };",
         "let Some(until) = at else { return st };"),
    ],
    # The store asks again in its wait: a moment that moves on every ask holds the call for ever.
    'ask-again-in-the-wait': [
        ("let Some(until) = at.and_then(|at| Some(at.min(now.checked_add(MAX_SINK_READY_WAIT)?))) else { return st };",
         "let Some(mut until) = at.and_then(|at| Some(at.min(now.checked_add(MAX_SINK_READY_WAIT)?))) else { return st };"),
        ("            // The clock of a test moves by hand: look at it again every millisecond.",
         "            if let Some(a) = self.sink.ready_at() { until = a.min(now + MAX_SINK_READY_WAIT); }\n            // The clock of a test moves by hand: look at it again every millisecond."),
    ],
    # A call takes only the records that waited at the ask (the records that came in the wait go in the next call).
    'only-the-records-of-the-ask': [
        ("                    st = self.linger(at);\n                }\n                std::mem::take(&mut st.queue)",
         "                    let n = (last - first + 1) as usize;\n                    st = self.linger(at);\n                    let rest = st.queue.split_off(n);\n                    std::mem::replace(&mut st.queue, rest)\n                } else {\n                std::mem::take(&mut st.queue)\n                }"),
    ],
    # A panic of ready_at is not caught: the thread of the sink dies.
    'ready-at-panic-not-caught': [
        ("let at = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.sink.ready_at()));",
         "let at: std::thread::Result<Option<Instant>> = Ok(self.sink.ready_at());"),
    ],
    # The store asks at close too.
    'ask-at-close': [
        ("                if !st.closing {\n                    // Code of the user", "                if true {\n                    // Code of the user"),
    ],
}
TESTS = ['records_that_come_while', 'a_sink_with_the_default_ready_at', 'a_moment_far_away', 'the_bound_holds_on_the_clock',
         'a_moment_that_moves', 'commit_close_and_drop', 'a_panic_of_ready_at']

def run(cmd, out, limit):
    with open(out, 'w') as f:
        p = subprocess.Popen(cmd, stdout=f, stderr=subprocess.STDOUT, start_new_session=True)
        try:
            return p.wait(timeout=limit)
        except subprocess.TimeoutExpired:
            os.killpg(p.pid, signal.SIGKILL)
            p.wait()
            f.write(f'\nKILLED after {limit} s: the run did not end\n')
            return 'killed'

def build():
    r = subprocess.run([os.path.expanduser('~/magpie-work-notes/slot.sh'), 'cargo', 'test', '--release', '-p', 'magpiedb', '--test', 'log_sink', '--no-run', '--message-format=json'], capture_output=True, text=True)
    if r.returncode != 0:
        sys.exit('build failed:\n' + r.stderr[-3000:])
    exe = [l for l in r.stdout.splitlines() if '"executable":"' in l and 'log_sink' in l]
    return re.search(r'"executable":"([^"]+)"', exe[-1]).group(1)

orig = open(SINK).read()
os.makedirs(OUT, exist_ok=True)
names = sys.argv[1:] or ['baseline'] + list(PLANTS)
try:
    for name in names:
        s = orig
        for a, b in PLANTS.get(name, []):
            assert s.count(a) == 1, (name, a[:60])
            s = s.replace(a, b)
        open(SINK, 'w').write(s)
        exe = build()
        rc = run([exe, '--test-threads=8'] + TESTS, f'{OUT}/{name}.txt', 150)
        txt = open(f'{OUT}/{name}.txt').read()
        failed = sorted(set(re.findall(r'^test (\S+) \.\.\. FAILED', txt, re.M)))
        hung = 'KILLED' in txt
        print(f'{name}: rc={rc} failed={failed} killed={hung}', flush=True)
finally:
    open(SINK, 'w').write(orig)
