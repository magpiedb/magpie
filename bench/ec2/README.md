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
- The traffic and the checks are in `crates/server/e2e/`: `replay.mjs` (the OTel JS SDK and its three exporters; agent
  runs, and a data set of `bench/gen.mjs`), `check.mjs` (the count, the 8 queries against `truth.json`, every span of
  `/v1/export` against the data), `mapping.mjs` (what the GenAI mapping makes of a data span).
- `wire` of a server on EC2 also counts the requests for the role's keys (`crates/s3/AGENTS.md`).
- A new AWS account can refuse the first launch with `PendingVerification`: `aws.sh launch` tries again.

## The fair race on EC2 (`fair.sh`, 2026-12-05)

`bench/ec2/fair.sh` runs `bench/run-fair.sh` on ONE m7gd.4xlarge with the same safe setup (bench/FAIR-RUN.md "On one EC2 machine"): `BRANCH=<branch> [EXTRA_REFS=<more branches>] bench/ec2/fair.sh up`, `wait-ssm`, `ssm '<shell>'`, `push <name> <file>` (a new bundle or a job script for the machine), `fetch <dir>`, `cost`, and ALWAYS `down` (deletes the instance, profile, role, security group and every object of the run's prefix, also the private data set, and writes `cleanup-proof.txt`). The first boot (`fair-user-data.sh`) sets a 10-hour dead-man switch.
