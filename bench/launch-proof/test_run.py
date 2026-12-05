#!/usr/bin/env python3
"""Tests of the campaign's orchestrator (run.py). Standard library only: `python3 -I bench/launch-proof/test_run.py`.

Each test works in its own temporary folder (never a fixed path, never results/). The machine readings are faked,
so the preflight rules are tested without a quiet machine."""

import hashlib
import importlib.util
import json
import os
import stat
import sys
import tempfile
import time
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("lp_run", HERE / "run.py")
run = importlib.util.module_from_spec(spec)
spec.loader.exec_module(run)

SECRET_NUMBER = 987654.321  # a time that must never reach a report when its answers failed


def sizes(**over):
    s = run.load_sizes(HERE / "sizes-dry.json", [])
    for k, v in over.items():
        s[k] = v
    return s


QUIET = {"at": "t", "os": "Darwin", "load1": 0.5, "free_gb_run": 500.0, "free_gb_repo": 500.0, "power": "AC",
         "slots_held": [], "docker": False, "busy": []}


def ctx_in(tmp, dry=True, readings=None, **kw):
    c = run.Ctx(Path(tmp) / "run", dry, sizes(), HERE / "sizes-dry.json", readings=readings or (lambda: dict(QUIET)), **kw)
    c.run.mkdir(parents=True, exist_ok=True)
    c._selected = []
    return c


def proof_result(pass_=True, answers=True, target=None, measured=None):
    checks = [{"name": "every accepted span read back", "ok": answers, "detail": None}]
    if target is not None:
        checks.append({"name": "rate held", "ok": target, "kind": "target", "detail": None})
    r = {"tool": "magpie-proof", "format": 1, "checks": checks, "pass": pass_,
         "answers_checked": answers}
    m = measured or {"best_step": {"accepted_spans_per_s": SECRET_NUMBER, "clients": 4}, "steps": [{"server_peak_footprint_mb": 50.0}]}
    if pass_:
        r["measured"] = m
    elif answers and target is False:
        r["measured"] = m
        r["missed_targets"] = ["rate held"]
    else:
        r["withheld_unchecked"] = m
        r["withheld_because"] = "checks failed"
    return r


def fake_row(id="T1", steps=None, verify=None, window="any", **kw):
    return run.Row(id, window, "a test row", "nothing", steps or (lambda c, d: []), verify or (lambda c, d, e: run.outcome("PASS", "", {"n": 1}, [])), **kw)


class ProofRule(unittest.TestCase):
    def test_pass(self):
        self.assertEqual(run.proof_status(proof_result(), 0)[0], "PASS")

    def test_wrong_answer_is_fail(self):
        st, why = run.proof_status(proof_result(pass_=False, answers=False), 1)
        self.assertEqual(st, "FAIL")
        self.assertIn("every accepted span read back", why)

    def test_missed_target_with_right_answers_is_loss(self):
        self.assertEqual(run.proof_status(proof_result(pass_=False, answers=True, target=False), 1)[0], "LOSS")

    def test_loss_claim_with_a_failed_answer_is_fail(self):
        r = proof_result(pass_=False, answers=True, target=False)
        r["checks"][0]["ok"] = False  # a result that says answers_checked but has a failed answer check
        self.assertEqual(run.proof_status(r, 1)[0], "FAIL")

    def test_pass_with_a_bad_exit_is_fail(self):
        self.assertEqual(run.proof_status(proof_result(), 1)[0], "FAIL")
        self.assertEqual(run.proof_status(proof_result(), 3)[0], "FAIL")

    def test_no_file_or_no_checks_is_fail(self):
        self.assertEqual(run.proof_status(None, 0)[0], "FAIL")
        r = proof_result()
        r["checks"] = []
        self.assertEqual(run.proof_status(r, 0)[0], "FAIL")


