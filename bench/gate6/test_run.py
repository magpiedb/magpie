"""Tests of bench/gate6/run.py: path safety, a busy machine (before and during a step), step supervision, attempts and
resume, frozen inputs and scripts, the checks of each side, the sentinel, the protocol, the plan, the report, and
row K (the default path: the base build against this build, pieces off on both sides).
Run: python3 -I bench/gate6/test_run.py   (no build, no data, no network; each test makes its own temp folder)."""
import contextlib
import io
import json
import os
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import time
import types
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
RUN_PY = HERE / 'run.py'
# G6_PLANTED_RUN_PY: a copy of run.py with a planted bug (bench/gate6/planted.py): the tests must fail on it. The copy
# is compiled under the name of run.py: its HERE and REPO (rules.json, the frozen scripts, git) are this checkout's and
# only its code differs. So an unchanged copy passes every test (planted.py checks that first), and a test that fails
# on a planted copy fails because of the planted line. Loaded by its own path, a copy in a temp folder failed 29 tests
# with no planted bug at all (it looked for rules.json next to itself), and "caught" proved nothing.
PLANTED = os.environ.get('G6_PLANTED_RUN_PY')
BOOT = ("import sys; src = open(sys.argv[1]).read(); del sys.argv[:2]; "
        "exec(compile(src, sys.argv[0], 'exec'), {'__name__': '__main__', '__file__': sys.argv[0]})")
g6 = types.ModuleType('gate6run')
g6.__file__ = str(RUN_PY)
exec(compile(Path(PLANTED or RUN_PY).read_text(), str(RUN_PY), 'exec'), g6.__dict__)


def run_cli(*args):
    """run.py as a command: the planted copy when there is one, under the name of run.py too."""
    head = [sys.executable, '-I', '-c', BOOT, PLANTED, str(RUN_PY)] if PLANTED else [sys.executable, '-I', str(RUN_PY)]
    return subprocess.run(head + [str(a) for a in args], capture_output=True, text=True)


class FakeProbe(g6.Probe):
    """A machine with chosen answers (the same calls the real pre-flight makes). rows=None: ps failed."""

    def __init__(self, power="Now drawing from 'AC Power'", rows=(), load=(0.5, 0.5, 0.5), free=10**12):
        self._p, self._rows, self._load, self._free = power, (None if rows is None else list(rows)), load, free

    def pmset(self):
        return self._p + '\n -InternalBattery-0 (id=1)\t90%; charged;'

    def ps(self):
        return self._rows

    def loadavg(self):
        return self._load

    def free_bytes(self, path):
        return self._free

    def extra(self):
        return {}


class FakeWatch:
    """A watch with chosen answers: `during` at every look while the step's process lives, `at_end` at the look after it
    (the process is gone then), `new` new processes. So a finding of `during` is in the record only when run_step looked
    while the step ran: with one list for both looks, the planted bug "no look while a step runs" passed."""

    def __init__(self, during=(), at_end=(), new=()):
        self.during, self.at_end, self.new, self.groups, self.calls = list(during), list(at_end), list(new), [], []

    def now(self, pgid=None):
        if pgid is None:
            self.calls.append('now-before')
            return []
        self.groups.append(pgid)
        try:
            os.kill(pgid, 0)
            alive = True
        except ProcessLookupError:
            alive = False
        self.calls.append('now-during' if alive else 'now-after')
        return list(self.during if alive else self.at_end)

    def snapshot(self):
        self.calls.append('snapshot')
        return {}

    def new_processes(self, before, after, pgid):
        return list(self.new), []


class SwitchProbe(FakeProbe):
    """A machine whose process list is `before` until a flag file exists, then `after`."""

    def __init__(self, before, after, flag):
        super().__init__(rows=before)
        self.before, self.after, self.flag = before, after, Path(flag)

    def ps(self):
        return list(self.after if self.flag.exists() else self.before)


def row(pid, comm, args='', cpu=0.0, pgid=None):
    return {'pid': pid, 'pgid': pgid or pid, 'cpu': cpu, 'comm': comm, 'args': args or comm}


def plan_cfg(**kw):
    c = {'bin_dir': '/bin-dir', 'data_root': '/data', 'variant': 'zstd9-b1048576', 'profiles': list(g6.PROFILES), 'load_rounds': 3, 'query_rounds': 5,
         'query_repeats': 7, 'seed': 1, 'spans': {p: 1000 for p in g6.PROFILES}, 'truth': {p: p != 'real-swe-smith-full-history' for p in g6.PROFILES},
         'scale_spans': 10_000_000, 'scale_min_free_gb': 25, 'scale_conc_secs': 20, 'stress_secs': 120,
         'bigtrace_args': [], 'upserts_args': ['--traces', '2000'], 'per_kind': 8, 'max_load': 2.0, 'cpu_busy_pct': 30.0, 'step_cap_seconds': 14400,
         'dry': False, 'slot': None, 'slots_dir': '/slots', 'monitor_seconds': 5.0,
         'default_rounds': 5, 'base_bin_dir': '/base-bin', 'base_commit': g6.PROTOCOL['base_commit'], 'base_dirty': False,
         'f3_writer_bytes': g6.PROTOCOL['f3_writer_bytes'], 'f4_writer_bytes': g6.PROTOCOL['f4_writer_bytes'],
         'recorder_profiles': g6.PROTOCOL['recorder_profiles']}
    c.update(kw)
    if 'recorder_profiles' not in kw:  # as prepare: the recorder's data sets that the run has, else its first
        c['recorder_profiles'] = [x for x in g6.PROTOCOL['recorder_profiles'] if x in c['profiles']] or c['profiles'][:1]
    return c


def base_rec(cfg):
    """The base build of row K as prepare records it (no files), or None for a plan without one."""
    if not cfg.get('base_bin_dir'):
        return None
    return {'commit': cfg['base_commit'], 'dirty': False, 'checkout': '/base-src', 'frozen': {},
            'binaries': {b: {'path': f"{cfg['base_bin_dir']}/{b}", 'sha256': 'b' * 64, 'bytes': 1} for b in g6.BINARIES}}


def full_manifest(work, cfg=None, per_kind=None):
    """A manifest as prepare builds it, for a temp work folder (no binaries, no data)."""
    cfg = cfg or plan_cfg()
    bins = {b: {'path': f'/bin-dir/{b}', 'sha256': '0' * 64, 'bytes': 1} for b in g6.BINARIES}
    inputs = {p: {'spans.ndjson': {'path': '/data/x', 'sha256': '0' * 64, 'bytes': 10, 'lines': 1, 'mtime_ns': 0}} for p in cfg['profiles']}
    pk = per_kind if per_kind is not None else {k: 8 for k in g6.REQUIRED_KINDS}
    cases = {p: {'path': f'{work}/private/cases-{p}.json', 'sha256': 'c' * 64, 'per_kind': pk} for p in cfg['profiles']}
    m = g6.build_manifest('run1', str(work), cfg, bins, inputs, cases, base_rec(cfg))
    m['runner']['frozen'] = {}
    return m


def make_work(tmp, run_id='run1'):
    work = Path(tmp) / 'work'
    work.mkdir()
    (work / g6.TOKEN).write_text(run_id + '\n')
    for d in ['trials', 'results', 'checkpoints', 'private', 'oracles', 'logs', 'extensions']:
        g6.make_owned(work / d, run_id, work)
    return work


def complete(m, pid, att='a1', ok=True, files=None, source=None, sides=None):
    """A complete attempt as run_pair leaves it: result files, the record with their sha256, the pointer."""
    work = Path(m['work'])
    for s, content in (files or {}).items():
        for name, data in content.items():
            f = work / 'results' / pid / att / s / name
            f.parent.mkdir(parents=True, exist_ok=True)
            f.write_text(json.dumps(data))
    hashes = {str(f.relative_to(work)): g6.sha256_file(f) for f in sorted((work / 'results' / pid / att).rglob('*')) if f.is_file()} if (work / 'results' / pid / att).exists() else {}
    names = g6.DEFAULT_SIDES if pid.startswith('K') else g6.SIDES
    rec = {'pair_id': pid, 'attempt': att, 'ok': ok, 'source': source, 'files': hashes,
           'sides': sides or {s: {'steps': [], 'problems': [] if ok else ['STEP_x_EXIT_1'], 'ok': ok} for s in names}}
    (work / 'checkpoints' / pid).mkdir(parents=True, exist_ok=True)
    rp = work / 'checkpoints' / pid / f'{att}.json'
    g6.write_atomic(rp, rec)
    g6.publish_pointer(m, pid, att, rp)
    return rec


# The records of the first call after a merge in a readers file (bench/magpie g6-readers, G6-D-NEW-2).
MERGED = [{'key': 'first_after_merge/merged', 'kind': 'state', 'ok': True, 'code': 'OK', 'answer': {'merged': True}},
          {'key': 'first_after_merge/word-0/count', 'state': 'first_after_merge', 'ok': True, 'code': 'OK', 'answer': {'count': 3}, 'cold_ms': 1.0}]


class Args:
    keep_going = False
    only = None
    after_sentinel_loss = False


# ---------- path safety ----------

class PathSafety(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix='g6-test-'))
        self.work = self.tmp / 'work'
        self.work.mkdir()
        self.outside = self.tmp / 'outside'
        self.outside.mkdir()
        (self.outside / 'keep.txt').write_text('not ours')

    def tearDown(self):
        shutil.rmtree(self.tmp)

    def test_deletes_only_a_folder_it_made(self):
        d = g6.make_owned(self.work / 'a', 'run1', self.work)
        (d / 'store').mkdir()
        self.assertTrue(g6.rm_owned(d, 'run1', self.work))
        self.assertFalse(d.exists())

    def test_refuses_outside_the_work_folder(self):
        (self.outside / g6.TOKEN).write_text('run1\n')
        with self.assertRaises(RuntimeError):
            g6.rm_owned(self.outside, 'run1', self.work)
        self.assertTrue((self.outside / 'keep.txt').exists())

    def test_refuses_a_folder_without_its_token_or_with_another_runs(self):
        d = self.work / 'b'
        d.mkdir()
        with self.assertRaises(RuntimeError):
            g6.rm_owned(d, 'run1', self.work)
        (d / g6.TOKEN).write_text('run2\n')
        with self.assertRaises(RuntimeError):
            g6.rm_owned(d, 'run1', self.work)
        self.assertTrue(d.exists())

    def test_refuses_a_symlink_out_of_the_work_folder(self):
        (self.outside / g6.TOKEN).write_text('run1\n')
        link = self.work / 'link'
        link.symlink_to(self.outside)
        with self.assertRaises(RuntimeError):
            g6.rm_owned(link, 'run1', self.work)
        self.assertTrue((self.outside / 'keep.txt').exists())

    def test_refuses_the_work_folder_itself(self):
        (self.work / g6.TOKEN).write_text('run1\n')
        with self.assertRaises(RuntimeError):
            g6.rm_owned(self.work, 'run1', self.work)

    def test_make_owned_never_takes_over_a_folder(self):
        (self.work / 'c').mkdir()
        with self.assertRaises(FileExistsError):
            g6.make_owned(self.work / 'c', 'run1', self.work)
        with self.assertRaises(RuntimeError):
            g6.make_owned(self.outside / 'd', 'run1', self.work)

    def test_kept_results_are_the_small_files_only(self):
        td = self.work / 'trial'
        (td / 'stores' / 'store').mkdir(parents=True)
        for name in ['kinds.json', 'hours.out', 'ingest.out', 'ingest.err', 'q.json']:
            (td / name).write_text('{}')
        (td / 'stores' / 'store.ingest.json').write_text('{}')
        (td / 'link.json').symlink_to(self.outside / 'keep.txt')
        kept = g6.keep_results(td, self.work / 'results' / 'p' / 'off')
        self.assertEqual(sorted(kept), ['hours.out', 'kinds.json', 'q.json', 'store.ingest.json'])
        self.assertFalse((self.work / 'results' / 'p' / 'off' / 'store').exists())

    def test_prepare_refuses_a_work_folder_in_the_checkout_or_not_empty(self):
        for work in [g6.REPO / 'bench', self.outside]:
            r = run_cli('prepare', '--bin-dir', self.tmp, '--data-root', self.tmp, '--work', work, '--manifest', work / 'm.json')
            self.assertEqual(r.returncode, 2, r.stderr)
            self.assertRegex(r.stderr, 'inside the checkout|not empty')
        self.assertTrue((self.outside / 'keep.txt').exists())


# ---------- the machine (finding 3) ----------

