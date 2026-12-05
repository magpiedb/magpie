#!/usr/bin/env python3
# Tests of bench/launch-proof/cost.py (the cost table) and prices/fetch-aws.sh (against a stub `aws`; no AWS call).
#   python3 -I bench/launch-proof/test_cost.py
# Python 3 standard library only. Every test works in its own tempfile folder and deletes it; nothing is written
# into the repo. The fixtures (testdata/cost/) are made-up round numbers with "fixture": true, not measurements;
# the vendor prices are the real prices/vendors.json (copied from the tier research of 2026-12-05).

import copy
import importlib.util
import json
import os
import re
import shlex
import subprocess
import sys
import tempfile
import unittest

sys.dont_write_bytecode = True   # loading cost.py must not leave a __pycache__ folder in the repo
HERE = os.path.dirname(os.path.abspath(__file__))
COST = os.path.join(HERE, "cost.py")
FETCH = os.path.join(HERE, "prices", "fetch-aws.sh")
VENDORS = os.path.join(HERE, "prices", "vendors.json")
FIX_INPUTS = os.path.join(HERE, "testdata", "cost", "inputs.json")
FIX_AWS = os.path.join(HERE, "testdata", "cost", "aws-prices.json")


def load_module(path):
    spec = importlib.util.spec_from_file_location("cost_under_test", path)
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


cost = load_module(COST)


def read(path):
    with open(path) as f:
        return json.load(f)


def fixtures():
    return read(FIX_INPUTS), read(FIX_AWS), read(VENDORS)


def run_cost(tmp, inputs, aws, vendors, fixture_ok=True, script=COST, extra=()):
    """Writes each dict into tmp (a str is used as a path) and runs cost.py. (rc, stdout, stderr, md, doc)."""
    paths = []
    for name, obj in (("inputs.json", inputs), ("aws-prices.json", aws), ("vendors.json", vendors)):
        if isinstance(obj, str):
            paths.append(obj)
        else:
            p = os.path.join(tmp, name)
            with open(p, "w") as f:
                json.dump(obj, f)
            paths.append(p)
    md, js = os.path.join(tmp, "cost.md"), os.path.join(tmp, "cost.json")
    cmd = [sys.executable, "-I", script, "--inputs", paths[0], "--aws", paths[1], "--vendors", paths[2],
           "--out-md", md, "--out-json", js] + (["--fixture-ok"] if fixture_ok else []) + list(extra)
    p = subprocess.run(cmd, capture_output=True, text=True, timeout=120)
    with open(md) as f:
        md_text = f.read()
    return p.returncode, p.stdout, p.stderr, md_text, read(js)


def row(doc, tier, rid):
    t = next(t for t in doc["tiers"] if t["id"] == tier)
    return next(r for r in t["rows"] if r["id"] == rid)["cells"]


def table_cells(md):
    """Every data cell of every tier table of cost.md (the first column, the item name, left out)."""
    out = []
    for line in md.splitlines():
        if not line.startswith("| ") or line.startswith("| Item |"):
            continue
        parts = [p.strip() for p in re.split(r"(?<!\\)\|", line)[1:-1]]
        out.extend(parts[1:])
    return out


# The hand check: startup tier (100,000 spans/day x 30 days, peak 12 spans/s), 50 KB spans. Each number is worked
# out by hand from testdata/cost/*.json and the research's prices (section 4), not by calling cost.py's code.
HAND_STARTUP_50KB = {
    "held_spans": 3_000_000,              # 100,000 x 30
    "raw_gb": 150.0,                      # 3,000,000 x 50,000 B / 1e9
    "store_gb_a": 15.0,                   # worst 50 KB store: 15,000,000,000 B / 3,000,000 = 5,000 B/span; x 3e6 / 1e9
    "store_gb_l": 14.1,                   # 14,100,000,000 / 3,000,000 = 4,700 B/span; x 3e6 / 1e9
    "disk_gb": 30.0,                      # no measured peak disk: 15 GB x 2
    "ram_mb": 900,                        # max(900 load peak, 800 query peak at 3e6 spans, 600 ingest peak)
    "instance_memory_gib": 1.257285476,   # 900e6 x 1.5 / 1,073,741,824 = 1.2572854757...
    "cpu_cores": 0.0096,                  # 12 spans/s x 400 us / 1e6 x 2
    "instance": "m7g.medium",             # cheapest not burstable with >= 1 vCPU and >= 1.2573 GiB ($0.05; t4g is burstable)
    "instance_usd_month": 36.5,           # 0.05 x 730
    "ebs_usd_month": 3.0,                 # 30 GB x 0.10
    "total_local_usd_month": 39.5,        # 36.5 + 3
    "s3_storage_usd_month": 0.282,        # 14.1 GB x 0.02
    "s3_writer_usd_month": 14.016,        # (1,200 put + 720 list)/h x 730 x 0.01 / 1000 (by volume: 0.13536, smaller)
    "total_s3_usd_month": 50.798,         # 36.5 + 0.282 + 14.016
    "s3_reader_usd_per_1000_queries": 0.035,  # 15 get x 0.001 + 2 list x 0.01
    "vendor:datadog": 1175.0,             # 160 + (3,000,000 - 100,000) / 10,000 x 3.50
    "vendor:opik": 145.0,                 # (3,000,000 - 100,000) / 100,000 x 5
    "vendor:braintrust": 435.0,           # (3,000,000 x 50,000 / 1e9 = 150 GB - 5) x 3
    "vendor:arize": 2780.0,               # (3,000,000 - 50,000) x 0.0008 + (150 - 10) x 3
    "vendor:langsmith": 700.0,            # traces 100,000: (100,000 - 10,000) / 1,000 x 5 + 100,000 / 1,000 x 2.50
    "vendor:langfuse": 219.0,             # units 3,100,000: (1,000,000 - 100,000)/100,000 x 8 + 2,100,000/100,000 x 7
}
# Scale-up tier (1,000,000 spans/day x 90 days), 50 KB: the retention parts.
HAND_SCALEUP_50KB = {
    "held_spans": 90_000_000,
    "store_gb_a": 450.0,                  # 90,000,000 x 5,000 / 1e9 (extrapolated from the 3e6 store)
    "vendor:opik": 10195.0,               # (30,000,000 - 100,000) / 100,000 x 5 + 30,000,000 / 100,000 x 29
    "vendor:braintrust": 5985.0,          # (1,500 GB - 5) x 3 + 1,000,000 x 60 x 50,000 / 1e9 = 3,000 GB x 0.50
    "vendor:langsmith": 7450.0,           # (1,000,000 - 10,000) / 1,000 x 5 + 1,000,000 / 1,000 x 2.50
    "vendor:langfuse": 2067.0,            # 31,000,000 units: 72 + 9,000,000/100,000 x 7 + 21,000,000/100,000 x 6.50
    "vendor:datadog": 10625.0,            # 160 + (30,000,000 - 100,000) / 10,000 x 3.50 (the 15-day price)
}


