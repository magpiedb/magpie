"""Untimed dev rehearsal. Fake AWS and host readings, real wheel, Rust binaries, gates and answers."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile
import tempfile
from unittest.mock import Mock, patch

import release
from release import HERE, Session
from release_plan import check_spur, jobs, read, require, verify
import release_worker as worker


def expect(reason, action):
    try:
        action()
    except Exception as ex:
        if reason not in str(ex):
            raise
        print("refused:", reason, flush=True)
        return
    raise RuntimeError("did not refuse: " + reason)



def reports(root):
    """Use only copies in our private fixture. Never add reconstructed rows to real results."""
    from release_plan import BASE, OLD, PROFILES, fair_files, filename, inputs, sha, TOTALS
    from release import ROOT, save

    mock = root / "fixture"
    (mock / "results").mkdir(parents=True)
    out = mock / "out"
    old = ROOT / "results/fair" / OLD
    plan = dict(run="fixture-only", dry=False, versions={BASE: {}}, created="2026-12-13", commit="fixture",
                inputs=inputs(ROOT))
    for p in PROFILES:
        for on in (False, True):
            result, manifest, steps = (out / f for f in fair_files(p, on))
            result.parent.mkdir(parents=True, exist_ok=True)
            source = old / ("pieces-on" if on else "")
            data, m = read(source / result.name), read(source / manifest.name)
            if not on and p == "heavy":
                data["ingest_seconds"] = 10
                data["queries"]["Q8"]["warm_ms"] = [1] * 7
            if on and p == "heavy":
                # The other sign than pieces off: a table that calls the wrong store the default shows it.
                data["queries"]["Q8"]["warm_ms"] = [0.001] * 7
            save(result, data)
            m["pieces"] = on
            m["planned"] = m["planned"][:1]
            m["steps"] = m["steps"][:1]
            m["steps"][0]["result_sha256"] = sha(result)
            m["runner_checks"] = m["runner_checks"][:2]
            save(manifest, m)
            steps.write_text("".join(l for l in (source / steps.name).read_text().splitlines(True) if "magpie:" in l))
    historical = ROOT / "results/spurdb-2026-12-12"
    for job in jobs(plan, out):
        v, step, e, data, i, c = job
        # Normalize old names. Replicate a pass only to exercise the report and completeness checks.
        dest = out / filename(job)
        key = Path(filename((v, step, e, data, 0, c))).name
        if v == BASE and c and data == "swe":
            key = key.replace("-local", f"-conns{c}-local")
        if step == "steady" and "@s3" in e:
            key = key.replace("-steady-s3", "-s3")
        # F145 never ran pieces on S3, nor for the steady load on 8 CPUs: there the other file stands in.
        r = read((sorted(historical.glob("?/" + key)) or sorted(historical.glob("?/" + key.replace("-pieces", ""))))[0])
        if step == "queries" and (e, data) == ("magpie@local", "swe"):
            r["queries"]["trace_by_id"][0]["warm"]["median_ms"] = 1e6   # pieces off loses, on (the default) wins
        r.update(machine=plan["run"], engine=e, gate=dict(load=0, free=99, max_load=2))
        if e == "magpie+pieces@s3" and step == "queries":
            r["store_of"] = e
        if step == "queries-latest":
            r["queries"] = {"trace_by_id": r["queries"]["trace_by_id"]}
        worker.redact(r)
        dest.parent.mkdir(parents=True, exist_ok=True)
        save(dest, r)
    save(mock / "plan.json", plan)
    save(mock / "cleanup-proof.json", dict(run=plan["run"]))
    save(out / "session.json", dict(plan=plan,
         files={str(f.relative_to(out)): sha(f) for f in out.rglob("*") if f.is_file()},
         binaries=dict.fromkeys(["magpie-bench", "magpie-server", "spurload", "spurdb-" + BASE], "a" * 64),
         pools={d + x: "b" * 64 for d in TOTALS for x in (".bin", ".idx", ".json", ".truth.json")}))
    (mock / "result.tgz").touch()
    save(mock / "state.json", dict(clean=True, proof_sha256=sha(mock / "cleanup-proof.json"),
         plan_sha256=sha(mock / "plan.json"), verified=sha(mock / "result.tgz"), receipt=sha(out / "session.json")))
    with patch.object(release, "ROOT", mock), patch.object(release, "inputs", return_value=plan["inputs"]):
        release.report(mock, stage=True)
        staged = mock / "results/release/fixture-only"
        audit = (mock / "report/claims.tsv").read_text()
        require("changed\tdocs-site/benchmarks.mdx load heavy Magpie\t158.7\t10.0" in audit and
                "false now\tdocs-site/benchmarks.mdx Q8 heavy: win" in audit and "still true" in audit, "claim change")
        require("2026-12-13" in (staged / "ROWS.md").read_text() and "2026-12-05" in (staged / "ROWS.md").read_text()
                and (staged / f"SpurDB-{BASE}.md").read_text().count("### ") == 5, "missing session or table")
        rows, spur = (staged / "ROWS.md").read_text(), (staged / f"SpurDB-{BASE}.md").read_text()
        section = lambda text, title: text.split(f"### {title}\n")[1].split("\n### ")[0]
        line = lambda text, start: next(l for l in text.splitlines() if l.startswith(start))
        require("**win**" in line(section(rows, "Default (pieces on), median ms of seven warm runs"), "| Q8").split("|")[5]
                and "**loss**" in line(section(rows, "Pieces off, median ms of seven warm runs"), "| Q8").split("|")[5]
                and rows.count("| Default (pieces on) | Pieces off |") == 2, "ROWS.md: the default store is the one with pieces on")
        head = [x.strip() for x in line(section(spur, "`swe` local disk, 4 CPUs"), "| |").split("|")]
        one = [x.strip() for x in line(section(spur, "`swe` local disk, 4 CPUs"), "| One whole trace by id, warm").split("|")]
        require(head[4:] == ["Magpie, pieces off", "Magpie (default, pieces on)", "Default Magpie against SpurDB", ""]
                and one[4].startswith("1,000,000") and one[6].startswith("win"), "SpurDB: the default store is the one with pieces on")
        require("| Magpie (default, pieces on) |" in section(spur, "`long` S3, 4 CPUs"), "SpurDB: S3 without the default store")
        eight = line(section(spur, "`long` local disk, 8 CPUs"), "| Steady load of 300 s").split("|")
        require(eight[5].strip() != "-", "SpurDB: no steady load of the default store on 8 CPUs")
        require(not (staged / "state.json").exists(), "private state copied")
        dest.write_bytes(dest.read_bytes() + b" ")
        expect("result digest mismatch", lambda: release.report(mock))
    # A new wheel has its own calibration. The old binaries and medians do not get rerun or pooled.
    paths = set()
    for trial in jobs(dict(plan, versions=[BASE, "0.2.0"]), mock):
        v, step, e, data, i, c = trial
        target = mock / filename(trial)
        require(target not in paths, "overlapping version results")
        paths.add(target)
        if step == "tune":
            target.parent.mkdir(parents=True, exist_ok=True)
            save(target, {"send": {"mb_per_s": 100 if c == 512 else 1}})
        if v == "0.2.0" and c and step != "tune":
            require(c == 512, "wrong calibration")
    print("PASS archived fixtures, changed cells, version sweep, publication filter and tampering")


def boot(root, s):
    """Run user data with no system commands on PATH. Fake the host, check the real payload."""
    text = (s.folder / "boot.sh").read_text()
    text = (text.replace("W=/mnt/nvme", 'W="$FAKE_CLOUD/machine"')
            .replace("/var/log/magpie-release.log", '"$FAKE_CLOUD/boot.log"')
            .replace("/usr/share/dict", '"$FAKE_CLOUD/dict"')
            .replace('export PATH="$CARGO_HOME/bin:/usr/local/bin:$PATH"', 'export PATH=/nonexistent'))
    stubs = """
