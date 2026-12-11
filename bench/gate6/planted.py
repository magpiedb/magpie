"""Planted bugs: each is one change of run.py (or, marked 'import', of bench/import/run.sh) that a test of test_run.py
must catch (root AGENTS.md: plant the bug and see the test fail).
Run: python3 -I bench/gate6/planted.py [<i>/<n>] [--only <text>]   (exit 1 when a planted bug passes the tests; exit 2
when the tests fail on a copy with NO planted bug: then "caught" would prove nothing). `<i>/<n>`: part i of n parts, for
a run in n slots. `--only <text>`: the planted bugs with this text in their name. A heavy job (about 12 s for each
planted bug): run it in a slot."""
import os
import re
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
SRC = {'run': (HERE / 'run.py').read_text(), 'import': (HERE.parent / 'import' / 'run.sh').read_text()}
ENV = {'run': 'G6_PLANTED_RUN_PY', 'import': 'G6_PLANTED_IMPORT_SH'}
PLANTS = {
    # path safety
    'rm_owned does not check the token': ("    if not tok.is_file() or tok.read_text().strip() != run_id:", "    if False:"),
    'rm_owned follows a path out of the work folder': ("    if not inside(path, work) or os.path.realpath(path) == os.path.realpath(work):", "    if False:"),
    # the machine (finding 3)
    'a busy process is not seen': ("        if not why:\n            continue\n        up, seen", "        if True:\n            continue\n        up, seen"),
    'a process with much CPU is not busy': ("    if r['cpu'] >= cpu_limit:", "    if False:"),
    'a data tool of bench/ is not busy': (r"    r'\b(node|python3?|bun|deno|npx)\b[^|;]*\bbench/', ", "    "),
    'a process list that cannot be read passes': ("        problems.append({'code': 'PROBE_FAILED', 'detail': 'the process list could not be read (ps)'})", "        pass"),
    'battery is accepted': ('    ac = "AC Power" in', '    ac = True or "AC Power" in'),
    'the load is not checked': ("    if check_load and load[0] > max_load:", "    if False:"),
    'what the machine monitor saw is ignored': ("        if r.get('machine_problems') and not m['dry']:", "        if False:"),
    'the watch does not look while a step runs': ("                if watch:\n                    note(watch.now(p.pid))", "                if False:\n                    note(watch.now(p.pid))"),
    # the quiet-window guard (re-check finding 1)
    'the watch does not look after a step': ("    if watch:\n        note(watch.now(p.pid))\n        bad, system", "    if False:\n        note(watch.now(p.pid))\n        bad, system"),
    'a process started during a step is not a problem': ("            (system if r['comm'].startswith(SYSTEM_PREFIXES) else bad).append(what)", "            system.append(what)"),
    'a heavy job below an agent session is not busy': ("        if up in agents:\n            why = f'agent session", "        if up in agents:\n            continue\n            why = f'agent session"),
    'an idle session and its waiting shells count as a job again': ("        why = heavy_why(r, cpu_limit)\n", "        why = heavy_why(r, cpu_limit) or (r.get('ppid') in agents and os.path.basename(r['comm']) in ('sh', 'zsh', 'bash') and 'a shell below a session')\n"),
    'a slot that exists does not refuse the window': ("        for d in self.others():\n            pid =", "        for d in []:\n            pid ="),
    'a slot that appears during the start is not seen': ("        late = self.others()", "        late = []"),
    'a slot lost during the window is not seen': ("            if pid != str(os.getpid()):\n                out.append(f\"SLOT_LOST", "            if False:\n                out.append(f\"SLOT_LOST"),
    'busy processes hide a new process in the record': ("            if len(seen) < 40 or sum(1 for x in seen if x.split(':', 1)[0] == code) < 5:", "            if len(seen) < 40:"),
    'the watch does not check the slots': ("+ (self.slots.check() if self.slots else [])", "+ []"),
    'no slots to hold is an acceptance run': ("    if not cfg.get('slots_dir'):\n        dev.append", "    if False:\n        dev.append"),
    'a slow machine watch is an acceptance run': ("    if cfg.get('monitor_seconds', 5.0) > PROTOCOL['monitor_seconds']:", "    if False:"),
    # a stale sentinel (re-check finding 2)
    'measure trusts a saved sentinel decision': ("    sent = sentinel_decision(m)\n    if not sent.get('pass'):",
                                                "    sp = Path(m['work']) / 'checkpoints' / 'sentinel.json'\n    sent = read_json(sp) if sp.is_file() else {'pass': False, 'losses': []}\n    if not sent.get('pass'):"),
    'the report shows a saved sentinel decision': ("            d = sentinel_decision(m)\n            for r in d['rows']:", "            d = read_json(Path(m['work']) / 'checkpoints' / 'sentinel.json')\n            for r in d['rows']:"),
    # session coverage and sums (re-check findings 3, 4)
    'any round of E2 covers every session family': ("                    if not rs or not all(r.get('ok') is True for r in rs):\n                        return False", "                    if False:\n                        return False"),
    'a missing session family passes the side check': ("need(bool(rs) and all(r.get('ok') is True for r in rs), f'SESSION_FAMILY_MISSING_{fam}')", "need(True, f'SESSION_FAMILY_MISSING_{fam}')"),
    'an aggregate without sums passes': ("need(all((r['answer'].get('metrics') or []) for r in aggs), 'AGG_WITHOUT_SUMS')", "need(True, 'AGG_WITHOUT_SUMS')"),
    # failed import logs (re-check finding 5)
    'a failed import loses its timer logs': ('import', "trap finish EXIT", ": no trap"),
    # a change during a pair (re-check finding 6)
    'a harness change before a side is not seen': ("        changed = harness_problems(m, pair['profile']) + default_problems(m, pair)\n        if changed:", "        changed = default_problems(m, pair)\n        if changed:"),
    'a harness change after the last side is not seen': ("        cross = cross_check(m, pair, side_dirs) + harness_problems(m, pair['profile'])", "        cross = cross_check(m, pair, side_dirs)"),
    'verify does not check the inputs': ("    check_binaries(m)\n    check_inputs(m, m['config']['profiles'], full=True)\n    work, run_id", "    check_binaries(m)\n    work, run_id"),
    'an input changed during a stage is accepted': ("    probs = input_problems(m, m['config']['profiles'], full=True)\n    if probs:\n        write_atomic", "    probs = []\n    if probs:\n        write_atomic"),
    # absolute rules of a failed data set (re-check finding 7)
    'a G rule of a failed data set keeps its verdict': ("'scope': f'G {prof} on side', 'profile': prof,", "'scope': f'G {prof} on side',"),
    'the preflight command exits 1': ("    sys.exit(0 if ok else 4)", "    sys.exit(0 if ok else 1)"),
    # steps
    'an exit code is lost': ("        code = 'OK' if rc == 0 else", "        code = 'OK' if True else"),
    'the caller environment leaks': ("    env = {k: os.environ[k] for k in ENV_ALLOW if k in os.environ}", "    env = dict(os.environ)"),
    'a left-behind process is not a failure': ("    left = group_pids(p.pid)\n", "    left = []\n"),
    # the plan
    'the rounds do not alternate': ("        order = list(sides) if rnd % 2 == 1 else list(reversed(sides))\n        return {'pair_id': pid, 'stem'", "        order = list(sides)\n        return {'pair_id': pid, 'stem'"),
    'the on side runs without the option': ("        e = {'MAGPIE_BENCH_PIECES': '1' if side == 'on' else '0'}", "        e = {'MAGPIE_BENCH_PIECES': '0'}"),
    'a measured load has no logical check (plan)': ("self.rest('rest', store), self.digest(s, p, store, pid)]\n                    if r != LR and truth:", "self.rest('rest', store)]\n                    if r != LR and truth:"),
    # the checks of a side (findings 1, 2)
    'concurrent calls are not checked': ("need(bool(rs) and all(r.get('ok') is True and r.get('calls', 0) > 0 and r.get('wrong_or_error') == 0 for r in rs), f'UNCHECKED_CONCURRENT_CALLS_{mode}')",
                                         "need(True, f'UNCHECKED_CONCURRENT_CALLS_{mode}')"),
    'a measured load needs no digest': ("need(d is not None and d.get('status') == 'ok' and d.get('pieces') == want_pieces, 'WRONG_ANSWER_digest.json')", "need(True, 'WRONG_ANSWER_digest.json')"),
    'a reimport pass is not checked': ("(x.get('export_digest') or {}).get('lines') == ref.get('lines') for x in passes), 'WRONG_ANSWER_REIMPORT')",
                                       "(x.get('export_digest') or {}).get('lines') == ref.get('lines') for x in passes) or True, 'WRONG_ANSWER_REIMPORT')"),
    'off and on may differ after a refresh': ("    if ans['off'] != ans['on']:", "    if False:"),
    'a failed pair does not invalidate its data set': ("            if run_invalid or (r.get('profile') and r['profile'] in (self.invalid_default if r.get('default') else self.invalid_profiles)):", "            if run_invalid:"),
    # attempts and resume (finding 4)
    'a stale source is accepted': ("src['attempt'] != (rec.get('source') or {}).get('attempt')", "False"),
    'an attempt number is used again': ("    return f'a{max(seen) + 1}'", "    return 'a1'"),
    'a changed attempt record is accepted': ("    if not rec_p.is_file() or sha256_file(rec_p) != ptr['sha256']:", "    if not rec_p.is_file():"),
    'a changed result file is accepted': ("        if not f.is_file() or sha256_file(f) != h:\n            return {**rec, 'invalid'", "        if not f.is_file():\n            return {**rec, 'invalid'"),
    'a kept load is deleted after its pair': ("    if not pair.get('keep_stores'):", "    if True:"),
    # frozen scripts, cases, inputs, evidence (finding 5)
    'a changed script is accepted': ("        if not p.is_file() or sha256_file(p) != h:\n            die(f'{f} changed after prepare", "        if not p.is_file():\n            die(f'{f} changed after prepare"),
    'a changed case file is accepted': ("        if not Path(rec['path']).is_file() or sha256_file(rec['path']) != rec['sha256']:\n            die(f'the case file", "        if not Path(rec['path']).is_file():\n            die(f'the case file"),
    'a result of other cases is accepted': ("need(v.get('cases_sha256') == m['cases'][prof]['sha256'], f'CASES_CHANGED_{name}')", "need(True, f'CASES_CHANGED_{name}')"),
    'an input with the same size and time is not hashed': ("            elif full and sha256_file(rec['path']) != rec['sha256']:", "            elif False:"),
    'a changed manifest is accepted': ("    if not side.exists() or side.read_text().split()[0] != sha256_file(path):\n        die(f'{path}: its sha256 is not the one prepare wrote ({side})", "    if False:\n        die(f'{path}: its sha256 is not the one prepare wrote ({side})"),
    'the report takes a changed manifest as checked': ("        if not a.diagnostic:\n            die(", "        if False:\n            die("),
    'the report reads the current rules': ("        self.lines = {r['id']: r.get('line') for r in m['rules']['frozen']['rules']}", "        self.lines = {r['id']: r.get('line') for r in read_json(HERE / 'rules.json')['rules']}"),
    'an extension file can change': ("        if not f.is_file() or sha256_file(f) != h:\n            die(f'extension", "        if not f.is_file():\n            die(f'extension"),
    # the sentinel (finding 8), the protocol (finding 9), coverage (finding 6)
    'measure runs without a passed sentinel': ("    if not sent.get('pass'):\n        if not a.after_sentinel_loss:", "    if False:\n        if not a.after_sentinel_loss:"),
    'a slow sentinel kind is not a loss': ("                elif r > line:", "                elif False:"),
    'a reduced protocol is an acceptance run': ("    return {'acceptance': not dev, 'deviations': dev}", "    return {'acceptance': True, 'deviations': []}"),
    'a row that is not OPEN can be extended': ("    if a.stem not in stems:", "    if False:"),
    'a row takes the rounds of another row (prefix match)': ("if re.fullmatch(re.escape(stem) + r'r\\d+', p['pair_id'])]", "if p['pair_id'].startswith(stem)]"),
    'the median decides a straddling row': ("    return 'PASS' if all(good) else 'FAIL' if not any(good) else 'OPEN'", "    return 'PASS' if sorted(rs)[len(rs) // 2] <= line else 'FAIL'"),
    'a missing required kind is not blocked': ("                    if not absent:\n                        self.rules.append", "                    if False:\n                        self.rules.append"),
    'a data set without truth has no blocked row': ("for p in profiles if not cfg['truth'][p]]", "for p in profiles if False]"),
    # row K, the default path: the base build against this build, pieces off on both sides (review of 6454718, section 3)
    'row K runs this build on the base side': ("        binary = self.bin if own or side != BASE else self.base", "        binary = self.bin"),
    'the base build is asked for the export digest it has not': ("'--oracle', self.oracle('reads', p), own=True)", "'--oracle', self.oracle('reads', p))"),
    'a store of row K has no logical check (plan)': ("self.rest('rest', store), self.digest(s, p, store, pid)]\n                    if r != KR and truth:", "self.rest('rest', store)]\n                    if r != KR and truth:"),
    'the kept load of row K is not kept': ("lambda s: {'pieces': False}, keep=(r == KR), sides=DEFAULT_SIDES))", "lambda s: {'pieces': False}, keep=False, sides=DEFAULT_SIDES))"),
    'Q12 to Q23 of row K run in round 1 only': ("                    if extra:\n                        clone = self.store(pid, s, 'clone')", "                    if extra and r == 1:\n                        clone = self.store(pid, s, 'clone')"),
    'the guard of row K is not called': ("        changed = harness_problems(m, pair['profile']) + default_problems(m, pair)\n        if changed:", "        changed = harness_problems(m, pair['profile'])\n        if changed:"),
    'a pair of row K with the wrong binary is not refused': ("            if argv[0] != (own if side != BASE or st['id'] == 'digest' else base):", "            if False:"),
    'a pair of row K with pieces on is not refused': ("            if env.get('MAGPIE_BENCH_PIECES') != '0':", "            if False:"),
    'pieces on by a flag or the script variable is not refused in row K': ("            if '--pieces' in argv or str(env.get('PIECES', '0')) != '0':", "            if False:"),
    'a command the base has not is not refused in row K': ("            if st['id'] != 'digest' and (len(argv) < 2 or argv[1] not in DEFAULT_COMMANDS):", "            if False:"),
    'a third side in a pair of row K is not refused': ("    if sorted(pair['trials']) != sorted(DEFAULT_SIDES) or sorted(sides_of(pair)) != sorted(DEFAULT_SIDES):", "    if False:"),
    'a run with one build for both sides of row K is not refused': ("    if not base or not own or base == own:", "    if not base or not own:"),
    'a refused pair of row K does not stop the window': ("'SESSION_FAMILY', 'AGG_WITHOUT_SUMS', 'DEFAULT_PATH',\n", "'SESSION_FAMILY', 'AGG_WITHOUT_SUMS',\n"),
    'a pair of row K looks for the kept store of the on side': ("        for s in sides_of(pair):\n            sp = Path(work)", "        for s in SIDES:\n            sp = Path(work)"),
    'a changed base binary is accepted': ("    return list(m['binaries'].items()) + [(f'base {b}', rec) for b, rec in ((m.get('base') or {}).get('binaries') or {}).items()]", "    return list(m['binaries'].items())"),
    'a changed script of the base checkout is accepted at a stage': ("        if not path.is_file() or sha256_file(path) != h:\n            die(f'{f} of the base checkout", "        if False:\n            die(f'{f} of the base checkout"),
    'a changed script of the base checkout is accepted in a pair': ("        if not path.is_file() or sha256_file(path) != h:\n            probs.append(f'HARNESS_CHANGED {f} of the base checkout')", "        if False:\n            probs.append(f'HARNESS_CHANGED {f} of the base checkout')"),
    'the base may be the build of --bin-dir': ("    if same:\n        die(f'the base binaries", "    if False:\n        die(f'the base binaries"),
    'a base bench built from another checkout is accepted': ("    if not built_from(base['magpie-bench']['path'], co):", "    if False:"),
    'the build of --bin-dir may come from any checkout': ("    if built_from(bins['magpie-bench']['path'], co) or not built_from(bins['magpie-bench']['path'], repo):", "    if False:"),
    'the build of --bin-dir may come from the base checkout': ("    if built_from(bins['magpie-bench']['path'], co) or not built_from(bins['magpie-bench']['path'], repo):", "    if not built_from(bins['magpie-bench']['path'], repo):"),
    'the base checkout may be this checkout': ("    if os.path.realpath(co) == os.path.realpath(repo):", "    if False:"),
    'a folder that is not a checkout is a base checkout': ("    if not commit or status is None or not (co / 'bench' / 'magpie').is_dir():", "    if False:"),
    'a build with a test feature is accepted': ("        if TEST_FEATURE_MARK in data:", "        if False:"),
    'the two base options of prepare need not go together': ("def cmd_prepare(a):\n    if bool(a.base_bin_dir) != bool(a.base_checkout):", "def cmd_prepare(a):\n    if False:"),
    'a load that ran with the other option passes': ("            need(s.get('pieces') == want_pieces, 'PIECES_OPTION_MISMATCH')", "            need(True, 'PIECES_OPTION_MISMATCH')"),
    'a base build with a test feature in its state file passes': (" or (side == BASE and 'pieces_default_build' not in s), 'TEST_FEATURE_BUILD')", " or side == BASE, 'TEST_FEATURE_BUILD')"),
    'this build without the test feature field passes': (" or (side == BASE and 'pieces_default_build' not in s), 'TEST_FEATURE_BUILD')", " or 'pieces_default_build' not in s, 'TEST_FEATURE_BUILD')"),
    'a side of row K with too few answers passes': (">= want.get('queries', 8), 'WRONG_ANSWER_Q')", ">= 8, 'WRONG_ANSWER_Q')"),
    'the extra load of row K may run with pieces': ("                need(q['extra'].get('pieces') == want_pieces, 'PIECES_OPTION_MISMATCH_extra')", "                pass"),
    'the ratio of a round is the first side over the second': ("            first, second = sides_of(p)\n", "            second, first = sides_of(p)\n"),
    'the best run decides the queries of row K': ("self.rounds(stem, qsum(qs, med)), unit='ms', profile=prof, default=True)", "self.rounds(stem, qsum(qs, min)), unit='ms', profile=prof, default=True)"),
    'a query with no record is left out of the sum of row K': ("                return sum(vals) if vals and None not in vals else None\n            return f", "                return sum(v for v in vals if v is not None)\n            return f"),
    'the extra queries have the names Q16 and Q21': ("'Q15', 'Q16a', 'Q16b', 'Q17', 'Q18', 'Q19', 'Q20', 'Q21a', 'Q21b', 'Q22', 'Q23']", "'Q15', 'Q16', 'Q17', 'Q18', 'Q19', 'Q20', 'Q21', 'Q22', 'Q23']"),
    'a failed pair of row K and of the other rows void each other': ("        return self.invalid_default if pair.get('stage') == 'K' else self.invalid_profiles", "        return self.invalid_profiles"),
    'row K alone waits for the sentinel': ("    if not (names and all(n.startswith('K-') for n in names)):", "    if True:"),
    'another row beside row K needs no sentinel': ("    if not (names and all(n.startswith('K-') for n in names)):", "    if not (names and any(n.startswith('K-') for n in names)):"),
    'a sentinel loss labels row K diagnostic': ("            if whole or (diag and not r.get('default')):", "            if diag:"),
    'a reduced protocol does not label row K': ("            if whole or (diag and not r.get('default')):", "            if diag and not r.get('default'):"),
    'no base build is not a blocked row': (" + ([] if base else [NO_BASE])", ""),
    'row K without a base build has no rule': ("            self.rules.append({'rule': 'G6-DEFAULT', 'scope': 'K the default path against the base', 'verdict': 'BLOCKED',", "            self.rows.append({'rule': 'G6-DEFAULT', 'scope': 'K the default path against the base', 'verdict': 'BLOCKED',"),
    'fewer rounds of row K is an acceptance run': ("        if cfg['default_rounds'] < PROTOCOL['default_rounds']:", "        if False:"),
    'another base commit is an acceptance run': ("        if cfg.get('base_commit') != PROTOCOL['base_commit']:", "        if False:"),
    'a base checkout with changes is an acceptance run': ("        if cfg.get('base_dirty'):", "        if False:"),
    'verify does not load the base build': ("        sides = ['off', 'on'] + ([BASE] if m.get('base') else [])", "        sides = ['off', 'on']"),
    'verify does not check the export of the base store': ("    if side == BASE:\n        return steps + [pl.bench('digest'", "    if side == BASE:\n        return steps\n    if False:\n        return steps + [pl.bench('digest'"),
    'more rounds of row K run in the order of off and on': ("        sides = sides_of(last)\n", "        sides = SIDES\n"),
    'the added rounds of row K run with the other rows': ("if (p['stage'] == 'K') == of_k]", "if True]"),
    'row K keeps no room on the disk for its loads': ("    need = int((4 if base else 2) * sum(raws)", "    need = int(2 * sum(raws)"),
    # rows F3 and F4: the hidden W (G6-D-NEW-3)
    'F3 runs without its small W': ("env={'MAGPIE_BENCH_WRITER_BYTES': str(c['f3_writer_bytes'])}", "env={}"),
    'F4 runs without its small W': ("'--workload', 'repeated-history', '--writer-bytes', str(c['f4_writer_bytes']),", "'--workload', 'repeated-history',"),
    'F4 runs the plain bigtrace (no trace that grows)': ("'bigtrace', '--workload', 'repeated-history', '--writer-bytes'", "'bigtrace', '--workload', 'plain', '--writer-bytes'"),
    'a bigtrace without the planned W passes': ("            need(v.get('writer_bytes') == wb, 'WRITER_BYTES_MISMATCH')", "            pass"),
    'one write of the bigtrace with another W passes': ("all(((x or {}).get('w') or {}).get('limit') == wb for x in leds)", "any(((x or {}).get('w') or {}).get('limit') == wb for x in leds)"),
    'a store without the planned W passes': ("            need(s.get('writer_bytes') == wb, 'WRITER_BYTES_MISMATCH')", "            pass"),
    "the store's own W is not read back": ("                need(((s.get('budget') or {}).get('w') or {}).get('limit') == wb, 'WRITER_BYTES_MISMATCH_ledger')", "                pass"),
    'another W for F3 is an acceptance run': ("        if cfg[k] != PROTOCOL[k]:\n            dev.append(f'{k} {cfg[k]}", "        if False:\n            dev.append(f'{k} {cfg[k]}"),
    'a premise of F3 or F4 that does not hold is not counted': ("            if vals and not met:\n                self.premises_not_met.append(name)", "            if False:\n                self.premises_not_met.append(name)"),
    'F3 passes its premise with a stopped table': ("    return cb > 0 and ts == 0, f'came back", "    return cb > 0, f'came back"),
    'F4 passes on a table stopped by many traces (not the one trace alone)': ("        alone = count(w_counts(write), STOPPED_ALONE,", "        alone = count(w_counts(write), TABLES_STOPPED,"),
    'F4 reads its premise in the first size only': ("    for t in traces:\n        write =", "    for t in traces[:1]:\n        write ="),
    'F4 passes with no trace in the bigtrace result': ("        raise CountMissing('traces: no trace in the bigtrace result')", "        return True, 'no trace'"),
    'a premise is read in the first round only': ("            got = [premise(test, v) for v in vals]", "            got = [premise(test, v) for v in vals[:1]]"),
    'a missing count is a 0': ("        raise CountMissing(f'{where}: \"{name}\"')", "        return 0"),
    # row J: the first call after a merge (G6-D-NEW-2)
    'a readers file with no merge passes': ("all(r.get('ok') is True for r in calls), 'UNCHECKED_MERGE')", "True, 'UNCHECKED_MERGE')"),
    'off and on are not compared after a merge': ("'first_after_refresh', 'first_after_merge', 'upserts', 'session'", "'first_after_refresh', 'upserts', 'session'"),
    # G6-BUDGET: the ledger and the recorder (G6-D-NEW-1)
    'a charge late or forced passes the ledger': ("        if a in ('w', 'words', 'reload') and (x.get('late') != 0 or x.get('forced') != 0):", "        if False:"),
    'a high water over its limit passes the ledger': ("        if x['high'] > x['limit']:\n            probs.append(f\"{a}: high water", "        if False:\n            probs.append(f\"{a}: high water"),
    'a W key that is not in the ledger passes it': ("        if a not in led:\n            probs.append(f'{a}: not in the ledger')\n            continue\n        x = led[a]", "        x = led.get(a)"),
    "a writer's result with W null in every ledger passes": ("                    if writes(v) and not any(", "                    if False and not any("),
    'a side of this build with no ledger is not missing evidence': ("                if not found:\n                    missing.append", "                if not found:\n                    continue\n                    missing.append"),
    'a gate 6 test file that verify did not run is not missing': ("            missing += [f'verify test {x}' for x in GATE6_TEST_FILES if x not in names]", "            pass"),
    'the recorder of verify is not evidence': ("                    missing.append(f'verify recorder {prof}')", "                    pass"),
    'a failed recorder run passes': ("                    problems += [f'verify recorder {prof}: {x}' for x in r.get('problems') or ['failed']]", "                    pass"),
    'an allocation over its reservation passes the recorder': ("        if not isinstance(over, int) or over > 0:", "        if False:"),
    'the recorder words leave the private folder': ("        d = base / p\n", "        d = Path(m['work']) / 'oracles' / f'recorder-{p}'\n"),
}


