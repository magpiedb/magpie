#!/usr/bin/env python3
"""Gate 6 runner: every measurement of gate 6 in ONE quiet window, pieces off against on, the same binaries, back to back.

The rules it applies are frozen in docs/gate6/acceptance.md and bench/gate6/rules.json. Stdlib only. Usage:

  python3 -I bench/gate6/run.py prepare  --bin-dir B --data-root D --work W --variant zstd9-b1048576 \\
          --load-rounds 3 --query-rounds 5 --query-repeats 7 --seed 1 --manifest W/manifest.json [--dry] [--profiles a,b]
  python3 -I bench/gate6/run.py verify    --manifest W/manifest.json      (outside quiet time: oracles, tests)
  python3 -I bench/gate6/run.py preflight --manifest W/manifest.json      (the checks alone; exit 1 when not quiet)
  python3 -I bench/gate6/run.py sentinel  --manifest W/manifest.json      (stage A, quiet window)
  python3 -I bench/gate6/run.py measure   --manifest W/manifest.json      (stages B..J, quiet window, resumable)
  python3 -I bench/gate6/run.py report    --manifest W/manifest.json --out W/report.md

What it guarantees (docs/gate6/acceptance.md section 4):
- The manifest is written once by `prepare` and never again (read-only file, sha256 beside it); every later stage
  checks it, the binaries' sha256, this file's sha256 and the rules' sha256 against it, and refuses on a change.
- No build and no data generation in `sentinel` or `measure`. The only on/off difference is the runtime option
  (MAGPIE_BENCH_PIECES / --pieces); the binaries must not carry the test feature `pieces-default`.
- Each step is one process in its own process group under /usr/bin/time -l (wall time, peak phys_footprint, max RSS),
  with a clean environment (ENV_ALLOW plus the step's own variables). Its exit code is taken directly. A step that
  passes the safety cap is stopped (its group only, never by name) and is a FAIL, never a dropped row.
- Pairs alternate their order by round (off,on / on,off / off,on ...). A pair checkpoint is written atomically only
  when both sides completed; a half pair is run again from the start on resume.
- Every path the runner deletes is inside the work folder, under a folder it made that holds its run token.
- Outside the quiet window (prepare, verify, every step of a dry run) each heavy step starts through the shared slot
  wrapper of this Mac (`--slot`, default ~/magpie-work-notes/slot.sh when it exists: at most 4 heavy jobs, load under
  24). The wrapper is outside /usr/bin/time: a wait for a slot is never in a time. In the window (sentinel, measure,
  not dry) no wrapper: the pre-flight has proved that nothing else runs.
- Result files hold hashes, counts and times only. Case texts (cases-*.json, private/) stay in the work folder.
"""
import argparse
import datetime
import hashlib
import json
import os
import re
import shutil
import signal
import socket
import statistics
import subprocess
import sys
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parent.parent
MANIFEST_SCHEMA = 'magpie-gate6-manifest/1'
BINARIES = ['magpie-bench', 'magpie-scale', 'magpie-stress', 'magpie-server']
# crates/core/src/store.rs TEST_FEATURE_MARK: a library built with the test feature pieces-default has it.
TEST_FEATURE_MARK = b'magpiedb-built-with-test-feature:'
PROFILES = ['small', 'heavy', 'real-wildchat', 'real-swe-smith', 'real-lmcache-new', 'real-lmcache', 'real-swe-smith-full-history']
SENTINEL_PROFILES = ['small', 'real-wildchat', 'real-swe-smith', 'real-lmcache-new']
SENTINEL_KINDS = 'word,phrase_long,phrase_user,phrase_trace,contains_multi,prefix_long'
WORD_KINDS = ['word', 'word_common', 'word_miss', 'and_kind', 'or_words', 'not_kind']
INPUTS = ['spans.ndjson', 'truth.json', 'q4-ref.ndjson', 'extra.ndjson', 'truth-extra.json']
ENV_ALLOW = ['PATH', 'HOME', 'TMPDIR', 'LANG', 'LC_ALL', 'SDKROOT']
SIDES = ['off', 'on']
TOKEN = '.gate6-owned'
# Processes that make a timed run wrong (AGENTS.md rule 2): builds, tests, other benchmarks and stores, Docker's VM.
BUSY_NAMES = {'cargo', 'rustc', 'cc', 'clang', 'ld', 'ld64', 'make', 'ninja', 'maturin', 'pytest', 'xcodebuild', 'swift-build',
              'magpie-bench', 'magpie-scale', 'magpie-stress', 'magpie-server', 'magpie-tenants', 'cargo-nextest', 'qemu-system-aarch64'}
BUSY_SUBSTRINGS = ['com.docker.virtualization', 'com.docker.backend', 'Docker Desktop']
BUSY_ARGS = [re.compile(p) for p in [r'/target/(debug|release)/deps/[^/ ]+-[0-9a-f]{16}( |$)', r'\bcargo (test|build|run|bench|check)\b',
                                      r'\bnpm (test|run test)\b', r'fair-test\.mjs', r'fair_test\.py', r'\bunittest\b', r'\bpytest\b']]


# ---------- small helpers ----------

def now():
    return datetime.datetime.now(datetime.timezone.utc).isoformat(timespec='seconds')


def sha256_file(p, with_lines=False):
    h, lines = hashlib.sha256(), 0
    with open(p, 'rb') as f:
        while True:
            b = f.read(8 << 20)
            if not b:
                break
            h.update(b)
            if with_lines:
                lines += b.count(b'\n')
    return (h.hexdigest(), lines) if with_lines else h.hexdigest()


def write_atomic(p, data):
    p = Path(p)
    tmp = p.with_name(f'.{p.name}.tmp-{os.getpid()}')
    with open(tmp, 'w') as f:
        f.write(data if isinstance(data, str) else json.dumps(data, indent=1, sort_keys=True))
        f.flush()
        os.fsync(f.fileno())
    os.replace(tmp, p)


def read_json(p):
    with open(p) as f:
        return json.load(f)


def die(msg, code=2):
    print(f'gate6: {msg}', file=sys.stderr)
    sys.exit(code)


def git(*args):
    try:
        return subprocess.run(['git', '-C', str(REPO), *args], capture_output=True, text=True, check=True).stdout.strip()
    except (subprocess.CalledProcessError, FileNotFoundError):
        return None


def tool(*args):
    try:
        return subprocess.run(list(args), capture_output=True, text=True, timeout=30).stdout.strip()
    except (OSError, subprocess.TimeoutExpired):
        return None


def inside(path, root):
    """True when `path` (resolved, symlinks followed) is `root` or below it."""
    try:
        Path(os.path.realpath(path)).relative_to(os.path.realpath(root))
        return True
    except ValueError:
        return False


# ---------- path safety ----------

def make_owned(path, run_id, work):
    """A new folder of the runner: inside the work folder, made by mkdir (never one that exists), with the run token."""
    path = Path(path)
    if not inside(path.parent, work):
        raise RuntimeError(f'refused: {path} is not inside the work folder {work}')
    path.mkdir(parents=False, exist_ok=False)
    (path / TOKEN).write_text(run_id + '\n')
    return path


def rm_owned(path, run_id, work):
    """Deletes a folder the runner made, and only such a folder: inside the work folder (also after symlinks), not the
    work folder itself, not a symlink, and with this run's token. Anything else is refused (an exception)."""
    path = Path(path)
    if not path.exists() and not path.is_symlink():
        return False
    if path.is_symlink():
        raise RuntimeError(f'refused to delete {path}: a symlink')
    if not inside(path, work) or os.path.realpath(path) == os.path.realpath(work):
        raise RuntimeError(f'refused to delete {path}: not below the work folder {work}')
    tok = path / TOKEN
    if not tok.is_file() or tok.read_text().strip() != run_id:
        raise RuntimeError(f'refused to delete {path}: no token of run {run_id} (the runner did not make it)')
    shutil.rmtree(path)
    return True


# ---------- the machine: pre-flight ----------

class Probe:
    """The machine as the pre-flight sees it. Tests give their own outputs (a busy machine) through the same calls."""

    def pmset(self):
        return tool('pmset', '-g', 'batt') or ''

    def ps(self):
        # pid, pgid, %cpu, then the command line; comm separately (a path can have spaces)
        out = tool('ps', '-axo', 'pid=,pgid=,pcpu=,comm=') or ''
        args = tool('ps', '-axo', 'pid=,args=') or ''
        a = {}
        for line in args.splitlines():
            parts = line.strip().split(None, 1)
            if parts and parts[0].isdigit():
                a[int(parts[0])] = parts[1] if len(parts) > 1 else ''
        rows = []
        for line in out.splitlines():
            parts = line.strip().split(None, 3)
            if len(parts) == 4 and parts[0].isdigit():
                pid = int(parts[0])
                rows.append({'pid': pid, 'pgid': int(parts[1]), 'cpu': float(parts[2]), 'comm': parts[3], 'args': a.get(pid, '')})
        return rows

    def loadavg(self):
        return os.getloadavg()

    def free_bytes(self, path):
        return shutil.disk_usage(path).free

    def extra(self):
        return {'memory_pressure': tool('memory_pressure', '-Q'), 'thermal': tool('pmset', '-g', 'therm'),
                'cpus': os.cpu_count(), 'memsize': tool('sysctl', '-n', 'hw.memsize')}


def own_pids():
    """This process and its ancestors (the shell and session that started it): never counted as busy."""
    pids, pid = set(), os.getpid()
    while pid > 1 and pid not in pids:
        pids.add(pid)
        out = tool('ps', '-o', 'ppid=', '-p', str(pid))
        if not out or not out.strip().isdigit():
            break
        pid = int(out.strip())
    return pids


def busy_processes(rows, mine):
    busy = []
    for r in rows:
        if r['pid'] in mine:
            continue
        name = os.path.basename(r['comm'])
        why = None
        if name in BUSY_NAMES:
            why = f'process {name}'
        elif any(s in r['comm'] for s in BUSY_SUBSTRINGS):
            why = f'Docker ({name})'
        else:
            for p in BUSY_ARGS:
                if p.search(r['args']):
                    why = f'a build or test ({name})'
                    break
        if why:
            busy.append({'pid': r['pid'], 'name': name, 'cpu': r['cpu'], 'why': why})
    return busy