class NeverATimeOfAFail(unittest.TestCase):
    """A row with a wrong or unchecked answer can never print a time."""

    def test_fail_row_shows_no_number_in_the_report(self):
        with tempfile.TemporaryDirectory() as t:
            c = ctx_in(t)
            r = proof_result(pass_=False, answers=False)
            r["measured"] = {"best_step": {"accepted_spans_per_s": SECRET_NUMBER}}  # even a tool that wrongly keeps it
            d = c.rowdir("T1")

            def steps(cc, dd):
                run.write_json(dd / "result.json", r)
                return [run.Step("noop", ["true"], cwd=dd, slot=False, nice=False, result="result.json")]
            row = fake_row(steps=steps, verify=run.v_proof(headline=run.h_ingest))
            st, _ = run.run_row(c, row)
            self.assertEqual(st["status"], "FAIL")
            self.assertIsNone(st["headline"])
            rep = run.report(c, [row])
            text = (c.run / "report.md").read_text()
            self.assertNotIn("987", text)
            self.assertNotIn("987654", json.dumps(rep))
            self.assertTrue(d.exists())

    def test_outcome_drops_numbers_of_fail_and_not_run(self):
        self.assertIsNone(run.outcome("FAIL", "x", {"t": 1.0})["headline"])
        self.assertIsNone(run.outcome("NOT RUN", "x", {"t": 1.0})["headline"])
        self.assertEqual(run.outcome("LOSS", "x", {"t": 1.0})["headline"], {"t": 1.0})

    def test_a_report_drops_numbers_of_a_status_file_that_says_fail(self):
        with tempfile.TemporaryDirectory() as t:
            c = ctx_in(t)
            row = fake_row()
            run.write_json(c.rowdir("T1") / "status.json", {"status": "FAIL", "why": "x", "headline": {"t": SECRET_NUMBER}, "sources": []})
            run.report(c, [row])
            self.assertNotIn("987", (c.run / "report.md").read_text())

    def test_a_verifier_that_breaks_is_a_fail(self):
        with tempfile.TemporaryDirectory() as t:
            c = ctx_in(t)

            def boom(cc, dd, ee):
                raise KeyError("measured")
            st, _ = run.run_row(c, fake_row(verify=boom))
            self.assertEqual(st["status"], "FAIL")
            self.assertIn("verifier failed", st["why"])


class Resume(unittest.TestCase):
    def test_a_final_row_is_skipped_and_again_runs_it(self):
        with tempfile.TemporaryDirectory() as t:
            c = ctx_in(t)
            calls = []

            def steps(cc, dd):
                calls.append(1)
                return []
            row = fake_row(steps=steps)
            st, skipped = run.run_row(c, row)
            self.assertEqual((st["status"], skipped, len(calls)), ("PASS", False, 1))
            st, skipped = run.run_row(c, row)
            self.assertEqual((skipped, len(calls)), (True, 1))
            st, skipped = run.run_row(c, row, again=True)
            self.assertEqual((skipped, len(calls)), (False, 2))
            self.assertTrue(any(p.name.startswith("T1.before-") for p in (c.run / "rows").iterdir()))

    def test_a_row_of_window_any_is_labelled_answers_only_in_a_timed_run(self):
        # a non-dry run once labelled every row "timed, quiet machine", also the rows that run on a busy machine
        with tempfile.TemporaryDirectory() as t:
            c = ctx_in(t, dry=False)
            seen = []

            def steps(cc, dd):
                seen.append(cc.label)
                return []
            st, _ = run.run_row(c, fake_row(steps=steps, window="any"))
            self.assertEqual((seen, st["label"], st["mode"]), ([run.ANSWERS_LABEL], run.ANSWERS_LABEL, "answers"))
            st, _ = run.run_row(c, fake_row(id="T2", steps=steps, window="1"))
            self.assertEqual((seen[-1], st["label"], st["mode"]), (run.TIMED_LABEL, run.TIMED_LABEL, "timed"))

    def test_a_not_run_row_is_tried_again(self):
        with tempfile.TemporaryDirectory() as t:
            c = ctx_in(t)
            run.write_json(c.rowdir("T1") / "status.json", {"status": "NOT RUN", "why": "Docker is not running"})
            st, skipped = run.run_row(c, fake_row())
            self.assertEqual((st["status"], skipped), ("PASS", False))

    def test_an_interrupted_row_runs_again_in_a_fresh_folder(self):
        with tempfile.TemporaryDirectory() as t:
            c = ctx_in(t)
            d = c.rowdir("T1")
            run.write_json(d / "status.json", {"status": "INTERRUPTED"})
            (d / "work").mkdir()
            (d / "work" / "half-store").write_text("x")
            st, skipped = run.run_row(c, fake_row())
            self.assertEqual((st["status"], skipped), ("PASS", False))
            self.assertFalse((d / "work").exists())
            kept = [p for p in (c.run / "rows").iterdir() if p.name.startswith("T1.before-")]
            self.assertEqual(len(kept), 1)

    def test_clean_work_keeps_only_top_logs(self):
        with tempfile.TemporaryDirectory() as t:
            c = ctx_in(t)
            d = c.rowdir("T1")
            (d / "work" / "store" / "wal").mkdir(parents=True)
            (d / "work" / "server.log").write_text("x")
            (d / "work" / "store" / "wal" / "0001.log").write_text("x" * 100)
            (d / "work" / "store" / "meta.json").write_text("{}")
            (d / "result.json").write_text("{}")
            run.clean_work(c, d)
            self.assertTrue((d / "work" / "server.log").exists())
            self.assertFalse((d / "work" / "store").exists())
            self.assertTrue((d / "result.json").exists())

    def test_every_exit_code_is_written_at_once(self):
        with tempfile.TemporaryDirectory() as t:
            c = ctx_in(t)

            def steps(cc, dd):
                return [run.Step("a", ["true"], slot=False, nice=False), run.Step("b", ["false"], slot=False, nice=False),
                        run.Step("c", ["true"], slot=False, nice=False)]
            st, _ = run.run_row(c, fake_row(steps=steps, verify=run.v_exits()))
            ex = json.loads((c.rowdir("T1") / "exits.json").read_text())
            self.assertEqual([e["exit"] for e in ex], [0, 1])  # stops at the first failed step
            self.assertEqual(st["status"], "FAIL")