def hand_check(doc):
    bad = []
    for tier, want in (("startup", HAND_STARTUP_50KB), ("scale-up", HAND_SCALEUP_50KB)):
        for rid, v in want.items():
            got = row(doc, tier, rid)["50000"]["value"]
            if got != v:
                bad.append("%s %s: got %r, by hand %r" % (tier, rid, got, v))
    return bad


class CostTable(unittest.TestCase):
    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory(prefix="cost-test-")
        self.tmp = self._tmp.name

    def tearDown(self):
        self._tmp.cleanup()

    def test_complete_fixture_set_is_a_dry_table(self):
        i, a, v = fixtures()
        rc, out, err, md, doc = run_cost(self.tmp, i, a, v, fixture_ok=True)
        self.assertEqual(rc, 0, err)
        self.assertEqual(err, "")
        self.assertIn("DRY: FIXTURE INPUTS, NOT A RESULT", out)
        self.assertIn("**DRY: FIXTURE INPUTS, NOT A RESULT**", md.split("\n## ")[0])
        self.assertIn("Estimates are marked; no estimate is a measurement.", md)
        self.assertTrue(doc["dry"])
        self.assertEqual(doc["status"], "PASS")
        cells = table_cells(md)
        self.assertGreater(len(cells), 4 * 20 * 3)
        for c in cells:
            self.assertTrue(c.startswith("DRY: "), c[:120])
        n = 0
        for t in doc["tiers"]:
            self.assertEqual([r["id"] for r in t["rows"]][:2], ["held_spans", "raw_gb"])
            for r in t["rows"]:
                for c in r["cells"].values():
                    n += 1
                    self.assertTrue(c["text"].startswith("DRY: ") and c["md"].startswith("DRY: "), c["md"][:120])
        self.assertEqual(n, len(cells))
        # the same fixtures without the flag are refused (exit 1)
        rc2, _, err2, md2, doc2 = run_cost(self.tmp, i, a, v, fixture_ok=False)
        self.assertEqual(rc2, 1)
        self.assertEqual(doc2["status"], "FAIL")

    def test_fixture_without_fixture_ok_is_refused(self):
        i, a, v = fixtures()
        rc, out, err, md, doc = run_cost(self.tmp, i, a, v, fixture_ok=False)
        self.assertEqual(rc, 1)
        self.assertRegex(err, r"(?m)^REFUSED inputs\.json: it is a fixture")
        self.assertRegex(err, r"(?m)^REFUSED aws-prices\.json: it is a fixture")
        self.assertIn("Status: FAIL (exit 1)", md)
        self.assertNotIn("DRY", md)
        self.assertRegex(md, r"MISSING \(needs: [^)]*inputs\.file")
        self.assertRegex(md, r"MISSING \(needs: [^)]*aws\.file")
        self.assertIn("- Campaign run: MISSING (needs: inputs.file).", md)   # the root cause, not a child
        self.assertFalse(doc["dry"])
        # no measured number leaks out of a refused fixture: every store cell is MISSING
        for t in doc["tiers"]:
            for s in ("1000", "25000", "50000"):
                self.assertEqual(row(doc, t["id"], "store_gb_a")[s]["kind"], "missing")

    def test_real_flagged_inputs_need_no_flag_and_are_not_dry(self):
        i, a, v = fixtures()
        i["fixture"] = False
        a["fixture"] = False
        rc, out, err, md, doc = run_cost(self.tmp, i, a, v, fixture_ok=False)
        self.assertEqual(rc, 0, err)
        self.assertNotIn("DRY", md)
        self.assertFalse(doc["dry"])
        self.assertIn("Status: PASS", md)

    def test_each_required_input_removed_in_turn(self):
        def inp(f):
            def g(i, a, v):
                f(i)
                return i, a, v
            return g

        def aw(f):
            def g(i, a, v):
                f(a)
                return i, a, v
            return g

        def ven(f):
            def g(i, a, v):
                f(v)
                return i, a, v
            return g

        absent = os.path.join(self.tmp, "absent.json")
        m = {
            "inputs.file": lambda i, a, v: (absent, a, v),
            "inputs.campaign_run": inp(lambda i: i.pop("campaign_run")),
            "inputs.measured_on": inp(lambda i: i.pop("measured_on")),
            "ingest.otlp-http": inp(lambda i: i.__setitem__(
                "ingest", [r for r in i["ingest"] if r["door"] != "otlp-http"])),
            "memory": inp(lambda i: i.__setitem__("memory", [])),
            "queries": inp(lambda i: i.pop("queries")),
            "s3.writer": inp(lambda i: i["s3"].pop("writer")),
            "s3.reader": inp(lambda i: i["s3"].pop("reader")),
            "aws.file": lambda i, a, v: (i, absent, v),
            "aws.ec2": aw(lambda a: a.__setitem__("ec2", [e for e in a["ec2"] if e["burstable"]])),
            "aws.ebs_gp3": aw(lambda a: a.pop("ebs_gp3")),
            "aws.s3_storage": aw(lambda a: a.pop("s3_standard")),
            "aws.s3_requests": aw(lambda a: a.pop("s3_requests")),
            "vendors.file": lambda i, a, v: (i, a, absent),
        }
        for s in cost.TABLE_SPAN_BYTES:
            m["disk.%d" % s] = inp(lambda i, s=s: i.__setitem__(
                "disk", [r for r in i["disk"] if r["span_bytes"] != s]))
        for pid in cost.VENDOR_PRICES:
            m["vendors." + pid] = ven(lambda v, pid=pid: v.__setitem__(
                "prices", [e for e in v["prices"] if e["id"] != pid]))
        self.assertEqual(set(m), set(cost.REQUIRED_IDS), "every required input needs its removal case here")
        for rid in cost.REQUIRED_IDS:
            with self.subTest(rid):
                i, a, v = m[rid](*fixtures())
                rc, out, err, md, doc = run_cost(self.tmp, i, a, v)
                self.assertEqual(rc, 1, rid)
                self.assertRegex(err, r"(?m)^MISSING %s: " % re.escape(rid))
                self.assertIn("Status: FAIL (exit 1)", md)
                self.assertIn("MISSING (needs: ", md)
                self.assertEqual(doc["status"], "FAIL")
                req = {r["id"]: r for r in doc["required"]}
                self.assertIsNotNone(req[rid]["missing"])
                # which tier and size needs it: the MISSING line says it
                self.assertIn("needed by:", [ln for ln in err.splitlines() if ln.startswith("MISSING %s:" % rid)][0])

    def test_hand_checked_numbers(self):
        rc, out, err, md, doc = run_cost(self.tmp, *fixtures())
        self.assertEqual(rc, 0, err)
        self.assertEqual(hand_check(doc), [])
        # the worst 50 KB store (fixture-synthetic, not fixture-real) is the one used
        self.assertIn("'fixture-synthetic'", row(doc, "startup", "store_gb_a")["50000"]["formula"])
        # every hand-checked cell is derived and says its formula with the numbers
        self.assertIn("$0.05/hour x 730 hours", row(doc, "startup", "instance_usd_month")["50000"]["formula"])
        self.assertIn("max(0, 3,000,000 - 100,000) / 10,000 x $3.50",
                      row(doc, "startup", "vendor:datadog")["50000"]["formula"])

    def test_planted_bugs_fail_the_hand_check(self):
        i, a, v = fixtures()
        with open(COST) as f:
            src = f.read()
        plants = (
            ("HOURS_PER_MONTH = 730\n", "HOURS_PER_MONTH = 720\n", "instance_usd_month"),
            ("GB = 1_000_000_000\n", "GB = 1024 ** 3\n", "store_gb_a"),
            ("t[\"peak\"] * ing[\"cpu_us\"] / 1e6 * CPU_HEADROOM", "t[\"peak\"] * ing[\"cpu_us\"] / 1e6", "cpu_cores"),
        )
        for old, new, must in plants:
            with self.subTest(new.strip()):
                self.assertEqual(src.count(old), 1, old)
                with tempfile.TemporaryDirectory(prefix="cost-plant-") as tmp:
                    planted = os.path.join(tmp, "cost.py")
                    with open(planted, "w") as f:
                        f.write(src.replace(old, new))
                    rc, out, err, md, doc = run_cost(tmp, i, a, v, script=planted)
                    self.assertEqual(rc, 0, err)
                    bad = hand_check(doc)
                    self.assertTrue(any((" %s:" % must) in b for b in bad), bad)

    def test_extrapolation_is_flagged(self):
        rc, out, err, md, doc = run_cost(self.tmp, *fixtures())
        self.assertEqual(rc, 0, err)

        def extrap(c):
            return any(f.startswith("extrapolated: the tier holds") or "extrapolated: the tier holds" in f
                       for f in c["flags"])
        for tier in ("scale-up", "large"):
            for rid in ("store_gb_a", "store_gb_l", "disk_gb", "ram_mb", "instance", "ebs_usd_month",
                        "query:Q2:idle"):
                for s, c in row(doc, tier, rid).items():
                    self.assertTrue(extrap(c), (tier, rid, s, c["flags"]))
        for rid in ("store_gb_a", "store_gb_l", "disk_gb", "ram_mb"):
            for s, c in row(doc, "small-team", rid).items():
                self.assertFalse(extrap(c), (rid, s, c["flags"]))
        # startup holds 3,000,000: 1 KB and 50 KB have a 3,000,000 store, 25 KB only 1,000,000
        self.assertFalse(extrap(row(doc, "startup", "store_gb_a")["1000"]))
        self.assertFalse(extrap(row(doc, "startup", "store_gb_a")["50000"]))
        self.assertTrue(extrap(row(doc, "startup", "store_gb_a")["25000"]))
        self.assertIn("extrapolated: the tier holds 90,000,000 spans", md)

    def test_every_cell_has_its_source(self):
        rc, out, err, md, doc = run_cost(self.tmp, *fixtures())
        self.assertEqual(rc, 0, err)
        mark = re.compile(r"^(DRY: )?(MISSING \(needs: |not in the source: |not measured: |.*\((source|derived|"
                          r"estimate): )")
        for c in table_cells(md):
            self.assertRegex(c, mark)
        # and with inputs missing, a cell is a value with its source or MISSING, never an empty or bare number
        i, a, v = fixtures()
        i.pop("memory")
        rc, out, err, md, doc = run_cost(self.tmp, i, a, v)
        self.assertEqual(rc, 1)
        for c in table_cells(md):
            self.assertRegex(c, mark)
        self.assertEqual(row(doc, "startup", "instance")["50000"]["kind"], "missing")
        self.assertEqual(row(doc, "startup", "store_gb_a")["50000"]["value"], 15.0)
        # without AWS prices the needs (RAM, CPU) are still shown; the instance and its cost are MISSING
        i, a, v = fixtures()
        rc, out, err, md, doc = run_cost(self.tmp, i, os.path.join(self.tmp, "absent.json"), v)
        self.assertEqual(rc, 1)
        self.assertEqual(row(doc, "startup", "ram_mb")["50000"]["value"], 900)
        self.assertEqual(row(doc, "startup", "cpu_cores")["50000"]["value"], 0.0096)
        for rid in ("instance", "instance_usd_month", "total_local_usd_month", "total_s3_usd_month"):
            self.assertEqual(row(doc, "startup", rid)["50000"]["needs"], ["aws.file"], rid)

    def test_nearest_ingest_size_is_derived(self):
        rc, out, err, md, doc = run_cost(self.tmp, *fixtures())
        self.assertEqual(rc, 0, err)
        c = row(doc, "startup", "cpu_cores")["25000"]
        self.assertEqual(c["value"], 0.0096)   # the 50 KB record, unchanged: an upper bound
        self.assertEqual(c["kind"], "derived")
        self.assertIn("measured at 50,000 B spans, used for 25,000 B (larger spans: an upper bound)", c["flags"])
        # without the 50 KB record, the larger sizes take the 1 KB record scaled by bytes
        i, a, v = fixtures()
        i["ingest"] = [r for r in i["ingest"] if r["span_bytes"] != 50000]
        rc, out, err, md, doc = run_cost(self.tmp, i, a, v)
        self.assertEqual(rc, 0, err)
        c = row(doc, "startup", "cpu_cores")["50000"]
        self.assertEqual(c["value"], 0.048)    # 12 x (40 x 50,000 / 1,000) / 1e6 x 2
        self.assertIn("40 x 50,000 / 1,000", c["formula"])
        self.assertTrue(any("scaled to 50,000 B by bytes" in f for f in c["flags"]))

    def test_ec2_measurement_replaces_the_laptop_for_its_family(self):
        i, a, v = fixtures()
        i["ec2"] = {"instance_type": "m7g.large", "vcpu": 2, "memory_gib": 8, "source": "fixture#/ec2",
                    "ingest": [{"door": "otlp-http", "span_bytes": 50000, "durability": "disk",
                                "best_spans_per_s": 1200, "server_cpu_us_per_span": 300, "server_peak_mb": 500,
                                "source": "fixture#/ec2/ingest/0"}]}
        rc, out, err, md, doc = run_cost(self.tmp, i, a, v)
        self.assertEqual(rc, 0, err)
        c = row(doc, "startup", "instance")["50000"]
        self.assertEqual(c["value"], "m7g.medium")
        self.assertTrue(any(f.startswith("measured on m7g.large") for f in c["flags"]), c["flags"])
        self.assertEqual(row(doc, "startup", "cpu_cores")["50000"]["value"], 0.0072)   # 12 x 300 / 1e6 x 2
        self.assertIn("ec2_ingest", [r["id"] for r in doc["tiers"][0]["rows"]])
        # without ec2, the same cell says extrapolated from the laptop, and why
        rc, out, err, md, doc = run_cost(self.tmp, *fixtures())
        c = row(doc, "startup", "instance")["50000"]
        self.assertTrue(any(f.startswith("extrapolated from the laptop (fixture machine): no EC2 measurement")
                            for f in c["flags"]), c["flags"])
        # an ec2 instance that aws-prices.json does not list, or lists with other vCPUs, fails the run
        for change in ({"instance_type": "x9z.large"}, {"vcpu": 4}):
            with self.subTest(change):
                i2 = copy.deepcopy(i)
                i2["ec2"].update(change)
                rc, out, err, md, doc = run_cost(self.tmp, i2, a, v)
                self.assertEqual(rc, 1)
                self.assertRegex(err, r"(?m)^INVALID inputs\.ec2")

    def test_placeholder_zero_and_inconsistent_s3_rates_are_refused(self):
        i, a, v = fixtures()
        for r in i["ingest"]:
            r["server_cpu_us_per_span"] = 0
        rc, out, err, md, doc = run_cost(self.tmp, i, a, v)
        self.assertEqual(rc, 1)
        self.assertIn("a 0 is a placeholder", err)
        self.assertRegex(err, r"(?m)^MISSING ingest\.otlp-http: ")
        i, a, v = fixtures()
        i["s3"]["writer"]["requests_per_hour"]["put"] = 1300
        rc, out, err, md, doc = run_cost(self.tmp, i, a, v)
        self.assertEqual(rc, 1)
        self.assertIn("requests_per_hour[put]", err)
        self.assertRegex(err, r"(?m)^MISSING s3\.writer: ")
        i, a, v = fixtures()
        i["s3"]["reader"]["requests"]["select"] = 1
        rc, out, err, md, doc = run_cost(self.tmp, i, a, v)
        self.assertEqual(rc, 1)
        self.assertIn("unknown request kind 'select'", err)

    def test_vendor_gaps_say_not_in_the_source(self):
        rc, out, err, md, doc = run_cost(self.tmp, *fixtures())
        self.assertEqual(rc, 0, err)
        lf = row(doc, "startup", "vendor:langfuse")["50000"]
        self.assertTrue(any("base fee is not in the source" in f for f in lf["flags"]), lf["flags"])
        self.assertTrue(any("A4 = 30 spans per trace" in f for f in lf["flags"]))
        dd = row(doc, "scale-up", "vendor:datadog")["50000"]
        self.assertTrue(any(f.startswith("retention: the plan keeps 15 days, the tier 90; the longer retention "
                                         "price is not in the source") for f in dd["flags"]), dd["flags"])
        self.assertTrue(any("bills LLM (model-call) spans only" in f for f in dd["flags"]))
        ar = row(doc, "scale-up", "vendor:arize")["50000"]
        self.assertTrue(any("enterprise custom" in f and "not in the source" in f for f in ar["flags"]))
        op = row(doc, "scale-up", "vendor:opik")["50000"]
        self.assertIn("retention to 400 days", op["formula"])
        self.assertNotIn("retention to 400 days", row(doc, "startup", "vendor:opik")["50000"]["formula"])
        self.assertIn("## Not in the sources", md)
        for c in (lf, dd, ar, op):
            self.assertIn("read 2026-12-05", c["sources"][0])
            self.assertIn("https://", c["sources"][0])
        # a null price without its reason is refused
        i, a, v = fixtures()
        e = next(e for e in v["prices"] if e["id"] == "opik.pro.overage")
        e["price_usd"] = None
        rc, out, err, md, doc = run_cost(self.tmp, i, a, v)
        self.assertEqual(rc, 1)
        self.assertIn("price_usd is null without a reason", err)
        self.assertRegex(err, r"(?m)^MISSING vendors\.opik\.pro\.overage: ")
        # with its reason it is accepted, and the cell says "not in the source"
        e["why_null"]["price_usd"] = "test reason"
        rc, out, err, md, doc = run_cost(self.tmp, i, a, v)
        self.assertEqual(rc, 0, err)
        c = row(doc, "startup", "vendor:opik")["50000"]
        self.assertEqual(c["kind"], "not_in_source")
        self.assertIn("not in the source: opik.pro.overage (price_usd): test reason", c["md"])

    def test_vendor_prices_are_the_research_numbers(self):
        v = {e["id"]: e for e in read(VENDORS)["prices"]}
        want = {"datadog.llm.pro_annual": (160, 1), "datadog.llm.overage_annual": (3.5, 10000),
                "datadog.llm.overage_monthly": (4.2, 10000), "datadog.llm.overage_on_demand": (5, 10000),
                "langsmith.base_trace": (5, 1000), "langsmith.extended_upgrade": (2.5, 1000),
                "braintrust.pro.processed": (3, 1), "braintrust.starter.processed": (4, 1),
                "braintrust.pro.longer_retention": (0.5, 1), "opik.pro.overage": (5, 100000),
                "opik.retention_400": (29, 100000), "arize.ax.span_overage": (0.0008, 1),
                "arize.ax.gb_overage": (3, 1)}
        for pid, (price, per) in want.items():
            self.assertEqual((v[pid]["price_usd"], v[pid]["per"]), (price, per), pid)
            self.assertEqual(v[pid]["read_date"], "2026-12-05")
        self.assertEqual([(b["up_to"], b["price_usd"]) for b in v["langfuse.overage"]["bands"]],
                         [(1000000, 8), (10000000, 7), (50000000, 6.5), (None, 6)])
        self.assertEqual(v["datadog.llm.pro_annual"]["retention_days"], 15)
        self.assertEqual(v["opik.pro"]["retention_days"], 60)
        self.assertEqual(v["braintrust.pro"]["retention_days"], 30)
        self.assertEqual(v["langsmith.extended_upgrade"]["retention_days"], 180)
        for pid in ("langfuse.core", "langsmith.plus", "braintrust.pro", "opik.pro", "arize.ax_pro"):
            self.assertIsNone(v[pid]["price_usd"], pid)   # the research gives no base fee: never a guess
            self.assertTrue(v[pid]["why_null"]["price_usd"])

    def test_check_aws_mode(self):
        cmd = [sys.executable, "-I", COST, "--check-aws", FIX_AWS]
        self.assertEqual(subprocess.run(cmd, capture_output=True).returncode, 1)
        self.assertEqual(subprocess.run(cmd + ["--fixture-ok"], capture_output=True).returncode, 0)
        a = read(FIX_AWS)
        a.pop("s3_requests")
        p = os.path.join(self.tmp, "a.json")
        with open(p, "w") as f:
            json.dump(a, f)
        r = subprocess.run([sys.executable, "-I", COST, "--check-aws", p, "--fixture-ok"], capture_output=True,
                           text=True)
        self.assertEqual(r.returncode, 1)
        self.assertIn("MISSING aws.s3_requests", r.stderr)


