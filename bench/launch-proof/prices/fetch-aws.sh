#!/usr/bin/env bash
# Fetches the AWS list prices that bench/launch-proof/cost.py needs (us-east-1, on demand) from the AWS Price
# List API, with your own `aws login` session. Run by the owner only.
#
#   bench/launch-proof/prices/fetch-aws.sh <new folder>
#
# Writes into the new folder (it must not exist; nothing is overwritten):
#   aws-prices.json   the parsed prices (shape below); checked at the end by `cost.py --check-aws`
#   queries.jsonl     one line per query: its name, the exact command text, the time (UTC), the sha256 of the answer
#   raw/<name>.json   each raw answer of `aws pricing get-products`, as AWS sent it
# Exit 0 only when every price that cost.py needs was found: one price per query (several products are accepted
# only when they all have the same price). A failed query, a missing or unclear price, or a refusal below: exit 1,
# and aws-prices.json is not written.
#
# Refuses to run: with keys in the environment (AWS_ACCESS_KEY_ID, AWS_SECRET_ACCESS_KEY, AWS_SESSION_TOKEN,
# AWS_SECURITY_TOKEN); with a profile that holds an access key; with a profile that is not an `aws login` session
# (no login_session); when `aws sts get-caller-identity` fails; as the root user. It only reads prices
# (pricing:GetProducts) and asks who you are (sts:GetCallerIdentity): it makes nothing on AWS. The caller's ARN
# and account are not written anywhere.
#
# The queries (Price List API, format aws_v1, every filter TERM_MATCH, `--region us-east-1`):
#   ec2-<type>          instanceType <type>, operatingSystem Linux, tenancy Shared, preInstalledSw NA,
#                       capacitystatus Used, location "US East (N. Virginia)": the on-demand USD per hour ("Hrs")
#   ebs-gp3             productFamily Storage, volumeApiName gp3, usagetype EBS:VolumeUsage.gp3, location: USD per
#                       GB-month ("GB-Mo"). The usagetype keeps out the Multi-AZ gp3 volume (EBS:VolumeUsage.MULTI_AZ_1.gp3,
#                       twice the price): without it the answer of 2026-12-05 had 2 products, 0.08 and 0.16, and was refused
#   ebs-gp3-iops, ebs-gp3-throughput (information only: may be null, with the reason)
#                       productFamily "System Operation" / "Provisioned Throughput", volumeApiName gp3, location:
#                       a free first range gives the included IOPS / MiB/s
#   s3-standard-storage usagetype TimedStorage-ByteHrs, location: the first price tier (beginRange 0), per GB-month
#   s3-requests-tier1   usagetype Requests-Tier1 (PUT, COPY, POST, LIST), location: USD per request x 1,000
#   s3-requests-tier2   usagetype Requests-Tier2 (GET, SELECT and all others), location: USD per request x 1,000
#
# aws-prices.json (format 1):
#   {"format": 1, "region": "us-east-1", "location": "US East (N. Virginia)", "fetched_at", "fetched_until",
#    "tool", "aws_cli", "caller": "not root (the ARN is not written)",
#    "queries": [{"name", "service", "filters", "command", "raw_file", "raw_sha256", "at", "products"}],
#    "ec2": [{"instance_type", "family", "vcpu", "memory_gib", "nvme_gb", "storage", "burstable", "usd_per_hour",
#             "query", "note"}],
#    "ebs_gp3": {"usd_per_gb_month", "included_iops", "included_mibps", "why_null", "query", "query_iops",
#                "query_throughput", "note"},
#    "s3_standard": {"usd_per_gb_month", "first_tier_end_gb", "why_null", "query", "note"},
#    "s3_requests": {"put_copy_post_list_usd_per_1000", "get_select_usd_per_1000", "query_put", "query_get", "note"}}
# The parser was tested only against a stub in the documented answer format (test_cost.py); the first real run
# is the real test of the filters. Written for bash 3.2 (macOS /bin/bash).
set -euo pipefail
set +x   # no shell trace