class Machine(unittest.TestCase):
    def test_quiet_machine_passes(self):
        ok, rec = g6.preflight('/', 10, 2.0, FakeProbe(rows=[row(10, '/usr/sbin/syslogd', cpu=2.0)]))
        self.assertTrue(ok, rec['problems'])

    def test_refuses_a_build_a_test_a_benchmark_or_a_data_tool(self):
        for r in [row(11, '/Users/x/.rustup/toolchains/stable/bin/cargo'), row(12, '/x/rustc'),
                  row(13, '/x/target/release/deps/magpiedb-0123456789abcdef', '/x/target/release/deps/magpiedb-0123456789abcdef --test-threads=2'),
                  row(14, '/x/release/magpie-bench'), row(15, '/usr/local/bin/node', 'node bench/fair-test.mjs'),
                  row(16, '/Applications/Docker.app/Contents/MacOS/com.docker.backend'),
                  row(17, '/usr/local/bin/node', 'node bench/gen.mjs heavy'), row(18, '/usr/bin/python3', 'python3 bench/real/check.py'),
                  row(19, '/opt/homebrew/bin/pnpm', 'pnpm build'), row(20, '/bin/zsh', '/bin/zsh /Users/x/magpie-work-notes/slot.sh cargo test')]:
            ok, rec = g6.preflight('/', 10, 2.0, FakeProbe(rows=[r]))
            self.assertFalse(ok, r)
            self.assertEqual([p['code'] for p in rec['problems']], ['BUSY'], r)

    def test_refuses_a_process_that_uses_much_cpu(self):
        ok, rec = g6.preflight('/', 10, 2.0, FakeProbe(rows=[row(21, '/usr/bin/yes', cpu=95.0)]))
        self.assertEqual([p['code'] for p in rec['problems']], ['BUSY'])

    def test_fails_closed_when_the_process_list_cannot_be_read(self):
        ok, rec = g6.preflight('/', 10, 2.0, FakeProbe(rows=None))
        self.assertFalse(ok)
        self.assertIn('PROBE_FAILED', [p['code'] for p in rec['problems']])

    def test_refuses_battery_disk_and_load(self):
        ok, rec = g6.preflight('/', 10, 2.0, FakeProbe(power="Now drawing from 'Battery Power'"))
        self.assertEqual([p['code'] for p in rec['problems']], ['NOT_AC_POWER'])
        ok, rec = g6.preflight('/', 10**13, 2.0, FakeProbe())
        self.assertEqual([p['code'] for p in rec['problems']], ['DISK'])
        ok, rec = g6.preflight('/', 10, 2.0, FakeProbe(load=(9.0, 3.0, 1.0)))
        self.assertEqual([p['code'] for p in rec['problems']], ['LOAD'])
        ok, rec = g6.preflight('/', 10, 2.0, FakeProbe(load=(9.0, 3.0, 1.0)), check_load=False)
        self.assertTrue(ok)

    def test_this_process_and_a_steps_own_group_are_not_busy(self):
        ok, rec = g6.preflight('/', 10, 2.0, FakeProbe(rows=[row(os.getpid(), '/x/cargo')]))
        self.assertTrue(ok, rec['problems'])
        ok, rec = g6.preflight('/', 10, 2.0, FakeProbe(rows=[row(5555, '/x/magpie-bench', pgid=777)]), exclude_pgids=(777,))
        self.assertTrue(ok, rec['problems'])

    def test_a_real_process_named_cargo_is_seen(self):
        tmp = Path(tempfile.mkdtemp(prefix='g6-busy-'))
        try:
            fake = tmp / 'cargo'
            fake.symlink_to('/bin/sleep')  # a copy of a system binary is stopped by macOS code signing
            p = subprocess.Popen([str(fake), '30'])
            try:
                time.sleep(0.3)
                ok, rec = g6.preflight(str(tmp), 10, 1000.0, g6.Probe(), cpu_limit=1000.0)
                self.assertFalse(ok)
                self.assertIn(p.pid, [b['pid'] for b in rec['busy']])
            finally:
                p.kill()
                p.wait()
        finally:
            shutil.rmtree(tmp)

    def test_measure_refuses_to_start_on_a_busy_machine(self):
        tmp = Path(tempfile.mkdtemp(prefix='g6-stage-'))
        saved = g6.preflight, g6.load_manifest, g6.check_binaries, g6.check_inputs
        try:
            m = {'config': {'max_load': 2.0, 'cpu_busy_pct': 30.0, 'profiles': [], 'slots_dir': None}, 'need_bytes': 10, 'work': str(tmp), 'dry': False}
            g6.load_manifest = lambda p, check=True: m
            g6.check_binaries = lambda m: None
            g6.check_inputs = lambda *a, **k: None
            g6.preflight = lambda work, need, ml, probe=None, **k: saved[0](work, need, ml, FakeProbe(rows=[row(99, '/x/cargo')]), **k)
            (tmp / 'logs').mkdir()
            with self.assertRaises(SystemExit) as e:
                g6.stage_start(type('A', (), {'manifest': 'x'})(), ['measure'])
            self.assertEqual(e.exception.code, 4)
            self.assertEqual(len(list((tmp / 'logs').glob('preflight-*.json'))), 1)
        finally:
            g6.preflight, g6.load_manifest, g6.check_binaries, g6.check_inputs = saved
            shutil.rmtree(tmp)

    def test_the_preflight_command_exits_4_on_a_busy_machine(self):
        saved = g6.preflight, g6.load_manifest
        try:
            g6.load_manifest = lambda p, check=True: {'work': '/', 'need_bytes': 10, 'config': {'max_load': 2.0, 'cpu_busy_pct': 30.0, 'slots_dir': None}}
            g6.preflight = lambda work, need, ml, probe=None, **k: saved[0](work, need, ml, FakeProbe(rows=[row(99, '/x/cargo')]), **k)
            with self.assertRaises(SystemExit) as e:
                g6.cmd_preflight(type('A', (), {'manifest': 'x'})())
            self.assertEqual(e.exception.code, 4)
        finally:
            g6.preflight, g6.load_manifest = saved

    def test_the_machine_is_watched_while_a_step_runs(self):
        tmp = Path(tempfile.mkdtemp(prefix='g6-watch-'))
        try:
            w = FakeWatch(during=['BUSY: pid 1234: process cargo'])
            rec = g6.run_step({'id': 's', 'argv': ['/bin/sleep', '1.2'], 'env': {}, 'timed': True}, tmp, 30, watch=w, interval=0.3)
            self.assertEqual(rec['code'], 'OK')
            self.assertEqual(rec['machine_problems'], ['BUSY: pid 1234: process cargo'])
            self.assertTrue(w.groups and all(g is not None for g in w.groups))
            self.assertIn('now-during', w.calls)
            self.assertEqual(w.calls[-1], 'snapshot')
            self.assertEqual(w.calls[-2], 'now-after')
            m = {'dry': False, 'config': {'spans': {}}, 'cases': {}}
            pair = {'kind': None, 'profile': None, 'trials': {'off': {'expect': {}}}}
            self.assertIn('MACHINE_NOT_QUIET_s', g6.expect_check(m, pair, 'off', [rec], tmp))
            self.assertNotIn('MACHINE_NOT_QUIET_s', g6.expect_check({**m, 'dry': True}, pair, 'off', [rec], tmp))
        finally:
            shutil.rmtree(tmp)

    def test_a_step_shorter_than_the_interval_is_checked_before_and_after(self):
        tmp = Path(tempfile.mkdtemp(prefix='g6-watch-'))
        try:
            w = FakeWatch(at_end=['BUSY: pid 77: process rustc'], new=['NEW_PROCESS: cargo (pid 78, user x)'])
            rec = g6.run_step({'id': 's', 'argv': ['/bin/sh', '-c', 'exit 0'], 'env': {}, 'timed': True}, tmp, 30, watch=w, interval=60)
            self.assertIn('BUSY: pid 77: process rustc', rec['machine_problems'])
            self.assertIn('NEW_PROCESS: cargo (pid 78, user x)', rec['machine_problems'])
            self.assertEqual(w.calls[0], 'now-before')
            self.assertNotIn('now-during', w.calls)
        finally:
            shutil.rmtree(tmp)

    def test_many_busy_processes_do_not_hide_a_new_process_in_the_record(self):
        tmp = Path(tempfile.mkdtemp(prefix='g6-watch-'))
        try:
            w = FakeWatch(at_end=[f'BUSY: pid {i}: process rustc' for i in range(1000, 1060)], new=['NEW_PROCESS: cargo (pid 78, user x)'])
            rec = g6.run_step({'id': 's', 'argv': ['/bin/sh', '-c', 'exit 0'], 'env': {}, 'timed': True}, tmp, 30, watch=w, interval=60)
            self.assertIn('NEW_PROCESS: cargo (pid 78, user x)', rec['machine_problems'])
            self.assertEqual(rec['machine_problem_count'], 61)
            self.assertLessEqual(len(rec['machine_problems']), 45)
        finally:
            shutil.rmtree(tmp)

    def test_a_real_process_started_during_a_step_is_seen(self):
        # a real `ps`, a real process: the step starts a sleep in its own session and leaves it (parent: launchd)
        tmp = Path(tempfile.mkdtemp(prefix='g6-real-'))
        pidf = tmp / 'pid'
        try:
            m = {'work': str(tmp), 'dry': False, 'config': {'max_load': 2.0, 'cpu_busy_pct': 30.0}}
            w = g6.Watch(m, slots=False)
            code = f"import subprocess; p = subprocess.Popen(['/bin/sleep', '20'], start_new_session=True); open({str(pidf)!r}, 'w').write(str(p.pid))"
            rec = g6.run_step({'id': 's', 'argv': [sys.executable, '-I', '-c', code], 'env': {}, 'timed': True}, tmp, 30, watch=w, interval=60)
            pid = int(pidf.read_text())
            self.assertTrue(any(x.startswith(f'NEW_PROCESS: sleep (pid {pid},') for x in rec['machine_problems']), rec['machine_problems'])
        finally:
            if pidf.is_file():
                try:
                    os.kill(int(pidf.read_text()), signal.SIGTERM)
                except ProcessLookupError:
                    pass
            shutil.rmtree(tmp)

    def test_a_process_started_during_a_step_invalidates_it(self):
        tmp = Path(tempfile.mkdtemp(prefix='g6-new-'))
        try:
            flag = tmp / 'flag'
            base = [row(10, '/usr/sbin/syslogd', cpu=1.0)]
            probe = SwitchProbe(base, base + [row(4321, '/usr/local/bin/node', 'node somewhere.js'), row(4322, '/System/Library/x/mdworker_shared')], flag)
            m = {'work': str(tmp), 'dry': False, 'config': {'max_load': 2.0, 'cpu_busy_pct': 30.0}}
            w = g6.Watch(m, probe)
            rec = g6.run_step({'id': 's', 'argv': ['/usr/bin/touch', str(flag)], 'env': {}, 'timed': True}, tmp, 30, watch=w, interval=60)
            self.assertTrue(any(x.startswith('NEW_PROCESS: node (pid 4321') for x in rec['machine_problems']), rec['machine_problems'])
            self.assertTrue(any('mdworker_shared' in x for x in rec['new_system_processes']))
            self.assertFalse(any('mdworker_shared' in x for x in rec['machine_problems']))
        finally:
            shutil.rmtree(tmp)

    def test_a_helper_session_running_a_job_is_busy(self):
        rows = [row(100, 'claude', 'claude --stream'), {**row(101, '/bin/zsh', 'zsh -c ls'), 'ppid': 100},
                row(200, 'claude', 'claude idle'), {**row(201, '/usr/local/bin/node', 'node mcp-server.js', cpu=0.5), 'ppid': 200},
                row(300, '/x/codex', 'codex app-server'), {**row(301, '/bin/bash', 'bash -c make'), 'ppid': 300},
                {**row(302, '/usr/bin/make', 'make all'), 'ppid': 301}]
        ok, rec = g6.preflight('/', 10, 2.0, FakeProbe(rows=rows), mine={1})
        self.assertEqual([(b['pid'], b['why']) for b in rec['busy']], [(302, 'agent session 300 (codex) runs a job: process make')])
        ok, rec = g6.preflight('/', 10, 2.0, FakeProbe(rows=rows[:6]), mine={1})  # the same sessions, no job: quiet
        self.assertTrue(ok, rec['problems'])

    # A real process list of this Mac (2026-12-05, `ps -axo pid=,ppid=,pgid=,pcpu=,comm=` and `args=`; the home folder
    # and long command lines shortened). T3 Code starts each Claude session with a watchdog shell that waits in `read`
    # for the session's whole life (re-check 2 of cdde579, N1). Sessions: 24914 idle; 25579 with a shell that waits in
    # `sleep`; 25877 the session that runs the runner (1622 its shell, 1623 the runner, 1624 its ps) and, in another
    # tool call, a `cargo build` through slot.sh (931-949 while it waits for a slot; REAL_PS_CARGO while cargo runs).
    REAL_PS = [
        (55230, 54854, 55230, 1.4, '/Applications/T3 Code (Nightly).app/Contents/MacOS/T3 Code (Nightly)', '/Applications/T3 Code (Nightly).app/Contents/MacOS/T3 Code (Nightly) --require /Applications/T3 Code (Nightly).app/Contents/Resources/app.as ...'),
        (24914, 55230, 24914, 2.3, 'claude', 'claude --output-format stream-json --verbose --input-format stream-json --thinking adaptive --thinking-display summarized --effort xhigh --m ...'),
        (24915, 24914, 24914, 0.0, '/bin/sh', '/bin/sh -c { trap \'\' TERM; read -r _ <&3; kill -TERM 0; sleep 5; kill -KILL 0; } </dev/null >/dev/null 2>&1 &\\012exec "$@" 3<&- t3-claude cl ...'),
        (24931, 24914, 24914, 0.0, '/Users/u/.paper/bin/paper', '/Users/u/.paper/bin/paper mcp'),
        (25579, 55230, 25579, 0.0, 'claude', 'claude --output-format stream-json --verbose --input-format stream-json --thinking adaptive --thinking-display summarized --effort xhigh --m ...'),
        (25580, 25579, 25579, 0.0, '/bin/sh', '/bin/sh -c { trap \'\' TERM; read -r _ <&3; kill -TERM 0; sleep 5; kill -KILL 0; } </dev/null >/dev/null 2>&1 &\\012exec "$@" 3<&- t3-claude cl ...'),
        (25633, 25579, 25579, 0.0, '/Users/u/.paper/bin/paper', '/Users/u/.paper/bin/paper mcp'),
        (60372, 25579, 60372, 0.0, '/bin/zsh', '/bin/zsh -c source /Users/u/.claude_second/shell-snapshots/snapshot-zsh-1796455388850-yiw2mv.sh 2>/dev/null || true && \\builtin setopt NO_EX ...'),
        (1004, 60372, 60372, 0.0, 'sleep', 'sleep 11'),
        (25877, 55230, 25877, 1.6, 'claude', 'claude --output-format stream-json --verbose --input-format stream-json --thinking adaptive --thinking-display summarized --effort xhigh --m ...'),
        (1622, 25877, 1622, 4.7, '/bin/zsh', '/bin/zsh -c source /Users/u/.claude_second/shell-snapshots/snapshot-zsh-1796455383852-u0s0jx.sh 2>/dev/null || true && \\builtin setopt NO_EX ...'),
        (1623, 1622, 1622, 4.7, '/opt/homebrew/Cellar/python@3.14/3.14.4/Frameworks/Python.framework/Versions/3.14/Resources/Python.app/Contents/MacOS/Python', '/opt/homebrew/Cellar/python@3.14/3.14.4/Frameworks/Python.framework/Versions/3.14/Resources/Python.app/Contents/MacOS/Python -I -'),
        (1624, 1623, 1622, 0.0, 'ps', ''),
        (25878, 25877, 25877, 0.0, '/bin/sh', '/bin/sh -c { trap \'\' TERM; read -r _ <&3; kill -TERM 0; sleep 5; kill -KILL 0; } </dev/null >/dev/null 2>&1 &\\012exec "$@" 3<&- t3-claude cl ...'),
        (25899, 25877, 25877, 0.0, '/Users/u/.paper/bin/paper', '/Users/u/.paper/bin/paper mcp'),
    ]
    REAL_PS_WAITING = [
        (931, 25877, 931, 0.0, '/bin/zsh', '/bin/zsh -c source /Users/u/.claude_second/shell-snapshots/snapshot-zsh-1796455383852-u0s0jx.sh 2>/dev/null || true && \\builtin setopt NO_EX ...'),
        (932, 931, 931, 0.0, '/bin/zsh', '/bin/zsh /Users/u/magpie-work-notes/slot.sh nice -n 15 cargo build'),
        (949, 932, 931, 0.0, 'sleep', 'sleep 15'),
    ]
    REAL_PS_CARGO = [
        (931, 25877, 931, 0.0, '/bin/zsh', '/bin/zsh -c source /Users/u/.claude_second/shell-snapshots/snapshot-zsh-1796455383852-u0s0jx.sh 2>/dev/null || true && \\builtin setopt NO_EX ...'),
        (932, 931, 931, 0.0, '/bin/zsh', '/bin/zsh /Users/u/magpie-work-notes/slot.sh nice -n 15 cargo build'),
        (42108, 932, 931, 0.0, '/Users/u/.rustup/toolchains/stable-aarch64-apple-darwin/bin/cargo', '/Users/u/.rustup/toolchains/stable-aarch64-apple-darwin/bin/cargo build'),
        (42128, 42108, 931, 0.0, '/tmp/g6h/pf/target/debug/build/g6h-preflight-probe-804ef0beac3f6022/build-script-build', '/tmp/g6h/pf/target/debug/build/g6h-preflight-probe-804ef0beac3f6022/build-script-build'),
    ]
    RUNNER = {1623, 1622, 25877, 55230, 54854}   # own_pids() of the runner: itself and its ancestors

    @staticmethod
    def real(rows):
        return [{'pid': p, 'ppid': pp, 'pgid': g, 'cpu': c, 'user': 'u', 'comm': comm, 'args': args} for p, pp, g, c, comm, args in rows]

    def test_idle_sessions_and_their_watchdog_shells_are_not_jobs_on_a_real_process_list(self):
        ok, rec = g6.preflight('/', 10, 2.0, FakeProbe(rows=self.real(self.REAL_PS)), mine=self.RUNNER)
        self.assertTrue(ok, rec['problems'])   # 3 sessions, 3 watchdog shells, a shell in `sleep`, the runner: quiet
        self.assertEqual(rec['busy'], [])

    def test_a_cargo_build_of_a_session_on_a_real_process_list_is_busy(self):
        for extra, heavy in [(self.REAL_PS_WAITING, {932}), (self.REAL_PS_CARGO, {932, 42108})]:
            ok, rec = g6.preflight('/', 10, 2.0, FakeProbe(rows=self.real(self.REAL_PS + extra)), mine=self.RUNNER)
            self.assertFalse(ok)
            busy = {b['pid']: b['why'] for b in rec['busy']}
            self.assertTrue(busy and all(w.startswith('agent session 25877 (claude) runs a job: ') for w in busy.values()), busy)
            self.assertFalse(set(busy) & {24914, 24915, 25579, 25580, 60372, 1004, 25877, 25878, 1622, 1623, 1624}, busy)
            self.assertEqual(set(busy), heavy)
        self.assertTrue(busy[42108].endswith('runs a job: process cargo'), busy)


class SlotHold(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix='g6-slots-'))

    def tearDown(self):
        shutil.rmtree(self.tmp)

    def test_the_window_holds_every_slot_and_releases_only_its_own(self):
        s = g6.Slots(self.tmp, count=4)
        self.assertIsNone(s.acquire())
        self.assertEqual(sorted(p.name for p in self.tmp.iterdir()), ['1', '2', '3', '4'])
        self.assertTrue(all((self.tmp / n / 'pid').read_text().strip() == str(os.getpid()) for n in '1234'))
        s.release()
        self.assertEqual(list(self.tmp.iterdir()), [])

    def test_a_slot_held_by_a_live_process_refuses_the_window(self):
        p = subprocess.Popen(['/bin/sleep', '30'])
        try:
            (self.tmp / '3').mkdir()
            (self.tmp / '3' / 'pid').write_text(f'{p.pid}\n')
            s = g6.Slots(self.tmp, count=4)
            self.assertRegex(s.acquire() or '', 'slot 3 exists .*alive')
            self.assertEqual(sorted(x.name for x in self.tmp.iterdir()), ['3'])
        finally:
            p.kill()
            p.wait()

    def test_a_slot_of_a_holder_that_is_gone_is_refused_and_never_taken_over(self):
        (self.tmp / '2').mkdir()
        (self.tmp / '2' / 'pid').write_text('999999\n')
        s = g6.Slots(self.tmp, count=4)
        self.assertRegex(s.acquire() or '', 'slot 2 exists .*not alive')
        self.assertEqual(sorted(x.name for x in self.tmp.iterdir()), ['2'])
        self.assertEqual((self.tmp / '2' / 'pid').read_text(), '999999\n')  # never removed or rewritten

    def test_a_slot_that_appears_during_the_start_is_refused_and_left_alone(self):
        tmp = self.tmp

        class Racing(g6.Slots):
            def others(self):
                if len(self.held) == self.count and not (tmp / '70').exists():  # another wrapper with MAGPIE_SLOTS=70 claims now
                    (tmp / '70').mkdir()
                    (tmp / '70' / 'pid').write_text(f'{os.getppid()}\n')
                return super().others()
        s = Racing(tmp, count=3)
        self.assertRegex(s.acquire() or '', 'slot 70 appeared')
        self.assertEqual(sorted(x.name for x in tmp.iterdir()), ['70'])

    def test_a_slot_lost_or_taken_during_the_window_invalidates_the_step(self):
        s = g6.Slots(self.tmp, count=4)
        self.assertIsNone(s.acquire())
        m = {'work': str(self.tmp), 'dry': False, 'config': {'max_load': 2.0, 'cpu_busy_pct': 30.0}}
        w = g6.Watch(m, FakeProbe(rows=[row(10, '/usr/sbin/syslogd', cpu=1.0)]), slots=s)
        self.assertEqual(w.now(), [])
        # two wrappers race on a stale slot: one removes the window's slot 3 by its path and claims it
        shutil.rmtree(self.tmp / '3')
        (self.tmp / '3').mkdir()
        (self.tmp / '3' / 'pid').write_text('424242\n')
        (self.tmp / '70').mkdir()   # a wrapper with MAGPIE_SLOTS=70
        rec = g6.run_step({'id': 's', 'argv': ['/usr/bin/true'], 'env': {}, 'timed': True}, self.tmp, 30, watch=w, interval=60)
        self.assertIn('SLOT_LOST: slot 3 is not held by the window (pid 424242)', rec['machine_problems'])
        self.assertIn('SLOT_TAKEN: slot 70 exists during the window', rec['machine_problems'])
        s.release()
        self.assertEqual(sorted(x.name for x in self.tmp.iterdir() if x.name.isdigit()), ['3', '70'])  # not the window's: left alone
        self.assertEqual((self.tmp / '3' / 'pid').read_text(), '424242\n')

    def test_the_window_needs_a_slot_folder(self):
        self.assertRegex(g6.Slots(self.tmp / 'none', count=2).acquire() or '', 'no slot folder')
        self.assertIn('no shared heavy-job slots to hold (slots_dir)', g6.protocol_of(plan_cfg(slots_dir=None))['deviations'])
        self.assertIn('monitor_seconds 3600 > 5.0', g6.protocol_of(plan_cfg(monitor_seconds=3600))['deviations'])


