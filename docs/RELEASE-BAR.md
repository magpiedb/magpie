# The bar before release 0.2.0

Three questions for a real user (ANU-139). Each answer has its proof, and the list of what is still open. The measurements of part A and B: `docs/FINDINGS.md` F146 and F147.

**Found on the way:** a Rust program built without `--release` panics on some filters with a `not` (F148). The worst case is a delete with such a filter: the store then opens only with a release build, with no loss. 0.1.0 does the same; the server, Node and Python do not. Fixed here (D568); the speed of such a `not` is not measured. For users of 0.1.0 the docs give three lines for `Cargo.toml` that stop it.

## A. Does a store of 0.1.0 open in the new code with the same answers?

**Yes.** 1,753 questions to a store of each door of 0.1.0 (the server, Node, Python, Rust), asked in the new code: every answer is equal, but for two wrong requests whose error text is longer now (D403). 31 stores whose 0.1.0 server was killed in a load: every answered write is there, once. The way back works too: 0.1.0 opens what the new code wrote. The numbers: F146. Every check ran on a Mac (`b49e940e`) and, from nothing, on Linux arm64 with `main` at `11265888`.

A test keeps it: `crates/core/tests/release_0_1_0.rs` opens a killed store of the published 0.1.0 and asks 361 questions (D567). In the build with the test format 15 the same store is upgraded in place first, with the same answers.

What a user will see that is new (all in `CHANGELOG.md`, "Before you update"):

- New spans of 65 known models get a cost without `--prices`. A sum over the day of the upgrade has both kinds. `--no-builtin-prices` gives the old way.
- The server's answers have more fields, and some error texts end with an example.

The biggest store of the check: 375,302 spans, 159 MB. A store made on macOS opens on Linux arm64, and the other way. Not tested: a store of some GB, a power cut, Amazon S3 itself.

## B. Is a new user on a clean machine running in 2 minutes?

**Yes for 0.1.0, on macOS and on Linux with glibc**: the server runs in 5 s, Node and Python in 3 to 31 s. Rust takes 68 to 89 s: it compiles the crate. The times and the places where a new user stopped: F147.

**0.2.0: the parts that can be tested before the publish work on the Mac and on Linux arm64** (the install script with a local archive, `demo`, `doctor`: 6 s and 1 s). Only after the publish:

- `curl .../scripts/install.sh | sh` finds the newest release on GitHub. Today that is 0.1.0: it has no `demo`.
- `npm install`, `pip install`, `cargo add` and the Docker image give 0.1.0 today.
- The marks "not in 0.1.0, it comes with the next release" must go from the pages. Five of the files are inside the packages: there they go before the tag (`docs/RELEASE.md` step 1).

Not tested: x64 machines, Windows (there is no file for it).

## C. Is every number and claim of the READMEs true for the new code?

`node bench/readme-check.mjs` (434 checks, 0 wrong on 2026-12-12) calculates every number of the benchmark part of `README.md` and `docs-site/benchmarks.mdx` from the raw files in `results/fair/m7gd.4xlarge-2026-12-05/` and `results/fair-latest/...`: each size, time, "x times", percent, the name of the best rival, win or loss. So the text says what was measured. But it was measured on the engine of commit `4ac8f75` (2026-12-05), before 0.1.0.

Since 2026-12-14 `README.md` has only a short table of these results (checked by the same script); every other number is in `docs-site/benchmarks.mdx`.

### Is the source still the code?

