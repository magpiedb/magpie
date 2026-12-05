"""Tests of bench/gate6/run.py: path safety, the refusal of a busy machine, step supervision, the plan, the verdicts.
Run: python3 -I bench/gate6/test_run.py   (no build, no data, no network; each test makes its own temp folder)."""
import importlib.util
import json
import os
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
# G6_PLANTED_RUN_PY: a copy of run.py with a planted bug (bench/gate6/planted.py): the tests must fail on it.
spec = importlib.util.spec_from_file_location('gate6run', os.environ.get('G6_PLANTED_RUN_PY') or HERE / 'run.py')
g6 = importlib.util.module_from_spec(spec)
spec.loader.exec_module(g6)


class FakeProbe(g6.Probe):
    """A machine with chosen answers (the same calls the real pre-flight makes)."""

    def __init__(self, power="Now drawing from 'AC Power'", rows=(), load=(0.5, 0.5, 0.5), free=10**12):
        self._p, self._rows, self._load, self._free = power, list(rows), load, free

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


def row(pid, comm, args='', cpu=0.0):
    return {'pid': pid, 'pgid': pid, 'cpu': cpu, 'comm': comm, 'args': args or comm}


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
        (self.outside / g6.TOKEN).write_text('run1\n')  # even with a token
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
        (td / 'store').mkdir(parents=True)
        for name in ['store.ingest.json', 'kinds.json', 'hours.out', 'ingest.out', 'ingest.err', 'q.json']:
            (td / name).write_text('{}')
        (td / 'link.json').symlink_to(self.outside / 'keep.txt')
        kept = g6.keep_results(td, self.work / 'results' / 'p' / 'off')
        self.assertEqual(kept, ['hours.out', 'kinds.json', 'q.json', 'store.ingest.json'])
        self.assertFalse((self.work / 'results' / 'p' / 'off' / 'store').exists())

    def test_prepare_refuses_a_work_folder_in_the_checkout_or_not_empty(self):
        for work in [g6.REPO / 'bench', self.outside]:
            r = subprocess.run([sys.executable, '-I', str(HERE / 'run.py'), 'prepare', '--bin-dir', str(self.tmp), '--data-root', str(self.tmp),
                                '--work', str(work), '--manifest', str(work / 'm.json')], capture_output=True, text=True)
            self.assertEqual(r.returncode, 2, r.stderr)
            self.assertRegex(r.stderr, 'inside the checkout|not empty')
        self.assertTrue((self.outside / 'keep.txt').exists())