class Preflight(unittest.TestCase):
    def probs(self, row, **reading):
        with tempfile.TemporaryDirectory() as t:
            c = ctx_in(t, dry=False)
            r = dict(QUIET, **reading)
            return run.preflight_problems(c, row, r)

    def test_quiet_machine_passes(self):
        self.assertEqual(self.probs(fake_row(window="1")), [])

    def test_each_noise_is_named(self):
        row = fake_row(window="1")
        self.assertTrue(self.probs(row, power="battery"))
        self.assertTrue(self.probs(row, load1=2.0))
        self.assertTrue(self.probs(row, load1=None))
        self.assertTrue(self.probs(row, slots_held=[{"slot": "1", "pid": 1}]))
        self.assertTrue(self.probs(row, busy=[{"pid": 5, "cpu": 99.0, "comm": "cargo"}]))

    def test_docker_rules(self):
        self.assertTrue(self.probs(fake_row(window="1", docker="off"), docker=True))
        self.assertTrue(self.probs(fake_row(window="1", docker="on"), docker=False))
        self.assertEqual(self.probs(fake_row(window="1", docker="on"), docker=True), [])

    def test_a_quiet_row_needs_docker_off(self):
        self.assertTrue(self.probs(fake_row(window="1"), docker=True))  # its VM takes RAM and CPU during a timed row
        self.assertEqual(self.probs(fake_row(window="any"), docker=True), [])  # a busy-ok row does not care

    def test_busy_ok_rows_only_check_docker(self):
        self.assertEqual(self.probs(fake_row(window="any"), load1=9.0, power="battery"), [])

    def test_linux_has_no_power_rule(self):
        with tempfile.TemporaryDirectory() as t:
            c = ctx_in(t, dry=False)
            c.os = "Linux"
            self.assertEqual(run.preflight_problems(c, fake_row(window="aws"), dict(QUIET, power="n/a (Linux)")), [])

    def test_a_timed_row_on_a_busy_machine_is_not_run(self):
        with tempfile.TemporaryDirectory() as t:
            c = ctx_in(t, dry=False, readings=lambda: dict(QUIET, load1=7.0), quiet_wait_min=0)
            ran = []
            st, _ = run.run_row(c, fake_row(window="1", steps=lambda cc, dd: ran.append(1) or []))
            self.assertEqual(st["status"], "NOT RUN")
            self.assertIn("load", st["why"])
            self.assertEqual(ran, [])

    def test_a_dry_row_on_a_busy_machine_runs_and_records(self):
        with tempfile.TemporaryDirectory() as t:
            c = ctx_in(t, dry=True, readings=lambda: dict(QUIET, load1=7.0))
            st, _ = run.run_row(c, fake_row(window="1"))
            self.assertEqual(st["status"], "PASS")
            self.assertTrue(st["preflight"]["problems"])
            self.assertFalse(st["preflight"]["enforced"])

    def test_start_and_quit_starts_docker_also_in_a_dry_run(self):
        state = {"docker": False}
        started = []
        real = run.start_docker
        run.start_docker = lambda ctx: started.append(1) or state.update(docker=True)
        try:
            with tempfile.TemporaryDirectory() as t:
                c = ctx_in(t, dry=True, readings=lambda: dict(QUIET, docker=state["docker"]), docker_mode="start-and-quit")
                st, _ = run.run_row(c, fake_row(window="2", docker="on"))
                self.assertEqual(started, [1])
                self.assertEqual(st["status"], "PASS")
                self.assertEqual(st["preflight"]["problems"], [])
        finally:
            run.start_docker = real