| claim of `README.md` | source | state on 2026-12-12 |
|---|---|---|
| Disk, 3 data sets, pieces off | F105 | the code of 0.1.0 wrote the same sizes to the byte (F107). Main after that: the file format is the same, but the merge rule (ANU-89) and the merge threads (ANU-91) changed, and the merges decide the size. **Measure again** |
| Disk, pieces on | F105 | **measure again**: the pieces code changed (gates 5 and 6) |
| Load, pieces off and on | F105 | 0.1.0: the same (F107, a laptop A/B). Main: merge threads (ANU-91), the merge rule and the filter of known traces (ANU-89), the order of the work in a commit (ANU-136), and bulk loads in groups (ANU-131, measured in F155) changed. **Measure again** |
| Q1 to Q8, pieces off | F105 | 0.1.0: within 5% but Q8, 6.7% slower on `small` (F107, ANU-92, still open). Main: the search pool (ANU-51) and the sums (ANU-53) changed. **Measure again**. The win of Q8 on `heavy` is by 2% only: it can turn |
| Q4 and Q8, pieces on | F105 | **measure again** |
| The other 13 engines | F105 | their files stay; a new Magpie run next to them is another session on another machine of the same type, and the table must say so (F21) |
| "Every answer checked against a known count" | `bench/SPEC.md`; a wrong answer stops a harness with exit 1 | true |
| Search by word, phrase, prefix, part of a word; sums; OTLP over HTTP (protobuf, JSON) and gRPC | `testdata/query-examples.json` (every door runs it), `crates/server/tests/server.rs`, `sdk.rs` | true |
| "A tool failed and model X answered in a later step" | `steps` (ANU-109) | was **not true for 0.1.0** (it has no order between steps): the line is corrected |
| Masked before it is stored, no file holds the original | `crates/core/tests/mask.rs` `nothing_private_reaches_the_store` | true, off by default |
| Limits: one writer; no replication | `crates/core/tests/second_writer.rs` | true |
| Limits: sums with a text filter visit every span | `crates/server/docs/reference.md` "Query API" | true |
| Limits: S3 on MinIO, once on Amazon S3 | F60, F94, F95 | true; nothing newer ran on Amazon S3 |

| claim of the package READMEs | source | state |
|---|---|---|
| A span has at most 64 levels, a filter 32; default `limit` 50; a percentile with `approx` at most 1% off; a sum above 2^53 is an error in Node; a retention cutoff goes down to a whole hour; a second writer is refused, a reader is not; masked text in no file | `results/anu139/scripts/claims.mjs`, run on the package itself | true: 15 checks on the npm package 0.1.0 and on the new Node package |
| glibc 2.17 or newer | F96 (run on CentOS 7); the files on PyPI are `manylinux_2_17` | true for 0.1.0; the new files are made by the same workflows |
| Node 18 or newer, Python 3.9 or newer | 0.1.0 run in clean containers (part B) | true for 0.1.0 |
| Rust 1.89 or newer (`crates/core/README.md`) | had no source | true: the quick start of 0.1.0 and the README example on the new crate run with 1.89.0; 1.88.0 does not compile the crate (F147) |

### Measure the release on one EC2 machine

For the release owner, from a checkout with the runner and the **final committed** Magpie code. No AWS login is needed for these two checks. The rehearsal uses the network for packages, native Apple Silicon binaries, a private temporary folder and ports 26784–26788.

```sh
bench/ec2/release-numbers.sh estimate
bench/ec2/release-numbers.sh dry
```

Stop unless the last line says `PASS dev only`. This builds the server, bench and sender with four jobs, runs both store options and both SpurDB formats on synthetic `dev`, checks answers and exercises fake AWS and the fault cases. It substitutes host readings, maps the dev requests into a day for the last-day SQL, and marks the run untimed. The Linux boot, cgroups, cache drops, real data, long loads, S3 and IAM still need the real run. The report test changes **copies** of archived files to make a speed and a win change. No Mac time is a benchmark.

**On the day** use Git, Node 24, Python 3.9+, a recent AWS CLI v2 with conditional `s3api put-object`, and the owner's AWS login. Use the intended account with a default VPC, public subnet in us-east-1a, permission to read Pricing and the public AMI parameter, create and remove a bucket, EC2 resources and an IAM instance profile and role, and pass that role. Allow enough login time to fetch and clean up. No SSH key, laptop credentials, login script or SSM session goes onto the instance. Review any new [SpurDB release](https://pypi.org/project/spurdb/) and its [public settings](https://github.com/onehouseinc/SpurDB/blob/main/docs/benchmarks.md) before spending money.