# ---------- steps ----------

class Steps(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix='g6-step-'))

    def tearDown(self):
        shutil.rmtree(self.tmp)

    def test_exit_code_is_the_commands_own(self):
        r = g6.run_step({'id': 's', 'argv': ['/bin/sh', '-c', 'echo hi; exit 3'], 'env': {}}, self.tmp, 30)
        self.assertEqual((r['exit'], r['code']), (3, 'EXIT_3'))
        self.assertIsNotNone(r['real_seconds'])
        self.assertIsNotNone(r['peak_memory_footprint_bytes'])

    def test_a_step_over_its_cap_fails_and_its_group_is_gone(self):
        t = time.time()
        r = g6.run_step({'id': 's', 'argv': ['/bin/sh', '-c', 'sleep 60 & sleep 60'], 'env': {}}, self.tmp, 1)
        self.assertEqual(r['code'], 'TIMEOUT')
        self.assertLess(time.time() - t, 40)

    def test_a_process_left_behind_is_a_failure_and_is_stopped(self):
        pidfile = self.tmp / 'pid'
        r = g6.run_step({'id': 's', 'argv': ['/bin/sh', '-c', f'sleep 60 & echo $! > {pidfile}; exit 0'], 'env': {}, 'measure': False}, self.tmp, 30)
        self.assertEqual(r['code'], 'LEFTOVER_PROCESSES')
        pid = int(pidfile.read_text())
        time.sleep(0.2)
        with self.assertRaises(ProcessLookupError):
            os.kill(pid, 0)

    def test_the_callers_environment_does_not_leak(self):
        os.environ['PIECES'] = '1'
        os.environ['MAGPIE_BENCH_RUNS'] = '1'
        try:
            g6.run_step({'id': 's', 'argv': ['/bin/sh', '-c', 'echo "${PIECES:-unset} ${MAGPIE_BENCH_RUNS:-unset} $MAGPIE_BENCH_PIECES"'],
                         'env': {'MAGPIE_BENCH_PIECES': '0'}, 'measure': False}, self.tmp, 30)
        finally:
            del os.environ['PIECES'], os.environ['MAGPIE_BENCH_RUNS']
        self.assertEqual((self.tmp / 's.out').read_text().strip(), 'unset unset 0')

    def test_the_slot_wrapper_is_outside_the_clock_and_keeps_the_exit_code(self):
        slot = self.tmp / 'slot.sh'
        slot.write_text('#!/bin/sh\necho "$@" > "$(dirname "$0")/slot-args"; sleep 1; "$@"\n')
        slot.chmod(0o755)
        r = g6.run_step({'id': 's', 'argv': ['/bin/sh', '-c', 'exit 5'], 'env': {}}, self.tmp, 30, str(slot))
        self.assertEqual((r['exit'], r['code'], r['slot']), (5, 'EXIT_5', True))
        self.assertTrue((self.tmp / 'slot-args').read_text().startswith('/usr/bin/time -l /bin/sh'))
        self.assertLess(r['real_seconds'], 0.9)

    def test_parse_time(self):
        t = g6.parse_time('        1.25 real         0.50 user         0.10 sys\n  123456  maximum resident set size\n  98765  peak memory footprint\n')
        self.assertEqual(t, {'real_seconds': 1.25, 'max_rss_bytes': 123456, 'peak_memory_footprint_bytes': 98765})


# ---------- attempts and resume (finding 4) ----------

class Attempts(unittest.TestCase):
    """A source pair S (writes a result, keeps its store) and a pair D that reads S's store (like C reads B)."""

    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix='g6-att-'))
        self.work = make_work(self.tmp)
        w = self.work

        def steps(script):
            return {s: {'dir': f'{w}/trials/X/{g6.ATT}/{s}', 'expect': {}, 'steps': [{'id': 'x', 'timed': False, 'measure': False, 'env': {},
                    'argv': ['/bin/sh', '-c', script, 'x', f'{w}/trials/@P@/{g6.ATT}/{s}', f'{w}/trials/S-r1/{g6.SRC}/{s}/stores']}]} for s in g6.SIDES}
        S = {'pair_id': 'S-r1', 'stem': 'S-', 'stage': 'B', 'row': 'load', 'profile': None, 'round': 1, 'order': ['off', 'on'], 'kind': None, 'source': None,
             'keep_stores': True, 'trials': steps('mkdir -p "$1/stores/store" && echo \'{"v": 1}\' > "$1/r.json"')}
        D = {'pair_id': 'D-r1', 'stem': 'D-', 'stage': 'C', 'row': 'kinds', 'profile': None, 'round': 1, 'order': ['off', 'on'], 'kind': None, 'source': 'S-r1',
             'keep_stores': False, 'trials': steps('test -d "$2/store" && echo \'{"d": 1}\' > "$1/r.json"')}
        for p in (S, D):
            for s in g6.SIDES:
                p['trials'][s]['steps'][0]['argv'][4] = p['trials'][s]['steps'][0]['argv'][4].replace('@P@', p['pair_id'])
        self.S, self.D = S, D
        self.m = {'run_id': 'run1', 'work': str(w), 'dry': True, 'groups': [{'group': 'T', 'pairs': [S, D]}], 'binaries': {}, 'cases': {},
                  'runner': {'frozen': {}}, 'config': {'step_cap_seconds': 30, 'slot': None, 'monitor_seconds': 1, 'max_load': 2.0, 'cpu_busy_pct': 30.0, 'spans': {}}}

    def tearDown(self):
        shutil.rmtree(self.tmp)

    def run_groups(self):
        g6.run_groups(self.m, ['T'], Args(), lambda s: None)

    def test_a_complete_pair_is_not_run_again(self):
        self.run_groups()
        self.run_groups()
        self.assertEqual(sorted(p.name for p in (self.work / 'trials' / 'S-r1').iterdir() if p.name.startswith('a')), ['a1'])
        self.assertEqual(g6.load_pointer(self.m, 'D-r1')['source'], {'pair': 'S-r1', 'attempt': 'a1'})

    def test_an_interrupted_attempt_leaves_no_pointer_and_runs_again(self):
        real, calls = g6.run_step, []

        def stop_on_the_second_side(step, td, *a, **k):
            calls.append(td)
            if len(calls) == 2:
                raise KeyboardInterrupt
            return real(step, td, *a, **k)
        g6.run_step = stop_on_the_second_side
        try:
            with self.assertRaises(KeyboardInterrupt):
                self.run_groups()
        finally:
            g6.run_step = real
        self.assertIsNone(g6.load_pointer(self.m, 'S-r1'))
        self.run_groups()
        self.assertEqual(g6.load_pointer(self.m, 'S-r1')['attempt'], 'a2')
        self.assertTrue((self.work / 'trials' / 'S-r1' / 'a1' / 'off' / 'x.out').exists())  # the interrupted attempt stays

    def test_an_interruption_before_the_pointer_keeps_the_old_pointer(self):
        complete(self.m, 'S-r1', 'a1', ok=False)  # a failed attempt: the pair runs again
        real = g6.publish_pointer

        def boom(*a):
            raise KeyboardInterrupt
        g6.publish_pointer = boom
        try:
            with self.assertRaises(KeyboardInterrupt):
                self.run_groups()
        finally:
            g6.publish_pointer = real
        p = g6.load_pointer(self.m, 'S-r1')
        self.assertEqual((p['attempt'], p['ok']), ('a1', False))
        self.assertTrue((self.work / 'checkpoints' / 'S-r1' / 'a2.json').exists())
        self.run_groups()
        self.assertEqual(g6.load_pointer(self.m, 'S-r1')['attempt'], 'a3')

    def test_a_dependent_pair_is_stale_when_its_source_changes(self):
        self.run_groups()
        self.assertTrue(g6.current(self.m, self.D))
        for s in g6.SIDES:
            (self.work / 'trials' / 'S-r1' / 'a2' / s / 'stores' / 'store').mkdir(parents=True)
        complete(self.m, 'S-r1', 'a2', ok=True)
        self.assertIsNone(g6.current(self.m, self.D))
        self.run_groups()
        self.assertEqual(g6.load_pointer(self.m, 'D-r1')['source']['attempt'], 'a2')

    def test_changed_evidence_makes_the_pair_invalid(self):
        self.run_groups()
        f = self.work / 'results' / 'S-r1' / 'a1' / 'off' / 'r.json'
        f.write_text('{"v": 2}')
        self.assertTrue(g6.load_pointer(self.m, 'S-r1')['invalid'].startswith('RESULT_FILE_CHANGED'))
        self.assertIsNone(g6.current(self.m, self.S))
        f.write_text('{"v": 1}\n')
        rec = self.work / 'checkpoints' / 'S-r1' / 'a1.json'
        rec.write_text(rec.read_text().replace('"ok": true', '"ok": true ', 1))
        self.assertEqual(g6.load_pointer(self.m, 'S-r1')['invalid'], 'ATTEMPT_RECORD_CHANGED')

    def harness_changes_after(self, nth):
        """Runs S alone; a frozen file of the harness changes right after the nth step (1: between the sides; 2: after
        the last side, before the record is published)."""
        frozen = self.tmp / 'frozen.sh'
        frozen.write_text('version one\n')
        self.m['runner']['frozen'] = {str(frozen): g6.sha256_file(frozen)}
        self.m['groups'] = [{'group': 'T', 'pairs': [self.S]}]
        real, calls = g6.run_step, []

        def change(step, td, *a, **k):
            r = real(step, td, *a, **k)
            calls.append(td)
            if len(calls) == nth:
                frozen.write_text('version two\n')
            return r
        g6.run_step = change
        try:
            with self.assertRaises(SystemExit) as e:
                self.run_groups()
            self.assertEqual(e.exception.code, 1)
        finally:
            g6.run_step = real
        p = g6.load_pointer(self.m, 'S-r1')
        self.assertFalse(p['ok'])
        self.assertIsNone(g6.current(self.m, self.S))
        self.steps_run = len(calls)
        return [x for s in p['sides'].values() for x in s['problems']]

    def test_a_harness_change_between_the_sides_fails_the_pair(self):
        probs = self.harness_changes_after(1)
        self.assertTrue(any(x.startswith('HARNESS_CHANGED') for x in probs), probs)
        # seen BEFORE the second side: no step of it ran with the changed file (the check at the end of the pair would
        # see the change too, but only after the second side was timed with it)
        self.assertEqual(self.steps_run, 1)

    def test_a_harness_change_after_the_last_side_fails_the_pair(self):
        probs = self.harness_changes_after(2)
        self.assertTrue(any(x.startswith('HARNESS_CHANGED') for x in probs), probs)

    def test_only_stores_are_deleted(self):
        self.run_groups()
        d = self.work / 'trials' / 'D-r1' / 'a1' / 'off'
        self.assertFalse((d / 'stores').exists())
        self.assertTrue((d / 'x.out').exists() and (d / 'x.err').exists())
        self.assertTrue((self.work / 'trials' / 'S-r1' / 'a1' / 'off' / 'stores' / 'store').exists())  # a kept load stays for its readers
        self.assertTrue((self.work / 'results' / 'D-r1' / 'a1' / 'off' / 'r.json').exists())
        for st in (self.work / 'trials').glob('*/a*/*/stores'):
            g6.rm_owned(st, 'run1', self.work)
        self.assertTrue((self.work / 'trials' / 'S-r1' / 'a1' / 'off' / 'x.out').exists())


# ---------- frozen scripts, cases, evidence (finding 5) ----------

class Frozen(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix='g6-frz-'))

    def tearDown(self):
        shutil.rmtree(self.tmp)

    def test_every_rule_is_in_the_acceptance_document(self):
        rules = json.loads((HERE / 'rules.json').read_text())['rules']
        doc = (g6.REPO / 'docs/gate6/acceptance.md').read_text()
        for r in rules:
            self.assertIn(r['id'], doc, r['id'])

    def test_a_changed_script_between_rounds_is_refused(self):
        m = {'runner': {'frozen': {'bench/gate6/rules.json': '0' * 64}}, 'cases': {}}
        with self.assertRaises(SystemExit) as e:
            g6.check_frozen(m)
        self.assertEqual(e.exception.code, 3)
        g6.check_frozen({'runner': {'frozen': {f: g6.sha256_file(g6.REPO / f) for f in g6.FROZEN_FILES}}, 'cases': {}})

    def test_a_changed_case_with_the_same_id_is_refused(self):
        c = self.tmp / 'cases.json'
        c.write_text(json.dumps({'cases': [{'id': 'word_miss-0', 'filter': {'text': {'words': 'zqxva'}}}]}))
        m = {'runner': {'frozen': {}}, 'cases': {'small': {'path': str(c), 'sha256': g6.sha256_file(c)}}}
        g6.check_frozen(m)
        c.write_text(json.dumps({'cases': [{'id': 'word_miss-0', 'filter': {'text': {'words': 'zqxvb'}}}]}))
        with self.assertRaises(SystemExit) as e:
            g6.check_frozen(m)
        self.assertEqual(e.exception.code, 3)

    def test_a_result_of_other_cases_is_refused(self):
        td = self.tmp / 'side'
        td.mkdir()
        (td / 'kinds.json').write_text(json.dumps({'status': 'ok', 'pieces': True, 'pieces_default_build': False, 'cases_sha256': 'd' * 64}))
        m = {'dry': True, 'config': {'spans': {}}, 'cases': {'small': {'sha256': 'c' * 64}}}
        pair = {'kind': 'kinds', 'profile': 'small', 'trials': {'on': {'expect': {'pieces': True}}}}
        self.assertIn('CASES_CHANGED_kinds.json', g6.expect_check(m, pair, 'on', [], td))

    def test_a_changed_input_is_refused(self):
        f = self.tmp / 'spans.ndjson'
        f.write_text('{}\n')
        st = f.stat()
        m = {'inputs': {'p': {'spans.ndjson': {'path': str(f), 'sha256': g6.sha256_file(f), 'bytes': st.st_size, 'mtime_ns': st.st_mtime_ns}}}}
        g6.check_inputs(m, ['p'], full=True)
        f.write_text('[]\n')
        os.utime(f, ns=(st.st_atime_ns, st.st_mtime_ns))
        with self.assertRaises(SystemExit) as e:
            g6.check_inputs(m, ['p'], full=True)  # same size, same time: only the content hash sees it
        self.assertEqual(e.exception.code, 3)

    def test_the_report_reads_the_frozen_rules_of_the_manifest(self):
        work = make_work(self.tmp)
        m = full_manifest(work)
        for r in m['rules']['frozen']['rules']:
            if r['id'] == 'G6-WORD':
                r['line'] = 100.0
        self.assertEqual(g6.Report(m).lines['G6-WORD'], 100.0)

    def test_the_report_refuses_a_changed_manifest_unless_diagnostic(self):
        work = make_work(self.tmp)
        mp = work / 'manifest.json'
        mp.write_text(json.dumps(full_manifest(work)))
        (work / 'manifest.json.sha256').write_text('0' * 64 + '  manifest.json\n')
        args = type('A', (), {'manifest': str(mp), 'out': str(work / 'r.md'), 'diagnostic': False})()
        with self.assertRaises(SystemExit) as e:
            g6.cmd_report(args)
        self.assertEqual(e.exception.code, 3)
        args.diagnostic = True
        g6.cmd_report(args)
        self.assertIn('DIAGNOSTIC', (work / 'r.md').read_text())

    def test_a_built_manifest_has_every_key_of_the_schema(self):
        schema = json.loads((HERE / 'manifest.schema.json').read_text())
        m = full_manifest('/work')

        def check(v, s, where):
            for k in s.get('required', []):
                self.assertIn(k, v, f'{where}: {k}')
            for k, sub in s.get('properties', {}).items():
                if k in v and isinstance(sub, dict):
                    if sub.get('type') == 'array' and 'items' in sub:
                        for i, x in enumerate(v[k]):
                            check(x, sub['items'], f'{where}.{k}[{i}]')
                    elif sub.get('type') == 'object':
                        check(v[k], sub, f'{where}.{k}')
            ap = s.get('additionalProperties')
            if isinstance(ap, dict) and isinstance(v, dict):
                for k, x in v.items():
                    if k not in s.get('properties', {}):
                        check(x, ap, f'{where}.{k}')
        check(m, schema, 'manifest')
        json.dumps(m)

    def test_a_changed_manifest_is_refused(self):
        mp = self.tmp / 'm.json'
        mp.write_text(json.dumps({'schema': g6.MANIFEST_SCHEMA}))
        (self.tmp / 'm.json.sha256').write_text(g6.sha256_file(mp) + '  m.json\n')
        mp.write_text(json.dumps({'schema': g6.MANIFEST_SCHEMA, 'x': 1}))
        with self.assertRaises(SystemExit) as e:
            g6.load_manifest(mp)
        self.assertEqual(e.exception.code, 3)


# ---------- the checks of a side (findings 1, 2) ----------