# ---------------------------------------------------------------------------------------------- fetch-aws.sh
# A stub `aws` with made-up prices (NOT AWS prices) in the documented answer format of `aws pricing get-products`
# (a PriceList of JSON strings, terms.OnDemand.*.priceDimensions). It never calls AWS.
STUB = r'''
import json, os, sys
args = sys.argv[1:]
mode = os.environ.get("STUB_MODE", "ok")
with open(os.environ["STUB_LOG"], "a") as f:
    f.write(json.dumps(args) + "\n")
if args[:1] == ["--version"]:
    print("aws-cli/0.0.0 stub")
    sys.exit(0)
if args[:2] == ["configure", "get"]:
    if args[2] == "aws_access_key_id":
        if mode == "keyprofile":
            print("STUBKEYID")
            sys.exit(0)
        sys.exit(1)
    if args[2] == "login_session":
        if mode == "nologin":
            sys.exit(1)
        print("arn:aws:iam::000000000000:user/stub")
        sys.exit(0)
    sys.exit(1)
if args[:2] == ["sts", "get-caller-identity"]:
    if mode == "stsfail":
        print("stub: the session expired", file=sys.stderr)
        sys.exit(255)
    arn = "arn:aws:iam::000000000000:" + ("root" if mode == "root" else "user/stub")
    print(json.dumps({"UserId": "STUB", "Account": "000000000000", "Arn": arn}))
    sys.exit(0)
if args[:2] != ["pricing", "get-products"]:
    print("stub: unknown command %r" % args, file=sys.stderr)
    sys.exit(2)
opts, i = {}, 2
while i < len(args):
    if args[i] == "--no-cli-pager":
        i += 1
        continue
    opts[args[i]] = args[i + 1]
    i += 2
assert opts["--region"] == "us-east-1" and opts["--format-version"] == "aws_v1" and opts["--output"] == "json", opts
flt = json.loads(opts["--filters"])
assert all(x["Type"] == "TERM_MATCH" for x in flt), flt
f = {x["Field"]: x["Value"] for x in flt}
LOC = "US East (N. Virginia)"
assert f["location"] == LOC, f
svc = opts["--service-code"]

def dim(unit, usd, begin="0", end="Inf"):
    return {"unit": unit, "pricePerUnit": {"USD": "%.10f" % usd}, "beginRange": begin, "endRange": end,
            "description": "stub", "appliesTo": []}

def product(sku, attrs, dims):
    a = dict(attrs, location=LOC, regionCode="us-east-1")
    return json.dumps({"product": {"productFamily": "stub", "attributes": a, "sku": sku}, "serviceCode": svc,
                       "terms": {"OnDemand": {sku + ".OD": {"sku": sku, "priceDimensions":
                                 {"%s.OD.%d" % (sku, n): d for n, d in enumerate(dims)}}},
                                 "Reserved": {sku + ".RI": {"sku": sku, "priceDimensions":
                                 {sku + ".RI.0": dim("Hrs", 0.001)}}}},
                       "version": "stub", "publicationDate": "2026-12-01T00:00:00Z"})

pl = []
if svc == "AmazonEC2" and "instanceType" in f:
    it = f["instanceType"]
    assert f == {"instanceType": it, "operatingSystem": "Linux", "tenancy": "Shared", "preInstalledSw": "NA",
                 "capacitystatus": "Used", "location": LOC}, f
    fam, size = it.split(".")
    vcpu = {"small": 2, "medium": 2 if fam.startswith("t") else 1, "large": 2, "xlarge": 4, "2xlarge": 8,
            "4xlarge": 16}[size]
    mem = {"t": 2, "m": 4, "c": 2, "r": 8, "i": 8}[fam[0]] * vcpu
    storage = "1 x 468 NVMe SSD" if fam.startswith("i4") and size == "large" else (
        "1 x 937 NVMe SSD" if fam.startswith("i4") else "EBS only")
    price = 0.0111 * vcpu
    if mode != "missing:" + it:
        pl.append(product("SKU-" + it, {"instanceType": it, "vcpu": str(vcpu), "memory": "%d GiB" % mem,
                                         "storage": storage}, [dim("Hrs", price)]))
    if mode == "dup:" + it:
        pl.append(product("SKU2-" + it, {"instanceType": it, "vcpu": str(vcpu), "memory": "%d GiB" % mem,
                                          "storage": storage}, [dim("Hrs", price * 2)]))
elif svc == "AmazonEC2" and f.get("volumeApiName") == "gp3":
    if f["productFamily"] == "Storage":
        # as AWS answered on 2026-12-05: the normal gp3 volume and the Multi-AZ one (twice the price); only the
        # usagetype filter tells them apart
        for sku, ut, usd in (("EBS", "EBS:VolumeUsage.gp3", 0.0777), ("EBS-MAZ", "EBS:VolumeUsage.MULTI_AZ_1.gp3", 0.1554)):
            if f.get("usagetype", ut) == ut:
                pl.append(product(sku, {"volumeApiName": "gp3", "usagetype": ut}, [dim("GB-Mo", usd)]))
    elif f["productFamily"] == "System Operation":
        pl.append(product("IOPS", {"volumeApiName": "gp3"}, [dim("IOPS-Mo", 0, "0", "3000"),
                                                            dim("IOPS-Mo", 0.00555, "3000", "Inf")]))
    elif f["productFamily"] == "Provisioned Throughput" and mode != "nothroughput":
        pl.append(product("TP", {"volumeApiName": "gp3"}, [dim("MiBps-Mo", 0.0444, "125", "Inf")]))
elif svc == "AmazonS3":
    ut = f["usagetype"]
    if ut == "TimedStorage-ByteHrs":
        pl.append(product("S3", {"usagetype": ut, "volumeType": "Standard"},
                          [dim("GB-Mo", 0.0222, "0", "51200"), dim("GB-Mo", 0.0211, "51200", "512000"),
                           dim("GB-Mo", 0.0200, "512000", "Inf")]))
    elif ut == "Requests-Tier1":
        pl.append(product("T1", {"usagetype": ut}, [dim("Requests", 0.0000055)]))
    elif ut == "Requests-Tier2":
        pl.append(product("T2", {"usagetype": ut}, [dim("Requests", 0.00000044)]))
print(json.dumps({"FormatVersion": "aws_v1", "PriceList": pl}))
'''


