# The bar before release 0.2.0

Three questions for a real user (ANU-139). Each answer has its proof, and the list of what is still open. The measurements of part A and B: `docs/FINDINGS.md` F146 and F147.

**Found on the way:** a Rust program built without `--release` panics on some filters with a `not` (F148). The worst case is a delete with such a filter: the store then opens only with a release build, with no loss. 0.1.0 does the same; the server, Node and Python do not. Fixed here (D568); the speed of such a `not` is not measured. For users of 0.1.0 the docs give three lines for `Cargo.toml` that stop it.

## A. Does a store of 0.1.0 open in the new code with the same answers?

**Yes.** 1,753 questions to a store of each door of 0.1.0 (the server, Node, Python, Rust), asked in the new code: every answer is equal, but for two wrong requests whose error text is longer now (D403). 31 stores whose 0.1.0 server was killed in a load: every answered write is there, once. The way back works too: 0.1.0 opens what the new code wrote. The numbers: F146. Every check ran on a Mac (`b49e940e`) and, from nothing, on Linux arm64 with `main` at `11265888`.

A test keeps it: `crates/core/tests/release_0_1_0.rs` opens a killed store of the published 0.1.0 and asks 361 questions (D567). In the build with the test format 15 the same store is upgraded in place first, with the same answers.

What a user will see that is new (all in `CHANGELOG.md`, "If you upgrade from 0.1.0"):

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

### Is the source still the code?

| claim of `README.md` | source | state on 2026-12-12 |
|---|---|---|
| Disk, 3 data sets, pieces off | F105 | the code of 0.1.0 wrote the same sizes to the byte (F107). Main after that: the file format is the same, but the merge rule (ANU-89) and the merge threads (ANU-91) changed, and the merges decide the size. **Measure again** |
| Disk, pieces on | F105 | **measure again**: the pieces code changed (gates 5 and 6) |
| Load, pieces off and on | F105 | 0.1.0: the same (F107, a laptop A/B). Main: merge threads (ANU-91), the merge rule and the filter of known traces (ANU-89), the order of the work in a commit (ANU-136), and bulk loads in groups (ANU-131, measured in F-G-1) changed. **Measure again** |
| Q1 to Q8, pieces off | F105 | 0.1.0: within 5% but Q8, 6.7% slower on `small` (F107, ANU-92, still open). Main: the search pool (ANU-51) and the sums (ANU-53) changed. **Measure again**. The win of Q8 on `heavy` is by 2% only: it can turn |
| Q4 and Q8, pieces on | F105 | **measure again** |
| The other 13 engines | F105 | their files stay; a new Magpie run next to them is another session on another machine of the same type, and the table must say so (F21) |
| "Every answer checked against a known count" | `bench/SPEC.md`; a wrong answer stops a harness with exit 1 | true |
| Search by word, phrase, prefix, part of a word; sums; OTLP over HTTP (protobuf, JSON) and gRPC | `testdata/query-examples.json` (every door runs it), `crates/server/tests/server.rs`, `sdk.rs` | true |
| "A tool failed and model X answered in a later step" | `steps` (ANU-109) | was **not true for 0.1.0** (it has no order between steps): the line is corrected |
| Masked before it is stored, no file holds the original | `crates/core/tests/mask.rs` `nothing_private_reaches_the_store` | true, off by default |
| Limits: one writer; no replication | `crates/core/tests/second_writer.rs` | true |
| Limits: sums with a text filter visit every span | `crates/server/README.md` "Query API" | true |
| Limits: S3 on MinIO, once on Amazon S3 | F60, F94, F95 | true; nothing newer ran on Amazon S3 |

| claim of the package READMEs | source | state |
|---|---|---|
| A span has at most 64 levels, a filter 32; default `limit` 50; a percentile with `approx` at most 1% off; a sum above 2^53 is an error in Node; a retention cutoff goes down to a whole hour; a second writer is refused, a reader is not; masked text in no file | `results/anu139/scripts/claims.mjs`, run on the package itself | true: 15 checks on the npm package 0.1.0 and on the new Node package |
| glibc 2.17 or newer | F96 (run on CentOS 7); the files on PyPI are `manylinux_2_17` | true for 0.1.0; the new files are made by the same workflows |
| Node 18 or newer, Python 3.9 or newer | 0.1.0 run in clean containers (part B) | true for 0.1.0 |
| Rust 1.89 or newer (`crates/core/README.md`) | had no source | true: the quick start of 0.1.0 and the README example on the new crate run with 1.89.0; 1.88.0 does not compile the crate (F147) |

### Must be measured again before the release

On one m7gd.4xlarge, as F105, Magpie alone, about 3 hours (an estimate). `bench/FAIR-RUN.md`, "On one EC2 machine":

```sh
NOTES=$HOME/magpie-work-notes/<date>/fair-aws; export NOTES   # a new folder: the state of the run is in it
BRANCH=<the release commit's branch> bench/ec2/fair.sh up && bench/ec2/fair.sh wait-ssm
# on the machine, in /mnt/nvme/magpie: dev first (every answer right), then the three data sets of the README
R=/mnt/nvme/out/m7gd.4xlarge-<date>   # `fetch` packs /mnt/nvme/out
for p in dev small real-wildchat heavy; do ONLY=magpie RESULTS=$R bench/run-fair.sh $p nodocker || break; done
# pieces on (not in run-fair.sh): the harness alone, behind the quiet gate
for p in dev small real-wildchat heavy; do node bench/fair-quiet.mjs wait && PIECES=1 FAIR_PREBUILT=1 RESULTS=$R/pieces-on bench/magpie/run.sh $p zstd9-b1048576 || break; done
# on the laptop
bench/ec2/fair.sh fetch out && bench/ec2/fair.sh down    # unpacked to $NOTES/out: copy it to results/fair/m7gd.4xlarge-<date>
node bench/fair-summary.mjs results m7gd.4xlarge-<date>; node bench/readme-check.mjs m7gd.4xlarge-<date>   # copy the rivals' files of 2026-12-05 next to the new ones first
```

Cheaper, and first: the laptop A/B of F107 with `v0.1.0` as the base and the release commit as the new side (a quiet machine, AC power, about 2 hours): `results/ab-launch-2026-12-06/ab.sh` and `ab2.sh`. It says if the numbers can move at all. Pass: the load and each query at most 1.05 times the base. **Done once on 2026-12-13 for main 213f4bfc (F153, 24 minutes with `results/ab-main-2026-12-13/ab.sh`): it passes but for one cell of 5 microseconds; 31 of 52 query cells are more than 5% faster, and the load is 1 to 4% slower.** Do it again on the commit of the release: the load changes with ANU-131.

Also open, and not a number of the README: ANU-92 (Q8 6.7% slower since `4ac8f75`).
