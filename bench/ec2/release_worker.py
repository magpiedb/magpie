"""One independent worker. Cloud-init owns it, even when the operator disconnects."""
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import time
import tarfile
import traceback

from release_plan import (BASE, PROFILES, check_fair, check_spur, fair_files, filename, gate,
                          jobs, read, require, sha, verify)


def run(*args, **kwargs):
    return subprocess.run(list(map(str, args)), check=True, **kwargs)


def capture(*args):
    return run(*args, capture_output=True, text=True).stdout.strip()


def disk(folder, dry):
    require(shutil.disk_usage(folder).free > (2 if dry else 160) * 2**30, "insufficient free disk")


def check_time(dry, uptime=None):
    if not dry:
        if uptime is None:
            uptime = float(Path("/proc/uptime").read_text().split()[0])
        require(uptime < 470 * 60, "dead-man deadline")


def build(w, plan):
    target = Path(os.environ["CARGO_TARGET_DIR"])
    for args in (["-p", "magpie-bench", "-p", "magpie-server"],
                 ["--manifest-path", "bench/spurdb/loadgen/Cargo.toml"]):
        run("nice", "-n", "12", "cargo", "build", "--locked", "--release", "-j", 4, *args)
    bins = {}
    for name in ("magpie-bench", "magpie-server", "spurload"):
        bins[name] = sha(target / "release" / name)
    for v in plan["versions"]:
        venv = w / v
        python = venv / "bin/python"
        run("uv", "venv", "--python", "3.12", venv)
        req = Path("bench/spurdb/requirements.txt").read_text().splitlines()
        lock = w / f"{v}.txt"
        wheel = plan["versions"][v]
        lock.write_text("\n".join([l for l in req if not l.startswith("spurdb==")] +
                                  [f"spurdb @ {wheel['url']}#sha256={wheel['sha256']}"]))
        run("nice", "-n", "12", "uv", "pip", "install", "--only-binary", ":all:", "--python", python, "-r", lock)
        require(capture(python, "-c", "from importlib.metadata import version; print(version('spurdb'))") == v,
                "wrong wheel")
        bins["spurdb-" + v] = sha(venv / "bin/spurdb")
    return bins


def prepare(w, plan):
    for p in ("dev",) if plan["dry"] else ("dev", "small", "heavy"):
        run("node", "bench/gen.mjs", p, stdout=subprocess.DEVNULL)
    for f, digest in plan["inputs"].items():
        dest = Path("data") / f
        if f.startswith("real-"):
            dest.parent.mkdir(exist_ok=True)
            shutil.copyfile(w / "in" / f, dest)
        require(sha(dest) == digest, "data mismatch: " + f)


def pools(w, dry):
    (w / "pool").mkdir()
    hashes = {}
    for data in ("dev",) if dry else ("swe", "heavy", "long"):
        src = "data/" + ("real-swe-smith" if data in ("swe", "long") else data)
        # dev alone spans too many days for the last-day SQL shortcut. Use one day in the dry run.
        extra = ["--rounds", 1, "--days", 1] if dry else ["--rounds", 12, "--days", 7] if data == "long" else []
        for cmd, suffix in [("prep", ""), ("truth", ".truth.json")]:
            dest = w / "pool" / (data + suffix)
            run(os.environ["SPURLOAD"], cmd, "--data", src, "--out", dest, *extra)
            for file in ([dest] if suffix else [dest.with_suffix(ext) for ext in (".bin", ".idx", ".json")]):
                hashes[file.name] = sha(file)
    return hashes


def fair(w, plan, bins, p, on):
    dry = plan["dry"]
    work = w / "raw" / ("pieces" if on else "default")
    env = dict(os.environ, ONLY="magpie", RESULTS=str(work), FAIR_PIECES=str(int(on)),
               FAIR_MAGPIE_SHA256=bins["magpie-bench"], FAIR_UNTIMED=str(int(dry)))
    # run-fair exits 1 for a deliberately unpublishable, untimed manifest.
    cp = subprocess.run(["bench/run-fair.sh", p, "nodocker"], env=env)
    require(cp.returncode == int(dry), "fair failed")
    if dry:
        require(read(work / f"manifest-{p}-nodocker.json")["summary"]["codes"] == {"UNTIMED": 1}, "fair failed")
    for f in fair_files(p, on):
        dest = w / "out" / f
        dest.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(work / dest.name, dest)
    check_fair(w / "out", plan, p, on)