class FetchAws(unittest.TestCase):
    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory(prefix="fetch-aws-test-")
        self.tmp = self._tmp.name
        stub_dir = os.path.join(self.tmp, "bin")
        os.mkdir(stub_dir)
        stub_py = os.path.join(self.tmp, "stub.py")
        with open(stub_py, "w") as f:
            f.write(STUB)
        aws = os.path.join(stub_dir, "aws")
        with open(aws, "w") as f:
            f.write("#!/bin/sh\nexec %s -I %s \"$@\"\n" % (shlex.quote(sys.executable), shlex.quote(stub_py)))
        os.chmod(aws, 0o755)
        os.symlink(sys.executable, os.path.join(stub_dir, "python3"))
        self.log = os.path.join(self.tmp, "stub.log")
        self.out = os.path.join(self.tmp, "prices")
        # Only the stub `aws` and the system tools are on PATH: the real AWS CLI cannot be reached.
        self.env = {"PATH": stub_dir + ":/usr/bin:/bin", "HOME": self.tmp, "LANG": "C", "STUB_LOG": self.log,
                    "AWS_CONFIG_FILE": os.path.join(self.tmp, "no-config"),
                    "AWS_SHARED_CREDENTIALS_FILE": os.path.join(self.tmp, "no-credentials")}

    def tearDown(self):
        self._tmp.cleanup()

    def fetch(self, mode="ok", **env):
        e = dict(self.env, STUB_MODE=mode, **env)
        return subprocess.run([FETCH, self.out], env=e, capture_output=True, text=True, timeout=300)

    def calls(self):
        if not os.path.exists(self.log):
            return []
        with open(self.log) as f:
            return [json.loads(line) for line in f]

    def test_complete_answer_gives_prices_that_cost_py_accepts(self):
        p = self.fetch()
        self.assertEqual(p.returncode, 0, p.stderr)
        self.assertIn("fetch-aws.sh: OK", p.stdout)
        self.assertIn("cost.py --check-aws: PASS", p.stdout)
        a = read(os.path.join(self.out, "aws-prices.json"))
        self.assertEqual(a["region"], "us-east-1")
        self.assertEqual(len(a["ec2"]), 37)
        e = {x["instance_type"]: x for x in a["ec2"]}
        self.assertEqual((e["m7g.large"]["vcpu"], e["m7g.large"]["memory_gib"], e["m7g.large"]["usd_per_hour"]),
                         (2, 8, 0.0222))
        self.assertTrue(e["t4g.small"]["burstable"])
        self.assertFalse(e["m7g.medium"]["burstable"])
        self.assertEqual(e["i4g.large"]["nvme_gb"], 468)
        self.assertEqual(a["ebs_gp3"]["usd_per_gb_month"], 0.0777)  # the normal volume, not the Multi-AZ one
        q = {x["name"]: x for x in a["queries"]}["ebs-gp3"]
        self.assertIn({"Type": "TERM_MATCH", "Field": "usagetype", "Value": "EBS:VolumeUsage.gp3"}, q["filters"])
        self.assertEqual((a["ebs_gp3"]["included_iops"], a["ebs_gp3"]["included_mibps"]), (3000, 125))
        self.assertEqual((a["s3_standard"]["usd_per_gb_month"], a["s3_standard"]["first_tier_end_gb"]),
                         (0.0222, 51200))
        self.assertAlmostEqual(a["s3_requests"]["put_copy_post_list_usd_per_1000"], 0.0055, places=12)
        self.assertAlmostEqual(a["s3_requests"]["get_select_usd_per_1000"], 0.00044, places=12)
        self.assertNotIn("000000000000", json.dumps(a))    # the account and the ARN are not written
        # every query: its exact command text and the sha256 of its raw answer
        import hashlib
        self.assertEqual(len(a["queries"]), 43)
        for q in a["queries"]:
            with open(os.path.join(self.out, q["raw_file"]), "rb") as f:
                self.assertEqual(hashlib.sha256(f.read()).hexdigest(), q["raw_sha256"])
            self.assertTrue(q["command"].startswith("aws pricing get-products --region us-east-1 --service-code "))
            self.assertIn(shlex.quote(json.dumps(q["filters"], separators=(",", ":"))), q["command"])
        pricing = [c for c in self.calls() if c[:2] == ["pricing", "get-products"]]
        self.assertEqual(len(pricing), 43)
        # cost.py reads it as a real (not fixture) price file
        i, _, v = fixtures()
        i["fixture"] = False
        with tempfile.TemporaryDirectory(prefix="cost-test-") as tmp:
            rc, out, err, md, doc = run_cost(tmp, i, os.path.join(self.out, "aws-prices.json"), v, fixture_ok=False)
        self.assertEqual(rc, 0, err)
        self.assertEqual(row(doc, "startup", "instance_usd_month")["50000"]["value"], round(0.0111 * 730, 9))

    def test_missing_or_unclear_price_fails(self):
        for mode, words in (("missing:m7g.large", "ec2-m7g.large: no product matches the filters"),
                            ("dup:c7g.large", "ec2-c7g.large: 2 products with different prices")):
            with self.subTest(mode):
                p = self.fetch(mode)
                self.assertEqual(p.returncode, 1)
                self.assertIn(words, p.stderr)
                self.assertFalse(os.path.exists(os.path.join(self.out, "aws-prices.json")))
                import shutil
                shutil.rmtree(self.out)
        # an information value that is not found is null with its reason, not a failure
        p = self.fetch("nothroughput")
        self.assertEqual(p.returncode, 0, p.stderr)
        a = read(os.path.join(self.out, "aws-prices.json"))
        self.assertIsNone(a["ebs_gp3"]["included_mibps"])
        self.assertIn("not in the source", a["ebs_gp3"]["why_null"]["included_mibps"])

    def test_refuses_keys_root_and_other_sessions_before_any_price_query(self):
        cases = (
            ("ok", {"AWS_ACCESS_KEY_ID": "STUBKEYID"}, "AWS_ACCESS_KEY_ID is set"),
            ("ok", {"AWS_SESSION_TOKEN": "x"}, "AWS_SESSION_TOKEN is set"),
            ("keyprofile", {}, "holds an access key"),
            ("nologin", {}, "is not an 'aws login' session"),
            ("stsfail", {}, "'aws sts get-caller-identity' failed"),
            ("root", {}, "the caller is the root user"),
        )
        for mode, env, words in cases:
            with self.subTest(mode=mode, env=sorted(env)):
                if os.path.exists(self.log):
                    os.remove(self.log)
                p = self.fetch(mode, **env)
                self.assertEqual(p.returncode, 1)
                self.assertIn(words, p.stderr)
                self.assertFalse([c for c in self.calls() if c[:1] == ["pricing"]])
                self.assertFalse(os.path.exists(self.out))
        os.mkdir(self.out)
        p = self.fetch()
        self.assertEqual(p.returncode, 1)
        self.assertIn("exists: give a new folder", p.stderr)


if __name__ == "__main__":
    unittest.main(verbosity=2)