class SideChecks(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix='g6-side-'))
        self.td = self.tmp / 'side'
        (self.td / 'stores').mkdir(parents=True)
        self.m = {'dry': True, 'work': str(self.tmp), 'config': {'spans': {'small': 5}}, 'cases': {'small': {'sha256': 'c' * 64}}}

    def tearDown(self):
        shutil.rmtree(self.tmp)

    def pair(self, kind):
        return {'kind': kind, 'profile': 'small', 'trials': {'on': {'expect': {'pieces': True}}}}

    def test_concurrent_calls_must_each_be_checked(self):
        base = {'status': 'ok', 'pieces': True, 'pieces_default_build': False, 'cases_sha256': 'c' * 64}
        rec = lambda state, ok=True, wrong=0: {'key': f'{state}/word-0/count', 'state': state, 'ok': ok, 'calls': 7, 'wrong_or_error': wrong}
        (self.td / 'readers.json').write_text(json.dumps({**base, 'results': [rec('fresh_open')]}))
        probs = g6.expect_check(self.m, self.pair('readers'), 'on', [], self.td)
        self.assertIn('UNCHECKED_CONCURRENT_CALLS_callers_many', probs)
        (self.td / 'readers.json').write_text(json.dumps({**base, 'results': [rec('callers_one'), rec('callers_many', ok=False, wrong=1)]}))
        self.assertIn('UNCHECKED_CONCURRENT_CALLS_callers_many', g6.expect_check(self.m, self.pair('readers'), 'on', [], self.td))
        (self.td / 'readers.json').write_text(json.dumps({**base, 'results': [rec('callers_one'), rec('callers_many')] + MERGED}))
        self.assertEqual(g6.expect_check(self.m, self.pair('readers'), 'on', [], self.td), [])

    def test_the_first_call_after_a_merge_must_be_checked(self):
        base = {'status': 'ok', 'pieces': True, 'pieces_default_build': False, 'cases_sha256': 'c' * 64}
        calls = [{'key': f'{m}/word-0/count', 'state': m, 'ok': True, 'calls': 7, 'wrong_or_error': 0} for m in ['callers_one', 'callers_many']]
        check = lambda results: (self.td / 'readers.json').write_text(json.dumps({**base, 'results': calls + results})) and \
            g6.expect_check(self.m, self.pair('readers'), 'on', [], self.td)
        self.assertIn('UNCHECKED_MERGE', check([]))                       # the old readers file: no merge at all
        self.assertIn('UNCHECKED_MERGE', check(MERGED[:1]))               # merged, but no first call checked
        self.assertIn('UNCHECKED_MERGE', check([{**MERGED[0], 'ok': False, 'code': 'NO_MERGE'}] + MERGED[1:]))   # the purge merged nothing
        self.assertIn('UNCHECKED_MERGE', check(MERGED[:1] + [{**MERGED[1], 'ok': False}]))
        self.assertEqual(check(MERGED), [])
        self.assertTrue(any(c.startswith('UNCHECKED_MERGE') for c in g6.VALIDITY), 'an unchecked merge stops the window')

    def test_the_hidden_w_is_set_only_where_the_plan_says(self):
        st = {'pieces': True, 'pieces_default_build': False, 'spans': 5, 'snap': {'complete': True}}
        (self.td / 'digest.json').write_text(json.dumps({'status': 'ok', 'pieces': True}))
        small_w = {'kind': 'small-w', 'profile': 'small', 'trials': {'on': {'expect': {'pieces': True, 'writer_bytes': 1 << 20}}}}
        check = lambda state, pair: (self.td / 'stores' / 'store.ingest.json').write_text(json.dumps(state)) and g6.expect_check(self.m, pair, 'on', [], self.td)
        self.assertIn('WRITER_BYTES_MISMATCH', check(st, small_w))                                             # the variable did not reach the binary
        self.assertIn('WRITER_BYTES_MISMATCH_ledger', check({**st, 'writer_bytes': 1 << 20, 'budget': {'w': {'limit': 128 << 20}}}, small_w))   # not the store's W
        self.assertEqual(check({**st, 'writer_bytes': 1 << 20, 'budget': {'w': {'limit': 1 << 20}}}, small_w), [])
        self.assertIn('WRITER_BYTES_MISMATCH', check({**st, 'writer_bytes': 1 << 20}, self.pair('load')))       # a load of the constant W may not have it
        self.assertEqual(check(st, self.pair('load')), [])
        self.assertTrue(any(c.startswith('WRITER_BYTES') for c in g6.VALIDITY))

    def test_the_hidden_w_of_f4_reaches_every_write_of_the_bigtrace(self):
        w = 1 << 23
        f4 = {'kind': 'stress', 'profile': None, 'trials': {'on': {'expect': {'pieces': True, 'workload': 'repeated-history', 'writer_bytes': w}}}}
        i1 = {'kind': 'stress', 'profile': None, 'trials': {'on': {'expect': {'pieces': True, 'workload': 'repeated-history'}}}}
        trace = lambda limit: {'spans': 300, 'write': {'budget': {'w': {'limit': limit}}}}
        base = {'pieces': True, 'workload': 'repeated-history', 'pass': True}
        check = lambda v, pair: (self.td / 'bigtrace.json').write_text(json.dumps(v)) and g6.expect_check(self.m, pair, 'on', [], self.td)
        self.assertIn('WRITER_BYTES_MISMATCH', check({**base, 'traces': [trace(w)]}, f4))                               # the flag did not reach the binary
        self.assertIn('WRITER_BYTES_MISMATCH_ledger', check({**base, 'writer_bytes': w, 'traces': [trace(w), trace(128 << 20)]}, f4))   # one write had another W
        self.assertIn('WRITER_BYTES_MISMATCH_ledger', check({**base, 'writer_bytes': w, 'traces': []}, f4))            # no write to read it from
        self.assertEqual(check({**base, 'writer_bytes': w, 'traces': [trace(w), trace(w)]}, f4), [])
        self.assertIn('WRITER_BYTES_MISMATCH', check({**base, 'writer_bytes': w, 'traces': [trace(w)]}, i1))            # row I has the constant W
        self.assertEqual(check({**base, 'writer_bytes': None, 'traces': [trace(128 << 20)]}, i1), [])

    def test_off_and_on_must_give_the_same_first_answers_after_a_merge(self):
        sides = {s: self.tmp / s for s in g6.SIDES}
        for s, d in sides.items():
            d.mkdir()
            n = 3 if s == 'off' else 4
            (d / 'readers.json').write_text(json.dumps({'results': MERGED[:1] + [{**MERGED[1], 'answer': {'count': n}}]}))
        self.assertTrue(g6.cross_check(self.m, {'kind': 'readers'}, sides)[0].startswith('OFF_ON_DIFFER_readers.json'))
        (sides['on'] / 'readers.json').write_text((sides['off'] / 'readers.json').read_text())
        self.assertEqual(g6.cross_check(self.m, {'kind': 'readers'}, sides), [])

    def test_a_measured_load_needs_its_export_digest(self):
        (self.td / 'stores' / 'store.ingest.json').write_text(json.dumps({'pieces': True, 'pieces_default_build': False, 'spans': 5, 'snap': {'complete': True}}))
        self.assertIn('WRONG_ANSWER_digest.json', g6.expect_check(self.m, self.pair('load'), 'on', [], self.td))
        (self.td / 'digest.json').write_text(json.dumps({'status': 'ok', 'pieces': True}))
        self.assertEqual(g6.expect_check(self.m, self.pair('load'), 'on', [], self.td), [])

    def test_each_reimport_pass_must_be_the_oracle_export(self):
        (self.tmp / 'oracles').mkdir()
        (self.tmp / 'oracles' / 'reads-small.json').write_text(json.dumps({'results': [{'key': 'export', 'answer': {'lines': 5, 'multiset': 'ab'}}]}))
        good = {'lines': 5, 'multiset': 'ab'}
        (self.td / 'stores' / 'store.reimport.json').write_text(json.dumps({'pieces': True, 'passes': [{'export_digest': good}, {'export_digest': {'lines': 5, 'multiset': 'ac'}}]}))
        self.assertIn('WRONG_ANSWER_REIMPORT', g6.expect_check(self.m, self.pair('reimport'), 'on', [], self.td))
        (self.td / 'stores' / 'store.reimport.json').write_text(json.dumps({'pieces': True, 'passes': [{'export_digest': good}, {'export_digest': good}]}))
        self.assertEqual(g6.expect_check(self.m, self.pair('reimport'), 'on', [], self.td), [])

    def test_the_aggregate_kind_must_ask_for_sums(self):
        base = {'status': 'ok', 'pieces': True, 'pieces_default_build': False, 'cases_sha256': 'c' * 64}
        agg = lambda metrics: {'key': 'agg_model-0/rows', 'kind': 'agg_model', 'ok': True, 'answer': {'rows': 2, 'rows_sha256': 'x', **({'metrics': metrics} if metrics is not None else {})}}
        (self.td / 'kinds.json').write_text(json.dumps({**base, 'results': [agg(None)]}))
        self.assertIn('AGG_WITHOUT_SUMS', g6.expect_check(self.m, self.pair('kinds'), 'on', [], self.td))
        (self.td / 'kinds.json').write_text(json.dumps({**base, 'results': [agg(['total_tokens', 'cost_nanos', 'duration_ms'])]}))
        self.assertEqual(g6.expect_check(self.m, self.pair('kinds'), 'on', [], self.td), [])
        src = (g6.REPO / 'bench/magpie/src/gate6.rs').read_text()
        self.assertIn('GroupBy::Field(StrField::Model), &AGG_METRICS)', src)
        self.assertRegex(src, r'const AGG_METRICS: \[Metric; [1-9]\] = \[Metric::')

    def test_every_session_family_must_have_its_checked_cases(self):
        base = {'status': 'ok', 'pieces': True, 'pieces_default_build': False}
        fams = lambda ks: [{'key': f'session/0/{k}/x/count', 'kind': k, 'ok': True} for k in ks]
        (self.td / 'upserts.json').write_text(json.dumps({**base, 'results': fams(['word_session'])}))
        probs = g6.expect_check(self.m, self.pair('upserts'), 'on', [], self.td)
        self.assertEqual(sorted(probs), sorted(f'SESSION_FAMILY_MISSING_{k}' for k in g6.SESSION_KINDS if k != 'word_session'))
        (self.td / 'upserts.json').write_text(json.dumps({**base, 'results': fams(g6.SESSION_KINDS)}))
        self.assertEqual(g6.expect_check(self.m, self.pair('upserts'), 'on', [], self.td), [])

    def test_a_failed_import_keeps_its_timer_logs(self):
        # the import script, run from a copy of its tree (never in the checkout), with a load that fails at once
        src = Path(os.environ.get('G6_PLANTED_IMPORT_SH') or g6.REPO / 'bench/import/run.sh')
        root = self.tmp / 'tree'
        (root / 'bench' / 'import').mkdir(parents=True)
        shutil.copy(src, root / 'bench' / 'import' / 'run.sh')
        bins = self.tmp / 'bin'
        bins.mkdir()
        (bins / 'magpie-bench').write_text('#!/bin/sh\necho "a load that fails" >&2\nexit 1\n')
        (bins / 'magpie-bench').chmod(0o755)
        (self.tmp / 'data' / 'small').mkdir(parents=True)
        (self.tmp / 'data' / 'small' / 'spans.ndjson').write_text('{}\n')
        logs = self.tmp / 'logs'
        logs.mkdir()
        env = {'PATH': os.environ['PATH'], 'HOME': os.environ['HOME'], 'FAIR_PREBUILT': '1', 'GATE6_BIN': str(bins), 'GATE6_DATA': str(self.tmp / 'data'),
               'GATE6_WORK': str(self.tmp / 'w'), 'GATE6_LOGS': str(logs), 'RESULTS': str(self.tmp / 'out'), 'PIECES': '0'}
        r = subprocess.run(['/bin/sh', str(root / 'bench' / 'import' / 'run.sh'), 'small', '256'], env=env, capture_output=True, text=True, timeout=60)
        self.assertNotEqual(r.returncode, 0)
        self.assertTrue((logs / 'direct.log').is_file(), (r.stderr[-500:], list(logs.iterdir())))
        self.assertIn('a load that fails', (logs / 'direct.log').read_text())
        self.assertIn('real', (logs / 'direct.log').read_text())  # the /usr/bin/time record

    def test_verify_checks_the_inputs_first(self):
        f = self.tmp / 'spans.ndjson'
        f.write_text('{}\n')
        st = f.stat()
        m = {'config': {'profiles': ['p']}, 'inputs': {'p': {'spans.ndjson': {'path': str(f), 'sha256': '0' * 64, 'bytes': st.st_size, 'mtime_ns': st.st_mtime_ns}}}}
        saved = g6.load_manifest, g6.check_binaries
        try:
            g6.load_manifest = lambda p, check=True: m
            g6.check_binaries = lambda m: None
            with self.assertRaises(SystemExit) as e:
                g6.cmd_verify(type('A', (), {'manifest': 'x', 'test_build_json': None})())
            self.assertEqual(e.exception.code, 3)
        finally:
            g6.load_manifest, g6.check_binaries = saved

    def test_off_and_on_must_agree_after_a_refresh(self):
        dirs = {s: self.tmp / s for s in g6.SIDES}
        for s, n in [('off', 3), ('on', 4)]:
            dirs[s].mkdir()
            (dirs[s] / 'readers.json').write_text(json.dumps({'results': [{'key': 'first_after_refresh/word-0/count', 'answer': {'count': n}}]}))
        self.assertTrue(g6.cross_check({}, {'kind': 'readers'}, dirs))
        (dirs['on'] / 'readers.json').write_text((dirs['off'] / 'readers.json').read_text())
        self.assertEqual(g6.cross_check({}, {'kind': 'readers'}, dirs), [])


# ---------- the sentinel (finding 8) and the protocol (finding 9) ----------

class SentinelAndProtocol(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix='g6-sent-'))
        self.work = make_work(self.tmp)

    def tearDown(self):
        shutil.rmtree(self.tmp)

    def sentinel_files(self, slow):
        kinds = lambda ms: {'results': [{'kind': k, 'key': f'{k}-0/{mode}', 'warm_ms': [ms]} for k in g6.SENTINEL_KINDS for mode in ['count', 'newest50', 'threaded_count']]}
        state = {'ingest_seconds': 1.0}
        return {'off': {'kinds.json': kinds(1.0), 'store.ingest.json': state}, 'on': {'kinds.json': kinds(slow), 'store.ingest.json': state}}

    def test_the_sentinel_decides_on_its_ratios(self):
        m = full_manifest(self.work, plan_cfg(profiles=['small']))
        sides = {s: {'steps': [{'id': 'ingest', 'peak_memory_footprint_bytes': 100}], 'problems': [], 'ok': True} for s in g6.SIDES}
        complete(m, 'A-small-r1', files=self.sentinel_files(10.0), sides=sides)
        d = g6.sentinel_decision(m)
        self.assertFalse(d['pass'])
        self.assertTrue(any('word' in x for x in d['losses']))
        complete(m, 'A-small-r1', 'a2', files=self.sentinel_files(1.1), sides=sides)
        self.assertTrue(g6.sentinel_decision(m)['pass'], g6.sentinel_decision(m)['losses'])

    def test_measure_refuses_without_a_passed_sentinel(self):
        m = full_manifest(self.work, plan_cfg(profiles=['small']))
        saved = g6.stage_start, g6.need_oracles, g6.run_groups, g6.stage_end
        try:
            g6.stage_start = lambda a, s: (m, lambda x: None)
            g6.need_oracles = lambda m, p: None
            g6.run_groups = lambda *a, **k: None
            g6.stage_end = lambda m, log: None
            with self.assertRaises(SystemExit) as e:
                g6.cmd_measure(Args())
            self.assertEqual(e.exception.code, 5)
            # a saved PASS with no sentinel attempt behind it is not trusted
            g6.write_atomic(self.work / 'checkpoints' / 'sentinel.json', {'pass': True, 'losses': [], 'rows': []})
            with self.assertRaises(SystemExit) as e:
                g6.cmd_measure(Args())
            self.assertEqual(e.exception.code, 5)
            a = Args()
            a.after_sentinel_loss = True
            g6.cmd_measure(a)
            self.assertTrue((self.work / 'checkpoints' / 'override.json').exists())
            self.assertIn('after a sentinel loss', ' '.join(g6.Report(m).diagnostic_reasons()))
        finally:
            g6.stage_start, g6.need_oracles, g6.run_groups, g6.stage_end = saved

    def test_a_saved_sentinel_pass_over_changed_evidence_is_not_trusted(self):
        m = full_manifest(self.work, plan_cfg(profiles=['small']))
        sides = {s: {'steps': [{'id': 'ingest', 'peak_memory_footprint_bytes': 100}], 'problems': [], 'ok': True} for s in g6.SIDES}
        complete(m, 'A-small-r1', files=self.sentinel_files(1.1), sides=sides)
        g6.write_atomic(self.work / 'checkpoints' / 'sentinel.json', g6.sentinel_decision(m))
        self.assertTrue(json.loads((self.work / 'checkpoints' / 'sentinel.json').read_text())['pass'])
        (self.work / 'results' / 'A-small-r1' / 'a1' / 'on' / 'kinds.json').write_text('{}')  # the evidence changes
        r = g6.Report(m)
        r.build()
        decision = next(x for x in r.rows if x['row'] == 'A sentinel decision')
        self.assertTrue(decision['note'].startswith('LOSSES'), decision)
        self.assertFalse([x for x in r.rows if x['row'].startswith('A sentinel small') and x.get('median_ratio') is not None])
        saved = g6.stage_start, g6.need_oracles, g6.run_groups
        try:
            g6.stage_start = lambda a, s: (m, lambda x: None)
            g6.need_oracles = lambda m, p: None
            g6.run_groups = lambda *a, **k: self.fail('measure ran on a stale sentinel')
            with self.assertRaises(SystemExit) as e:
                g6.cmd_measure(Args())
            self.assertEqual(e.exception.code, 5)
        finally:
            g6.stage_start, g6.need_oracles, g6.run_groups = saved

    def test_a_reduced_protocol_is_diagnostic(self):
        self.assertTrue(g6.protocol_of(plan_cfg())['acceptance'])
        p = g6.protocol_of(plan_cfg(load_rounds=1, scale_spans=20000, max_load=1000.0, profiles=['small']))
        self.assertFalse(p['acceptance'])
        self.assertEqual(len(p['deviations']), 4)
        m = full_manifest(self.work, plan_cfg(load_rounds=1))
        r = g6.Report(m)
        r.build()
        text, overall = r.render()
        self.assertEqual(overall, 'NOT PASS')
        self.assertTrue(all(x['verdict'].endswith('(diagnostic)') for x in r.rules))

    def test_extend_adds_rounds_to_an_open_row_only_and_is_append_only(self):
        m = full_manifest(self.work)
        mp = self.work / 'manifest.json'
        mp.write_text(json.dumps(m))
        (self.work / 'manifest.json.sha256').write_text(g6.sha256_file(mp) + '  manifest.json\n')
        saved = g6.load_manifest, g6.Report.build
        try:
            g6.load_manifest = lambda p, check=True: m
            args = type('A', (), {'manifest': str(mp), 'stem': 'C2-real-wildchat-', 'rounds': 2})()
            with self.assertRaises(SystemExit) as e:
                g6.cmd_extend(args)
            self.assertEqual(e.exception.code, 2)
            g6.Report.build = lambda self: self.rules.append({'rule': 'G6-WORD', 'verdict': 'OPEN', 'stems': ['C2-real-wildchat-']})
            g6.cmd_extend(args)
        finally:
            g6.load_manifest, g6.Report.build = saved
        ext = g6.load_extensions(m)
        self.assertEqual([p['pair_id'] for p in ext[0]['pairs']], ['C2-real-wildchat-r6', 'C2-real-wildchat-r7'])
        self.assertEqual([p['order'] for p in ext[0]['pairs']], [['on', 'off'], ['off', 'on']])
        self.assertIn('/C2-real-wildchat-r6/', json.dumps(ext[0]['pairs'][0]['trials']))
        self.assertEqual(len(g6.Report(m).pairs('C2-real-wildchat-')), 7)
        f = self.work / 'extensions' / '001.json'
        f.chmod(0o644)
        f.write_text(f.read_text().replace('"rounds": 2', '"rounds": 3'))
        with self.assertRaises(SystemExit) as e:
            g6.load_extensions(m)
        self.assertEqual(e.exception.code, 3)