def strings(o):
    if isinstance(o, str):
        yield o
    elif isinstance(o, (dict, list)):
        for k, x in o.items() if isinstance(o, dict) else enumerate(o):
            yield from strings(k)
            yield from strings(x)


def no_private(out, names, real, account, w):
    """No result holds the account number, or a word or a text of a real data set.

    The words that our own public generator plants in every data set (bench/gen.mjs) are not private: the note of a
    question names one of them, in every run. A check that refused them threw away a whole run (2026-12-14).
    """
    planted = Path("bench/gen.mjs").read_text()
    reject = [account.encode()]
    for p in real:
        reject.extend(x.encode() for x in read(Path("data") / p / "truth.json")["needles"].values()
                      if isinstance(x, str) and len(x) >= 3 and x not in planted)
    long = set()
    for name in names:
        data = (out / name).read_bytes()
        require(not any(x in data for x in reject), "private value in " + name)
        if name.endswith(".json"):
            # As the data file writes them. Short texts are the names and the units of our own report.
            long.update(json.dumps(x, ensure_ascii=False)[1:-1] for x in strings(json.loads(data)) if len(x) >= 40)
    patterns = w / "long-texts"
    patterns.write_text("".join(x + "\n" for x in sorted(long)))
    for p in real if long else ():
        found = subprocess.run(["grep", "-c", "-F", "-f", str(patterns), str(Path("data") / p / "spans.ndjson")],
                               capture_output=True, env=dict(os.environ, LC_ALL="C"))
        require(found.returncode == 1, "a text of " + p + " in the release output")


def pack(out, archive, names):
    with tarfile.open(archive, "w:gz") as tg:
        for name in names:
            tg.add(out / name, arcname=name, recursive=False)


def redact(r):
    # SQL, HTTP bodies, server metrics and errors can contain real data. Never pack them.
    r.pop("server_metrics", None)
    for attempts in r.get("queries", {}).values():
        for a in attempts:
            for key in ("sql", "request"):
                if key in a:
                    a[key + "_sha256"] = hashlib.sha256(json.dumps(a.pop(key)).encode()).hexdigest()


def spur(w, plan, job):
    v, step, engine, data, i, connections = job
    dry = plan["dry"]
    dest = w / "out" / filename(job)
    # Isolate all raw output, including error messages, from the files that can be fetched.
    work = w / "raw" / dest.stem / v
    work.mkdir(parents=True)
    venv = w / (BASE if v == "magpie" else v) / "bin"
    env = dict(os.environ, OUT=str(work), SPURDB=str(venv / "spurdb"), MACHINE=plan["run"],
               LOCAL_TEST=str(int(dry)), BUCKET=plan["run"])
    command = [] if dry else ["taskset", "-c", "8-15"]
    command += [venv / "python", "bench/spurdb/bench.py", "load" if connections else "queries", engine, data]
    if connections:
        command += ["--conns", connections]
        if step == "tune":
            command += ["--drop", 1]
        if step == "steady":
            command += ["--seconds", 320, "--window", 300, "--drop", 1]
    else:
        command += ["--runs", 1 if dry else 20]
        if step == "queries-latest":
            command += ["--table", "traces_latest", "--only", "trace_by_id", "--label", "latest"]
        elif "+c8" not in engine:
            command += ["--cold", 1 if dry else 20]
    # fair-quiet supplies the actual readings to its child. Save them outside stdout.
    reading = work / "gate"
    wrapper = 'printf "%s %s %s" "$FAIR_GATE_LOAD" "$FAIR_GATE_FREE" "$FAIR_GATE_MAX_LOAD" > "$1" || exit 1; shift; exec "$@"'
    run("node", "bench/fair-quiet.mjs", "wait", "--step", dest.name, "--",
        "bash", "-c", wrapper, "_", reading, *command, env=env)
    load, free, limit = map(float, reading.read_text().split())
    [raw] = work.glob("*.json")
    r = read(raw)
    r["gate"] = dict(load=load, free=free, max_load=limit)
    if not dry:
        gate(r["gate"])
    redact(r)
    check_spur(r, plan, job)
    dest.parent.mkdir(parents=True, exist_ok=True)
    dest.write_text(json.dumps(r, indent=1, allow_nan=False) + "\n")


