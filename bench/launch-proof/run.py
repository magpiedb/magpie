#!/usr/bin/env python3
"""The launch proof campaign's orchestrator (docs/launch-proof.md). Standard library only; run it with `python3 -I`.

    python3 -I bench/launch-proof/run.py plan      [--dry] [--window W ...] [--only ID,...] [--sizes F] [--set k=v ...]
    python3 -I bench/launch-proof/run.py preflight [--dry] [--run-dir D]
    python3 -I bench/launch-proof/run.py run       [--dry] [--run-dir D] [--window W ...] [--only ID,...] [--again ID,...]
                                                    [--sizes F] [--set k=v ...] [--plant ID=KIND ...] [--data-from DIR]
                                                    [--docker as-is|start-and-quit] [--quiet-wait-min 30]
    python3 -I bench/launch-proof/run.py report    --run-dir D

Rows run in a FIXED order (setup, window 0, 1, 2, any, aws, last; inside a window the Docker rows last). Each row:
its needs (a merged branch, an OS, data, Docker on or off, free disk), a preflight (timed: AC power, load < 2, no
other heavy-job slot, no busy process; dry: recorded, not enforced), its steps through ~/magpie-work-notes/slot.sh
(dry: `nice -n 15` too), a log and the exit code of every step in rows/<id>/, then its verifier. Statuses:

    PASS     every answer checked and every target met
    LOSS     every answer checked, a target missed (a measured loss: the numbers are shown, with the target)
    FAIL     a wrong or unchecked answer, a crash, a missing result: NO number of the row is shown, ever
    NOT RUN  a need was not met (the reason is written): not merged, AWS only, the disk guard, not quiet, no data

A row with PASS, LOSS or FAIL is skipped when the same run folder runs again (resumable); a NOT RUN row is tried
again (its need may be met now); --again ID,... runs a row again. A timed run copies the result files of PASS and LOSS rows to
results/launch-proof/<date>/<id>/ after a scan for private text; a dry run never writes into results/.
"""

import argparse
import datetime
import hashlib
import importlib.util
import json
import os
import platform
import re
import shlex
import shutil
import signal
import statistics
import subprocess
import sys
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parent.parent
NOTES = Path.home() / "magpie-work-notes"
SLOT = NOTES / "slot.sh"
SDK26 = Path("/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk")
FINAL = ("PASS", "LOSS", "FAIL", "NOT RUN")
DONE = ("PASS", "LOSS", "FAIL")
WINDOWS = ("setup", "0", "1", "2", "any", "aws", "last")
DRY_LABEL = "dry, busy machine"
TIMED_LABEL = "timed, quiet machine"
ANSWERS_LABEL = "answers only, busy machine: its times are not results"
RUN_LABEL = "timed rows on a quiet machine; window any rows: answers only, busy machine"
GB = 1_000_000_000

# ----------------------------------------------------------------------------------------------------------------
# small helpers


def now():
    return datetime.datetime.now().astimezone().isoformat(timespec="seconds")


def load_json(p):
    try:
        with open(p, "rb") as f:
            return json.load(f)
    except (OSError, ValueError):
        return None


def write_json(p, v):
    p = Path(p)
    p.parent.mkdir(parents=True, exist_ok=True)
    tmp = p.with_name(p.name + ".tmp")
    with open(tmp, "w") as f:
        json.dump(v, f, indent=2, sort_keys=False)
        f.write("\n")
    os.replace(tmp, p)


def sha256_file(p, limit=None):
    h = hashlib.sha256()
    with open(p, "rb") as f:
        while True:
            b = f.read(1 << 20)
            if not b:
                break
            h.update(b)
    return h.hexdigest()


def free_bytes(p):
    p = Path(p)
    while not p.exists():
        p = p.parent
    st = os.statvfs(p)
    return st.f_bavail * st.f_frsize


def load1():
    try:
        return os.getloadavg()[0]
    except OSError:
        return None


def num(s):
    """1K = 1,000; 3M = 3,000,000; 1G = 1e9 (decimal, as the research report)."""
    if isinstance(s, (int, float)):
        return int(s)
    m = re.fullmatch(r"\s*(\d+(?:\.\d+)?)\s*([kKmMgG]?)\s*", str(s))
    if not m:
        raise ValueError(f"not a number: {s!r}")
    mult = {"": 1, "k": 1000, "m": 1_000_000, "g": 1_000_000_000}[m.group(2).lower()]
    return int(float(m.group(1)) * mult)


def short(n):
    """3000000 -> 3M, 5000 -> 5K, 1000000000 -> 1G (names of the scale rows)."""
    for div, s in ((1_000_000_000, "G"), (1_000_000, "M"), (1000, "K")):
        if n % div == 0 and n >= div:
            return f"{n // div}{s}"
    return str(n)


def fmt(v):
    if isinstance(v, float):
        if v == 0:
            return "0"
        a = abs(v)
        if a >= 1000:
            return f"{v:,.0f}"
        if a >= 10:
            return f"{v:.1f}"
        if a >= 1:
            return f"{v:.2f}"
        return f"{v:.3g}"
    if isinstance(v, int) and not isinstance(v, bool):
        return f"{v:,}"
    return str(v)


def headline_text(h):
    if not h:
        return ""
    return "; ".join(f"{k} {fmt(v)}" for k, v in h.items())


def get(d, *path, default=None):
    for k in path:
        if isinstance(d, dict) and k in d:
            d = d[k]
        elif isinstance(d, list) and isinstance(k, int) and -len(d) <= k < len(d):
            d = d[k]
        else:
            return default
    return d


def median(xs):
    xs = [x for x in xs if isinstance(x, (int, float))]
    return statistics.median(xs) if xs else None


# ----------------------------------------------------------------------------------------------------------------
# sizes: every load and size of the campaign is a parameter (bench/launch-proof/sizes.json, --set to change one)


def load_sizes(path, sets):
    s = load_json(path)
    if s is None:
        raise SystemExit(f"run.py: cannot read the sizes file {path}")
    for kv in sets or []:
        if "=" not in kv:
            raise SystemExit(f"run.py: --set {kv!r}: use key.sub=JSON (for example scale.spans=[3000000,10000000])")
        k, v = kv.split("=", 1)
        try:
            val = json.loads(v)
        except ValueError:
            val = v
        d = s
        parts = k.split(".")
        for p in parts[:-1]:
            if not isinstance(d.get(p), dict):
                raise SystemExit(f"run.py: --set {k}: {p} is not a section of the sizes file")
            d = d[p]
        if parts[-1] not in d:
            raise SystemExit(f"run.py: --set {k}: no such size (a typo would be ignored silently otherwise)")
        d[parts[-1]] = val
    return s


# ----------------------------------------------------------------------------------------------------------------
# the run context


class Ctx:
    def __init__(self, run_dir, dry, sizes, sizes_path, plants=None, data_from=None, repo=REPO, docker_mode="as-is",
                 quiet_wait_min=30.0, readings=None):
        self.run = Path(run_dir)
        self.dry = dry
        self.sizes = sizes
        self.sizes_path = Path(sizes_path)
        self.plants = plants or {}
        self.data_from = Path(data_from) if data_from else None
        self.repo = Path(repo)
        self.target = self.run / "target"
        self.bin = self.target / "release"
        self.stree = self.run / "stress-tree"
        self.sbin = self.run / "target-stress" / "release"
        self.label = DRY_LABEL if dry else TIMED_LABEL
        self.os = platform.system()
        self.docker_mode = docker_mode
        self.quiet_wait_min = quiet_wait_min
        self.readings = readings  # tests: a function that replaces the machine readings
        self.started_docker = False

    def rowdir(self, rid):
        return self.run / "rows" / rid

    def exe(self, name):
        return str(self.bin / name)

    def data(self, profile):
        return self.repo / "data" / profile

    def plant(self, rid):
        return self.plants.get(rid, "none")


class Step:
    def __init__(self, name, argv, cwd=None, env=None, timeout=4 * 3600, slot=True, nice=True, ok=(0,), after=None, result=None,
                 before=None):
        self.result = result  # the result file (in the row folder) this step writes
        self.before = before  # a function (ctx, rowdir) run in this process just before the step
        self.name = name
        self.argv = [str(a) for a in argv]
        self.cwd = Path(cwd) if cwd else None
        self.env = {k: str(v) for k, v in (env or {}).items()}
        self.timeout = timeout
        self.slot = slot
        self.nice = nice
        self.ok = ok
        self.after = after  # a function (ctx, rowdir, exit) run after the step in this process (move a file, delete a store)


def outcome(status, why="", headline=None, sources=(), detail=None):
    assert status in FINAL
    if status in ("FAIL", "NOT RUN"):
        headline = None  # a FAIL or NOT RUN never shows a number
    return {"status": status, "why": why, "headline": headline or None, "sources": [str(s) for s in sources],
            "detail": detail}


class Row:
    def __init__(self, id, window, title, proves, steps, verify, data=(), docker=None, needs=(), est="", disk_gb=None,
                 prepare=None, quiet=None, kind="", deps=()):
        self.id = id
        self.window = window
        self.title = title
        self.proves = proves
        self.steps = steps  # ctx, rowdir -> [Step]
        self.verify = verify  # ctx, rowdir, exits -> outcome
        self.data = tuple(data)
        self.docker = docker  # None (do not care), "off", "on"
        self.needs = tuple(needs)  # each: ctx -> None or the reason it cannot run
        self.est = est
        self.disk_gb = disk_gb  # ctx -> GB of free disk the row needs (the row is NOT RUN without it)
        self.prepare = prepare  # ctx, rowdir -> None or a NOT RUN reason (in this process, before the steps)
        self.quiet = quiet if quiet is not None else window in ("0", "1", "2", "aws")
        self.kind = kind
        self.deps = tuple(deps)  # rows whose results this one reads


# ----------------------------------------------------------------------------------------------------------------
# needs


def need_file(rel, why):
    def f(ctx):
        return None if (ctx.repo / rel).exists() else f"{rel} is not in this checkout ({why})"
    return f


def need_macos(ctx):
    return None if ctx.os == "Darwin" else "macOS only (hdiutil disk images)"


def need_minio(ctx):
    p = Path(os.path.expanduser(ctx.sizes["s3"]["minio"]))
    return None if p.exists() else f"no MinIO binary at {p}"


def need_data(ctx, profiles):
    miss = [p for p in profiles if not (ctx.data(p) / "spans.ndjson").exists() or not (ctx.data(p) / "truth.json").exists()]
    if miss:
        return "no data for " + ", ".join(miss) + " (row B1-data makes the generated ones; real-* need --data-from)"
    return None


def need_rows(ctx, ids, ok=("PASS", "LOSS")):
    bad = []
    for i in ids:
        st = load_json(ctx.rowdir(i) / "status.json") or {}
        if st.get("status") not in ok:
            bad.append(f"{i} ({st.get('status', 'not run')})")
    return ("needs the results of " + ", ".join(bad)) if bad else None


# ----------------------------------------------------------------------------------------------------------------
# verifiers


def exits_ok(exits):
    return bool(exits) and all(e.get("ok") for e in exits)


def first_bad(exits):
    for e in exits:
        if not e.get("ok"):
            return f"step {e['step']} ended with {e.get('exit')}"
    return "no step ran"


def check_names(r, bad_only=True):
    return [c.get("name") for c in r.get("checks", []) if not bad_only or c.get("ok") is not True]


def proof_status(r, exit_code):
    """The rule of a magpie-proof result: (status, why). Exit 0 + pass = PASS; answers checked + a missed target =
    LOSS (exit 1); anything else FAIL."""
    if r is None:
        return "FAIL", f"no result file (exit {exit_code})"
    if r.get("tool") != "magpie-proof":
        return "FAIL", "not a magpie-proof result"
    checks = r.get("checks") or []
    if not checks:
        return "FAIL", "the result has no checks"
    if exit_code == 0 and r.get("pass") is True and all(c.get("ok") is True for c in checks) and "measured" in r:
        return "PASS", ""
    answers = [c for c in checks if c.get("kind") != "target"]
    if (exit_code == 1 and r.get("pass") is False and r.get("answers_checked") is True and answers
            and all(c.get("ok") is True for c in answers) and "measured" in r and r.get("missed_targets")):
        return "LOSS", "target missed: " + ", ".join(r["missed_targets"])
    return "FAIL", "checks failed: " + ", ".join(n for n in check_names(r) if n) if check_names(r) else f"exit {exit_code}"


def v_proof(names=("result.json",), headline=None):
    """One or more magpie-proof results, all PASS (or LOSS) for the row to pass."""
    def verify(ctx, d, exits):
        statuses, whys, heads, srcs = [], [], {}, []
        if not exits:
            return outcome("FAIL", "no step ran")
        for i, n in enumerate(names):
            r = load_json(d / n)
            code = next((e.get("exit") for e in exits if e.get("result") == n), exits[min(i, len(exits) - 1)].get("exit"))
            st, why = proof_status(r, code)
            statuses.append(st)
            if why:
                whys.append(f"{n}: {why}")
            srcs.append(d / n)
            if st in ("PASS", "LOSS"):
                h = (headline or h_generic)(r["measured"])
                for k, v in h.items():
                    heads[(n.replace("result-", "").replace(".json", "") + " " + k) if len(names) > 1 else k] = v
        if "FAIL" in statuses:
            return outcome("FAIL", "; ".join(whys), sources=srcs)
        if "LOSS" in statuses:
            return outcome("LOSS", "; ".join(whys), heads, srcs)
        return outcome("PASS", "", heads, srcs)
    return verify