# ---------- coverage and the report (findings 2, 6) ----------

class ReportRows(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix='g6-rep-'))
        self.work = make_work(self.tmp)

    def tearDown(self):
        shutil.rmtree(self.tmp)

    def test_a_row_takes_its_own_rounds_only(self):
        m = full_manifest(self.work)
        r = g6.Report(m)
        for stem, n in [('D-real-swe-smith-', 5), ('D-real-swe-smith-full-history-', 5), ('B-real-lmcache-', 3), ('B-real-lmcache-new-', 3),
                        ('H1-canonical-', 3), ('E1-small-', 3), ('E2-upserts-', 3), ('I1-bigtrace-plain-', 3), ('I1-bigtrace-repeated-history-', 3)]:
            got = [p['pair_id'] for p in r.pairs(stem)]
            self.assertEqual(len(got), n, (stem, got))

    def test_a_failed_pair_of_a_data_set_makes_its_rules_invalid(self):
        m = full_manifest(self.work, plan_cfg(profiles=['small', 'real-wildchat']))
        for i in (1, 2, 3):
            complete(m, f'B-small-r{i}')
        complete(m, 'C2-small-r1', ok=False, source={'pair': 'B-small-r3', 'attempt': 'a1'})
        r = g6.Report(m)
        r.build()
        peak = [x for x in r.rules if x['scope'] == 'B small peak footprint'][0]
        self.assertEqual(peak['verdict'], 'INVALID')
        other = [x for x in r.rules if x['scope'] == 'B real-wildchat peak footprint'][0]
        self.assertEqual(other['verdict'], 'NOT RUN')
        self.assertTrue(any(x['row'] == 'C real-wildchat scan reads with pieces' and 'NOT RUN' in x.get('note', '') for x in r.rows))

    def test_every_required_kind_is_a_row_or_blocked(self):
        pk = {k: 8 for k in g6.REQUIRED_KINDS if k not in g6.SESSION_KINDS and k != 'contains_words'}
        m = full_manifest(self.work, plan_cfg(profiles=['real-wildchat']), per_kind=pk)
        r = g6.Report(m)
        r.build()
        blocked = [x['scope'] for x in r.rules if x['rule'] == 'G6-COVERAGE' and x['verdict'] == 'BLOCKED' and 'kind' in x['scope']]
        self.assertIn('C real-wildchat kind contains_words', blocked)
        self.assertIn('C real-wildchat kind word_session', blocked)  # no synthetic sessions ran yet
        # a round of E2 with word sessions only: the phrase and contains session families stay BLOCKED
        words_only = {'results': [{'key': 'session/0/word_session/word/count', 'kind': 'word_session', 'ok': True}]}
        complete(m, 'E2-upserts-r1', files={s: {'upserts.json': words_only} for s in g6.SIDES})
        r = g6.Report(m)
        r.build()
        blocked = sorted(x['scope'] for x in r.rules if x['rule'] == 'G6-COVERAGE' and x['verdict'] == 'BLOCKED' and 'kind' in x['scope'])
        self.assertEqual(blocked, sorted(['C real-wildchat kind contains_words'] + [f'C real-wildchat kind {k}' for k in g6.SESSION_KINDS if k != 'word_session']))
        every = {'results': [{'key': f'session/0/{k}/x/count', 'kind': k, 'ok': True} for k in g6.SESSION_KINDS]}
        complete(m, 'E2-upserts-r1', 'a2', files={s: {'upserts.json': every} for s in g6.SIDES})
        r = g6.Report(m)
        r.build()
        blocked = [x['scope'] for x in r.rules if x['rule'] == 'G6-COVERAGE' and x['verdict'] == 'BLOCKED' and 'kind' in x['scope']]
        self.assertEqual(blocked, ['C real-wildchat kind contains_words'])

    def test_a_failed_data_set_makes_its_absolute_rules_invalid_too(self):
        m = full_manifest(self.work)
        for n in (1, 2, 3):
            complete(m, f'G1-small-r{n}', files={s: {'import-small.json': {'hours': {'after_the_second_import': {'whole_share': 0.01}},
                                                                            'timing': {'import_the_same_file_again': 1}}} for s in g6.SIDES})
        complete(m, 'B-small-r1', ok=False)
        r = g6.Report(m)
        r.build()
        self.assertIn('small', r.invalid_profiles)
        for rid in ['G6-3D-WHOLE', 'G6-3D-TIME']:
            x = next(x for x in r.rules if x['rule'] == rid)
            self.assertEqual((x['verdict'], x['rounds']), ('INVALID', []), rid)

    def test_an_input_that_changes_during_a_stage_makes_the_run_invalid(self):
        m = full_manifest(self.work)  # its inputs point to /data/x, which does not exist
        with self.assertRaises(SystemExit) as e:
            g6.stage_end(m, lambda s: None)
        self.assertEqual(e.exception.code, 3)
        self.assertTrue((self.work / 'checkpoints' / 'invalid-run.json').exists())
        r = g6.Report(m)
        r.build()
        self.assertTrue(r.rules and all(x['verdict'] == 'INVALID' for x in r.rules if x.get('profile')))

    def test_f3_and_f4_say_if_their_premise_held(self):
        m = full_manifest(self.work)
        state = lambda back, stopped: {'store.ingest.json': {'writer_counts': {'pieces': {g6.CAME_BACK[0]: 0, g6.CAME_BACK[1]: back}},
                                                             'budget': {'w': {'counts': {g6.TABLES_STOPPED: stopped}}}}}
        trace = lambda n, stopped, alone: {'spans': n, 'write': {'disk_bytes': 30, 'text_bytes_written': 100, 'budget': {'w': {
            'limit': 1 << 23, 'counts': {g6.TABLES_STOPPED: stopped, g6.STOPPED_ALONE: alone}, 'tables': {'largest': 9, 'largest_at_a_stop': 9}}}}}
        big = lambda *t: {'bigtrace.json': {'traces': list(t)}}
        complete(m, 'F3-small-r1', files={'off': state(0, 0), 'on': state(7, 0)})
        complete(m, 'F4-bigtrace-r1', files={'off': big(trace(300, 0, 0), trace(1000, 0, 0)), 'on': big(trace(300, 1, 0), trace(1000, 1, 0))})
        r = g6.Report(m)
        r.build()
        note = {x['row']: x['note'] for x in r.rows if x['row'].endswith(': premise')}
        self.assertTrue(note['F3 small cache: premise'].startswith('MET'), note)
        # a table stopped, but no trace alone outgrew W: many traces filled it (the review of 7907e31c, item 1)
        self.assertTrue(note['F4 trace over the cache: premise'].startswith('NOT MET'), note)
        self.assertEqual(r.premises_not_met, ['F4 trace over the cache'])
        cov = next(x for x in r.rules if x['rule'] == 'G6-COVERAGE' and x['scope'] == 'every planned pair and row')
        self.assertIn('premise not met', cov['note'])
        # a table stopped in F3: each trace did not fit, so it is not the small cache alone; F4 with the one trace
        # alone over W in every size
        complete(m, 'F3-small-r1', 'a2', files={'off': state(0, 0), 'on': state(7, 2)})
        complete(m, 'F4-bigtrace-r1', 'a2', files={'off': big(trace(300, 0, 0), trace(1000, 0, 0)), 'on': big(trace(300, 1, 1), trace(1000, 1, 1))})
        r = g6.Report(m)
        r.build()
        self.assertEqual(r.premises_not_met, ['F3 small cache'])
        rows = {x['row']: x for x in r.rows}
        self.assertEqual(rows['G6-LOST-SHARING trace over the cache (W 8,388,608 bytes), 1000 spans: store bytes per byte of text written']['on'], 0.3)
        self.assertIn('not measured', rows['G6-LOST-SHARING trace over the cache (W 8,388,608 bytes): share of trace hours that end whole']['note'])
        # every size and every round: one size without the trace alone over W, or a second round without it
        for att, rounds in [('a3', [big(trace(300, 1, 1), trace(1000, 1, 0))]), ('a4', [big(trace(300, 1, 1), trace(1000, 1, 1)), big(trace(300, 1, 0), trace(1000, 1, 0))])]:
            for i, on in enumerate(rounds):
                complete(m, f'F4-bigtrace-r{i + 1}', att, files={'off': big(trace(300, 0, 0)), 'on': on})
            r = g6.Report(m)
            r.build()
            self.assertIn('F4 trace over the cache', r.premises_not_met, att)

    def test_a_missing_count_is_never_a_zero(self):
        # a renamed or missing count makes the premise NOT MET with its name; before, it read as 0 and half of the
        # premise of F3 passed silently (the review of 7907e31c, "for later")
        m = full_manifest(self.work)
        full = {g6.CAME_BACK[0]: 0, g6.CAME_BACK[1]: 7}
        for i, (pieces, counts) in enumerate([(full, {}), ({g6.CAME_BACK[1]: 7}, {'tables stopped: no room for what they learn': 0})]):
            complete(m, 'F3-small-r1', f'a{i + 1}', files={'off': {}, 'on': {'store.ingest.json': {'writer_counts': {'pieces': pieces}, 'budget': {'w': {'counts': counts}}}}})
            r = g6.Report(m)
            r.build()
            note = next(x['note'] for x in r.rows if x['row'] == 'F3 small cache: premise')
            self.assertTrue(note.startswith('NOT MET'), note)
            self.assertIn('COUNT MISSING', note)
            self.assertIn('F3 small cache', r.premises_not_met)

    def test_f4_says_which_count_is_missing(self):
        m = full_manifest(self.work)
        for i, on in enumerate([{'traces': []}, {'traces': [{'spans': 300, 'write': {'budget': {'w': {'counts': {g6.TABLES_STOPPED: 1}}}}}]}, None]):
            complete(m, 'F4-bigtrace-r1', f'a{i + 1}', files={'off': {'bigtrace.json': {'traces': []}}, 'on': {'bigtrace.json': on} if on is not None else {}})
            r = g6.Report(m)
            r.build()
            note = next(x['note'] for x in r.rows if x['row'] == 'F4 trace over the cache: premise')
            self.assertTrue(note.startswith('NOT MET: ') and 'COUNT MISSING' in note, note)
            self.assertIn('F4 trace over the cache', r.premises_not_met)

    def test_the_counts_of_the_premises_are_the_engines(self):
        # the names the premises read are the names the engine writes (a renamed count would make every premise NOT MET)
        src = (g6.REPO / 'crates/core/src/store.rs').read_text()
        for name in g6.CAME_BACK:
            self.assertIn(f'"{name}"', src)
        budget = (g6.REPO / 'crates/core/src/plan/budget.rs').read_text()
        for name in [g6.TABLES_STOPPED, g6.STOPPED_ALONE]:
            self.assertIn(f'"{name}"', budget)
        self.assertIn('"magpie-budget-ledger/1"', src)
        self.assertEqual(g6.LEDGER_SCHEMA, 'magpie-budget-ledger/1')

    def test_g6_budget_reads_every_ledger_and_the_recorder_of_verify(self):
        m = full_manifest(self.work, plan_cfg(profiles=['small']))
        acc = lambda **kw: {'limit': 100, 'reserved': 0, 'high': 50, 'granted': 1, 'refusals': {'table': 0}, 'late': 0, 'forced': 0, **kw}
        led = lambda **kw: {'schema': g6.LEDGER_SCHEMA, 'w': acc(), 'words': acc(), 'reload': acc(), 'r': {'limit': 100, 'reserved': 0, 'high': 9, 'refusals': 0},
                            's': {'limit': 100, 'reserved': 0, 'high': 0, 'refusals': 0, 'most_scans_at_once': 0}, **kw}
        ro = {'schema': g6.LEDGER_SCHEMA, 'w': None, 'words': None, 'reload': None, 'r': {'limit': 100, 'reserved': 0, 'high': 0, 'refusals': 0},
              's': {'limit': 100, 'reserved': 0, 'high': 0, 'refusals': 0, 'most_scans_at_once': 0}}
        files = lambda l: {s: {'store.ingest.json': {'budget': l}, 'digest.json': {'budget': ro}, 'upserts.json': {'budget': {'writer': l, 'checker': ro}}} for s in g6.SIDES}
        verdict = lambda: (lambda r: (r.build(), next(x for x in r.rules if x['rule'] == 'G6-BUDGET'))[1])(g6.Report(m))
        complete(m, 'B-small-r1', files=files(led()))
        self.assertEqual(verdict()['verdict'], 'NOT RUN')                 # no verify yet: the recorder is evidence too
        vj = {'profiles': {}, 'tests': [{'exe': f'{t}-0123456789abcdef', 'sha256': 'x', 'code': 'OK'} for t in g6.GATE6_TEST_FILES],
              'recorder': {'small': {'ok': True, 'problems': []}}}
        (self.work / 'oracles' / 'verify.json').write_text(json.dumps(vj))
        v = verdict()
        self.assertEqual(v['verdict'], 'PASS', v['note'])
        self.assertIn('8 ledgers checked', v['note'])                      # two sides, four ledgers each (the read-only ones too)
        for i, bad in enumerate([led(w=acc(late=8)), led(reload=acc(forced=1)), led(words=acc(high=101)), led(r={'limit': 100, 'reserved': 0, 'high': 101, 'refusals': 0})]):
            complete(m, 'B-small-r1', f'a{i + 2}', files=files(bad))
            self.assertEqual(verdict()['verdict'], 'FAIL', bad)
        complete(m, 'B-small-r1', 'a9', files=files(led()))
        self.assertEqual(verdict()['verdict'], 'PASS')
        complete(m, 'B-small-r2', files={s: {'store.ingest.json': {}} for s in g6.SIDES})   # a side of this build with no ledger
        self.assertEqual(verdict()['verdict'], 'NOT RUN')
        complete(m, 'B-small-r2', 'a2', files=files(led()))
        vj['recorder']['small'] = {'ok': False, 'problems': ["load-on: the writer's pieces passed their reservation by 64 bytes"]}
        (self.work / 'oracles' / 'verify.json').write_text(json.dumps(vj))
        self.assertEqual(verdict()['verdict'], 'FAIL')
        vj['recorder']['small'] = {'ok': True, 'problems': []}
        vj['tests'] = vj['tests'][1:]                                      # a gate 6 test file that verify did not run
        (self.work / 'oracles' / 'verify.json').write_text(json.dumps(vj))
        self.assertEqual(verdict()['verdict'], 'NOT RUN')
        vj['tests'] = [{'exe': f'{t}-0123456789abcdef', 'sha256': 'x', 'code': 'OK'} for t in g6.GATE6_TEST_FILES]
        (self.work / 'oracles' / 'verify.json').write_text(json.dumps(vj))
        self.assertEqual(verdict()['verdict'], 'PASS')
        vj['recorder'] = {}                                                # verify ran, but not the recorder of a planned profile
        (self.work / 'oracles' / 'verify.json').write_text(json.dumps(vj))
        self.assertEqual(verdict()['verdict'], 'NOT RUN')
        self.assertFalse([b for b in m['blocked'] if 'G6-BUDGET' in b['row']])

    def test_g6_budget_fails_a_writer_ledger_with_no_w(self):
        # Re-check of the review: the only ledger check that can fail is on W, its words and reload. A key that is not
        # in the ledger, or a writer's result whose every ledger has W null, checked nothing on W and passed. Only an
        # explicit null, in a read-only store's ledger, is "no W"; a writer's result (writer_bytes or writer_counts)
        # needs a ledger with W.
        m = full_manifest(self.work, plan_cfg(profiles=['small']))
        acc = lambda **kw: {'limit': 100, 'reserved': 0, 'high': 50, 'granted': 1, 'refusals': {'table': 0}, 'late': 0, 'forced': 0, **kw}
        led = lambda **kw: {'schema': g6.LEDGER_SCHEMA, 'w': acc(), 'words': acc(), 'reload': acc(), 'r': {'limit': 100, 'reserved': 0, 'high': 9, 'refusals': 0},
                            's': {'limit': 100, 'reserved': 0, 'high': 0, 'refusals': 0, 'most_scans_at_once': 0}, **kw}
        ro = {'schema': g6.LEDGER_SCHEMA, 'w': None, 'words': None, 'reload': None, 'r': {'limit': 100, 'reserved': 0, 'high': 0, 'refusals': 0},
              's': {'limit': 100, 'reserved': 0, 'high': 0, 'refusals': 0, 'most_scans_at_once': 0}}
        vj = {'profiles': {}, 'tests': [{'exe': f'{t}-0123456789abcdef', 'sha256': 'x', 'code': 'OK'} for t in g6.GATE6_TEST_FILES],
              'recorder': {'small': {'ok': True, 'problems': []}}}
        (self.work / 'oracles' / 'verify.json').write_text(json.dumps(vj))
        verdict = lambda: (lambda r: (r.build(), next(x for x in r.rules if x['rule'] == 'G6-BUDGET'))[1])(g6.Report(m))
        files = lambda load: {s: {'store.ingest.json': load, 'digest.json': {'budget': ro}} for s in g6.SIDES}
        complete(m, 'B-small-r1', files=files({'writer_bytes': 1 << 27, 'budget': led()}))
        self.assertEqual(verdict()['verdict'], 'PASS')
        for i, k in enumerate(['w', 'words', 'reload']):
            bad = led()
            del bad[k]
            self.assertIn(f'{k}: not in the ledger', g6.ledger_problems(bad))
            complete(m, 'B-small-r1', f'a{i + 2}', files=files({'writer_bytes': 1 << 27, 'budget': bad}))
            self.assertEqual(verdict()['verdict'], 'FAIL', k)
        self.assertEqual(g6.ledger_problems(ro), [])                       # a read-only store: W null on purpose
        for i, load in enumerate([{'writer_bytes': 1 << 27, 'budget': ro}, {'writer_counts': {}, 'budget': {'writer': ro, 'checker': ro}}]):
            complete(m, 'B-small-r1', f'a{i + 5}', files=files(load))
            v = verdict()
            self.assertEqual(v['verdict'], 'FAIL', load)
            self.assertIn('a writer with no ledger that has W', v['note'])
        complete(m, 'B-small-r1', 'a7', files=files({'writer_counts': {}, 'budget': {'writer': led(), 'checker': ro}}))
        self.assertEqual(verdict()['verdict'], 'PASS')

    def test_the_required_kinds_are_the_kinds_of_the_case_generator(self):
        src = (g6.REPO / 'bench/magpie/src/gate6.rs').read_text()
        made = re.findall(r'^\s*\("([a-z0-9_]+)", "', src[src.index('pub const INHERITED'):src.index('pub const SESSION_KINDS')], re.M)
        self.assertEqual(made, g6.REQUIRED_KINDS)
        sess = re.search(r'pub const SESSION_KINDS: \[&str; \d+\] = \[([^\]]*)\]', src).group(1)
        self.assertEqual(re.findall(r'"([a-z0-9_]+)"', sess), g6.SESSION_KINDS)


