"""Planted bugs: each is one change of run.py that a test of test_run.py must catch (root AGENTS.md: plant the bug and
see the test fail). Run: python3 -I bench/gate6/planted.py   (exit 1 when a planted bug passes the tests)."""
import os
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
SRC = (HERE / 'run.py').read_text()
PLANTS = {
    # path safety
    'rm_owned does not check the token': ("    if not tok.is_file() or tok.read_text().strip() != run_id:", "    if False:"),
    'rm_owned follows a path out of the work folder': ("    if not inside(path, work) or os.path.realpath(path) == os.path.realpath(work):", "    if False:"),
    # the machine (finding 3)
    'a busy process is not seen': ("        if why:\n            busy.append", "        if why and False:\n            busy.append"),
    'a process with much CPU is not busy': ("        elif r['cpu'] >= cpu_limit:", "        elif False:"),
    'a data tool of bench/ is not busy': (r"    r'\b(node|python3?|bun|deno|npx)\b[^|;]*\bbench/', ", "    "),
    'a process list that cannot be read passes': ("        problems.append({'code': 'PROBE_FAILED', 'detail': 'the process list could not be read (ps)'})", "        pass"),
    'battery is accepted': ('    ac = "AC Power" in', '    ac = True or "AC Power" in'),
    'the load is not checked': ("    if check_load and load[0] > max_load:", "    if False:"),
    'what the machine monitor saw is ignored': ("        if r.get('machine_problems') and not m['dry']:", "        if False:"),
    'the monitor is not called during a step': ("                if monitor:\n                    for prob in monitor(p.pid):", "                if False:\n                    for prob in monitor(p.pid):"),
    'a slot held by another helper is taken': ("                if held:\n                    self.release()", "                if False:\n                    self.release()"),
    'the preflight command exits 1': ("    sys.exit(0 if ok else 4)", "    sys.exit(0 if ok else 1)"),
    # steps
    'an exit code is lost': ("        code = 'OK' if rc == 0 else", "        code = 'OK' if True else"),
    'the caller environment leaks': ("    env = {k: os.environ[k] for k in ENV_ALLOW if k in os.environ}", "    env = dict(os.environ)"),
    'a left-behind process is not a failure': ("    left = group_pids(p.pid)\n", "    left = []\n"),
    # the plan
    'the rounds do not alternate': ("        order = SIDES if rnd % 2 == 1 else list(reversed(SIDES))\n        return {'pair_id': pid, 'stem'", "        order = SIDES\n        return {'pair_id': pid, 'stem'"),
    'the on side runs without the option': ("        e = {'MAGPIE_BENCH_PIECES': '1' if side == 'on' else '0'}", "        e = {'MAGPIE_BENCH_PIECES': '0'}"),
    'a measured load has no logical check (plan)': ("self.rest('rest', store), self.digest(s, p, store, pid)]\n                    if r != LR and truth:", "self.rest('rest', store)]\n                    if r != LR and truth:"),
    # the checks of a side (findings 1, 2)
    'concurrent calls are not checked': ("need(bool(rs) and all(r.get('ok') is True and r.get('calls', 0) > 0 and r.get('wrong_or_error') == 0 for r in rs), f'UNCHECKED_CONCURRENT_CALLS_{mode}')",
                                         "need(True, f'UNCHECKED_CONCURRENT_CALLS_{mode}')"),
    'a measured load needs no digest': ("need(d is not None and d.get('status') == 'ok' and d.get('pieces') == want_pieces, 'WRONG_ANSWER_digest.json')", "need(True, 'WRONG_ANSWER_digest.json')"),
    'a reimport pass is not checked': ("(x.get('export_digest') or {}).get('lines') == ref.get('lines') for x in passes), 'WRONG_ANSWER_REIMPORT')",
                                       "(x.get('export_digest') or {}).get('lines') == ref.get('lines') for x in passes) or True, 'WRONG_ANSWER_REIMPORT')"),
    'off and on may differ after a refresh': ("    if ans['off'] != ans['on']:", "    if False:"),
    'a failed pair does not invalidate its data set': ("                r['verdict'] = 'INVALID'", "                pass"),
    # attempts and resume (finding 4)
    'a stale source is accepted': ("src['attempt'] != (rec.get('source') or {}).get('attempt')", "False"),
    'an attempt number is used again': ("    return f'a{max(seen) + 1}'", "    return 'a1'"),
    'a changed attempt record is accepted': ("    if not rec_p.is_file() or sha256_file(rec_p) != ptr['sha256']:", "    if not rec_p.is_file():"),
    'a changed result file is accepted': ("        if not f.is_file() or sha256_file(f) != h:\n            return {**rec, 'invalid'", "        if not f.is_file():\n            return {**rec, 'invalid'"),
    'a kept load is deleted after its pair': ("    if not pair.get('keep_stores'):", "    if True:"),
    # frozen scripts, cases, inputs, evidence (finding 5)
    'a changed script is accepted': ("        if not p.is_file() or sha256_file(p) != h:\n            die(f'{f} changed after prepare", "        if not p.is_file():\n            die(f'{f} changed after prepare"),
    'a changed case file is accepted': ("        if not Path(rec['path']).is_file() or sha256_file(rec['path']) != rec['sha256']:", "        if not Path(rec['path']).is_file():"),
    'a result of other cases is accepted': ("need(v.get('cases_sha256') == m['cases'][prof]['sha256'], f'CASES_CHANGED_{name}')", "need(True, f'CASES_CHANGED_{name}')"),
    'an input with the same size and time is not hashed': ("            if full and sha256_file(rec['path']) != rec['sha256']:", "            if False:"),
    'a changed manifest is accepted': ("    if not side.exists() or side.read_text().split()[0] != sha256_file(path):\n        die(f'{path}: its sha256 is not the one prepare wrote ({side})", "    if False:\n        die(f'{path}: its sha256 is not the one prepare wrote ({side})"),
    'the report takes a changed manifest as checked': ("        if not a.diagnostic:\n            die(", "        if False:\n            die("),
    'the report reads the current rules': ("        self.lines = {r['id']: r.get('line') for r in m['rules']['frozen']['rules']}", "        self.lines = {r['id']: r.get('line') for r in read_json(HERE / 'rules.json')['rules']}"),
    'an extension file can change': ("        if not f.is_file() or sha256_file(f) != h:\n            die(f'extension", "        if not f.is_file():\n            die(f'extension"),
    # the sentinel (finding 8), the protocol (finding 9), coverage (finding 6)
    'measure runs without a passed sentinel': ("    if not sent or not sent.get('pass'):", "    if False:"),
    'a slow sentinel kind is not a loss': ("                elif r > line:", "                elif False:"),
    'a reduced protocol is an acceptance run': ("    return {'acceptance': not dev, 'deviations': dev}", "    return {'acceptance': True, 'deviations': []}"),
    'a row that is not OPEN can be extended': ("    if a.stem not in stems:", "    if False:"),
    'a row takes the rounds of another row (prefix match)': ("if re.fullmatch(re.escape(stem) + r'r\\d+', p['pair_id'])]", "if p['pair_id'].startswith(stem)]"),
    'the median decides a straddling row': ("    return 'PASS' if all(good) else 'FAIL' if not any(good) else 'OPEN'", "    return 'PASS' if sorted(rs)[len(rs) // 2] <= line else 'FAIL'"),
    'a missing required kind is not blocked': ("                    if not absent:\n                        self.rules.append", "                    if False:\n                        self.rules.append"),
    'a data set without truth has no blocked row': ("for p in profiles if not cfg['truth'][p]]", "for p in profiles if False]"),
}
bad = []
for name, (old, new) in PLANTS.items():
    n = SRC.count(old)
    assert n == 1, f'{name}: the planted line is in run.py {n} times, not once'
    with tempfile.TemporaryDirectory(prefix='g6-plant-') as d:
        f = Path(d) / 'run.py'
        f.write_text(SRC.replace(old, new))
        r = subprocess.run([sys.executable, '-I', str(HERE / 'test_run.py')], env={**os.environ, 'G6_PLANTED_RUN_PY': str(f)}, capture_output=True, text=True)
    caught = r.returncode != 0
    print(f"{'caught' if caught else 'MISSED'}: {name}", flush=True)
    if not caught:
        bad.append(name)
print(f'{len(PLANTS) - len(bad)} of {len(PLANTS)} planted bugs caught')
sys.exit(1 if bad else 0)