def h_generic(m, limit=10):
    out = {}
    for k, v in m.items():
        if isinstance(v, (int, float)) and not isinstance(v, bool):
            out[k] = v
        if len(out) >= limit:
            break
    return out


def h_ingest(m):
    b = m.get("best_step") or {}
    out = {
        "best accepted spans/s": b.get("accepted_spans_per_s"),
        "at clients": b.get("clients"),
        "wire MB/s": b.get("accepted_wire_mb_per_s"),
        "p99 ms": get(b, "latency_ms_of_accepted", "p99"),
        "server CPU us/span": b.get("server_cpu_us_per_accepted_span"),
        "server peak MB": max((s.get("server_peak_footprint_mb") or 0) for s in m.get("steps", [{}])),
        "accepted spans read back": get(m, "read_back", "acked_spans"),
    }
    f = m.get("first_step_with_refusals")
    out["first refusals at clients"] = f.get("clients") if f else "none"
    if m.get("stopped_early"):
        out["stopped"] = m["stopped_early"].get("why")
    return {k: v for k, v in out.items() if v is not None}


def h_rates(m):
    out = {}
    for s in m.get("steps", []):
        r = s.get("rate_asked")
        out[f"{fmt(r)}/s asked: accepted spans/s"] = s.get("accepted_spans_per_s")
        out[f"{fmt(r)}/s: p99 ms"] = get(s, "latency_ms_of_accepted", "p99")
        out[f"{fmt(r)}/s: server cores"] = s.get("server_cpu_cores")
        out[f"{fmt(r)}/s: server peak MB"] = s.get("server_peak_footprint_mb")
    out["accepted spans read back"] = get(m, "read_back", "acked_spans")
    return {k: v for k, v in out.items() if v is not None}


def v_scale(ctx, d, exits):
    r = load_json(d / "scale.json")
    first = exits[0] if exits else None
    if first is None:
        return outcome("FAIL", "no step ran")
    if first.get("exit") == 2:
        return outcome("NOT RUN", "magpie-scale refused to start: its disk guard (free disk < factor x raw + minimum)")
    if first.get("exit") == 3:
        return outcome("FAIL", "magpie-scale's watchdog stopped it (free disk under the limit, or RSS over --max-rss-gb)")
    if r is None:
        return outcome("FAIL", "no scale.json")
    bad_q = sorted(k for k, q in (r.get("queries") or {}).items() if q.get("ok") is not True)
    if first.get("exit") != 0 or r.get("ok") is not True or bad_q or not r.get("queries"):
        return outcome("FAIL", "magpie-scale checks failed" + (": " + ", ".join(bad_q) if bad_q else ""), sources=[d / "scale.json"])
    if not exits_ok(exits):
        return outcome("FAIL", first_bad(exits), sources=[d / "scale.json"])
    sb = load_json(d / "store-bytes.json")
    st, why = proof_status(sb, next((e.get("exit") for e in exits if e.get("result") == "store-bytes.json"), None))
    if st != "PASS":
        return outcome("FAIL", "store-bytes: " + why, sources=[d / "scale.json", d / "store-bytes.json"])
    for extra in ("pages", "segments", "scores", "delete", "retention"):
        x = load_json(d / f"{extra}.json") if (d / f"{extra}.json").exists() else None
        if x is not None and (x.get("pass") is False or x.get("ok") is False):
            return outcome("FAIL", f"magpie-scale {extra}: a check failed", sources=[d / f"{extra}.json"])
    spans = get(r, "counts", "store_spans") or get(r, "flags", "spans")
    m = sb["measured"]
    h = {
        "spans": spans,
        "ingest spans/s": r.get("ingest_spans_per_sec"),
        "ingest MB/s": r.get("ingest_mb_per_sec"),
        "L bytes/span": m["published_file_bytes"] / spans if spans else None,
        "A bytes/span": m["folder_allocated_bytes"] / spans if spans else None,
        "raw bytes/span": (r.get("raw_bytes") or 0) / spans if spans else None,
        "peak RSS MB": r.get("peak_rss_mb"),
    }
    for q in ("Q1", "Q2", "Q5", "Q6"):
        if q in r.get("queries", {}):
            h[f"{q} warm median ms"] = r["queries"][q].get("warm_median_ms")
    srcs = [d / "scale.json", d / "store-bytes.json"] + [d / f"{x}.json" for x in ("pages", "segments", "scores", "delete", "retention") if (d / f"{x}.json").exists()]
    return outcome("PASS", "", {k: v for k, v in h.items() if v is not None}, srcs)


def v_stress(names):
    def verify(ctx, d, exits):
        srcs, heads = [], {}
        for n in names:
            r = load_json(d / n)
            srcs.append(d / n)
            if r is None:
                return outcome("FAIL", f"no {n}")
            if r.get("pass") is not True:
                return outcome("FAIL", f"{n}: pass is not true", sources=srcs)
            for k in ("kills", "lost", "spans", "footprint_mb"):
                if isinstance(r.get(k), (int, float)):
                    heads[f"{n.replace('stress-', '').replace('.json', '')} {k}"] = r[k]
        if not exits_ok(exits):
            return outcome("FAIL", first_bad(exits), sources=srcs)
        return outcome("PASS", "", heads, srcs)
    return verify


def v_exits(marker=None, sources=("log.txt",)):
    def verify(ctx, d, exits):
        if not exits_ok(exits):
            return outcome("FAIL", first_bad(exits), sources=[d / s for s in sources])
        if marker:
            text = (d / "log.txt").read_text(errors="replace") if (d / "log.txt").exists() else ""
            if marker not in text:
                return outcome("FAIL", f"the log has no {marker!r} line", sources=[d / "log.txt"])
        return outcome("PASS", "", {"steps passed": len(exits)}, [d / s for s in sources])
    return verify


def v_import(profile):
    def verify(ctx, d, exits):
        r = load_json(d / "results" / f"import-{profile}.json")
        src = d / "results" / f"import-{profile}.json"
        if r is None:
            return outcome("FAIL", "no import result")
        checks = r.get("checks") or {}
        bad = sorted(k for k, v in checks.items() if v is not True)
        if not checks or bad or not exits_ok(exits):
            return outcome("FAIL", "import checks failed: " + ", ".join(bad) if bad else first_bad(exits), sources=[src])
        return outcome("PASS", "", {"checks": len(checks), "peak memory MB": r.get("memory_mb") if isinstance(r.get("memory_mb"), (int, float)) else None}, [src])
    return verify


def bench_result_ok(r):
    """A bench/magpie (or rival) result: every query has status ok (or a declared unsupported)."""
    if not r or not r.get("queries"):
        return False, ["no queries"]
    bad = sorted(k for k, q in r["queries"].items() if q.get("status") not in ("ok", "unsupported") or (q.get("status") == "ok" and q.get("ok") is False))
    return not bad, bad


def v_mask(ctx, d, exits):
    s = ctx.sizes["mask"]
    rounds = s["rounds"]
    heads, srcs = {}, []
    for p in s["profiles"]:
        times = {"off": [], "on": []}
        for rnd in range(1, rounds + 1):
            for mode in ("off", "on"):
                f = d / "results" / f"r{rnd}-{mode}" / f"magpie-zstd9-b1048576{'-mask' if mode == 'on' else ''}-{p}.json"
                r = load_json(f)
                srcs.append(f)
                ok, bad = bench_result_ok(r)
                if not ok:
                    return outcome("FAIL", f"{f.name}: queries not ok: {', '.join(bad)}", sources=srcs)
                if mode == "on" and not r.get("mask"):
                    return outcome("FAIL", f"{f.name}: the result does not say the load was masked", sources=srcs)
                times[mode].append(r.get("ingest_seconds"))
        off, on = median(times["off"]), median(times["on"])
        heads[f"{p}: load s, mask off (median of {rounds})"] = off
        heads[f"{p}: load s, mask on"] = on
        if off and on:
            heads[f"{p}: mask cost % (derived: on/off - 1)"] = (on / off - 1) * 100
    if not exits_ok(exits):
        return outcome("FAIL", first_bad(exits), sources=srcs)
    return outcome("PASS", "", heads, srcs)


# --- the race (bench/run-fair.sh) -------------------------------------------------------------------------------

def race_plan(ctx, which):
    """The run-fair.sh calls of a race row: [(lane, profile, part, ONLY or None)]."""
    s = ctx.sizes["race"]
    out = []
    if which == "nodocker":
        for p in s["window1_profiles"]:
            out.append(("pinned", p, "nodocker", None))
            if not ctx.dry:
                out.append(("latest", p, "nodocker", "lancedb"))
    elif which == "docker":
        for p in s["window1_profiles"]:
            if ctx.dry:
                out.append(("pinned", p, "docker", s["dry_docker_engines"]))
                continue
            out.append(("pinned", p, "docker", s["docker_engines_real"] if p.startswith("real-") else s["docker_engines"]))
            out.append(("latest", p, "docker", "greptimedb" if p.startswith("real-") else s["latest_docker_engines"]))
    elif which == "heavy-nodocker":
        for p in s["window2_profiles"]:
            out.append(("pinned", p, "nodocker", None))
            if not ctx.dry:
                out.append(("latest", p, "nodocker", "lancedb"))
    elif which == "heavy-docker":
        for p in s["window2_profiles"]:
            if ctx.dry:
                out.append(("pinned", p, "docker", s["dry_docker_engines"]))
                continue
            out.append(("pinned", p, "docker", s["docker_engines"]))
            out.append(("latest", p, "docker", s["latest_docker_engines"]))
    return out


def race_steps(which):
    def steps(ctx, d):
        out = []
        for lane, p, part, only in race_plan(ctx, which):
            env = {"RESULTS": d / "results" / lane, "LANE": lane}
            if only:
                env["ONLY"] = only
            if ctx.dry:
                env["FAIR_UNTIMED"] = "1"
                # a dry race checks answers only: a small server lane fits the capped Docker VM of this Mac (4 CPUs,
                # ~6 GB); a timed race keeps the lane's 8 CPUs and 6g (bench/lane.sh), so its VM needs more
                env["SERVER_CPUS"] = "2"
                env["SERVER_MEM"] = "2g"
            # an untimed run is never publishable, so run-fair.sh ends with 1 also when every step passed: in a dry
            # run the manifest decides (v_race); 2 (refused, setup) still stops the row
            out.append(Step(f"race {lane} {p} {part}", ["sh", "bench/run-fair.sh", p, part], cwd=ctx.repo, env=env,
                            timeout=12 * 3600, ok=(0, 1) if ctx.dry else (0,)))
        return out
    return steps


def manifest_problems(m, dry):
    """What keeps a fair-race manifest from counting: [] when it counts."""
    if m is None:
        return ["no manifest"]
    probs = []
    allowed = {"UNTIMED"} if dry else set()
    codes = set((m.get("summary") or {}).get("codes") or {})
    if codes - allowed:
        probs.append("codes " + ",".join(sorted(codes - allowed)))
    if dry and m.get("untimed") is not True:
        probs.append("a dry race must be untimed")
    if not dry and (m.get("summary") or {}).get("publishable") is not True:
        probs.append("not publishable")
    for st in m.get("steps") or []:
        bad = [c for c in st.get("codes") or [] if c not in allowed]
        if bad:
            probs.append(f"{st.get('step')}: {','.join(bad)}")
        qb = [q for q, v in (st.get("statuses") or {}).items() if v not in ("ok", "unsupported")]
        if qb:
            probs.append(f"{st.get('step')}: {','.join(qb)}")
    if not m.get("steps"):
        probs.append("no steps")
    return probs


def v_race(which):
    def verify(ctx, d, exits):
        srcs, heads, probs = [], {}, []
        for lane, p, part, only in race_plan(ctx, which):
            f = d / "results" / lane / f"manifest-{p}-{part}.json"
            srcs.append(f)
            m = load_json(f)
            pr = manifest_problems(m, ctx.dry)
            for st in (m or {}).get("steps") or []:
                if st.get("result_sha256") and sha256_file(f.parent / st["result_file"]) != st["result_sha256"]:
                    pr.append(f"{st['result_file']} changed after its manifest")
            if pr:
                probs.append(f"{lane} {p} {part}: " + "; ".join(pr[:5]))
            else:
                heads[f"{lane} {p} {part}: steps ok"] = len(m["steps"])
        if probs:
            return outcome("FAIL", " | ".join(probs), sources=srcs)
        if not exits_ok(exits):
            return outcome("FAIL", first_bad(exits), sources=srcs)
        return outcome("PASS", "", heads, srcs)
    return verify


def race_results(ctx, rows, profile):
    """Every result of `profile` that a counted manifest of the race rows lists: [(engine label, result, path)]."""
    out = []
    for rid in rows:
        d = ctx.rowdir(rid)
        for mf in sorted((d / "results").glob(f"*/manifest-{profile}-*.json")):
            m = load_json(mf)
            if manifest_problems(m, ctx.dry):
                continue
            lane = mf.parent.name
            for st in m["steps"]:
                f = mf.parent / st["result_file"]
                r = load_json(f)
                if r is None or (r.get("profile") not in (None, profile)):
                    continue
                if sha256_file(f) != st.get("result_sha256"):
                    continue  # a file changed after its manifest: never counted
                eng = r.get("engine") or st["step"].split(":")[0]
                out.append((eng if lane == "pinned" else f"{eng} ({lane})", r, f))
    return out


def q_median(q):
    if not q or q.get("status") != "ok" or q.get("ok") is False:
        return None
    if isinstance(q.get("warm_median_ms"), (int, float)):
        return q["warm_median_ms"]
    return median(q.get("warm_ms") or [])