```sh
export NOTES="$HOME/magpie-work-notes/release-$(date -u +%Y%m%dT%H%M%SZ)"
SHA=$(git rev-parse --verify HEAD)
bench/ec2/release-numbers.sh all "$SHA"
```

Save the printed run name and the value of `NOTES`. Use a new folder each time. `all` runs `up "$SHA"`, `run`, `watch`, `fetch`, `down`, then `report`. Watch for the expected commit, versions, both dev steps, then the three profiles and OTLP steps. A failed build, depleted disk, changed input, failed answer, busy gate timeout, incomplete sample or failed count stops the run. A failure can be in the JSON even when the server harness exits zero. Never publish a partial run. The worker writes progress to its disk and S3 and powers off on exit. Shutdown terminates the instance. The boot script arms an eight-hour shutdown before setup and the worker refuses new work after minute 470. This guard depends on cloud-init starting. A connected `all` also stops after an hour without a boot checkpoint or eight hours without completion. Use `down` if boot stalls.

**If disconnected**, keep the same `NOTES` and account and renew the login if needed. Do not launch a second machine. Use the commands below individually, skipping steps already complete.

```sh
bench/ec2/release-numbers.sh up "$SHA"  # only for a brand-new manual run
bench/ec2/release-numbers.sh run        # once, if up succeeded but no start was sent
bench/ec2/release-numbers.sh watch      # reconnect here during work
bench/ec2/release-numbers.sh fetch      # only after complete verified
bench/ec2/release-numbers.sh down       # also after any failure or to abandon
bench/ec2/release-numbers.sh report     # offline, after verified fetch and cleanup
```

A second start is refused. If the start reply was lost, check `watch` first. An interrupted fetch can be repeated before cleanup. A failed or stopped worker needs `down` and a fresh session. **Down deletes the run bucket including the remote results.** After a failed run it first saves the steps that were done as `$NOTES/unverified.tgz`: no check says that they are right, so they are for finding the fault, not for a page. Retry it until `$NOTES/cleanup-proof.json` proves no live instance, tagged volumes, network interfaces, security group, role, profile or bucket remain. A denied check gives no proof. Fetch promptly, since objects expire after three days. The machine cannot remove its IAM role or bucket.

**Results.** Check `$NOTES/out/session.json` for the SHA, wheel hashes, binary hashes, input hashes and exact output list. Read `$NOTES/report/claims.tsv` for “still true”, “changed” (old and new) and “false now” on both pages' race tables and conclusions. Check Q8 on heavy even for a small change. The report refuses changed benchmark wording until its checks are reviewed. Keep F155 and F160 separate as historical comparisons. The scale claims are checked against saved F106 and F118 files only. This command does not rerun those experiments, package checks or a before/after test of merges. Keep the old 13 engines' files in `results/fair/` and `results/fair-latest/` unchanged. Every replacement row in `ROWS.md` labels both sessions (F21). The SpurDB tables use only the new session.

```sh
bench/ec2/release-numbers.sh stage     # offline, before editing either page, never overwrites a run
```

Review the new `results/release/<run>/` before committing. It contains only `session.json`, fair results, manifests and step records (including `pieces-on/`), checked OTLP JSON per engine/version, any tuning JSON, `cleanup-proof.json`, `ROWS.md` and `SpurDB-<version>.md`. Keep notes, the claim diff, raw logs, data and archives private. Replace the rows and revise the prose on **both** pages, including the session heading, the one-thread description and the “next release” paragraph. Link the new files and add the findings with the losses. Staging makes no Git commit or publication.

**What runs.** See `bench/ec2/release_plan.py` and `bench/spurdb/README.md`. The private bucket receives a Git archive of the selected SHA, the runner, the Mac dictionary and just the frozen `spans.ndjson` and `truth.json` for WildChat and SWE-smith from the read-only `~/magpie-work-notes/launch-proof/qw-checkout/data`. F105 uploaded WildChat. F145 converted two pinned SWE-smith shards on the instance. Reusing that conversion avoids another download. The laptop and the worker compare hashes with both sets of saved evidence. The worker regenerates dev, small and heavy. All timed steps run in series behind `fair-quiet.mjs` with load below 2 and available memory above 40%.