here=$(cd "$(dirname "$0")" && pwd)
cost_py=$here/../cost.py
REGION=us-east-1
LOC='US East (N. Virginia)'
INSTANCES='t4g.small t4g.medium t4g.large t4g.xlarge
m7g.medium m7g.large m7g.xlarge m7g.2xlarge m7g.4xlarge
c7g.large c7g.xlarge c7g.2xlarge c7g.4xlarge
r7g.large r7g.xlarge r7g.2xlarge r7g.4xlarge
i4g.large i4g.xlarge i4g.2xlarge i4g.4xlarge
m7i.large m7i.xlarge m7i.2xlarge m7i.4xlarge
c7i.large c7i.xlarge c7i.2xlarge c7i.4xlarge
r7i.large r7i.xlarge r7i.2xlarge r7i.4xlarge
i4i.large i4i.xlarge i4i.2xlarge i4i.4xlarge'

die() { printf 'fetch-aws.sh: %s\n' "$*" >&2; exit 1; }

[ $# -eq 1 ] || die "usage: fetch-aws.sh <new folder>"
out=$1
if [ -e "$out" ] || [ -L "$out" ]; then die "$out exists: give a new folder (this script overwrites nothing)"; fi
command -v aws > /dev/null 2>&1 || die "no AWS CLI (aws) on PATH"
command -v python3 > /dev/null 2>&1 || die "no python3 on PATH"
[ -f "$cost_py" ] || die "cost.py is not at $cost_py"

# ---------- 1: only your own `aws login` session ----------
for v in AWS_ACCESS_KEY_ID AWS_SECRET_ACCESS_KEY AWS_SESSION_TOKEN AWS_SECURITY_TOKEN; do
  if [ -n "${!v:-}" ]; then
    die "$v is set. This script uses only your own 'aws login' session, never keys: unset it, then run 'aws login'."
  fi
done
profile=${AWS_PROFILE:-default}
if aws configure get aws_access_key_id > /dev/null 2>&1; then
  die "the profile '$profile' holds an access key. Use a profile made by 'aws login' (an IAM user with MFA), never keys."
fi
if ! aws configure get login_session > /dev/null 2>&1; then
  die "the profile '$profile' is not an 'aws login' session (no login_session). Run 'aws login' first."
fi
ident=$(aws sts get-caller-identity --output json --no-cli-pager) \
  || die "'aws sts get-caller-identity' failed: run 'aws login', then try again"
kind=$(printf '%s' "$ident" | python3 -I -c '
import json, sys
arn = json.load(sys.stdin).get("Arn") or ""
print("root" if arn.endswith(":root") else ("ok" if arn else "none"))') || die "the answer of sts get-caller-identity is not readable"
unset ident
[ "$kind" = ok ] || die "the caller is the root user (or has no ARN). Use an IAM user with MFA through 'aws login', never root."

# ---------- 2: the queries ----------
mkdir -p "$out/raw"
started=$(date -u +%Y-%m-%dT%H:%M:%SZ)
cli_version=$(aws --version 2>&1 | head -n 1)

tm() { printf '{"Type":"TERM_MATCH","Field":"%s","Value":"%s"}' "$1" "$2"; }

fetch() {  # <name> <service code> <filters JSON>
  local name=$1 service=$2 filters=$3 raw at
  raw=$out/raw/$name.json
  aws pricing get-products --region "$REGION" --service-code "$service" --format-version aws_v1 \
    --filters "$filters" --output json --no-cli-pager > "$raw" || die "the query $name failed"
  at=$(date -u +%Y-%m-%dT%H:%M:%SZ)
  python3 -I -c '
import hashlib, json, shlex, sys
name, service, filters, raw, at, region = sys.argv[1:]
data = open(raw, "rb").read()
answer = json.loads(data)
if not isinstance(answer.get("PriceList"), list):
    sys.exit("fetch-aws.sh: the answer of %s has no PriceList" % name)
cmd = ["aws", "pricing", "get-products", "--region", region, "--service-code", service, "--format-version",
       "aws_v1", "--filters", filters, "--output", "json", "--no-cli-pager"]
print(json.dumps({"name": name, "service": service, "filters": json.loads(filters), "command": shlex.join(cmd),
                  "raw_file": "raw/%s.json" % name, "raw_sha256": hashlib.sha256(data).hexdigest(), "at": at,
                  "products": len(answer["PriceList"])}))
' "$name" "$service" "$filters" "$raw" "$at" "$REGION" >> "$out/queries.jsonl" || die "the answer of $name is not readable"
}

n=0
for it in $INSTANCES; do
  fetch "ec2-$it" AmazonEC2 "[$(tm instanceType "$it"),$(tm operatingSystem Linux),$(tm tenancy Shared),$(tm preInstalledSw NA),$(tm capacitystatus Used),$(tm location "$LOC")]"
  n=$((n + 1))
done
fetch ebs-gp3 AmazonEC2 "[$(tm productFamily Storage),$(tm volumeApiName gp3),$(tm usagetype EBS:VolumeUsage.gp3),$(tm location "$LOC")]"
fetch ebs-gp3-iops AmazonEC2 "[$(tm productFamily 'System Operation'),$(tm volumeApiName gp3),$(tm location "$LOC")]"
fetch ebs-gp3-throughput AmazonEC2 "[$(tm productFamily 'Provisioned Throughput'),$(tm volumeApiName gp3),$(tm location "$LOC")]"
fetch s3-standard-storage AmazonS3 "[$(tm usagetype TimedStorage-ByteHrs),$(tm location "$LOC")]"
fetch s3-requests-tier1 AmazonS3 "[$(tm usagetype Requests-Tier1),$(tm location "$LOC")]"
fetch s3-requests-tier2 AmazonS3 "[$(tm usagetype Requests-Tier2),$(tm location "$LOC")]"
finished=$(date -u +%Y-%m-%dT%H:%M:%SZ)

# ---------- 3: the prices; any missing or unclear price is exit 1 ----------
python3 -I - "$out" "$started" "$finished" "$cli_version" "$REGION" "$LOC" $INSTANCES <<'PY' || die "a price is missing or not clear (the lines above); aws-prices.json was not written"
import json, os, re, sys

out, started, finished, cli, region, loc = sys.argv[1:7]
instances = sys.argv[7:]
errors = []
queries = [json.loads(line) for line in open(os.path.join(out, "queries.jsonl"))]
byname = {q["name"]: q for q in queries}


def products(name):
    with open(os.path.join(out, byname[name]["raw_file"])) as f:
        raw = json.load(f)
    return [json.loads(p) if isinstance(p, str) else p for p in raw["PriceList"]]


def attrs(p):
    return (p.get("product") or {}).get("attributes") or {}


def ondemand(p):
    dims = []
    for offer in ((p.get("terms") or {}).get("OnDemand") or {}).values():
        dims.extend((offer.get("priceDimensions") or {}).values())
    return dims


def usd(d):
    return float(d["pricePerUnit"]["USD"])


def one(name, unit, pick=None):
    """The one on-demand price of `unit` in the answer of a query: (USD, dimension, product, note) or None."""
    prods = products(name)
    if not prods:
        errors.append("%s: no product matches the filters" % name)
        return None
    found = []
    for p in prods:
        a = attrs(p)
        if a.get("location") not in (None, loc) or a.get("regionCode") not in (None, region):
            errors.append("%s: a product of another place (%r, %r)" % (name, a.get("location"), a.get("regionCode")))
            return None
        dims = [d for d in ondemand(p) if d.get("unit") == unit and (pick is None or pick(d))]
        if len(dims) != 1:
            errors.append("%s: product %s has %d on-demand prices in %r (expected 1)" % (
                name, (p.get("product") or {}).get("sku"), len(dims), unit))
            return None
        try:
            found.append((usd(dims[0]), dims[0], p))
        except (KeyError, ValueError):
            errors.append("%s: a price that is not a USD number" % name)
            return None
    if len({f[0] for f in found}) != 1:
        errors.append("%s: %d products with different prices %s" % (name, len(found), sorted({f[0] for f in found})))
        return None
    note = "sku %s" % (found[0][2].get("product") or {}).get("sku")
    if len(found) > 1:
        note += "; %d products, all with this price" % len(found)
    return found[0][0], found[0][1], found[0][2], note


def num(x):
    return int(x) if float(x).is_integer() else x


ec2 = []
for it in instances:
    r = one("ec2-" + it, "Hrs")
    if r is None:
        continue
    price, _, p, note = r
    a = attrs(p)
    m = re.fullmatch(r"([0-9.,]+) GiB", a.get("memory", ""))
    if a.get("instanceType") != it or not m or not str(a.get("vcpu", "")).isdigit() or price <= 0:
        errors.append("ec2-%s: instanceType %r, vcpu %r, memory %r, price %r: not usable" % (
            it, a.get("instanceType"), a.get("vcpu"), a.get("memory"), price))
        continue
    storage = a.get("storage") or ""
    nvme = 0
    if storage != "EBS only":
        s = re.fullmatch(r"(\d+) x ([0-9.,]+) (?:GB )?NVMe SSD", storage)
        nvme = num(int(s.group(1)) * float(s.group(2).replace(",", ""))) if s else None
        if nvme is None:
            note += "; local storage %r not parsed (nvme_gb null)" % storage
    family = it.split(".")[0]
    ec2.append({"instance_type": it, "family": family, "vcpu": int(a["vcpu"]),
                "memory_gib": num(float(m.group(1).replace(",", ""))), "nvme_gb": nvme, "storage": storage,
                "burstable": family.startswith("t"), "usd_per_hour": price, "query": "ec2-" + it, "note": note})


def included(name, label):
    """Information only: the end of a free first range, or the start of the first priced one. (value, reason)."""
    prods = products(name)
    if not prods:
        return None, "the query %s found no product: the included %s is not in the source" % (name, label)
    dims = [d for p in prods for d in ondemand(p)]
    for d in dims:
        try:
            if d.get("beginRange") == "0" and usd(d) == 0 and d.get("endRange") not in (None, "Inf"):
                return num(float(d["endRange"])), None
        except (KeyError, ValueError):
            pass
    starts = []
    for d in dims:
        try:
            if usd(d) > 0 and float(d.get("beginRange", "0")) > 0:
                starts.append(float(d["beginRange"]))
        except (KeyError, ValueError):
            pass
    if starts:
        return num(min(starts)), None
    return None, "no free range in the answer of %s (raw/%s.json): the included %s is not in the source" % (
        name, name, label)


ebs = one("ebs-gp3", "GB-Mo")
iops, why_iops = included("ebs-gp3-iops", "IOPS")
mibps, why_mibps = included("ebs-gp3-throughput", "throughput")
s3s = one("s3-standard-storage", "GB-Mo", pick=lambda d: d.get("beginRange") == "0")
t1 = one("s3-requests-tier1", "Requests")
t2 = one("s3-requests-tier2", "Requests")
if s3s is not None and attrs(s3s[2]).get("volumeType") not in (None, "Standard"):
    errors.append("s3-standard-storage: volumeType %r, not Standard" % attrs(s3s[2]).get("volumeType"))

if not [e for e in ec2 if not e["burstable"]]:
    errors.append("no instance that is not burstable has a price")
for e in errors:
    print("fetch-aws.sh: " + e, file=sys.stderr)
if errors:
    sys.exit(1)

end = s3s[1].get("endRange")
why_null = {}
if iops is None:
    why_null["included_iops"] = why_iops
if mibps is None:
    why_null["included_mibps"] = why_mibps
doc = {
    "format": 1, "region": region, "location": loc, "fetched_at": started, "fetched_until": finished,
    "tool": "bench/launch-proof/prices/fetch-aws.sh", "aws_cli": cli, "caller": "not root (the ARN is not written)",
    "queries": queries,
    "ec2": ec2,
    "ebs_gp3": {"usd_per_gb_month": ebs[0], "included_iops": iops, "included_mibps": mibps, "why_null": why_null,
                "query": "ebs-gp3", "query_iops": "ebs-gp3-iops", "query_throughput": "ebs-gp3-throughput",
                "note": ebs[3]},
    "s3_standard": {"usd_per_gb_month": s3s[0],
                    "first_tier_end_gb": None if end in (None, "Inf") else num(float(end)),
                    "why_null": {} if end not in (None, "Inf") else {"first_tier_end_gb": "the first tier has no end"},
                    "query": "s3-standard-storage", "note": s3s[3]},
    "s3_requests": {"put_copy_post_list_usd_per_1000": t1[0] * 1000, "get_select_usd_per_1000": t2[0] * 1000,
                    "query_put": "s3-requests-tier1", "query_get": "s3-requests-tier2",
                    "note": "%s; %s" % (t1[3], t2[3])},
}
with open(os.path.join(out, "aws-prices.json"), "w") as f:
    json.dump(doc, f, indent=1)
    f.write("\n")
print("fetch-aws.sh: %d instances, EBS gp3 %s USD/GB-month, S3 %s USD/GB-month, PUT %s and GET %s USD per 1,000"
      % (len(ec2), ebs[0], s3s[0], t1[0] * 1000, t2[0] * 1000))
PY

# ---------- 4: the same check as cost.py ----------
python3 -I "$cost_py" --check-aws "$out/aws-prices.json" || die "cost.py --check-aws refused $out/aws-prices.json"
echo "fetch-aws.sh: OK: $n instance queries and 6 others; prices in $out/aws-prices.json, raw answers in $out/raw/"
