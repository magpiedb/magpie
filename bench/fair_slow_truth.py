# Python twin of bench/fair-slow-truth.mjs (a probe of where the clock stops; not for timed runs).
# usage (in bench/chdb): .venv/bin/python ../fair_slow_truth.py run.py query dev textindex
import json, os, runpy, sys, time
DELAY = float(os.environ.get('SLOW_TRUTH_MS', '200')) / 1000
ANSWERS = {'q1_rare_spans', 'q2_common_spans', 'q2_newest50', 'q3_phrase_spans', 'q5_newest50', 'q6_tokens_by_model', 'q7_traces', 'q7_newest50', 'q8_spans'}
class Slow(dict):
    def __getitem__(self, k):
        if k in ANSWERS:
            end = time.perf_counter() + DELAY
            while time.perf_counter() < end:
                pass
        return dict.__getitem__(self, k)
orig = json.load
def load(*a, **k):
    v = orig(*a, **k)
    return Slow(v) if isinstance(v, dict) and 'q1_rare_spans' in v and 'q4_traces' in v else v
json.load = load
script = sys.argv[1]; sys.argv = sys.argv[1:]
sys.path.insert(0, os.path.dirname(os.path.abspath(script)))
runpy.run_path(script, run_name='__main__')