class Preflight(unittest.TestCase):
    def test_quiet_machine_passes(self):
        ok, rec = g6.preflight('/', 10, 2.0, FakeProbe(rows=[row(10, '/usr/sbin/syslogd')]))
        self.assertTrue(ok, rec['problems'])

    def test_refuses_a_build_a_test_or_another_benchmark(self):
        for r in [row(11, '/Users/x/.rustup/toolchains/stable/bin/cargo'), row(12, '/x/rustc'),
                  row(13, '/x/target/release/deps/magpiedb-0123456789abcdef', '/x/target/release/deps/magpiedb-0123456789abcdef --test-threads=2'),
                  row(14, '/x/release/magpie-bench'), row(15, '/usr/local/bin/node', 'node bench/fair-test.mjs'),
                  row(16, '/Applications/Docker.app/Contents/MacOS/com.docker.backend')]:
            ok, rec = g6.preflight('/', 10, 2.0, FakeProbe(rows=[r]))
            self.assertFalse(ok, r)
            self.assertEqual([p['code'] for p in rec['problems']], ['BUSY'], r)

    def test_refuses_battery_disk_and_load(self):
        ok, rec = g6.preflight('/', 10, 2.0, FakeProbe(power="Now drawing from 'Battery Power'"))
        self.assertEqual([p['code'] for p in rec['problems']], ['NOT_AC_POWER'])
        ok, rec = g6.preflight('/', 10**13, 2.0, FakeProbe())
        self.assertEqual([p['code'] for p in rec['problems']], ['DISK'])
        ok, rec = g6.preflight('/', 10, 2.0, FakeProbe(load=(9.0, 3.0, 1.0)))
        self.assertEqual([p['code'] for p in rec['problems']], ['LOAD'])
        ok, rec = g6.preflight('/', 10, 2.0, FakeProbe(load=(9.0, 3.0, 1.0)), check_load=False)
        self.assertTrue(ok)

    def test_this_process_and_its_parents_are_not_busy(self):
        rows = [row(os.getpid(), '/x/cargo')]
        ok, rec = g6.preflight('/', 10, 2.0, FakeProbe(rows=rows))
        self.assertTrue(ok, rec['problems'])

    def test_a_real_process_named_cargo_is_seen(self):
        # A real process of the machine: sleep started through a link named `cargo` (a copy of a system binary is
        # stopped by macOS code signing), started here and stopped by its own pid.
        tmp = Path(tempfile.mkdtemp(prefix='g6-busy-'))
        try:
            fake = tmp / 'cargo'
            fake.symlink_to('/bin/sleep')
            p = subprocess.Popen([str(fake), '30'])
            try:
                time.sleep(0.3)
                ok, rec = g6.preflight(str(tmp), 10, 1000.0, g6.Probe())
                self.assertFalse(ok)
                self.assertIn(p.pid, [b['pid'] for b in rec['busy']])
            finally:
                p.kill()
                p.wait()
        finally:
            shutil.rmtree(tmp)

    def test_measure_refuses_to_start_on_a_busy_machine(self):
        # stage_start with a manifest that is not dry: the pre-flight refusal stops it (exit 4) before any trial.
        tmp = Path(tempfile.mkdtemp(prefix='g6-stage-'))
        try:
            m = {'config': {'max_load': 2.0}, 'need_bytes': 10, 'work': str(tmp), 'dry': False}
            saved = g6.preflight, g6.load_manifest, g6.check_binaries
            g6.load_manifest = lambda p, check=True: m
            g6.check_binaries = lambda m: None
            g6.preflight = lambda work, need, ml, probe=None, check_load=True: saved[0](work, need, ml, FakeProbe(rows=[row(99, '/x/cargo')]), check_load)
            (tmp / 'logs').mkdir()
            with self.assertRaises(SystemExit) as e:
                g6.stage_start(type('A', (), {'manifest': 'x'})(), ['measure'])
            self.assertEqual(e.exception.code, 4)
            self.assertEqual(len(list((tmp / 'logs').glob('preflight-*.json'))), 1)
        finally:
            g6.preflight, g6.load_manifest, g6.check_binaries = saved
            shutil.rmtree(tmp)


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
            r = g6.run_step({'id': 's', 'argv': ['/bin/sh', '-c', 'echo "${PIECES:-unset} ${MAGPIE_BENCH_RUNS:-unset} $MAGPIE_BENCH_PIECES"'],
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
        self.assertLess(r['real_seconds'], 0.9)  # the wrapper's own wait (1 s) is not in the time

    def test_parse_time(self):
        t = g6.parse_time('        1.25 real         0.50 user         0.10 sys\n  123456  maximum resident set size\n  98765  peak memory footprint\n')
        self.assertEqual(t, {'real_seconds': 1.25, 'max_rss_bytes': 123456, 'peak_memory_footprint_bytes': 98765})


def plan_cfg(**kw):
    c = {'bin_dir': '/bin-dir', 'data_root': '/data', 'variant': 'zstd9-b1048576', 'profiles': list(g6.PROFILES), 'load_rounds': 3, 'query_rounds': 5,
         'query_repeats': 7, 'seed': 1, 'spans': {p: 1000 for p in g6.PROFILES},
         'truth': {p: p != 'real-swe-smith-full-history' for p in g6.PROFILES}, 'scale_spans': 10_000_000, 'scale_min_free_gb': 25, 'scale_conc_secs': 20, 'stress_secs': 120,
         'bigtrace_args': [], 'upserts_args': ['--traces', '2000'], 'per_kind': 8, 'max_load': 2.0, 'step_cap_seconds': 14400, 'dry': False, 'slot': None}
    c.update(kw)
    return c


class Plan(unittest.TestCase):
    def setUp(self):
        self.groups = g6.Planner(plan_cfg(), '/work', 'run1').plan()
        self.pairs = [p for g in self.groups for p in g['pairs']]

    def test_every_stage_of_the_matrix_is_planned(self):
        self.assertEqual(sorted({p['stage'] for p in self.pairs}), list('ABCDEFGHIJ'))
        for prof in g6.PROFILES:
            for stage in 'BCDJ':
                self.assertTrue(any(p['stage'] == stage and p['profile'] == prof for p in self.pairs), (stage, prof))

    def test_rounds_alternate_and_both_sides_run(self):
        for p in self.pairs:
            self.assertEqual(sorted(p['order']), ['off', 'on'])
            self.assertEqual(p['order'], ['off', 'on'] if p['round'] % 2 == 1 else ['on', 'off'], p['pair_id'])
        loads = [p for p in self.pairs if p['pair_id'].startswith('B-small-')]
        self.assertEqual([p['order'] for p in loads], [['off', 'on'], ['on', 'off'], ['off', 'on']])

    def test_the_runtime_option_is_the_only_switch(self):
        for p in self.pairs:
            for side in g6.SIDES:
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
                # the off and on steps are the same commands but for the side's folder and option
                strip = lambda s: [a.replace('/on/', '/X/').replace('/off/', '/X/') for a in s['argv'] if a != '--pieces']
                self.assertEqual([strip(s) for s in p['trials']['off']['steps']], [strip(s) for s in p['trials']['on']['steps']], p['pair_id'])

    def test_every_written_path_is_in_the_work_folder(self):
        for p in self.pairs:
            for side in g6.SIDES:
                self.assertTrue(p['trials'][side]['dir'].startswith('/work/trials/'))
                for st in p['trials'][side]['steps']:
                    for x in st['argv'][1:] + list(st['env'].values()):
                        if isinstance(x, str) and x.startswith('/') and not x.startswith(('/bin-dir', '/data', str(g6.REPO), '/bin/')):
                            self.assertTrue(x.startswith('/work/'), (p['pair_id'], st['id'], x))

    def test_a_data_set_without_truth_has_no_q1_q8_and_no_truth_check(self):
        fh = [p for p in self.pairs if p['profile'] == 'real-swe-smith-full-history']
        self.assertFalse([p for p in fh if p['stage'] == 'C' and p['row'].startswith('q1')])
        self.assertTrue([p for p in fh if p['row'] == 'kinds'] and [p for p in fh if p['row'] == 'reads'])
        for p in fh:
            for side in g6.SIDES:
                self.assertNotIn('check', [s['id'] for s in p['trials'][side]['steps']])
        self.assertTrue(any(s['id'] == 'check' for p in self.pairs if p['pair_id'] == 'B-small-r1' for s in p['trials']['on']['steps']))

    def test_the_sentinel_uses_its_kinds_and_the_oracle(self):
        a = [p for p in self.pairs if p['stage'] == 'A']
        self.assertEqual([p['profile'] for p in a], g6.SENTINEL_PROFILES)
        k = a[0]['trials']['on']['steps'][-1]['argv']
        self.assertIn(g6.SENTINEL_KINDS, k)
        self.assertIn('--oracle', k)


class ReportRows(unittest.TestCase):
    def test_a_row_takes_its_own_rounds_only(self):
        m = {'groups': g6.Planner(plan_cfg(), '/work', 'run1').plan(), 'work': '/work'}
        r = g6.Report.__new__(g6.Report)
        r.m = m
        for stem, n in [('D-real-swe-smith-', 5), ('D-real-swe-smith-full-history-', 5), ('B-real-lmcache-', 3), ('B-real-lmcache-new-', 3),
                        ('H1-canonical-', 3), ('E1-small-', 3), ('E2-upserts-', 3), ('I1-bigtrace-plain-', 3), ('I1-bigtrace-repeated-history-', 3)]:
            got = [p['pair_id'] for p in r.pairs(stem)]
            self.assertEqual(len(got), n, (stem, got))
            self.assertTrue(all(g[len(stem):].startswith('r') for g in got), (stem, got))


class Verdicts(unittest.TestCase):
    def test_paired_rounds(self):
        self.assertEqual(g6.verdict([1.0, 1.1, 1.2], 1.2), 'PASS')
        self.assertEqual(g6.verdict([1.3, 1.4, 1.21], 1.2), 'FAIL')
        self.assertEqual(g6.verdict([1.1, 1.3, 1.1], 1.2), 'OPEN')
        self.assertEqual(g6.verdict([1.1, None, 1.1], 1.2), 'NOT RUN')
        self.assertEqual(g6.verdict([], 1.2), 'NOT RUN')
        self.assertEqual(g6.verdict([0.9, 0.99], 1.0, below=True), 'PASS')
        self.assertEqual(g6.verdict([1.0, 0.99], 1.0, below=True), 'OPEN')


class Frozen(unittest.TestCase):
    def test_every_rule_is_in_the_acceptance_document(self):
        rules = json.loads((HERE / 'rules.json').read_text())['rules']
        doc = (g6.REPO / 'docs/gate6/acceptance.md').read_text()
        for r in rules:
            self.assertIn(r['id'], doc, r['id'])

    def test_a_built_manifest_has_every_key_of_the_schema(self):
        schema = json.loads((HERE / 'manifest.schema.json').read_text())
        cfg = plan_cfg()
        bins = {b: {'path': f'/bin-dir/{b}', 'sha256': '0' * 64, 'bytes': 1} for b in g6.BINARIES}
        inputs = {p: {'spans.ndjson': {'path': '/data/x', 'sha256': '0' * 64, 'bytes': 10, 'lines': 1, 'mtime': 0}} for p in cfg['profiles']}
        cases = {p: {'path': '/work/private/c.json', 'sha256': '0' * 64, 'per_kind': {}} for p in cfg['profiles']}
        m = g6.build_manifest('run1', '/work', cfg, bins, inputs, cases)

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
        json.dumps(m)  # serialisable

    def test_a_changed_manifest_is_refused(self):
        tmp = Path(tempfile.mkdtemp(prefix='g6-man-'))
        try:
            mp = tmp / 'm.json'
            mp.write_text(json.dumps({'schema': g6.MANIFEST_SCHEMA}))
            (tmp / 'm.json.sha256').write_text(g6.sha256_file(mp) + '  m.json\n')
            mp.write_text(json.dumps({'schema': g6.MANIFEST_SCHEMA, 'x': 1}))
            with self.assertRaises(SystemExit) as e:
                g6.load_manifest(mp)
            self.assertEqual(e.exception.code, 3)
        finally:
            shutil.rmtree(tmp)


if __name__ == '__main__':
    unittest.main(verbosity=2)