- F105 uses dev first, then small, real-wildchat and heavy, with pieces off and on (the default) for each, eight runs per question. The bulk timer ends at close. Disk and read-only queries precede merges deferred until a later writer opens the store (`bench/magpie/src/main.rs`, ingest and merge).
- F145 uses the same OTLP pools and brute-force truth for both servers. Local swe, heavy and long get three, two and two passes. Long also runs on eight CPUs and against S3. On S3, and for the steady load on eight CPUs, only the default Magpie runs (pieces on). Include the eight 300-second loads F145 could count. The fixed S3 Parquet loads and queries run, but the uncountable S3 Parquet steady rate stays out (F145, about 1,000 files). For each of eight questions use 20 warm samples (five for the regex), 20 cold on the fastest correct direct form except at eight CPUs, plus the winning local Iceberg trace lookup through `traces_latest`. No patched thread builds, separate durability variants, Spark compaction, profiles or crash experiments. SpurDB waits for an S3 upload before acknowledging. Magpie acknowledges on local disk.
- Use public Iceberg and Parquet defaults, the best connection counts tried in F145 (swe 256 and 512, heavy 64, long 1,024, eight CPUs and S3 2,048, Magpie 32). Pin the latest non-yanked PyPI wheel and F145's 0.1.0 by digest. If different, run both separately, select connections on the newer version with checked trial loads and report the common Magpie measurements once per comparison. The trials establish the best tried, with no claim about untested settings.

**Budget estimate, one version.** `estimate` sums eight F105 Magpie manifest steps (576 s rounded) and the F145 c/d/j step logs (6,691 s local, 1,059 s eight CPUs, 3,594 s S3, 2,689 s steady). That is 4.06 h of historical work. The logs include extra variants and a corrected reload. Allowing one more hour for setup, waits and the view gives **5.06 h** as a planning figure. A new wheel, tuning and slow cold reads can exceed the eight-hour guard. No timed laptop run or final-code measurement supports this projection.

The [us-east-1 EC2 price list](https://pricing.us-east-1.amazonaws.com/offers/v1.0/aws/AmazonEC2/current/us-east-1/index.csv) and [public instance listing](https://instances.aunomay.com/aws/ec2/m7gd.4xlarge) give $0.8543/h for Linux shared on demand. The runner checks the Price List API before creating resources and stops on a changed rate. At 5.06 h that is about $4.32 compute, $4.37 with [public IPv4](https://aws.amazon.com/vpc/pricing/) and [40 GiB gp3](https://aws.amazon.com/ebs/pricing/) ($0.005/h and $0.08/GiB-month over 720 h). Eight hours at those rates costs $6.91. [S3](https://aws.amazon.com/s3/pricing/) is extra. For example, two million GETs at $0.0004 per thousand and 100,000 PUTs at $0.005 per thousand add $1.30. Request counts, storage, transfer and tax are unmeasured. **Aim for $10 or less. AWS can bill more.**

Cheaper, and first: the laptop A/B of F107 with `v0.1.0` as the base and the release commit as the new side (a quiet machine, AC power, about 2 hours): `results/ab-launch-2026-12-06/ab.sh` and `ab2.sh`. It says if the numbers can move at all. Pass: the load and each query at most 1.05 times the base. **Done once on 2026-12-13 for main 213f4bfc (F153, 24 minutes with `results/ab-main-2026-12-13/ab.sh`): it passes but for one cell of 5 microseconds; 31 of 52 query cells are more than 5% faster, and the load is 1 to 4% slower.** **Done again on 2026-12-14 for the code of 0.2.0 (F172): the load is 3.2 to 4.9 times as fast, 33 of 52 questions are faster, 13 the same, 6 slower by 8 to 21% (at most 0.53 ms).** The run on AWS of the same night gave no result (F172), so the tables of the README stay those of 0.1.0, with their date.

Also open, and not a number of the README: ANU-92 (Q8 6.7% slower since `4ac8f75`).
