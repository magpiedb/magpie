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
    'rm_owned does not check the token': ("    if not tok.is_file() or tok.read_text().strip() != run_id:", "    if False:"),
    'rm_owned follows a path out of the work folder': ("    if not inside(path, work) or os.path.realpath(path) == os.path.realpath(work):", "    if False:"),
    'a busy process is not seen': ("        if why:\n            busy.append", "        if why and False:\n            busy.append"),
    'battery is accepted': ('    ac = "AC Power" in', '    ac = True or "AC Power" in'),
    'the load is not checked': ("    if check_load and load[0] > max_load:", "    if False:"),
    'an exit code is lost': ("        code = 'OK' if rc == 0 else", "        code = 'OK' if True else"),
    'the caller environment leaks': ("    env = {k: os.environ[k] for k in ENV_ALLOW if k in os.environ}", "    env = dict(os.environ)"),
    'the rounds do not alternate': ("        order = SIDES if rnd % 2 == 1 else list(reversed(SIDES))", "        order = SIDES"),
    'the median decides a straddling row': ("    return 'PASS' if all(good) else 'FAIL' if not any(good) else 'OPEN'", "    return 'PASS' if sorted(rs)[len(rs) // 2] <= line else 'FAIL'"),
    'a left-behind process is not a failure': ("    left = group_pids(p.pid)\n", "    left = []\n"),
    'the on side runs without the option': ("        e = {'MAGPIE_BENCH_PIECES': '1' if side == 'on' else '0'}", "        e = {'MAGPIE_BENCH_PIECES': '0'}"),
    'a row takes the rounds of another row (prefix match)': ("if re.fullmatch(re.escape(stem) + r'r\\d+', p['pair_id'])]", "if p['pair_id'].startswith(stem)]"),
    'a changed manifest is accepted': ("        if not side.exists() or side.read_text().split()[0] != sha256_file(path):", "        if False:"),
}
bad = []
for name, (old, new) in PLANTS.items():
    assert SRC.count(old) == 1, f'{name}: the planted line is not in run.py once'
    with tempfile.TemporaryDirectory(prefix='g6-plant-') as d:
        f = Path(d) / 'run.py'
        f.write_text(SRC.replace(old, new))
        r = subprocess.run([sys.executable, '-I', str(HERE / 'test_run.py')], env={**os.environ, 'G6_PLANTED_RUN_PY': str(f)}, capture_output=True, text=True)
    caught = r.returncode != 0
    print(f"{'caught' if caught else 'MISSED'}: {name}")
    if not caught:
        bad.append(name)
sys.exit(1 if bad else 0)
