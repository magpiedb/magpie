# bench/ec2: magpie-server on one EC2 machine, as a company runs it

The test of `docs/FINDINGS.md` F95, the EC2 run. **It costs money and needs Anurag's yes.** It runs from the
laptop with the AWS CLI of its user, in us-east-1 only, on a bucket that is there already.

```sh
bench/ec2/aws.sh up          # security group with no inbound rule, role + instance profile, upload of `git archive main`, launch
bench/ec2/aws.sh wait-ssm    # the machine is controlled only through Systems Manager
bench/ec2/aws.sh step1       # scripts/s3-real-run.sh --instance-role (s3-run.sh)
bench/ec2/aws.sh drop-run-policy
bench/ec2/aws.sh step2       # the deployment with OTLP traffic (user-run.sh)
bench/ec2/aws.sh fetch       # results, cleaned of the account id and host names, to $NOTES/out
bench/ec2/aws.sh down        # ALWAYS: terminate, delete every resource and object, list and describe each
node bench/ec2/summary.mjs $NOTES/out $NOTES/state.env > summary.json
```

- `user-data.sh`: the first boot (dead-man switch `shutdown -h +240`, NVMe disk, Node 24, rustup stable, the build, the data set).
- `pack-out.sh`: the machine packs `/mnt/nvme/out` into `deploy/<run>/out/out.tar.gz` by itself, every 20 minutes and
  at its shutdown (the dead-man switch, a stop, `down`), cleaned of the account id, host names and addresses first. A
  login of `aws login` lasts 12 hours at most: when it ends during a run, the results are still in the bucket, and
  `fetch` after the next login downloads the last copy (it says its time). `aws.sh` puts the script into the user
  data of both kinds (`@PACK_OUT@`). Test without AWS: `docker run --rm -v "$PWD/bench/ec2:/t:ro" debian:stable-slim
  bash /t/test-pack-out.sh`.
- The traffic and the checks are in `crates/server/e2e/`: `replay.mjs` (the OTel JS SDK and its three exporters; agent
  runs, and a data set of `bench/gen.mjs`), `check.mjs` (the count, the 8 queries against `truth.json`, every span of
  `/v1/export` against the data), `mapping.mjs` (what the GenAI mapping makes of a data span).
- `wire` of a server on EC2 also counts the requests for the role's keys (`crates/s3/AGENTS.md`).
- A new AWS account can refuse the first launch with `PendingVerification`: `aws.sh launch` tries again.

## The scale run

The 1 B spans run of `bench/scale` on one machine (`docs/FINDINGS.md`, the section of the scale run). **It costs
money and needs Anurag's yes.** The machine has a local NVMe disk; nothing goes to S3 but the code and the results.

```sh
export NOTES=~/magpie-work-notes/<date>/scale-1b KIND=scale TYPE=c6gd.8xlarge DEADMAN=720
bench/ec2/aws.sh up            # as above, without the S3 store policies; uploads origin/main as code-<sha12>; the
                               # first boot (scale-user-data.sh) builds magpie-scale of it (scale-build.sh)
bench/ec2/aws.sh wait-ssm
bench/ec2/aws.sh code <ref>    # later: another commit (the harness of this checkout is put over it)
bench/ec2/aws.sh build <sha12>
bench/ec2/aws.sh start calib-<sha12> 'bash /mnt/nvme/tools/bench/ec2/scale-run.sh calib <sha12> 8 16 24 32'
bench/ec2/aws.sh start plan-<sha12> 'bash /mnt/nvme/tools/bench/ec2/scale-run.sh plan <sha12> <threads>'
bench/ec2/aws.sh ssm 'tail -n 3 /mnt/nvme/out/scale-run-<sha12>.notes'
bench/ec2/aws.sh fetch && bench/ec2/aws.sh down     # ALWAYS down, also after a failure
```

- `scale-run.sh plan`: 100 M, 300 M and 1 B spans of 1 KB, then 5 KB spans as many as the disk allows (at most
  100 M); each step is `magpie-scale run --keep`, then `du`, a cold and a warm `magpie-scale reopen`, then the store
  is deleted. It stops at the first step that fails and skips a step that would end too close to the dead-man switch
  (`MARGIN_S`, 45 min for `fetch` and `down`).
