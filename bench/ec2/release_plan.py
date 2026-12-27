"""The same finite release plan and acceptance tests on both sides of S3."""
import hashlib
import json
import math
import re
from pathlib import Path

BASE = "0.1.0"
HOST = "m7gd.4xlarge"
OLD = HOST + "-2026-12-05"
PROFILES = ("dev", "small", "real-wildchat", "heavy")
QUESTIONS = ("trace_by_id", "count_rare_word", "newest50_common_word", "count_phrase",
             "newest50_traces_of_user", "tokens_per_model", "traces_failed_tool_and_model", "count_common_tool_since")
# F145 c/load--magpie-local--*.json. Same uncompressed requests for every server.
TOTALS = {"swe": (341370, 1122397971), "heavy": (126502, 4751535953), "long": (4096440, 13468775652)}
VARIANT = "zstd9-b1048576"


def require(condition, message):
    if not condition:
        raise ValueError(message)


def sha(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for piece in iter(lambda: f.read(2**20), b""):
            h.update(piece)
    return h.hexdigest()


def read(path):
    return json.loads(Path(path).read_bytes())


def inputs(root):
    """The reference hashes are independent of the files on the laptop."""
    hashes = {}
    for p in PROFILES:
        m = read(root / "results/fair" / OLD / f"manifest-{p}-nodocker.json")
        for f in ("spans.ndjson", "truth.json"):
            hashes[f"{p}/{f}"] = m["inputs"][f]["sha256"]
    for line in (root / "results/spurdb-2026-12-12/data.sha256").read_text().splitlines():
        digest, f = line.split()
        require(hashes.get(f, digest) == digest, "F105 and F145 disagree")
        hashes[f] = digest
    require(set(hashes) == {p + "/" + f for p in (*PROFILES, "real-swe-smith") for f in ("spans.ndjson", "truth.json")}
            and all(re.fullmatch("[0-9a-f]{64}", x) for x in hashes.values()), "missing or unexpected data input")
    return hashes


def fair_files(profile, pieces):
    folder = "fair/pieces-on" if pieces else "fair"
    return (f"{folder}/magpie-{VARIANT}{'-pieces' if pieces else ''}-{profile}.json",
            f"{folder}/manifest-{profile}-nodocker.json", f"{folder}/steps-{profile}-nodocker.ndjson")


def check_fair(out, plan, p, on):
    result, manifest, steps = (out / name for name in fair_files(p, on))
    m, r = read(manifest), read(result)
    dry = plan["dry"]
    require(m["planned"] == ["magpie:" + VARIANT] and len(m["steps"]) == 1 and
            m["profile"] == p and m["pieces"] is on and m["untimed"] is dry, "wrong fair plan")
    s = m["steps"][0]
    require(m["summary"]["publishable"] is (not dry) and m["summary"]["codes"] == ({"UNTIMED": 1} if dry else {})
            and not s["codes"] and s["exit"] == 0 and s["result_sha256"] == sha(result)
            and s["result_file"] == result.name, "fair manifest failed")
    if not dry:
        require(m["host"]["machine"]["ec2_instance_type"] == HOST and m["host"]["power"]["ok"]
                and m["host"]["cpus"] == 16 and m["host"]["platform"] == "linux", "wrong machine")
        gate(s["gate"])
    for f in ("spans.ndjson", "truth.json"):
        require(m["inputs"][f]["sha256"] == plan["inputs"][f"{p}/{f}"], "fair input mismatch")
    records = [json.loads(l) for l in steps.read_text().splitlines()]
    names = [prefix + m["planned"][0] for prefix in ("", "root:", "containers:")]
    require(len(records) == 3 and sorted(x["step"] for x in records) == sorted(names)
            and all(x["run_id"] == m["run_id"] and x["code"] == "OK" for x in records)
            and r["fair_run"]["run_id"] == m["run_id"]
            and r["fair_run"]["config_sha256"] == m["config_sha256"], "mixed fair session")
    require(r["profile"] == p and r["pieces"] is on and r["variant"] == VARIANT + ("+pieces" if on else "")
            and valid_time(r["ingest_seconds"]) and r["spans"] == m["inputs"]["spans.ndjson"]["lines"] and r["runs_per_query"] == 8
            and r["disk_inventory"]["snapshots"][0]["published_file_bytes"]["exact"] is True, "wrong fair row")
    for q in {"Q" + str(i) for i in range(1, 9)} | set(r["queries"]):
        x = r["queries"][q]
        require(x["ok"] is True and x["status"] == "ok" and len(x["warm_ms"]) == 7
                and all(valid_time(t) for t in x["warm_ms"]), "wrong fair answer " + q)


def gate(x):
    require(0 <= x["load"] < 2 and 40 < x["free"] <= 100 and x["max_load"] == 2, "busy machine")


def jobs(plan, out):
    """F145's public server columns, in pass order. No patched Magpie binaries."""
    dry = plan["dry"]
    # Finish the queries on one wheel's stores before the next wheel gets those paths.
    for v in plan["versions"]:
        yield from version_jobs(v, dry, out)


def version_jobs(version, dry, out):
    variants = [(version, "spurdb-" + fmt) for fmt in ("iceberg", "parquet")]
    # Pieces off, and on: the default of the product (D710). Where only one of them runs, it is the default.
    magpie = [("magpie", "magpie"), ("magpie", "magpie+pieces")]
    cases = [("swe", 3, "@local"), ("heavy", 2, "@local"), ("long", 2, "@local"),
             ("long", 1, "+c8@local"), ("long", 2, "@s3")]
    if dry:
        cases = [("dev", 1, "@local")]
    for data, passes, suffix in cases:
        engines = variants + ([] if version != BASE else magpie[1:] if suffix == "@s3" else magpie)
        best = {}
        if not dry and version != BASE:
            # A newer wheel has no F145 sweep. Try the public defaults across the F145 connection range.
            # Keep calibration out of the headline medians. The laptop reconstructs the choice from the files.
            sweep = ((64, 128, 256, 512) if data == "heavy" else (64, 128, 256, 512, 1024) if data == "swe"
                     else (512, 1024, 2048, 4096) if "c8" in suffix else (512, 1024, 2048))
            for v, e in variants:
                rates = {}
                for n in sweep:
                    trial = v, "tune", e + suffix, data, n, n
                    yield trial
                    rates[n] = read(out / filename(trial))["send"]["mb_per_s"]
                best[e] = max(rates, key=rates.get)
        for i in range(passes):
            for v, e in engines[::1 if i % 2 == 0 else -1]:
                if suffix == "@s3" and v == "magpie" and i:
                    continue
                # F145 TABLES.md, best group by median, including the second sweep on swe.
                n = (32 if v == "magpie" else 2048 if suffix != "@local" else 64 if data == "heavy"
                     else 1024 if data == "long" else 256 if e == "spurdb-iceberg" else 512)
                yield v, "load", e + suffix, data, i, (2 if dry else best.get(e, n))
        for v, e in engines:
            yield v, "queries", e + suffix, data, 0, 0
            if e == "spurdb-iceberg" and suffix == "@local" and data in ("long", "dev"):
                # The only question for which the view won (F145, c/queries-latest).
                yield v, "queries-latest", e + suffix, data, 0, 0
        if data == "long":
            for v, e in engines:
                # Only the 300 s rows that F145 could count. Parquet on S3 stopped answering at ~1k files.
                if (suffix == "@s3" and e != "spurdb-iceberg") or ("c8" in suffix and e == "magpie"):
                    continue
                n = 32 if v == "magpie" else 1024 if suffix == "@local" else 2048
                yield v, "steady", (e + suffix).replace("@", "+steady@"), data, 0, best.get(e, n)


def filename(job):
    v, step, e, data, i, _ = job
    name = re.sub("[^a-z0-9]+", "-", e)
    if step == "tune":
        return f"tuning/{v}/{name}--{data}-{i}.json"
    return f"spur/{v}/{step}--{name}--{data}{'.' + str(i + 1) if i else ''}.json"


def valid_time(x):
    return isinstance(x, (float, int)) and math.isfinite(x) and x > 0


def check_spur(r, plan, job):
    v, step, engine, data, i, connections = job
    dry = plan["dry"]
    require((r["engine"], r["step"], r["data"], r["machine"]) == (engine, "load" if step == "tune" else step, data, plan["run"])
            and r["cpus"] == ("0-7" if "+c8" in engine else "0-3"), "wrong SpurDB step")
    if connections:
        s, found = r["send"], r["found"]
        require(s["conns"] == connections and s["spans"] > 0 and s["status"]["200"] == s["requests"]
                and found["ok"] is True and found["spans_found"] == found["spans_accepted"] == s["spans"]
                and valid_time(s["mb_per_s"]) and r["stop"]["code"] == 0 and r["disk"]["live_bytes"] > 0,
                "load count, stop or disk failed")
        if not dry:
            require(dict(zip(r["oom_kills"][::2], r["oom_kills"][1::2]))["oom_kill"] == "0", "OOM")
            if engine == "magpie+pieces@s3":
                require(r["all_in_the_bucket_seconds_after_the_last_200"] < 900, "S3 upload timed out")
        if step == "steady":
            require(s["steady"]["seconds"] == 300 and valid_time(s["steady"]["mb_per_s"]), "short steady load")
        elif not dry:
            require((s["spans"], s["bytes"]) == TOTALS[data], "incomplete OTLP input")
        else:
            require(s["spans"] == 1331, "short dev load")
        return
    latest = step == "queries-latest"
    require(r["read_only_from_the_bucket"] is (engine == "magpie+pieces@s3"), "wrong S3 reader")
    require(r["store_of"] == engine and set(r["queries"]) == set(QUESTIONS[:1] if latest else QUESTIONS)
            and r["table"] == (None if v == "magpie" else "traces_latest" if latest else "traces"), "wrong query set")
    runs = 1 if dry else 20
    for name, attempts in r["queries"].items():
        expect = 2 if v != "magpie" and name in (QUESTIONS[0], QUESTIONS[1], QUESTIONS[2], QUESTIONS[6]) else 1
        require(len(attempts) == expect, "missing query variant")
        for a in attempts:
            require(a["ok"] is True and "why" not in a and "sql" not in a and "request" not in a,
                    "wrong or unredacted answer " + name)
            for key in ("warm", "cold"):
                if key == "cold" and key not in a:
                    continue
                t = a[key]
                n = 5 if key == "warm" and "regular" in a["how"] else runs
                require(t["runs"] == n and valid_time(t["median_ms"]) and valid_time(t["p95_ms"]), "bad " + key)
        best = min(attempts, key=lambda x: x["warm"]["median_ms"])
        require([a for a in attempts if "cold" in a] == ([] if latest or "+c8" in engine else [best]),
                "missing or unexpected cold run")


def verify(out, plan):
    receipt = read(out / "session.json")
    require(receipt["plan"] == plan and BASE in plan["versions"], "wrong session")
    require(all(re.fullmatch("[0-9a-f]{64}", x) for values in (receipt["binaries"], receipt["pools"])
                for x in values.values()), "invalid binary or pool digest")
    require(set(receipt["binaries"]) == {"magpie-bench", "magpie-server", "spurload"} |
            {"spurdb-" + v for v in plan["versions"]}, "binary manifest")
    require(set(receipt["pools"]) == {d + end for d in (["dev"] if plan["dry"] else TOTALS)
            for end in (".bin", ".idx", ".json", ".truth.json")}, "pool manifest")
    expected = set()
    for p in PROFILES[:1] if plan["dry"] else PROFILES:
        for on in (False, True):
            expected.update(fair_files(p, on))
            check_fair(out, plan, p, on)
    for job in jobs(plan, out):
        name = filename(job)
        expected.add(name)
        r = read(out / name)
        check_spur(r, plan, job)
        if not plan["dry"]:
            gate(r["gate"])
    require(set(receipt["files"]) == expected == {str(p.relative_to(out)) for p in out.rglob("*")
            if p.is_file() and p != out / "session.json"}, "incomplete or unexpected file set")
    for name in expected:
        require(sha(out / name) == receipt["files"][name], "result digest mismatch")