shutdown() { echo "$*" >> "$FAKE_CLOUD/power"; return "$ARM"; }
poweroff() { echo poweroff >> "$FAKE_CLOUD/power"; }
lsblk() { echo '/dev/nvme1n1 Amazon EC2 NVMe Instance Storage'; }
awk() { /usr/bin/awk "$@"; }
mkfs.xfs() { [[ "$*" == '-q /dev/nvme1n1' ]]; }
mount() { [[ "$*" == "-o noatime /dev/nvme1n1 $W" ]]; }
mkdir() { /bin/mkdir "$@"; }
cp() { /bin/cp "$@"; }
dnf() { :; }
curl() { :; }
sh() { :; }
tar() { :; }
ulimit() { :; }
grep() { echo node; }
sha256sum() { if [[ "$PWD" == "$W/in" ]]; then /usr/bin/shasum -a 256 "$@"; else
    read -r line; [[ "$line" == node ]] || echo "$line" | /usr/bin/shasum -a 256 "$@"; fi; }
aws() { "$TEST_PYTHON" -B "$FAKE_CLOUD/bin/aws" "$@"; }
python3() { [[ "$*" == "-B in/release_worker.py $W" ]] && echo worker >> "$FAKE_CLOUD/power"; }
"""
    for rc in (1, 0):
        env = dict(TEST_PYTHON=sys.executable, PATH="/nonexistent", FAKE_CLOUD=str(root), ARM=str(rc))
        result = subprocess.run(["/bin/bash", "-c", stubs + text], env=env, cwd=root)
        power = root / "power"
        require(result.returncode == rc and power.read_text().splitlines() ==
                ["-h +480"] + ([] if rc else ["worker"]) + ["poweroff"], "boot or shutdown guard")
        power.unlink()
    return root / "machine"


def rehearse(root):
    reports(root)
    fake = root / "bin"
    fake.mkdir()
    shutil.copyfile(HERE / "release-fake-aws.py", fake / "aws")
    (fake / "aws").chmod(0o700)
    # No real power requirement for untimed dev. Stub only the readings of the busy Mac and Docker.
    for name, text in {"pmset": "echo 'AC Power (fixture)'", "memory_pressure": "echo 'System-wide memory free percentage: 81%'",
                       "sysctl": 'if [ "$*" = "-n vm.loadavg" ]; then echo "{ 1 1 1 }"; else exec /usr/sbin/sysctl "$@"; fi',
                       "docker": "exit 1"}.items():
        path = fake / name
        path.write_text("#!/bin/bash\n" + text + "\n")
        path.chmod(0o700)
    for key in list(os.environ):
        if key.startswith(("AWS_", "FAIR_", "MAGPIE_", "CARGO_TARGET", "RUSTFLAGS")):
            del os.environ[key]
    os.environ.update(FAKE_CLOUD=str(root), PATH=f"{fake}:" + os.environ["PATH"],
                      SDKROOT="/Library/Developer/CommandLineTools/SDKs/MacOSX26.sdk",
                      AWS_EC2_METADATA_DISABLED="true", PORT="26784", CARGO_BUILD_JOBS="4")
    require(Path(shutil.which("aws")) == fake / "aws", "unsafe PATH")
    s = Session(root / "notes")
    s.up("HEAD", dry=True)
    expect("verified complete", s.fetch)
    with patch.object(release, "aws", return_value={"PriceList": []}):
        expect("missing price", release.price)
    with patch.dict(s.info, launch="2000-01-01T00:00:00+00:00"):
        require(s.watch() == "deadline", "watcher never stopped at its deadline")
    s.start()
    expect("PreconditionFailed", s.start)
    w = boot(root, s)
    cmd = [sys.executable, "-B", w / "in/release_worker.py", w]
    # The worker is independent of the watching process. Kill only our own observer.
    with (root / "worker.log").open("w") as log:
        remote = subprocess.Popen(cmd, stdout=log, stderr=log, start_new_session=True)
        try:
            observer = subprocess.Popen([sys.executable, "-B", HERE / "release.py", "watch"],
                                        env=dict(os.environ, NOTES=str(s.folder)))
            try:
                import time
                time.sleep(2)
                require(observer.poll() is None, "watch exited early")
                observer.terminate()
                observer.wait(10)
            finally:
                if observer.poll() is None:
                    observer.kill()
                    observer.wait()
            expect("verified complete", s.fetch)
            print("watch disconnected, waiting for dev", flush=True)
            require(remote.wait() == 0, "dev worker failed")
        except BaseException:
            if remote.poll() is None:
                remote.wait()
            print((root / "worker.log").read_text()[-2000:])
            raise
    s = Session(s.folder)
    require(s.watch() == "complete", "reconnect failed")
    s.fetch()
    expect("already started", s.start)
    archive = root / "bucket/out/result.tgz"
    original_archive = archive.read_bytes()
    archive.write_bytes(original_archive + b" ")
    expect("archive checksum", s.fetch)
    archive.write_bytes(original_archive)
    s.fetch()
    out = s.folder / "out"
    plan = read(s.folder / "plan.json")
    verify(out, plan)
    require(plan["dry"] and not read(out / "fair/manifest-dev-nodocker.json")["summary"]["publishable"], "timed dry")
    job = next(j for j in jobs(plan, out) if j[1] == "queries")
    r = read(out / worker.filename(job))
    r["queries"]["trace_by_id"][0]["ok"] = False
    expect("wrong or unredacted", lambda: check_spur(r, plan, job))
    r["queries"]["trace_by_id"][0]["ok"] = True
    next(a for a in r["queries"]["trace_by_id"] if "cold" in a).pop("cold")
    expect("missing or unexpected cold", lambda: check_spur(r, plan, job))
    expect("claimed", lambda: worker.worker(w))
    # The word that the generator plants is in the note of Q22 in every run. A real word or a real text is refused.
    os.chdir(w / "src")
    note = Path("note.json")
    truth = read("data/dev/truth.json")["needles"]
    account = "1" * 12
    check = lambda text: (note.write_text(json.dumps({"note": text})), worker.no_private(Path("."), ["note.json"], ["dev"], account, w))
    require(any(x in (out / f).read_text() for f in worker.fair_files("dev", False) for x in truth.values() if isinstance(x, str)),
            "no planted word in the results: this test proves nothing")
    check("a word of the generator: " + truth["RARE"])
    expect("private value", lambda: check("account " + account))
    real = next(json.loads(line)["input"] for line in open("data/dev/spans.ndjson") if len(json.loads(line).get("input") or "") > 80)
    expect("a text of dev", lambda: check(real[:60]))
    (Path("data/dev/truth.json")).rename("truth.keep")
    Path("data/dev/truth.json").write_text(json.dumps({"needles": {"RARE": "notplanted"}}))
    expect("private value", lambda: check("a notplanted word"))
    Path("truth.keep").replace("data/dev/truth.json")
    os.chdir(root)
    for fault, error in [("build", "non-zero exit"), ("disk", "insufficient free disk"), ("deadline", "dead-man deadline"),
                         ("answer", "fair failed"), ("last check", "planted")]:
        attempt = root / fault
        attempt.mkdir()
        (attempt / "in").symlink_to(w / "in")
        (attempt / "src").mkdir()
        (attempt / "tmp").mkdir()
        actual_build = worker.build
        def fail_build(folder, p):
            Path("Cargo.toml").write_text("invalid TOML")
            return actual_build(folder, p)
        def reuse(folder, p):
            (folder / "target").symlink_to(w / "target")
            return read(out / "session.json")["binaries"]
        original = worker.prepare
        def corrupt(folder, p):
            original(folder, p)
            truth = Path("data/dev/truth.json")
            t = read(truth)
            t["q1_rare_spans"] += 1
            truth.write_text(json.dumps(t))
        from contextlib import ExitStack
        with ExitStack() as stack:
            stack.enter_context(patch.object(worker, "build", fail_build if fault == "build" else reuse))
            if fault == "disk":
                stack.enter_context(patch.object(worker.shutil, "disk_usage", return_value=type("Full", (), {"free": 0})()))
            if fault == "deadline":
                clock = worker.check_time
                stack.enter_context(patch.object(worker, "check_time", lambda dry: clock(False, 480 * 60)))
            if fault == "answer":
                stack.enter_context(patch.object(worker, "prepare", corrupt))
            if fault == "last check":
                # Every step is good and only the last check fails, as on 2026-12-14.
                stack.enter_context(patch.object(worker, "jobs", lambda *_: []))
                stack.enter_context(patch.object(worker, "verify", Mock(side_effect=ValueError("planted"))))
            expect(error, lambda: worker.worker(attempt))
        os.chdir(root)
        require(s.status()["state"] == "failed" and (attempt / "out").exists() == (fault == "last check"),
                "fault let run through")
        require((root / "bucket/out/unverified.tgz").exists() == (fault == "last check"), "a failed run keeps its results")
        if fault == "answer":
            require("QUERY_Q1_FAIL" in read(attempt / "raw/default/manifest-dev-nodocker.json")["summary"]["codes"], "wrong failure")
        expect("already started", s.start)
        expect("verified complete", s.fetch)
    # A lost launch reply left only the client token. Cleanup must still find our machine.
    s.update(instance=None)
    (root / "denied").touch()
    expect("AccessDenied", s.down)
    require(not (s.folder / "cleanup-proof.json").exists(), "unverified cleanup")
    (root / "denied").unlink()
    s.update(instance="i-test")
    s.down()
    with tarfile.open(s.folder / "unverified.tgz") as tg:
        require("fair/manifest-dev-nodocker.json" in tg.getnames(), "results lost with the bucket")
    require(not any((root / f).exists() for f in ("live", "bucket", "role", "profile", "sg")), "fake cloud not clean")
    print("PASS dev only, untimed, fake AWS, no release results")


if __name__ == "__main__":
    # `test-release.py reports`: only the tables, from the archived files (seconds, no build).
    with tempfile.TemporaryDirectory(prefix="magpie-release-") as tmp:
        try:
            (reports if sys.argv[1:] == ["reports"] else rehearse)(Path(tmp).resolve())
        finally:
            os.chdir(HERE)