def v_claim_speed(queries, title):
    """PASS when Magpie's warm median is the lowest of every rival product on every query of the group and every
    table profile; LOSS (numbers shown) otherwise. Only results of counted manifests take part."""
    def verify(ctx, d, exits):
        not_rivals = set(ctx.sizes["race"].get("not_rivals", []))
        heads, losses, srcs = {}, [], []
        profiles = ctx.sizes["race"]["table_profiles"]
        for p in profiles:
            res = race_results(ctx, ("R1-race-nodocker", "R2-race-docker"), p)
            mag = [(e, r, f) for e, r, f in res if e == "magpie"]
            if not mag:
                return outcome("FAIL", f"no counted Magpie result for {p}")
            srcs += [f for _, _, f in res]
            for q in queries:
                mq = min((x for x in (q_median(r["queries"].get(q)) for _, r, _ in mag) if x is not None), default=None)
                if mq is None:
                    return outcome("FAIL", f"{p} {q}: Magpie has no checked answer", sources=srcs)
                best = None
                for e, r, f in res:
                    if e == "magpie" or e.split(" ")[0] in not_rivals:
                        continue
                    t = q_median((r.get("queries") or {}).get(q))
                    if t is not None and (best is None or t < best[1]):
                        best = (e, t)
                heads[f"{p} {q} Magpie ms"] = mq
                if best:
                    heads[f"{p} {q} best rival"] = f"{best[0]} {fmt(best[1])} ms"
                    heads[f"{p} {q} rival/Magpie (derived)"] = best[1] / mq if mq else None
                    if best[1] < mq:
                        losses.append(f"{p} {q}: {best[0]} is faster")
        heads = {k: v for k, v in heads.items() if v is not None}
        if losses:
            return outcome("LOSS", "; ".join(losses), heads, srcs)
        return outcome("PASS", "", heads, srcs)
    return verify


def at_rest(r):
    for s in get(r, "disk_inventory", "snapshots", default=[]) or []:
        if s.get("phase") == "at-rest" and s.get("complete"):
            return get(s, "published_file_bytes", "bytes"), get(s, "folder_allocated_bytes", "bytes")
    return None, None


def v_claim_disk(ctx, d, exits):
    """Magpie's L at rest against Quickwit's on each table profile; the launch bar (docs/LAUNCH.md 15a): within
    `race.disk_bar` (1.05 = 5%) on every one. A and the ratio are shown."""
    bar = ctx.sizes["race"]["disk_bar"]
    heads, losses, srcs = {}, [], []
    profiles = ctx.sizes["race"]["table_profiles"]
    for p in profiles:
        res = race_results(ctx, ("R1-race-nodocker", "R2-race-docker"), p)
        mag = [(r, f) for e, r, f in res if e == "magpie"]
        qw = [(r, f) for e, r, f in res if e == "quickwit"]
        if not mag or not qw:
            return outcome("FAIL", f"{p}: no counted {'Magpie' if not mag else 'Quickwit'} result")
        (mr, mf), (qr, qf) = mag[0], qw[0]
        srcs += [mf, qf]
        ml, ma = at_rest(mr)
        ql, qa = at_rest(qr)
        if not ml or not ql:
            return outcome("FAIL", f"{p}: no at-rest L for {'Magpie' if not ml else 'Quickwit'}", sources=srcs)
        heads[f"{p} Magpie L bytes"] = ml
        heads[f"{p} Quickwit L bytes"] = ql
        heads[f"{p} L ratio (derived: Magpie/Quickwit)"] = ml / ql
        if ma and qa:
            heads[f"{p} A ratio (derived)"] = ma / qa
        if ml / ql > bar:
            losses.append(f"{p}: L is {fmt((ml / ql - 1) * 100)}% over Quickwit (bar {fmt((bar - 1) * 100)}%)")
    if losses:
        return outcome("LOSS", "; ".join(losses), heads, srcs)
    return outcome("PASS", "", heads, srcs)


def v_claim_load(ctx, d, exits):
    heads, losses, srcs = {}, [], []
    not_rivals = set(ctx.sizes["race"].get("not_rivals", []))
    for p in ctx.sizes["race"]["table_profiles"]:
        res = race_results(ctx, ("R1-race-nodocker", "R2-race-docker"), p)
        srcs += [f for _, _, f in res]
        mag = [r.get("ingest_seconds") for e, r, f in res if e == "magpie" and isinstance(r.get("ingest_seconds"), (int, float))]
        if not mag:
            return outcome("FAIL", f"{p}: no counted Magpie load time")
        best = min(((e, r["ingest_seconds"]) for e, r, f in res if e != "magpie" and e.split(" ")[0] not in not_rivals
                    and isinstance(r.get("ingest_seconds"), (int, float))), key=lambda x: x[1], default=None)
        heads[f"{p} Magpie load s"] = min(mag)
        if best:
            heads[f"{p} fastest rival load"] = f"{best[0]} {fmt(best[1])} s"
            if best[1] < min(mag):
                losses.append(f"{p}: {best[0]} loads faster")
    if losses:
        return outcome("LOSS", "; ".join(losses), heads, srcs)
    return outcome("PASS", "", heads, srcs)


# ----------------------------------------------------------------------------------------------------------------
# the rows


def proof_cmd(ctx, d, sub, args, out="result.json", work="work"):
    argv = [ctx.exe("magpie-proof"), sub, "--server", ctx.exe("magpie-server"), "--work", d / work, "--out", d / out,
            "--label", ctx.label]
    p = ctx.plant(d.name)
    if p in ("lost", "wrong", "refused"):  # the tool's own plants; corrupt and missing are the orchestrator's
        argv += ["--plant", p]
    return argv + [str(a) for a in args]


def proof_step(ctx, d, name, sub, args, out="result.json", work="work", timeout=4 * 3600):
    return Step(name, proof_cmd(ctx, d, sub, args, out, work), cwd=d, timeout=timeout, result=out)


def ingest_args(ctx, size):
    s = ctx.sizes["ingest"]
    if size == "50k":
        return ["--steps", ",".join(map(str, s["steps_50k"])), "--step-secs", s["step_secs_50k"],
                "--batch-traces", s["batch_traces_50k"], "--span-bytes", 50000, "--min-free-gb", s["min_free_gb"]]
    return ["--steps", ",".join(map(str, s["steps"])), "--step-secs", s["step_secs"], "--batch-traces", s["batch_traces"],
            "--spans-per-trace", s["spans_per_trace"], "--span-bytes", 1000, "--min-free-gb", s["min_free_gb"]]


def stress_step(ctx, d, name, args, result, timeout=6 * 3600):
    """magpie-stress runs in the scratch tree (its result path is fixed at build to <tree>/results); the result file
    is moved into the row folder after the step, and a stale one is removed before it."""
    src = ctx.stree / "results" / result

    def before(ctx2, d2):
        if src.exists():
            src.unlink()  # a stale file of an earlier run in the scratch tree

    def after(ctx2, d2, code):
        if src.exists():
            shutil.move(str(src), str(d / result))
    return Step(name, [ctx.sbin / "magpie-stress"] + list(args), cwd=ctx.stree, timeout=timeout, after=after, result=result,
                before=before)


def scale_rows(ctx):
    s = ctx.sizes["scale"]
    rows = []
    grid = sorted(((n, b) for n in s["spans"] for b in s["span_bytes"]), key=lambda x: x[0] * x[1])
    for n, b in grid:
        rows.append(scale_row(ctx, n, b))
    if s.get("fit_largest_1k"):
        rows.append(scale_row(ctx, None, 1000))
    return rows


def scale_need_gb(s, n, b):
    return s["disk_factor"] * n * b / GB + s["min_free_disk_gb"]