def preflight(work, need_bytes, max_load, probe=None, check_load=True):
    """The checks of a quiet machine (AGENTS.md rule 2). Returns (ok, record): record lists every problem by code."""
    probe = probe or Probe()
    problems = []
    batt = probe.pmset()
    ac = "AC Power" in (batt.splitlines()[0] if batt else '')
    if not ac:
        problems.append({'code': 'NOT_AC_POWER', 'detail': (batt.splitlines() or [''])[0]})
    free = probe.free_bytes(work)
    if free < need_bytes:
        problems.append({'code': 'DISK', 'detail': f'{free} bytes free under {work}, need {need_bytes}'})
    load = probe.loadavg()
    if check_load and load[0] > max_load:
        problems.append({'code': 'LOAD', 'detail': f'1-minute load {load[0]:.2f} above {max_load}'})
    rows = probe.ps()
    busy = busy_processes(rows, own_pids())
    for b in busy:
        problems.append({'code': 'BUSY', 'detail': f"pid {b['pid']}: {b['why']}"})
    top = sorted(rows, key=lambda r: -r['cpu'])[:8]
    rec = {'at': now(), 'ac_power': ac, 'power_line': (batt.splitlines() or [''])[0], 'free_bytes': free, 'need_bytes': need_bytes,
           'loadavg': list(load), 'max_load': max_load, 'load_checked': check_load, 'busy': busy,
           'top_cpu': [{'name': os.path.basename(r['comm']), 'cpu': r['cpu']} for r in top], 'problems': problems, **probe.extra()}
    return not problems, rec


# ---------- one step: its own process group, /usr/bin/time -l, a safety cap ----------

TIME_RE = {'real_seconds': re.compile(r'^\s*([0-9.]+)\s+real\b', re.M),
           'max_rss_bytes': re.compile(r'^\s*(\d+)\s+maximum resident set size', re.M),
           'peak_memory_footprint_bytes': re.compile(r'^\s*(\d+)\s+peak memory footprint', re.M)}


def parse_time(text):
    out = {}
    for k, r in TIME_RE.items():
        m = r.findall(text)
        out[k] = (float(m[-1]) if k == 'real_seconds' else int(m[-1])) if m else None
    return out


def group_pids(pgid):
    """The live members of a process group (zombies are not counted: they hold nothing and cannot be signalled)."""
    out = tool('ps', '-A', '-o', 'pid=,pgid=,stat=') or ''
    res = []
    for line in out.splitlines():
        p = line.split()
        if len(p) == 3 and p[1].isdigit() and int(p[1]) == pgid and int(p[0]) != os.getpid() and not p[2].startswith('Z'):
            res.append(int(p[0]))
    return res


def signal_group(pgid, sig):
    """A signal to the step's own process group. macOS answers EPERM to killpg when the group holds zombies only (or
    one member cannot take it): then each live member of THIS group, by pid."""
    try:
        os.killpg(pgid, sig)
    except ProcessLookupError:
        pass
    except PermissionError:
        for pid in group_pids(pgid):
            try:
                os.kill(pid, sig)
            except (ProcessLookupError, PermissionError):
                pass


def stop_group(pgid, grace=20.0):
    for sig, wait in ((signal.SIGTERM, grace), (signal.SIGKILL, 10.0)):
        if not group_pids(pgid):
            return True
        signal_group(pgid, sig)
        t = time.time()
        while time.time() - t < wait and group_pids(pgid):
            time.sleep(0.2)
        if not group_pids(pgid):
            return True
    return not group_pids(pgid)


def clean_env(extra):
    env = {k: os.environ[k] for k in ENV_ALLOW if k in os.environ}
    env.setdefault('LANG', 'C.UTF-8')
    env.update({k: str(v) for k, v in extra.items()})
    return env


def default_slot():
    p = Path.home() / 'magpie-work-notes' / 'slot.sh'
    return str(p) if p.is_file() else None


def run_step(step, trial_dir, cap_seconds, slot=None):
    """Runs one step. Returns its record: exit code, a fixed code, wall/peak numbers of /usr/bin/time. `slot`: the
    heavy-job wrapper, put before /usr/bin/time (the wait for a slot is not timed; the wrapper keeps the exit code)."""
    out_p, err_p = Path(trial_dir) / f"{step['id']}.out", Path(trial_dir) / f"{step['id']}.err"
    argv = ([slot] if slot else []) + (['/usr/bin/time', '-l'] if step.get('measure', True) else []) + step['argv']
    t0 = time.time()
    with open(out_p, 'wb') as out, open(err_p, 'wb') as err:
        p = subprocess.Popen(argv, stdout=out, stderr=err, env=clean_env(step.get('env', {})), cwd=step.get('cwd', str(REPO)),
                             start_new_session=True)
        code = None
        try:
            p.wait(timeout=cap_seconds)
        except subprocess.TimeoutExpired:
            code = 'TIMEOUT'
            stop_group(p.pid)
            p.wait()
    left = group_pids(p.pid)
    if left:
        clean = stop_group(p.pid)
        code = code or ('LEFTOVER_PROCESSES' if clean else 'CLEANUP_FAILED')
    rc = p.returncode
    if code is None:
        code = 'OK' if rc == 0 else (f'SIGNAL_{-rc}' if rc < 0 else f'EXIT_{rc}')
    rec = {'id': step['id'], 'exit': rc, 'code': code, 'slot': bool(slot), 'wall_seconds_outer': round(time.time() - t0, 3), 'started_at': datetime.datetime.fromtimestamp(t0, datetime.timezone.utc).isoformat(timespec='seconds'),
           'timed': step.get('timed', False), 'stdout_sha256': sha256_file(out_p), 'stderr_bytes': err_p.stat().st_size}
    if step.get('measure', True):
        rec.update(parse_time(err_p.read_text(errors='replace')[-20000:]))
    return rec


def free_port():
    s = socket.socket()
    s.bind(('127.0.0.1', 0))
    port = s.getsockname()[1]
    s.close()
    return port


# ---------- the plan ----------