# ---------- the allocator recorder of verify (G6-BUDGET, G6-D-NEW-1) ----------

FAKE_TEST = '''#!/bin/sh
# a fake test executable of the build: records its arguments, does what the ignored test leaves behind
echo "$0 $*" >> "$FAKE_LOG"
case "$(basename "$0")" in
  gate6_writer-*) IFS=: read -r data side store out <<EOF2
$GATE6_REAL
EOF2
     mkdir "$store"; over=0; [ "$side" = on ] && [ -n "$FAKE_OVER" ] && over=$FAKE_OVER
     pieces=false; [ "$side" = on ] && pieces=true
     printf '{"pieces": %s, "spans": 3, "phase_writer_over_reserved_bytes": %s, "w": {"limit": 100, "high": 9, "late": 0, "forced": 0}}' "$pieces" "$over" > "$out"
     echo "word sample" > "${out%.json}.sample" ;;
  gate6_scan-*) test -d "${GATE6_STORES#*=}" && echo '{"stores": []}' > "$GATE6_SCAN_OUT" ;;
  gate6_load-*) test -f "$MAGPIE_G6_DATA/spans.ndjson" ;;
esac
'''


class Recorder(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix='g6-rec-'))
        self.work = make_work(self.tmp)
        (self.tmp / 'data' / 'small').mkdir(parents=True)
        (self.tmp / 'data' / 'small' / 'spans.ndjson').write_text('{}\n')
        self.bins = self.tmp / 'bins'
        self.bins.mkdir()
        self.tests = []
        for name in ['gate6_writer', 'gate6_scan', 'gate6_load', 'smoke']:
            f = self.bins / f'{name}-0123456789abcdef'
            f.write_text(FAKE_TEST)
            f.chmod(0o755)
            self.tests.append(str(f))
        self.log = self.tmp / 'calls.log'
        self.m = {'work': str(self.work), 'run_id': 'run1', 'config': {'recorder_profiles': ['small'], 'data_root': str(self.tmp / 'data'), 'step_cap_seconds': 60, 'slot': None}}

    def tearDown(self):
        shutil.rmtree(self.tmp)

    def run_it(self, **env):
        old = dict(os.environ)
        os.environ.update({'FAKE_LOG': str(self.log), **env})
        g6.ENV_ALLOW.extend(['FAKE_LOG', 'FAKE_OVER'])
        try:
            return g6.recorder(self.m, self.tests, {})
        finally:
            del g6.ENV_ALLOW[-2:]
            os.environ.clear()
            os.environ.update(old)

    def test_each_data_set_runs_the_three_recorder_tests_and_keeps_its_files_private(self):
        out = self.run_it()
        self.assertTrue(out['small']['ok'], out)
        self.assertEqual(sorted(out['small']['steps']), ['load-off', 'load-on', 'scan', 'second-import'])
        calls = self.log.read_text().splitlines()
        self.assertEqual([c.split()[0].rsplit('/', 1)[1].split('-')[0] for c in calls], ['gate6_writer', 'gate6_writer', 'gate6_scan', 'gate6_load'])
        for c, test in zip(calls, ['real_load', 'real_load', 'the_real_stores', 'real_data_reopen_and_second_import']):
            self.assertIn(f'--ignored --exact {test} --test-threads=1', c)
        d = self.work / 'private' / 'recorder' / 'small'
        self.assertTrue((d / 'load-on.sample').is_file())                      # the words of the data stay in private/
        self.assertFalse((d / 'store-on').exists() or (d / 'store-off').exists())   # the stores go
        self.assertNotIn('sample', json.dumps(out))
        self.assertEqual(out['small']['load_on']['phase_writer_over_reserved_bytes'], 0)

    def test_an_allocation_over_its_reservation_fails_verify(self):
        out = self.run_it(FAKE_OVER='64')
        self.assertFalse(out['small']['ok'])
        self.assertIn("load-on: the writer's pieces passed their reservation by 64 bytes", out['small']['problems'])

    def test_a_missing_test_executable_is_named(self):
        self.tests = [t for t in self.tests if 'gate6_scan' not in t]
        out = self.run_it()
        self.assertFalse(out['small']['ok'])
        self.assertIn('gate6_scan', out['small']['problems'][0])

    def test_the_check_of_one_load(self):
        good = {'pieces': True, 'spans': 3, 'phase_writer_over_reserved_bytes': -5, 'w': {'limit': 10, 'high': 10, 'late': 0, 'forced': 0}}
        self.assertEqual(g6.recorder_check(good, True), [])
        self.assertEqual(len(g6.recorder_check({**good, 'w': {'limit': 10, 'high': 11, 'late': 0, 'forced': 0}}, True)), 1)
        self.assertEqual(len(g6.recorder_check({**good, 'w': {'limit': 10, 'high': 1, 'late': 2, 'forced': 0}}, True)), 1)
        self.assertEqual(g6.recorder_check(None, True), ['no result file'])
        self.assertEqual(len(g6.recorder_check(good, False)), 1)           # a load with pieces is not the load without
        self.assertEqual(g6.test_exe(['/x/gate6_writer-0123456789abcdef', '/x/gate6_writer_more-0123456789abcdef'], 'gate6_writer'), '/x/gate6_writer-0123456789abcdef')


# ---------- the plan ----------

class Plan(unittest.TestCase):
    def setUp(self):
        self.groups = g6.Planner(plan_cfg(), '/work', 'run1').plan()
        self.pairs = [p for g in self.groups for p in g['pairs']]

    def test_every_stage_of_the_matrix_is_planned(self):
        self.assertEqual(sorted({p['stage'] for p in self.pairs}), list('ABCDEFGHIJK'))
        for prof in g6.PROFILES:
            for stage in 'BCDJ':
                self.assertTrue(any(p['stage'] == stage and p['profile'] == prof for p in self.pairs), (stage, prof))

    def test_rounds_alternate_and_both_sides_run(self):
        for p in self.pairs:
            self.assertEqual(p['sides'], g6.DEFAULT_SIDES if p['stage'] == 'K' else g6.SIDES, p['pair_id'])
            self.assertEqual(sorted(p['trials']), sorted(p['sides']), p['pair_id'])
            self.assertEqual(p['order'], p['sides'] if p['round'] % 2 == 1 else p['sides'][::-1], p['pair_id'])
        loads = [p for p in self.pairs if p['pair_id'].startswith('B-small-')]
        self.assertEqual([p['order'] for p in loads], [['off', 'on'], ['on', 'off'], ['off', 'on']])

    def test_the_runtime_option_is_the_only_switch(self):
        for p in self.pairs:
            for side in p['sides']:
                for st in p['trials'][side]['steps']:
                    argv, env = st['argv'], st['env']
                    self.assertNotIn('cargo', ' '.join(argv), 'no build in a trial')
                    on = side == 'on'
                    if 'MAGPIE_BENCH_PIECES' in env:
                        self.assertEqual(env['MAGPIE_BENCH_PIECES'], '1' if on else '0', (p['pair_id'], st['id']))
                    if 'PIECES' in env:
                        self.assertEqual(env['PIECES'], '1' if on else '0')
                    if argv[0].endswith(('magpie-scale', 'magpie-stress')):
                        self.assertEqual('--pieces' in argv, on, (p['pair_id'], st['id']))
                    if argv[0].endswith('magpie-bench'):
                        self.assertIn('MAGPIE_BENCH_PIECES', env)
                # the two sides run the same commands: only the side's folder differs, the option, and in row K the build
                strip = lambda s: [a.replace('/on/', '/X/').replace('/base-off/', '/X/').replace('/off/', '/X/').replace('/base-bin/', '/bin-dir/') for a in s['argv'] if a != '--pieces']
                first, second = p['sides']
                self.assertEqual([strip(s) for s in p['trials'][first]['steps']], [strip(s) for s in p['trials'][second]['steps']], p['pair_id'])

    def test_every_written_path_is_in_the_work_folder(self):
        for p in self.pairs:
            for side in p['sides']:
                self.assertTrue(p['trials'][side]['dir'].startswith('/work/trials/'))
                for st in p['trials'][side]['steps']:
                    for x in st['argv'][1:] + list(st['env'].values()):
                        if isinstance(x, str) and x.startswith('/') and not x.startswith(('/bin-dir', '/data', str(g6.REPO), '/bin/')):
                            self.assertTrue(x.startswith('/work/'), (p['pair_id'], st['id'], x))

    def test_every_measured_store_gets_its_logical_check(self):
        for p in self.pairs:
            for side in p['sides']:
                ids = [s['id'] for s in p['trials'][side]['steps']]
                if p['kind'] in ('load', 'sentinel', 'live', 'restart', 'small-w', 'default-load', 'default-live'):
                    self.assertIn('digest', ids, (p['pair_id'], side))
            if p['kind'] == 'reimport':
                self.assertEqual(p['trials']['on']['steps'][0]['env'].get('MAGPIE_BENCH_DIGEST'), '1')

    def test_readers_of_a_kept_store_name_their_source(self):
        for p in self.pairs:
            if p['stage'] in 'CDJ':
                self.assertEqual(p['source'], f"B-{p['profile']}-r3", p['pair_id'])
                self.assertIn(g6.SRC, json.dumps(p['trials']), p['pair_id'])
            if p['pair_id'] == 'B-small-r3':
                self.assertTrue(p['keep_stores'])

    def test_a_data_set_without_truth_has_no_q1_q8_and_its_row_is_blocked(self):
        fh = [p for p in self.pairs if p['profile'] == 'real-swe-smith-full-history']
        self.assertFalse([p for p in fh if p['stage'] == 'C' and p['row'].startswith('q1')])
        self.assertTrue([p for p in fh if p['row'] == 'kinds'] and [p for p in fh if p['row'] == 'reads'])
        self.assertFalse([p for p in fh if p['row'].startswith('default-q1')])   # row K: no Q1..Q8 without a truth
        self.assertEqual(len([p for p in fh if p['row'] == 'default-load']), 5)   # its loads are still compared
        for p in fh:
            for side in p['sides']:
                self.assertNotIn('check', [s['id'] for s in p['trials'][side]['steps']])
        m = full_manifest('/work')
        self.assertIn('C1 Q1-Q8 on real-swe-smith-full-history', [b['row'] for b in m['blocked']])

    def test_f3_and_f4_run_the_commands_of_e_and_i_with_the_hidden_w_on_both_sides(self):
        by = {p['pair_id']: p for p in self.pairs}
        w3, w4 = g6.PROTOCOL['f3_writer_bytes'], g6.PROTOCOL['f4_writer_bytes']
        for p in [by[f'F3-small-r{r}'] for r in (1, 2, 3)]:
            self.assertEqual((p['stage'], p['kind']), ('F', 'small-w'), p['pair_id'])
            for side in g6.SIDES:
                self.assertEqual(p['trials'][side]['expect'], {'pieces': side == 'on', 'writer_bytes': w3})
                steps = {s['id']: s for s in p['trials'][side]['steps']}
                self.assertEqual(steps['live']['env'].get('MAGPIE_BENCH_WRITER_BYTES'), str(w3), (p['pair_id'], side))
                self.assertEqual(steps['live']['env'].get('MAGPIE_BENCH_PIECES'), '1' if side == 'on' else '0')
                self.assertTrue({'rest', 'digest', 'hours'} <= set(steps), (p['pair_id'], side))
                # the same command as the row of the constant W: only the folder differs
                o = next(s for s in by['E1-small-r1']['trials'][side]['steps'] if s['id'] == 'live')
                self.assertEqual(steps['live']['argv'][:3], o['argv'][:3])
                self.assertEqual(steps['live']['argv'][4:], o['argv'][4:])
        # F4: I1's bigtrace with repeated history (one trace that grows), the hidden W as the flag of magpie-stress
        folders = lambda a: [x for i, x in enumerate(a) if i == 0 or a[i - 1] not in ('--work-dir', '--out')]
        for r in (1, 2, 3):
            p = by[f'F4-bigtrace-r{r}']
            self.assertEqual((p['stage'], p['kind'], p['profile']), ('F', 'stress', None), p['pair_id'])
            for side in g6.SIDES:
                self.assertEqual(p['trials'][side]['expect'], {'pieces': side == 'on', 'workload': 'repeated-history', 'writer_bytes': w4})
                (step,) = p['trials'][side]['steps']
                a = step['argv']
                i = a.index('--writer-bytes')
                self.assertEqual(a[i + 1], str(w4))
                o = by[f'I1-bigtrace-repeated-history-r{r}']['trials'][side]['steps'][0]
                self.assertEqual((step['id'], step['timed']), (o['id'], o['timed']))
                self.assertEqual(folders(a[:i] + a[i + 2:]), folders(o['argv']), (p['pair_id'], side))
        # nowhere else
        for p in self.pairs:
            for side in p['sides']:
                for s in p['trials'][side]['steps']:
                    if p['kind'] != 'small-w':
                        self.assertNotIn('MAGPIE_BENCH_WRITER_BYTES', s['env'], p['pair_id'])
                    if not p['pair_id'].startswith('F4-'):
                        self.assertNotIn('--writer-bytes', s['argv'], p['pair_id'])

    def test_only_the_s3_row_is_blocked(self):
        self.assertEqual([b['row'] for b in g6.BLOCKED], ['J S3 cold requests'])
        m = full_manifest('/work')
        self.assertEqual(sorted(b['row'] for b in m['blocked']), ['C1 Q1-Q8 on real-swe-smith-full-history', 'J S3 cold requests'])

    def test_another_w_for_f3_or_f4_is_diagnostic(self):
        self.assertEqual(g6.protocol_of(plan_cfg())['deviations'], [])
        self.assertIn(f"f3_writer_bytes 524288 != {g6.PROTOCOL['f3_writer_bytes']}", g6.protocol_of(plan_cfg(f3_writer_bytes=524288))['deviations'])
        self.assertIn(f"f4_writer_bytes 16384 != {g6.PROTOCOL['f4_writer_bytes']}", g6.protocol_of(plan_cfg(f4_writer_bytes=16384))['deviations'])

    def test_the_sentinel_uses_its_kinds_and_the_oracle(self):
        a = [p for p in self.pairs if p['stage'] == 'A']
        self.assertEqual([p['profile'] for p in a], g6.SENTINEL_PROFILES)
        k = a[0]['trials']['on']['steps'][-1]['argv']
        self.assertIn(','.join(g6.SENTINEL_KINDS), k)
        self.assertIn('--oracle', k)


# ---------- row K: the default path, the base build against this build (review of 6454718, section 3) ----------