- A load stopped before its end (for time or money): `scale-prefix.sh`, started as a unit while the load runs. Its
  `magpie-scale prefix` follows the load's progress lines 20 M spans behind with the same generator; when the load
  is gone (SIGKILL to the plan's unit, by a `systemd-run --on-calendar` timer) it opens the store as its writer (the
  write log is applied), makes the truth of exactly the spans in it, and runs the checked queries and the mix of
  `run`. Then `du` and the two reopens. A killed load writes no result file: `scale-summary.mjs` reads its progress
  lines (one per 10 s) for the rate, memory and size on the way. Tested on the laptop: a 3 M load killed after 14 s
  (812,395 spans in the store, every answer right); with `--seed 2` the count check fails.
- The type: the AWS Price List API (`aws pricing get-products --service-code AmazonEC2`, us-east-1, Linux, shared,
  on demand), the cheapest with a local disk for the 1 B store and the harness's disk rule (1.5 x the raw text +
  25 GiB) that can end the plan in 12 h. The answers of the query are in the result folder of the run.
- The threads: `scale-run.sh calib` loads 10 M spans with each thread count and checks every answer. On 32
  Graviton2 cores 8 indexing threads loaded fastest; 16, 24 and 32 were slower (F106). Give the plan
  the fastest count.
- A before/after of two commits on ONE machine (`scale-ab.sh`, F118 and F119): `aws.sh code` and `aws.sh build` for
  each commit, then one unit that runs the steps one after another, for example
  `bash /mnt/nvme/tools/bench/ec2/scale-ab.sh load <shaA> s100m 100000000 && bash ... queries s100m 3 <shaA> <shaB>`.
  `load` keeps the store; `queries` runs the checked queries of both builds on that same store, the order flipped
  every round, the OS cache emptied before each side (the unit runs as root). Extra flags of `load` go to
  `magpie-scale run` (`--merge-threads 4`). One JSON line per run in `out/scale-ab.jsonl`.
- Profiles of a load (`scale-perf.sh`, ANU-89): `aws.sh start perf-<x> 'bash /mnt/nvme/tools/bench/ec2/scale-perf.sh <x>
  /mnt/nvme/out/ab-load-<name>-<sha12>.log 20000000 290000000'` next to the `load` unit. At each span count: 60 s of
  `perf record -F 499` (leaf functions by thread) and 60 s with DWARF call graphs (`-F 49`), and a `top -H`; the
  reports of a point are made right after its records, at the lowest priority, and `PACK='<command>'` runs after
  them (the reports reach the bucket during the load). The minutes of `perf record` are not quiet: read the commit times of
  those commits apart. `commit_parts` in the result of `magpie-scale run` says where each commit spent its time
  (`testing::COMMIT_TIMES`). It finds the load by its process name (`pgrep -n '^magpie-scale-'`): by the command line it
  found `/usr/bin/time -v` and every profile of F125 held 0 samples. Test: `bash bench/ec2/test-scale-perf.sh` (a fake
  `perf`, no AWS). Count the samples of the first profile while the machine runs
  (`results/anu89-aws-2026-12-11/perf_samples.py`).
- A long load that needs no laptop (`scale-1b.sh`, ANU-89: the 1 B run with the fix): `aws.sh start l1b 'B=<bucket>
  RUN=<run> SHUTDOWN=1 bash /mnt/nvme/tools/bench/ec2/scale-1b.sh <sha12> 1b-1k 1000000000 30000000 300000000
  900000000'`. One step of `scale-run.sh plan` (STEPS), the profiles of `scale-perf.sh` at the span counts with a pack
  of out/ into the bucket after each point, a guard that kills a load with no progress line for 45 min, and at the
  end a pack (3 tries); with `SHUTDOWN=1` and a pack that worked, the machine shuts down (terminate). A login of
  `aws login` ends after some hours: then `aws.sh fetch` gets the last copy from the bucket, and `down` waits for a new
  login. Try it first with a small load (`... SHUTDOWN=0 ... scale-1b.sh <sha12> t20m 20000000 2000000 8000000`) and
  read the copy in the bucket: the reports, `commit_parts`, no account id.

## The fair race on EC2 (`fair.sh`, 2026-12-05)

`bench/ec2/fair.sh` runs `bench/run-fair.sh` on ONE m7gd.4xlarge with the same safe setup (bench/FAIR-RUN.md "On one EC2 machine"): `BRANCH=<branch> [EXTRA_REFS=<more branches>] bench/ec2/fair.sh up`, `wait-ssm`, `ssm '<shell>'`, `push <name> <file>` (a new bundle or a job script for the machine), `fetch <dir>`, `cost`, and ALWAYS `down` (deletes the instance, profile, role, security group and every object of the run's prefix, also the private data set, and writes `cleanup-proof.txt`). The first boot (`fair-user-data.sh`) sets a 10-hour dead-man switch.
