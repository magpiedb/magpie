#!/usr/bin/env python3
"""Gate 6 runner: every measurement of gate 6 in ONE quiet window, pieces off against on, the same binaries, back to back.

The rules it applies are frozen in docs/gate6/acceptance.md and bench/gate6/rules.json (copied into the manifest).
Stdlib only. Usage (always with `python3 -I`):

  run.py prepare  --bin-dir B --data-root D --work W --manifest W/manifest.json [--dry] [--profiles a,b] [...]
                  [--base-bin-dir B0 --base-checkout C0]   row K: the build of the base commit, from its own checkout
  run.py verify   --manifest M      outside quiet time: oracles (answers, every page, the export), tests
  run.py preflight --manifest M     the checks of a quiet machine alone (exit 4 when not quiet)
  run.py sentinel --manifest M      row A in the window; writes the sentinel decision (exit 5 on a loss)
  run.py measure  --manifest M      rows B..K in the window; resumable; refuses without a passed sentinel
                                    (`--only K`: row K alone, the default path against the base; needs no sentinel)
  run.py extend   --manifest M --stem <pair stem> --rounds N   more paired rounds for an OPEN row (append-only)
  run.py report   --manifest M --out W/report.md
  run.py cleanup  --manifest M      removes the kept stores (only stores; every log and result stays)

What it guarantees (docs/gate6/acceptance.md section 4):
- The manifest is written once by `prepare` (read-only, sha256 beside it). Every stage checks it, the binaries, every
  script the window runs (FROZEN_FILES), the case files and the inputs (full sha256 at each stage start; size and
  mtime_ns before each pair) against it, and refuses on a change (exit 3).
- No build and no data generation in `sentinel` or `measure`. The only on/off difference is the runtime option.
- Row K (the default path): pieces off on BOTH sides, the build of the base commit (`base-off`) against this build
  (`off`), the same commands, paired rounds in turns. The base binaries and the script their checkout gives them are
  hashed and checked as the others; a pair of row K whose plan names another binary or pieces on is refused.
- A pair runs as an ATTEMPT (trials/<pair>/a<N>/<side>). Its record is written when both sides ran; then a pointer
  (checkpoints/<pair>.json, with the record's sha256) is replaced atomically. An interrupted attempt leaves the last
  complete attempt as it was. A complete pair is never run again: more samples are new rounds (`extend`). A pair that
  read another pair's store (C, D, J read the kept load of B) records that attempt; a changed source makes it stale.
- Each step: one process group, /usr/bin/time -l, a clean environment, its exit code taken directly, a safety cap.
  While a timed step runs (not dry), the machine is checked every few seconds (power, other busy processes outside
  the step's group, free disk); between pairs and sides too. Any finding invalidates the pair.
- In the window (not dry) the runner holds every slot of the shared heavy-job wrapper (~/magpie-work-notes/slots), so
  no other helper starts a heavy job; it refuses to start while another holds one.
- Stores live in an owned `stores/` folder of each side and are the only thing ever deleted (after their pair; the
  kept loads of B by `cleanup`). Step outputs, /usr/bin/time records and result files stay. Result files are also
  copied to results/<pair>/<attempt>/<side>, each with its sha256 in the attempt record.
- Result files hold hashes, counts and times only. Case texts (private/) stay in the work folder.
"""
import argparse
import atexit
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
MANIFEST_SCHEMA = 'magpie-gate6-manifest/4'
BINARIES = ['magpie-bench', 'magpie-scale', 'magpie-stress', 'magpie-server']
# crates/core/src/store.rs: a library built with any test feature has this mark (all three share the prefix).
TEST_FEATURE_MARK = b'magpiedb-built-with-test-feature:'
PROFILES = ['small', 'heavy', 'real-wildchat', 'real-swe-smith', 'real-lmcache-new', 'real-lmcache', 'real-swe-smith-full-history']
SENTINEL_PROFILES = ['small', 'real-wildchat', 'real-swe-smith', 'real-lmcache-new']
# Design row A: no-key word, a long phrase over a cut, user and trace phrases, multiword contains and prefix.
SENTINEL_KINDS = ['word', 'phrase_cut_10_20', 'phrase_cut_2_6_user', 'phrase_cut_2_6_trace', 'contains_words', 'prefix_words']
# bench/magpie/src/gate6.rs INHERITED (crates/core/tests/real_search.rs) and EXTRA: every kind is required.
INHERITED_KINDS = ['word', 'phrase_in_2_4', 'phrase_cut_2_6', 'phrase_in_10_20', 'phrase_cut_10_20', 'phrase_two_cuts', 'contains_word',
                   'prefix_word', 'contains_words', 'word_trace', 'phrase_cut_2_6_trace', 'phrase_cut_10_20_trace', 'phrase_cut_2_6_hour',
                   'phrase_cut_2_6_session', 'phrase_cut_2_6_user', 'word_session', 'phrase_cut_2_6_other_trace', 'phrase_cut_near_miss_trace',
                   'phrase_cut_10_20_session', 'word_user', 'word_hour', 'phrase_cut_10_20_user', 'phrase_cut_10_20_hour', 'contains_word_trace',
                   'contains_word_user', 'contains_word_session', 'contains_word_hour']
EXTRA_KINDS = ['word_common', 'word_miss', 'phrase_miss', 'prefix_words', 'and_kind', 'or_words', 'not_kind', 'join_traces', 'agg_model']
REQUIRED_KINDS = INHERITED_KINDS + EXTRA_KINDS
SESSION_KINDS = ['phrase_cut_2_6_session', 'word_session', 'phrase_cut_10_20_session', 'contains_word_session']
WORD_KINDS = ['word', 'word_trace', 'word_session', 'word_user', 'word_hour', 'word_common', 'word_miss', 'and_kind', 'or_words', 'not_kind']
TRACE_PHRASE_KINDS = ['phrase_cut_2_6_trace', 'phrase_cut_10_20_trace', 'phrase_cut_2_6_other_trace', 'phrase_cut_near_miss_trace']
USER_PHRASE_KINDS = ['phrase_cut_2_6_user', 'phrase_cut_10_20_user']
INPUTS = ['spans.ndjson', 'truth.json', 'q4-ref.ndjson', 'extra.ndjson', 'truth-extra.json']
ENV_ALLOW = ['PATH', 'HOME', 'TMPDIR', 'LANG', 'LC_ALL', 'SDKROOT']
SIDES = ['off', 'on']
# Row K, the default path: the build of the base commit against this build, pieces off on both.
BASE = 'base-off'
DEFAULT_SIDES = [BASE, 'off']
# The commands of row K: only what the base build has (it has no g6-* command).
DEFAULT_COMMANDS = ['ingest', 'query', 'extra', 'query-extra', 'live']
Q8 = [f'Q{i}' for i in range(1, 9)]
# Q12..Q23 as the bench names its records (bench/magpie/src/main.rs `query_extra`): Q16 and Q21 have two each.
Q_EXTRA = ['Q12', 'Q13', 'Q14', 'Q15', 'Q16a', 'Q16b', 'Q17', 'Q18', 'Q19', 'Q20', 'Q21a', 'Q21b', 'Q22', 'Q23']
TOKEN = '.gate6-owned'
# Every script the window executes besides the hashed binaries.
FROZEN_FILES = ['bench/gate6/run.py', 'bench/gate6/rules.json', 'bench/import/run.sh', 'bench/fair-disk.mjs']
# What the base bench binary runs from its OWN checkout: `query` calls <its checkout>/bench/fair-disk.mjs, a path
# compiled into it (bench/magpie/src/main.rs `disk_cli`, CARGO_MANIFEST_DIR). That checkout must stay for the window.
BASE_FROZEN_FILES = ['bench/fair-disk.mjs']
# The acceptance protocol (acceptance.md 2.2): a non-dry run that asks for less is DIAGNOSTIC (no acceptance labels).
PROTOCOL = {'profiles': PROFILES, 'load_rounds': 3, 'query_rounds': 5, 'query_repeats': 7, 'scale_spans': 10_000_000, 'max_load': 2.0,
            'per_kind': 8, 'stress_secs': 120, 'variant': 'zstd9-b1048576', 'cpu_busy_pct': 30.0, 'monitor_seconds': 5.0,
            # row K: five paired rounds against main before gate 6 (60ff0c8)
            'default_rounds': 5, 'base_commit': '60ff0c8858a3d0032b5e68db0f9453e2ee34ec2f',
            # rows F3 and F4 (G6-D26): the byte budget W of the writer's pieces, set through the hidden hook
            # (never a user option: D357). F3: the live load of small with a W its working set does not fit in (each
            # trace still fits; magpie-bench, MAGPIE_BENCH_WRITER_BYTES); F4: the one long trace of row I's bigtrace
            # (repeated history) with a W that this one trace alone outgrows (magpie-stress --writer-bytes). Chosen
            # from untimed counts (F129, results/gate6-small-w/).
            'f3_writer_bytes': 1 << 20, 'f4_writer_bytes': 8 << 20,
            # the allocator recorder on real data in verify (G6-BUDGET, G6-D24): the data sets of the recorder tests
            'recorder_profiles': ['small', 'real-lmcache']}
# Processes that make a timed run wrong (AGENTS.md rule 2): builds, tests, benchmarks, data tools, stores, Docker's VM.
BUSY_NAMES = {'cargo', 'rustc', 'cc', 'clang', 'ld', 'ld64', 'make', 'ninja', 'maturin', 'pytest', 'xcodebuild', 'swift-build',
              'magpie-bench', 'magpie-scale', 'magpie-stress', 'magpie-server', 'magpie-tenants', 'cargo-nextest', 'qemu-system-aarch64'}
BUSY_SUBSTRINGS = ['com.docker.virtualization', 'com.docker.backend', 'Docker Desktop']
BUSY_ARGS = [re.compile(p) for p in [
    r'/target/(debug|release)/deps/[^/ ]+-[0-9a-f]{16}( |$)', r'\bcargo (test|build|run|bench|check|install)\b',
    r'\bnpm (test|ci|install|run)\b', r'\bpnpm (test|build|install|i|run|exec)\b', r'\bvite build\b', r'\bdocker (build|run|compose)\b',
    r'\b(node|python3?|bun|deno|npx)\b[^|;]*\bbench/', r'\bgen\.mjs\b', r'\bconvert\.mjs\b', r'fair-test\.mjs', r'fair_test\.py',
    r'\bunittest\b', r'\bpytest\b', r'\buv (pip|run|sync)\b', r'slot\.sh ']]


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


def git(*args, repo=None):
    try:
        return subprocess.run(['git', '-C', str(repo or REPO), *args], capture_output=True, text=True, check=True).stdout.strip()
    except (subprocess.CalledProcessError, FileNotFoundError):
        return None


def tool(*args):
    try:
        r = subprocess.run(list(args), capture_output=True, text=True, timeout=30)
        return r.stdout.strip() if r.returncode == 0 else None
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


# ---------- the machine ----------

class Probe:
    """The machine as the checks see it. Tests give their own outputs (a busy machine) through the same calls.
    `ps` returns None when the process list cannot be read: the checks then fail closed (PROBE_FAILED)."""

    def pmset(self):
        return tool('pmset', '-g', 'batt') or ''

    def ps(self):
        out = tool('ps', '-axo', 'pid=,ppid=,pgid=,pcpu=,user=,comm=')
        args = tool('ps', '-axo', 'pid=,args=')
        if not out or args is None:
            return None
        a = {}
        for line in args.splitlines():
            parts = line.strip().split(None, 1)
            if parts and parts[0].isdigit():
                a[int(parts[0])] = parts[1] if len(parts) > 1 else ''
        rows = []
        for line in out.splitlines():
            parts = line.strip().split(None, 5)
            if len(parts) == 6 and parts[0].isdigit():
                try:
                    rows.append({'pid': int(parts[0]), 'ppid': int(parts[1]), 'pgid': int(parts[2]), 'cpu': float(parts[3]), 'user': parts[4],
                                 'comm': parts[5], 'args': a.get(int(parts[0]), '')})
                except ValueError:
                    return None
        return rows or None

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


AGENT_NAMES = {'claude', 'codex'}


def heavy_why(r, cpu_limit):
    """Why a process is heavy, by what it does (re-check 2 of cdde579, N1): a build, a test, a benchmark or a data tool,
    a container runtime, or more CPU than `cpu_limit` percent. None for a process that is not heavy: a shell that
    waits (T3 Code's watchdog shell below each Claude session waits in `read` for the session's whole life), an
    editor, a server of a tool."""
    name = os.path.basename(r['comm'])
    if name in BUSY_NAMES:
        return f'process {name}'
    if any(x in r['comm'] for x in BUSY_SUBSTRINGS):
        return f'a container runtime ({name})'
    if any(p.search(r['args']) for p in BUSY_ARGS):
        return f'a build, test, benchmark or data tool ({name})'
    if r['cpu'] >= cpu_limit:
        return f'{name} at {r["cpu"]:.0f}% CPU'
    return None


def busy_processes(rows, mine, cpu_limit=PROTOCOL['cpu_busy_pct'], exclude_pgids=()):
    """Processes that are not the runner's (`mine`, the groups of its own steps) and are heavy (`heavy_why`): any of
    them makes a time wrong. A heavy process below an agent session (Claude, Codex) names the session: that helper
    runs a job. A process is never busy because of its parent alone: an idle session and its waiting shells are not."""
    parent = {r['pid']: r.get('ppid') for r in rows}
    agents = {r['pid']: os.path.basename(r['comm']) for r in rows if os.path.basename(r['comm']) in AGENT_NAMES}
    busy = []
    for r in rows:
        if r['pid'] in mine or r['pgid'] in exclude_pgids:
            continue
        why = heavy_why(r, cpu_limit)
        if not why:
            continue
        up, seen = r.get('ppid'), set()
        while up in parent and up not in seen and up not in agents:
            seen.add(up)
            up = parent[up]
        if up in agents:
            why = f'agent session {up} ({agents[up]}) runs a job: {why}'
        busy.append({'pid': r['pid'], 'name': os.path.basename(r['comm']), 'cpu': r['cpu'], 'why': why})
    return busy


def preflight(work, need_bytes, max_load, probe=None, check_load=True, cpu_limit=PROTOCOL['cpu_busy_pct'], exclude_pgids=(), mine=None):
    """The checks of a quiet machine (AGENTS.md rule 2). Returns (ok, record): record lists every problem by code."""
    probe = probe or Probe()
    problems = []
    batt = probe.pmset()
    ac = "AC Power" in (batt.splitlines()[0] if batt else '')
    if not ac:
        problems.append({'code': 'NOT_AC_POWER', 'detail': (batt.splitlines() or ['(pmset gave nothing)'])[0]})
    try:
        free = probe.free_bytes(work)
    except OSError as e:
        free = 0
        problems.append({'code': 'PROBE_FAILED', 'detail': f'free disk: {e}'})
    if free < need_bytes:
        problems.append({'code': 'DISK', 'detail': f'{free} bytes free under {work}, need {need_bytes}'})
    load = probe.loadavg()
    if check_load and load[0] > max_load:
        problems.append({'code': 'LOAD', 'detail': f'1-minute load {load[0]:.2f} above {max_load}'})
    rows = probe.ps()
    busy = []
    if rows is None:
        problems.append({'code': 'PROBE_FAILED', 'detail': 'the process list could not be read (ps)'})
    else:
        mine = own_pids() if mine is None else mine
        busy = busy_processes(rows, mine, cpu_limit, exclude_pgids)
        for b in busy:
            problems.append({'code': 'BUSY', 'detail': f"pid {b['pid']}: {b['why']}"})
    top = sorted(rows or [], key=lambda r: -r['cpu'])[:8]
    rec = {'at': now(), 'ac_power': ac, 'power_line': (batt.splitlines() or [''])[0], 'free_bytes': free, 'need_bytes': need_bytes,
           'loadavg': list(load), 'max_load': max_load, 'load_checked': check_load, 'cpu_limit': cpu_limit, 'busy': busy,
           'top_cpu': [{'name': os.path.basename(r['comm']), 'cpu': r['cpu']} for r in top], 'problems': problems, **probe.extra()}
    return not problems, rec


def _alive(pid):
    try:
        os.kill(pid, 0)
        return True
    except ProcessLookupError:
        return False
    except PermissionError:
        return True


WINDOW_SLOTS = [None]   # the Slots the window holds (set by stage_start), checked by every Watch


class Slots:
    """Holds the slots of the shared heavy-job wrapper (~/magpie-work-notes/slot.sh: a slot is a folder <dir>/<n> with
    the pid of its holder) for the window, so that no cooperating helper starts a heavy job. Every slot is claimed by
    an atomic mkdir of a folder that does not exist; the runner never removes or takes over a folder it did not make
    (a stale one of a dead holder too: the start is refused and the holder's wrapper, or a person, clears it). It holds
    slots 1..`count` (64: far over any MAGPIE_SLOTS in use) and refuses when any other numeric slot exists, before or
    after its claims. Only the folders it made are removed at the end."""

    def __init__(self, folder, count=64):
        self.folder, self.count, self.held = Path(folder), count, []

    def others(self):
        return sorted((p for p in self.folder.iterdir() if p.name.isdigit() and p not in self.held), key=lambda p: int(p.name))

    def acquire(self):
        if not self.folder.is_dir():
            return f'no slot folder {self.folder}: the window needs the shared exclusion of the heavy-job wrapper'
        for d in self.others():
            pid = (d / 'pid').read_text().strip() if (d / 'pid').is_file() else ''
            return f"slot {d.name} exists (pid {pid or 'none yet'}, {'alive' if pid.isdigit() and _alive(int(pid)) else 'not alive'}): another heavy job holds it or left it"
        for n in range(1, self.count + 1):
            d = self.folder / str(n)
            try:
                d.mkdir()
            except FileExistsError:
                self.release()
                return f'slot {n} was claimed by another process during the start'
            self.held.append(d)
            (d / 'pid').write_text(f'{os.getpid()}\n')
        late = self.others()
        if late:
            self.release()
            return f'slot {late[0].name} appeared during the start'
        return None

    def check(self):
        """The slots during the window, at every look of the watch: each slot the runner made must still hold its pid
        (the wrapper takes over a slot whose pid it read as dead by its path, so a race of two wrappers can remove
        a slot that was just made), and no other numeric slot may exist (a wrapper with a higher MAGPIE_SLOTS)."""
        out = []
        for d in self.held:
            pid = (d / 'pid').read_text().strip() if (d / 'pid').is_file() else ''
            if pid != str(os.getpid()):
                out.append(f"SLOT_LOST: slot {d.name} is not held by the window (pid {pid or 'none'})")
        try:
            out += [f'SLOT_TAKEN: slot {d.name} exists during the window' for d in self.others()]
        except OSError:
            out.append(f'SLOT_LOST: the slot folder {self.folder} cannot be read')
        return out

    def release(self):
        for d in self.held:
            if (d / 'pid').is_file() and (d / 'pid').read_text().strip() == str(os.getpid()):
                shutil.rmtree(d, ignore_errors=True)
        self.held = []


# ---------- one step: its own process group, /usr/bin/time -l, a safety cap, the machine watched ----------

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


# Apple's own programs: a new process of these during a step is recorded, not counted against the pair.
SYSTEM_PREFIXES = ('/System/', '/usr/libexec/', '/usr/sbin/', '/sbin/', '/Library/Apple/')