def failed_tests(target, text):
    """The tests of test_run.py that fail on this text of the target file: (exit code, their names)."""
    with tempfile.TemporaryDirectory(prefix='g6-plant-') as d:
        f = Path(d) / ('run.py' if target == 'run' else 'run.sh')
        f.write_text(text)
        r = subprocess.run([sys.executable, '-I', str(HERE / 'test_run.py')], env={**os.environ, ENV[target]: str(f)}, capture_output=True, text=True)
    return r.returncode, sorted(set(re.findall(r'^(?:FAIL|ERROR): (\w+)', r.stderr, re.M))), r.stderr


args = sys.argv[1:]
only = args[args.index('--only') + 1] if '--only' in args else None
args = [a for a in args if a not in ('--only', only)]
part, parts = (int(x) for x in args[0].split('/')) if args else (1, 1)
assert 1 <= part <= parts and len(args) <= 1, 'usage: planted.py [<i>/<n>] [--only <text>]'
for name, plant in PLANTS.items():
    target, old = (plant[0], plant[1]) if len(plant) == 3 else ('run', plant[0])
    n = SRC[target].count(old)
    assert n == 1, f'{name}: the planted line is in the {target} file {n} times, not once'
# First the copies with no planted bug: every test must pass on them, or a failure below is not the planted bug's.
for target in ENV:
    rc, failed, err = failed_tests(target, SRC[target])
    if rc != 0:
        print(f'the tests fail on an unchanged copy of the {target} file ({len(failed)}: {", ".join(failed[:5])}): no proof', flush=True)
        sys.stderr.write(err[-3000:])
        sys.exit(2)
    print(f'an unchanged copy of the {target} file: every test passes', flush=True)
bad = []
mine = [x for k, x in enumerate(PLANTS.items()) if k % parts == part - 1 and (only is None or only in x[0])]
for name, plant in mine:
    target, old, new = plant if len(plant) == 3 else ('run', *plant)
    rc, failed, _ = failed_tests(target, SRC[target].replace(old, new))
    # caught = a test FAILED and is named (not: the test file did not start). Read the names: a planted bug must be
    # caught by a test of its rule.
    caught = rc != 0 and bool(failed)
    print(f"{'caught' if caught else 'MISSED'}: {name}  [{len(failed)}: {', '.join(failed[:4])}{', ...' if len(failed) > 4 else ''}]", flush=True)
    if not caught:
        bad.append(name)
print(f'{len(mine) - len(bad)} of {len(mine)} planted bugs caught' + (f' (part {part} of {parts}; {len(PLANTS)} in all)' if parts > 1 or only else ''))
sys.exit(1 if bad else 0)