class Steps(unittest.TestCase):
    def test_slot_nice_and_path(self):
        with tempfile.TemporaryDirectory() as t:
            c = ctx_in(t, dry=True)
            slot = Path(t) / "slot.sh"
            slot.write_text('#!/bin/sh\necho "SLOT $*" >> "$(dirname "$0")/slot-calls"\nexec "$@"\n')
            slot.chmod(slot.stat().st_mode | stat.S_IXUSR)
            old = run.SLOT
            run.SLOT = slot
            try:
                d = c.rowdir("T1")
                d.mkdir(parents=True)
                with open(d / "log.txt", "a") as log:
                    e = run.run_step(c, d, run.Step("s", ["sh", "-c", "echo $CARGO_TARGET_DIR"], cwd=d), log)
            finally:
                run.SLOT = old
            self.assertEqual((e["exit"], e["ok"], e["slot"], e["nice"]), (0, True, True, True))
            calls = (Path(t) / "slot-calls").read_text()
            self.assertIn("nice -n 15", calls)
            self.assertIn("/usr/bin/env PATH=", calls)
            self.assertIn(str(c.target), (d / "log.txt").read_text())

    def test_timeout_stops_the_group(self):
        with tempfile.TemporaryDirectory() as t:
            c = ctx_in(t, dry=False)
            d = c.rowdir("T1")
            d.mkdir(parents=True)
            pidf = d / "child.pid"
            t0 = time.time()
            with open(d / "log.txt", "a") as log:
                e = run.run_step(c, d, run.Step("s", ["sh", "-c", f"sleep 60 & echo $! > {pidf}; wait"], cwd=d, timeout=1, slot=False), log)
            self.assertEqual(e["exit"], "TIMEOUT")
            self.assertFalse(e["ok"])
            self.assertLess(time.time() - t0, 30)
            child = int(pidf.read_text())
            time.sleep(0.2)
            with self.assertRaises(ProcessLookupError):
                os.kill(child, 0)  # the grandchild of the group is gone too

    def test_env_is_allowlisted(self):
        with tempfile.TemporaryDirectory() as t:
            c = ctx_in(t)
            os.environ["AWS_SECRET_ACCESS_KEY"] = "must-not-pass"
            try:
                env = run.base_env(c)
            finally:
                del os.environ["AWS_SECRET_ACCESS_KEY"]
            self.assertNotIn("AWS_SECRET_ACCESS_KEY", env)
            self.assertEqual(env["CARGO_BUILD_JOBS"], "4")