class DefaultPath(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp(prefix='g6-k-'))
        self.work = make_work(self.tmp)
        self.groups = g6.Planner(plan_cfg(), '/work', 'run1').plan()
        self.pairs = [p for g in self.groups for p in g['pairs'] if p['stage'] == 'K']

    def tearDown(self):
        shutil.rmtree(self.tmp)

    def test_row_k_is_planned_for_every_data_set_in_five_paired_rounds(self):
        by = lambda stem: [p for p in self.pairs if p['stem'] == stem]
        for prof in g6.PROFILES:
            loads = by(f'K1-{prof}-')
            self.assertEqual([p['round'] for p in loads], [1, 2, 3, 4, 5], prof)
            self.assertEqual([p['keep_stores'] for p in loads], [False] * 4 + [True], prof)
            self.assertEqual([p['order'] for p in loads][:2], [['base-off', 'off'], ['off', 'base-off']], prof)
            q = by(f'K2-{prof}-')
            self.assertEqual(len(q), 0 if prof == 'real-swe-smith-full-history' else 5, prof)
            real = prof.startswith('real-')
            for p in q:
                self.assertEqual(p['source'], f'K1-{prof}-r5', p['pair_id'])
                self.assertIn(g6.SRC, json.dumps(p['trials']), p['pair_id'])
                for side in p['sides']:  # Q12..Q23 in EVERY round of small and heavy: the rule needs each round
                    self.assertEqual([s['id'] for s in p['trials'][side]['steps']], ['query'] if real else ['query', 'clone', 'extra', 'query_extra'], p['pair_id'])
                    self.assertEqual(p['trials'][side]['expect'], {'pieces': False, 'queries': 8 if real else 22}, p['pair_id'])
        self.assertEqual([p['round'] for p in by('K3-small-')], [1, 2, 3, 4, 5])
        self.assertEqual({p['pair_id'].split('-')[0] for p in self.pairs}, {'K1', 'K2', 'K3'})
        self.assertEqual([g['group'] for g in self.groups][-8:], [f'K-{p}' for p in g6.PROFILES] + ['K-live'])

    def test_row_k_runs_the_base_build_against_this_build_with_pieces_off(self):
        for p in self.pairs:
            for side in p['sides']:
                self.assertIs(p['trials'][side]['expect']['pieces'], False, p['pair_id'])
                for st in p['trials'][side]['steps']:
                    where = (p['pair_id'], side, st['id'])
                    self.assertNotIn('--pieces', st['argv'], where)
                    if st['argv'][0] in ('node', '/bin/sh'):
                        continue
                    # the store's export is read by this build on both sides (the base has no g6-* command)
                    self.assertEqual(st['argv'][0], '/bin-dir/magpie-bench' if side == 'off' or st['id'] == 'digest' else '/base-bin/magpie-bench', where)
                    self.assertEqual(st['env']['MAGPIE_BENCH_PIECES'], '0', where)
                    if st['id'] != 'digest':
                        self.assertIn(st['argv'][1], g6.DEFAULT_COMMANDS, where)
            timed = lambda side: [(s['id'], s['argv'][1]) for s in p['trials'][side]['steps'] if s['timed']]
            self.assertTrue(timed('off'), p['pair_id'])
            self.assertEqual(timed('base-off'), timed('off'), p['pair_id'])
            for side, binary in [('base-off', '/base-bin/magpie-bench'), ('off', '/bin-dir/magpie-bench')]:
                self.assertEqual({s['argv'][0] for s in p['trials'][side]['steps'] if s['timed']}, {binary}, p['pair_id'])
        m = full_manifest(self.work)
        self.assertEqual([x for p in self.pairs for x in g6.default_problems(m, p)], [])

    def k_run(self, name):
        """A run with two pairs of row K whose two builds are scripts: each writes its name into the folder of its side.
        K1 makes a store and keeps it; K2 reads the kept store of its own side (as the queries of row K do)."""
        root = self.tmp / name
        root.mkdir()
        w = make_work(root)
        bins = {}
        for b in ['bin', 'base-bin']:
            f = root / b / 'magpie-bench'
            f.parent.mkdir()
            f.write_text(f'#!/bin/sh\nmkdir -p "$2/stores/store"\necho {b} > "$2/ran"\n[ -z "$3" ] || test -d "$3"\n')
            f.chmod(0o755)
            bins[b] = {'path': str(f), 'sha256': g6.sha256_file(f), 'bytes': f.stat().st_size}

        def side(pid, s, cmd, *more):
            td = f'{w}/trials/{pid}/{g6.ATT}/{s}'
            return {'dir': td, 'expect': {'pieces': False}, 'steps': [{'id': cmd, 'timed': False, 'measure': False, 'env': {'MAGPIE_BENCH_PIECES': '0'},
                                                                      'argv': [bins['base-bin' if s == g6.BASE else 'bin']['path'], cmd, td, *more]}]}
        common = {'stage': 'K', 'profile': None, 'round': 1, 'order': list(g6.DEFAULT_SIDES), 'sides': list(g6.DEFAULT_SIDES), 'kind': None}
        pair = {**common, 'pair_id': 'K1-x-r1', 'stem': 'K1-x-', 'row': 'default-load', 'source': None, 'keep_stores': True,
                'trials': {s: side('K1-x-r1', s, 'ingest') for s in g6.DEFAULT_SIDES}}
        reader = {**common, 'pair_id': 'K2-x-r1', 'stem': 'K2-x-', 'row': 'default-q1-q8', 'source': 'K1-x-r1', 'keep_stores': False,
                  'trials': {s: side('K2-x-r1', s, 'query', f'{w}/trials/K1-x-r1/{g6.SRC}/{s}/stores/store') for s in g6.DEFAULT_SIDES}}
        m = {'run_id': 'run1', 'work': str(w), 'dry': True, 'groups': [{'group': 'K-x', 'pairs': [pair, reader]}], 'binaries': {'magpie-bench': bins['bin']}, 'cases': {},
             'base': {'checkout': str(root), 'frozen': {}, 'binaries': {'magpie-bench': bins['base-bin']}}, 'runner': {'frozen': {}},
             'config': {'step_cap_seconds': 30, 'slot': None, 'monitor_seconds': 1, 'max_load': 2.0, 'cpu_busy_pct': 30.0, 'spans': {}}}
        return m, pair, bins, w

    def test_a_pair_of_row_k_runs_each_side_with_its_own_build(self):
        m, pair, bins, w = self.k_run('good')
        g6.run_groups(m, ['K-x'], Args(), lambda s: None)
        for pid in ['K1-x-r1', 'K2-x-r1']:   # K2 found the kept store of its own side (base-off and off, never `on`)
            self.assertTrue(g6.load_pointer(m, pid)['ok'], pid)
            ran = {s: (w / 'trials' / pid / 'a1' / s / 'ran').read_text().strip() for s in g6.DEFAULT_SIDES}
            self.assertEqual(ran, {'base-off': 'base-bin', 'off': 'bin'}, pid)
        self.assertEqual(g6.load_pointer(m, 'K2-x-r1')['source'], {'pair': 'K1-x-r1', 'attempt': 'a1'})
        self.assertTrue(g6.current(m, pair) and g6.current(m, m['groups'][0]['pairs'][1]))

    def test_a_pair_of_row_k_with_the_wrong_binary_or_pieces_on_is_refused(self):
        step = lambda pair, side: pair['trials'][side]['steps'][0]
        cases = [
            ('this-build-on-the-base-side', lambda p, b: step(p, 'base-off')['argv'].__setitem__(0, b['bin']['path']), 'DEFAULT_PATH_WRONG_BINARY base-off/ingest'),
            ('the-base-build-on-this-side', lambda p, b: step(p, 'off')['argv'].__setitem__(0, b['base-bin']['path']), 'DEFAULT_PATH_WRONG_BINARY off/ingest'),
            ('pieces-on-this-side', lambda p, b: step(p, 'off')['env'].update(MAGPIE_BENCH_PIECES='1'), 'DEFAULT_PATH_PIECES_ON off/ingest'),
            ('pieces-on-the-base-side', lambda p, b: step(p, 'base-off')['env'].update(MAGPIE_BENCH_PIECES='1'), 'DEFAULT_PATH_PIECES_ON base-off/ingest'),
            ('pieces-by-the-script-variable', lambda p, b: step(p, 'off')['env'].update(PIECES='1'), 'DEFAULT_PATH_PIECES_ON off/ingest'),
            ('pieces-by-a-flag', lambda p, b: step(p, 'off')['argv'].append('--pieces'), 'DEFAULT_PATH_PIECES_ON off/ingest'),
            ('a-command-the-base-has-not', lambda p, b: step(p, 'off')['argv'].__setitem__(1, 'g6-kinds'), 'DEFAULT_PATH_COMMAND off/ingest'),
            ('three-sides', lambda p, b: p['trials'].update(on=p['trials']['off']), "DEFAULT_PATH_SIDES: ['base-off', 'off', 'on'], not ['base-off', 'off']"),
        ]
        for name, change, code in cases:
            m, pair, bins, w = self.k_run(name)
            change(pair, bins)
            self.assertIn(code, g6.default_problems(m, pair), name)
            a = Args()
            a.keep_going = True   # never passed: it is about what a time means
            with self.assertRaises(SystemExit) as e:
                g6.run_groups(m, ['K-x'], a, lambda s: None)
            self.assertEqual(e.exception.code, 1, name)
            rec = g6.load_pointer(m, 'K1-x-r1')
            self.assertFalse(rec['ok'], name)
            self.assertIn(code, [x for s in rec['sides'].values() for x in s['problems']], name)
            self.assertEqual([s['steps'] for s in rec['sides'].values()], [[]], name)   # refused before any step
            self.assertEqual(list((w / 'trials').rglob('ran')), [], name)                # neither build ran
        # a run whose base build is the build of --bin-dir, and a run with no base at all
        m, pair, bins, w = self.k_run('one-build')
        m['base']['binaries']['magpie-bench'] = dict(m['binaries']['magpie-bench'])
        self.assertTrue(g6.default_problems(m, pair)[0].startswith('DEFAULT_PATH_NO_BASE'))
        self.assertTrue(g6.default_problems({**m, 'base': None}, pair)[0].startswith('DEFAULT_PATH_NO_BASE'))
        self.assertTrue(all(x.startswith(g6.VALIDITY) for x in ['DEFAULT_PATH_WRONG_BINARY x', 'DEFAULT_PATH_PIECES_ON x', 'DEFAULT_PATH_COMMAND x', 'DEFAULT_PATH_NO_BASE: x']))

    def test_a_side_of_row_k_that_ran_with_pieces_or_gave_too_few_answers_is_refused(self):
        m = {'dry': True, 'work': str(self.tmp), 'config': {'spans': {'small': 5}}, 'cases': {}}
        td = self.tmp / 'side'
        (td / 'stores').mkdir(parents=True)
        state = lambda **kw: (td / 'stores' / 'store.ingest.json').write_text(json.dumps({'pieces': False, 'spans': 5, 'snap': {'complete': True}, **kw}))
        check = lambda kind, side, **expect: g6.expect_check(m, {'kind': kind, 'profile': 'small', 'trials': {side: {'expect': {'pieces': False, **expect}}}}, side, [], td)
        (td / 'digest.json').write_text(json.dumps({'status': 'ok', 'pieces': False}))
        state()  # the base build does not write pieces_default_build; this build must
        self.assertEqual(check('default-load', 'base-off'), [])
        self.assertEqual(check('default-load', 'off'), ['TEST_FEATURE_BUILD'])
        state(pieces_default_build=True)
        self.assertEqual(check('default-load', 'base-off'), ['TEST_FEATURE_BUILD'])
        state(pieces_default_build=False)
        self.assertEqual(check('default-load', 'off'), [])
        self.assertEqual(check('default-live', 'off'), [])
        state(pieces_default_build=False, pieces=True)
        for kind in ['default-load', 'default-live']:
            for side in g6.DEFAULT_SIDES:
                self.assertEqual(check(kind, side), ['PIECES_OPTION_MISMATCH'], (kind, side))
        state(pieces_default_build=False, spans=4)
        self.assertEqual(check('default-load', 'off'), ['SPAN_COUNT'])
        state(pieces_default_build=False)
        (td / 'digest.json').write_text(json.dumps({'status': 'fail', 'pieces': False}))
        self.assertEqual(check('default-load', 'base-off'), ['WRONG_ANSWER_digest.json'])
        # the queries: the side's option, every answer, and the count the pair names (Q12..Q23 too on small)
        q = lambda n, **kw: (td / 'q.json').write_text(json.dumps({'pieces': False, 'queries': {f'Q{i}': {'ok': True} for i in range(n)}, **kw}))
        q(8)
        self.assertEqual(check('default-q8', 'off', queries=8), [])
        self.assertEqual(check('default-q8', 'off', queries=22), ['WRONG_ANSWER_Q'])
        q(22, extra={'pieces': False})
        self.assertEqual(check('default-q8', 'base-off', queries=22), [])
        q(22, extra={'pieces': True})
        self.assertEqual(check('default-q8', 'base-off', queries=22), ['PIECES_OPTION_MISMATCH_extra'])
        q(22, pieces=True)
        self.assertEqual(check('default-q8', 'off', queries=22), ['PIECES_OPTION_MISMATCH'])
        (td / 'q.json').unlink()
        self.assertEqual(check('default-q8', 'off', queries=8), ['NO_QUERY_RESULT'])

    def test_a_changed_base_build_or_script_of_the_base_checkout_stops_the_window(self):
        co = self.tmp / 'base-src'
        (co / 'bench').mkdir(parents=True)
        script, b = co / 'bench' / 'fair-disk.mjs', self.tmp / 'magpie-bench'
        script.write_text('one\n')
        b.write_text('the base build\n')
        m = {'binaries': {}, 'cases': {}, 'runner': {'frozen': {}}, 'base': {'checkout': str(co), 'frozen': {'bench/fair-disk.mjs': g6.sha256_file(script)},
                                                                              'binaries': {'magpie-bench': {'path': str(b), 'sha256': g6.sha256_file(b)}}}}
        g6.check_binaries(m)
        g6.check_frozen(m)
        self.assertEqual(g6.harness_problems(m), [])
        b.write_text('another build\n')
        with self.assertRaises(SystemExit) as e:
            g6.check_binaries(m)
        self.assertEqual(e.exception.code, 3)
        self.assertEqual(g6.harness_problems(m), ['HARNESS_CHANGED binary base magpie-bench'])
        b.write_text('the base build\n')
        for change in [lambda: script.write_text('two\n'), script.unlink]:  # changed; the checkout is gone
            change()
            with self.assertRaises(SystemExit) as e:
                g6.check_frozen(m)
            self.assertEqual(e.exception.code, 3)
            self.assertEqual(g6.harness_problems(m), ['HARNESS_CHANGED bench/fair-disk.mjs of the base checkout'])

    def test_prepare_refuses_a_base_that_is_not_the_build_of_its_own_checkout(self):
        def checkout(name):
            d = self.tmp / name
            (d / 'bench' / 'magpie').mkdir(parents=True)
            (d / 'bench' / 'magpie' / 'main.rs').write_text('// the bench\n')
            (d / 'bench' / 'fair-disk.mjs').write_text(f'// the disk script of {name}\n')
            for args in (['init', '-q'], ['add', '-A'], ['-c', 'user.name=t', '-c', 'user.email=t@example.invalid', '-c', 'commit.gpgsign=false', 'commit', '-q', '--no-verify', '-m', 'x']):
                subprocess.run(['git', '-C', str(d), *args], check=True, capture_output=True)
            return d

        def build(name, src, more=b''):   # a bench binary holds the path of the checkout it was built from
            d = self.tmp / name
            d.mkdir()
            for b in g6.BINARIES:
                (d / b).write_bytes(f'{b} of {name}\0'.encode() + str(src.resolve() / 'bench' / 'magpie').encode() + b'node\0' + more)
            return d
        repo, base = checkout('repo'), checkout('base')
        own, base_bin = build('bin', repo), build('base-bin', base)
        bins = g6.read_binaries(own)
        rec = g6.base_of(base_bin, base, bins, repo=repo)
        self.assertEqual(rec['commit'], subprocess.run(['git', '-C', str(base), 'rev-parse', 'HEAD'], capture_output=True, text=True).stdout.strip())
        self.assertEqual((rec['dirty'], rec['checkout']), (False, str(base.resolve())))
        self.assertEqual(rec['frozen'], {'bench/fair-disk.mjs': g6.sha256_file(base / 'bench' / 'fair-disk.mjs')})
        self.assertEqual({b: r['sha256'] for b, r in rec['binaries'].items()}, {b: g6.sha256_file(base_bin / b) for b in g6.BINARIES})

        def refused(why, *a, **k):   # each refusal by its own check: its words are in the message
            err = io.StringIO()
            with self.assertRaises(SystemExit) as e, contextlib.redirect_stderr(err):
                g6.base_of(*a, **k)
            self.assertEqual(e.exception.code, 2, why)
            self.assertIn(why, err.getvalue())
        both = build('both', repo, str(base.resolve() / 'bench' / 'magpie').encode())   # one build that names both checkouts
        refused('are the binaries of --bin-dir', both, base, g6.read_binaries(both), repo=repo)
        refused(f'was not built from {base.resolve()}', build('base-from-repo', repo), base, bins, repo=repo)
        refused('was not built from this checkout', base_bin, base, g6.read_binaries(build('bin-from-base', base)), repo=repo)
        refused('was not built from this checkout', base_bin, base, g6.read_binaries(build('bin-from-nowhere', self.tmp)), repo=repo)
        refused('was not built from this checkout', base_bin, base, g6.read_binaries(both), repo=repo)   # it names the base checkout too
        refused('is this checkout', base_bin, repo, bins, repo=repo)
        refused('not a checkout of this repo', base_bin, self.tmp / 'nowhere', bins, repo=repo)
        refused('not a checkout of this repo', base_bin, self.tmp, bins, repo=repo)
        refused('was built with a test feature', build('base-marked', base, g6.TEST_FEATURE_MARK + b'pieces-default'), base, bins, repo=repo)
        (base_bin / 'magpie-scale').unlink()
        refused('missing (the base build of row K)', base_bin, base, bins, repo=repo)
        # a base checkout with a change that is not committed: recorded, and the run is diagnostic
        (base / 'bench' / 'magpie' / 'main.rs').write_text('// changed\n')
        self.assertTrue(g6.base_of(build('base-bin-2', base), base, bins, repo=repo)['dirty'])
        self.assertEqual(g6.protocol_of(plan_cfg(base_dirty=True))['deviations'], ['the base checkout has changes that are not committed'])
        # the two options of prepare go together
        r = run_cli('prepare', '--bin-dir', own, '--data-root', self.tmp, '--work', self.tmp / 'w', '--manifest', self.tmp / 'w' / 'm.json',
                    '--base-bin-dir', base_bin)
        self.assertEqual(r.returncode, 2, r.stderr)
        self.assertIn('go together', r.stderr)
        self.assertFalse((self.tmp / 'w').exists())

    def test_the_queries_of_row_k_are_the_records_of_the_bench(self):
        src = (g6.REPO / 'bench/magpie/src/main.rs').read_text()
        made = sorted(set(re.findall(r'q\.insert\("(Q\d+[a-z]?)"', src)), key=lambda q: (int(re.sub(r'\D', '', q)), q))
        self.assertEqual(made, g6.Q8 + g6.Q_EXTRA)   # Q16 and Q21 have two records each: a sum over 'Q16' would find none
        self.assertEqual((len(g6.Q8), len(g6.Q_EXTRA)), (8, 14))

    def k_loads(self, m, prof, base_s, own_s, rounds=range(1, 6), att='a1'):
        for i in rounds:
            sides = {s: {'steps': [{'id': 'ingest', 'peak_memory_footprint_bytes': 1000 if s == g6.BASE else 1010}], 'problems': [], 'ok': True} for s in g6.DEFAULT_SIDES}
            complete(m, f'K1-{prof}-r{i}', att, files={g6.BASE: {'store.ingest.json': {'ingest_seconds': base_s}}, 'off': {'store.ingest.json': {'ingest_seconds': own_s}}}, sides=sides)

    def report(self, m):
        r = g6.Report(m)
        r.build()
        return r, (lambda scope: next(x for x in r.rules if x['scope'] == scope)), (lambda name: next(x for x in r.rows if x['row'] == name))

    def test_the_rule_of_row_k_is_this_build_over_the_base_in_every_round(self):
        m = full_manifest(self.work, plan_cfg(profiles=['small', 'real-wildchat']))
        self.k_loads(m, 'small', 10.0, 10.4)
        r, rule, row = self.report(m)
        x = rule('K small load seconds')
        self.assertEqual((x['rule'], x['line'], x['verdict'], x['profile']), ('G6-DEFAULT', 1.05, 'PASS', 'small'))
        self.assertEqual([round(v, 3) for v in x['rounds']], [1.04] * 5)   # this build / the base build
        self.assertEqual((x['off_median'], x['on_median']), (10.0, 10.4))
        self.assertEqual((rule('K small load peak footprint')['verdict'], rule('K small load peak footprint')['median_ratio']), ('PASS', 1.01))
        self.assertEqual(rule('K real-wildchat load seconds')['verdict'], 'NOT RUN')
        self.assertEqual(rule('K live (small) seconds')['verdict'], 'NOT RUN')
        # the queries: the sum of the per-query medians of the warm runs decides; the best runs are shown beside it
        q = lambda ms, qs: {'queries': {x: {'ok': True, 'warm_ms': [ms * 3, ms, ms + 1.0]} for x in qs}}
        for i in range(1, 6):
            complete(m, f'K2-small-r{i}', source={'pair': 'K1-small-r5', 'attempt': 'a1'},
                     files={g6.BASE: {'q.json': q(10.0, g6.Q8 + g6.Q_EXTRA)}, 'off': {'q.json': q(12.0, g6.Q8 + g6.Q_EXTRA)}})
            complete(m, f'K2-real-wildchat-r{i}', source={'pair': 'K1-real-wildchat-r5', 'attempt': 'a1'},
                     files={g6.BASE: {'q.json': q(10.0, g6.Q8)}, 'off': {'q.json': q(10.2, g6.Q8)}})
        self.k_loads(m, 'real-wildchat', 10.0, 10.0)
        r, rule, row = self.report(m)
        for name, n in [('Q1-Q8', 8), ('Q12-Q23', 14)]:
            x = rule(f'K small {name} sum of the warm medians')
            self.assertEqual((x['rule'], x['verdict'], x['off_median'], x['on_median']), ('G6-DEFAULT', 'FAIL', 11.0 * n, 13.0 * n), name)
            self.assertEqual(round(row(f'K small {name} sum of the best warm runs')['median_ratio'], 3), 1.2, name)
        self.assertEqual(round(row('K small Q16b')['median_ratio'], 3), round(13 / 11, 3))
        self.assertEqual(rule('K real-wildchat Q1-Q8 sum of the warm medians')['verdict'], 'PASS')   # 11.2 / 11.0
        self.assertFalse([x for x in r.rules if x['scope'].startswith('K real-wildchat Q12')])
        # one round over the line: OPEN (more rounds, `extend`), never a pass; every round over it: FAIL
        self.k_loads(m, 'small', 10.0, 10.6, rounds=[2], att='a2')
        r, rule, row = self.report(m)
        self.assertEqual(rule('K small load seconds')['verdict'], 'OPEN')
        self.assertIn('K1-small-', [s for x in r.rules if x['verdict'] == 'OPEN' for s in x['stems']])
        self.k_loads(m, 'small', 10.0, 10.6, att='a3')
        self.assertEqual(self.report(m)[1]('K small load seconds')['verdict'], 'FAIL')
        self.assertEqual(self.report(m)[1]('K small Q1-Q8 sum of the warm medians')['verdict'], 'NOT RUN')   # its source changed: stale

    def test_a_sum_of_row_k_needs_every_query_on_both_sides(self):
        """A side whose file lacks one query (another name, or no warm run) has no sum for that round: a sum of fewer
        queries is smaller, and its ratio would pass the line for nothing. The first dry run of row K had this shape
        (the runner asked for Q16, the bench wrote Q16a and Q16b)."""
        m = full_manifest(self.work, plan_cfg(profiles=['small']))
        self.k_loads(m, 'small', 10.0, 10.0)
        q = lambda qs: {'queries': {x: {'ok': True, 'warm_ms': [10.0, 10.0, 10.0]} for x in qs}}
        own = q(g6.Q8 + g6.Q_EXTRA)
        own['queries']['Q23x'] = own['queries'].pop('Q23')   # 22 records, one under another name
        own['queries']['Q8']['warm_ms'] = []                  # a record with no warm run
        for i in range(1, 6):
            complete(m, f'K2-small-r{i}', source={'pair': 'K1-small-r5', 'attempt': 'a1'},
                     files={g6.BASE: {'q.json': q(g6.Q8 + g6.Q_EXTRA)}, 'off': {'q.json': own}})
        r, rule, row = self.report(m)
        for name in ['Q1-Q8', 'Q12-Q23']:
            x = rule(f'K small {name} sum of the warm medians')
            self.assertEqual((x['verdict'], x['rounds']), ('NOT RUN', [None] * 5), name)   # not 70 / 80 = 0.875, a PASS
            self.assertEqual(row(f'K small {name} sum of the best warm runs')['rounds'], [None] * 5, name)
        self.assertEqual(row('K small Q12')['rounds'], [1.0] * 5)   # a query with both records keeps its own row
        self.assertEqual(row('K small Q8')['rounds'], [None] * 5)

    def test_a_failed_pair_of_row_k_and_of_the_other_rows_do_not_void_each_other(self):
        m = full_manifest(self.work, plan_cfg(profiles=['small']))
        self.k_loads(m, 'small', 10.0, 10.4)
        complete(m, 'B-small-r1', ok=False)
        r, rule, row = self.report(m)
        self.assertEqual(rule('B small peak footprint')['verdict'], 'INVALID')
        self.assertEqual(rule('K small load seconds')['verdict'], 'PASS')
        (self.tmp / 'second').mkdir()
        m = full_manifest(make_work(self.tmp / 'second'), plan_cfg(profiles=['small']))
        self.k_loads(m, 'small', 10.0, 10.4)
        complete(m, 'K3-small-r1', ok=False)
        r, rule, row = self.report(m)
        for scope in ['K small load seconds', 'K small load peak footprint', 'K live (small) seconds', 'K small Q1-Q8 sum of the warm medians']:
            self.assertEqual((rule(scope)['verdict'], rule(scope)['rounds']), ('INVALID', []), scope)
        self.assertEqual(rule('B small peak footprint')['verdict'], 'NOT RUN')
        self.assertEqual(next(x for x in r.rules if x['rule'] == 'G6-CORRECT')['verdict'], 'FAIL')

    def test_a_sentinel_loss_is_not_a_loss_of_row_k_but_a_reduced_protocol_is(self):
        m = full_manifest(self.work)
        self.k_loads(m, 'small', 10.0, 10.4)
        g6.write_atomic(self.work / 'checkpoints' / 'override.json', {'after_sentinel_loss': True})
        r, rule, row = self.report(m)
        text, overall = r.render()
        self.assertEqual(overall, 'NOT PASS')
        self.assertEqual(rule('K small load seconds')['verdict'], 'PASS')
        self.assertTrue(all(x['verdict'].endswith('(diagnostic)') for x in r.rules if not x.get('default')))
        self.assertIn('Row K has pieces off on both sides', text)
        self.assertIn(g6.PROTOCOL['base_commit'], text)
        (self.tmp / 'second').mkdir()
        m = full_manifest(make_work(self.tmp / 'second'), plan_cfg(default_rounds=2))
        self.k_loads(m, 'small', 10.0, 10.4, rounds=[1, 2])
        r, rule, row = self.report(m)
        r.render()
        self.assertEqual(rule('K small load seconds')['verdict'], 'PASS (diagnostic)')

    def test_fewer_rounds_or_another_base_commit_is_diagnostic(self):
        self.assertTrue(g6.protocol_of(plan_cfg())['acceptance'])
        self.assertEqual(g6.protocol_of(plan_cfg(default_rounds=2))['deviations'], ['default_rounds 2 < 5'])
        self.assertEqual(g6.protocol_of(plan_cfg(base_commit='0' * 40))['deviations'], [f"base commit {'0' * 40} is not {g6.PROTOCOL['base_commit']}"])
        self.assertTrue(g6.PROTOCOL['base_commit'].startswith('60ff0c8') and len(g6.PROTOCOL['base_commit']) == 40)

    def test_without_a_base_build_row_k_is_a_blocked_row(self):
        m = full_manifest(self.work, plan_cfg(base_bin_dir=None, base_commit=None, base_dirty=None))
        self.assertIsNone(m['base'])
        self.assertFalse([p for g in m['groups'] for p in g['pairs'] if p['stage'] == 'K'])
        self.assertEqual([b['stage'] for b in m['blocked']].count('K'), 1)
        self.assertTrue(m['protocol']['acceptance'])   # a blocked row (never a pass), not a deviation
        r, rule, row = self.report(m)
        self.assertEqual([(x['verdict'], x['scope']) for x in r.rules if x['rule'] == 'G6-DEFAULT'], [('BLOCKED', 'K the default path against the base')])
        with_base = full_manifest(self.work)
        self.assertNotIn('K', [b['stage'] for b in with_base['blocked']])
        self.assertGreater(with_base['need_bytes'], m['need_bytes'])   # row K keeps its own loads

    def test_row_k_alone_needs_no_sentinel(self):
        m = full_manifest(self.work)
        saved, ran = (g6.stage_start, g6.need_oracles, g6.run_groups, g6.stage_end), []
        try:
            g6.stage_start = lambda a, s: (m, lambda x: None)
            g6.need_oracles = lambda m, p: None
            g6.run_groups = lambda m, names, *a, **k: ran.append(names)
            g6.stage_end = lambda m, log: None
            a = Args()
            a.only = 'K'
            g6.cmd_measure(a)
            self.assertEqual(ran, [[f'K-{p}' for p in g6.PROFILES] + ['K-live', 'K-X']])
            self.assertFalse((self.work / 'checkpoints' / 'override.json').exists())
            for only in ['K,EFG', 'K-small,X', 'X', None]:   # any other row with it: the sentinel decides
                a.only = only
                with self.assertRaises(SystemExit) as e:
                    g6.cmd_measure(a)
                self.assertEqual(e.exception.code, 5, only)
            self.assertEqual(len(ran), 1)
        finally:
            g6.stage_start, g6.need_oracles, g6.run_groups, g6.stage_end = saved

    def test_more_rounds_of_row_k_keep_its_sides_and_run_with_row_k(self):
        m = full_manifest(self.work)
        mp = self.work / 'manifest.json'
        mp.write_text(json.dumps(m))
        saved = g6.load_manifest, g6.Report.build, g6.run_pair, g6.check_binaries, g6.check_frozen, g6.check_inputs
        seen = []
        try:
            g6.load_manifest = lambda p, check=True: m
            g6.Report.build = lambda self: self.rules.append({'rule': 'G6-DEFAULT', 'verdict': 'OPEN', 'stems': ['K2-small-']})
            g6.cmd_extend(type('A', (), {'manifest': str(mp), 'stem': 'K2-small-', 'rounds': 2})())
            g6.Report.build = lambda self: self.rules.append({'rule': 'G6-WORD', 'verdict': 'OPEN', 'stems': ['C2-small-']})
            g6.cmd_extend(type('A', (), {'manifest': str(mp), 'stem': 'C2-small-', 'rounds': 1})())
            ext = g6.load_extensions(m)[0]['pairs']
            self.assertEqual([p['pair_id'] for p in ext], ['K2-small-r6', 'K2-small-r7'])
            self.assertEqual([p['order'] for p in ext], [['off', 'base-off'], ['base-off', 'off']])
            self.assertEqual([(p['sides'], p['source'], sorted(p['trials'])) for p in ext], [(g6.DEFAULT_SIDES, 'K1-small-r5', ['base-off', 'off'])] * 2)
            self.assertIn('/K2-small-r6/', json.dumps(ext[0]['trials']))
            self.assertEqual([x for p in ext for x in g6.default_problems(m, p)], [])
            g6.run_pair = lambda m, pair, *a, **k: seen.append(pair['pair_id']) or {'ok': True}
            g6.check_binaries = g6.check_frozen = lambda m: None
            g6.check_inputs = lambda *a, **k: None
            g6.run_groups(m, ['K-X'], Args(), lambda s: None, FakeProbe())
            self.assertEqual(seen, ['K2-small-r6', 'K2-small-r7'])
            g6.run_groups(m, ['X'], Args(), lambda s: None, FakeProbe())
            self.assertEqual(seen, ['K2-small-r6', 'K2-small-r7', 'C2-small-r6'])
        finally:
            g6.load_manifest, g6.Report.build, g6.run_pair, g6.check_binaries, g6.check_frozen, g6.check_inputs = saved

    def test_verify_loads_the_base_build_too_and_checks_its_export(self):
        m = full_manifest(self.work, plan_cfg(profiles=['small']))
        pl = g6.Planner(m['config'], self.work, 'run1')
        steps = g6.verify_steps(pl, m, 'small', g6.BASE, self.work / 'v')
        self.assertEqual([s['id'] for s in steps], ['ingest', 'rest', 'truth', 'digest'])
        self.assertEqual([s['argv'][0] for s in steps if s['id'] != 'rest'], ['/base-bin/magpie-bench'] * 2 + ['/bin-dir/magpie-bench'])
        self.assertEqual(steps[-1]['argv'][1], 'g6-digest')
        self.assertEqual(steps[-1]['argv'][-2:], ['--oracle', str(self.work / 'oracles' / 'reads-small.json')])
        self.assertEqual({s['env'].get('MAGPIE_BENCH_PIECES') for s in steps if s['id'] != 'rest'}, {'0'})
        self.assertEqual([s['id'] for s in g6.verify_steps(pl, m, 'small', 'on', self.work / 'v')], ['ingest', 'rest', 'truth', 'kinds', 'reads', 'walk'])
        # the whole command: three sides with a base build; a failed check of the base side fails the data set
        for what in ['kinds', 'reads', 'walk']:
            (self.work / 'oracles' / f'{what}-small.json').write_text('{}')
        saved, ran, fail = (g6.load_manifest, g6.check_binaries, g6.check_inputs, g6.run_step), [], [False]

        def step(st, td, *a, **k):
            ran.append((Path(td).name, st['id']))
            return {'id': st['id'], 'code': 'EXIT_1' if fail[0] and ran[-1] == ('base-off', 'digest') else 'OK'}
        try:
            g6.load_manifest = lambda p, check=True: m
            g6.check_binaries = lambda m: None
            g6.check_inputs = lambda *a, **k: None
            g6.run_step = step
            args = type('A', (), {'manifest': 'x', 'test_build_json': None})()
            fail[0] = True
            with self.assertRaises(SystemExit) as e:
                g6.cmd_verify(args)
            self.assertEqual(e.exception.code, 1)
            self.assertFalse(json.loads((self.work / 'oracles' / 'verify.json').read_text())['profiles']['small']['ok'])
            fail[0] = False
            del ran[:]
            g6.cmd_verify(args)
            self.assertEqual([s for s, i in ran if i == 'ingest'], ['off', 'on', 'base-off'])
            self.assertTrue(json.loads((self.work / 'oracles' / 'verify.json').read_text())['profiles']['small']['ok'])
        finally:
            g6.load_manifest, g6.check_binaries, g6.check_inputs, g6.run_step = saved


class Verdicts(unittest.TestCase):
    def test_paired_rounds(self):
        self.assertEqual(g6.verdict([1.0, 1.1, 1.2], 1.2), 'PASS')
        self.assertEqual(g6.verdict([1.3, 1.4, 1.21], 1.2), 'FAIL')
        self.assertEqual(g6.verdict([1.1, 1.3, 1.1], 1.2), 'OPEN')
        self.assertEqual(g6.verdict([1.1, None, 1.1], 1.2), 'NOT RUN')
        self.assertEqual(g6.verdict([], 1.2), 'NOT RUN')
        self.assertEqual(g6.verdict([0.9, 0.99], 1.0, below=True), 'PASS')
        self.assertEqual(g6.verdict([1.0, 0.99], 1.0, below=True), 'OPEN')


if __name__ == '__main__':
    unittest.main(verbosity=2)