class Watch:
    """The machine around and during each timed step (review of 74856ba, finding 1): the checks of a quiet machine at
    the start, every `interval` seconds and at the end of the step, and the full process list before and after it.
    A heavy process at any of these points, or any process started during the step that is not the runner's own and
    not one of Apple's programs, is a problem of the step: it invalidates the pair (not in a dry run). The limit: a
    process that starts and ends between two looks and is not a child of a helper session is not seen; the held
    slots of the heavy-job wrapper are the guard against cooperating jobs, and they are checked at every look too."""

    def __init__(self, m, probe=None, slots=None):
        self.m, self.probe = m, probe or Probe()
        self.slots = slots if slots is not None else WINDOW_SLOTS[0]
        self.floor = (2 if m['dry'] else 25) << 30
        self.mine = own_pids()

    def now(self, pgid=None):
        ok, rec = preflight(self.m['work'], self.floor, self.m['config']['max_load'], self.probe, check_load=False,
                            cpu_limit=self.m['config']['cpu_busy_pct'], exclude_pgids=(pgid,) if pgid else (), mine=self.mine)
        return [f"{p['code']}: {p['detail']}" for p in rec['problems']] + (self.slots.check() if self.slots else [])

    def snapshot(self):
        rows = self.probe.ps()
        return None if rows is None else {r['pid']: r for r in rows}

    def new_processes(self, before, after, pgid):
        """(problems, Apple's programs): the processes of `after` that were not in `before`."""
        if before is None or after is None:
            return ['PROBE_FAILED: no process list at a step boundary'], []
        kids = {}
        for pid, r in after.items():
            kids.setdefault(r.get('ppid'), []).append(pid)
        own, stack = set(self.mine), [os.getpid()]
        while stack:
            x = stack.pop()
            own.add(x)
            stack.extend(kids.get(x, []))
        bad, system = [], []
        for pid, r in sorted(after.items()):
            old = before.get(pid)
            if (old and old['comm'] == r['comm']) or pid in own or r.get('pgid') == pgid:
                continue
            what = f"NEW_PROCESS: {os.path.basename(r['comm'])} (pid {pid}, user {r.get('user')})"
            (system if r['comm'].startswith(SYSTEM_PREFIXES) else bad).append(what)
        return bad, system


def run_step(step, trial_dir, cap_seconds, slot=None, watch=None, interval=5.0):
    """Runs one step. Returns its record: exit code, a fixed code, wall/peak numbers of /usr/bin/time, and what the
    machine watch saw (`machine_problems`; Apple's new programs in `new_system_processes`). `slot`: the heavy-job
    wrapper, before /usr/bin/time (a wait for a slot is not timed). `watch` (a Watch): looks before the start, every
    `interval` seconds, and after the end, also of a step shorter than the interval."""
    out_p, err_p = Path(trial_dir) / f"{step['id']}.out", Path(trial_dir) / f"{step['id']}.err"
    argv = ([slot] if slot else []) + (['/usr/bin/time', '-l'] if step.get('measure', True) else []) + step['argv']
    seen, every, snap0 = [], set(), None

    def note(probs):
        """Keeps 40 findings, and always the first 5 of each kind (code): a long list of busy processes must not hide
        a new process or a lost slot in the record. `machine_problem_count` counts them all."""
        for prob in probs:
            if prob in every:
                continue
            every.add(prob)
            code = prob.split(':', 1)[0]
            if len(seen) < 40 or sum(1 for x in seen if x.split(':', 1)[0] == code) < 5:
                seen.append(prob)
    if watch:
        note(watch.now())
        snap0 = watch.snapshot()
    t0 = time.time()
    with open(out_p, 'wb') as out, open(err_p, 'wb') as err:
        p = subprocess.Popen(argv, stdout=out, stderr=err, env=clean_env(step.get('env', {})), cwd=step.get('cwd', str(REPO)),
                             start_new_session=True)
        code = None
        while True:
            try:
                p.wait(timeout=interval if watch else max(0.1, cap_seconds - (time.time() - t0)))
                break
            except subprocess.TimeoutExpired:
                if time.time() - t0 >= cap_seconds:
                    code = 'TIMEOUT'
                    stop_group(p.pid)
                    p.wait()
                    break
                if watch:
                    note(watch.now(p.pid))
    wall = round(time.time() - t0, 3)
    system = []
    if watch:
        note(watch.now(p.pid))
        bad, system = watch.new_processes(snap0, watch.snapshot(), p.pid)
        note(bad)
    left = group_pids(p.pid)
    if left:
        clean = stop_group(p.pid)
        code = code or ('LEFTOVER_PROCESSES' if clean else 'CLEANUP_FAILED')
    rc = p.returncode
    if code is None:
        code = 'OK' if rc == 0 else (f'SIGNAL_{-rc}' if rc < 0 else f'EXIT_{rc}')
    rec = {'id': step['id'], 'exit': rc, 'code': code, 'slot': bool(slot), 'wall_seconds_outer': wall,
           'started_at': datetime.datetime.fromtimestamp(t0, datetime.timezone.utc).isoformat(timespec='seconds'), 'timed': step.get('timed', False),
           'stdout_sha256': sha256_file(out_p), 'stderr_sha256': sha256_file(err_p), 'stderr_bytes': err_p.stat().st_size,
           'machine_watched': watch is not None, 'machine_problems': seen, 'machine_problem_count': len(every), 'new_system_processes': system[:30]}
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

ATT = '@ATTEMPT@'   # the attempt of the pair itself, set when it runs
SRC = '@SRC@'       # the attempt of the pair whose store it reads (its `source`), set when it runs