class Verifiers(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.c = ctx_in(self.tmp.name)
        self.d = self.c.rowdir("X")
        self.d.mkdir(parents=True)

    def tearDown(self):
        self.tmp.cleanup()

    def scale_files(self, ok=True):
        run.write_json(self.d / "scale.json", {"ok": ok, "counts": {"store_spans": 1000}, "raw_bytes": 1_000_000, "peak_rss_mb": 10.0,
                                               "ingest_spans_per_sec": SECRET_NUMBER,
                                               "queries": {"Q1": {"ok": True, "warm_ms": [1.0, 2.0, 3.0], "warm_median_ms": 2.0},
                                                           "Q2": {"ok": True, "warm_ms": [1.0], "warm_median_ms": 1.0}}})
        run.write_json(self.d / "store-bytes.json", proof_result(measured={"published_file_bytes": 400_000, "folder_allocated_bytes": 450_000,
                                                                           "folder_file_bytes": 410_000}))

    def exits(self, *codes):
        names = ["scale.json", "store-bytes.json"]
        return [{"step": f"s{i}", "exit": c, "ok": c == 0, "result": names[i] if i < 2 else None} for i, c in enumerate(codes)]

    def test_scale_pass_and_bytes_per_span(self):
        self.scale_files()
        o = run.v_scale(self.c, self.d, self.exits(0, 0))
        self.assertEqual(o["status"], "PASS")
        self.assertEqual(o["headline"]["L bytes/span"], 400.0)
        self.assertEqual(o["headline"]["A bytes/span"], 450.0)

    def test_scale_planted_wrong_answer(self):
        self.scale_files()
        run.plant_corrupt(self.d)
        o = run.v_scale(self.c, self.d, self.exits(0, 0))
        self.assertEqual(o["status"], "FAIL")
        self.assertIsNone(o["headline"])

    def test_scale_extra_command_that_failed(self):
        self.scale_files()
        run.write_json(self.d / "delete.json", {"pass": False})
        self.assertEqual(run.v_scale(self.c, self.d, self.exits(0, 0))["status"], "FAIL")

    def test_scale_guard_and_watchdog(self):
        self.assertEqual(run.v_scale(self.c, self.d, self.exits(2))["status"], "NOT RUN")
        self.assertEqual(run.v_scale(self.c, self.d, self.exits(3))["status"], "FAIL")

    def test_stress(self):
        run.write_json(self.d / "stress-crash-x.json", {"pass": True, "kills": 5})
        ex = [{"step": "s", "exit": 0, "ok": True}]
        self.assertEqual(run.v_stress(("stress-crash-x.json",))(self.c, self.d, ex)["status"], "PASS")
        run.plant_corrupt(self.d)
        self.assertEqual(run.v_stress(("stress-crash-x.json",))(self.c, self.d, ex)["status"], "FAIL")

    def test_import(self):
        (self.d / "results").mkdir()
        run.write_json(self.d / "results" / "import-dev.json", {"checks": {f"Q{i}": True for i in range(1, 9)}})
        ex = [{"step": "s", "exit": 0, "ok": True}]
        self.assertEqual(run.v_import("dev")(self.c, self.d, ex)["status"], "PASS")
        run.plant_corrupt(self.d)
        self.assertEqual(run.v_import("dev")(self.c, self.d, ex)["status"], "FAIL")

    def test_exits_marker(self):
        (self.d / "log.txt").write_text("e2e: ok\n")
        ex = [{"step": "s", "exit": 0, "ok": True}]
        self.assertEqual(run.v_exits(marker="e2e: ok")(self.c, self.d, ex)["status"], "PASS")
        (self.d / "log.txt").write_text("e2e: FAIL\n")
        self.assertEqual(run.v_exits(marker="e2e: ok")(self.c, self.d, ex)["status"], "FAIL")
        self.assertEqual(run.v_exits()(self.c, self.d, [{"step": "s", "exit": 1, "ok": False}])["status"], "FAIL")

    def test_stress_tool_built_for_another_tree_is_a_fail(self):
        # a copied run folder kept the old binary: its result path was the other folder's tree (dry-plants, 2026-12-05)
        row = next(r for r in run.all_rows(self.c) if r.id == "B0b-stress-tree")
        (self.c.stree / "stress").mkdir(parents=True)
        self.c.sbin.mkdir(parents=True)
        ex = [{"step": "s", "exit": 0, "ok": True}]
        (self.c.sbin / "magpie-stress").write_bytes(b"\0/elsewhere/stress-tree/stress\0")
        self.assertEqual(row.verify(self.c, self.d, ex)["status"], "FAIL")
        (self.c.sbin / "magpie-stress").write_bytes(b"\0" + str((self.c.stree / "stress").resolve()).encode() + b"\0")
        self.assertEqual(row.verify(self.c, self.d, ex)["status"], "PASS")


def manifest(results, codes=(), untimed=True, publishable=False, statuses=None):
    steps = []
    for name, r in results.items():
        steps.append({"step": f"{r['engine']}:{r['variant']}", "result_file": name, "codes": list(codes),
                      "statuses": statuses or {q: "ok" for q in r["queries"]}, "result_sha256": None})
    return {"contract": "fair-manifest-1", "untimed": untimed, "steps": steps,
            "summary": {"codes": {"UNTIMED": 1} if untimed else {}, "publishable": publishable}}


def rival(engine, ms, l_bytes=None, load=1.0):
    r = {"engine": engine, "variant": "v", "profile": "dev", "ingest_seconds": load,
         "queries": {q: {"status": "ok", "ok": True, "warm_ms": [ms] * 7} for q in ("Q1", "Q2", "Q3", "Q4", "Q5", "Q6", "Q7", "Q8")}}
    if l_bytes:
        r["disk_inventory"] = {"snapshots": [{"phase": "at-rest", "complete": True, "published_file_bytes": {"bytes": l_bytes},
                                              "folder_allocated_bytes": {"bytes": l_bytes + 10}}]}
    return r


class Race(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.c = ctx_in(self.tmp.name)
        for rid in ("R1-race-nodocker", "R2-race-docker"):
            run.write_json(self.c.rowdir(rid) / "status.json", {"status": "PASS"})

    def tearDown(self):
        self.tmp.cleanup()

    def put(self, rid, results, **kw):
        d = self.c.rowdir(rid) / "results" / "pinned"
        m = manifest(results, **kw)
        for st, (name, r) in zip(m["steps"], results.items()):
            run.write_json(d / name, r)
            st["result_sha256"] = run.sha256_file(d / name)
        run.write_json(d / "manifest-dev-x.json", m)
        return d

    def test_manifest_rules(self):
        r = {"a.json": rival("magpie", 1.0)}
        self.assertEqual(run.manifest_problems(manifest(r), dry=True), [])
        self.assertTrue(run.manifest_problems(manifest(r), dry=False))  # an untimed manifest never counts as timed
        self.assertEqual(run.manifest_problems(manifest(r, untimed=False, publishable=True), dry=False), [])
        bad = manifest(r, codes=["QUERY_Q1_FAIL"])
        bad["summary"]["codes"]["QUERY_Q1_FAIL"] = 1
        self.assertTrue(run.manifest_problems(bad, dry=True))
        self.assertTrue(run.manifest_problems(manifest(r, statuses={"Q1": "FAIL"}), dry=True))
        self.assertTrue(run.manifest_problems(None, dry=True))

    def test_speed_pass_and_loss(self):
        self.put("R1-race-nodocker", {"m.json": rival("magpie", 1.0), "t.json": rival("tantivy", 0.1)})
        self.put("R2-race-docker", {"q.json": rival("quickwit", 2.0)})
        o = run.v_claim_speed(("Q1",), "x")(self.c, None, [])
        self.assertEqual(o["status"], "PASS")  # raw Tantivy is a reference, not a rival
        self.put("R2-race-docker", {"q.json": rival("quickwit", 0.5)})
        o = run.v_claim_speed(("Q1",), "x")(self.c, None, [])
        self.assertEqual(o["status"], "LOSS")
        self.assertIn("quickwit", o["why"])
        self.assertEqual(o["headline"]["dev Q1 Magpie ms"], 1.0)

    def test_a_result_changed_after_its_manifest_does_not_count(self):
        d = self.put("R1-race-nodocker", {"m.json": rival("magpie", 1.0)})
        r = rival("magpie", 0.001)
        run.write_json(d / "m.json", r)  # a faster time written after the manifest
        o = run.v_claim_speed(("Q1",), "x")(self.c, None, [])
        self.assertEqual(o["status"], "FAIL")

    def test_disk_bar(self):
        self.put("R1-race-nodocker", {"m.json": rival("magpie", 1.0, l_bytes=104)})
        self.put("R2-race-docker", {"q.json": rival("quickwit", 1.0, l_bytes=100)})
        self.assertEqual(run.v_claim_disk(self.c, None, [])["status"], "PASS")
        self.put("R1-race-nodocker", {"m.json": rival("magpie", 1.0, l_bytes=106)})
        o = run.v_claim_disk(self.c, None, [])
        self.assertEqual(o["status"], "LOSS")
        self.assertAlmostEqual(o["headline"]["dev L ratio (derived: Magpie/Quickwit)"], 1.06)

    def race_row(self):
        d = self.c.rowdir("R1-race-nodocker")
        for lane, p, part, only in run.race_plan(self.c, "nodocker"):
            ld = d / "results" / lane
            res = {"a.json": rival("magpie", 1.0)}
            m = manifest(res)
            run.write_json(ld / "a.json", res["a.json"])
            m["steps"][0]["result_sha256"] = run.sha256_file(ld / "a.json")
            run.write_json(ld / f"manifest-{p}-{part}.json", m)
        return d

    def test_v_race_and_planted_manifest(self):
        d = self.race_row()
        ex = [{"step": "s", "exit": 0, "ok": True}]
        self.assertEqual(run.v_race("nodocker")(self.c, d, ex)["status"], "PASS")
        run.plant_corrupt(d)  # a.json sorts before the manifest: the plant must still hit the manifest
        self.assertIn("manifest-", (d / "PLANTED").read_text())
        self.assertEqual(run.v_race("nodocker")(self.c, d, ex)["status"], "FAIL")

    def test_v_race_refuses_a_result_changed_after_its_manifest(self):
        d = self.race_row()
        ex = [{"step": "s", "exit": 0, "ok": True}]
        f = sorted((d / "results").rglob("a.json"))[0]
        r = run.load_json(f)
        r["queries"]["Q1"]["ok"] = False
        run.write_json(f, r)
        o = run.v_race("nodocker")(self.c, d, ex)
        self.assertEqual(o["status"], "FAIL")
        self.assertIn("changed after its manifest", o["why"])


class SizesAndRows(unittest.TestCase):
    def test_set_changes_a_size_and_refuses_a_typo(self):
        s = run.load_sizes(HERE / "sizes.json", ["scale.spans=[3000000]", "ingest.step_secs=5"])
        self.assertEqual(s["scale"]["spans"], [3000000])
        self.assertEqual(s["ingest"]["step_secs"], 5)
        with self.assertRaises(SystemExit):
            run.load_sizes(HERE / "sizes.json", ["scale.spanz=[1]"])
        with self.assertRaises(SystemExit):
            run.load_sizes(HERE / "sizes.json", ["nosuch.x=1"])

    def test_the_real_sizes_are_the_research_defaults(self):
        s = run.load_sizes(HERE / "sizes.json", [])
        self.assertEqual(s["scale"]["spans"][1:], [3_000_000, 10_000_000, 30_000_000, 100_000_000, 1_000_000_000])
        self.assertEqual([t["peak_spans_per_s"] for t in s["tiers"]], [2, 12, 120, 1200])
        self.assertEqual((s["sustained"]["rate"], s["sustained"]["span_bytes"], s["sustained"]["durability"]), (1000, 50000, "disk"))
        self.assertIn("30M", s["bigspan"]["must_accept"])
        self.assertIn("100000", s["bigtrace"]["spans"])

    def test_scale_rows_and_their_needs(self):
        with tempfile.TemporaryDirectory() as t:
            c = ctx_in(t)
            c.sizes = run.load_sizes(HERE / "sizes.json", [])
            rows = {r.id: r for r in run.scale_rows(c)}
            self.assertIn("SC-100M-1K", rows)
            self.assertIn("SC-1G-50K", rows)
            self.assertEqual(rows["SC-1G-1K"].window, "aws")
            c.os = "Darwin"
            self.assertIn("AWS only", rows["SC-1G-1K"].needs[0](c))
            c.os = "Linux"
            why = rows["SC-1G-50K"].needs[0](c)
            self.assertTrue(why is None or "disk guard" in why)  # on Linux only the disk can stop it

    def test_requests_fit_the_default_body_limit(self):
        # a row that does not raise --max-body-bytes must send requests under 16 MiB (L8c once sent 50 MB: 413)
        for name in ("sizes.json", "sizes-dry.json"):
            s = run.load_sizes(HERE / name, [])
            limit = 16 << 20
            bt = s["bigtrace"]
            self.assertLess(bt["heavy_batch_spans"] * bt["heavy_span_bytes"], limit, name)
            self.assertLess(1000 * bt["span_bytes"], limit, name)  # L8: magpie-proof bigtrace's default --batch-spans 1000
            ing = s["ingest"]
            self.assertLess(ing["batch_traces"] * ing["spans_per_trace"] * 1000, limit, name)
            self.assertLess(ing["batch_traces_50k"] * 10 * 50000, limit, name)
            su = s["sustained"]
            self.assertLess(su["batch_traces"] * su["spans_per_trace"] * su["span_bytes"], limit, name)

    def test_disk_guard_rule(self):
        s = run.load_sizes(HERE / "sizes.json", [])["scale"]
        self.assertAlmostEqual(run.scale_need_gb(s, 100_000_000, 1000), 175.0)  # F21: 100M x 1 KB needs ~175 GB free

    def test_a_dry_race_lets_the_manifest_decide(self):
        with tempfile.TemporaryDirectory() as t:
            dry = ctx_in(t)
            timed = ctx_in(Path(t) / "b", dry=False)
            rows = {r.id: r for r in run.all_rows(dry)}
            d = dry.rowdir("R1-race-nodocker")
            self.assertTrue(all(st.ok == (0, 1) for st in rows["R1-race-nodocker"].steps(dry, d)))  # untimed: never publishable, exit 1
            self.assertTrue(all(st.env["SERVER_CPUS"] == "2" for st in rows["R2-race-docker"].steps(dry, dry.rowdir("R2-race-docker"))))
            rows_t = {r.id: r for r in run.all_rows(timed)}
            self.assertTrue(all(st.ok == (0,) for st in rows_t["R1-race-nodocker"].steps(timed, timed.rowdir("R1-race-nodocker"))))
            self.assertTrue(all("SERVER_CPUS" not in st.env for st in rows_t["R2-race-docker"].steps(timed, timed.rowdir("R2-race-docker"))))

    def test_fixed_order_and_setup_rows(self):
        with tempfile.TemporaryDirectory() as t:
            c = ctx_in(t)
            rows = run.all_rows(c)
            sel = run.select(c, rows, {"1"}, set())
            ids = [r.id for r in sel]
            self.assertEqual(ids[0], "B0-build")
            self.assertLess(ids.index("R1-race-nodocker"), ids.index("R2-race-docker"))
            derived = [i for i in ids if i.startswith("C")]
            self.assertEqual(ids[-1 - len(derived)], "R2-race-docker")  # Docker on only at the end of the window
            self.assertTrue(derived and all(ids.index(i) > ids.index("R2-race-docker") for i in derived))  # C1..C5 read R1 and R2
            self.assertIn("B2-race-setup", ids)
            sel = run.select(c, rows, set(), {"L1-ingest-http-1k"})
            self.assertEqual([r.id for r in sel], ["B0-build", "L1-ingest-http-1k"])
            with self.assertRaises(SystemExit):
                run.select(c, rows, set(), {"NOPE"})

    def test_every_row_id_is_unique_and_cost_is_last(self):
        with tempfile.TemporaryDirectory() as t:
            c = ctx_in(t)
            c.sizes = run.load_sizes(HERE / "sizes.json", [])
            rows = run.all_rows(c)
            ids = [r.id for r in rows]
            self.assertEqual(len(ids), len(set(ids)))
            sel = run.select(c, rows, set(), set())
            self.assertEqual(sel[-1].id, "Z-cost")

    def test_proof_rows_pass_the_plant(self):
        with tempfile.TemporaryDirectory() as t:
            c = ctx_in(t, plants={"L1-ingest-http-1k": "lost"})
            row = next(r for r in run.all_rows(c) if r.id == "L1-ingest-http-1k")
            argv = row.steps(c, c.rowdir(row.id))[0].argv
            self.assertEqual(argv[argv.index("--plant") + 1], "lost")
            self.assertEqual(argv[argv.index("--label") + 1], run.DRY_LABEL)


class CostInputs(unittest.TestCase):
    def test_only_passed_rows_give_inputs(self):
        with tempfile.TemporaryDirectory() as t:
            c = ctx_in(t)
            for rid, st in (("SC-1M-1K", "PASS"), ("SC-3M-1K", "FAIL")):
                d = c.rowdir(rid)
                run.write_json(d / "status.json", {"status": st})
                run.write_json(d / "scale.json", {"ok": True, "counts": {"store_spans": 1000}, "flags": {"span_bytes": 1000, "spans": 1000}, "raw_bytes": 1e6,
                                                  "peak_rss_mb": 9.0, "queries": {"Q1": {"ok": True, "warm_ms": [1.0, 3.0]}}})
                run.write_json(d / "store-bytes.json", proof_result(measured={"published_file_bytes": 4e5, "folder_allocated_bytes": 5e5}))
            run.write_json(c.rowdir("L1-ingest-http-1k") / "status.json", {"status": "FAIL"})
            run.write_json(c.rowdir("L1-ingest-http-1k") / "result.json", proof_result(pass_=False, answers=False))
            inp = run.cost_inputs(c)
            self.assertEqual(len(inp["disk"]), 1)
            self.assertEqual(inp["disk"][0]["live_bytes"], 4e5)
            self.assertIn("SC-1M-1K", inp["disk"][0]["source"])
            self.assertEqual(inp["ingest"], [])  # a FAIL row gives no input: the cost table then fails on it
            self.assertTrue(inp["fixture"])  # a dry run's inputs are never results
            self.assertEqual(inp["queries"][0]["p99_ms"], 3.0)

    def test_s3_input_keeps_only_what_cost_reads(self):
        with tempfile.TemporaryDirectory() as t:
            c = ctx_in(t)
            d = c.rowdir("S3-minio")
            run.write_json(d / "status.json", {"status": "PASS"})
            w = {"secs": 10.0, "bucket_bytes": 100, "uploaded_gb": 0.5, "requests": {"put": 5}, "requests_per_hour": {"put": 1800.0},
                 "requests_per_gb_uploaded": {"put": 10.0}, "gc": {"runs": 0}, "uploads": 3, "note": "n"}
            rd = {"queries": 2, "requests": {"get": 2}, "requests_per_query": {"get": 1.0}, "fetched_bytes": 4,
                  "fetched_bytes_per_query": 2.0, "cold_first_query_ms": 1.0, "detail": {}}
            run.write_json(d / "result.json", proof_result(measured={"s3": {"writer": w, "reader": rd}}))
            s3 = run.cost_inputs(c)["s3"]
            self.assertNotIn("gc", s3["writer"])
            self.assertNotIn("uploads", s3["writer"])
            self.assertNotIn("detail", s3["reader"])
            self.assertEqual(s3["writer"]["note"], "n")
            self.assertEqual(s3["writer"]["requests"], {"put": 5})
            self.assertIn("S3-minio", s3["source"])

    def test_only_the_tools_plants_reach_magpie_proof(self):
        with tempfile.TemporaryDirectory() as t:
            c = ctx_in(t, plants={"L1-ingest-http-1k": "lost", "L10b-mask-server": "corrupt"})
            self.assertIn("lost", run.proof_cmd(c, c.rowdir("L1-ingest-http-1k"), "ingest", []))
            self.assertNotIn("--plant", run.proof_cmd(c, c.rowdir("L10b-mask-server"), "ingest", []))

    def test_planted_missing_input_takes_one_out(self):
        with tempfile.TemporaryDirectory() as t:
            c = ctx_in(t, plants={"Z-cost": "missing"})
            d = c.rowdir("Z-cost")
            run.cost_prepare(c, d)
            self.assertIsNone(run.load_json(d / "inputs.json")["s3"])
            c2 = ctx_in(Path(t) / "b")
            run.cost_prepare(c2, c2.rowdir("Z-cost"))
            self.assertIn("s3", run.load_json(c2.rowdir("Z-cost") / "inputs.json"))


class Publish(unittest.TestCase):
    def test_private_text_is_refused(self):
        with tempfile.TemporaryDirectory() as t:
            repo = Path(t) / "repo"
            run.write_json(repo / "data" / "real-x" / "truth.json", {"needles": {"RARE": "secretword"}})
            f = Path(t) / "r.json"
            run.write_json(f, {"count": 3})
            self.assertEqual(run.private_hits([f], repo), [])
            run.write_json(f, {"note": "found secretword"})
            self.assertTrue(run.private_hits([f], repo))
            run.write_json(f, {"preview": "x" * 500})
            self.assertTrue(run.private_hits([f], repo))


    def test_publish_pass_keeps_a_loss_out_of_results(self):
        with tempfile.TemporaryDirectory() as t:
            c = ctx_in(t, dry=False)
            c.repo = Path(t) / "repo"
            rows = [fake_row(id="P1"), fake_row(id="P2")]
            for r, stt in zip(rows, ("PASS", "LOSS")):
                f = c.rowdir(r.id) / "result.json"
                run.write_json(f, {"n": 1})
                run.write_json(c.rowdir(r.id) / "status.json", {"status": stt, "sources": [str(f)]})
            (c.run / "report.md").write_text("r\n")
            run.publish(c, rows, ("PASS",))
            day = c.repo / "results" / "launch-proof" / run.datetime.date.today().isoformat()
            self.assertEqual(sorted(p.name for p in day.iterdir() if p.is_dir()), ["P1"])


class RunFolder(unittest.TestCase):
    def test_run_folder_under_results_is_refused(self):
        with self.assertRaises(SystemExit):
            run.main(["run", "--dry", "--run-dir", str(run.REPO / "results" / "lp-test"), "--only", "B0-build"])
        self.assertFalse((run.REPO / "results" / "lp-test").exists())


if __name__ == "__main__":
    unittest.main(verbosity=1)