def worker(w):
    os.chdir(w)
    Path("claimed").mkdir()  # one boot, one attempt, including after a failure
    plan = read("in/plan.json")
    dry = plan["dry"]
    uri = "s3://" + plan["run"]
    status = w / "status"
    phase = "start"

    def mark(state, step, **extra):
        nonlocal phase
        phase = step
        status.write_text(json.dumps(dict(state=state, step=step, **extra)))
        run("aws", "s3", "cp", "--only-show-errors", status, uri + "/out/status")

    def before(step):
        mark("running", step)
        check_time(dry)
        disk(w, dry)

    try:
        mark("ready", "awaiting run")
        while True:
            check_time(dry)
            if capture("aws", "s3api", "list-objects-v2", "--bucket", plan["run"], "--prefix", "start",
                       "--query", "Contents[0].Key", "--output", "text") == "start":
                break
            time.sleep(1 if dry else 10)
        before("source")
        run("tar", "-xzf", "in/code.tgz", "-C", "src")
        os.chdir("src")
        shutil.copyfile(w / "in/run-fair.sh", "bench/run-fair.sh")
        # The product is the given commit. The release runner and benchmark tooling are separately hashed.
        target = w / "target"
        os.environ.update(W=str(w), CARGO_BUILD_JOBS="4", CARGO_TARGET_DIR=str(target), TMPDIR=str(w / "tmp"),
                          SPURLOAD=str(target / "release/spurload"), MAGPIE=str(target / "release/magpie-server"),
                          FAIR_UNTIMED=str(int(dry)), FAIR_QUIET_POLL="5")
        before("build")
        bins = build(w, plan)
        before("inputs")
        prepare(w, plan)
        for p in PROFILES[:1] if dry else PROFILES:
            for on in (False, True):
                before(f"fair/{p}/pieces-{int(on)}")
                fair(w, plan, bins, p, on)
        before("OTLP pools and truth")
        hashes = pools(w, dry)
        # One wrong step makes the whole run invalid, but the steps after it still run: one night then shows every
        # problem, not only the first (the first run on EC2 stopped after 33 of 300 minutes).
        wrong = []
        for job in jobs(plan, w / "out"):
            before(filename(job))
            try:
                spur(w, plan, job)
            except Exception:
                wrong.append(filename(job))
                print("WRONG", wrong[-1], traceback.format_exc()[-2000:], flush=True)
                if len(wrong) > 4:
                    break
        if wrong:
            phase = ("WRONG " + " ".join(n.split("/", 1)[1].removesuffix(".json") for n in wrong))[:128]
            raise ValueError(f"{len(wrong)} wrong steps")
        before("verify")
        out = w / "out"
        files = {str(p.relative_to(out)): sha(p) for p in out.rglob("*") if p.is_file()}
        (out / "session.json").write_text(json.dumps(dict(plan=plan, binaries=bins, pools=hashes, files=files,
            rustc=capture("rustc", "-V"), node=capture("node", "-v")), indent=1))
        verify(out, plan)
        before("private text")
        account = json.loads(capture("aws", "sts", "get-caller-identity", "--output", "json"))["Account"]
        no_private(out, ["session.json", *files], ["dev"] if dry else ["real-wildchat", "real-swe-smith"], account, w)
        archive = w / "result.tgz"
        pack(out, archive, ["session.json", *sorted(files)])
        run("aws", "s3", "cp", "--only-show-errors", archive, uri + "/out/result.tgz")
        mark("complete", "verified", sha256=sha(archive))
    except Exception:
        # Hours of good steps must not go with the machine: the laptop takes this copy before it deletes the bucket.
        try:
            out = w / "out"
            names = sorted(str(p.relative_to(out)) for p in out.rglob("*") if p.is_file())
            if names:
                pack(out, w / "unverified.tgz", names)
                run("aws", "s3", "cp", "--only-show-errors", w / "unverified.tgz", uri + "/out/unverified.tgz")
        except Exception:
            print("no copy of the results", traceback.format_exc()[-1000:], flush=True)
        mark("failed", phase)
        raise


if __name__ == "__main__":
    worker(Path(sys.argv[1]).resolve())