class Planner:
    def __init__(self, cfg, work, run_id):
        self.c, self.w, self.run_id = cfg, Path(work), run_id
        self.bin = {b: str(Path(cfg['bin_dir']) / b) for b in BINARIES}
        self.base = {b: str(Path(cfg['base_bin_dir']) / b) for b in BINARIES} if cfg.get('base_bin_dir') else None

    def data(self, p):
        return str(Path(self.c['data_root']) / p)

    def tdir(self, pair_id, side):
        return f'{self.w}/trials/{pair_id}/{ATT}/{side}'

    def store(self, pair_id, side, name='store'):
        return f'{self.tdir(pair_id, side)}/stores/{name}'

    def src_store(self, src_pid, side):
        return f'{self.w}/trials/{src_pid}/{SRC}/{side}/stores/store'

    def bench(self, sid, side, *args, timed=False, env=None, own=False):
        """A step of the bench binary of a side: the base build for `base-off` (row K), else this build. `own`: this
        build on every side (a g6-* check of a store: the base build has no such command)."""
        e = {'MAGPIE_BENCH_PIECES': '1' if side == 'on' else '0'}
        e.update(env or {})
        binary = self.bin if own or side != BASE else self.base
        return {'id': sid, 'argv': [binary['magpie-bench'], *args], 'env': e, 'timed': timed}

    def rest(self, sid, store):
        return {'id': sid, 'argv': ['node', str(REPO / 'bench/fair-disk.mjs'), 'rest', f'{store}.ingest.json'], 'env': {}, 'timed': False}

    def oracle(self, what, p):
        return str(self.w / 'oracles' / f'{what}-{p}.json')

    def cases(self, p):
        return str(self.w / 'private' / f'cases-{p}.json')

    def digest(self, side, p, store, pid):
        # The logical check of a measured store, outside its load's clock: its export (lines and a multiset digest) is
        # the export of the off store of verify (finding 2 of the review of a028a3a).
        # On the base side of row K too it is this build that reads the store (read-only, after the load's process).
        return self.bench('digest', side, 'g6-digest', store, self.c['variant'], f'{self.tdir(pid, side)}/digest.json', '--oracle', self.oracle('reads', p), own=True)

    def check_query(self, sid, side, p, store, out):
        # Q1..Q8 against the truth, each query once: a check of a store, never a timed result (MAGPIE_BENCH_RUNS=1).
        return self.bench(sid, side, 'query', self.data(p), store, self.c['variant'], p, out, env={'MAGPIE_BENCH_RUNS': '1'})

    def clone(self, sid, src, dst, with_state=True):
        # An APFS clone (cp -c), outside every clock; the state file goes with it (query reads <store>.ingest.json).
        argv = ['/bin/sh', '-c', 'cp -c -R "$1" "$2" && { [ "$3" = 0 ] || cp -c "$1.ingest.json" "$2.ingest.json"; }', 'clone', src, dst, '1' if with_state else '0']
        return {'id': sid, 'argv': argv, 'env': {}, 'timed': False, 'measure': False}

    def pair(self, stage, row, pid, rnd, steps_of, profile=None, kind=None, expect=None, source=None, keep=False, sides=SIDES):
        order = list(sides) if rnd % 2 == 1 else list(reversed(sides))
        return {'pair_id': pid, 'stem': re.sub(r'r\d+$', '', pid), 'stage': stage, 'row': row, 'profile': profile, 'round': rnd, 'order': order,
                'sides': list(sides), 'kind': kind, 'source': source, 'keep_stores': keep,
                'trials': {s: {'dir': self.tdir(pid, s), 'steps': steps_of(s), 'expect': (expect or (lambda s: {}))(s)} for s in sides}}

    def plan(self):
        c, groups = self.c, []
        V, LR, QR, QN = c['variant'], c['load_rounds'], c['query_rounds'], c['query_repeats']
        side_on = lambda s: {'pieces': s == 'on'}
        # A. the sentinel
        sent = []
        for p in [x for x in SENTINEL_PROFILES if x in c['profiles']]:
            pid = f'A-{p}-r1'
            def st(s, p=p, pid=pid):
                store = self.store(pid, s)
                return [self.bench('ingest', s, 'ingest', self.data(p), store, V, timed=True), self.rest('rest', store), self.digest(s, p, store, pid),
                        self.bench('kinds', s, 'g6-kinds', store, V, self.cases(p), f'{self.tdir(pid, s)}/kinds.json', '--repeats', str(QN), '--round', '1',
                                   '--kinds', ','.join(SENTINEL_KINDS), '--oracle', self.oracle('kinds', p), timed=True)]
            sent.append(self.pair('A', 'sentinel', pid, 1, st, p, 'sentinel', side_on))
        groups.append({'group': 'A', 'pairs': sent})
        # B, C, D, J: per data set, one at a time
        for p in c['profiles']:
            pairs, keep = [], f'B-{p}-r{LR}'
            truth = c['truth'][p]
            for r in range(1, LR + 1):
                pid = f'B-{p}-r{r}'
                def st(s, p=p, pid=pid, r=r):
                    store = self.store(pid, s)
                    steps = [self.bench('ingest', s, 'ingest', self.data(p), store, V, timed=True), self.rest('rest', store), self.digest(s, p, store, pid)]
                    if r != LR and truth:  # the kept round's Q1..Q8 are row C
                        steps.append(self.check_query('check', s, p, store, f'{self.tdir(pid, s)}/check.json'))
                    return steps
                pairs.append(self.pair('B', 'load', pid, r, st, p, 'load', side_on, keep=(r == LR)))
            kept = lambda s: self.src_store(keep, s)
            extra = not p.startswith('real-')
            for r in range(1, (QR if truth else 0) + 1):  # no truth: Q1..Q8 BLOCKED (acceptance G6-D13)
                pid = f'C1-{p}-r{r}'
                def st(s, p=p, pid=pid, r=r):
                    steps = [self.bench('query', s, 'query', self.data(p), kept(s), V, p, f'{self.tdir(pid, s)}/q.json', timed=True)]
                    if extra and r == 1:  # Q12..Q23: the extra load changes a store: on a clone of the kept one
                        clone = self.store(pid, s, 'clone')
                        steps += [self.clone('clone', kept(s), clone), self.bench('extra', s, 'extra', self.data(p), clone, V, timed=True),
                                  self.bench('query_extra', s, 'query-extra', self.data(p), clone, V, p, f'{self.tdir(pid, s)}/q.json', timed=True)]
                    return steps
                pairs.append(self.pair('C', 'q1-q8' + ('+q12-q23' if extra else ''), pid, r, st, p, 'q8', side_on, source=keep))
            for r in range(1, QR + 1):
                pid = f'C2-{p}-r{r}'
                pairs.append(self.pair('C', 'kinds', pid, r, lambda s, p=p, pid=pid, r=r: [
                    self.bench('kinds', s, 'g6-kinds', kept(s), V, self.cases(p), f'{self.tdir(pid, s)}/kinds.json', '--repeats', str(QN), '--round', str(r),
                               '--oracle', self.oracle('kinds', p), timed=True)], p, 'kinds', side_on, source=keep))
            for r in range(1, QR + 1):
                pid = f'D-{p}-r{r}'
                pairs.append(self.pair('D', 'reads', pid, r, lambda s, p=p, pid=pid, r=r: [
                    self.bench('reads', s, 'g6-reads', kept(s), V, self.cases(p), f'{self.tdir(pid, s)}/reads.json', '--repeats', str(QN),
                               '--export-repeats', '1' if r <= LR else '0', '--oracle', self.oracle('reads', p), timed=True)], p, 'reads', side_on, source=keep))
            for r in range(1, LR + 1):
                pid = f'J-{p}-r{r}'
                def st(s, p=p, pid=pid):
                    clone = self.store(pid, s, 'clone')
                    return [self.clone('clone', kept(s), clone, with_state=False),
                            self.bench('readers', s, 'g6-readers', clone, V, self.cases(p), f'{self.tdir(pid, s)}/readers.json', '--repeats', str(QN),
                                       '--callers', '4', '--oracle', self.oracle('kinds', p), timed=True)]
                pairs.append(self.pair('J', 'reader-states', pid, r, st, p, 'readers', side_on, source=keep))
            groups.append({'group': f'BCDJ-{p}', 'pairs': pairs})
        # E, F, G: live, upserts, restart, import, reload
        efg = []
        small = 'small' if 'small' in c['profiles'] else c['profiles'][0]
        spans_small = c['spans'].get(small, 0)
        st_truth = c['truth'][small]
        for r in range(1, LR + 1):
            pid = f'E1-{small}-r{r}'
            def st(s, pid=pid):
                store = self.store(pid, s)
                return [self.bench('live', s, 'live', self.data(small), store, V, timed=True), self.rest('rest', store), self.digest(s, small, store, pid)] + \
                    ([self.check_query('check', s, small, store, f'{self.tdir(pid, s)}/check.json')] if st_truth else [])
            efg.append(self.pair('E', 'live', pid, r, st, small, 'live', side_on))
        for r in range(1, LR + 1):
            pid = f'E2-upserts-r{r}'
            efg.append(self.pair('E', 'upserts', pid, r, lambda s, pid=pid: [
                self.bench('upserts', s, 'g6-upserts', self.store(pid, s), V, f'{self.tdir(pid, s)}/upserts.json', *c['upserts_args'], '--repeats', str(QN), timed=True)],
                None, 'upserts', side_on))
        for r in range(1, LR + 1):
            pid = f'F1-{small}-r{r}'
            def st(s, pid=pid):
                store = self.store(pid, s)
                return [self.bench('live', s, 'live', self.data(small), store, V, timed=True, env={'MAGPIE_BENCH_REOPEN_AT': str(spans_small)}),
                        self.rest('rest', store), self.digest(s, small, store, pid)] + \
                    ([self.check_query('check', s, small, store, f'{self.tdir(pid, s)}/check.json')] if st_truth else []) + [self.bench('hours', s, 'hours', store)]
            efg.append(self.pair('F', 'restart-live', pid, r, st, small, 'restart', side_on))
            pid = f'F2-{small}-r{r}'
            def st2(s, pid=pid):
                store = self.store(pid, s)
                return [self.bench('ingest', s, 'ingest', self.data(small), store, V, timed=True, env={'MAGPIE_BENCH_REOPEN_AT': str(max(1, spans_small // 2))}),
                        self.rest('rest', store), self.digest(s, small, store, pid)] + \
                    ([self.check_query('check', s, small, store, f'{self.tdir(pid, s)}/check.json')] if st_truth else []) + [self.bench('hours', s, 'hours', store)]
            efg.append(self.pair('F', 'restart-load', pid, r, st2, small, 'restart', side_on))
        # F3 and F4 (G6-LOST-SHARING; G6-D26): the same commands as rows of the constant W, with a small W through
        # the hidden hook. Both sides get it (the off side has no pieces: its W holds nothing). F3: E1's live load of
        # small, a W its working set does not fit in; F4: I1's bigtrace with repeated history (ONE trace of 30,000
        # and of 100,000 spans in one hour, each span its parent's message again and one of its own), a W that the
        # one trace alone outgrows. The premise of each is checked in the report from the on side's counts.
        small_w = lambda w: (lambda s: {'pieces': s == 'on', 'writer_bytes': w})
        for r in range(1, LR + 1):
            pid = f'F3-{small}-r{r}'
            def st3(s, pid=pid):
                store = self.store(pid, s)
                return [self.bench('live', s, 'live', self.data(small), store, V, timed=True, env={'MAGPIE_BENCH_WRITER_BYTES': str(c['f3_writer_bytes'])}),
                        self.rest('rest', store), self.digest(s, small, store, pid)] + \
                    ([self.check_query('check', s, small, store, f'{self.tdir(pid, s)}/check.json')] if st_truth else []) + [self.bench('hours', s, 'hours', store)]
            efg.append(self.pair('F', 'small-cache', pid, r, st3, small, 'small-w', small_w(c['f3_writer_bytes'])))
            pid = f'F4-bigtrace-r{r}'
            def st4(s, pid=pid):
                return [{'id': 'bigtrace', 'timed': True, 'env': {},
                         'argv': [self.bin['magpie-stress'], 'bigtrace', '--workload', 'repeated-history', '--writer-bytes', str(c['f4_writer_bytes']),
                                  '--work-dir', self.store(pid, s, 'work'), '--out', f'{self.tdir(pid, s)}/bigtrace.json', *c['bigtrace_args'], *(['--pieces'] if s == 'on' else [])]}]
            efg.append(self.pair('F', 'trace-over-cache', pid, r, st4, None, 'stress',
                                 lambda s: {'pieces': s == 'on', 'workload': 'repeated-history', 'writer_bytes': c['f4_writer_bytes']}))
        for p in [x for x in ['small', 'real-lmcache'] if x in c['profiles']]:
            for r in range(1, LR + 1):
                pid = f'G1-{p}-r{r}'
                def st(s, p=p, pid=pid):
                    return [{'id': 'import', 'timed': True, 'measure': False, 'ports': True,
                             'argv': ['/bin/sh', str(REPO / 'bench/import/run.sh'), p, '256'],
                             'env': {'PIECES': '1' if s == 'on' else '0', 'FAIR_PREBUILT': '1', 'GATE6_BIN': c['bin_dir'], 'GATE6_DATA': c['data_root'],
                                     'GATE6_WORK': self.store(pid, s, 'import'), 'GATE6_LOGS': f'{self.tdir(pid, s)}/import-logs', 'GATE6_VARIANT': V,
                                     'RESULTS': self.tdir(pid, s)}}]
                efg.append(self.pair('G', 'import-twice', pid, r, st, p, 'import', side_on))
            for r in range(1, LR + 1):
                pid = f'G2-{p}-r{r}'
                efg.append(self.pair('G', 'reimport', pid, r, lambda s, p=p, pid=pid: [
                    self.bench('reimport', s, 'reimport', self.data(p), self.store(pid, s), V, timed=True, env={'MAGPIE_BENCH_DIGEST': '1'})],
                    p, 'reimport', side_on))
        groups.append({'group': 'EFG', 'pairs': efg})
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
            hp.append(self.pair('H', 'scale-canonical', pid, r, st, None, 'scale', side_on))
        for name, extra_args in [('H2-threads8', ['--threads', '8']), ('H3-threads4', ['--threads', '4']), ('H4-interleaved', ['--threads', '4', '--interleave', '64'])]:
            pid = f'{name}-r1'
            def st(s, pid=pid, extra_args=extra_args):
                store, td = self.store(pid, s), self.tdir(pid, s)
                return [scale('run', s, 'run', *sc, *extra_args, '--store', store, '--keep', '--out', f'{td}/run.json'),
                        scale('segments', s, 'segments', '--store', store, '--out', f'{td}/segments.json', timed=False)]
            hp.append(self.pair('H', name.split('-', 1)[1], pid, 1, st, None, 'scale', side_on))
        groups.append({'group': 'H', 'pairs': hp})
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
        groups.append({'group': 'I', 'pairs': ip})
        return groups + (self.plan_default() if self.base else [])

    def plan_default(self):
        """Row K, the default path: what a user gets who never turns pieces on. Pieces off on both sides: the build of
        the base commit (`base-off`) against this build (`off`), in turns, `default_rounds` paired rounds. Only the
        commands the base build has. K1: the load of each data set (the last round is kept for K2). K2: Q1..Q8 on the
        kept load, and for small and heavy in EVERY round the extra load on a clone and Q12..Q23 (the rule needs each
        round). K3: the live load of small. Each store: its Q1..Q8 against the truth (the binary of its side) and its
        export digest against the off store of verify (this build, read-only)."""
        c, groups = self.c, []
        V, KR = c['variant'], c['default_rounds']
        for p in c['profiles']:
            pairs, keep, truth = [], f'K1-{p}-r{KR}', c['truth'][p]
            extra = not p.startswith('real-')
            for r in range(1, KR + 1):
                pid = f'K1-{p}-r{r}'
                def st(s, p=p, pid=pid, r=r, truth=truth):
                    store = self.store(pid, s)
                    steps = [self.bench('ingest', s, 'ingest', self.data(p), store, V, timed=True), self.rest('rest', store), self.digest(s, p, store, pid)]
                    if r != KR and truth:  # the kept round's Q1..Q8 are K2
                        steps.append(self.check_query('check', s, p, store, f'{self.tdir(pid, s)}/check.json'))
                    return steps
                pairs.append(self.pair('K', 'default-load', pid, r, st, p, 'default-load', lambda s: {'pieces': False}, keep=(r == KR), sides=DEFAULT_SIDES))
            kept = lambda s, keep=keep: self.src_store(keep, s)
            for r in range(1, (KR if truth else 0) + 1):  # no truth: no Q1..Q8 (as row C)
                pid = f'K2-{p}-r{r}'
                def st(s, p=p, pid=pid, kept=kept, extra=extra):
                    steps = [self.bench('query', s, 'query', self.data(p), kept(s), V, p, f'{self.tdir(pid, s)}/q.json', timed=True)]
                    if extra:
                        clone = self.store(pid, s, 'clone')
                        steps += [self.clone('clone', kept(s), clone), self.bench('extra', s, 'extra', self.data(p), clone, V, timed=True),
                                  self.bench('query_extra', s, 'query-extra', self.data(p), clone, V, p, f'{self.tdir(pid, s)}/q.json', timed=True)]
                    return steps
                pairs.append(self.pair('K', 'default-q1-q8' + ('+q12-q23' if extra else ''), pid, r, st, p, 'default-q8',
                                       lambda s, extra=extra: {'pieces': False, 'queries': len(Q8) + (len(Q_EXTRA) if extra else 0)}, source=keep, sides=DEFAULT_SIDES))
            groups.append({'group': f'K-{p}', 'pairs': pairs})
        small = 'small' if 'small' in c['profiles'] else c['profiles'][0]
        live = []
        for r in range(1, KR + 1):
            pid = f'K3-{small}-r{r}'
            def st(s, pid=pid):
                store = self.store(pid, s)
                return [self.bench('live', s, 'live', self.data(small), store, V, timed=True), self.rest('rest', store), self.digest(s, small, store, pid)] + \
                    ([self.check_query('check', s, small, store, f'{self.tdir(pid, s)}/check.json')] if c['truth'][small] else [])
            live.append(self.pair('K', 'default-live', pid, r, st, small, 'default-live', lambda s: {'pieces': False}, sides=DEFAULT_SIDES))
        groups.append({'group': 'K-live', 'pairs': live})
        return groups


# Rows of the matrix that cannot run yet, with the specific blocker (docs/gate6/acceptance.md). The report shows them.
BLOCKED = [
    {'row': 'J S3 cold requests', 'stage': 'J', 'blocker': 'needs the real S3 account; not certified by this runner'},
]
NO_BASE = {'row': 'K the default path against the base (G6-DEFAULT)', 'stage': 'K',
           'blocker': 'no base build: prepare with --base-bin-dir and --base-checkout (the binaries of the base commit, built in their own checkout and target folder)'}


# ---------- manifest ----------

def load_manifest(path, check=True):
    path = Path(path)
    m = read_json(path)
    if m.get('schema') != MANIFEST_SCHEMA:
        die(f'{path}: not a gate 6 manifest of this runner ({m.get("schema")}, want {MANIFEST_SCHEMA})')
    side = path.with_name(path.name + '.sha256')
    if not side.exists() or side.read_text().split()[0] != sha256_file(path):
        die(f'{path}: its sha256 is not the one prepare wrote ({side}): the manifest changed', 3)
    if check:
        check_frozen(m)
        tok = Path(m['work']) / TOKEN
        if not tok.is_file() or tok.read_text().strip() != m['run_id']:
            die(f"{m['work']}: not the work folder of run {m['run_id']}", 3)
    return m


def check_frozen(m):
    """Every script the window runs, and every case file, is the one prepare hashed (finding 5)."""
    for f, h in m['runner']['frozen'].items():
        p = REPO / f
        if not p.is_file() or sha256_file(p) != h:
            die(f'{f} changed after prepare: a changed harness is another run (prepare again)', 3)
    for p, rec in m['cases'].items():
        if not Path(rec['path']).is_file() or sha256_file(rec['path']) != rec['sha256']:
            die(f'the case file of {p} changed after prepare ({rec["path"]})', 3)
    for f, path, h in base_frozen(m):
        if not path.is_file() or sha256_file(path) != h:
            die(f'{f} of the base checkout ({path}) changed or is gone after prepare: the base build runs it (keep that checkout for the window)', 3)


def base_frozen(m):
    """(name, path, sha256) of every script the base build of row K runs from its own checkout."""
    base = m.get('base') or {}
    return [(f, Path(base['checkout']) / f, h) for f, h in (base.get('frozen') or {}).items()]


def binary_records(m):
    """(name, record) of every binary of the run: the build of --bin-dir, and the base build of row K."""
    return list(m['binaries'].items()) + [(f'base {b}', rec) for b, rec in ((m.get('base') or {}).get('binaries') or {}).items()]


def check_binaries(m):
    bad = [b for b, rec in binary_records(m) if not Path(rec['path']).is_file() or sha256_file(rec['path']) != rec['sha256']]
    if bad:
        die(f'binaries changed since prepare: {bad} (no build between sides or rounds)', 3)


def input_problems(m, profiles, full=False):
    """Size and mtime_ns (before each pair and side); the full sha256 too with `full` (at the start of verify,
    sentinel and measure, and at their end), always outside every timer."""
    probs = []
    for p in profiles:
        for name, rec in m['inputs'].get(p, {}).items():
            try:
                st = os.stat(rec['path'])
            except OSError:
                probs.append(f'input {p}/{name} is gone')
                continue
            if st.st_size != rec['bytes'] or st.st_mtime_ns != rec['mtime_ns']:
                probs.append(f'input {p}/{name} changed since prepare (size or time)')
            elif full and sha256_file(rec['path']) != rec['sha256']:
                probs.append(f'input {p}/{name} changed since prepare (content)')
    return probs


def check_inputs(m, profiles, full=False):
    probs = input_problems(m, profiles, full)
    if probs:
        die(probs[0], 3)


def stage_end(m, log):
    """The full input check at the end of a stage: an input that changed during it makes the whole run INVALID."""
    probs = input_problems(m, m['config']['profiles'], full=True)
    if probs:
        write_atomic(Path(m['work']) / 'checkpoints' / 'invalid-run.json', {'at': now(), 'problems': probs})
        die(f'{probs[0]}: the whole run is INVALID (checkpoints/invalid-run.json)', 3)


def protocol_of(cfg):
    """A non-dry run that asks for less than the acceptance protocol is diagnostic (finding 9)."""
    dev = []
    if cfg['dry']:
        dev.append('dry run')
    for k in ['load_rounds', 'query_rounds', 'query_repeats', 'per_kind', 'stress_secs']:
        if cfg[k] < PROTOCOL[k]:
            dev.append(f'{k} {cfg[k]} < {PROTOCOL[k]}')
    if cfg['scale_spans'] != PROTOCOL['scale_spans']:
        dev.append(f"scale_spans {cfg['scale_spans']} != {PROTOCOL['scale_spans']}")
    if cfg['max_load'] > PROTOCOL['max_load']:
        dev.append(f"max_load {cfg['max_load']} > {PROTOCOL['max_load']}")
    if cfg['cpu_busy_pct'] > PROTOCOL['cpu_busy_pct']:
        dev.append(f"cpu_busy_pct {cfg['cpu_busy_pct']} > {PROTOCOL['cpu_busy_pct']}")
    if not cfg.get('slots_dir'):
        dev.append('no shared heavy-job slots to hold (slots_dir)')
    if cfg.get('monitor_seconds', 5.0) > PROTOCOL['monitor_seconds']:
        dev.append(f"monitor_seconds {cfg.get('monitor_seconds')} > {PROTOCOL['monitor_seconds']}")
    if cfg['variant'] != PROTOCOL['variant']:
        dev.append(f"variant {cfg['variant']} != {PROTOCOL['variant']}")
    for k in ['f3_writer_bytes', 'f4_writer_bytes']:
        if cfg[k] != PROTOCOL[k]:
            dev.append(f'{k} {cfg[k]} != {PROTOCOL[k]}')
    if sorted(cfg['profiles']) != sorted(PROTOCOL['profiles']):
        dev.append(f"profiles {cfg['profiles']} are not the seven")
    if cfg.get('base_bin_dir'):  # row K is planned (without a base it is a BLOCKED row, not a deviation)
        if cfg['default_rounds'] < PROTOCOL['default_rounds']:
            dev.append(f"default_rounds {cfg['default_rounds']} < {PROTOCOL['default_rounds']}")
        if cfg.get('base_commit') != PROTOCOL['base_commit']:
            dev.append(f"base commit {cfg.get('base_commit')} is not {PROTOCOL['base_commit']}")
        if cfg.get('base_dirty'):
            dev.append('the base checkout has changes that are not committed')
    return {'acceptance': not dev, 'deviations': dev}


def read_binaries(bin_dir, what=''):
    """The four binaries of a build: path, sha256, size. Refuses a missing one and a build with a test feature."""
    bins = {}
    for b in BINARIES:
        p = Path(bin_dir) / b
        if not p.is_file():
            die(f'{p}: missing{what} (build first: cargo build --release -p magpie-bench -p magpie-scale -p magpie-stress -p magpie-server)')
        data = p.read_bytes()
        if TEST_FEATURE_MARK in data:
            die(f'{p} was built with a test feature: timing needs the release build, the runtime option is the only switch')
        bins[b] = {'path': str(p.resolve()), 'sha256': hashlib.sha256(data).hexdigest(), 'bytes': len(data)}
    return bins


def built_from(binary, checkout):
    """True when a bench binary was built from this checkout: the path of bench/magpie there is compiled into it
    (CARGO_MANIFEST_DIR; it is how `query` finds bench/fair-disk.mjs)."""
    data = Path(binary).read_bytes()
    return any((str(Path(root) / 'bench' / 'magpie')).encode() in data for root in {os.path.abspath(checkout), os.path.realpath(checkout)})


def base_of(bin_dir, checkout, bins, repo=None):
    """The base side of row K: the four binaries of the base commit, built in their own checkout (a worktree of the
    base commit) and their own target folder. Refuses the binaries of --bin-dir under another name, a bench binary
    that was not built from the checkout it is said to come from (both builds), and a checkout that is not there."""
    repo = Path(repo or REPO)
    co = Path(checkout).resolve()
    commit, status = git('rev-parse', 'HEAD', repo=co), git('status', '--porcelain', repo=co)
    if not commit or status is None or not (co / 'bench' / 'magpie').is_dir():
        die(f'--base-checkout {co}: not a checkout of this repo (git worktree add --detach <dir> <base commit>)')
    if os.path.realpath(co) == os.path.realpath(repo):
        die(f'--base-checkout {co} is this checkout: the base is another commit, in its own worktree')
    base = read_binaries(bin_dir, ' (the base build of row K)')
    same = [b for b in BINARIES if base[b]['sha256'] == bins[b]['sha256']]
    if same:
        die(f'the base binaries {same} are the binaries of --bin-dir: row K needs the build of the base commit (its own CARGO_TARGET_DIR)')
    if not built_from(base['magpie-bench']['path'], co):
        die(f"{base['magpie-bench']['path']} was not built from {co}: the base binaries must be the build of --base-checkout")
    if built_from(bins['magpie-bench']['path'], co) or not built_from(bins['magpie-bench']['path'], repo):
        die(f"{bins['magpie-bench']['path']} was not built from this checkout ({repo}): row K compares the builds of two checkouts, each from its own")
    frozen = {}
    for f in BASE_FROZEN_FILES:
        if not (co / f).is_file():
            die(f'{co / f}: missing (the base bench binary runs it)')
        frozen[f] = sha256_file(co / f)
    return {'commit': commit, 'dirty': bool(status), 'checkout': str(co), 'binaries': base, 'frozen': frozen}


def cmd_prepare(a):
    if bool(a.base_bin_dir) != bool(a.base_checkout):
        die('--base-bin-dir and --base-checkout go together (row K: the binaries of the base commit and the checkout they were built from)')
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
    for d in ['trials', 'results', 'checkpoints', 'private', 'oracles', 'logs', 'extensions']:
        make_owned(work / d, run_id, work)
    bins = read_binaries(a.bin_dir)
    base = base_of(a.base_bin_dir, a.base_checkout, bins) if a.base_bin_dir else None
    if not base:
        print('gate6: no --base-bin-dir: row K (the default path against the base) is BLOCKED', file=sys.stderr)
    profiles = a.profiles.split(',') if a.profiles else PROFILES
    unknown = [p for p in profiles if p not in PROFILES]
    if unknown:
        die(f'unknown profiles {unknown} (the seven of the gate: {PROFILES})')
    inputs, spans, truth = {}, {}, {}
    for p in profiles:
        d = Path(a.data_root) / p
        # A real data set may come without a truth (real-swe-smith-full-history has spans.ndjson only): its Q1..Q8
        # are then BLOCKED (a row of the report), and its other rows are checked by parity with its off store.
        truth[p] = (d / 'truth.json').is_file() or not p.startswith('real-')
        if not truth[p]:
            print(f'gate6: {p}: no truth.json: its Q1..Q8 row is BLOCKED until a truth is made', file=sys.stderr)
        need = (INPUTS[:3] if truth[p] else INPUTS[:1]) + ([] if p.startswith('real-') else INPUTS[3:])
        inputs[p] = {}
        for name in need:
            f = d / name
            if not f.is_file():
                die(f'{f}: missing. Make the inputs before prepare (bench/gen.mjs, bench/real/, bench/q4-ref.mjs, bench/extra.mjs)')
            h, lines = sha256_file(f, with_lines=True)
            st = f.stat()
            inputs[p][name] = {'path': str(f.resolve()), 'sha256': h, 'bytes': st.st_size, 'lines': lines, 'mtime_ns': st.st_mtime_ns}
        spans[p] = inputs[p]['spans.ndjson']['lines']
    dry = a.dry
    home_slots = Path.home() / 'magpie-work-notes' / 'slots'
    slots_dir = None if a.slots_dir == 'none' else (a.slots_dir or (str(home_slots) if home_slots.is_dir() else None))
    cfg = {'bin_dir': str(Path(a.bin_dir).resolve()), 'data_root': str(Path(a.data_root).resolve()), 'variant': a.variant, 'profiles': profiles,
           'load_rounds': a.load_rounds, 'query_rounds': a.query_rounds, 'query_repeats': a.query_repeats, 'seed': a.seed, 'spans': spans, 'truth': truth,
           'scale_spans': a.scale_spans, 'scale_min_free_gb': 1 if dry else 25, 'scale_conc_secs': 2 if dry else 20, 'stress_secs': a.stress_secs,
           'bigtrace_args': ['--sizes', '300,1000', '--span-mb', '1'] if dry else [],
           'upserts_args': ['--traces', '64', '--children', '3', '--stream', '64'] if dry else ['--traces', '2000', '--children', '6', '--stream', '2000'],
           'per_kind': a.per_kind, 'max_load': a.max_load, 'cpu_busy_pct': a.cpu_busy_pct, 'step_cap_seconds': a.step_cap_seconds, 'dry': dry,
           'slot': None if a.slot == 'none' else (a.slot or default_slot()), 'slots_dir': slots_dir, 'monitor_seconds': a.monitor_seconds,
           'default_rounds': a.default_rounds, 'base_bin_dir': str(Path(a.base_bin_dir).resolve()) if base else None,
           'base_commit': base['commit'] if base else None, 'base_dirty': base['dirty'] if base else None,
           'f3_writer_bytes': a.f3_writer_bytes, 'f4_writer_bytes': a.f4_writer_bytes,
           'recorder_profiles': [x for x in PROTOCOL['recorder_profiles'] if x in profiles] or profiles[:1]}
    # The case files: made here, outside quiet time, from the hashed inputs (private: words and ids of the data).
    cases = {}
    for p in profiles:
        out = work / 'private' / f'cases-{p}.json'
        rec = run_step({'id': f'cases-{p}', 'argv': [bins['magpie-bench']['path'], 'g6-cases', str(Path(a.data_root) / p), str(out), '--seed', str(a.seed), '--per-kind', str(a.per_kind)],
                        'env': {}, 'measure': False}, work / 'logs', 7200, cfg['slot'])
        if rec['code'] != 'OK':
            die(f'g6-cases {p} failed ({rec["code"]}): {work}/logs/cases-{p}.err')
        cases[p] = {'path': str(out), 'sha256': sha256_file(out), 'per_kind': read_json(out)['cases_per_kind']}
    m = build_manifest(run_id, work, cfg, bins, inputs, cases, base)
    mp = Path(a.manifest)
    if not inside(mp.parent, work):
        die('--manifest must be inside --work')
    write_atomic(mp, m)
    mp.chmod(0o444)
    write_atomic(mp.with_name(mp.name + '.sha256'), sha256_file(mp) + '  ' + mp.name + '\n')
    n = sum(len(g['pairs']) for g in m['groups'])
    print(json.dumps({'manifest': str(mp), 'run_id': run_id, 'pairs': n, 'profiles': profiles, 'need_bytes': m['need_bytes'], 'dry': dry, 'protocol': m['protocol']}))


def build_manifest(run_id, work, cfg, bins, inputs, cases, base=None):
    """The manifest (bench/gate6/manifest.schema.json): the plan with every exact command, and what it rests on.
    `base`: the base build of row K (`base_of`), or None: row K is then a blocked row."""
    dry, profiles = cfg['dry'], cfg['profiles']
    groups = Planner(cfg, work, run_id).plan()
    raws = [inputs[p]['spans.ndjson']['bytes'] for p in profiles]
    # Disk: the kept loads of every data set on both sides stay until `cleanup` (a store is under its raw bytes; row K
    # keeps its own two per data set), plus one data set's stores in flight, the 10 M scale stores and clones, and a
    # reserve.
    need = int((4 if base else 2) * sum(raws) + 2 * max(raws, default=0) + (0 if dry else 2 * 1.5 * cfg['scale_spans'] * 1000) + (2 if dry else 25) * (1 << 30))
    blocked = list(BLOCKED) + [{'row': f'C1 Q1-Q8 on {p}', 'stage': 'C', 'blocker': f'no truth.json for {p}: make its truth before prepare (acceptance G6-D13)'}
                               for p in profiles if not cfg['truth'][p]] + ([] if base else [NO_BASE])
    frozen = {f: sha256_file(REPO / f) for f in FROZEN_FILES}
    return {'schema': MANIFEST_SCHEMA, 'run_id': run_id, 'created_at': now(), 'work': str(work), 'dry': dry, 'protocol': protocol_of(cfg),
            'git': {'commit': git('rev-parse', 'HEAD'), 'dirty': bool(git('status', '--porcelain'))},
            'host': {'os': tool('uname', '-a'), 'cpus': os.cpu_count(), 'memsize': tool('sysctl', '-n', 'hw.memsize'), 'power': (tool('pmset', '-g', 'batt') or '').splitlines()[:1]},
            'tools': {'rustc': tool('rustc', '--version'), 'cargo': tool('cargo', '--version'), 'node': tool('node', '--version'), 'python': sys.version.split()[0],
                      'sdkroot': os.environ.get('SDKROOT'), 'cargo_lock_sha256': sha256_file(REPO / 'Cargo.lock')},
            'runner': {'frozen': frozen, 'run_py_sha256': frozen['bench/gate6/run.py'], 'bench_sha256': {f: sha256_file(REPO / f) for f in [
                'bench/magpie/src/main.rs', 'bench/magpie/src/gate6.rs', 'bench/scale/src/main.rs', 'stress/src/main.rs']}},
            'rules': {'sha256': frozen['bench/gate6/rules.json'], 'frozen': read_json(HERE / 'rules.json')},
            'config': cfg, 'binaries': bins, 'base': base, 'inputs': inputs, 'cases': cases, 'need_bytes': need, 'groups': groups, 'blocked': blocked,
            'order': 'sentinel (A) -> per data set: loads (B), Q1-Q8 (+Q12-Q23) and kinds (C), reads (D), reader states (J) -> live, upserts, restart (E, F), import and reload (G) -> scale (H) -> bigtrace and stress (I) -> the default path against the base, pieces off on both sides (K): per data set its loads and Q1-Q8 (+Q12-Q23), then the live load'}


# ---------- attempts, pointers, checkpoints ----------

def pdir(m, pid):
    return Path(m['work']) / 'trials' / pid


def pointer_path(m, pid):
    return Path(m['work']) / 'checkpoints' / f'{pid}.json'


def load_pointer(m, pid):
    """The last complete attempt of a pair, or None. The attempt record must have the sha256 the pointer names, and
    each kept result file the sha256 the record names; otherwise the pair is INVALID (`invalid` in the answer)."""
    pp = pointer_path(m, pid)
    if not pp.is_file():
        return None
    ptr = read_json(pp)
    rec_p = Path(m['work']) / 'checkpoints' / pid / f"{ptr['attempt']}.json"
    if not rec_p.is_file() or sha256_file(rec_p) != ptr['sha256']:
        return {'invalid': 'ATTEMPT_RECORD_CHANGED', 'attempt': ptr['attempt'], 'ok': False}
    rec = read_json(rec_p)
    for rel, h in rec.get('files', {}).items():
        f = Path(m['work']) / rel
        if not f.is_file() or sha256_file(f) != h:
            return {**rec, 'invalid': f'RESULT_FILE_CHANGED {rel}', 'ok': False}
    return rec


def current(m, pair, pointers=None):
    """The valid complete attempt of a pair: its pointer, ok, and (for a pair that read another pair's store) made
    from the source's current attempt. None: not done (never run, failed, invalid, or stale)."""
    get = (lambda pid: pointers.get(pid)) if pointers is not None else (lambda pid: load_pointer(m, pid))
    rec = get(pair['pair_id'])
    if not rec or not rec.get('ok') or rec.get('invalid'):
        return None
    if pair.get('source'):
        src = get(pair['source'])
        if not src or not src.get('ok') or src.get('invalid') or src['attempt'] != (rec.get('source') or {}).get('attempt'):
            return None
    return rec


def next_attempt(m, pid):
    """A new attempt number: after every attempt folder and every attempt record of the pair (never reused)."""
    seen = [0]
    for d in [pdir(m, pid), Path(m['work']) / 'checkpoints' / pid]:
        if d.is_dir():
            seen += [int(x) for x in re.findall(r'^a(\d+)(?:\.json)?$', '\n'.join(p.name for p in d.iterdir()), re.M)]
    return f'a{max(seen) + 1}'


def subst(v, att, src):
    if isinstance(v, str):
        return v.replace(ATT, att).replace(SRC, src or 'NO-SOURCE')
    if isinstance(v, list):
        return [subst(x, att, src) for x in v]
    if isinstance(v, dict):
        return {k: subst(x, att, src) for k, x in v.items()}
    return v


# ---------- checks of a side and of a pair ----------

def oracle_export(m, p):
    f = Path(m['work']) / 'oracles' / f'reads-{p}.json'
    if not f.is_file():
        return None
    return next((r['answer'] for r in read_json(f).get('results', []) if r['key'] == 'export'), None)


def expect_check(m, pair, side, recs, td):
    """The runtime option and validity checks of one side, from its own files. Returns a list of problems."""
    td = Path(td)
    want = pair['trials'][side]['expect']
    kind, problems = pair['kind'], []
    want_pieces = want.get('pieces')
    prof = pair['profile']

    def jf(name):
        for p in [td / name, td / 'stores' / name]:
            if p.is_file():
                return read_json(p)
        return None

    def need(cond, code):
        if not cond:
            problems.append(code)

    if kind in ('load', 'sentinel', 'live', 'restart', 'small-w', 'default-load', 'default-live'):
        s = jf('store.ingest.json')
        need(s is not None, 'NO_STATE_FILE')
        if s:
            need(s.get('pieces') == want_pieces, 'PIECES_OPTION_MISMATCH')
            # the hidden W of rows F3 and F4 (G6-D26): set where the plan says, read back from the store's own
            # ledger; nowhere else (the base build of row K writes neither field)
            wb = want.get('writer_bytes')
            need(s.get('writer_bytes') == wb, 'WRITER_BYTES_MISMATCH')
            if wb is not None:
                need(((s.get('budget') or {}).get('w') or {}).get('limit') == wb, 'WRITER_BYTES_MISMATCH_ledger')
            # the base build of row K does not write the field (prepare refused a binary with a test feature)
            need(s.get('pieces_default_build') is False or (side == BASE and 'pieces_default_build' not in s), 'TEST_FEATURE_BUILD')
            need(isinstance(s.get('snap'), dict) and s['snap'].get('complete') is True, 'NO_COMPLETE_AT_REST_SNAPSHOT')
            if kind in ('load', 'sentinel', 'default-load'):
                need(s.get('spans') == m['config']['spans'].get(prof), 'SPAN_COUNT')
        # the logical check of every measured store (finding 2): its export is the off store's of verify
        d = jf('digest.json')
        need(d is not None and d.get('status') == 'ok' and d.get('pieces') == want_pieces, 'WRONG_ANSWER_digest.json')
    for name in ['kinds.json', 'reads.json', 'readers.json', 'upserts.json']:
        v = jf(name)
        if v is not None:
            need(v.get('status') == 'ok', f'WRONG_ANSWER_{name}')
            need(v.get('pieces') == want_pieces, f'PIECES_OPTION_MISMATCH_{name}')
            need(v.get('pieces_default_build') is False, 'TEST_FEATURE_BUILD')
            if name != 'upserts.json':
                need(v.get('cases_sha256') == m['cases'][prof]['sha256'], f'CASES_CHANGED_{name}')
    need(kind not in ('kinds', 'sentinel') or jf('kinds.json') is not None, 'NO_KINDS_RESULT')
    v = jf('kinds.json')
    if v is not None:
        # the sums of agg_model are asked for (review of 74856ba, finding 4): its answer names its metrics
        aggs = [r for r in v.get('results', []) if r.get('kind') == 'agg_model' and 'rows_sha256' in (r.get('answer') or {})]
        need(all((r['answer'].get('metrics') or []) for r in aggs), 'AGG_WITHOUT_SUMS')
    u = jf('upserts.json')
    if kind == 'upserts' and u is not None:
        # every session family has its synthetic cases, each checked (review of 74856ba, finding 3)
        for fam in SESSION_KINDS:
            rs = [r for r in u.get('results', []) if r.get('kind') == fam]
            need(bool(rs) and all(r.get('ok') is True for r in rs), f'SESSION_FAMILY_MISSING_{fam}')
    need(kind != 'reads' or jf('reads.json') is not None, 'NO_READS_RESULT')
    need(kind != 'upserts' or jf('upserts.json') is not None, 'NO_UPSERTS_RESULT')
    if kind == 'readers':
        v = jf('readers.json')
        need(v is not None, 'NO_READERS_RESULT')
        if v:
            # every concurrent call was checked (finding 1): one record per caller mode and case, each ok
            for mode in ['callers_one', 'callers_many']:
                rs = [r for r in v.get('results', []) if r.get('state') == mode]
                need(bool(rs) and all(r.get('ok') is True and r.get('calls', 0) > 0 and r.get('wrong_or_error') == 0 for r in rs), f'UNCHECKED_CONCURRENT_CALLS_{mode}')
            # the first call after a merge (G6-D25): the purge wrote a segment again and the reader met it, and
            # each first call is the writer's answer
            rs = [r for r in v.get('results', []) if str(r.get('key', '')).startswith('first_after_merge/')]
            merged = [r for r in rs if r['key'] == 'first_after_merge/merged']
            calls = [r for r in rs if r['key'] != 'first_after_merge/merged']
            need(len(merged) == 1 and merged[0].get('ok') is True and bool(calls) and all(r.get('ok') is True for r in calls), 'UNCHECKED_MERGE')
    if kind in ('q8', 'default-q8'):
        q = jf('q.json')
        need(q is not None, 'NO_QUERY_RESULT')
        if q:
            need(q.get('pieces') == want_pieces, 'PIECES_OPTION_MISMATCH')
            # row K names its count: Q1..Q8, and Q12..Q23 too in every round of small and heavy
            need(all(x.get('ok') is True for x in q.get('queries', {}).values()) and len(q.get('queries', {})) >= want.get('queries', 8), 'WRONG_ANSWER_Q')
            if 'extra' in q:  # the extra load of Q12..Q23 ran with the same option
                need(q['extra'].get('pieces') == want_pieces, 'PIECES_OPTION_MISMATCH_extra')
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
        if v:
            # each pass: its export as a digest, equal to the export of the off store of verify (finding 2)
            ref = oracle_export(m, prof)
            passes = v.get('passes') or []
            need(len(passes) == 2 and ref is not None and all((x.get('export_digest') or {}).get('multiset') == ref.get('multiset') and
                                                             (x.get('export_digest') or {}).get('lines') == ref.get('lines') for x in passes), 'WRONG_ANSWER_REIMPORT')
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
            # the hidden W of row F4 (G6-D26): set where the plan says, read back from the ledger of every write
            wb = want.get('writer_bytes')
            need(v.get('writer_bytes') == wb, 'WRITER_BYTES_MISMATCH')
            if wb is not None:
                leds = [(t.get('write') or {}).get('budget') for t in v.get('traces') or []]
                need(bool(leds) and all(((x or {}).get('w') or {}).get('limit') == wb for x in leds), 'WRITER_BYTES_MISMATCH_ledger')
    for r in recs:
        need(r['code'] == 'OK', f"STEP_{r['id']}_{r['code']}")
        if r.get('machine_problems') and not m['dry']:
            problems.append(f"MACHINE_NOT_QUIET_{r['id']}")
    return problems


def cross_check(m, pair, side_dirs):
    """Answers that must be the same on both sides of a pair (the off side is the other's oracle): after a mutation
    of the reader states, and the upserts' export and synthetic sessions."""
    name = {'readers': 'readers.json', 'upserts': 'upserts.json'}.get(pair['kind'])
    if not name:
        return []
    files = {s: Path(side_dirs[s]) / name for s in SIDES}
    if not all(f.is_file() for f in files.values()):
        return [f'OFF_ON_DIFFER_{name}: a side has no file']
    ans = {s: {r['key']: r.get('answer') for r in read_json(files[s]).get('results', []) if r['key'].startswith(('first_after_refresh', 'first_after_merge', 'upserts', 'session'))} for s in SIDES}
    if ans['off'] != ans['on']:
        diff = sorted(k for k in set(ans['off']) | set(ans['on']) if ans['off'].get(k) != ans['on'].get(k))
        return [f'OFF_ON_DIFFER_{name}: {diff[:5]}']
    return []


# ---------- running pairs ----------

# A pair's problems that are about the answers or the machine stop the window at once (never --keep-going).
VALIDITY = ('WRONG_ANSWER', 'PIECES_OPTION', 'TEST_FEATURE', 'SPAN_COUNT', 'WORKLOAD', 'MACHINE_NOT_QUIET', 'CASES_CHANGED', 'OFF_ON_DIFFER',
            'UNCHECKED_CONCURRENT', 'NO_COMPLETE_AT_REST', 'HARNESS_CHANGED', 'INPUT_CHANGED', 'SESSION_FAMILY', 'AGG_WITHOUT_SUMS', 'DEFAULT_PATH',
            'WRITER_BYTES', 'UNCHECKED_MERGE')


def sides_of(pair):
    """The two sides of a pair: off and on, or for row K the base build and this build (both with pieces off)."""
    return pair.get('sides') or SIDES


def default_problems(m, pair):
    """Row K before a side runs: the plan of the pair must say the base build for `base-off` and this build for `off`
    (the export digest: this build on both; the base has no such command), pieces off in every step, and only the
    commands the base build has. Anything else is refused: the pair fails with no step run, and the window stops."""
    if pair.get('stage') != 'K':
        return []
    base = (((m.get('base') or {}).get('binaries') or {}).get('magpie-bench') or {}).get('path')
    own = (m['binaries'].get('magpie-bench') or {}).get('path')
    if not base or not own or base == own:
        return ['DEFAULT_PATH_NO_BASE: the manifest has no base build of its own']
    probs = []
    if sorted(pair['trials']) != sorted(DEFAULT_SIDES) or sorted(sides_of(pair)) != sorted(DEFAULT_SIDES):
        probs.append(f"DEFAULT_PATH_SIDES: {sorted(pair['trials'])}, not {DEFAULT_SIDES}")
    for side, t in pair['trials'].items():
        for st in t['steps']:
            argv, env, where = st['argv'], st.get('env', {}), f"{side}/{st['id']}"
            if '--pieces' in argv or str(env.get('PIECES', '0')) != '0':
                probs.append(f'DEFAULT_PATH_PIECES_ON {where}')
            if argv[0] in ('node', '/bin/sh'):  # the at-rest snapshot and the clone: no store is opened
                continue
            if argv[0] != (own if side != BASE or st['id'] == 'digest' else base):
                probs.append(f'DEFAULT_PATH_WRONG_BINARY {where}')
            if env.get('MAGPIE_BENCH_PIECES') != '0':
                probs.append(f'DEFAULT_PATH_PIECES_ON {where}')
            if st['id'] != 'digest' and (len(argv) < 2 or argv[1] not in DEFAULT_COMMANDS):
                probs.append(f'DEFAULT_PATH_COMMAND {where}')
    return probs


def keep_results(td, dst):
    """The result files of a side (its JSON and hours.out, and the JSON state files of its stores), copied before
    its stores go. Never stdout/stderr of other steps here (a real-* step's error text can quote data: those stay in
    the trial folder) and never a store."""
    dst.mkdir(parents=True)
    kept = []
    for src in [Path(td), Path(td) / 'stores']:
        if not src.is_dir():
            continue
        for f in sorted(src.iterdir()):
            if f.is_file() and not f.is_symlink() and (f.suffix == '.json' or f.name == 'hours.out'):
                shutil.copy2(f, dst / f.name)
                kept.append(f.name)
    return kept


def harness_problems(m, profile=None):
    """The identity of what a side runs (review of 74856ba, finding 6), checked before each side and before the record
    of a pair is published: the binaries, every script of the window, the case files, and the inputs of the pair's
    data set (size and mtime_ns; their content at each stage start and end). A problem marks the pair failed."""
    probs = []
    for b, rec in binary_records(m):
        if not Path(rec['path']).is_file() or sha256_file(rec['path']) != rec['sha256']:
            probs.append(f'HARNESS_CHANGED binary {b}')
    for f, h in m['runner']['frozen'].items():
        if not (REPO / f).is_file() or sha256_file(REPO / f) != h:
            probs.append(f'HARNESS_CHANGED {f}')
    for f, path, h in base_frozen(m):
        if not path.is_file() or sha256_file(path) != h:
            probs.append(f'HARNESS_CHANGED {f} of the base checkout')
    for p, rec in m['cases'].items():
        if not Path(rec['path']).is_file() or sha256_file(rec['path']) != rec['sha256']:
            probs.append(f'HARNESS_CHANGED cases of {p}')
    for name, rec in (m.get('inputs', {}).get(profile, {}) if profile else {}).items():
        try:
            st = os.stat(rec['path'])
            changed = st.st_size != rec['bytes'] or st.st_mtime_ns != rec['mtime_ns']
        except OSError:
            changed = True
        if changed:
            probs.append(f'INPUT_CHANGED {profile}/{name}')
    return probs


def run_pair(m, pair, cap, log, watch=None, pointers=None):
    run_id, work = m['run_id'], m['work']
    pid = pair['pair_id']
    src_att = None
    if pair.get('source'):
        src = current(m, {'pair_id': pair['source']}, pointers)
        if not src:
            die(f"{pid} reads the store of {pair['source']}, which has no valid complete attempt: run it first", 2)
        src_att = src['attempt']
        for s in sides_of(pair):
            sp = Path(work) / 'trials' / pair['source'] / src_att / s / 'stores' / 'store'
            if not sp.is_dir():
                die(f"{pid}: the kept store of {pair['source']} ({sp}) is gone (cleanup ran?): this pair cannot run again in this run", 2)
    if not pdir(m, pid).exists():
        make_owned(pdir(m, pid), run_id, work)
    att = next_attempt(m, pid)
    adir = make_owned(pdir(m, pid) / att, run_id, work)
    mp = Path(work) / 'manifest.json'
    out = {'pair_id': pid, 'attempt': att, 'stage': pair['stage'], 'row': pair['row'], 'profile': pair['profile'], 'round': pair['round'],
           'order': pair['order'], 'source': {'pair': pair['source'], 'attempt': src_att} if pair.get('source') else None,
           'manifest_sha256': sha256_file(mp) if mp.is_file() else None, 'started_at': now(), 'sides': {}}
    side_dirs = {}
    for side in pair['order']:
        t = pair['trials'][side]
        td = adir / side
        td.mkdir()
        make_owned(td / 'stores', run_id, work)
        side_dirs[side] = td
        recs = []
        changed = harness_problems(m, pair['profile']) + default_problems(m, pair)
        if changed:
            out['sides'][side] = {'steps': [], 'problems': changed, 'ok': False}
            break
        if out['sides'] and watch and not m['dry']:
            between = watch.now()
            if between:
                out['sides'][side] = {'steps': [], 'problems': [f'MACHINE_NOT_QUIET_between_sides: {between[:3]}'], 'ok': False}
                break
        for step in t['steps']:
            step = subst(step, att, src_att)
            if step.get('ports'):
                step = {**step, 'env': {**step['env'], 'GATE6_HTTP_PORT': str(free_port()), 'GATE6_GRPC_PORT': str(free_port())}}
            if step.get('env', {}).get('GATE6_LOGS'):
                Path(step['env']['GATE6_LOGS']).mkdir(exist_ok=True)
            rec = run_step(step, td, cap, m['config'].get('slot') if m['dry'] else None, watch if step.get('timed') else None,
                           m['config'].get('monitor_seconds', 5))
            recs.append(rec)
            log(f"{pid} {att} {side} {step['id']}: {rec['code']} {rec.get('real_seconds') or rec['wall_seconds_outer']} s"
                + (f" machine: {rec['machine_problems'][:2]}" if rec['machine_problems'] else ''))
            if rec['code'] != 'OK':
                break
        problems = expect_check(m, pair, side, recs, td)
        kept = keep_results(td, Path(work) / 'results' / pid / att / side)
        out['sides'][side] = {'steps': recs, 'problems': problems, 'ok': not problems, 'kept_files': kept}
        if problems:
            break
    if len(out['sides']) == 2 and all(s['ok'] for s in out['sides'].values()):
        # the same harness and inputs at the end as at the start of each side: else the pair is not published as valid
        cross = cross_check(m, pair, side_dirs) + harness_problems(m, pair['profile'])
        if cross:
            out['sides'][pair['order'][-1]]['problems'] += cross
            out['sides'][pair['order'][-1]]['ok'] = False
    out['finished_at'] = now()
    out['ok'] = len(out['sides']) == 2 and all(s['ok'] for s in out['sides'].values())
    out['files'] = {}
    rbase = Path(work) / 'results' / pid / att
    if rbase.is_dir():
        for f in sorted(rbase.rglob('*')):
            if f.is_file():
                out['files'][str(f.relative_to(work))] = sha256_file(f)
    # The record first (atomic), then the pointer (atomic): an interruption between them leaves the old pointer.
    cdir = Path(work) / 'checkpoints' / pid
    cdir.mkdir(exist_ok=True)
    rec_p = cdir / f'{att}.json'
    write_atomic(rec_p, out)
    publish_pointer(m, pid, att, rec_p)
    # Stores go after their pair, but the kept loads of B (read by C, D, J; removed by `cleanup`).
    if not pair.get('keep_stores'):
        for side in side_dirs.values():
            rm_owned(side / 'stores', run_id, work)
    return out


def publish_pointer(m, pid, att, rec_p):
    write_atomic(pointer_path(m, pid), {'attempt': att, 'sha256': sha256_file(rec_p), 'at': now()})


def load_extensions(m):
    """The extension files in order, each checked against the append-only log of their sha256."""
    edir = Path(m['work']) / 'extensions'
    logf = edir / 'log.txt'
    if not logf.is_file():
        return []
    out = []
    for line in logf.read_text().splitlines():
        name, h = line.split()
        f = edir / name
        if not f.is_file() or sha256_file(f) != h:
            die(f'extension {name} changed after it was written', 3)
        out.append(read_json(f))
    return out


def all_pairs(m):
    return [p for g in m['groups'] for p in g['pairs']] + [p for e in load_extensions(m) for p in e['pairs']]


def run_groups(m, group_names, args, log, probe=None):
    cap = m['config']['step_cap_seconds']
    watch = Watch(m, probe)
    groups = [g for g in m['groups'] if g['group'] in group_names]
    for name, of_k in [('X', False), ('K-X', True)]:  # the added rounds; those of row K apart (they need no sentinel)
        if name in group_names:
            groups += [{'group': name, 'pairs': [p for p in e['pairs'] if (p['stage'] == 'K') == of_k]} for e in load_extensions(m)]
    for g in groups:
        for pair in g['pairs']:
            if current(m, pair):
                continue
            check_binaries(m)
            check_frozen(m)
            if pair['profile']:
                check_inputs(m, [pair['profile']])
            problems = watch.now()
            if problems and not m['dry']:
                write_atomic(Path(m['work']) / 'logs' / f"machine-stop-{int(time.time())}.json", {'before': pair['pair_id'], 'problems': problems})
                die(f"the machine is not quiet any more before {pair['pair_id']}: {problems[:5]}", 4)
            res = run_pair(m, pair, cap, log, watch)
            if not res['ok']:
                codes = {s: v['problems'] for s, v in res['sides'].items()}
                validity = any(c.startswith(VALIDITY) for v in codes.values() for c in v)
                log(f"{pair['pair_id']} {res['attempt']}: FAILED {codes}")
                if validity or not args.keep_going:
                    die(f"{pair['pair_id']} failed: {codes} (checkpoint {pointer_path(m, pair['pair_id'])}); fix it, then run again (complete pairs are kept)", 1)


def stage_start(a, stages):
    m = load_manifest(a.manifest)
    check_binaries(m)
    check_inputs(m, m['config']['profiles'], full=True)
    ok, rec = preflight(m['work'], m['need_bytes'], m['config']['max_load'], cpu_limit=m['config']['cpu_busy_pct'])
    write_atomic(Path(m['work']) / 'logs' / f"preflight-{'-'.join(stages)}-{int(time.time())}.json", rec)
    if not ok:
        msg = '; '.join(p['code'] + ': ' + p['detail'] for p in rec['problems'])
        if not m['dry']:
            die(f'pre-flight refused: {msg}', 4)
        print(f'gate6: DRY RUN: pre-flight problems ignored ({msg[:400]}); nothing of this run is a result', file=sys.stderr)
    if not m['dry'] and m['config'].get('slots_dir'):
        slots = Slots(m['config']['slots_dir'])
        why = slots.acquire()
        if why:
            die(f'pre-flight refused: {why} (nothing may run in the window)', 4)
        atexit.register(slots.release)
        WINDOW_SLOTS[0] = slots
    logf = open(Path(m['work']) / 'logs' / 'run.log', 'a')

    def log(s):
        line = f'{now()} {s}'
        print(line, flush=True)
        logf.write(line + '\n')
        logf.flush()
    return m, log


# ---------- the sentinel decision (finding 8) ----------

def rule_line(m, rid):
    r = next((r for r in m['rules']['frozen']['rules'] if r['id'] == rid), None)
    return r.get('line') if r else None


def kind_line(m, kind):
    """The line of a kind from the frozen rules: a word search, a trace-id phrase, a user-id phrase, any other kind."""
    if kind in WORD_KINDS:
        return rule_line(m, 'G6-WORD')
    if kind in TRACE_PHRASE_KINDS:
        return rule_line(m, 'G6-TRACE-PHRASE')
    if kind in USER_PHRASE_KINDS:
        return rule_line(m, 'G6-USER-PHRASE')
    return rule_line(m, 'G6-KIND3')


def kind_sums(m, pid, side, att, kind, mode):
    """The sum over a kind's cases of the median of their warm runs, in one mode, of one side of one attempt."""
    f = Path(m['work']) / 'results' / pid / att / side / 'kinds.json'
    if not f.is_file():
        return None
    meds = [med(r['warm_ms']) for r in read_json(f)['results'] if r['kind'] == kind and r['key'].endswith('/' + mode)]
    return sum(meds) if meds and None not in meds else None


def sentinel_decision(m):
    rows, losses = [], []
    for pair in m['groups'][0]['pairs']:
        rec = current(m, pair)
        if not rec:
            losses.append(f"{pair['pair_id']}: not complete or not valid")
            continue
        att, prof = rec['attempt'], pair['profile']
        for kind in SENTINEL_KINDS:
            for mode in ['count', 'newest50', 'threaded_count']:
                off, on = kind_sums(m, pair['pair_id'], 'off', att, kind, mode), kind_sums(m, pair['pair_id'], 'on', att, kind, mode)
                r, line = ratio(on, off), kind_line(m, kind)
                rows.append({'profile': prof, 'kind': kind, 'mode': mode, 'off': off, 'on': on, 'ratio': r, 'line': line})
                if r is None:
                    losses.append(f'{prof} {kind} {mode}: no time (no case?)')
                elif r > line:
                    losses.append(f'{prof} {kind} {mode}: {r:.2f} > {line}')
        state = {s: read_json(Path(m['work']) / 'results' / pair['pair_id'] / att / s / 'store.ingest.json') for s in SIDES}
        steps = {s: next((x for x in rec['sides'][s]['steps'] if x['id'] == 'ingest'), {}) for s in SIDES}
        for what, off, on, line in [
                ('load seconds', state['off'].get('ingest_seconds'), state['on'].get('ingest_seconds'), rule_line(m, 'G6-WILDCHAT-LOAD') if prof == 'real-wildchat' else None),
                ('load peak', steps['off'].get('peak_memory_footprint_bytes'), steps['on'].get('peak_memory_footprint_bytes'), rule_line(m, 'G6-LOAD-PEAK'))]:
            r = ratio(on, off)
            rows.append({'profile': prof, 'kind': what, 'mode': '-', 'off': off, 'on': on, 'ratio': r, 'line': line})
            if line is not None and (r is None or r > line):
                losses.append(f'{prof} {what}: {r} > {line}')
    return {'at': now(), 'pass': not losses, 'losses': losses, 'rows': rows,
            'note': 'one round: a guide to stop before the long window, never a pass of a rule (acceptance row A)'}


def need_oracles(m, profiles):
    v = Path(m['work']) / 'oracles' / 'verify.json'
    if not v.exists():
        die('no oracles: run `verify` first (outside quiet time)', 2)
    done = read_json(v)
    missing = [p for p in profiles if done.get('profiles', {}).get(p, {}).get('ok') is not True]
    if missing:
        die(f'verify did not pass for {missing}', 2)
    for p in profiles:
        for what in ['kinds', 'reads', 'walk']:
            f = Path(m['work']) / 'oracles' / f'{what}-{p}.json'
            if sha256_file(f) != done['profiles'][p][f'{what}_sha256']:
                die(f'{f} changed after verify', 3)


def cmd_sentinel(a):
    m, log = stage_start(a, ['A'])
    need_oracles(m, [p for p in SENTINEL_PROFILES if p in m['config']['profiles']])
    run_groups(m, ['A'], a, log)
    stage_end(m, log)
    d = sentinel_decision(m)
    write_atomic(Path(m['work']) / 'checkpoints' / 'sentinel.json', d)  # a record only: measure and report compute it again
    log(f"sentinel: {'PASS' if d['pass'] else 'LOSSES'} {d['losses'][:10]}")
    print(json.dumps({'sentinel': 'pass' if d['pass'] else 'losses', 'losses': d['losses']}))
    if not d['pass']:
        sys.exit(5)


def sentinel_gate(m, a, log):
    """Rows B..J need a passed sentinel (row A, pieces on against off)."""
    # The decision is computed again from the current, verified attempts of row A (review of 74856ba, finding 2): a
    # saved file is never trusted; a changed, missing or stale sentinel attempt is a loss.
    sent = sentinel_decision(m)
    if not sent.get('pass'):
        if not a.after_sentinel_loss:
            die(f"no passed sentinel ({sent['losses'][:3]}): run `sentinel` first; after a loss, fix it (or run with --after-sentinel-loss: the run is then DIAGNOSTIC)", 5)
        write_atomic(Path(m['work']) / 'checkpoints' / 'override.json', {'after_sentinel_loss': True, 'at': now(), 'sentinel': sent})
        log('measure after a sentinel loss: DIAGNOSTIC (no acceptance verdicts)')


def cmd_measure(a):
    m, log = stage_start(a, ['measure'])
    need_oracles(m, m['config']['profiles'])
    names = [g['group'] for g in m['groups'] if g['group'] != 'A'] + ['X', 'K-X']
    if a.only:
        names = [n for n in names if any(n == o or n.startswith(o) for o in a.only.split(','))]
    # Row K alone (`--only K`) has no side with pieces on: it needs no sentinel, and a sentinel loss is not its loss.
    if not (names and all(n.startswith('K-') for n in names)):
        sentinel_gate(m, a, log)
    t0 = time.time()
    run_groups(m, names, a, log)
    stage_end(m, log)
    log(f'measure: done in {time.time() - t0:.0f} s')


def cmd_cleanup(a):
    m = load_manifest(a.manifest, check=False)
    n = 0
    for d in sorted((Path(m['work']) / 'trials').glob('*/a*/*/stores')):
        if rm_owned(d, m['run_id'], m['work']):
            n += 1
    print(json.dumps({'stores_removed': n}))


# ---------- extensions: more paired rounds for an OPEN row (finding 9) ----------

def cmd_extend(a):
    m = load_manifest(a.manifest)
    rep = Report(m)
    rep.build()
    stems = {s for r in rep.rules if r['verdict'] == 'OPEN' for s in r.get('stems', [])}
    if a.stem not in stems:
        die(f'{a.stem}: no OPEN rule rests on this row (OPEN rows: {sorted(stems)}); more rounds are only for a straddling row', 2)
    rows = [p for p in all_pairs(m) if p['stem'] == a.stem]
    last = max(rows, key=lambda p: p['round'])
    pairs = []
    for k in range(1, a.rounds + 1):
        rnd = last['round'] + k
        new_id = f'{a.stem}r{rnd}'
        p = json.loads(json.dumps(last).replace(f"/{last['pair_id']}/", f'/{new_id}/'))
        sides = sides_of(last)
        p.update({'pair_id': new_id, 'round': rnd, 'order': list(sides) if rnd % 2 == 1 else list(reversed(sides)), 'keep_stores': False, 'extension': True})
        for s in sides:
            for st in p['trials'][s]['steps']:
                if '--round' in st['argv']:
                    st['argv'][st['argv'].index('--round') + 1] = str(rnd)
        pairs.append(p)
    edir = Path(m['work']) / 'extensions'
    name = f'{len(load_extensions(m)) + 1:03d}.json'
    write_atomic(edir / name, {'stem': a.stem, 'rounds': a.rounds, 'at': now(), 'pairs': pairs, 'manifest_sha256': sha256_file(a.manifest)})
    (edir / name).chmod(0o444)
    with open(edir / 'log.txt', 'a') as f:
        f.write(f'{name} {sha256_file(edir / name)}\n')
    print(json.dumps({'extension': name, 'pairs': [p['pair_id'] for p in pairs]}))


# ---------- verify (outside quiet time) ----------

def verify_steps(pl, m, p, side, sd):
    """The untimed steps of one side of one data set in verify. off: the load, Q1..Q8 against the truth, then the
    oracles are written from its store. on: the same, compared with the oracles. base-off (row K): the load and
    Q1..Q8 with the base build, then its export against the off store's (this build reads it; the base has no g6-*)."""
    work, V, cases = Path(m['work']), m['config']['variant'], m['cases'][p]['path']
    store = str(Path(sd) / 'stores' / 'store')
    orc = lambda what: str(work / 'oracles' / f'{what}-{p}.json')
    out = lambda what: orc(what) if side == 'off' else str(Path(sd) / f'{what}.json')
    o = lambda what: [] if side == 'off' else ['--oracle', orc(what)]
    steps = [pl.bench('ingest', side, 'ingest', pl.data(p), store, V), pl.rest('rest', store)]
    if m['config']['truth'][p]:
        steps.append(pl.check_query('truth', side, p, store, str(Path(sd) / 'q.json')))
    if side == BASE:
        return steps + [pl.bench('digest', side, 'g6-digest', store, V, str(Path(sd) / 'digest.json'), '--oracle', orc('reads'), own=True)]
    return steps + [pl.bench('kinds', side, 'g6-kinds', store, V, cases, out('kinds'), '--repeats', '0', *o('kinds')),
                    pl.bench('reads', side, 'g6-reads', store, V, cases, out('reads'), '--repeats', '0', *o('reads')),
                    pl.bench('walk', side, 'g6-walk', store, V, cases, out('walk'), *o('walk'))]


def cmd_verify(a):
    """Outside quiet time: one untimed load per side and data set; from the off store (checked by Q1..Q8 where a truth
    exists) the oracles: every case's answers (kinds), every page of every case (walk), the reads and the export;
    the on store compared with them. With a base build (row K): its load too, its Q1..Q8 against the truth and its
    export against the off store's. Only the stores are removed after. Optional: the prepared test executables."""
    m = load_manifest(a.manifest)
    check_binaries(m)
    check_inputs(m, m['config']['profiles'], full=True)
    work, run_id = Path(m['work']), m['run_id']
    vp = work / 'oracles' / 'verify.json'
    done = read_json(vp) if vp.exists() else {'profiles': {}}
    pl = Planner(m['config'], work, run_id)
    for p in m['config']['profiles']:
        if done['profiles'].get(p, {}).get('ok'):
            continue
        vid = f'verify-{p}'
        if not pdir(m, vid).exists():
            make_owned(pdir(m, vid), run_id, work)
        att = next_attempt(m, vid)
        vdir = make_owned(pdir(m, vid) / att, run_id, work)
        res = {'ok': False, 'attempt': att, 'steps': []}
        n_steps = 0
        sides = ['off', 'on'] + ([BASE] if m.get('base') else [])
        for side in sides:
            sd = vdir / side
            sd.mkdir()
            make_owned(sd / 'stores', run_id, work)
            steps = verify_steps(pl, m, p, side, sd)
            n_steps += len(steps)
            for st in steps:
                rec = run_step(st, sd, m['config']['step_cap_seconds'], m['config'].get('slot'))
                res['steps'].append({'side': side, **rec})
                print(f"verify {p} {side} {st['id']}: {rec['code']}", flush=True)
                if rec['code'] != 'OK':
                    break
            if any(s['code'] != 'OK' for s in res['steps']):
                break
        res['ok'] = all(s['code'] == 'OK' for s in res['steps']) and len(res['steps']) == n_steps
        res['truth_checked'] = m['config']['truth'][p]
        if res['ok']:
            for what in ['kinds', 'reads', 'walk']:
                res[f'{what}_sha256'] = sha256_file(work / 'oracles' / f'{what}-{p}.json')
        for side in sides:  # only the stores go; every step output stays
            if (vdir / side / 'stores').exists():
                rm_owned(vdir / side / 'stores', run_id, work)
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
            # load_memory is `#[ignore]` for a plain local run only: here it must run.
            more = ['--include-ignored'] if Path(exe).name.startswith('load_memory-') else []
            rec = run_step({'id': 'test-' + Path(exe).name, 'argv': [exe, '--test-threads=2', *more], 'env': {}, 'measure': False}, work / 'logs', m['config']['step_cap_seconds'], m['config'].get('slot'))
            done.setdefault('tests', []).append({'exe': Path(exe).name, 'sha256': sha256_file(exe), 'code': rec['code']})
            print(f"verify test {Path(exe).name}: {rec['code']}", flush=True)
        done['recorder'] = recorder(m, tests, done)
    else:
        done['tests'] = 'not run: no --test-build-json (cargo test --release --no-run --message-format=json)'
        done['recorder'] = 'not run: no --test-build-json'
    write_atomic(vp, done)
    bad = [t for t in done['tests'] if isinstance(t, dict) and t['code'] != 'OK'] if isinstance(done['tests'], list) else []
    bad_rec = [p for p, r in done['recorder'].items() if not r.get('ok')] if isinstance(done['recorder'], dict) else []
    print(json.dumps({'verify': 'done', 'profiles': {p: v['ok'] for p, v in done['profiles'].items()}, 'tests_failed': len(bad), 'recorder_failed': bad_rec}))
    if bad or bad_rec:
        sys.exit(1)


# The recorder tests on real data (G6-BUDGET, G6-D24): test file -> its ignored test.
RECORDER_TESTS = {'gate6_writer': 'real_load', 'gate6_scan': 'the_real_stores', 'gate6_load': 'real_data_reopen_and_second_import'}


def test_exe(tests, name):
    """The executable of one test file of the build: cargo names it `<file>-<16 hex digits>`."""
    return next((e for e in tests if re.fullmatch(re.escape(name) + r'-[0-9a-f]{16}', Path(e).name)), None)


def recorder_check(load, pieces):
    """The problems of one `real_load` result: the writer's pieces over their reservation, W over its limit or
    charged late or forced (pieces on), the result missing."""
    if not isinstance(load, dict):
        return ['no result file']
    probs = []
    if load.get('pieces') is not pieces or not load.get('spans'):
        probs.append(f"the result is not of a load with pieces {'on' if pieces else 'off'}")
    if pieces:
        over, w = load.get('phase_writer_over_reserved_bytes'), load.get('w') or {}
        if not isinstance(over, int) or over > 0:
            probs.append(f'the writer\'s pieces passed their reservation by {over} bytes')
        if not isinstance(w.get('high'), int) or not isinstance(w.get('limit'), int) or w['high'] > w['limit']:
            probs.append(f"W high {w.get('high')} over its limit {w.get('limit')}")
        if w.get('late') != 0 or w.get('forced') != 0:
            probs.append(f"W charged late {w.get('late')} or forced {w.get('forced')}")
    return probs


def recorder(m, tests, done):
    """G6-BUDGET (G6-D24): the allocator recorder of the test build on real data, per data set of
    `recorder_profiles`: a load with pieces and one without (`gate6_writer real_load`: the writer's pieces never over
    their reservation, W never over its limit, nothing late or forced), the streaming scan on the store with pieces
    (`gate6_scan the_real_stores`: S holds its budget, the same documents as the scan of reference), and a reopen with
    a second import (`gate6_load real_data_reopen_and_second_import`: every load holds what it reserved). Untimed.
    Every file is in private/ (the load writes a sample of words of the data for its compare); verify.json keeps
    codes and counts only. The stores go after."""
    work, run_id, cfg = Path(m['work']), m['run_id'], m['config']
    exes = {n: test_exe(tests, n) for n in RECORDER_TESTS}
    out = {}
    for p in cfg['recorder_profiles']:
        old = (done.get('recorder') or {}) if isinstance(done.get('recorder'), dict) else {}
        if old.get(p, {}).get('ok'):
            out[p] = old[p]
            continue
        missing = sorted(n for n, e in exes.items() if not e)
        if missing:
            out[p] = {'ok': False, 'problems': [f'no test executable {missing} in the test build']}
            continue
        base = work / 'private' / 'recorder'
        if not base.exists():
            make_owned(base, run_id, work)
        d = base / p
        rm_owned(d, run_id, work)
        make_owned(d, run_id, work)
        data = str(Path(cfg['data_root']) / p)
        res = {'steps': {}, 'problems': []}

        def run(sid, exe, test, env):
            rec = run_step({'id': sid, 'argv': [exe, '--ignored', '--exact', test, '--test-threads=1', '--nocapture'], 'env': env}, d,
                           cfg['step_cap_seconds'], cfg.get('slot'))
            res['steps'][sid] = {k: rec.get(k) for k in ['code', 'real_seconds', 'peak_memory_footprint_bytes', 'max_rss_bytes']}
            print(f"verify recorder {p} {sid}: {rec['code']}", flush=True)
            if rec['code'] != 'OK':
                res['problems'].append(f"{sid}: {rec['code']}")
        for side in ['on', 'off']:
            run(f'load-{side}', exes['gate6_writer'], 'real_load', {'GATE6_REAL': f'{data}:{side}:{d}/store-{side}:{d}/load-{side}.json'})
            f = d / f'load-{side}.json'
            load = read_json(f) if f.is_file() else None
            res['problems'] += [f'load-{side}: {x}' for x in recorder_check(load, side == 'on')]
            if load:
                res[f'load_{side}'] = {k: load.get(k) for k in ['raw_bytes', 'spans', 'phase_writer_peak_bytes', 'phase_writer_over_reserved_bytes',
                                                                 'phase_load_peak_bytes', 'process_peak_bytes_recorder', 'phys_footprint_lifetime_max', 'w']}
        run('scan', exes['gate6_scan'], 'the_real_stores', {'GATE6_STORES': f'{p}={d}/store-on', 'GATE6_SCAN_OUT': f'{d}/scan.json'})
        run('second-import', exes['gate6_load'], 'real_data_reopen_and_second_import', {'MAGPIE_G6_DATA': data})
        for side in ['on', 'off']:
            x = d / f'store-{side}'
            if x.is_dir() and not x.is_symlink() and inside(x, d):  # made by the test inside the runner's own folder
                shutil.rmtree(x)
        res['ok'] = not res['problems'] and len(res['steps']) == 4
        out[p] = res
    return out


def cmd_preflight(a):
    m = load_manifest(a.manifest)
    ok, rec = preflight(m['work'], m['need_bytes'], m['config']['max_load'], cpu_limit=m['config']['cpu_busy_pct'])
    sd = Path(m['config']['slots_dir']) if m['config'].get('slots_dir') else None
    held = [d.name for d in sd.iterdir() if d.name.isdigit()] if sd and sd.is_dir() else []
    if held:
        ok = False
        rec['problems'].append({'code': 'SLOT_HELD', 'detail': f'heavy-job slots held: {held}'})
    print(json.dumps(rec, indent=1))
    sys.exit(0 if ok else 4)


# ---------- the report ----------

LEDGER_SCHEMA = 'magpie-budget-ledger/1'
# the gate 6 test files that verify must run (G6-BUDGET): the recorder proofs of W, the loads, R and S
GATE6_TEST_FILES = ['gate6_alloc', 'gate6_load', 'gate6_scan', 'gate6_writer']
# the writer counts of a trace that was evicted for room and came back (bench/magpie `writer_counts`; F3's premise)
CAME_BACK = ['traces loaded from the index (gate 3d: a trace that was not in the cache learns its table again)',
             'traces not loaded: over a limit (the weighted cache, the table limit, the recipe numbers, the bytes held at once, the own text read), or copies of one span on a pick of the summary']


# the W counts of the premises of F3 and F4 (`COUNT_NAMES`, crates/core/src/plan/budget.rs)
TABLES_STOPPED = 'tables stopped: no room for what they learn'
STOPPED_ALONE = 'tables stopped: the trace alone did not fit in W (its tables and the growth it was refused)'


class CountMissing(Exception):
    """A count that a premise reads is not in the result (a renamed count, an old binary, no ledger): the premise is
    NOT MET and says which count, never a silent 0."""


def count(d, name, where):
    v = d.get(name) if isinstance(d, dict) else None
    if not isinstance(v, int) or isinstance(v, bool):
        raise CountMissing(f'{where}: "{name}"')
    return v


def w_counts(state):
    return (((state or {}).get('budget') or {}).get('w') or {}).get('counts')


def came_back(state):
    pieces = ((state or {}).get('writer_counts') or {}).get('pieces')
    return sum(count(pieces, k, 'writer_counts.pieces') for k in CAME_BACK)


def tables_stopped(state):
    return count(w_counts(state), TABLES_STOPPED, 'budget.w.counts')


def f3_premise(v):
    """F3 (G6-D26), the on side of one round (store.ingest.json): traces evicted for room came back, and no
    table stopped (each trace fits in W)."""
    cb, ts = came_back(v), tables_stopped(v)
    return cb > 0 and ts == 0, f'came back {cb}, tables stopped {ts}'


def f4_premise(v):
    """F4 (G6-D26), the on side of one round (bigtrace.json): in the write of EVERY size, the one long trace
    alone did not fit in W (its tables and the growth it was refused: `STOPPED_ALONE`), not many traces together."""
    traces = (v or {}).get('traces') or []
    if not traces:
        raise CountMissing('traces: no trace in the bigtrace result')
    ok, seen = True, []
    for t in traces:
        write = (t or {}).get('write') or {}
        alone = count(w_counts(write), STOPPED_ALONE, f"traces[{t.get('spans')} spans].write.budget.w.counts")
        tables = ((write.get('budget') or {}).get('w') or {}).get('tables') or {}
        seen.append(f"{t.get('spans')} spans: alone {alone}, its tables at the stop {tables.get('largest_at_a_stop')} bytes")
        ok = ok and alone > 0
    return ok, ', '.join(seen)


def premise(test, v):
    try:
        return test(v)
    except CountMissing as e:
        return False, f'COUNT MISSING {e}'


def ledgers(v, where=''):
    """Every W/R/S ledger in a result (`testing::ledger`, at any depth): (where, ledger)."""
    if isinstance(v, dict):
        if v.get('schema') == LEDGER_SCHEMA:
            yield where or '.', v
            return
        for k, x in v.items():
            yield from ledgers(x, f'{where}.{k}' if where else k)
    elif isinstance(v, list):
        for i, x in enumerate(v):
            yield from ledgers(x, f'{where}[{i}]')


def ledger_problems(led):
    """G6-BUDGET of one ledger: nothing charged late or forced in W and its sublimits (the check that can fail), and
    no account's high water over its limit (a record: each account refuses a grant over its limit, so W is over only
    by a late or forced charge, already counted, and R and S never are; G6-D24). A writer's ledger has W; a read-only
    store's has none (an explicit null; a key that is not there is a problem: re-check of the review, a renamed key
    checked nothing on W). "No uncharged gap" is the recorder of verify, not this."""
    probs = []
    for a in ['w', 'words', 'reload', 'r', 's']:
        if a not in led:
            probs.append(f'{a}: not in the ledger')
            continue
        x = led[a]
        if x is None and a in ('w', 'words', 'reload'):
            continue
        if not isinstance(x, dict) or not isinstance(x.get('high'), int) or not isinstance(x.get('limit'), int):
            probs.append(f'{a}: no high water or limit')
            continue
        if x['high'] > x['limit']:
            probs.append(f"{a}: high water {x['high']} over its limit {x['limit']}")
        if a in ('w', 'words', 'reload') and (x.get('late') != 0 or x.get('forced') != 0):
            probs.append(f"{a}: charged late {x.get('late')}, forced {x.get('forced')}")
    return probs


def writes(v):
    """A writer's result: it says what its writer did (`writer_bytes` or `writer_counts`, not null, at any depth).
    Each needs a ledger with W (`build_budget`): a writer's result with W null in every ledger checked nothing on W."""
    if isinstance(v, dict):
        return v.get('writer_bytes') is not None or v.get('writer_counts') is not None or any(writes(x) for x in v.values())
    return isinstance(v, list) and any(writes(x) for x in v)


def ledger_refusals(led):
    n = 0
    for a in ['w', 'words', 'reload']:
        n += sum(((led.get(a) or {}).get('refusals') or {}).values())
    return n + sum((led.get(a) or {}).get('refusals') or 0 for a in ['r', 's'])


def med(v):
    v = [x for x in v if x is not None]
    return statistics.median(v) if v else None


def verdict(ratios, line, below=False):
    """PASS when every paired round is at or under the line (strictly under for `below`), FAIL when every round is
    over it, OPEN when they straddle it. A missing round: NOT RUN (never a pass)."""
    rs = [r for r in ratios if r is not None]
    if not rs or len(rs) != len(ratios):
        return 'NOT RUN'
    good = [(r < line) if below else (r <= line) for r in rs]
    return 'PASS' if all(good) else 'FAIL' if not any(good) else 'OPEN'


def ratio(on, off):
    return None if on is None or off in (None, 0) else on / off


class Report:
    def __init__(self, m):
        self.m = m
        self.ptr = {p['pair_id']: load_pointer(m, p['pair_id']) for p in all_pairs(m)}
        self.rows, self.rules = [], []
        self.lines = {r['id']: r.get('line') for r in m['rules']['frozen']['rules']}
        # data sets with a failed or invalid pair: of rows A..J (pieces on against off), and of row K (the default
        # path against the base) apart: the two comparisons do not rest on each other's pairs
        self.invalid_profiles, self.invalid_default = set(), set()

    def invalid_of(self, pair):
        return self.invalid_default if pair.get('stage') == 'K' else self.invalid_profiles

    def pairs(self, stem):
        """The rounds of ONE row: pair ids `<stem>r<N>` exactly (also the extension rounds). A plain prefix also took
        other rows: `D-real-swe-smith-` is the start of `D-real-swe-smith-full-history-r1` (seen in a dry run)."""
        return [p for p in all_pairs(self.m) if re.fullmatch(re.escape(stem) + r'r\d+', p['pair_id'])]

    def valid(self, pair):
        return current(self.m, pair, self.ptr)

    def side_file(self, pair, side, name):
        rec = self.valid(pair)
        if not rec:
            return None
        p = Path(self.m['work']) / 'results' / pair['pair_id'] / rec['attempt'] / side / name
        return read_json(p) if p.is_file() else None

    def side_glob(self, pair, side, pattern):
        rec = self.valid(pair)
        if not rec:
            return None
        return next((read_json(f) for f in (Path(self.m['work']) / 'results' / pair['pair_id'] / rec['attempt'] / side).glob(pattern)), None)

    def step(self, pair, side, sid):
        rec = self.valid(pair)
        return next((s for s in rec['sides'].get(side, {}).get('steps', []) if s['id'] == sid), None) if rec else None

    def rounds(self, stem, metric):
        """One (off, on, ratio) per round of the row; None where a pair is not complete and valid. The rounds of a data
        set with any failed or invalid pair are all None: a later failed check suppresses its loads' times too.
        Row K: (base, this build, this build / base), pieces off on both."""
        out = []
        for p in self.pairs(stem):
            if not self.valid(p) or p.get('profile') in self.invalid_of(p):
                out.append((None, None, None))
                continue
            first, second = sides_of(p)
            off, on = metric(p, first), metric(p, second)
            out.append((off, on, ratio(on, off)))
        return out

    def rule(self, rid, scope, stem, rounds, below=False, unit='', profile=None, default=False):
        line = self.lines[rid]
        v = verdict([r[2] for r in rounds], line, below) if rounds else 'NOT RUN'
        files = [f"results/{p['pair_id']}/{self.valid(p)['attempt']}" for p in self.pairs(stem) if self.valid(p)]
        self.rules.append({'rule': rid, 'scope': scope, 'profile': profile, 'stems': [stem], 'line': line, 'verdict': v, 'rounds': [r[2] for r in rounds],
                           'median_ratio': med([r[2] for r in rounds]), 'off_median': med([r[0] for r in rounds]), 'on_median': med([r[1] for r in rounds]),
                           'unit': unit, 'files': files, **({'default': True} if default else {})})

    def row(self, name, stem, rounds, unit, rule='none (reported)', note=None):
        self.rows.append({'row': name, 'stems': [stem] if stem else [], 'rounds': [r[2] for r in rounds], 'median_ratio': med([r[2] for r in rounds]),
                          'off': med([r[0] for r in rounds]), 'on': med([r[1] for r in rounds]), 'unit': unit, 'rule': rule, **({'note': note} if note else {})})

    def build(self):
        m, c = self.m, self.m['config']
        small = 'small' if 'small' in c['profiles'] else c['profiles'][0]
        planned = all_pairs(m)
        for p in planned:
            r = self.ptr.get(p['pair_id'])
            if p.get('profile') and r is not None and (not r.get('ok') or r.get('invalid')):
                self.invalid_of(p).add(p['profile'])
        sidecar = lambda p, s, name='store.ingest.json': self.side_file(p, s, name) or {}
        # the synthetic session families that every valid round of E2 covered, on both sides, every case checked
        e2 = [p for p in self.pairs('E2-upserts-') if self.valid(p)]

        def covered(fam):
            if not e2:
                return False
            for p in e2:
                for s in SIDES:
                    rs = [r for r in (self.side_file(p, s, 'upserts.json') or {}).get('results', []) if r.get('kind') == fam]
                    if not rs or not all(r.get('ok') is True for r in rs):
                        return False
            return True
        # A: the sentinel decision, computed again from the current, verified attempts (a saved file is not used)
        if any(self.ptr.get(p['pair_id']) for p in m['groups'][0]['pairs']):
            d = sentinel_decision(m)
            for r in d['rows']:
                self.rows.append({'row': f"A sentinel {r['profile']} {r['kind']} {r['mode']}", 'rounds': [r['ratio']], 'median_ratio': r['ratio'], 'off': r['off'],
                                  'on': r['on'], 'unit': 'ms' if r['mode'] != '-' else '', 'rule': f"sentinel guide (line {r['line']})"})
            self.rows.append({'row': 'A sentinel decision', 'note': ('PASS' if d['pass'] else f"LOSSES: {d['losses'][:10]}"), 'rule': 'measure refuses after a loss'})
        for prof in c['profiles']:
            stem = f'B-{prof}-'
            secs = self.rounds(stem, lambda p, s: sidecar(p, s).get('ingest_seconds'))
            peak = self.rounds(stem, lambda p, s: (self.step(p, s, 'ingest') or {}).get('peak_memory_footprint_bytes'))
            snap = lambda key: self.rounds(stem, lambda p, s: ((sidecar(p, s).get('snap') or {}).get(key) or {}).get('bytes'))
            if prof == 'real-wildchat':
                self.rule('G6-WILDCHAT-LOAD', f'B {prof} load seconds', stem, secs, unit='s', profile=prof)
            else:
                self.row(f'B load {prof} seconds', stem, secs, 's')
            self.rule('G6-LOAD-PEAK', f'B {prof} peak footprint', stem, peak, unit='bytes', profile=prof)
            self.rule('G6-BYTES', f'B {prof} W (folder_file_bytes)', stem, snap('folder_file_bytes'), below=True, unit='bytes', profile=prof)
            self.rule('G6-BYTES', f'B {prof} L (published_file_bytes)', stem, snap('published_file_bytes'), below=True, unit='bytes', profile=prof)
            # C: every required kind, three modes (joins: two; sums: one)
            per_kind = m['cases'][prof]['per_kind']
            real = prof.startswith('real-')
            for kind in REQUIRED_KINDS:
                if not per_kind.get(kind):
                    absent = kind in SESSION_KINDS and covered(kind)
                    self.rows.append({'row': f'C {prof} kind {kind}', 'rule': 'G6-COVERAGE',
                                      'note': 'ABSENT IN DATA (no session ids); covered by the synthetic sessions of E2' if absent else 'MISSING: no case of this kind could be made from this data set'})
                    if not absent:
                        self.rules.append({'rule': 'G6-COVERAGE', 'scope': f'C {prof} kind {kind}', 'verdict': 'BLOCKED', 'note': 'no case of this required kind'})
                    continue
                modes = ['rows'] if kind == 'agg_model' else ['count', 'newest50'] if kind == 'join_traces' else ['count', 'newest50', 'threaded_count']
                for mode in modes:
                    rr = self.rounds(f'C2-{prof}-', lambda p, s, kind=kind, mode=mode: kind_sums(m, p['pair_id'], s, self.valid(p)['attempt'], kind, mode))
                    scope = f'C {prof} {kind} {mode}'
                    if kind in WORD_KINDS:
                        self.rule('G6-WORD', scope, f'C2-{prof}-', rr, unit='ms', profile=prof)
                    if kind in TRACE_PHRASE_KINDS and real:
                        self.rule('G6-TRACE-PHRASE', scope, f'C2-{prof}-', rr, unit='ms', profile=prof)
                    if kind in USER_PHRASE_KINDS and real:
                        self.rule('G6-USER-PHRASE', scope, f'C2-{prof}-', rr, unit='ms', profile=prof)
                    if real:
                        self.rule('G6-KIND3', scope, f'C2-{prof}-', rr, unit='ms', profile=prof)
                    elif kind not in WORD_KINDS:
                        self.row(scope, f'C2-{prof}-', rr, 'ms', 'none (generated data: reported)')
            # C: Q1..Q8 (+Q12..Q23) warm medians, reported
            for q in Q8 + Q_EXTRA:
                rr = self.rounds(f'C1-{prof}-', lambda p, s, q=q: med(((self.side_file(p, s, 'q.json') or {}).get('queries', {}).get(q) or {}).get('warm_ms') or [None]))
                if any(r[0] is not None for r in rr):
                    self.row(f'C {prof} {q}', f'C1-{prof}-', rr, 'ms', 'none (reported; kinds carry the rules)')
            # D: reads
            for cls in ['tiny', 'typical', 'largest']:
                def gs(p, s, cls=cls):
                    v = self.side_file(p, s, 'reads.json')
                    meds = [med(r['warm_ms']) for r in (v or {}).get('results', []) if r['key'].startswith(f'get_span/{cls}/')]
                    return sum(meds) if meds and None not in meds else None
                self.rule('G6-GETSPAN', f'D {prof} get_span {cls}', f'D-{prof}-', self.rounds(f'D-{prof}-', gs), unit='ms', profile=prof)
            for key in ['get_trace/tiny', 'get_trace/typical', 'get_trace/largest', 'page50_previews/all/200', 'page50_previews/text/7', 'trace_page50_previews']:
                rr = self.rounds(f'D-{prof}-', lambda p, s, key=key: next((med(r['warm_ms']) for r in (self.side_file(p, s, 'reads.json') or {}).get('results', []) if r['key'] == key), None))
                self.row(f'D {prof} {key}', f'D-{prof}-', rr, 'ms')
            rr = [r for r in self.rounds(f'D-{prof}-', lambda p, s: next((r['cold_ms'] for r in (self.side_file(p, s, 'reads.json') or {}).get('results', []) if r['key'] == 'export'), None)) if r[0] is not None]
            self.row(f'D {prof} export (complete)', f'D-{prof}-', rr, 'ms')
            # J: reader states
            for st_name in ['fresh_open', 'warm', 'after_eviction', 'first_after_refresh', 'first_after_merge']:
                def stt(p, s, st_name=st_name):
                    v = self.side_file(p, s, 'readers.json')
                    rs = [r for r in (v or {}).get('results', []) if r.get('state') == st_name]
                    ts = [med(r['warm_ms']) if st_name == 'warm' else r['cold_ms'] for r in rs]
                    return sum(ts) if ts and None not in ts else None
                self.row(f'J {prof} {st_name} (sum over the picked cases)', f'J-{prof}-', self.rounds(f'J-{prof}-', stt), 'ms')
            for key in ['callers_one', 'callers_many']:
                for field, unit in [('median_call_ms', 'ms'), ('calls_per_s', 'calls/s')]:
                    rr = self.rounds(f'J-{prof}-', lambda p, s, key=key, field=field: ((self.side_file(p, s, 'readers.json') or {}).get(key) or {}).get(field))
                    self.row(f'J {prof} {key} {field}', f'J-{prof}-', rr, unit)
            for key in ['warm', 'after_eviction', 'after_the_calls_after_eviction']:
                rr = self.rounds(f'J-{prof}-', lambda p, s, key=key: ((self.side_file(p, s, 'readers.json') or {}).get('reader_state_bytes') or {}).get(key))
                self.row(f'J {prof} reader state bytes {key}', f'J-{prof}-', rr, 'bytes')
            # scan fallback (G6-SCAN): measured; NOT RUN when no kinds file of the on side exists
            files = [self.side_file(p, 'on', 'kinds.json') for p in self.pairs(f'C2-{prof}-')]
            if not any(files):
                self.rows.append({'row': f'C {prof} scan reads with pieces', 'note': 'NOT RUN (no kinds result)', 'rule': 'G6-SCAN'})
            else:
                scans, fell = 0, {}
                for v in files:
                    for r in (v or {}).get('results', []):
                        scans += sum(r.get('scan_read_delta_all_runs') or [0])
                        for name, n in (r.get('fast_delta_all_runs') or {}).items():
                            if 'fell back' in name or 'answered by the scan' in name or 'stopped' in name or 'no try' in name:
                                fell[f"{r['kind']}: {name}"] = fell.get(f"{r['kind']}: {name}", 0) + n
                self.rows.append({'row': f'C {prof} scan reads with pieces (all kinds, all rounds)', 'value': scans, 'rule': 'G6-SCAN (investigate every use on real data)'})
                for name, n in sorted(fell.items()):
                    self.rows.append({'row': f'C {prof} with pieces, {name}', 'value': n, 'rule': 'G6-SCAN (counts over all rounds)'})
        # E, F, G
        f3w, f4w = c['f3_writer_bytes'], c['f4_writer_bytes']
        for stem, name, sid in [(f'E1-{small}-', 'E live (small)', 'live'), (f'F1-{small}-', 'F restart in the live load', 'live'), (f'F2-{small}-', 'F restart in the bulk load', 'ingest'),
                                (f'F3-{small}-', f'F3 small cache: the live load of {small} with W {f3w:,} bytes', 'live')]:
            self.row(name + ' seconds', stem, self.rounds(stem, lambda p, s: sidecar(p, s).get('ingest_seconds')), 's')
            self.row(name + ' peak footprint', stem, self.rounds(stem, lambda p, s, sid=sid: (self.step(p, s, sid) or {}).get('peak_memory_footprint_bytes')), 'bytes')
        # F4: I1's bigtrace with repeated history, with a W that its one trace alone outgrows (the rows of I1 are the
        # same load at the constant W)
        f4, f4name = 'F4-bigtrace-', f'F4 trace over the cache: bigtrace repeated-history with W {f4w:,} bytes'
        self.row(f'{f4name} (all steps, process seconds)', f4, self.rounds(f4, lambda p, s: (self.step(p, s, 'bigtrace') or {}).get('real_seconds')), 's')
        big = lambda p, s, n: next((t for t in (self.side_file(p, s, 'bigtrace.json') or {}).get('traces', []) if str(t.get('spans')) == n), None)
        for n in ['30000', '100000', '300', '1000']:
            rr = self.rounds(f4, lambda p, s, n=n: ((big(p, s, n) or {}).get('write') or {}).get('footprint_peak_mb'))
            if any(r[0] is not None for r in rr):
                self.row(f'{f4name}, {n} spans write peak footprint', f4, rr, 'MB')
        # the premises of F3 and F4 (G6-D26), from the on side's counts of every valid round: a row whose premise
        # does not hold measures nothing it names (G6-COVERAGE then does not pass). A count that is not there is
        # NOT MET with its name (`CountMissing`), never a 0.
        self.premises_not_met = []
        for stem, name, test, file, what in [
                (f'F3-{small}-', 'F3 small cache', f3_premise, 'store.ingest.json',
                 'traces evicted for room came back (loaded again, or not loaded: over a limit), and no table stopped (each trace fits in W)'),
                (f4, 'F4 trace over the cache', f4_premise, 'bigtrace.json',
                 f'in the write of every size the one trace alone did not fit in W ("{STOPPED_ALONE}" > 0)')]:
            vals = [self.side_file(p, 'on', file) for p in self.pairs(stem) if self.valid(p)]
            got = [premise(test, v) for v in vals]
            met = bool(got) and all(ok for ok, _ in got)
            seen = '; '.join(f'round {i + 1}: {why}' for i, (_, why) in enumerate(got))
            self.rows.append({'row': f'{name}: premise', 'stems': [stem], 'rule': 'G6-LOST-SHARING (G6-D26)',
                              'note': f"{'MET' if met else 'NOT MET' if vals else 'NOT RUN'}: {what} ({seen or 'no valid round'})"})
            if vals and not met:
                self.premises_not_met.append(name)
        # G6-LOST-SHARING of F4: the store bytes per byte of text written, per size, next to the same load at the
        # constant W (I1); the bigtrace has no hours step
        for stem, name in [(f4, f'trace over the cache (W {f4w:,} bytes)'), ('I1-bigtrace-repeated-history-', 'trace over the cache, the same load at the constant W (I1)')]:
            for n in ['30000', '100000', '300', '1000']:
                rr = self.rounds(stem, lambda p, s, n=n: ratio(((big(p, s, n) or {}).get('write') or {}).get('disk_bytes'), ((big(p, s, n) or {}).get('write') or {}).get('text_bytes_written')))
                if any(r[0] is not None for r in rr):
                    self.row(f'G6-LOST-SHARING {name}, {n} spans: store bytes per byte of text written', stem, rr, 'bytes/byte', 'G6-LOST-SHARING (measured, no line)')
        self.rows.append({'row': f'G6-LOST-SHARING trace over the cache (W {f4w:,} bytes): share of trace hours that end whole', 'stems': [f4],
                          'rule': 'G6-LOST-SHARING (measured, no line)', 'note': 'not measured (the bigtrace has no hours step)'})
        for stem, name in [(f'F1-{small}-', 'restart in the live load'), (f'F2-{small}-', 'restart in the bulk load'),
                           (f'F3-{small}-', f'small cache (W {f3w:,} bytes; the same load at the constant W: E live)')]:
            bpr = self.rounds(stem, lambda p, s: ratio(((sidecar(p, s).get('snap') or {}).get('folder_file_bytes') or {}).get('bytes'), sidecar(p, s).get('raw_bytes')))
            self.row(f'G6-LOST-SHARING {name}: store bytes per raw byte', stem, bpr, 'bytes/byte', 'G6-LOST-SHARING (measured, no line)')

            def hours(p, s):
                rec = self.valid(p)
                f = Path(m['work']) / 'results' / p['pair_id'] / rec['attempt'] / s / 'hours.out' if rec else None
                try:
                    return json.loads(f.read_text().strip().splitlines()[-1]).get('whole_share')
                except (OSError, ValueError, IndexError, AttributeError):
                    return None
            hw = self.rounds(stem, hours)
            self.rows.append({'row': f'G6-LOST-SHARING {name}: share of trace hours that end whole', 'stems': [stem], 'off': med([r[0] for r in hw]), 'on': med([r[1] for r in hw]),
                              'rounds': [r[1] for r in hw], 'unit': 'share (on side per round)', 'rule': 'G6-LOST-SHARING (measured, no line)'})
        self.row('E upserts workload (open to close)', 'E2-upserts-', self.rounds('E2-upserts-', lambda p, s: ((self.side_file(p, s, 'upserts.json') or {}).get('seconds') or {}).get('total_open_to_close')), 's')
        for fam in SESSION_KINDS:
            for mode in ['count', 'newest50', 'threaded_count']:
                def sess(p, s, mode=mode, fam=fam):
                    v = self.side_file(p, s, 'upserts.json')
                    meds = [med(r.get('warm_ms') or [None]) for r in (v or {}).get('results', []) if r.get('kind') == fam and r['key'].endswith('/' + mode)]
                    return sum(meds) if meds and None not in meds else None
                self.row(f'E synthetic sessions {fam} {mode} (3 sessions)', 'E2-upserts-', self.rounds('E2-upserts-', sess), 'ms', 'none (synthetic: the real data sets have no sessions)')
        for prof in [x for x in ['small', 'real-lmcache'] if x in c['profiles']]:
            imp = lambda p, s: self.side_glob(p, s, 'import-*.json')
            rr = self.rounds(f'G1-{prof}-', lambda p, s: ((imp(p, s) or {}).get('timing') or {}).get('import_the_same_file_again'))
            if prof == 'small':
                self.rule('G6-3D-TIME', f'G {prof} second import', f'G1-{prof}-', rr, unit='s', profile=prof)
                shares = [((((imp(p, 'on') or {}).get('hours') or {}).get('after_the_second_import')) or {}).get('whole_share') if self.valid(p) else None for p in self.pairs(f'G1-{prof}-')]
                line = self.lines['G6-3D-WHOLE']
                v = 'NOT RUN' if not shares or None in shares else ('PASS' if all(x <= line for x in shares) else 'FAIL')
                self.rules.append({'rule': 'G6-3D-WHOLE', 'scope': f'G {prof} on side', 'profile': prof, 'stems': [f'G1-{prof}-'], 'line': line, 'verdict': v,
                                   'rounds': shares, 'median_ratio': med(shares), 'unit': 'share'})
            else:
                self.row(f'G {prof} second import seconds', f'G1-{prof}-', rr, 's')
            self.row(f'G {prof} first import seconds', f'G1-{prof}-', self.rounds(f'G1-{prof}-', lambda p, s: ((imp(p, s) or {}).get('timing') or {}).get('import')), 's')
            self.row(f'G {prof} core reimport pass 2 seconds (harness holds the input in memory)', f'G2-{prof}-',
                     self.rounds(f'G2-{prof}-', lambda p, s: ((sidecar(p, s, 'store.reimport.json').get('passes') or [{}, {}])[-1]).get('seconds')), 's')
        # H
        seg = lambda stem, key: self.rounds(stem, lambda p, s: ((self.side_file(p, s, 'segments.json') or {}).get('spans') or {}).get(key))
        canon = seg('H1-canonical-', 'depth_mean')
        ons = [r[1] for r in canon]
        line = self.lines['G6-DEPTH']
        v = 'NOT RUN' if not ons or None in ons else ('PASS' if all(x <= line for x in ons) else 'FAIL')
        self.rules.append({'rule': 'G6-DEPTH', 'scope': f"H canonical {c['scale_spans']:,} spans (one thread), on side, spans.depth_mean", 'stems': ['H1-canonical-'], 'line': line,
                           'verdict': v, 'rounds': ons, 'off_median': med([r[0] for r in canon]), 'on_median': med(ons), 'unit': 'segments per moment'})
        for stem, name in [('H1-canonical-', 'canonical (1 thread)'), ('H2-threads8-', 'eight threads'), ('H3-threads4-', 'four threads'), ('H4-interleaved-', 'interleaved, four threads')]:
            self.row(f'H scale {name} load seconds', stem, self.rounds(stem, lambda p, s: (self.side_file(p, s, 'run.json') or {}).get('ingest_seconds')), 's')
            d, mx = seg(stem, 'depth_mean'), seg(stem, 'depth_max')
            self.rows.append({'row': f'H scale {name} depth mean / max', 'stems': [stem], 'off': f"{med([r[0] for r in d])} / {med([r[0] for r in mx])}",
                              'on': f"{med([r[1] for r in d])} / {med([r[1] for r in mx])}", 'rule': 'G6-DEPTH applies to the canonical row only'})
        for key, name in [('delete', 'delete --user user_0'), ('retention', 'retention')]:
            self.row(f'H {name} process seconds', 'H1-canonical-', self.rounds('H1-canonical-', lambda p, s, key=key: (self.step(p, s, key) or {}).get('real_seconds')), 's')
            self.row(f'H {name} peak footprint', 'H1-canonical-', self.rounds('H1-canonical-', lambda p, s, key=key: (self.step(p, s, key) or {}).get('peak_memory_footprint_bytes')), 'bytes')
        # I
        for wl in ['plain', 'repeated-history']:
            stem = f'I1-bigtrace-{wl}-'
            self.row(f'I bigtrace {wl} (all steps, process seconds)', stem, self.rounds(stem, lambda p, s: (self.step(p, s, 'bigtrace') or {}).get('real_seconds')), 's')
            for n in ['30000', '100000', '300', '1000']:
                for stepname in ['write', 'get_trace', 'export']:
                    rr = self.rounds(stem, lambda p, s, n=n, stepname=stepname: next(((t.get(stepname) or {}).get('footprint_peak_mb') for t in (self.side_file(p, s, 'bigtrace.json') or {}).get('traces', []) if str(t.get('spans')) == n), None))
                    if any(r[0] is not None for r in rr):
                        self.row(f'I bigtrace {wl} {n} spans {stepname} peak footprint', stem, rr, 'MB')
        for cmd, key in [('updates', 'achieved_upserts_per_s'), ('soak', None)]:
            stem = f'I2-{cmd}-'

            def thr(p, s, cmd=cmd, key=key):
                v = self.side_file(p, s, f'{cmd}.json') or {}
                return v.get(key) if key else (v.get('final_spans', 0) / v['secs'] if v.get('secs') else None)
            self.row(f'I {cmd} throughput (fixed time)', stem, self.rounds(stem, thr), 'upserts/s' if cmd == 'updates' else 'spans/s')
        self.build_default(small, sidecar)
        self.build_budget(planned)
        # correctness and coverage
        done = [p['pair_id'] for p in planned if self.valid(p)]
        failed = [p['pair_id'] for p in planned if self.ptr.get(p['pair_id']) is not None and not self.valid(p)]
        self.rules.append({'rule': 'G6-CORRECT', 'scope': 'every pair that ran', 'verdict': 'FAIL' if failed else ('PASS' if done else 'NOT RUN'),
                           'note': f'{len(failed)} failed, invalid or stale pair(s): {failed[:10]}'})
        short = m['blocked'] or self.premises_not_met
        self.rules.append({'rule': 'G6-COVERAGE', 'scope': 'every planned pair and row', 'verdict': 'PASS' if len(done) == len(planned) and not short else ('BLOCKED' if len(done) == len(planned) else 'NOT RUN'),
                           'note': f'{len(done)} of {len(planned)} pairs complete and valid; {len(m["blocked"])} row(s) blocked'
                                   + (f'; premise not met: {self.premises_not_met}' if self.premises_not_met else '')})
        # a data set with a failed or invalid pair: none of its rules is a verdict, and none shows a value (every rule
        # of a data set names it: B, C, D, J and the absolute rules of G alike; review of 74856ba, finding 7)
        run_invalid = (Path(m['work']) / 'checkpoints' / 'invalid-run.json').is_file()
        for r in self.rules:
            if run_invalid or (r.get('profile') and r['profile'] in (self.invalid_default if r.get('default') else self.invalid_profiles)):
                r.update({'verdict': 'INVALID', 'rounds': [], 'median_ratio': None, 'off_median': None, 'on_median': None})
                if run_invalid:
                    r['note'] = 'an input changed during the run (checkpoints/invalid-run.json)'

    def build_budget(self, planned):
        """G6-BUDGET (G6-D24): the W/R/S ledger of every side of this build that ran (every ledger in its result
        files: W, its word cache and reload sublimit, R, S; nothing charged late or forced, no high water over its
        limit), the whole-process peaks of its steps beside it, and the allocator recorder of verify (the gate 6 test
        files, and the recorder on real data). FAIL on any problem; NOT RUN while evidence is missing; else PASS.
        Not ledgers: the base build of row K (it has no ledger) and the import of G1 (magpie-server; its JSON has
        none)."""
        m = self.m
        problems, missing, n = [], [], 0
        per_stem = {}
        for p in planned:
            rec = self.valid(p)
            if not rec:
                continue
            for side in sides_of(p):
                if side == BASE or p['kind'] == 'import':
                    continue
                d = Path(m['work']) / 'results' / p['pair_id'] / rec['attempt'] / side
                found = []
                for f in sorted(d.glob('*.json')):
                    v = read_json(f)
                    ls = [(f.name, where, l) for where, l in ledgers(v)]
                    if writes(v) and not any(isinstance(l.get('w'), dict) for _, _, l in ls):
                        problems.append(f"{p['pair_id']}/{side}/{f.name}: a writer with no ledger that has W")
                    found += ls
                if not found:
                    missing.append(f"{p['pair_id']}/{side}")
                    continue
                agg = per_stem.setdefault((p['stem'], side), {'w': 0, 'words': 0, 'reload': 0, 'r': 0, 's': 0, 'refusals': 0, 'footprint': 0, 'rss': 0, 'ledgers': 0})
                for name, where, l in found:
                    n += 1
                    agg['ledgers'] += 1
                    problems += [f"{p['pair_id']}/{side}/{name}:{where}: {x}" for x in ledger_problems(l)]
                    for a in ['w', 'words', 'reload', 'r', 's']:
                        agg[a] = max(agg[a], (l.get(a) or {}).get('high') or 0)
                    agg['refusals'] = max(agg['refusals'], ledger_refusals(l))
                for st in rec['sides'].get(side, {}).get('steps', []):
                    agg['footprint'] = max(agg['footprint'], st.get('peak_memory_footprint_bytes') or 0)
                    agg['rss'] = max(agg['rss'], st.get('max_rss_bytes') or 0)
        for stem in sorted({k[0] for k in per_stem}):
            show = lambda side: (lambda a: None if a is None else f"W {a['w']:,} (words {a['words']:,}, reload {a['reload']:,}), R {a['r']:,}, S {a['s']:,}; refusals {a['refusals']:,}; "
                                 f"peak footprint {a['footprint']:,}, RSS {a['rss']:,} ({a['ledgers']} ledgers)")(per_stem.get((stem, side)))
            self.rows.append({'row': f'Budget ledger {stem} (highest high water of each account, the most refusals of one ledger; the steps\' whole-process peaks)',
                              'stems': [stem], 'off': show('off'), 'on': show('on'), 'unit': 'bytes', 'rule': 'G6-BUDGET (G6-D24)'})
        v = read_json(Path(m['work']) / 'oracles' / 'verify.json') if (Path(m['work']) / 'oracles' / 'verify.json').is_file() else {}
        tests, rec_ = v.get('tests'), v.get('recorder')
        if isinstance(tests, list):
            names = {re.sub(r'-[0-9a-f]{16}$', '', t['exe']) for t in tests}
            problems += [f"verify test {t['exe']}: {t['code']}" for t in tests if t['code'] != 'OK']
            missing += [f'verify test {x}' for x in GATE6_TEST_FILES if x not in names]
        else:
            missing.append(f'verify tests: {tests or "not run"}')
        if isinstance(rec_, dict):
            for prof in m['config']['recorder_profiles']:
                r = rec_.get(prof)
                if r is None:
                    missing.append(f'verify recorder {prof}')
                elif not r.get('ok'):
                    problems += [f'verify recorder {prof}: {x}' for x in r.get('problems') or ['failed']]
        else:
            missing.append(f'verify recorder: {rec_ or "not run"}')
        verdict_ = 'FAIL' if problems else 'NOT RUN' if missing or not n else 'PASS'
        self.rules.append({'rule': 'G6-BUDGET', 'scope': 'the W/R/S ledger of every side of this build, and the allocator recorder of verify', 'verdict': verdict_,
                           'note': f'{n} ledgers checked; problems {len(problems)}: {problems[:10]}; evidence missing {len(missing)}: {missing[:10]}'})

    def build_default(self, small, sidecar):
        """Row K (G6-DEFAULT): the default path, pieces off on both sides, this build over the base build, one ratio
        per paired round. The line holds for the load time and the peak of each load (bulk and live) and for the sum
        of the per-query medians of the warm runs. The best run of each round is shown beside it (a query under 1 ms
        moves by 5 to 15% from round to round, F56): shown, never used to decide."""
        m, c = self.m, self.m['config']
        if not m.get('base'):
            self.rules.append({'rule': 'G6-DEFAULT', 'scope': 'K the default path against the base', 'verdict': 'BLOCKED',
                               'note': next((b['blocker'] for b in m['blocked'] if b['stage'] == 'K'), 'no base build')})
            return

        def qsum(qs, pick):
            def f(p, s):
                qd = (self.side_file(p, s, 'q.json') or {}).get('queries', {})
                vals = [pick(qd[q]['warm_ms']) if (qd.get(q) or {}).get('warm_ms') else None for q in qs]
                return sum(vals) if vals and None not in vals else None
            return f
        for prof in c['profiles']:
            stem = f'K1-{prof}-'
            self.rule('G6-DEFAULT', f'K {prof} load seconds', stem, self.rounds(stem, lambda p, s: sidecar(p, s).get('ingest_seconds')), unit='s', profile=prof, default=True)
            self.rule('G6-DEFAULT', f'K {prof} load peak footprint', stem,
                      self.rounds(stem, lambda p, s: (self.step(p, s, 'ingest') or {}).get('peak_memory_footprint_bytes')), unit='bytes', profile=prof, default=True)
            self.row(f'K {prof} store W (folder_file_bytes)', stem, self.rounds(stem, lambda p, s: ((sidecar(p, s).get('snap') or {}).get('folder_file_bytes') or {}).get('bytes')), 'bytes')
            if not c['truth'][prof]:
                continue
            stem = f'K2-{prof}-'
            for name, qs in [('Q1-Q8', Q8)] + ([] if prof.startswith('real-') else [('Q12-Q23', Q_EXTRA)]):
                self.rule('G6-DEFAULT', f'K {prof} {name} sum of the warm medians', stem, self.rounds(stem, qsum(qs, med)), unit='ms', profile=prof, default=True)
                self.row(f'K {prof} {name} sum of the best warm runs', stem, self.rounds(stem, qsum(qs, min)), 'ms', 'none (the best run of each round, shown beside G6-DEFAULT)')
                for q in qs:
                    self.row(f'K {prof} {q}', stem, self.rounds(stem, qsum([q], med)), 'ms', 'none (reported; the sum carries G6-DEFAULT)')
            if not prof.startswith('real-'):
                self.row(f'K {prof} extra load seconds', stem, self.rounds(stem, lambda p, s: ((self.side_file(p, s, 'q.json') or {}).get('extra') or {}).get('extra_seconds')), 's')
        stem = f'K3-{small}-'
        self.rule('G6-DEFAULT', f'K live ({small}) seconds', stem, self.rounds(stem, lambda p, s: sidecar(p, s).get('ingest_seconds')), unit='s', profile=small, default=True)
        self.rule('G6-DEFAULT', f'K live ({small}) peak footprint', stem,
                  self.rounds(stem, lambda p, s: (self.step(p, s, 'live') or {}).get('peak_memory_footprint_bytes')), unit='bytes', profile=small, default=True)
        self.row(f'K live ({small}) upserts per second (higher is better)', stem, self.rounds(stem, lambda p, s: sidecar(p, s).get('upserts_per_sec')), 'upserts/s')
        for key in ['first_quarter_avg', 'last_quarter_avg', 'max']:
            self.row(f'K live ({small}) commit ms {key}', stem, self.rounds(stem, lambda p, s, key=key: (sidecar(p, s).get('commit_ms') or {}).get(key)), 'ms')

    def diagnostic_reasons(self):
        why = list(self.m['protocol']['deviations'])
        if (Path(self.m['work']) / 'checkpoints' / 'override.json').is_file():
            why.append('measure ran after a sentinel loss (--after-sentinel-loss)')
        return why

    def render(self, evidence_note=None):
        m = self.m
        diag = self.diagnostic_reasons() + ([evidence_note] if evidence_note else [])
        # A sentinel loss (pieces on against off) is not a loss of row K (pieces off on both sides): its rules keep
        # their verdicts then. Every other reason (the protocol, a dry run, unchecked evidence) labels every rule.
        whole = list(m['protocol']['deviations']) + ([evidence_note] if evidence_note else [])
        for r in self.rules:
            if whole or (diag and not r.get('default')):
                r['verdict'] = f"{r['verdict']} (diagnostic)"
        verdicts = [r['verdict'] for r in self.rules]
        overall = 'PASS' if verdicts and all(v == 'PASS' for v in verdicts) and not diag else 'NOT PASS'
        counts = {v: verdicts.count(v) for v in sorted(set(verdicts))}
        L = [f"# Gate 6 report: run {m['run_id']}", '']
        if m['dry']:
            L += ['**DRY RUN: tiny inputs, a busy machine allowed. No number in this file is a result.**', '']
        if diag:
            L += ['**DIAGNOSTIC: ' + '; '.join(diag) + '. No verdict here is an acceptance verdict.**', '']
        L += [f"Overall: **{overall}** ({', '.join(f'{k}: {v}' for k, v in counts.items())}). PASS needs every rule PASS, no row blocked or missing, the acceptance protocol, and a run that is not dry.", '',
              f"Commit {m['git']['commit']} (tree changed: {m['git']['dirty']}); variant {m['config']['variant']}; rounds: loads {m['config']['load_rounds']}, queries {m['config']['query_rounds']}, warm repeats {m['config']['query_repeats']}; scale {m['config']['scale_spans']:,} spans.",
              f"Rules: the frozen copy in the manifest (rules.json sha256 {m['rules']['sha256'][:16]}...). Statistic: {m['rules']['frozen']['statistic']}", '',
              'Binaries: ' + ', '.join(f"{b} {r['sha256'][:12]}" for b, r in m['binaries'].items()), '']
        if m.get('base'):
            L += [f"Base build (row K): commit {m['base']['commit']} (tree changed: {m['base']['dirty']}), checkout {m['base']['checkout']}; "
                  + ', '.join(f"{b} {r['sha256'][:12]}" for b, r in m['base']['binaries'].items()) + f"; rounds: {m['config']['default_rounds']}.",
                  'Row K has pieces off on both sides: its ratio is this build / the base build, its "off" column the base build, its "on" column this build.', '']
        L += ['## Rules', '', '| rule | scope | line | verdict | ratio per round | median ratio | off (K: base) | on (K: this build) | evidence |', '|---|---|---|---|---|---|---|---|---|']
        f = lambda x: '-' if x is None else ((f'{x:.0f}' if abs(x) >= 1000 else f'{x:.3f}') if isinstance(x, float) else str(x))
        for r in self.rules:
            ev = (r['files'][0] + (f" (+{len(r['files']) - 1})" if len(r['files']) > 1 else '')) if r.get('files') else '-'
            L.append(f"| {r['rule']} | {r['scope']} | {r.get('line', '-')} | {r['verdict']} | {' '.join(f(x) for x in r.get('rounds', []))} | {f(r.get('median_ratio'))} | {f(r.get('off_median'))} | {f(r.get('on_median'))} | {ev} |" + (f" {r['note']}" if r.get('note') else ''))
        L += ['', '## Other rows (no line, or reported for the record)', '', '| row | ratio per round | median ratio | off (K: base) | on (K: this build) | unit | rule |', '|---|---|---|---|---|---|---|']
        for r in self.rows:
            L.append(f"| {r['row']} | {' '.join(f(x) for x in r.get('rounds', []))} | {f(r.get('median_ratio'))} | {f(r.get('off', r.get('value')))} | {f(r.get('on'))} | {r.get('unit', '')} | {r.get('rule', '')}{' ' + r['note'] if r.get('note') else ''} |")
        L += ['', '## Blocked rows', ''] + [f"- {b['row']} (stage {b['stage']}): {b['blocker']}" for b in m['blocked']]
        L += ['', '## Pairs', '', '| pair | stage | row | round | order | attempt | ok | elapsed s | problems |', '|---|---|---|---|---|---|---|---|---|']
        for p in all_pairs(m):
            rec = self.ptr.get(p['pair_id'])
            if rec is None:
                L.append(f"| {p['pair_id']} | {p['stage']} | {p['row']} | {p['round']} | {','.join(p['order'])} | - | NOT RUN | - | - |")
                continue
            ok = 'yes' if self.valid(p) else ('STALE' if rec.get('ok') and not rec.get('invalid') else 'NO')
            el = sum(s.get('wall_seconds_outer', 0) for side in rec.get('sides', {}).values() for s in side['steps'])
            probs = {s: v['problems'] for s, v in rec.get('sides', {}).items() if v['problems']}
            if rec.get('invalid'):
                probs['evidence'] = rec['invalid']
            L.append(f"| {p['pair_id']} | {p['stage']} | {p['row']} | {p['round']} | {','.join(p['order'])} | {rec.get('attempt')} | {ok} | {el:.1f} | {probs or '-'} |")
        L += ['', 'Each pair: its attempts in trials/<pair>/a<N> (every step output and /usr/bin/time record), its result files in results/<pair>/a<N>, its record in checkpoints/<pair>/a<N>.json (the sha256 of every result file) and the pointer checkpoints/<pair>.json. Case texts are not in this file (ids and kinds only).']
        return '\n'.join(L) + '\n', overall


def cmd_report(a):
    path = Path(a.manifest)
    m = read_json(path)
    side = path.with_name(path.name + '.sha256')
    note = None
    if not side.exists() or side.read_text().split()[0] != sha256_file(path):
        if not a.diagnostic:
            die(f'{path}: its sha256 is not the one prepare wrote: the evidence is not checked (use --diagnostic for a labelled diagnostic report)', 3)
        note = 'the manifest is not the one prepare wrote'
    r = Report(m)
    r.build()
    text, overall = r.render(note)
    write_atomic(a.out, text)
    write_atomic(str(a.out) + '.json', {'overall': overall, 'rules': r.rules, 'rows': r.rows, 'run_id': m['run_id'], 'dry': m['dry'], 'protocol': m['protocol']})
    print(json.dumps({'report': str(a.out), 'overall': overall, 'rules': len(r.rules), 'rows': len(r.rows)}))


def main(argv=None):
    ap = argparse.ArgumentParser(prog='bench/gate6/run.py', description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest='cmd', required=True)
    p = sub.add_parser('prepare')
    p.add_argument('--bin-dir', required=True)
    p.add_argument('--data-root', required=True)
    p.add_argument('--work', required=True)
    p.add_argument('--manifest', required=True)
    p.add_argument('--variant', default=PROTOCOL['variant'])
    p.add_argument('--load-rounds', type=int, default=PROTOCOL['load_rounds'])
    p.add_argument('--query-rounds', type=int, default=PROTOCOL['query_rounds'])
    p.add_argument('--query-repeats', type=int, default=PROTOCOL['query_repeats'])
    p.add_argument('--seed', type=int, default=1)
    p.add_argument('--per-kind', type=int, default=PROTOCOL['per_kind'])
    p.add_argument('--profiles', default=None)
    p.add_argument('--scale-spans', type=int, default=PROTOCOL['scale_spans'])
    p.add_argument('--stress-secs', type=int, default=PROTOCOL['stress_secs'])
    p.add_argument('--max-load', type=float, default=PROTOCOL['max_load'])
    p.add_argument('--cpu-busy-pct', type=float, default=PROTOCOL['cpu_busy_pct'])
    p.add_argument('--monitor-seconds', type=float, default=PROTOCOL['monitor_seconds'])
    p.add_argument('--step-cap-seconds', type=int, default=4 * 3600)
    p.add_argument('--slot', default=None, help='the heavy-job wrapper for prepare, verify and dry runs (default ~/magpie-work-notes/slot.sh if it exists; "none": no wrapper)')
    p.add_argument('--slots-dir', default=None, help='the slot folders the window holds (default ~/magpie-work-notes/slots if it exists; "none")')
    p.add_argument('--dry', action='store_true', help='tiny settings for a check of the harness; pre-flight problems are recorded, not enforced; nothing is a result')
    p.add_argument('--base-bin-dir', default=None, help='row K: the four release binaries of the base commit, built in their own CARGO_TARGET_DIR')
    p.add_argument('--base-checkout', default=None, help='row K: the checkout (worktree) of the base commit they were built from; it must stay until the window is done')
    p.add_argument('--default-rounds', type=int, default=PROTOCOL['default_rounds'], help='row K: paired rounds of each load and query row')
    p.add_argument('--f3-writer-bytes', type=int, default=PROTOCOL['f3_writer_bytes'], help='row F3: the W of the writer (another value than the protocol is a deviation)')
    p.add_argument('--f4-writer-bytes', type=int, default=PROTOCOL['f4_writer_bytes'], help='row F4: the W of the writer (another value than the protocol is a deviation)')
    for name in ['verify', 'preflight', 'sentinel', 'measure', 'cleanup']:
        q = sub.add_parser(name)
        q.add_argument('--manifest', required=True)
        q.add_argument('--keep-going', action='store_true', help='go on after a failed step (never after a wrong answer, an option mismatch or a busy machine)')
        q.add_argument('--only', default=None, help='measure: only these groups (prefixes: BCDJ-small, EFG, H, I, K, X; K alone needs no sentinel)')
        q.add_argument('--after-sentinel-loss', action='store_true', help='measure after a sentinel loss: the whole run is DIAGNOSTIC')
        q.add_argument('--test-build-json', default=None, help='verify: the output of cargo test --release --no-run --message-format=json')
    e = sub.add_parser('extend')
    e.add_argument('--manifest', required=True)
    e.add_argument('--stem', required=True, help='the row: pair id without its round number, e.g. C2-real-wildchat-')
    e.add_argument('--rounds', type=int, default=2)
    r = sub.add_parser('report')
    r.add_argument('--manifest', required=True)
    r.add_argument('--out', required=True)
    r.add_argument('--diagnostic', action='store_true', help='a labelled report even when the manifest does not match its sha256')
    a = ap.parse_args(argv)
    {'prepare': cmd_prepare, 'verify': cmd_verify, 'preflight': cmd_preflight, 'sentinel': cmd_sentinel, 'measure': cmd_measure,
     'cleanup': cmd_cleanup, 'extend': cmd_extend, 'report': cmd_report}[a.cmd](a)


if __name__ == '__main__':
    main()