def fit_largest(ctx, b):
    s = ctx.sizes["scale"]
    free = free_bytes(ctx.run) / GB
    n = int((free - s["min_free_disk_gb"]) / s["disk_factor"] * GB / b)
    n = (n // 1_000_000) * 1_000_000
    return min(n, s["laptop_max_spans"])


def scale_row(ctx, n, b):
    s = ctx.sizes["scale"]
    rid = f"SC-{short(n)}-{short(b)}" if n else f"SC-fit-{short(b)}"
    aws = n is not None and n > s["laptop_max_spans"]
    window = "aws" if aws else "2"

    def spans_of(c):
        return n if n else fit_largest(c, b)

    def need(c):
        if aws and c.os == "Darwin":
            return f"AWS only: {short(n)} spans is over laptop_max_spans ({short(s['laptop_max_spans'])}); run it on Linux"
        free = free_bytes(c.run) / GB
        if not n:
            # the largest store that fits, only when the largest laptop row of this span size does not fit
            top = max((g for g in s["spans"] if g <= s["laptop_max_spans"]), default=0)
            if top and scale_need_gb(s, top, b) <= free:
                return f"SC-{short(top)}-{short(b)} fits the disk: it is the largest"
            if spans_of(c) < 1_000_000:
                return "less than 1M spans fit the free disk"
        k = spans_of(c)
        need_gb = scale_need_gb(s, k, b)
        if free < need_gb:
            return (f"the disk guard: {short(k)} x {short(b)} B needs {need_gb:.0f} GB free "
                    f"({s['disk_factor']} x raw + {s['min_free_disk_gb']} GB), {free:.0f} GB free")
        return None

    def steps(c, d):
        k = spans_of(c)
        store = d / "work" / "store"
        out = [Step("magpie-scale run", [c.exe("magpie-scale"), "run", "--spans", k, "--span-bytes", b, "--store", store,
                                         "--out", d / "scale.json", "--keep", "--name", rid, "--threads", s["threads"],
                                         "--min-free-disk-gb", s["min_free_disk_gb"], "--disk-factor", s["disk_factor"]],
                    cwd=c.repo, timeout=48 * 3600, result="scale.json")]
        out.append(Step("store-bytes", [c.exe("magpie-proof"), "store-bytes", "--store", store, "--out", d / "store-bytes.json",
                                        "--label", c.label], cwd=d, timeout=3600, result="store-bytes.json"))
        if [k, b] == s["ops_on"] or (n and [n, b] == s["ops_on"]):
            for sub, extra in (("pages", []), ("segments", []), ("scores", ["--scores", s["ops_scores"]]),
                               ("delete", ["--user", "user_0"]), ("retention", ["--keep-share", 0.5])):
                out.append(Step(f"magpie-scale {sub}", [c.exe("magpie-scale"), sub, "--store", store, "--out", d / f"{sub}.json"] + extra,
                                cwd=c.repo, timeout=12 * 3600, result=f"{sub}.json"))
        return out

    est = "derived from F21 (100M x 1 KB: ~943 s load + checks); scales with spans x bytes; an ESTIMATE"
    return Row(rid, window, f"scale {short(n) if n else 'largest that fits'} spans x {short(b)} B",
               "the scale limit: load, every checked query, bytes per span on disk (L and A), peak memory, at this size",
               steps, v_scale, needs=(need,), est=est, kind="scale")


def all_rows(ctx):
    sz = ctx.sizes
    R = []

    # --- setup -------------------------------------------------------------------------------------------------
    def build_steps(c, d):
        return [Step("cargo build", ["cargo", "build", "--release", "-p", "magpie-server", "-p", "magpie-bench",
                                     "-p", "magpie-scale", "-p", "magpie-proof"], cwd=c.repo, timeout=3 * 3600)]

    def build_verify(c, d, exits):
        if not exits_ok(exits):
            return outcome("FAIL", first_bad(exits), sources=[d / "log.txt"])
        h = {}
        for b in ("magpie-server", "magpie-bench", "magpie-scale", "magpie-proof"):
            p = c.bin / b
            if not p.exists():
                return outcome("FAIL", f"no {p}")
            h[b + " sha256"] = sha256_file(p)[:16]
        write_json(d / "binaries.json", {b: sha256_file(c.bin / b) for b in ("magpie-server", "magpie-bench", "magpie-scale", "magpie-proof")})
        return outcome("PASS", "", h, [d / "binaries.json"])
    R.append(Row("B0-build", "setup", "build the binaries of the commit", "every row runs the binaries of this one commit",
                 build_steps, build_verify, est="~10 min (estimate)", quiet=False))

    def stress_prepare(c, d):
        if c.stree.exists():
            shutil.rmtree(c.stree)
        c.stree.mkdir(parents=True)
        a = subprocess.run(["git", "-C", str(c.repo), "archive", "HEAD"], stdout=subprocess.PIPE, check=True).stdout
        subprocess.run(["tar", "-x", "-C", str(c.stree)], input=a, check=True)
        (c.stree / "results").mkdir(exist_ok=True)
        # The tar keeps the commit's times: in a copied run folder cargo found the old build fresh and kept the
        # binary whose result path (CARGO_MANIFEST_DIR, fixed at build) was the other folder's tree. A new time on
        # the crate's main.rs builds it again here.
        os.utime(c.stree / "stress" / "src" / "main.rs")
        return None

    def stress_steps(c, d):
        return [Step("cargo build magpie-stress", ["cargo", "build", "--release", "-p", "magpie-stress"], cwd=c.stree,
                     env={"CARGO_TARGET_DIR": c.run / "target-stress"}, timeout=3 * 3600)]

    def stress_verify(c, d, exits):
        if not exits_ok(exits):
            return outcome("FAIL", first_bad(exits), sources=[d / "log.txt"])
        b = c.sbin / "magpie-stress"
        if not b.exists():
            return outcome("FAIL", f"no {b}")
        if str((c.stree / "stress").resolve()).encode() not in b.read_bytes():
            return outcome("FAIL", f"{b} does not write into {c.stree}/results (built for another tree)")
        return outcome("PASS", "", {"magpie-stress sha256": sha256_file(b)[:16]}, [d / "log.txt"])
    R.append(Row("B0b-stress-tree", "setup", "magpie-stress in a scratch copy of HEAD",
                 "the library stress tool writes its results into its own tree, never into this checkout's results/",
                 stress_steps, stress_verify, prepare=stress_prepare, est="~10 min (estimate)", quiet=False))

    def data_prepare(c, d):
        c._data_wanted = sorted({p for r in c._selected for p in r.data})
        return None

    def data_steps(c, d):
        out = []
        for p in getattr(c, "_data_wanted", []):
            dd = c.data(p)
            if not (dd / "spans.ndjson").exists():
                if p.startswith("real-"):
                    if not (c.data_from and (c.data_from / p / "spans.ndjson").exists()):
                        continue  # no data and nothing to clone: the rows that need it are NOT RUN
                    clone = ["cp", "-c", "-p"] if c.os == "Darwin" else ["cp", "--reflink=auto", "-p"]
                    out.append(Step(f"mkdir data/{p}", ["mkdir", "-p", dd], slot=False, nice=False))
                    out.append(Step(f"clone {p}", clone + [c.data_from / p / "spans.ndjson", c.data_from / p / "truth.json", dd],
                                    slot=False, nice=False))
                else:
                    out.append(Step(f"gen {p}", ["node", "bench/gen.mjs", p], cwd=c.repo, timeout=3600))
            if not (dd / "q4-ref.ndjson").exists():
                out.append(Step(f"q4-ref {p}", ["node", "bench/q4-ref.mjs", p], cwd=c.repo, timeout=3600))
            if not p.startswith("real-") and not (dd / "extra.ndjson").exists():
                out.append(Step(f"extra {p}", ["node", "bench/extra.mjs", p, f"data/{p}"], cwd=c.repo, timeout=3600))
        return out

    def data_verify(c, d, exits):
        rec, miss = {}, []
        for p in getattr(c, "_data_wanted", []):
            dd = c.data(p)
            if not (dd / "spans.ndjson").exists() or not (dd / "truth.json").exists():
                miss.append(p)
                continue
            t = load_json(dd / "truth.json") or {}
            rec[p] = {"spans_ndjson_sha256": sha256_file(dd / "spans.ndjson"), "bytes": (dd / "spans.ndjson").stat().st_size,
                      "spans": t.get("spans")}
        write_json(d / "data.json", rec)
        bad = [e for e in exits if not e.get("ok")]
        if miss or bad:
            return outcome("FAIL", ("missing: " + ", ".join(miss) + " ") if miss else first_bad(exits), sources=[d / "data.json"])
        return outcome("PASS", "", {p: f"{fmt(v['spans'])} spans" for p, v in rec.items()}, [d / "data.json"])
    R.append(Row("B1-data", "setup", "data sets of the selected rows (made or cloned; hashed)",
                 "every row reads the same hashed data", data_steps, data_verify, prepare=data_prepare,
                 est="0 s to 1 min per generated profile (FAIR-RUN); a clone costs no disk", quiet=False))

    def race_setup_steps(c, d):
        return [Step("pnpm install (root)", ["pnpm", "install", "--frozen-lockfile"], cwd=c.repo, timeout=3600),
                Step("pnpm install (latest lane)", ["pnpm", "install", "--frozen-lockfile"], cwd=c.repo / "bench" / "lanes" / "latest", timeout=3600),
                Step("fair-test", ["node", "bench/fair-test.mjs"], cwd=c.repo, timeout=3600),
                Step("fair_test.py", ["python3", "-I", "bench/fair_test.py"], cwd=c.repo, timeout=3600)]
    R.append(Row("B2-race-setup", "setup", "race packages and the race's self-tests",
                 "the fair race's own rules hold on this checkout before it runs", race_setup_steps, v_exits(),
                 est="~5-15 min (estimate)", quiet=False))

    # --- window 0: gate 6 (pieces on vs off) ---------------------------------------------------------------------
    def gate6_steps(c, d):
        g = ["python3", "-I", "bench/gate6/run.py"]
        w = d / "work"
        m = w / "manifest.json"
        if c.dry:
            return [Step("gate6 dry-run", ["sh", "bench/gate6/dry-run.sh", c.bin], cwd=c.repo, timeout=6 * 3600)]
        return [Step("gate6 test build", ["sh", "-c", f"cargo test --release -p magpiedb --no-run --message-format=json > {d / 'test-build.jsonl'}"],
                     cwd=c.repo, timeout=3 * 3600),
                Step("gate6 prepare", g + ["prepare", "--bin-dir", c.bin, "--data-root", c.repo / "data", "--work", w, "--variant", "zstd9-b1048576",
                                           "--load-rounds", 3, "--query-rounds", 5, "--query-repeats", 7, "--seed", 1, "--manifest", m], cwd=c.repo),
                Step("gate6 verify", g + ["verify", "--manifest", m, "--test-build-json", d / "test-build.jsonl"], cwd=c.repo),
                # the window holds slots 1-64 itself and refuses any other slot: never through slot.sh
                Step("gate6 preflight", g + ["preflight", "--manifest", m], cwd=c.repo, slot=False, nice=False),
                Step("gate6 sentinel", g + ["sentinel", "--manifest", m], cwd=c.repo, slot=False, nice=False, ok=(0, 5)),
                Step("gate6 measure", g + ["measure", "--manifest", m], cwd=c.repo, slot=False, nice=False, timeout=10 * 3600),
                Step("gate6 report", g + ["report", "--manifest", m, "--out", d / "report.md"], cwd=c.repo, slot=False, nice=False)]

    def gate6_verify(c, d, exits):
        src = [d / "report.md"] if (d / "report.md").exists() else [d / "log.txt"]
        if c.dry:
            return v_exits()(c, d, exits) if exits_ok(exits) else outcome("FAIL", first_bad(exits), sources=src)
        codes = {e["step"]: e.get("exit") for e in exits}
        if codes.get("gate6 preflight") == 4:
            return outcome("NOT RUN", "gate 6 preflight: the machine was not quiet (exit 4)")
        if codes.get("gate6 sentinel") == 5:
            return outcome("LOSS", "gate 6 sentinel: a loss (exit 5): pieces on lost to off on row A", {"report": "see source"}, src)
        if not exits_ok(exits):
            return outcome("FAIL", first_bad(exits), sources=src)
        return outcome("PASS", "", {"report": "gate 6 report (pieces on vs off, every row)"}, src)
    R.append(Row("G6-pieces", "0", "gate 6: memory pieces on vs off",
                 "the pieces claim (disk saved, speed kept) on every data set; it sets the default the race measures",
                 gate6_steps, gate6_verify, needs=(need_file("bench/gate6/run.py", "branch t3/gate6-harness-acceptance not merged"),),
                 est="4-8 h (bench/gate6/README.md, an estimate)", data=("dev", "small", "heavy", "real-wildchat", "real-swe-smith", "real-lmcache")
                 if not ctx.dry else ("dev",), kind="gate6"))

    # --- window 1 ---------------------------------------------------------------------------------------------
    w1 = tuple(sz["race"]["window1_profiles"])
    R.append(Row("R1-race-nodocker", "1", "the fair race, in-process engines (Docker off)",
                 "search, whole-trace and sum speed, load time and disk against the in-process rivals; every answer checked",
                 race_steps("nodocker"), v_race("nodocker"), data=w1, docker="off",
                 est="~1.5-2 h for dev+small+real-wildchat (FAIR-RUN, an estimate)", kind="race"))
    R.append(Row("C1-trace-queries", "1", "claim: whole-trace queries are fast (Q4, Q5, Q7)",
                 "Magpie's warm median against the best rival product on each table profile", lambda c, d: [],
                 v_claim_speed(("Q4", "Q5", "Q7"), "trace"), needs=(lambda c: need_rows(c, ("R1-race-nodocker", "R2-race-docker")),),
                 est="seconds (reads the race results)", quiet=False, kind="derived", deps=("R1-race-nodocker", "R2-race-docker")))
    R.append(Row("C2-sums", "1", "claim: sums are fast (Q6)", "Magpie's warm median of the sum query against the best rival",
                 lambda c, d: [], v_claim_speed(("Q6",), "sums"), needs=(lambda c: need_rows(c, ("R1-race-nodocker", "R2-race-docker")),),
                 est="seconds", quiet=False, kind="derived", deps=("R1-race-nodocker", "R2-race-docker")))
    R.append(Row("C3-search", "1", "claim: full-text search is fast (Q1, Q2, Q3, Q8)",
                 "Magpie's warm median of each text query against the best rival", lambda c, d: [],
                 v_claim_speed(("Q1", "Q2", "Q3", "Q8"), "search"), needs=(lambda c: need_rows(c, ("R1-race-nodocker", "R2-race-docker")),),
                 est="seconds", quiet=False, kind="derived", deps=("R1-race-nodocker", "R2-race-docker")))
    R.append(Row("C4-disk", "1", "claim: disk close to Quickwit (L at rest, bar race.disk_bar)",
                 "the launch disk bar (docs/LAUNCH.md 15a) on each table profile", lambda c, d: [], v_claim_disk,
                 needs=(lambda c: need_rows(c, ("R1-race-nodocker", "R2-race-docker")),), est="seconds", quiet=False, kind="derived",
                 deps=("R1-race-nodocker", "R2-race-docker")))
    R.append(Row("C5-load", "1", "load time against the rivals (information; no public claim yet)",
                 "Magpie's load time against the fastest rival", lambda c, d: [], v_claim_load,
                 needs=(lambda c: need_rows(c, ("R1-race-nodocker", "R2-race-docker")),), est="seconds", quiet=False, kind="derived",
                 deps=("R1-race-nodocker", "R2-race-docker")))

    ing = sz["ingest"]
    R.append(Row("L1-ingest-http-1k", "1", "highest sustained ingest, OTLP/HTTP protobuf, 1 KB spans",
                 "where the server slows or refuses (clients step up until > stop-share refusals); every accepted span read back",
                 lambda c, d: [proof_step(c, d, "ingest", "ingest", ["--proto", "http"] + ingest_args(c, "1k"))],
                 v_proof(headline=h_ingest), est=f"{len(ing['steps'])} steps x {ing['step_secs']} s + read-back: ~15 min (estimate)", kind="proof"))
    R.append(Row("L1b-ingest-http-50k", "1", "highest sustained ingest, OTLP/HTTP, 50 KB spans",
                 "the same with the research's typical span size (disk guard per step)",
                 lambda c, d: [proof_step(c, d, "ingest", "ingest", ["--proto", "http"] + ingest_args(c, "50k"))],
                 v_proof(headline=h_ingest), est="~10-20 min (estimate)", kind="proof",
                 disk_gb=lambda c: c.sizes["ingest"]["min_free_gb"] + 60))
    sb = sz["sdk_batch"]

    def sdk_batch(proto):
        def steps(c, d):
            b = c.sizes["sdk_batch"]
            return [proof_step(c, d, "ingest", "ingest", [
                "--proto", proto, "--steps", ",".join(map(str, b["steps"])), "--step-secs", b["step_secs"],
                "--batch-traces", b["batch_traces"], "--spans-per-trace", b["spans_per_trace"], "--span-bytes", b["span_bytes"],
                "--min-free-gb", c.sizes["ingest"]["min_free_gb"]])]
        return steps
    nspan = sb["batch_traces"] * sb["spans_per_trace"]
    R.append(Row("L1c-sdk-batch-http", "1", f"an OTel SDK's default export: {nspan} spans of {short(sb['span_bytes'])} B in one OTLP/HTTP request, default limits",
                 "the default --max-body-bytes takes the default batch of a real SDK with typical LLM spans (ANU-87, D341); every accepted span read back",
                 sdk_batch("http"), v_proof(headline=h_ingest), est="~5 min (estimate)", kind="proof"))
    R.append(Row("L1c-sdk-batch-grpc", "1", f"the same through OTLP/gRPC ({nspan} spans of {short(sb['span_bytes'])} B, default limits)",
                 "the gRPC door with the same batch", sdk_batch("grpc"), v_proof(headline=h_ingest), est="~5 min (estimate)", kind="proof"))
    R.append(Row("L2-ingest-grpc-1k", "1", "highest sustained ingest, OTLP/gRPC, 1 KB spans", "the gRPC door's limit",
                 lambda c, d: [proof_step(c, d, "ingest", "ingest", ["--proto", "grpc"] + ingest_args(c, "1k"))],
                 v_proof(headline=h_ingest), est="~15 min (estimate)", kind="proof"))
    R.append(Row("L3-ingest-json-messages", "1", "ingest, OTLP/HTTP JSON with gen_ai message lists",
                 "the JSON door and the message mapping under load (stored text 'user: ...' read back exactly)",
                 lambda c, d: [proof_step(c, d, "ingest", "ingest", ["--proto", "http-json", "--shape", "messages", "--steps",
                                                                     ",".join(map(str, ing["steps"][:6])), "--step-secs", ing["step_secs"]])],
                 v_proof(headline=h_ingest), est="~8 min (estimate)", kind="proof"))
    su = sz["sustained"]
    R.append(Row("L4-sustained", "1", f"sustained {fmt(su['rate'])} spans/s of {short(su['span_bytes'])} B spans for {fmt(su['secs'])} s, durability {su['durability']}",
                 "the edge row: the large tier's rate, every accepted span read back; a shortfall is a LOSS with its numbers",
                 lambda c, d: [proof_step(c, d, "ingest", "ingest", [
                     "--proto", "http", "--rates", c.sizes["sustained"]["rate"], "--clients", su["clients"], "--batch-traces", su["batch_traces"],
                     "--spans-per-trace", su["spans_per_trace"], "--span-bytes", su["span_bytes"], "--step-secs", su["secs"],
                     "--must-sustain", su["must_sustain"], "--server-args", f"--durability {su['durability']}", "--min-free-gb", ing["min_free_gb"]])],
                 v_proof(headline=h_rates), est=f"{su['secs']} s + read-back of {fmt(su['rate'] * su['secs'])} spans: ~20 min (estimate)",
                 kind="proof", disk_gb=lambda c: c.sizes["sustained"]["rate"] * c.sizes["sustained"]["secs"] * c.sizes["sustained"]["span_bytes"] * 1.5 / GB
                 + c.sizes["ingest"]["min_free_gb"]))
    R.append(Row("L4b-peaks", "1", "the tier peaks above the sustained rate", "each asked rate held for peak_secs, or the shortfall",
                 lambda c, d: [proof_step(c, d, "ingest", "ingest", [
                     "--proto", "http", "--rates", ",".join(map(str, su["peaks"])), "--clients", su["clients"], "--batch-traces", su["batch_traces"],
                     "--spans-per-trace", su["spans_per_trace"], "--span-bytes", su["span_bytes"], "--step-secs", su["peak_secs"],
                     "--must-sustain", su["must_sustain"], "--server-args", f"--durability {su['durability']}", "--min-free-gb", ing["min_free_gb"]])],
                 v_proof(headline=h_rates), est="~10 min (estimate)", kind="proof",
                 disk_gb=lambda c: sum(c.sizes["sustained"]["peaks"]) * c.sizes["sustained"]["peak_secs"] * c.sizes["sustained"]["span_bytes"] * 1.5 / GB
                 + c.sizes["ingest"]["min_free_gb"]))
    ul = sz["under_load"]
    for qt in ul["query_threads"]:
        R.append(Row(f"L5-under-load-q{qt}", "1", f"query p50/p99 of the 8 checked queries under ingest ({qt} query thread{'s' if qt > 1 else ''})",
                     "query latency idle and at each tier peak of ingest; every answer checked in every phase",
                     (lambda q: lambda c, d: [proof_step(c, d, "under-load", "under-load", [
                         "--bench", c.exe("magpie-bench"), "--data", c.data(c.sizes["under_load"]["profile"]),
                         "--rates", ",".join(map(str, c.sizes["under_load"]["rates"])), "--phase-secs", c.sizes["under_load"]["phase_secs"],
                         "--clients", c.sizes["under_load"]["clients"], "--span-bytes", c.sizes["under_load"]["span_bytes"], "--query-threads", q])])(qt),
                     v_proof(), data=(ul["profile"],),
                     est=f"{len(ul['rates'])} phases x {ul['phase_secs']} s + load of the base store: ~10 min (estimate)", kind="proof"))
    R.append(Row("L6-lib-ingest-max", "1", "the library's highest ingest (magpie-stress ingest-max)", "the library door's ceiling",
                 lambda c, d: [stress_step(c, d, "ingest-max", ["ingest-max", "--secs", c.sizes["stress"]["ingest_max_secs"]], "stress-ingest-max.json")],
                 v_stress(("stress-ingest-max.json",)), needs=(lambda c: need_rows(c, ("B0b-stress-tree",), ("PASS",)),),
                 est="~2 min (estimate)", kind="stress"))
    mk = sz["mask"]

    def mask_steps(c, d):
        out = []
        for rnd in range(1, mk["rounds"] + 1):
            for p in c.sizes["mask"]["profiles"]:
                for mode in ("off", "on"):
                    env = {"RESULTS": d / "results" / f"r{rnd}-{mode}"}
                    if mode == "on":
                        env["MASK"] = c.repo / c.sizes["mask"]["policy"]
                    out.append(Step(f"bench/magpie {p} mask {mode} round {rnd}", ["bash", "bench/magpie/run.sh", p, "zstd9-b1048576"],
                                    cwd=c.repo, env=env, timeout=4 * 3600))
        return out

    R.append(Row("L10-mask-lib", "1", "masking cost in the library (load time, mask off vs on, back to back)",
                 "the 'masked on write' claim's price; every answer checked in both", mask_steps, v_mask,
                 data=tuple(mk["profiles"]), est="~20-40 min (estimate)", kind="bench"))
    R.append(Row("L10b-mask-server", "1", "masking cost through the server (best ingest, mask off vs on)",
                 "the same through OTLP: the best step with and without the policy; every span read back",
                 lambda c, d: [proof_step(c, d, "ingest mask off", "ingest", ["--proto", "http", "--steps", ",".join(map(str, ing["steps"][:6])),
                                                                              "--step-secs", ing["step_secs"]], out="result-off.json", work="work-off"),
                               proof_step(c, d, "ingest mask on", "ingest", ["--proto", "http", "--steps", ",".join(map(str, ing["steps"][:6])),
                                                                             "--step-secs", ing["step_secs"], "--server-args",
                                                                             f"--mask {c.repo / c.sizes['mask']['policy']}"], out="result-on.json", work="work-on")],
                 v_proof(names=("result-off.json", "result-on.json"), headline=h_ingest), est="~15 min (estimate)", kind="proof"))

    # --- window "any": correctness and failure rows, busy machine OK (their times are labelled, never results) -----
    bs = sz["bigspan"]
    R.append(Row("L7-bigspan-default", "any", f"the largest span, default server limits (must accept {bs['must_accept']}: the edge row)",
                 "sizes up to the body limit accepted, read back byte for byte and found by a word at the end; larger ones "
                 "refused with a 413 that reaches the client (D341: the rest of the body is read and dropped), nothing stored",
                 lambda c, d: [proof_step(c, d, "bigspan", "bigspan", ["--sizes", bs["sizes"], "--must-accept", bs["must_accept"]])],
                 v_proof(), est="~3 min (estimate)", kind="proof"))
    R.append(Row("L7g-bigspan-grpc", "any", "the largest span through OTLP/gRPC, default limits",
                 "the same through gRPC: sizes over the limit refused with RESOURCE_EXHAUSTED, nothing stored",
                 lambda c, d: [proof_step(c, d, "bigspan", "bigspan", ["--sizes", bs["sizes"], "--must-accept", bs["must_accept"],
                                                                       "--proto", "grpc"])], v_proof(),
                 est="~3 min (estimate)", kind="proof"))
    R.append(Row("L7c-lib-bigspan", "any", "big spans in the library (magpie-stress bigspan)", "the library's own limit",
                 lambda c, d: [stress_step(c, d, "bigspan", ["bigspan"], "stress-bigspan.json")], v_stress(("stress-bigspan.json",)),
                 needs=(lambda c: need_rows(c, ("B0b-stress-tree",), ("PASS",)),), est="~5 min (estimate)", kind="stress"))
    bt = sz["bigtrace"]
    R.append(Row("L8-bigtrace", "any", "the largest trace through the server (up to 100,000 spans, the edge row)",
                 "every span of the trace written, counted, listed page by page, read back; GET of the whole trace recorded",
                 lambda c, d: [proof_step(c, d, "bigtrace", "bigtrace", ["--spans", bt["spans"], "--span-bytes", bt["span_bytes"]])],
                 v_proof(), est="~10 min (estimate)", kind="proof"))
    R.append(Row("L8b-lib-bigtrace", "any", "big traces in the library (magpie-stress bigtrace)", "the library's own limit",
                 lambda c, d: [stress_step(c, d, "bigtrace", ["bigtrace"], "stress-bigtrace.json")], v_stress(("stress-bigtrace.json",)),
                 needs=(lambda c: need_rows(c, ("B0b-stress-tree",), ("PASS",)),), est="~10 min (estimate)", kind="stress"))
    tn = sz["tenants"]
    R.append(Row("L9-tenants", "any", f"many tenants, --max-open-tenants {tn['max_open']}",
                 "tenants step up until refusals or a crash; every tenant's spans read back in its own store only",
                 lambda c, d: [proof_step(c, d, "tenants", "tenants", ["--steps", tn["steps"], "--max-open", tn["max_open"]])],
                 v_proof(), est="~15 min (estimate)", kind="proof"))
    R.append(Row("L9b-tenants-high", "any", f"many tenants, --max-open-tenants {tn['max_open_high']}",
                 "past the thread room (ANU-88, D342..D346): every acked span visible, no folder left, stop exit 0, every "
                 "refusal clear with Retry-After; a burst of reads at once past the room may get 503 THREADS (allowed, not "
                 "required: the server closes the store used longest ago; the 503 itself is F100's Linux run)",
                 lambda c, d: [proof_step(c, d, "tenants", "tenants", ["--steps", tn["steps_high"], "--max-open", tn["max_open_high"],
                                                                       "--old-sample", 20, "--burst", tn["burst_high"]])],
                 v_proof(), est="~20 min (estimate)", kind="proof"))
    ks = sz["killsoak"]
    for dur in ks["durabilities"]:
        R.append(Row(f"K1-killsoak-{dur}", "any", f"hours of load with kill -9 of the server, durability {dur}",
                     "0 accepted writes lost over many crashes; restart times",
                     (lambda du: lambda c, d: [proof_step(c, d, "killsoak", "killsoak", [
                         "--secs", c.sizes["killsoak"]["secs"][du], "--kill-min-secs", c.sizes["killsoak"]["kill_min_secs"],
                         "--kill-max-secs", c.sizes["killsoak"]["kill_max_secs"], "--clients", c.sizes["killsoak"]["clients"],
                         "--rate", c.sizes["killsoak"]["rate"], "--server-args", f"--durability {du}"], timeout=c.sizes["killsoak"]["secs"][du] * 2 + 3600)])(dur),
                     v_proof(), est=f"{ks['secs'][dur] / 3600:.2f} h + read-back", kind="proof"))
    st = sz["stress"]
    R.append(Row("K2-lib-crash", "any", "library crash test: kill -9 at random points (disk, os, pieces)",
                 "0 accepted writes lost in the library at every kill point",
                 lambda c, d: [stress_step(c, d, "crash disk", ["crash", "--n", c.sizes["stress"]["crash_kills"], "--tag", "lp-disk", "--durability", "disk"], "stress-crash-lp-disk.json"),
                               stress_step(c, d, "crash os", ["crash", "--n", c.sizes["stress"]["crash_kills"], "--tag", "lp-os", "--durability", "os"], "stress-crash-lp-os.json"),
                               stress_step(c, d, "crash pieces", ["crash", "--n", c.sizes["stress"]["crash_kills"], "--tag", "lp-pieces", "--pieces"], "stress-crash-lp-pieces.json")],
                 v_stress(("stress-crash-lp-disk.json", "stress-crash-lp-os.json", "stress-crash-lp-pieces.json")),
                 needs=(lambda c: need_rows(c, ("B0b-stress-tree",), ("PASS",)),), est="~30-60 min (estimate)", kind="stress"))
    R.append(Row("K3-lib-soak", "any", "library soak (magpie-stress soak)", "hours of writes and reads with every count checked",
                 lambda c, d: [stress_step(c, d, "soak", ["soak", "--secs", c.sizes["stress"]["soak_secs"]], "stress-soak.json",
                                           timeout=c.sizes["stress"]["soak_secs"] * 2 + 3600)],
                 v_stress(("stress-soak.json",)), needs=(lambda c: need_rows(c, ("B0b-stress-tree",), ("PASS",)),),
                 est=f"{st['soak_secs'] / 3600:.2f} h", kind="stress"))
    df = sz["diskfull"]
    R.append(Row("D1-diskfull", "any", "the disk fills up under load (a small disk image)",
                 "clear refusals, the server stays up, 0 accepted writes lost, writes accepted again after space is freed "
                 "(expected to FAIL until branch t3/disk-full-recovery merges)",
                 lambda c, d: [proof_step(c, d, "diskfull", "diskfull", ["--image-mb", df["image_mb"], "--filler-mb", df["filler_mb"]])],
                 v_proof(), needs=(need_macos,), est="~10 min (estimate)", kind="proof"))
    R.append(Row("S6-bindings", "any", "the Node and Python packages answer the 8 queries right",
                 "the library doors (Node, Python) on the same data", lambda c, d: [
                     Step("node package", ["sh", "-c", "npm ci && npm run build && npm test"], cwd=c.repo / "bindings" / "node", timeout=3600),
                     Step("node bench", ["node", "bench/node/run.mjs", c.sizes["bindings"]["profile"]], cwd=c.repo, timeout=3600),
                     Step("python package", ["sh", "-c", 'uv venv --clear .venv && uv pip install --python .venv/bin/python "maturin>=1.9.4,<2" '
                                             '&& .venv/bin/maturin develop --release --uv && .venv/bin/python -m unittest discover -s tests'],
                          cwd=c.repo / "bindings" / "python", timeout=3600),
                     Step("python bench", [c.repo / "bindings" / "python" / ".venv" / "bin" / "python", "bench/python/run.py",
                                           c.sizes["bindings"]["profile"]], cwd=c.repo, timeout=3600)],
                 v_exits(), data=(sz["bindings"]["profile"],), est="~15 min (estimate)", kind="exits"))
    R.append(Row("S7-otel-e2e", "any", "OpenTelemetry SDKs end to end (crates/server/e2e)", "real OTel SDK exporters into the server",
                 lambda c, d: [Step("e2e", ["sh", "-c", f"npm ci && MAGPIE_SERVER={c.exe('magpie-server')} node run.mjs"],
                                    cwd=c.repo / "crates" / "server" / "e2e", timeout=3600)],
                 v_exits(marker="e2e: ok"), est="~3 min (estimate)", kind="exits"))
    ip = sz["import"]
    R.append(Row("S8-import", "any", "magpie-server import: shuffle, import, 8 checks, every span equal",
                 "the import door (F40)", lambda c, d: [Step("import", ["sh", "bench/import/run.sh", c.sizes["import"]["profile"]],
                                                            cwd=c.repo, env={"RESULTS": d / "results"}, timeout=4 * 3600)],
                 lambda c, d, e: v_import(c.sizes["import"]["profile"])(c, d, e),
                 data=(ip["profile"],), est="~10 min (estimate)", kind="import"))

    # --- docker rows of window 1 last (Docker on) ---------------------------------------------------------------
    R.append(Row("R2-race-docker", "1", "the fair race, server engines (Docker on, one container at a time)",
                 "the same against the server rivals (ClickHouse, Quickwit, Elasticsearch, GreptimeDB, Postgres, ParadeDB, OpenObserve)",
                 race_steps("docker"), v_race("docker"), data=w1, docker="on",
                 est="~2 h for dev+small+real-wildchat (FAIR-RUN, an estimate)", kind="race"))

    # --- window 2 ---------------------------------------------------------------------------------------------
    R.extend(scale_rows(ctx))
    R.append(Row("L8c-bigtrace-50k", "2", "one trace of 100,000 spans of 50 KB", "the edge trace at the research's typical span size",
                 lambda c, d: [proof_step(c, d, "bigtrace", "bigtrace", ["--spans", bt["heavy_spans"], "--span-bytes", bt["heavy_span_bytes"],
                                                                         "--batch-spans", bt["heavy_batch_spans"]])],
                 v_proof(), est="~20 min (estimate)", kind="proof",
                 disk_gb=lambda c: num(c.sizes["bigtrace"]["heavy_spans"]) * c.sizes["bigtrace"]["heavy_span_bytes"] * 2 / GB + 25))
    s3 = sz["s3"]
    R.append(Row("S3-minio", "2", "S3 mode on a local MinIO: writer, read-only reader, requests counted",
                 "every accepted span read back from the reader; S3 requests per hour and per GB (the cost table's input)",
                 lambda c, d: [proof_step(c, d, "s3", "s3", ["--minio", os.path.expanduser(s3["minio"]), "--secs", s3["secs"], "--rate", s3["rate"],
                                                            "--span-bytes", s3["span_bytes"], "--queries", s3["queries"]],
                                          timeout=s3["secs"] * 3 + 3600)],
                 v_proof(), needs=(need_minio,), est=f"{s3['secs'] / 60:.1f} min + read-back (estimate)", kind="proof"))
    R.append(Row("R4-race-heavy", "2", "the fair race on heavy, in-process engines (Docker off)", "the race at the largest generated profile",
                 race_steps("heavy-nodocker"), v_race("heavy-nodocker"), data=tuple(sz["race"]["window2_profiles"]), docker="off",
                 est="~4 h (FAIR-RUN, scaled; an estimate)", kind="race"))
    R.append(Row("R4b-race-heavy-docker", "2", "the fair race on heavy, server engines (Docker on, one container at a time)",
                 "the same against the server rivals", race_steps("heavy-docker"), v_race("heavy-docker"),
                 data=tuple(sz["race"]["window2_profiles"]), docker="on", est="~4 h (FAIR-RUN, scaled; an estimate)", kind="race"))

    # --- last: the cost table ----------------------------------------------------------------------------------
    R.append(Row("Z-cost", "last", "the cost table per company tier (measured inputs + public prices)",
                 "what Magpie costs to run per tier, next to each vendor's list price; FAILS if any input is missing",
                 cost_steps, cost_verify, prepare=cost_prepare, needs=(need_file("bench/launch-proof/cost.py", "the cost script"),),
                 est="seconds", quiet=False, kind="cost"))
    return R


# ----------------------------------------------------------------------------------------------------------------
# the cost row: inputs.json from the rows' results (the contract in cost.py), then cost.py


def cost_inputs(ctx):
    """inputs.json for cost.py from the campaign's own result files. A missing input stays missing: cost.py fails."""
    inp = {"format": 1, "campaign_run": ctx.run.name, "fixture": bool(ctx.dry),
           "measured_on": {"machine": machine_name(), "os": f"{platform.system()} {platform.release()} {platform.machine()}",
                           "source": str(ctx.run / "run.json")},
           "disk": [], "ingest": [], "sustained": [], "memory": [], "queries": [], "s3": None, "ec2": None}
    rows = ctx.run / "rows"
    for d in sorted(rows.glob("SC-*")):
        st = load_json(d / "status.json") or {}
        if st.get("status") != "PASS":
            continue
        r, sb = load_json(d / "scale.json"), load_json(d / "store-bytes.json")
        spans = get(r, "counts", "store_spans") or get(r, "flags", "spans")
        b = get(r, "flags", "span_bytes")
        inp["disk"].append({"data": "scale-synthetic", "spans": spans, "span_bytes": b,
                            "live_bytes": sb["measured"]["published_file_bytes"], "allocated_bytes": sb["measured"]["folder_allocated_bytes"],
                            "raw_text_bytes": r.get("raw_bytes"), "peak_disk_bytes": None,
                            "source": f"{d / 'store-bytes.json'}#/measured; {d / 'scale.json'}#/raw_bytes"})
        inp["memory"].append({"spans": spans, "span_bytes": b, "what": "load peak", "peak_mb": r.get("peak_rss_mb"),
                              "source": f"{d / 'scale.json'}#/peak_rss_mb"})
        for q, v in (r.get("queries") or {}).items():
            if v.get("ok") is True and v.get("warm_ms"):
                inp["queries"].append({"spans": spans, "span_bytes": b, "query": q, "p50_ms": median(v["warm_ms"]),
                                       "p99_ms": max(v["warm_ms"]), "under_ingest_spans_per_s": 0,
                                       "source": f"{d / 'scale.json'}#/queries/{q}/warm_ms (p99: the max of {len(v['warm_ms'])} runs)"})
    for rid, door in (("L1-ingest-http-1k", "otlp-http"), ("L1b-ingest-http-50k", "otlp-http"), ("L2-ingest-grpc-1k", "otlp-grpc")):
        d = rows / rid
        st = load_json(d / "status.json") or {}
        r = load_json(d / "result.json")
        if st.get("status") != "PASS" or not r:
            continue
        b = get(r, "measured", "best_step") or {}
        steps = get(r, "measured", "steps", default=[]) or []
        inp["ingest"].append({"door": door, "span_bytes": int(get(r, "args", "span-bytes", default=1000)), "durability": "disk",
                              "best_spans_per_s": b.get("accepted_spans_per_s"), "server_cpu_us_per_span": b.get("server_cpu_us_per_accepted_span"),
                              "server_peak_mb": max((s.get("server_peak_footprint_mb") or 0) for s in steps) if steps else None,
                              "source": f"{d / 'result.json'}#/measured/best_step"})
    for rid in ("L4-sustained", "L4b-peaks"):
        d = rows / rid
        st = load_json(d / "status.json") or {}
        r = load_json(d / "result.json")
        if st.get("status") not in ("PASS", "LOSS") or not r:
            continue
        for i, s in enumerate(get(r, "measured", "steps", default=[]) or []):
            inp["sustained"].append({"span_bytes": int(get(r, "args", "span-bytes", default=0)), "rate": s.get("rate_asked"),
                                     "durability": ctx.sizes["sustained"]["durability"], "pass": st["status"] == "PASS",
                                     "server_cpu_cores": s.get("server_cpu_cores"),
                                     "server_peak_mb": s.get("server_peak_footprint_mb"), "source": f"{d / 'result.json'}#/measured/steps/{i}"})
    # L5 (latency under ingest) is not an input: its base store is a bench profile, not a store of the tier's span
    # size; the cost table's query column comes from the scale rows (idle), and L5 is in the report beside it.
    d = rows / "S3-minio"
    r = load_json(d / "result.json")
    if (load_json(d / "status.json") or {}).get("status") == "PASS" and r and get(r, "measured", "s3"):
        # only the fields cost.py reads (it refuses an unknown field: magpie-proof s3 records more, e.g. gc, uploads)
        cost = cost_module()
        m = r["measured"]["s3"]
        inp["s3"] = {"source": f"{d / 'result.json'}#/measured/s3"}
        for part, schema in (("writer", cost.WRITER), ("reader", cost.READER)):
            if isinstance(m.get(part), dict):
                inp["s3"][part] = {k: v for k, v in m[part].items() if k in schema or k in cost.OPTIONAL}
    ec2 = ctx.repo / "results" / "ec2-deploy-2026-12-05" / "cost-inputs.json"
    if ec2.exists():
        inp["ec2"] = dict(load_json(ec2) or {}, source=str(ec2))
    return inp


def machine_name():
    if platform.system() == "Darwin":
        try:
            chip = subprocess.run(["sysctl", "-n", "machdep.cpu.brand_string"], capture_output=True, text=True).stdout.strip()
            mem = int(subprocess.run(["sysctl", "-n", "hw.memsize"], capture_output=True, text=True).stdout.strip()) / 2**30
            return f"{chip}, {os.cpu_count()} cores, {mem:.0f} GiB"
        except (OSError, ValueError):
            pass
    return f"{platform.machine()}, {os.cpu_count()} cores"


def cost_module():
    """bench/launch-proof/cost.py as a module: its input schemas are the one copy of what the cost table reads."""
    spec = importlib.util.spec_from_file_location("lp_cost", HERE / "cost.py")
    m = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(m)
    return m


def cost_prepare(ctx, d):
    inp = cost_inputs(ctx)
    if ctx.plant("Z-cost") == "missing":
        inp["s3"] = None  # planted: a missing input must fail the cost table
    write_json(d / "inputs.json", inp)
    return None


def cost_aws(ctx):
    p = ctx.run / "prices" / "aws-prices.json"
    if p.exists():
        return p
    if ctx.dry:
        f = HERE / "testdata" / "cost" / "aws-prices.json"
        return f if f.exists() else p
    return p


def cost_steps(ctx, d):
    argv = ["python3", "-I", HERE / "cost.py", "--inputs", d / "inputs.json", "--aws", cost_aws(ctx),
            "--vendors", HERE / "prices" / "vendors.json", "--out-md", d / "cost.md", "--out-json", d / "cost.json"]
    if ctx.dry:
        argv.append("--fixture-ok")
    return [Step("cost.py", argv, cwd=ctx.repo, timeout=600, nice=False)]


def cost_verify(ctx, d, exits):
    if not exits_ok(exits):
        text = (d / "log.txt").read_text(errors="replace") if (d / "log.txt").exists() else ""
        missing = [l.strip() for l in text.splitlines() if "missing" in l.lower()][:8]
        return outcome("FAIL", first_bad(exits) + (": " + " | ".join(missing) if missing else ""), sources=[d / "cost.md", d / "inputs.json"])
    return outcome("PASS", "", {"tables": "cost.md (one per tier)"}, [d / "cost.md", d / "cost.json", d / "inputs.json"])


# ----------------------------------------------------------------------------------------------------------------
# machine readings and the preflight


def readings(ctx):
    if ctx.readings:
        return ctx.readings()
    r = {"at": now(), "os": ctx.os, "load1": load1(), "free_gb_run": free_bytes(ctx.run) / GB, "free_gb_repo": free_bytes(ctx.repo) / GB}
    if ctx.os == "Darwin":
        try:
            r["power"] = "AC" if "AC Power" in subprocess.run(["pmset", "-g", "batt"], capture_output=True, text=True, timeout=10).stdout else "battery"
        except (OSError, subprocess.TimeoutExpired):
            r["power"] = "unknown"
    else:
        r["power"] = "n/a (Linux)"
    slots = NOTES / "slots"
    held = []
    if slots.exists():
        for s in sorted(slots.iterdir()):
            try:
                pid = int((s / "pid").read_text().strip())
                os.kill(pid, 0)
                held.append({"slot": s.name, "pid": pid})
            except (OSError, ValueError):
                pass
    r["slots_held"] = held
    sock = Path.home() / ".docker" / "run" / "docker.sock"
    r["docker"] = docker_running() if sock.exists() or ctx.os != "Darwin" else False
    r["busy"] = busy_processes()
    return r


def docker_running():
    if not shutil.which("docker"):
        return False
    try:
        return subprocess.run(["docker", "info", "-f", "{{.ID}}"], capture_output=True, text=True, timeout=15).returncode == 0
    except (OSError, subprocess.TimeoutExpired):
        return False


def busy_processes(limit=30.0):
    """Processes over `limit` % CPU that are not this orchestrator or its children."""
    try:
        out = subprocess.run(["ps", "-Ao", "pid=,ppid=,pcpu=,comm="], capture_output=True, text=True, timeout=15).stdout
    except (OSError, subprocess.TimeoutExpired):
        return [{"error": "ps failed"}]
    procs, parent = {}, {}
    for line in out.splitlines():
        p = line.split(None, 3)
        if len(p) < 4:
            continue
        try:
            pid, ppid, cpu = int(p[0]), int(p[1]), float(p[2])
        except ValueError:
            continue
        procs[pid] = (cpu, p[3])
        parent[pid] = ppid
    me = os.getpid()

    def mine(pid):
        seen = 0
        while pid and seen < 64:
            if pid == me:
                return True
            pid = parent.get(pid)
            seen += 1
        return False
    return [{"pid": pid, "cpu": cpu, "comm": os.path.basename(comm)} for pid, (cpu, comm) in procs.items() if cpu > limit and not mine(pid)]


def preflight_problems(ctx, row, r, own_slots=()):
    """What keeps `row` from a timed start on this reading (an empty list: it may start). A dry run records them."""
    probs = []
    if row.quiet:
        if ctx.os == "Darwin" and r.get("power") != "AC":
            probs.append(f"power is {r.get('power')} (AC Power needed)")
        if r.get("load1") is None or r["load1"] >= 2.0:
            probs.append(f"1-minute load {r.get('load1')} (under 2 needed)")
        others = [s for s in r.get("slots_held", []) if s["pid"] not in own_slots]
        if others:
            probs.append(f"{len(others)} heavy-job slot(s) held by other jobs")
        if r.get("busy"):
            probs.append("busy processes: " + ", ".join(f"{b.get('comm')} {b.get('cpu')}%" for b in r["busy"][:5]))
    if (row.docker == "off" or (row.quiet and row.docker != "on")) and r.get("docker"):
        probs.append("Docker is running (this row needs it off: its VM takes RAM and CPU)")
    if row.docker == "on" and not r.get("docker"):
        probs.append("Docker is not running (this row needs it: start Docker Desktop, 8 CPUs, 8 GB)")
    return probs


# ----------------------------------------------------------------------------------------------------------------
# running steps


def base_env(ctx):
    keep = ("HOME", "USER", "LOGNAME", "SHELL", "TMPDIR", "LANG", "LC_ALL", "TERM", "CARGO_HOME", "RUSTUP_HOME",
            "RUSTUP_TOOLCHAIN", "DOCKER_HOST", "DOCKER_CONFIG", "NVM_DIR")
    env = {k: os.environ[k] for k in keep if k in os.environ}
    path = []
    node = shutil.which("node")
    if node:
        path.append(str(Path(node).parent))  # the orchestrator's Node first (zsh under slot.sh would put another first)
    cargo = Path.home() / ".cargo" / "bin"
    if cargo.exists():
        path.append(str(cargo))
    path += [p for p in os.environ.get("PATH", "/usr/bin:/bin").split(":") if p and p not in path]
    env["PATH"] = ":".join(path)
    env["CARGO_BUILD_JOBS"] = "4"
    env["CARGO_TARGET_DIR"] = str(ctx.target)
    if ctx.os == "Darwin" and SDK26.exists():
        env["SDKROOT"] = str(SDK26)
    return env


CURRENT = {"proc": None}


def run_step(ctx, d, step, log):
    env = base_env(ctx)
    env.update(step.env)
    argv = list(step.argv)
    if ctx.dry and step.nice:
        argv = ["nice", "-n", "15"] + argv
    argv = ["/usr/bin/env", f"PATH={env['PATH']}"] + argv  # zsh of slot.sh must not change PATH
    slot = step.slot and SLOT.exists()
    if slot:
        argv = [str(SLOT)] + argv
    rec = {"step": step.name, "argv": step.argv, "cwd": str(step.cwd or d), "slot": slot, "nice": bool(ctx.dry and step.nice),
           "env_set": sorted(step.env), "started": now()}
    if getattr(step, "result", None):
        rec["result"] = step.result
    if step.before:
        step.before(ctx, d)
    log.write(f"\n=== {rec['started']} step {step.name}: {shlex.join(step.argv)} (cwd {rec['cwd']})\n")
    log.flush()
    t0 = time.time()
    p = subprocess.Popen(argv, cwd=str(step.cwd or d), env=env, stdout=log, stderr=subprocess.STDOUT, start_new_session=True)
    CURRENT["proc"] = p
    try:
        code = p.wait(timeout=step.timeout)
    except subprocess.TimeoutExpired:
        stop_group(p)
        code = "TIMEOUT"
    finally:
        CURRENT["proc"] = None
    rec.update({"exit": code, "secs": round(time.time() - t0, 3), "ended": now(), "ok": code in step.ok})
    log.write(f"=== {rec['ended']} step {step.name}: exit {code} after {rec['secs']} s\n")
    log.flush()
    if step.after:
        try:
            step.after(ctx, d, code)
        except OSError as e:
            rec["after_error"] = str(e)
    return rec


def stop_group(p, grace=30):
    """Stops the process group of a step this orchestrator started (never another process)."""
    try:
        os.killpg(p.pid, signal.SIGTERM)
    except ProcessLookupError:
        return
    try:
        p.wait(timeout=grace)
    except subprocess.TimeoutExpired:
        try:
            os.killpg(p.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
        p.wait()


class Interrupted(Exception):
    pass


def on_signal(signum, frame):
    p = CURRENT.get("proc")
    if p is not None:
        stop_group(p)
    raise Interrupted(signal.Signals(signum).name)


# ----------------------------------------------------------------------------------------------------------------
# the run


def select(ctx, rows, windows, only):
    """The rows of this call in the fixed order. --only: exactly those (plus B0-build); --window: those windows plus
    the setup rows they need; neither: every row. Setup rows that no selected row needs are left out."""
    order = {w: i for i, w in enumerate(WINDOWS)}
    if only:
        unknown = set(only) - {r.id for r in rows}
        if unknown:
            raise SystemExit("run.py: unknown row ids: " + ", ".join(sorted(unknown)))
        sel = [r for r in rows if r.id in only or r.id == "B0-build"]
    else:
        sel = [r for r in rows if not windows or r.window in windows or r.window == "setup"]
    work = [r for r in sel if r.window != "setup"]
    need = {"B0-build": True,
            "B0b-stress-tree": any(r.kind == "stress" for r in work),
            "B1-data": any(r.data for r in work),
            "B2-race-setup": any(r.kind == "race" for r in work)}
    sel = [r for r in sel if r.window != "setup" or r.id in only or need.get(r.id, True)]
    idx = {r.id: i for i, r in enumerate(rows)}
    # fixed order: by window, and inside a window the Docker rows last (Docker on only at the end of a window)
    # in a window: Docker-off rows, then Docker-on rows, then the rows that read other rows' results (C1..C5 read R1 and R2)
    sel.sort(key=lambda r: (order[r.window], 2 if r.deps else (1 if r.docker == "on" else 0), idx[r.id]))
    return sel


def run_row(ctx, row, again=False):
    d = ctx.rowdir(row.id)
    st = load_json(d / "status.json")
    if st and st.get("status") in DONE and not again:
        return st, True  # PASS, LOSS and FAIL are kept; a NOT RUN row is tried again (its need may be met now)
    if d.exists() and any(d.iterdir()):
        # run again (--again, or a row that never finished): a fresh folder; the old one is kept beside it
        keep = d.parent / f"{row.id}.before-{datetime.datetime.now().strftime('%Y%m%dT%H%M%S')}"
        os.replace(d, keep)
    d.mkdir(parents=True, exist_ok=True)
    # the label each tool writes into its result: a row of window "any" runs on a busy machine in a non-dry run too
    ctx.label = DRY_LABEL if ctx.dry else (TIMED_LABEL if row.quiet else ANSWERS_LABEL)
    rec = {"row": row.id, "window": row.window, "title": row.title,
           "mode": "dry" if ctx.dry else ("timed" if row.quiet else "answers"), "started": now()}
    for n in row.needs:
        why = n(ctx)
        if why:
            return finish_row(ctx, row, d, rec, outcome("NOT RUN", why), []), False
    if row.data:
        why = need_data(ctx, row.data)
        if why:
            return finish_row(ctx, row, d, rec, outcome("NOT RUN", why), []), False
    if row.disk_gb:
        need = row.disk_gb(ctx)
        free = free_bytes(ctx.run) / GB
        if free < need:
            return finish_row(ctx, row, d, rec, outcome("NOT RUN", f"needs {need:.0f} GB free, {free:.0f} GB free"), []), False
    # the preflight: timed rows wait for a quiet machine up to --quiet-wait-min, then NOT RUN; dry rows record it
    waited = 0.0
    tried_docker = False
    while True:
        r = readings(ctx)
        probs = preflight_problems(ctx, row, r)
        docker_probs = [p for p in probs if "Docker" in p]
        # --docker start-and-quit starts Docker for a row that needs it, also in a dry run (once per row)
        if docker_probs and ctx.docker_mode == "start-and-quit" and row.docker == "on" and not r.get("docker") and not tried_docker:
            tried_docker = True
            start_docker(ctx)
            continue
        rec["preflight"] = {"reading": r, "problems": probs, "enforced": not ctx.dry, "waited_min": round(waited, 1)}
        if not probs or ctx.dry:
            break
        if waited >= ctx.quiet_wait_min or docker_probs:
            return finish_row(ctx, row, d, rec, outcome("NOT RUN", "preflight: " + "; ".join(probs)), []), False
        time.sleep(30)
        waited += 0.5
    if row.prepare:
        why = row.prepare(ctx, d)
        if why:
            return finish_row(ctx, row, d, rec, outcome("NOT RUN", why), []), False
    exits = []
    write_json(d / "status.json", dict(rec, status="RUNNING"))
    try:
        with open(d / "log.txt", "a") as log:
            for step in row.steps(ctx, d):
                e = run_step(ctx, d, step, log)
                exits.append(e)
                write_json(d / "exits.json", exits)  # every exit code at once, so a stop keeps it
                if not e["ok"]:
                    break
    finally:
        clean_work(ctx, d)  # stores and images of the row go; logs and results stay (also after a stop)
    if ctx.plant(row.id) == "corrupt":
        plant_corrupt(d)
    try:
        oc = row.verify(ctx, d, exits)
    except Exception as e:  # a verifier that breaks on a result is a FAIL, never a pass
        oc = outcome("FAIL", f"the verifier failed: {type(e).__name__}: {e}")
    return finish_row(ctx, row, d, rec, oc, exits), False


def clean_work(ctx, d):
    """Deletes what the row's tools made under rows/<id>/work*/ (stores, images, MinIO data), keeping the *.log
    files directly in work*/ (server.log; a store's write log is a *.log file too, deeper, and goes). Only inside
    this run's own row folder."""
    for w in sorted(d.glob("work*")):
        if not w.is_dir() or ctx.run.resolve() not in w.resolve().parents:
            continue
        for p in sorted(w.rglob("*"), key=lambda x: -len(x.parts)):
            try:
                if p.is_symlink() or p.is_file():
                    if not (p.suffix == ".log" and p.parent == w):
                        p.unlink()
                elif p.is_dir() and not any(p.iterdir()):
                    p.rmdir()
            except OSError:
                pass


def plant_corrupt(d):
    """A planted wrong answer in a result file of the row (dry proof that each verifier catches it): the first
    `ok`/`pass` true becomes false, or a manifest step's status becomes FAIL."""
    for f in sorted(d.rglob("*.json"), key=lambda x: (not x.name.startswith("manifest-"), str(x))):
        if f.name in ("status.json", "exits.json"):
            continue
        r = load_json(f)
        if not isinstance(r, dict):
            continue
        if r.get("contract") == "fair-manifest-1" and r.get("steps"):
            st = r["steps"][0]
            st.setdefault("statuses", {})["Q1"] = "FAIL"
            st.setdefault("codes", []).append("QUERY_Q1_FAIL")
            r["summary"]["codes"] = dict(r["summary"].get("codes") or {}, QUERY_Q1_FAIL=1)
            r["summary"]["publishable"] = False
        elif isinstance(r.get("queries"), dict) and r["queries"]:
            q = sorted(r["queries"])[0]
            r["queries"][q]["ok"] = False
            r["queries"][q]["status"] = "FAIL"
        elif isinstance(r.get("checks"), dict) and r["checks"]:
            k = sorted(r["checks"])[0]
            r["checks"][k] = False
        elif r.get("pass") is True:
            r["pass"] = False
        elif r.get("ok") is True:
            r["ok"] = False
        else:
            continue
        write_json(f, r)
        (d / "PLANTED").write_text(f"corrupt: {f}\n")
        return
    (d / "PLANTED").write_text("corrupt: no result file to corrupt\n")


def finish_row(ctx, row, d, rec, oc, exits):
    rec.update(oc)
    rec["ended"] = now()
    rec["exits"] = [{"step": e["step"], "exit": e["exit"], "secs": e["secs"]} for e in exits]
    rec["planted"] = ctx.plant(row.id)
    rec["label"] = ctx.label
    write_json(d / "status.json", rec)
    print(f"run.py: {row.id}: {oc['status']}" + (f" ({oc['why']})" if oc["why"] else ""), flush=True)
    return rec


def start_docker(ctx):
    """Starts Docker Desktop and waits until `docker info` answers 3 times in a row, 5 s apart (up to 5 min). A quit
    in progress answers for a while and then goes away: R4 once started while Docker was still stopping."""
    if ctx.os != "Darwin":
        return
    wait_docker(False, 120)  # a quit of ours (or anyone's) in progress ends first
    subprocess.run(["open", "-a", "Docker"], check=False)
    if wait_docker(True, 300):
        ctx.started_docker = True


def wait_docker(up, secs, stable=3):
    """True when docker_running() == up for `stable` checks in a row, 5 s apart, within `secs`."""
    n, end = 0, time.time() + secs
    while time.time() < end:
        n = n + 1 if docker_running() == up else 0
        if n >= stable:
            return True
        time.sleep(5)
    return False


def quit_docker(ctx):
    if ctx.started_docker and ctx.os == "Darwin":
        subprocess.run(["osascript", "-e", 'quit app "Docker"'], check=False)
        wait_docker(False, 120)  # the VM takes a while to stop; the next row's preflight must not see it
        ctx.started_docker = False


def git_state(repo):
    def g(*a):
        return subprocess.run(["git", "-C", str(repo)] + list(a), capture_output=True, text=True).stdout.strip()
    return {"commit": g("rev-parse", "HEAD"), "branch": g("branch", "--show-current"), "dirty": bool(g("status", "--porcelain", "--untracked-files=no"))}


def cmd_run(a):
    sizes_path = Path(a.sizes)
    sizes = load_sizes(sizes_path, a.set)
    git = git_state(REPO)
    if not a.dry and git["dirty"]:
        raise SystemExit("run.py: a timed run needs a clean checkout (git status shows changes): commit first")
    run_dir = Path(a.run_dir) if a.run_dir else NOTES / "launch-proof" / f"{datetime.date.today()}-{'dry' if a.dry else 'timed'}-{git['commit'][:7]}"
    if (REPO / "results") in run_dir.resolve().parents or run_dir.resolve() == (REPO / "results"):
        raise SystemExit("run.py: the run folder must not be under results/")
    run_dir.mkdir(parents=True, exist_ok=True)
    meta = load_json(run_dir / "run.json")
    if meta and meta.get("mode") != ("dry" if a.dry else "timed"):
        raise SystemExit(f"run.py: {run_dir} is a {meta.get('mode')} run: use another --run-dir")
    if meta and meta.get("git", {}).get("commit") != git["commit"]:
        raise SystemExit(f"run.py: {run_dir} ran commit {meta['git']['commit'][:7]}, this checkout is {git['commit'][:7]}: use another --run-dir")
    plants = dict(p.split("=", 1) for p in a.plant or [])
    ctx = Ctx(run_dir, a.dry, sizes, sizes_path, plants, a.data_from, docker_mode=a.docker, quiet_wait_min=a.quiet_wait_min)
    rows = all_rows(ctx)
    windows = set(a.window or [])
    only = set(x for o in a.only or [] for x in o.split(",") if x)
    sel = select(ctx, rows, windows, only)
    ctx._selected = sel
    again = set(x for o in a.again or [] for x in o.split(",") if x)
    meta = meta or {"mode": "dry" if a.dry else "timed", "created": now(), "git": git, "label": DRY_LABEL if a.dry else RUN_LABEL,
                    "repo": str(REPO), "machine": machine_name(), "os": f"{platform.system()} {platform.release()} {platform.machine()}"}
    meta.setdefault("invocations", []).append({"at": now(), "argv": sys.argv[1:], "sizes": str(sizes_path),
                                               "sizes_sha256": hashlib.sha256(json.dumps(sizes, sort_keys=True).encode()).hexdigest(),
                                               "rows": [r.id for r in sel]})
    write_json(run_dir / "run.json", meta)
    write_json(run_dir / "sizes.json", sizes)
    signal.signal(signal.SIGTERM, on_signal)
    signal.signal(signal.SIGINT, on_signal)
    last_docker = max((i for i, r in enumerate(sel) if r.docker == "on"), default=None)
    try:
        for i, row in enumerate(sel):
            if row.docker != "on":
                quit_docker(ctx)  # only a Docker this run started; the next Docker row starts it again
            run_row(ctx, row, again=row.id in again)
            if i == last_docker:
                quit_docker(ctx)
    except Interrupted as e:
        print(f"run.py: stopped by {e}; the row in progress is marked INTERRUPTED and runs again on the next call", flush=True)
        for row in sel:
            d = ctx.rowdir(row.id)
            st = load_json(d / "status.json")
            if st and st.get("status") == "RUNNING":
                st["status"] = "INTERRUPTED"
                write_json(d / "status.json", st)
        quit_docker(ctx)
        report(ctx, rows)
        return 130
    rep = report(ctx, rows)
    if not ctx.dry and a.publish != "none":
        publish(ctx, rows, ("PASS",) if a.publish == "pass" else ("PASS", "LOSS"))
    bad = [r for r in rep["rows"] if r["status"] == "FAIL" and r["id"] in {x.id for x in sel}]
    return 1 if bad else 0


# ----------------------------------------------------------------------------------------------------------------
# the report


def report(ctx, rows):
    out = []
    for r in rows:
        st = load_json(ctx.rowdir(r.id) / "status.json") or {}
        status = st.get("status", "NOT RUN")
        if status not in FINAL:
            status = "NOT RUN"
            why = f"not finished ({st.get('status', 'never started')})"
        else:
            why = st.get("why", "")
        head = st.get("headline") if status in ("PASS", "LOSS") else None  # never a number of a FAIL or NOT RUN row
        srcs = [os.path.relpath(s, ctx.run) if s.startswith(str(ctx.run)) else s for s in st.get("sources") or []]
        out.append({"id": r.id, "window": r.window, "title": r.title, "proves": r.proves, "status": status, "why": why,
                    "headline": head, "sources": srcs, "est": r.est, "planted": st.get("planted", "none")})
    meta = load_json(ctx.run / "run.json") or {}
    counts = {s: sum(1 for x in out if x["status"] == s) for s in FINAL}
    rep = {"run": str(ctx.run), "mode": meta.get("mode"), "label": meta.get("label"), "git": meta.get("git"), "machine": meta.get("machine"),
           "written": now(), "counts": counts, "rows": out}
    write_json(ctx.run / "report.json", rep)
    lines = [f"# Launch proof campaign: {ctx.run.name}", ""]
    if ctx.dry:
        lines += ["**DRY, busy machine: not results.** Every time below comes from a shared machine with other jobs; it "
                  "proves the rows and their checks work, never a speed.", ""]
    else:
        lines += ["Rows of window `any` run on a busy machine: their answers count, their times are not results.", ""]
    g = meta.get("git") or {}
    lines += [f"Commit `{g.get('commit', '?')[:12]}` ({g.get('branch', '?')}{', dirty' if g.get('dirty') else ''}); "
              f"machine {meta.get('machine', '?')}; written {rep['written']}.",
              f"PASS {counts['PASS']}, LOSS {counts['LOSS']}, FAIL {counts['FAIL']}, NOT RUN {counts['NOT RUN']}.", "",
              "A FAIL or NOT RUN row never shows a number. LOSS: every answer checked, a target missed (the numbers are shown).", "",
              "| window | row | what it proves | status | numbers (only PASS / LOSS) | source |", "|---|---|---|---|---|---|"]
    for x in out:
        why = f" ({x['why']})" if x["why"] else ""
        planted = f" [planted: {x['planted']}]" if x["planted"] not in ("none", None) else ""
        lines.append(f"| {x['window']} | {x['id']}: {x['title']} | {x['proves']} | **{x['status']}**{planted}{esc(why)} | "
                     f"{esc(headline_text(x['headline']))} | {esc(', '.join(x['sources'][:3]))} |")
    (ctx.run / "report.md").write_text("\n".join(lines) + "\n")
    return rep


def esc(s):
    return str(s).replace("|", "\\|").replace("\n", " ")


# ----------------------------------------------------------------------------------------------------------------
# publish (timed runs only): PASS and LOSS rows to results/launch-proof/<date>/<id>/, after a scan for private text


def private_hits(files, repo):
    """Text of a real data set in a result file: a needle of a real profile's truth.json, or a long string value."""
    needles = set()
    for t in (repo / "data").glob("real-*/truth.json"):
        tr = load_json(t) or {}
        for v in (tr.get("needles") or {}).values():
            if isinstance(v, str) and len(v) >= 4:
                needles.add(v)
    hits = []
    for f in files:
        f = Path(f)
        if not f.exists() or f.suffix not in (".json", ".md", ".jsonl"):
            continue
        text = f.read_text(errors="replace")
        for n in needles:
            if n in text:
                hits.append(f"{f}: a needle of a real data set")
        if f.suffix == ".json":
            for path, s in strings(load_json(f)):
                if len(s) > 400 and not s.startswith("/"):
                    hits.append(f"{f}: a long text at {path}")
    return hits


def strings(v, path=""):
    if isinstance(v, str):
        yield path, v
    elif isinstance(v, dict):
        for k, x in v.items():
            yield from strings(x, f"{path}/{k}")
    elif isinstance(v, list):
        for i, x in enumerate(v):
            yield from strings(x, f"{path}/{i}")


def publish(ctx, rows, statuses=("PASS", "LOSS")):
    date = datetime.date.today().isoformat()
    dest_root = ctx.repo / "results" / "launch-proof" / date
    for r in rows:
        st = load_json(ctx.rowdir(r.id) / "status.json") or {}
        if st.get("status") not in statuses:
            continue
        srcs = [Path(s) for s in st.get("sources") or [] if Path(s).exists() and Path(s).suffix in (".json", ".md")]
        hits = private_hits(srcs, ctx.repo)
        if hits:
            st["publish"] = {"refused": hits[:10]}
            write_json(ctx.rowdir(r.id) / "status.json", st)
            print(f"run.py: {r.id}: NOT published: possible private text: {hits[0]}", flush=True)
            continue
        dest = dest_root / r.id
        dest.mkdir(parents=True, exist_ok=True)
        man = {"row": r.id, "status": st["status"], "run": str(ctx.run), "files": {}}
        for s in srcs:
            shutil.copy2(s, dest / s.name)
            man["files"][s.name] = sha256_file(dest / s.name)
        write_json(dest / "MANIFEST.json", man)
    if dest_root.exists():
        shutil.copy2(ctx.run / "report.md", dest_root / "report.md")


# ----------------------------------------------------------------------------------------------------------------
# plan and preflight commands


def cmd_plan(a):
    sizes = load_sizes(Path(a.sizes), a.set)
    ctx = Ctx(Path(a.run_dir) if a.run_dir else NOTES / "launch-proof" / "PLAN", a.dry, sizes, a.sizes)
    rows = all_rows(ctx)
    windows = set(a.window or [])
    only = set(x for o in a.only or [] for x in o.split(",") if x)
    sel = select(ctx, rows, windows, only)
    ctx._selected = sel
    for r in sel:
        need = "; ".join(filter(None, [n(ctx) for n in r.needs])) or ""
        print(f"[{r.window}] {r.id}: {r.title}\n    proves: {r.proves}\n    estimate: {r.est}" + (f"\n    NOT RUN now: {need}" if need else ""))
        if a.commands and not need:
            d = ctx.rowdir(r.id)
            try:
                for s in r.steps(ctx, d):
                    env = " ".join(f"{k}={v}" for k, v in s.env.items())
                    print(f"    $ {(env + ' ') if env else ''}{shlex.join(s.argv)}" + (f"   (in {s.cwd})" if s.cwd else ""))
            except Exception as e:  # a plan with a row that cannot make its commands yet (a missing tree)
                print(f"    (commands not shown: {e})")
    return 0


def cmd_preflight(a):
    sizes = load_sizes(Path(a.sizes), a.set)
    ctx = Ctx(Path(a.run_dir) if a.run_dir else NOTES, a.dry, sizes, a.sizes)
    r = readings(ctx)
    print(json.dumps(r, indent=2))
    probe = Row("probe", "1", "", "", lambda c, d: [], None)
    probs = preflight_problems(ctx, probe, r)
    print("preflight: " + ("quiet: a timed row may start" if not probs else "NOT quiet: " + "; ".join(probs)))
    return 0 if not probs else 4


def cmd_report(a):
    run_dir = Path(a.run_dir)
    meta = load_json(run_dir / "run.json")
    if not meta:
        raise SystemExit(f"run.py: {run_dir} has no run.json")
    sizes = load_json(run_dir / "sizes.json")
    ctx = Ctx(run_dir, meta["mode"] == "dry", sizes, run_dir / "sizes.json")
    rep = report(ctx, all_rows(ctx))
    print((run_dir / "report.md").read_text())
    return 1 if rep["counts"]["FAIL"] else 0


def main(argv=None):
    ap = argparse.ArgumentParser(prog="run.py", description=__doc__.split("\n")[0])
    sub = ap.add_subparsers(dest="cmd", required=True)
    for name in ("plan", "run", "preflight", "report"):
        p = sub.add_parser(name)
        p.add_argument("--run-dir")
        if name == "report":
            continue
        p.add_argument("--dry", action="store_true", help="a dry run: untimed, busy machine, nothing to results/")
        p.add_argument("--sizes", help="default: sizes.json, or sizes-dry.json with --dry")
        p.add_argument("--set", action="append", help="change one size: key.sub=JSON")
        if name in ("plan", "run"):
            p.add_argument("--window", action="append", choices=WINDOWS)
            p.add_argument("--only", action="append", help="row ids, comma separated")
        if name == "plan":
            p.add_argument("--commands", action="store_true", help="print each row's exact commands")
        if name == "run":
            p.add_argument("--again", action="append", help="run these rows again (the old folder is kept beside)")
            p.add_argument("--plant", action="append", help="ID=KIND: lost, wrong, refused (magpie-proof rows), corrupt (any row: "
                           "a wrong answer written into its result file), missing (Z-cost: one input taken out)")
            p.add_argument("--data-from", help="a checkout whose data/real-* to clone (APFS clone: no disk used)")
            p.add_argument("--docker", default="as-is", choices=("as-is", "start-and-quit"))
            p.add_argument("--publish", default="pass-loss", choices=("pass-loss", "pass", "none"),
                           help="which rows a non-dry run copies to results/launch-proof/<date>/ (after the scan for private text)")
            p.add_argument("--quiet-wait-min", type=float, default=30.0)
    a = ap.parse_args(argv)
    if a.cmd != "report" and not a.sizes:
        a.sizes = str(HERE / ("sizes-dry.json" if a.dry else "sizes.json"))
    return {"plan": cmd_plan, "run": cmd_run, "preflight": cmd_preflight, "report": cmd_report}[a.cmd](a)


if __name__ == "__main__":
    sys.exit(main())