class Planner:
    def __init__(self, cfg, work, run_id):
        self.c, self.w, self.run_id = cfg, Path(work), run_id
        self.bin = {b: str(Path(cfg['bin_dir']) / b) for b in BINARIES}

    def data(self, p):
        return str(Path(self.c['data_root']) / p)

    def tdir(self, pair_id, side):
        return str(self.w / 'trials' / pair_id / side)

    def store(self, pair_id, side, name='store'):
        return f'{self.tdir(pair_id, side)}/{name}'

    def bench(self, sid, side, *args, timed=False, env=None):
        e = {'MAGPIE_BENCH_PIECES': '1' if side == 'on' else '0'}
        e.update(env or {})
        return {'id': sid, 'argv': [self.bin['magpie-bench'], *args], 'env': e, 'timed': timed}

    def rest(self, sid, store):
        return {'id': sid, 'argv': ['node', str(REPO / 'bench/fair-disk.mjs'), 'rest', f'{store}.ingest.json'], 'env': {}, 'timed': False}

    def check_query(self, sid, side, p, store, out):
        # Q1..Q8 against the truth, each query once: a check of a store, never a timed result (MAGPIE_BENCH_RUNS=1).
        return self.bench(sid, side, 'query', self.data(p), store, self.c['variant'], p, out, env={'MAGPIE_BENCH_RUNS': '1'})

    def clone(self, sid, src, dst, with_state=True):
        # An APFS clone (cp -c), outside every clock; the state file goes with it (query reads <store>.ingest.json).
        argv = ['/bin/sh', '-c', 'cp -c -R "$1" "$2" && { [ "$3" = 0 ] || cp -c "$1.ingest.json" "$2.ingest.json"; }', 'clone', src, dst, '1' if with_state else '0']
        return {'id': sid, 'argv': argv, 'env': {}, 'timed': False, 'measure': False}

    def pair(self, stage, row, pid, rnd, steps_of, profile=None, kind=None, expect=None):
        order = SIDES if rnd % 2 == 1 else list(reversed(SIDES))
        return {'pair_id': pid, 'stage': stage, 'row': row, 'profile': profile, 'round': rnd, 'order': order, 'kind': kind,
                'trials': {s: {'dir': self.tdir(pid, s), 'steps': steps_of(s), 'expect': (expect or (lambda s: {}))(s)} for s in SIDES}}

    def plan(self):
        c, groups = self.c, []
        V, LR, QR, QN = c['variant'], c['load_rounds'], c['query_rounds'], c['query_repeats']
        cases = lambda p: str(self.w / 'private' / f'cases-{p}.json')
        oracle = lambda what, p: str(self.w / 'oracles' / f'{what}-{p}.json')
        # A. the sentinel
        sent = []
        for p in [x for x in SENTINEL_PROFILES if x in c['profiles']]:
            pid = f'A-{p}'
            def st(s, p=p, pid=pid):
                store = self.store(pid, s)
                return [self.bench('ingest', s, 'ingest', self.data(p), store, V, timed=True), self.rest('rest', store),
                        self.bench('kinds', s, 'g6-kinds', store, V, cases(p), f'{self.tdir(pid, s)}/kinds.json', '--repeats', str(QN), '--round', '1',
                                   '--kinds', SENTINEL_KINDS, '--oracle', oracle('kinds', p), timed=True)]
            sent.append(self.pair('A', 'sentinel', pid, 1, st, p, 'sentinel', lambda s: {'pieces': s == 'on'}))
        groups.append({'group': 'A', 'pairs': sent, 'cleanup': [f'A-{p}' for p in c['profiles'] if p in SENTINEL_PROFILES]})
        # B, C, D, J: per data set, one at a time
        for p in c['profiles']:
            pairs, keep = [], f'B-{p}-r{LR}'
            for r in range(1, LR + 1):
                pid = f'B-{p}-r{r}'
                def st(s, p=p, pid=pid, r=r):
                    store = self.store(pid, s)
                    steps = [self.bench('ingest', s, 'ingest', self.data(p), store, V, timed=True), self.rest('rest', store)]
                    if r != LR and c['truth'][p]:  # the kept round is checked by C and D in full
                        steps.append(self.check_query('check', s, p, store, f'{self.tdir(pid, s)}/check.json'))
                    return steps
                pairs.append(self.pair('B', 'load', pid, r, st, p, 'load', lambda s: {'pieces': s == 'on'}))
            kept = lambda s: self.store(keep, s)
            extra = not p.startswith('real-')
            for r in range(1, QR + 1 if c['truth'][p] else 1):  # no truth: no Q1..Q8 (the kinds and reads still run)
                pid = f'C1-{p}-r{r}'
                def st(s, p=p, pid=pid, r=r):
                    steps = [self.bench('query', s, 'query', self.data(p), kept(s), V, p, f'{self.tdir(pid, s)}/q.json', timed=True)]
                    if extra and r == 1:  # Q12..Q23: the extra load changes a store: on a clone of the kept one
                        clone = self.store(pid, s, 'clone')
                        steps += [self.clone('clone', kept(s), clone), self.bench('extra', s, 'extra', self.data(p), clone, V, timed=True),
                                  self.bench('query_extra', s, 'query-extra', self.data(p), clone, V, p, f'{self.tdir(pid, s)}/q.json', timed=True)]
                    return steps
                pairs.append(self.pair('C', 'q1-q8' + ('+q12-q23' if extra else ''), pid, r, st, p, 'q8', lambda s: {'pieces': s == 'on'}))
            for r in range(1, QR + 1):
                pid = f'C2-{p}-r{r}'
                pairs.append(self.pair('C', 'kinds', pid, r, lambda s, p=p, pid=pid, r=r: [
                    self.bench('kinds', s, 'g6-kinds', kept(s), V, cases(p), f'{self.tdir(pid, s)}/kinds.json', '--repeats', str(QN), '--round', str(r),
                               '--oracle', oracle('kinds', p), timed=True)], p, 'kinds', lambda s: {'pieces': s == 'on'}))
            for r in range(1, QR + 1):
                pid = f'D-{p}-r{r}'
                pairs.append(self.pair('D', 'reads', pid, r, lambda s, p=p, pid=pid, r=r: [
                    self.bench('reads', s, 'g6-reads', kept(s), V, cases(p), f'{self.tdir(pid, s)}/reads.json', '--repeats', str(QN),
                               '--export-repeats', '1' if r <= LR else '0', '--oracle', oracle('reads', p), timed=True)], p, 'reads', lambda s: {'pieces': s == 'on'}))
            for r in range(1, LR + 1):
                pid = f'J-{p}-r{r}'
                def st(s, p=p, pid=pid):
                    clone = self.store(pid, s, 'clone')
                    return [self.clone('clone', kept(s), clone, with_state=False),
                            self.bench('readers', s, 'g6-readers', clone, V, cases(p), f'{self.tdir(pid, s)}/readers.json', '--repeats', str(QN),
                                       '--callers', '4', '--oracle', oracle('kinds', p), timed=True)]
                pairs.append(self.pair('J', 'reader-states', pid, r, st, p, 'readers', lambda s: {'pieces': s == 'on'}))
            groups.append({'group': f'BCDJ-{p}', 'pairs': pairs, 'cleanup': [x['pair_id'] for x in pairs]})
        # E, F, G: live, upserts, restart, import, reload
        efg = []
        small = 'small' if 'small' in c['profiles'] else c['profiles'][0]
        spans_small = c['spans'].get(small, 0)
        for r in range(1, LR + 1):
            pid = f'E1-{small}-r{r}'
            def st(s, pid=pid):
                store = self.store(pid, s)
                return [self.bench('live', s, 'live', self.data(small), store, V, timed=True), self.rest('rest', store),
                        self.check_query('check', s, small, store, f'{self.tdir(pid, s)}/check.json')]
            efg.append(self.pair('E', 'live', pid, r, st, small, 'live', lambda s: {'pieces': s == 'on'}))
        for r in range(1, LR + 1):
            pid = f'E2-upserts-r{r}'
            efg.append(self.pair('E', 'upserts', pid, r, lambda s, pid=pid: [
                self.bench('upserts', s, 'g6-upserts', self.store(pid, s), V, f'{self.tdir(pid, s)}/upserts.json', *c['upserts_args'], timed=True)],
                None, 'upserts', lambda s: {'pieces': s == 'on'}))
        for r in range(1, LR + 1):
            pid = f'F1-{small}-r{r}'
            def st(s, pid=pid):
                store = self.store(pid, s)
                return [self.bench('live', s, 'live', self.data(small), store, V, timed=True, env={'MAGPIE_BENCH_REOPEN_AT': str(spans_small)}),
                        self.rest('rest', store), self.check_query('check', s, small, store, f'{self.tdir(pid, s)}/check.json'),
                        self.bench('hours', s, 'hours', store)]
            efg.append(self.pair('F', 'restart-live', pid, r, st, small, 'restart', lambda s: {'pieces': s == 'on'}))
            pid = f'F2-{small}-r{r}'
            def st2(s, pid=pid):
                store = self.store(pid, s)
                return [self.bench('ingest', s, 'ingest', self.data(small), store, V, timed=True, env={'MAGPIE_BENCH_REOPEN_AT': str(max(1, spans_small // 2))}),
                        self.rest('rest', store), self.check_query('check', s, small, store, f'{self.tdir(pid, s)}/check.json'),
                        self.bench('hours', s, 'hours', store)]
            efg.append(self.pair('F', 'restart-load', pid, r, st2, small, 'restart', lambda s: {'pieces': s == 'on'}))
        for p in [x for x in ['small', 'real-lmcache'] if x in c['profiles']]:
            for r in range(1, LR + 1):
                pid = f'G1-{p}-r{r}'
                def st(s, p=p, pid=pid):
                    return [{'id': 'import', 'timed': True, 'measure': False, 'ports': True,
                             'argv': ['/bin/sh', str(REPO / 'bench/import/run.sh'), p, '256'],
                             'env': {'PIECES': '1' if s == 'on' else '0', 'FAIR_PREBUILT': '1', 'GATE6_BIN': c['bin_dir'], 'GATE6_DATA': c['data_root'],
                                     'GATE6_WORK': self.store(pid, s, 'import'), 'GATE6_VARIANT': V, 'RESULTS': self.tdir(pid, s)}}]
                efg.append(self.pair('G', 'import-twice', pid, r, st, p, 'import', lambda s: {'pieces': s == 'on'}))
            for r in range(1, LR + 1):
                pid = f'G2-{p}-r{r}'
                efg.append(self.pair('G', 'reimport', pid, r, lambda s, p=p, pid=pid: [
                    self.bench('reimport', s, 'reimport', self.data(p), self.store(pid, s), V, timed=True)], p, 'reimport', lambda s: {'pieces': s == 'on'}))
        groups.append({'group': 'EFG', 'pairs': efg, 'cleanup': [x['pair_id'] for x in efg]})
        # H: scale. The canonical layout (one indexing thread, time order) in every round, with its destructive
        # operations on clones; the eight-thread default, the four-thread case and an interleaved stress shape once.
        hp = []
        sc = ['--spans', str(c['scale_spans']), '--span-bytes', '1000', '--seed', '1', '--durability', 'none', '--zstd-level', '9',
              '--block-bytes', '1048576', '--heap-mb', '1024', '--commit-mb', '256', '--max-rss-gb', '6', '--min-free-disk-gb', str(c['scale_min_free_gb']),
              '--conc-secs', str(c['scale_conc_secs'])]
        pieces_flag = lambda s: ['--pieces'] if s == 'on' else []
        scale = lambda sid, s, *a, timed=True: {'id': sid, 'argv': [self.bin['magpie-scale'], *a, *pieces_flag(s)], 'env': {}, 'timed': timed}
        for r in range(1, LR + 1):
            pid = f'H1-canonical-r{r}'
            def st(s, pid=pid):
                store, td = self.store(pid, s), self.tdir(pid, s)
                return [scale('run', s, 'run', *sc, '--threads', '1', '--store', store, '--keep', '--out', f'{td}/run.json'),
                        scale('segments', s, 'segments', '--store', store, '--out', f'{td}/segments.json', timed=False),
                        scale('pages', s, 'pages', '--store', store, '--out', f'{td}/pages.json'),
                        self.clone('clone_delete', store, self.store(pid, s, 'delete'), with_state=False),
                        scale('delete', s, 'delete', '--store', self.store(pid, s, 'delete'), '--user', 'user_0', '--out', f'{td}/delete.json'),
                        self.clone('clone_retention', store, self.store(pid, s, 'retention'), with_state=False),
                        scale('retention', s, 'retention', '--store', self.store(pid, s, 'retention'), '--keep-share', '0.5', '--steps', '1', '--out', f'{td}/retention.json')]
            hp.append(self.pair('H', 'scale-canonical', pid, r, st, None, 'scale', lambda s: {'pieces': s == 'on'}))
        for name, extra_args in [('H2-threads8', ['--threads', '8']), ('H3-threads4', ['--threads', '4']), ('H4-interleaved', ['--threads', '4', '--interleave', '64'])]:
            pid = f'{name}-r1'
            def st(s, pid=pid, extra_args=extra_args):
                store, td = self.store(pid, s), self.tdir(pid, s)
                return [scale('run', s, 'run', *sc, *extra_args, '--store', store, '--keep', '--out', f'{td}/run.json'),
                        scale('segments', s, 'segments', '--store', store, '--out', f'{td}/segments.json', timed=False)]
            hp.append(self.pair('H', name.split('-', 1)[1], pid, 1, st, None, 'scale', lambda s: {'pieces': s == 'on'}))
        groups.append({'group': 'H', 'pairs': hp, 'cleanup': [x['pair_id'] for x in hp]})
        # I: bigtrace (fixed work: timing rounds) with the F35 texts and with repeated history; updates and soak for
        # a fixed time (throughput and stability, not the same comparison).
        ip = []
        stress = lambda sid, s, *a: {'id': sid, 'argv': [self.bin['magpie-stress'], *a, *pieces_flag(s)], 'env': {}, 'timed': True}
        for wl in ['plain', 'repeated-history']:
            for r in range(1, LR + 1):
                pid = f'I1-bigtrace-{wl}-r{r}'
                ip.append(self.pair('I', f'bigtrace-{wl}', pid, r, lambda s, pid=pid, wl=wl: [
                    stress('bigtrace', s, 'bigtrace', '--workload', wl, '--work-dir', self.store(pid, s, 'work'), '--out', f'{self.tdir(pid, s)}/bigtrace.json', *c['bigtrace_args'])],
                    None, 'stress', lambda s, wl=wl: {'pieces': s == 'on', 'workload': wl}))
        for cmd in ['updates', 'soak']:
            pid = f'I2-{cmd}-r1'
            ip.append(self.pair('I', f'{cmd}-{c["stress_secs"]}s', pid, 1, lambda s, pid=pid, cmd=cmd: [
                stress(cmd, s, cmd, '--secs', str(c['stress_secs']), '--workload', 'repeated-history', '--work-dir', self.store(pid, s, 'work'), '--out', f'{self.tdir(pid, s)}/{cmd}.json')],
                None, 'stress', lambda s: {'pieces': s == 'on', 'workload': 'repeated-history'}))
        groups.append({'group': 'I', 'pairs': ip, 'cleanup': [x['pair_id'] for x in ip]})
        return groups


# Rows of the matrix that cannot run yet, with the specific blocker (docs/gate6/acceptance.md). The report shows them.
BLOCKED = [
    {'row': 'F3 small writer cache (lost sharing)', 'stage': 'F', 'blocker': 'no option sets the byte limit of the writer cache W: design step 2 adds it'},
    {'row': 'F4 a trace that grows over the cache (lost sharing)', 'stage': 'F', 'blocker': 'no option sets the byte limit of the writer cache W: design step 2 adds it'},
    {'row': 'J first query after a merge', 'stage': 'J', 'blocker': 'no public call forces a merge of a store; needs an integration hook (design step 7)'},
    {'row': 'W/R/S allocator ledger (G6-BUDGET)', 'stage': 'all', 'blocker': 'the byte-lease primitive and whole-process allocation recorder of design step 1 do not exist yet'},
    {'row': 'J S3 cold requests', 'stage': 'J', 'blocker': 'needs the real S3 account (docs/LAUNCH.md); not certified by this runner'},
]


# ---------- manifest ----------

def load_manifest(path, check=True):
    path = Path(path)
    m = read_json(path)
    if m.get('schema') != MANIFEST_SCHEMA:
        die(f'{path}: not a gate 6 manifest ({m.get("schema")})')
    if check:
        side = path.with_name(path.name + '.sha256')
        if not side.exists() or side.read_text().split()[0] != sha256_file(path):
            die(f'{path}: its sha256 is not the one prepare wrote ({side}): the manifest changed', 3)
        if sha256_file(Path(__file__).resolve()) != m['runner']['run_py_sha256']:
            die('bench/gate6/run.py changed after prepare: prepare again (a changed harness is another run)', 3)
        if sha256_file(HERE / 'rules.json') != m['rules']['sha256']:
            die('bench/gate6/rules.json changed after prepare: the rules are frozen before the first trial', 3)
        tok = Path(m['work']) / TOKEN
        if not tok.is_file() or tok.read_text().strip() != m['run_id']:
            die(f"{m['work']}: not the work folder of run {m['run_id']}", 3)
    return m


def check_binaries(m):
    bad = []
    for b, rec in m['binaries'].items():
        if not Path(rec['path']).is_file() or sha256_file(rec['path']) != rec['sha256']:
            bad.append(b)
    if bad:
        die(f'binaries changed since prepare: {bad} (no build between sides or rounds)', 3)


def check_inputs(m, profiles):
    for p in profiles:
        for name, rec in m['inputs'].get(p, {}).items():
            st = os.stat(rec['path'])
            if st.st_size != rec['bytes'] or int(st.st_mtime) != rec['mtime']:
                die(f'input {p}/{name} changed since prepare (size or time)', 3)


def cmd_prepare(a):
    work = Path(a.work).resolve()
    if inside(work, REPO):
        die(f'--work {work} is inside the checkout: private case files must never be near results/ or git')
    if work.exists():
        if any(work.iterdir()):
            die(f'--work {work} exists and is not empty: give a new or empty folder (mktemp -d)')
    else:
        work.mkdir(parents=False)
    run_id = f"g6-{datetime.datetime.now().strftime('%Y%m%dT%H%M%S')}-{os.getpid()}-{os.urandom(3).hex()}"
    (work / TOKEN).write_text(run_id + '\n')
    for d in ['trials', 'results', 'checkpoints', 'private', 'oracles', 'logs']:
        make_owned(work / d, run_id, work)
    bins = {}
    for b in BINARIES:
        p = Path(a.bin_dir) / b
        if not p.is_file():
            die(f'{p}: missing (build first: cargo build --release -p magpie-bench -p magpie-scale -p magpie-stress -p magpie-server)')
        data = p.read_bytes()
        if TEST_FEATURE_MARK in data:
            die(f'{p} was built with the test feature pieces-default: timing needs the release build, the runtime option is the only switch')
        bins[b] = {'path': str(p.resolve()), 'sha256': hashlib.sha256(data).hexdigest(), 'bytes': len(data)}
    profiles = a.profiles.split(',') if a.profiles else PROFILES
    unknown = [p for p in profiles if p not in PROFILES]
    if unknown:
        die(f'unknown profiles {unknown} (the seven of the gate: {PROFILES})')
    inputs, spans, truth = {}, {}, {}
    for p in profiles:
        d = Path(a.data_root) / p
        # A real data set may come without a truth (real-swe-smith-full-history has spans.ndjson only): then its
        # answers are checked by parity with the off store only, and Q1..Q8 do not run on it (the report says so).
        truth[p] = (d / 'truth.json').is_file() or not p.startswith('real-')
        if not truth[p]:
            print(f'gate6: {p}: no truth.json: parity with the off store only, no Q1..Q8 rows', file=sys.stderr)
        need = (INPUTS[:3] if truth[p] else INPUTS[:1]) + ([] if p.startswith('real-') else INPUTS[3:])
        inputs[p] = {}
        for name in need:
            f = d / name
            if not f.is_file():
                die(f'{f}: missing. Make the inputs before prepare (bench/gen.mjs, bench/real/, bench/q4-ref.mjs, bench/extra.mjs)')
            h, lines = sha256_file(f, with_lines=True)
            st = f.stat()
            inputs[p][name] = {'path': str(f.resolve()), 'sha256': h, 'bytes': st.st_size, 'lines': lines, 'mtime': int(st.st_mtime)}
        spans[p] = inputs[p]['spans.ndjson']['lines']
    dry = a.dry
    cfg = {'bin_dir': str(Path(a.bin_dir).resolve()), 'data_root': str(Path(a.data_root).resolve()), 'variant': a.variant, 'profiles': profiles,
           'load_rounds': a.load_rounds, 'query_rounds': a.query_rounds, 'query_repeats': a.query_repeats, 'seed': a.seed, 'spans': spans, 'truth': truth,
           'scale_spans': a.scale_spans, 'scale_min_free_gb': 1 if dry else 25, 'scale_conc_secs': 2 if dry else 20, 'stress_secs': a.stress_secs,
           'bigtrace_args': ['--sizes', '300,1000', '--span-mb', '1'] if dry else [],
           'upserts_args': ['--traces', '64', '--children', '3', '--stream', '64'] if dry else ['--traces', '2000', '--children', '6', '--stream', '2000'],
           'per_kind': a.per_kind, 'max_load': a.max_load, 'step_cap_seconds': a.step_cap_seconds, 'dry': dry,
           'slot': None if a.slot == 'none' else (a.slot or default_slot())}
    # The case files: made here, outside quiet time, from the hashed inputs (private: words and ids of the data).
    cases = {}
    for p in profiles:
        out = work / 'private' / f'cases-{p}.json'
        rec = run_step({'id': f'cases-{p}', 'argv': [bins['magpie-bench']['path'], 'g6-cases', str(Path(a.data_root) / p), str(out), '--seed', str(a.seed), '--per-kind', str(a.per_kind)],
                        'env': {}, 'measure': False}, work / 'logs', 7200, cfg['slot'])
        if rec['code'] != 'OK':
            die(f'g6-cases {p} failed ({rec["code"]}): {work}/logs/cases-{p}.err')
        cases[p] = {'path': str(out), 'sha256': sha256_file(out), 'per_kind': read_json(out)['cases_per_kind']}
    m = build_manifest(run_id, work, cfg, bins, inputs, cases)
    mp = Path(a.manifest)
    if not inside(mp.parent, work):
        die('--manifest must be inside --work')
    write_atomic(mp, m)
    mp.chmod(0o444)
    write_atomic(mp.with_name(mp.name + '.sha256'), sha256_file(mp) + '  ' + mp.name + '\n')
    n = sum(len(g['pairs']) for g in m['groups'])
    print(json.dumps({'manifest': str(mp), 'run_id': run_id, 'pairs': n, 'profiles': profiles, 'need_bytes': m['need_bytes'], 'dry': dry}))


def build_manifest(run_id, work, cfg, bins, inputs, cases):
    """The manifest (bench/gate6/manifest.schema.json): the plan with every exact command, and what it rests on."""
    dry, profiles = cfg['dry'], cfg['profiles']
    groups = Planner(cfg, work, run_id).plan()
    raw = max((inputs[p]['spans.ndjson']['bytes'] for p in profiles), default=0)
    # Disk: the stores of one data set on both sides, kept and in flight (a store is under its raw bytes), plus the
    # 10 M scale stores, plus a reserve. APFS clones cost nothing until written.
    need = int(4 * raw + (0 if dry else 2 * 1.5 * cfg['scale_spans'] * 1000) + (2 if dry else 25) * (1 << 30))
    return {'schema': MANIFEST_SCHEMA, 'run_id': run_id, 'created_at': now(), 'work': str(work), 'dry': dry,
         'git': {'commit': git('rev-parse', 'HEAD'), 'dirty': bool(git('status', '--porcelain'))},
         'host': {'os': tool('uname', '-a'), 'cpus': os.cpu_count(), 'memsize': tool('sysctl', '-n', 'hw.memsize'), 'power': (tool('pmset', '-g', 'batt') or '').splitlines()[:1]},
         'tools': {'rustc': tool('rustc', '--version'), 'cargo': tool('cargo', '--version'), 'node': tool('node', '--version'), 'python': sys.version.split()[0],
                   'sdkroot': os.environ.get('SDKROOT'), 'cargo_lock_sha256': sha256_file(REPO / 'Cargo.lock')},
         'runner': {'run_py_sha256': sha256_file(Path(__file__).resolve()), 'bench_sha256': {f: sha256_file(REPO / f) for f in [
             'bench/magpie/src/main.rs', 'bench/magpie/src/gate6.rs', 'bench/import/run.sh', 'bench/scale/src/main.rs', 'stress/src/main.rs', 'bench/fair-disk.mjs']}},
         'rules': {'sha256': sha256_file(HERE / 'rules.json'), 'frozen': read_json(HERE / 'rules.json')},
         'config': cfg, 'binaries': bins, 'inputs': inputs, 'cases': cases, 'need_bytes': need, 'groups': groups, 'blocked': BLOCKED,
         'order': 'sentinel (A) -> per data set: loads (B), Q1-Q8 (+Q12-Q23) and kinds (C), reads (D), reader states (J) -> live, upserts, restart (E, F), import and reload (G) -> scale (H) -> bigtrace and stress (I)'}


# ---------- trials ----------

def expect_check(m, pair, side, recs):
    """The runtime option and validity checks of one side, from its own output files. Returns a list of problems."""
    t = pair['trials'][side]
    td, want, kind, problems = Path(t['dir']), t['expect'], pair['kind'], []
    want_pieces = want.get('pieces')

    def jf(name):
        p = td / name
        return read_json(p) if p.is_file() else None

    def need(cond, code):
        if not cond:
            problems.append(code)

    sidecar = lambda: jf('store.ingest.json')
    if kind in ('load', 'sentinel', 'live', 'restart'):
        s = sidecar()
        need(s is not None, 'NO_STATE_FILE')
        if s:
            need(s.get('pieces') == want_pieces, 'PIECES_OPTION_MISMATCH')
            need(s.get('pieces_default_build') is False, 'TEST_FEATURE_BUILD')
            need(isinstance(s.get('snap'), dict), 'NO_AT_REST_SNAPSHOT')
            need((s.get('snap') or {}).get('complete') is True, 'DISK_SNAPSHOT_INCOMPLETE')
            if kind in ('load', 'sentinel'):
                need(s.get('spans') == m['config']['spans'].get(pair['profile']), 'SPAN_COUNT')
    for name, key in [('kinds.json', None), ('reads.json', None), ('readers.json', None), ('upserts.json', None)]:
        v = jf(name)
        if v is not None:
            need(v.get('status') == 'ok', f'WRONG_ANSWER_{name}')
            need(v.get('pieces') == want_pieces, f'PIECES_OPTION_MISMATCH_{name}')
            need(v.get('pieces_default_build') is False, 'TEST_FEATURE_BUILD')
    if kind == 'q8':
        q = jf('q.json')
        need(q is not None, 'NO_QUERY_RESULT')
        if q:
            need(q.get('pieces') == want_pieces, 'PIECES_OPTION_MISMATCH')
            need(all(x.get('ok') is True for x in q.get('queries', {}).values()) and len(q.get('queries', {})) >= 8, 'WRONG_ANSWER_Q')
    if kind == 'import':
        res = list(td.glob('import-*.json'))
        need(len(res) == 1, 'NO_IMPORT_RESULT')
        if res:
            v = read_json(res[0])
            need(v.get('pieces') == want_pieces, 'PIECES_OPTION_MISMATCH')
            need(all(v.get('checks', {}).values()) and v['export_sha256']['equal'] and v['export_sha256']['equal_after_the_second_import'], 'WRONG_ANSWER_IMPORT')
    if kind == 'reimport':
        v = jf('store.reimport.json')
        need(v is not None and v.get('pieces') == want_pieces, 'PIECES_OPTION_MISMATCH')
    if kind == 'scale':
        v = jf('run.json')
        need(v is not None and v.get('flags', {}).get('pieces') == want_pieces, 'PIECES_OPTION_MISMATCH')
        need(v is not None and v.get('ok') is True, 'WRONG_ANSWER_SCALE')
        for name in ['delete.json', 'retention.json']:
            d = jf(name)
            if d is not None:
                need(d.get('pieces') == want_pieces and d.get('pass') is True, f'SCALE_{name}')
    if kind == 'stress':
        res = [p for p in td.glob('*.json')]
        need(len(res) == 1, 'NO_STRESS_RESULT')
        if res:
            v = read_json(res[0])
            need(v.get('pieces') == want_pieces, 'PIECES_OPTION_MISMATCH')
            need(v.get('workload') == want.get('workload'), 'WORKLOAD_MISMATCH')
            need(v.get('pass') is True, 'STRESS_FAILED')
    for r in recs:
        need(r['code'] == 'OK', f"STEP_{r['id']}_{r['code']}")
    return problems


# The small result files of a side, kept before its stores go: the state and result JSON files of the commands and
# the trace-hour counts (`hours.out`, one JSON line of counts). Never stdout/stderr of other steps (a real-* step's
# error text can quote data) and never a store.
KEPT_OUT = ('hours.out',)


def keep_results(td, dst):
    dst.mkdir(parents=True)
    kept = []
    for f in sorted(Path(td).iterdir()):
        if f.is_file() and not f.is_symlink() and (f.suffix == '.json' or f.name in KEPT_OUT):
            shutil.copy2(f, dst / f.name)
            kept.append(f.name)
    return kept


def run_pair(m, pair, cap, log):
    run_id, work = m['run_id'], m['work']
    pdir = Path(work) / 'trials' / pair['pair_id']
    rdir = Path(work) / 'results' / pair['pair_id']
    for d in (pdir, rdir):
        if d.exists():
            rm_owned(d, run_id, work)  # a half pair from an interrupted run: again from the start
    make_owned(pdir, run_id, work)
    make_owned(rdir, run_id, work)
    out = {'pair_id': pair['pair_id'], 'stage': pair['stage'], 'row': pair['row'], 'profile': pair['profile'], 'round': pair['round'],
           'order': pair['order'], 'started_at': now(), 'sides': {}}
    for side in pair['order']:
        t = pair['trials'][side]
        td = Path(t['dir'])
        td.mkdir()
        recs = []
        for step in t['steps']:
            if step.get('ports'):
                step = {**step, 'env': {**step['env'], 'GATE6_HTTP_PORT': str(free_port()), 'GATE6_GRPC_PORT': str(free_port())}}
            # the slot wrapper only outside the quiet window: in a dry run (the window itself has nothing else running)
            rec = run_step(step, td, cap, m['config'].get('slot') if m['dry'] else None)
            recs.append(rec)
            log(f"{pair['pair_id']} {side} {step['id']}: {rec['code']} {rec.get('real_seconds') or rec['wall_seconds_outer']} s")
            if rec['code'] != 'OK':
                break
        problems = expect_check(m, pair, side, recs)
        kept = keep_results(td, rdir / side)
        out['sides'][side] = {'steps': recs, 'problems': problems, 'ok': not problems, 'kept_files': kept}
        if problems:
            break
    out['finished_at'] = now()
    out['ok'] = all(s['ok'] for s in out['sides'].values()) and len(out['sides']) == 2
    return out


def checkpoint_path(m, pair_id):
    return Path(m['work']) / 'checkpoints' / f'{pair_id}.json'


def run_groups(m, group_names, args, log):
    cap = m['config']['step_cap_seconds']
    dry = m['dry']
    for g in m['groups']:
        if g['group'] not in group_names:
            continue
        for pair in g['pairs']:
            cp = checkpoint_path(m, pair['pair_id'])
            if cp.exists() and read_json(cp).get('ok') and pair['pair_id'] not in args.redo:
                continue
            check_binaries(m)
            if pair['profile']:
                check_inputs(m, [pair['profile']])
            ok, rec = preflight(m['work'], 0, m['config']['max_load'], check_load=False)  # between pairs: power and other processes
            if not ok and not dry:
                write_atomic(Path(m['work']) / 'logs' / f"preflight-stop-{int(time.time())}.json", rec)
                die(f"the machine is not quiet any more before {pair['pair_id']}: {[p['code'] + ': ' + p['detail'] for p in rec['problems']]}", 4)
            res = run_pair(m, pair, cap, log)
            res['preflight_between_pairs'] = {'ok': ok, 'problems': rec['problems'], 'enforced': not dry}
            write_atomic(cp, res)
            if not res['ok']:
                codes = {s: v['problems'] for s, v in res['sides'].items()}
                validity = any(c.startswith(('WRONG_ANSWER', 'PIECES_OPTION', 'TEST_FEATURE', 'SPAN_COUNT', 'WORKLOAD')) for v in codes.values() for c in v)
                log(f"{pair['pair_id']}: FAILED {codes}")
                if validity or not args.keep_going:
                    die(f"{pair['pair_id']} failed: {codes} (checkpoint {cp}); fix it, then run again (complete pairs are kept)", 1)
        # the stores of a finished group: removed (only folders this run made)
        if all(checkpoint_path(m, p['pair_id']).exists() and read_json(checkpoint_path(m, p['pair_id'])).get('ok') for p in g['pairs']):
            for pid in g['cleanup']:
                d = Path(m['work']) / 'trials' / pid
                if d.exists() and not args.keep_stores:
                    rm_owned(d, m['run_id'], m['work'])


def stage_start(a, stages):
    m = load_manifest(a.manifest)
    check_binaries(m)
    need = m['need_bytes']
    ok, rec = preflight(m['work'], need, m['config']['max_load'])
    write_atomic(Path(m['work']) / 'logs' / f"preflight-{'-'.join(stages)}-{int(time.time())}.json", rec)
    if not ok:
        msg = '; '.join(p['code'] + ': ' + p['detail'] for p in rec['problems'])
        if not m['dry']:
            die(f'pre-flight refused: {msg}', 4)
        print(f'gate6: DRY RUN: pre-flight problems ignored ({msg}); nothing of this run is a result', file=sys.stderr)
    logf = open(Path(m['work']) / 'logs' / 'run.log', 'a')

    def log(s):
        line = f'{now()} {s}'
        print(line, flush=True)
        logf.write(line + '\n')
        logf.flush()
    return m, log


def cmd_sentinel(a):
    m, log = stage_start(a, ['A'])
    need_oracles(m, [p for p in SENTINEL_PROFILES if p in m['config']['profiles']])
    run_groups(m, ['A'], a, log)
    print(json.dumps({'sentinel': 'done', 'checkpoints': str(Path(m['work']) / 'checkpoints')}))


def need_oracles(m, profiles):
    v = Path(m['work']) / 'oracles' / 'verify.json'
    if not v.exists():
        die('no oracles: run `verify` first (outside quiet time)', 2)
    done = read_json(v)
    missing = [p for p in profiles if done.get('profiles', {}).get(p, {}).get('ok') is not True]
    if missing:
        die(f'verify did not pass for {missing}', 2)
    for p in profiles:
        for what in ['kinds', 'reads']:
            f = Path(m['work']) / 'oracles' / f'{what}-{p}.json'
            if sha256_file(f) != done['profiles'][p][f'{what}_sha256']:
                die(f'{f} changed after verify', 3)


def cmd_measure(a):
    m, log = stage_start(a, ['measure'])
    need_oracles(m, m['config']['profiles'])
    names = [g['group'] for g in m['groups'] if g['group'] != 'A']
    if a.only:
        names = [n for n in names if any(n == o or n.startswith(o) for o in a.only.split(','))]
    t0 = time.time()
    run_groups(m, names, a, log)
    log(f'measure: done in {time.time() - t0:.0f} s')


def cmd_verify(a):
    """Outside quiet time: one untimed load per side and data set, the oracle answers from the off store (checked
    against the truth by Q1..Q8), the on store compared with them. Optional: the prepared test executables."""
    m = load_manifest(a.manifest)
    check_binaries(m)
    work, run_id = Path(m['work']), m['run_id']
    vp = work / 'oracles' / 'verify.json'
    done = read_json(vp) if vp.exists() else {'profiles': {}}
    pl = Planner(m['config'], work, run_id)
    V = m['config']['variant']
    for p in m['config']['profiles']:
        if done['profiles'].get(p, {}).get('ok'):
            continue
        cases = m['cases'][p]['path']
        if sha256_file(cases) != m['cases'][p]['sha256']:
            die(f'{cases} changed after prepare', 3)
        vdir = work / 'trials' / f'verify-{p}'
        if vdir.exists():
            rm_owned(vdir, run_id, work)
        make_owned(vdir, run_id, work)
        res = {'ok': False, 'steps': []}
        for side in ['off', 'on']:
            sd = vdir / side
            sd.mkdir()
            store = str(sd / 'store')
            orc = lambda what: str(work / 'oracles' / f'{what}-{p}.json')
            o = [] if side == 'off' else ['--oracle']
            steps = [pl.bench('ingest', side, 'ingest', pl.data(p), store, V), pl.rest('rest', store)]
            if m['config']['truth'][p]:
                steps.append(pl.check_query('truth', side, p, store, str(sd / 'q.json')))
            steps += [pl.bench('kinds', side, 'g6-kinds', store, V, cases, orc('kinds') if side == 'off' else str(sd / 'kinds.json'), '--repeats', '0', *(o + [orc('kinds')] if o else [])),
                     pl.bench('reads', side, 'g6-reads', store, V, cases, orc('reads') if side == 'off' else str(sd / 'reads.json'), '--repeats', '0', *(o + [orc('reads')] if o else []))]
            for st in steps:
                rec = run_step(st, sd, m['config']['step_cap_seconds'], m['config'].get('slot'))
                res['steps'].append({'side': side, **rec})
                print(f"verify {p} {side} {st['id']}: {rec['code']}", flush=True)
                if rec['code'] != 'OK':
                    break
            if any(s['code'] != 'OK' for s in res['steps']):
                break
        res['ok'] = all(s['code'] == 'OK' for s in res['steps']) and len(res['steps']) == 2 * len(steps)
        res['truth_checked'] = m['config']['truth'][p]
        if res['ok']:
            res['kinds_sha256'] = sha256_file(work / 'oracles' / f'kinds-{p}.json')
            res['reads_sha256'] = sha256_file(work / 'oracles' / f'reads-{p}.json')
        rm_owned(vdir, run_id, work)
        done['profiles'][p] = res
        write_atomic(vp, done)
        if not res['ok']:
            die(f'verify {p}: failed (see the steps in {vp}); on and off disagree or the truth does not hold', 1)
    tests = []
    if a.test_build_json:
        for line in Path(a.test_build_json).read_text().splitlines():
            try:
                j = json.loads(line)
            except ValueError:
                continue
            if j.get('reason') == 'compiler-artifact' and j.get('executable') and j.get('profile', {}).get('test'):
                tests.append(j['executable'])
        for exe in tests:
            rec = run_step({'id': 'test-' + Path(exe).name, 'argv': [exe, '--test-threads=2'], 'env': {}, 'measure': False}, work / 'logs', m['config']['step_cap_seconds'], m['config'].get('slot'))
            done.setdefault('tests', []).append({'exe': Path(exe).name, 'sha256': sha256_file(exe), 'code': rec['code']})
            print(f"verify test {Path(exe).name}: {rec['code']}", flush=True)
    else:
        done['tests'] = 'not run: no --test-build-json (cargo test --release --no-run --message-format=json)'
    write_atomic(vp, done)
    bad = [t for t in done['tests'] if isinstance(t, dict) and t['code'] != 'OK'] if isinstance(done['tests'], list) else []
    print(json.dumps({'verify': 'done', 'profiles': {p: v['ok'] for p, v in done['profiles'].items()}, 'tests_failed': len(bad)}))
    if bad:
        sys.exit(1)


def cmd_preflight(a):
    m = load_manifest(a.manifest)
    ok, rec = preflight(m['work'], m['need_bytes'], m['config']['max_load'])
    print(json.dumps(rec, indent=1))
    sys.exit(0 if ok else 1)


# ---------- the report ----------

def med(v):
    v = [x for x in v if x is not None]
    return statistics.median(v) if v else None


def verdict(ratios, line, below=False):
    """PASS when every paired round is at or under the line (strictly under for `below`), FAIL when every round is
    over it, OPEN when they straddle it or a round is missing."""
    rs = [r for r in ratios if r is not None]
    if not rs or len(rs) != len(ratios):
        return 'NOT RUN'
    good = [(r < line) if below else (r <= line) for r in rs]
    return 'PASS' if all(good) else 'FAIL' if not any(good) else 'OPEN'


def ratio(on, off):
    return None if on is None or off in (None, 0) else on / off


def side_dir(m, pid, side):
    """Where the kept result files of a side are (`keep_results`); the trial folder itself is deleted with its stores."""
    return Path(m['work']) / 'results' / pid / side


def side_file(m, pid, side, name):
    p = side_dir(m, pid, side) / name
    return read_json(p) if p.is_file() else None


def steps_of(cp, side, sid):
    for s in cp['sides'].get(side, {}).get('steps', []):
        if s['id'] == sid:
            return s
    return None


class Report:
    def __init__(self, m):
        self.m = m
        self.cps = {}
        for g in m['groups']:
            for p in g['pairs']:
                f = checkpoint_path(m, p['pair_id'])
                if f.exists():
                    self.cps[p['pair_id']] = read_json(f)
        self.rows, self.rules, self.lines = [], [], []

    def pairs(self, stem):
        """The rounds of ONE row: pair ids `<stem>r<N>` exactly. A plain prefix also took other rows: `D-real-swe-smith-`
        is the start of `D-real-swe-smith-full-history-r1`, `B-real-lmcache-` of `B-real-lmcache-new-r1` (seen in a dry run)."""
        return [p for g in self.m['groups'] for p in g['pairs'] if re.fullmatch(re.escape(stem) + r'r\d+', p['pair_id'])]

    def rounds(self, prefix, metric):
        """One (off, on, ratio) per round of the pairs with this id prefix; None where a pair did not complete."""
        out = []
        for p in self.pairs(prefix):
            cp = self.cps.get(p['pair_id'])
            if not cp or not cp.get('ok'):
                out.append((None, None, None))
                continue
            off, on = metric(p, cp, 'off'), metric(p, cp, 'on')
            out.append((off, on, ratio(on, off)))
        return out

    def rule(self, rid, scope, rounds, line, below=False, unit=''):
        v = verdict([r[2] for r in rounds], line, below) if rounds else 'NOT RUN'
        self.rules.append({'rule': rid, 'scope': scope, 'line': line, 'verdict': v, 'rounds': [r[2] for r in rounds],
                           'median_ratio': med([r[2] for r in rounds]), 'off_median': med([r[0] for r in rounds]), 'on_median': med([r[1] for r in rounds]), 'unit': unit})

    def build(self):
        m, c = self.m, self.m['config']
        small = 'small' if 'small' in c['profiles'] else c['profiles'][0]  # as the planner picks it for E and F
        sidecar = lambda name='store.ingest.json': (lambda p, cp, s: (side_file(m, p['pair_id'], s, name) or {}))
        # B: loads
        for prof in c['profiles']:
            pre = f'B-{prof}-'
            secs = self.rounds(pre, lambda p, cp, s: sidecar()(p, cp, s).get('ingest_seconds'))
            peak = self.rounds(pre, lambda p, cp, s: (steps_of(cp, s, 'ingest') or {}).get('peak_memory_footprint_bytes'))
            snapv = lambda key: self.rounds(pre, lambda p, cp, s: (((sidecar()(p, cp, s).get('snap') or {}).get(key)) or {}).get('bytes'))
            if prof == 'real-wildchat':
                self.rule('G6-WILDCHAT-LOAD', f'B {prof}', secs, 1.2, unit='s')
            else:
                self.rows.append({'row': f'B load {prof}', 'rounds': [r[2] for r in secs], 'median_ratio': med([r[2] for r in secs]), 'off': med([r[0] for r in secs]), 'on': med([r[1] for r in secs]), 'unit': 's', 'rule': 'none (reported)'})
            self.rule('G6-LOAD-PEAK', f'B {prof}', peak, 1.25, unit='bytes')
            self.rule('G6-BYTES', f'B {prof} W (folder_file_bytes)', snapv('folder_file_bytes'), 1.0, below=True, unit='bytes')
            self.rule('G6-BYTES', f'B {prof} L (published_file_bytes)', snapv('published_file_bytes'), 1.0, below=True, unit='bytes')
            # C: kinds
            kinds = sorted({k for g in m['cases'][prof]['per_kind'] for k in [g]})
            for kind in kinds:
                if not m['cases'][prof]['per_kind'].get(kind):
                    self.rows.append({'row': f'C kind {kind} {prof}', 'note': 'no case of this kind in the data (no meaningful generated query)', 'rule': 'n/a'})
                    continue
                for mode in ['count', 'newest50', 'threaded_count']:
                    def summ(p, cp, s, kind=kind, mode=mode):
                        v = side_file(m, p['pair_id'], s, 'kinds.json')
                        if not v:
                            return None
                        meds = [med(r['warm_ms']) for r in v['results'] if r['kind'] == kind and r['key'].endswith('/' + mode)]
                        return sum(meds) if meds and None not in meds else None
                    rr = self.rounds(f'C2-{prof}-', summ)
                    scope = f'C {prof} {kind} {mode}'
                    if kind in WORD_KINDS:
                        self.rule('G6-WORD', scope, rr, 1.2, unit='ms')
                    real = prof.startswith('real-')
                    if kind == 'phrase_trace' and real:
                        self.rule('G6-TRACE-PHRASE', scope, rr, 1.5, unit='ms')
                    if kind == 'phrase_user' and real:
                        self.rule('G6-USER-PHRASE', scope, rr, 3.0, unit='ms')
                    if real:
                        self.rule('G6-KIND3', scope, rr, 3.0, unit='ms')
                    elif kind not in WORD_KINDS:
                        self.rows.append({'row': scope, 'rounds': [r[2] for r in rr], 'median_ratio': med([r[2] for r in rr]), 'off': med([r[0] for r in rr]), 'on': med([r[1] for r in rr]), 'unit': 'ms', 'rule': 'none (not real data)'})
            if not c['truth'].get(prof, True):
                self.rows.append({'row': f'C {prof} Q1-Q8', 'note': 'no truth.json for this data set: not run; its kinds and reads are checked by parity with the off store only', 'rule': 'G6-CORRECT (parity only)'})
            # C: Q1..Q8 (+Q12..Q23) warm medians, reported
            for q in [f'Q{i}' for i in list(range(1, 9)) + list(range(12, 24))]:
                rr = self.rounds(f'C1-{prof}-', lambda p, cp, s, q=q: med(((side_file(m, p['pair_id'], s, 'q.json') or {}).get('queries', {}).get(q) or {}).get('warm_ms') or [None]))
                if any(r[0] is not None for r in rr):
                    self.rows.append({'row': f'C {prof} {q}', 'rounds': [r[2] for r in rr], 'median_ratio': med([r[2] for r in rr]), 'off': med([r[0] for r in rr]), 'on': med([r[1] for r in rr]), 'unit': 'ms', 'rule': 'none (reported; kinds carry the rules)'})
            # D: reads
            for cls in ['tiny', 'typical', 'largest']:
                def gs(p, cp, s, cls=cls):
                    v = side_file(m, p['pair_id'], s, 'reads.json')
                    meds = [med(r['warm_ms']) for r in (v or {}).get('results', []) if r['key'].startswith(f'get_span/{cls}/')]
                    return sum(meds) if meds and None not in meds else None
                self.rule('G6-GETSPAN', f'D {prof} get_span {cls}', self.rounds(f'D-{prof}-', gs), 2.0, unit='ms')
            for key in ['get_trace/tiny', 'get_trace/typical', 'get_trace/largest', 'page50_previews/all/200', 'page50_previews/text/7', 'trace_page50_previews']:
                rr = self.rounds(f'D-{prof}-', lambda p, cp, s, key=key: next((med(r['warm_ms']) for r in (side_file(m, p['pair_id'], s, 'reads.json') or {}).get('results', []) if r['key'] == key), None))
                self.rows.append({'row': f'D {prof} {key}', 'rounds': [r[2] for r in rr], 'median_ratio': med([r[2] for r in rr]), 'off': med([r[0] for r in rr]), 'on': med([r[1] for r in rr]), 'unit': 'ms', 'rule': 'none (reported)'})
            rr = self.rounds(f'D-{prof}-', lambda p, cp, s: next((r['cold_ms'] for r in (side_file(m, p['pair_id'], s, 'reads.json') or {}).get('results', []) if r['key'] == 'export'), None))
            rr = [r for r in rr if r[0] is not None]
            self.rows.append({'row': f'D {prof} export (complete)', 'rounds': [r[2] for r in rr], 'median_ratio': med([r[2] for r in rr]), 'off': med([r[0] for r in rr]), 'on': med([r[1] for r in rr]), 'unit': 'ms', 'rule': 'none (reported)'})
            # J: reader states
            for st_name in ['fresh_open', 'warm', 'after_eviction', 'first_after_refresh']:
                def stt(p, cp, s, st_name=st_name):
                    v = side_file(m, p['pair_id'], s, 'readers.json')
                    ts = [r['cold_ms'] for r in (v or {}).get('results', []) if r.get('state') == st_name] if st_name != 'warm' else \
                         [med(r['warm_ms']) for r in (v or {}).get('results', []) if r.get('state') == st_name]
                    return sum(ts) if ts and None not in ts else None
                rr = self.rounds(f'J-{prof}-', stt)
                self.rows.append({'row': f'J {prof} {st_name} (sum over the picked cases)', 'rounds': [r[2] for r in rr], 'median_ratio': med([r[2] for r in rr]), 'off': med([r[0] for r in rr]), 'on': med([r[1] for r in rr]), 'unit': 'ms', 'rule': 'none (reported)'})
            for key in ['callers_one', 'callers_many']:
                rr = self.rounds(f'J-{prof}-', lambda p, cp, s, key=key: ((side_file(m, p['pair_id'], s, 'readers.json') or {}).get(key) or {}).get('median_call_ms'))
                self.rows.append({'row': f'J {prof} {key} median call', 'rounds': [r[2] for r in rr], 'median_ratio': med([r[2] for r in rr]), 'off': med([r[0] for r in rr]), 'on': med([r[1] for r in rr]), 'unit': 'ms', 'rule': 'none (reported)'})
            # scan fallback (G6-SCAN): measured
            scans, fell = 0, {}
            for p in self.pairs(f'C2-{prof}-'):
                v = side_file(m, p['pair_id'], 'on', 'kinds.json')
                for r in (v or {}).get('results', []):
                    scans += sum(r.get('scan_read_delta_all_runs') or [0])
                    for name, n in (r.get('fast_delta_all_runs') or {}).items():
                        if 'fell back' in name or 'answered by the scan' in name or 'stopped' in name or 'no try' in name:
                            fell[f"{r['kind']}: {name}"] = fell.get(f"{r['kind']}: {name}", 0) + n
            self.rows.append({'row': f'C {prof} scan reads with pieces (all kinds, all rounds)', 'value': scans, 'rule': 'G6-SCAN (investigate every use on real data)'})
            for name, n in sorted(fell.items()):
                self.rows.append({'row': f'C {prof} with pieces, {name}', 'value': n, 'rule': 'G6-SCAN (counts over all rounds)'})
        # E, F, G
        live = lambda pre: self.rounds(pre, lambda p, cp, s: sidecar()(p, cp, s).get('ingest_seconds'))
        for pre, name in [(f'E1-{small}-', 'E live (small)'), (f'F1-{small}-', 'F restart in the live load'), (f'F2-{small}-', 'F restart in the bulk load')]:
            rr = live(pre)
            self.rows.append({'row': name + ' seconds', 'rounds': [r[2] for r in rr], 'median_ratio': med([r[2] for r in rr]), 'off': med([r[0] for r in rr]), 'on': med([r[1] for r in rr]), 'unit': 's', 'rule': 'none (reported)'})
            pk = self.rounds(pre, lambda p, cp, s: (steps_of(cp, s, 'live') or steps_of(cp, s, 'ingest') or {}).get('peak_memory_footprint_bytes'))
            self.rows.append({'row': name + ' peak footprint', 'rounds': [r[2] for r in pk], 'median_ratio': med([r[2] for r in pk]), 'off': med([r[0] for r in pk]), 'on': med([r[1] for r in pk]), 'unit': 'bytes', 'rule': 'none (reported)'})
        for pre, name in [(f'F1-{small}-', 'restart in the live load'), (f'F2-{small}-', 'restart in the bulk load')]:
            bpr = self.rounds(pre, lambda p, cp, s: ratio(((sidecar()(p, cp, s).get('snap') or {}).get('folder_file_bytes') or {}).get('bytes'), sidecar()(p, cp, s).get('raw_bytes')))
            self.rows.append({'row': f'G6-LOST-SHARING {name}: store bytes per raw byte', 'off': med([r[0] for r in bpr]), 'on': med([r[1] for r in bpr]), 'rounds': [r[2] for r in bpr], 'median_ratio': med([r[2] for r in bpr]), 'unit': 'bytes/byte', 'rule': 'G6-LOST-SHARING (measured, no line)'})
            def hours(p, cp, s):
                f = side_dir(m, p['pair_id'], s) / 'hours.out'
                try:
                    return json.loads(f.read_text().strip().splitlines()[-1]).get('whole_share')
                except (OSError, ValueError, IndexError):
                    return None
            hw = self.rounds(pre, hours)
            self.rows.append({'row': f'G6-LOST-SHARING {name}: share of trace hours that end whole', 'off': med([r[0] for r in hw]), 'on': med([r[1] for r in hw]), 'rounds': [r[1] for r in hw], 'unit': 'share (on side per round)', 'rule': 'G6-LOST-SHARING (measured, no line)'})
        up = self.rounds('E2-upserts-', lambda p, cp, s: ((side_file(m, p['pair_id'], s, 'upserts.json') or {}).get('seconds') or {}).get('total_open_to_close'))
        self.rows.append({'row': 'E upserts workload (open to close)', 'rounds': [r[2] for r in up], 'median_ratio': med([r[2] for r in up]), 'off': med([r[0] for r in up]), 'on': med([r[1] for r in up]), 'unit': 's', 'rule': 'none (reported)'})
        for prof in [x for x in ['small', 'real-lmcache'] if x in c['profiles']]:
            imp = lambda p, cp, s: next((read_json(f) for f in side_dir(m, p['pair_id'], s).glob('import-*.json')), None)
            rr = self.rounds(f'G1-{prof}-', lambda p, cp, s: ((imp(p, cp, s) or {}).get('timing') or {}).get('import_the_same_file_again'))
            if prof == 'small':
                self.rule('G6-3D-TIME', f'G {prof} second import', rr, 1.5, unit='s')
                whole = [((imp(p, self.cps.get(p['pair_id']), 'on') or {}).get('hours') or {}).get('after_the_second_import') for p in self.pairs(f'G1-{prof}-')]
                shares = [(w or {}).get('whole_share') if isinstance(w, dict) else None for w in whole]
                v = 'NOT RUN' if not shares or None in shares else ('PASS' if all(x <= 0.05 for x in shares) else 'FAIL')
                self.rules.append({'rule': 'G6-3D-WHOLE', 'scope': f'G {prof} on side', 'line': 0.05, 'verdict': v, 'rounds': shares, 'median_ratio': med(shares), 'unit': 'share'})
            else:
                self.rows.append({'row': f'G {prof} second import seconds', 'rounds': [r[2] for r in rr], 'median_ratio': med([r[2] for r in rr]), 'off': med([r[0] for r in rr]), 'on': med([r[1] for r in rr]), 'unit': 's', 'rule': 'none (reported)'})
            first = self.rounds(f'G1-{prof}-', lambda p, cp, s: ((imp(p, cp, s) or {}).get('timing') or {}).get('import'))
            self.rows.append({'row': f'G {prof} first import seconds', 'rounds': [r[2] for r in first], 'median_ratio': med([r[2] for r in first]), 'off': med([r[0] for r in first]), 'on': med([r[1] for r in first]), 'unit': 's', 'rule': 'none (reported)'})
            re2 = self.rounds(f'G2-{prof}-', lambda p, cp, s: ((sidecar('store.reimport.json')(p, cp, s).get('passes') or [{}, {}])[-1]).get('seconds'))
            self.rows.append({'row': f'G {prof} core reimport pass 2 seconds (harness holds the input in memory)', 'rounds': [r[2] for r in re2], 'median_ratio': med([r[2] for r in re2]), 'off': med([r[0] for r in re2]), 'on': med([r[1] for r in re2]), 'unit': 's', 'rule': 'none (reported)'})
        # H
        seg = lambda pre: self.rounds(pre, lambda p, cp, s: ((side_file(m, p['pair_id'], s, 'segments.json') or {}).get('spans') or {}).get('depth_mean'))
        canon = seg('H1-canonical-')
        ons = [r[1] for r in canon]
        v = 'NOT RUN' if not ons or None in ons else ('PASS' if all(x <= 1.0 for x in ons) else 'FAIL')
        self.rules.append({'rule': 'G6-DEPTH', 'scope': 'H canonical 10 M, on side, spans.depth_mean' + (' (DRY: not 10 M spans)' if m['dry'] else ''), 'line': 1.0, 'verdict': v, 'rounds': ons,
                           'off_median': med([r[0] for r in canon]), 'on_median': med(ons), 'unit': 'segments per moment'})
        for pre, name in [('H1-canonical-', 'canonical (1 thread)'), ('H2-threads8-', 'eight threads'), ('H3-threads4-', 'four threads'), ('H4-interleaved-', 'interleaved, four threads')]:
            rr = self.rounds(pre, lambda p, cp, s: (side_file(m, p['pair_id'], s, 'run.json') or {}).get('ingest_seconds'))
            d = seg(pre)
            mx = self.rounds(pre, lambda p, cp, s: ((side_file(m, p['pair_id'], s, 'segments.json') or {}).get('spans') or {}).get('depth_max'))
            self.rows.append({'row': f'H scale {name} load seconds', 'rounds': [r[2] for r in rr], 'median_ratio': med([r[2] for r in rr]), 'off': med([r[0] for r in rr]), 'on': med([r[1] for r in rr]), 'unit': 's', 'rule': 'none (reported)'})
            self.rows.append({'row': f'H scale {name} depth mean / max', 'off': f"{med([r[0] for r in d])} / {med([r[0] for r in mx])}", 'on': f"{med([r[1] for r in d])} / {med([r[1] for r in mx])}", 'rule': 'G6-DEPTH applies to the canonical row only'})
        for key, name in [('delete.json', 'delete --user user_0'), ('retention.json', 'retention')]:
            rr = self.rounds('H1-canonical-', lambda p, cp, s, key=key: (steps_of(cp, s, key.split('.')[0]) or {}).get('real_seconds'))
            self.rows.append({'row': f'H {name} process seconds', 'rounds': [r[2] for r in rr], 'median_ratio': med([r[2] for r in rr]), 'off': med([r[0] for r in rr]), 'on': med([r[1] for r in rr]), 'unit': 's', 'rule': 'none (reported)'})
        # I
        for wl in ['plain', 'repeated-history']:
            rr = self.rounds(f'I1-bigtrace-{wl}-', lambda p, cp, s: (steps_of(cp, s, 'bigtrace') or {}).get('real_seconds'))
            self.rows.append({'row': f'I bigtrace {wl} (all steps, process seconds)', 'rounds': [r[2] for r in rr], 'median_ratio': med([r[2] for r in rr]), 'off': med([r[0] for r in rr]), 'on': med([r[1] for r in rr]), 'unit': 's', 'rule': 'none (reported)'})
        # proofs that are not this runner's
        budget = next(b['blocker'] for b in m['blocked'] if 'G6-BUDGET' in b['row'])
        self.rules.append({'rule': 'G6-BUDGET', 'scope': 'W/R/S allocator ledger', 'verdict': 'BLOCKED', 'note': budget})
        # correctness and coverage
        planned = [p['pair_id'] for g in m['groups'] for p in g['pairs']]
        done = [p for p in planned if self.cps.get(p, {}).get('ok')]
        failed = [p for p in planned if p in self.cps and not self.cps[p].get('ok')]
        self.rules.append({'rule': 'G6-CORRECT', 'scope': 'every pair that ran', 'verdict': 'FAIL' if failed else ('PASS' if done else 'NOT RUN'), 'note': f'{len(failed)} failed pair(s): {failed[:10]}'})
        self.rules.append({'rule': 'G6-COVERAGE', 'scope': 'every planned pair and row', 'verdict': 'PASS' if len(done) == len(planned) and not m['blocked'] else ('BLOCKED' if len(done) == len(planned) else 'NOT RUN'),
                           'note': f'{len(done)} of {len(planned)} pairs complete; {len(m["blocked"])} row(s) blocked'})

    def render(self):
        m = self.m
        rules_now = sha256_file(HERE / 'rules.json') == m['rules']['sha256']
        verdicts = [r['verdict'] for r in self.rules]
        overall = 'PASS' if verdicts and all(v == 'PASS' for v in verdicts) and not m['dry'] and rules_now else 'NOT PASS'
        counts = {v: verdicts.count(v) for v in sorted(set(verdicts))}
        L = [f"# Gate 6 report: run {m['run_id']}", '']
        if m['dry']:
            L += ['**DRY RUN: tiny inputs, a busy machine allowed. No number in this file is a result.**', '']
        L += [f"Overall: **{overall}** ({', '.join(f'{k}: {v}' for k, v in counts.items())}). PASS needs every rule PASS, no row blocked or missing, and a run that is not dry.", '',
              f"Commit {m['git']['commit']} (tree changed: {m['git']['dirty']}); variant {m['config']['variant']}; rounds: loads {m['config']['load_rounds']}, queries {m['config']['query_rounds']}, warm repeats {m['config']['query_repeats']}.",
              f"Rules: sha256 {m['rules']['sha256'][:16]}..., {'unchanged since prepare' if rules_now else 'CHANGED AFTER PREPARE: no PASS'}. Statistic: {m['rules']['frozen']['statistic']}", '',
              'Binaries: ' + ', '.join(f"{b} {r['sha256'][:12]}" for b, r in m['binaries'].items()), '',
              '## Rules', '', '| rule | scope | line | verdict | ratio per round | median ratio | off | on |', '|---|---|---|---|---|---|---|---|']
        f = lambda x: '-' if x is None else ((f'{x:.0f}' if abs(x) >= 1000 else f'{x:.3f}') if isinstance(x, float) else str(x))
        for r in self.rules:
            L.append(f"| {r['rule']} | {r['scope']} | {r.get('line', '-')} | {r['verdict']} | {' '.join(f(x) for x in r.get('rounds', []))} | {f(r.get('median_ratio'))} | {f(r.get('off_median'))} | {f(r.get('on_median'))} |" + (f" {r['note']}" if r.get('note') else ''))
        L += ['', '## Other rows (no line, or reported for the record)', '', '| row | ratio per round | median ratio | off | on | unit | rule |', '|---|---|---|---|---|---|---|']
        for r in self.rows:
            L.append(f"| {r['row']} | {' '.join(f(x) for x in r.get('rounds', []))} | {f(r.get('median_ratio'))} | {f(r.get('off', r.get('value')))} | {f(r.get('on'))} | {r.get('unit', '')} | {r.get('rule', '')}{' ' + r['note'] if r.get('note') else ''} |")
        L += ['', '## Blocked rows', ''] + [f"- {b['row']} (stage {b['stage']}): {b['blocker']}" for b in m['blocked']]
        L += ['', '## Pairs', '', '| pair | stage | row | round | order | ok | elapsed s | problems |', '|---|---|---|---|---|---|---|---|']
        for g in m['groups']:
            for p in g['pairs']:
                cp = self.cps.get(p['pair_id'])
                if not cp:
                    L.append(f"| {p['pair_id']} | {p['stage']} | {p['row']} | {p['round']} | {','.join(p['order'])} | NOT RUN | - | - |")
                    continue
                el = sum(s.get('wall_seconds_outer', 0) for side in cp['sides'].values() for s in side['steps'])
                probs = {s: v['problems'] for s, v in cp['sides'].items() if v['problems']}
                L.append(f"| {p['pair_id']} | {p['stage']} | {p['row']} | {p['round']} | {','.join(p['order'])} | {'yes' if cp['ok'] else 'NO'} | {el:.1f} | {probs or '-'} |")
        L += ['', 'Each pair holds two complete sides; its checkpoint is in the work folder. Case texts are not in this file (ids and kinds only).']
        return '\n'.join(L) + '\n', overall


def cmd_report(a):
    m = load_manifest(a.manifest, check=False)
    r = Report(m)
    r.build()
    text, overall = r.render()
    write_atomic(a.out, text)
    write_atomic(str(a.out) + '.json', {'overall': overall, 'rules': r.rules, 'rows': r.rows, 'run_id': m['run_id'], 'dry': m['dry']})
    print(json.dumps({'report': str(a.out), 'overall': overall, 'rules': len(r.rules), 'rows': len(r.rows)}))


def main(argv=None):
    ap = argparse.ArgumentParser(prog='bench/gate6/run.py', description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest='cmd', required=True)
    p = sub.add_parser('prepare')
    p.add_argument('--bin-dir', required=True)
    p.add_argument('--data-root', required=True)
    p.add_argument('--work', required=True)
    p.add_argument('--manifest', required=True)
    p.add_argument('--variant', default='zstd9-b1048576')
    p.add_argument('--load-rounds', type=int, default=3)
    p.add_argument('--query-rounds', type=int, default=5)
    p.add_argument('--query-repeats', type=int, default=7)
    p.add_argument('--seed', type=int, default=1)
    p.add_argument('--per-kind', type=int, default=8)
    p.add_argument('--profiles', default=None)
    p.add_argument('--scale-spans', type=int, default=10_000_000)
    p.add_argument('--stress-secs', type=int, default=120)
    p.add_argument('--max-load', type=float, default=2.0)
    p.add_argument('--step-cap-seconds', type=int, default=4 * 3600)
    p.add_argument('--slot', default=None, help='the heavy-job wrapper for prepare, verify and dry runs (default ~/magpie-work-notes/slot.sh if it exists; "none": no wrapper)')
    p.add_argument('--dry', action='store_true', help='tiny settings for a check of the harness; pre-flight problems are recorded, not enforced; nothing is a result')
    for name in ['verify', 'preflight', 'sentinel', 'measure']:
        q = sub.add_parser(name)
        q.add_argument('--manifest', required=True)
        q.add_argument('--keep-going', action='store_true', help='go on after a failed step (never after a wrong answer or an option mismatch)')
        q.add_argument('--keep-stores', action='store_true')
        q.add_argument('--redo', action='append', default=[], help='run this pair again even if its checkpoint is complete')
        q.add_argument('--only', default=None, help='measure: only these groups (prefixes: BCDJ-small, EFG, H, I)')
        q.add_argument('--test-build-json', default=None, help='verify: the output of cargo test --release --no-run --message-format=json')
    r = sub.add_parser('report')
    r.add_argument('--manifest', required=True)
    r.add_argument('--out', required=True)
    a = ap.parse_args(argv)
    {'prepare': cmd_prepare, 'verify': cmd_verify, 'preflight': cmd_preflight, 'sentinel': cmd_sentinel, 'measure': cmd_measure, 'report': cmd_report}[a.cmd](a)


if __name__ == '__main__':
    main()
