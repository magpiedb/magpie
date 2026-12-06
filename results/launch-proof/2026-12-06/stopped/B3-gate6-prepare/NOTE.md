# B3-gate6-prepare

stopped by the main session to run the launch windows first (2026-12-06 04:24 IST); gate 6 verify had passed 5 of 7 data sets (small, heavy, real-wildchat, real-swe-smith, real-lmcache-new) and was in real-lmcache; it goes on by hand on the same manifest (rows/B3-gate6-prepare/g6), never by run.py again (a new B3 would prepare a new manifest).

The stop: SIGTERM to the orchestrator (PID 72975), which stopped the process group of its step; the `magpie-bench g6-walk` of real-lmcache (its own session, PID 60357) went on as an orphan and was stopped by its group (60356). Gate 6 verify keeps every passed data set in oracles/verify.json.
