#!/usr/bin/env python3
# What Magpie costs to run, per company tier: the LAST row of the launch-proof campaign.
#
#   python3 -I bench/launch-proof/cost.py --inputs inputs.json --aws aws-prices.json \
#       --vendors bench/launch-proof/prices/vendors.json --out-md cost.md --out-json cost.json [--fixture-ok]
#   python3 -I bench/launch-proof/cost.py --check-aws aws-prices.json [--fixture-ok]
#       (checks an aws-prices.json only: the last step of prices/fetch-aws.sh)
#
# Exit 0: every required input is there and valid. Exit 1: an input is missing, invalid, or a fixture without
# --fixture-ok; one line per problem on stderr, and cost.md / cost.json are STILL written, with a FAIL header and
# MISSING cells. Exit 2: wrong arguments. Python 3 standard library only; run it with `python3 -I`.
#
# Rule 1 of AGENTS.md: every cell is "value (source: ...)", "value (derived: <formula with the numbers>)",
# "estimate", "not in the source: <reason>", "not measured" or "MISSING". Estimates are marked; no estimate is
# a measurement. Tiers, peaks and spans per trace are ESTIMATES of the tier research of 2026-12-05
# (scale-tiers-research.md, sections 2, 4, 5); vendor prices are copied from it into prices/vendors.json.
#
# ---------------------------------------------------------------------------------------------------------------
# Conventions (as the tier research): KB = 1,000 B, MB = 10^6 B, GB = 10^9 B (decimal), a 30-day month,
# 730 hours a month for instance prices. AWS lists instance memory in GiB (2^30 B): RAM needs are converted.
# AWS storage prices are "per GB-month"; GB here is 10^9 B, so if AWS counts 2^30 B the storage cells are
# about 7% high (an upper bound).
#
# Named parameters (assumptions, not measurements; each one is printed in the header of cost.md):
#   CPU_HEADROOM = 2.0     the instance has at least twice the CPU that the tier's peak needs
#   RAM_HEADROOM = 1.5     the instance has at least 1.5 x the measured peak memory
#   REWRITE_FACTOR = 2     disk to provision when the input has no measured peak disk: one full rewrite
#   A4 = 30                spans per trace (estimate A4 of the research), only for LangSmith and Langfuse
#   PICK_BURSTABLE = False burstable instances (t*) are listed but not picked: their CPU baseline is not in
#                          aws-prices.json
#
# ---------------------------------------------------------------------------------------------------------------
# inputs.json (written by the campaign's orchestrator from its result files). MB = 10^6 B. Every record has
# "source": "<file>#<json pointer>" of the campaign result it comes from. A 0 is refused where a measurement
# must be > 0: the template's zeros are placeholders, not results. Unknown fields are refused.
#   {"format": 1, "fixture": false (optional; true = a dry-run fixture),
#    "campaign_run": "<run id>",
#    "measured_on": {"machine": "Apple M5, 10 cores, 24 GB", "os": "macOS 26", "source": "<file>"},
#    "disk":    [{"data", "spans", "span_bytes", "live_bytes", "allocated_bytes", "raw_text_bytes" (>= 0 or
#                 null), "peak_disk_bytes" (null = not measured), "source"}],
#    "ingest":  [{"door" ("otlp-http" is used), "span_bytes", "durability" ("disk" is used), "best_spans_per_s",
#                 "server_cpu_us_per_span", "server_peak_mb", "source"}],
#    "sustained": [{"span_bytes", "rate", "durability", "pass", "server_cpu_cores", "server_peak_mb", "source"}]
#                 (optional: shown as information),
#    "memory":  [{"spans", "span_bytes", "what", "peak_mb", "source"}],
#    "queries": [{"spans", "span_bytes", "query", "p50_ms", "p99_ms", "under_ingest_spans_per_s" (0 or null =
#                 idle), "source"}],
#    "s3": {"writer": {"secs", "bucket_bytes", "uploaded_gb", "requests", "requests_per_hour",
#                      "requests_per_gb_uploaded"},
#           "reader": {"queries", "requests", "requests_per_query", "fetched_bytes", "fetched_bytes_per_query",
#                      "cold_first_query_ms"},
#           "source": "<file>"},
#    "ec2": null, or the EC2 deployment test (results/ec2-deploy-<date>/):
#           {"instance_type": "m7g.xlarge", "vcpu": 4, "memory_gib": 16, "source": "<file>",
#            "ingest": [records of the "ingest" shape above, measured on that instance]}}
# Request counts ("requests*") are the kinds of `wire` of crates/s3 (docs/S3.md): get, head, list, put,
# multipartParts, multipartCalls, deleteBatches, delete, other, and failed (a part of the others, not priced).
# Price classes, the same rule as scripts/s3-real-run.sh: PUT/COPY/POST/LIST price for put, multipartParts,
# multipartCalls, list, other; GET price for get, head; delete and deleteBatches are not billed (DELETE is free).
# requests_per_hour must equal requests x 3600 / secs, requests_per_gb_uploaded requests / uploaded_gb, and
# requests_per_query requests / queries (0.1% tolerance): a mismatch is an orchestrator bug and is refused.
#
# With "ec2": for the instance FAMILY of ec2.instance_type (m7g for m7g.xlarge), CPU us per span and the ingest
# peak memory come from ec2.ingest and the cells say "measured on <instance>"; every other family, and every
# cell without "ec2", says "extrapolated from the laptop" and why. ec2.instance_type must be in aws-prices.json
# with the same vCPU and memory, or the run fails.
#
# aws-prices.json: made by prices/fetch-aws.sh (its head comment has the exact shape); us-east-1, on-demand.
# vendors.json: prices/vendors.json (every price with vendor, plan, unit, per, price_usd, included,
# retention_days, link, read_date, warning; a null has its reason in why_null).
#
# ---------------------------------------------------------------------------------------------------------------
# REQUIRED inputs (REQUIRED below is the list the code and the tests use). Missing or invalid = exit 1:
#   inputs.file          inputs.json readable, JSON, format 1, not a refused fixture
#   inputs.campaign_run  a non-empty string
#   inputs.measured_on   machine, os, source
#   disk.1000, disk.25000, disk.50000
#                        a disk record with exactly that span_bytes (bytes per span are never moved from one
#                        span size to another: compression depends on the content), at any store size
#   ingest.otlp-http     at least one ingest record with door otlp-http and durability disk. A size with no
#                        record of its own takes the nearest larger measured size as it is (an upper bound:
#                        larger spans cost more CPU), else the largest smaller one scaled by bytes (assumption:
#                        CPU per span grows at most in proportion to its bytes); both cells say "derived"
#   memory               at least one record (same span size, else the nearest larger, else the largest smaller)
#   queries              at least one record (same rule)
#   s3.writer, s3.reader the measured S3 run, with request counts > 0 and consistent rates
#   aws.file             aws-prices.json readable, format 1, region us-east-1, fetched_at, every query with
#                        its exact command text and the sha256 of its raw answer, not a refused fixture
#   aws.ec2              at least one priced, not burstable instance with vcpu and memory_gib
#   aws.ebs_gp3          EBS gp3 USD per GB-month
#   aws.s3_storage       S3 Standard USD per GB-month (first price tier)
#   aws.s3_requests      S3 PUT/COPY/POST/LIST and GET/SELECT USD per 1,000 requests
#   vendors.file         vendors.json readable, format 1
#   vendors.<id>         each price id of VENDOR_PRICES below (a null price is allowed, with its reason)
# Optional: "sustained" (information), "ec2" (but when present it must be valid).
#
# ---------------------------------------------------------------------------------------------------------------
# Formulas, per tier (spans/day D, days held R, peak P spans/s) and span size S:
#   held spans H = D x R; raw GB = H x S / 1e9
#   measured store for S: the disk records of span size S at the smallest store size >= H, else at the largest
#     store size ("extrapolated"); of those, the largest allocated bytes per span (the worst case)
#   store GB, allocated A = H x allocated_bytes / spans / 1e9; live L = H x live_bytes / spans / 1e9
#   disk to provision = H x peak_disk_bytes / spans / 1e9 when measured, else A x REWRITE_FACTOR
#   RAM needed MB = max(memory peak at the store size >= H (else the largest: "extrapolated"), ingest server
#     peak); instance memory GiB = RAM MB x 1e6 x RAM_HEADROOM / 2^30
#   CPU cores = P x server CPU us per span / 1e6 x CPU_HEADROOM
#   instance = the cheapest instance of aws-prices.json (not burstable) with vCPU >= cores and memory >= GiB
#   local disk mode per month = instance USD/hour x 730 + disk to provision GB x EBS gp3 USD/GB-month
#   S3 mode per month = instance x 730 + L GB x S3 USD/GB-month + writer requests, the larger of
#     (a) requests_per_hour x 730 x price per request and
#     (b) requests_per_gb_uploaded x (D x 30 x L bytes per span / 1e9 x uploaded_gb / bucket GB) x price;
#     the instance of S3 mode is the one of local mode (CPU and RAM with S3 were not measured), and its local
#     disk (write log, cache) is not counted
#   S3 reader per 1,000 queries = sum of requests_per_query x price per 1,000 requests (no query count assumed)
#   query latency: the records at the store size >= H, else the largest ("extrapolated"); the worst p99
#   vendors (per month M = D x 30 spans; overages prorated, not rounded up to whole blocks):
#     Datadog   Pro (annual) base + max(0, M - included) / 10,000 x overage. Bills LLM spans only: every span is
#               counted here, an upper bound. Base retention 15 days; its longer retention price is not in the
#               source, so for longer tiers the cell is the 15-day price (a lower bound for that retention).
#     Langfuse  units U = M + M / A4 traces (scores and facet results not counted); graduated overage bands over
#               the included units; Core (90-day access); base fee not in the source (a lower bound)
#     LangSmith traces T = M / A4; max(0, T - included) / 1,000 x base + (R > 14 days: T / 1,000 x extended
#               upgrade, every trace); Plus seat fee not in the source
#     Braintrust Pro: processed GB G = M x S / 1e9 (assumption: processed bytes = span bytes);
#               max(0, G - included) x price + (R > 30: D x (R - 30) x S / 1e9 GB x longer-retention price)
#     Opik      Pro: max(0, M - included) / 100,000 x price + (R > 60: M / 100,000 x 400-day retention price)
#     Arize AX  Pro: max(0, M - included spans) x span price + max(0, G - included GB) x GB price; 30 days,
#               longer retention not in the source (enterprise, custom)
# ---------------------------------------------------------------------------------------------------------------

import argparse
import hashlib
import json
import math
import os
import re
import sys

FORMAT = 1
KB = 1_000
MB = 1_000_000
GB = 1_000_000_000
GIB = 2 ** 30
DAYS_PER_MONTH = 30
HOURS_PER_MONTH = 730
TABLE_SPAN_BYTES = (1_000, 25_000, 50_000)
CPU_HEADROOM = 2.0
RAM_HEADROOM = 1.5
REWRITE_FACTOR = 2
A4_SPANS_PER_TRACE = 30
PICK_BURSTABLE = False
REGION = "us-east-1"
TOLERANCE = 1e-3
DRY_LABEL = "DRY: FIXTURE INPUTS, NOT A RESULT"
ESTIMATES_LINE = "Estimates are marked; no estimate is a measurement."
RESEARCH = "tier research scale-tiers-research.md of 2026-12-05"

TIERS = (
    {"id": "small-team", "label": "Small team / first live feature", "spans_per_day": 10_000, "days": 30, "peak": 2},
    {"id": "startup", "label": "Startup in production", "spans_per_day": 100_000, "days": 30, "peak": 12},
    {"id": "scale-up", "label": "Busy scale-up application", "spans_per_day": 1_000_000, "days": 90, "peak": 120},
    {"id": "large", "label": "Large production AI workload", "spans_per_day": 10_000_000, "days": 90, "peak": 1_200},
)

S3_PUT_CLASS = ("put", "multipartParts", "multipartCalls", "list", "other")
S3_GET_CLASS = ("get", "head")
S3_FREE = ("delete", "deleteBatches")
S3_COUNT_ONLY = ("failed",)
S3_KINDS = S3_PUT_CLASS + S3_GET_CLASS + S3_FREE + S3_COUNT_ONLY

# Every vendor price the formulas read, with the keys its "included" must have when it is not null.
VENDOR_PRICES = {
    "datadog.llm.pro_annual": ("LLM spans/month",),
    "datadog.llm.overage_annual": (),
    "datadog.llm.longer_retention": (),
    "langfuse.core": ("units/month",),
    "langfuse.overage": (),
    "langsmith.plus": ("base traces/month",),
    "langsmith.base_trace": (),
    "langsmith.extended_upgrade": (),
    "braintrust.pro": ("GB processed/month",),
    "braintrust.pro.processed": (),
    "braintrust.pro.longer_retention": (),
    "opik.pro": ("spans/month",),
    "opik.pro.overage": (),
    "opik.retention_400": (),
    "arize.ax_pro": ("spans/month", "GB/month"),
    "arize.ax.span_overage": (),
    "arize.ax.gb_overage": (),
    "arize.ax.longer_retention": (),
}

REQUIRED = (
    ("inputs.file", "inputs.json: readable JSON, format 1, not a refused fixture", "every measured cell"),
    ("inputs.campaign_run", "inputs.json `campaign_run`: a non-empty string", "the header"),
    ("inputs.measured_on", "inputs.json `measured_on`: machine, os, source", "the header and every laptop cell"),
) + tuple(
    ("disk.%d" % s, "a `disk` record with span_bytes %d (spans, allocated_bytes, live_bytes > 0, data, source)" % s,
     "every tier at %s KB: bytes per span, store GB, disk to provision, EBS, S3 storage, monthly totals" % (s // KB))
    for s in TABLE_SPAN_BYTES
) + (
    ("ingest.otlp-http", "an `ingest` record with door otlp-http and durability disk (best_spans_per_s, "
     "server_cpu_us_per_span, server_peak_mb > 0, source)", "every tier and size: CPU, RAM, instance, monthly totals"),
    ("memory", "a `memory` record (spans, span_bytes, what, peak_mb > 0, source)",
     "every tier and size: RAM, instance, monthly totals"),
    ("queries", "a `queries` record (spans, span_bytes, query, p50_ms, p99_ms, source)",
     "every tier and size: query latency"),
    ("s3.writer", "`s3.writer` and `s3.source`: secs, bucket_bytes, uploaded_gb > 0, request counts > 0 with "
     "consistent rates", "every tier and size: S3 writer requests, S3 total"),
    ("s3.reader", "`s3.reader` and `s3.source`: queries > 0, request counts > 0 with consistent rates",
     "every tier and size: S3 reader cost per 1,000 queries"),
    ("aws.file", "aws-prices.json: readable JSON, format 1, region us-east-1, fetched_at, queries with command "
     "text and raw sha256, not a refused fixture", "every AWS price cell"),
    ("aws.ec2", "aws-prices.json `ec2`: at least one priced instance that is not burstable",
     "every tier and size: instance, monthly totals"),
    ("aws.ebs_gp3", "aws-prices.json `ebs_gp3.usd_per_gb_month`", "every tier and size: EBS, local total"),
    ("aws.s3_storage", "aws-prices.json `s3_standard.usd_per_gb_month`", "every tier and size: S3 storage, S3 total"),
    ("aws.s3_requests", "aws-prices.json `s3_requests` PUT/COPY/POST/LIST and GET/SELECT per 1,000",
     "every tier and size: S3 requests, S3 total, reader cost"),
    ("vendors.file", "vendors.json: readable JSON, format 1", "every vendor cell"),
) + tuple(
    ("vendors." + pid, "vendors.json price `%s` with its fields (a null with its reason)" % pid,
     "the %s cell of every tier" % pid.split(".")[0])
    for pid in VENDOR_PRICES
)
REQUIRED_IDS = tuple(r[0] for r in REQUIRED)
_REQ = {r[0]: r for r in REQUIRED}
FILE_CHILDREN = {
    "inputs.file": tuple(i for i in REQUIRED_IDS if i.split(".")[0] in ("inputs", "disk", "ingest", "memory",
                                                                          "queries", "s3") and i != "inputs.file"),
    "aws.file": tuple(i for i in REQUIRED_IDS if i.startswith("aws.") and i != "aws.file"),
    "vendors.file": tuple(i for i in REQUIRED_IDS if i.startswith("vendors.") and i != "vendors.file"),
}

DISK = {"data": "str", "spans": "posint", "span_bytes": "posint", "live_bytes": "pos", "allocated_bytes": "pos",
        "raw_text_bytes": "nonneg|null", "peak_disk_bytes": "pos|null", "source": "str"}
INGEST = {"door": "str", "span_bytes": "posint", "durability": "str", "best_spans_per_s": "pos",
          "server_cpu_us_per_span": "pos", "server_peak_mb": "pos", "source": "str"}
SUSTAINED = {"span_bytes": "posint", "rate": "pos", "durability": "str", "pass": "bool",
             "server_cpu_cores": "nonneg", "server_peak_mb": "nonneg", "source": "str"}
MEMORY = {"spans": "posint", "span_bytes": "posint", "what": "str", "peak_mb": "pos", "source": "str"}
QUERY = {"spans": "posint", "span_bytes": "posint", "query": "str", "p50_ms": "nonneg", "p99_ms": "nonneg",
         "under_ingest_spans_per_s": "nonneg|null", "source": "str"}
WRITER = {"secs": "pos", "bucket_bytes": "pos", "uploaded_gb": "pos", "requests": "kinds",
          "requests_per_hour": "kinds", "requests_per_gb_uploaded": "kinds"}
READER = {"queries": "posint", "requests": "kinds", "requests_per_query": "kinds", "fetched_bytes": "nonneg",
          "fetched_bytes_per_query": "nonneg", "cold_first_query_ms": "nonneg"}
EC2_IN = {"instance_type": "str", "vcpu": "posint", "memory_gib": "pos", "source": "str", "ingest": "list"}
AWS_EC2 = {"instance_type": "str", "family": "str", "vcpu": "posint", "memory_gib": "pos", "nvme_gb": "nonneg|null",
           "storage": "str", "burstable": "bool", "usd_per_hour": "pos", "query": "str"}
AWS_QUERY = {"name": "str", "command": "str", "raw_file": "str", "raw_sha256": "str"}
VENDOR = {"id": "str", "vendor": "str", "product": "str", "plan": "str", "unit": "str", "per": "pos|null",
          "price_usd": "nonneg|null", "included": "dict|null", "retention_days": "posint|null", "link": "list",
          "source_ids": "list", "read_date": "str", "warning": "str", "why_null": "dict"}
OPTIONAL = {"note"}


class Missing(Exception):
    def __init__(self, *ids):
        super().__init__(", ".join(ids))
        self.ids = ids


# ----------------------------------------------------------------------------------------------- formatting
def fnum(x, sig=4):
    """A number for a formula or a cell: whole numbers with commas, others with about `sig` digits."""
    if x is None:
        return "null"
    if x == 0:
        return "0"
    if float(x).is_integer() and abs(x) < 1e15:
        return "{:,}".format(int(x))
    ax = abs(x)
    if ax >= 1000:
        s = "{:,.1f}".format(x)
    elif ax >= 1:
        s = "{:,.3f}".format(x)
    else:
        s = "{:.{}f}".format(x, max(0, -int(math.floor(math.log10(ax))) + sig - 1))
    if "." in s:
        s = s.rstrip("0").rstrip(".")
    return s


def fusd(x):
    if x is None:
        return "null"
    return "${:,.2f}".format(x) if abs(x) >= 1 else "$" + fnum(x)


def r9(x):
    return None if x is None else round(x, 9)


def cell(value, text, kind, formula=None, sources=(), flags=(), unit=None):
    return {"value": value, "unit": unit, "kind": kind, "text": text, "formula": formula,
            "sources": [s for s in sources if s], "flags": [f for f in flags if f]}


def render(c, dry):
    k = c["kind"]
    if k == "missing":
        s = "MISSING (needs: %s)" % ", ".join(c["needs"])
    elif k == "not_in_source":
        s = "not in the source: %s" % c["text"]
    elif k == "not_measured":
        s = "not measured: %s" % c["text"]
    else:
        inner = []
        if k == "source":
            inner.append("source: " + "; ".join(c["sources"]))
        elif k == "estimate":
            inner.append("estimate: " + c["formula"])
        elif k == "derived":
            inner.append("derived: " + c["formula"])
            if c["sources"]:
                inner.append("source: " + "; ".join(c["sources"]))
        s = "%s (%s)" % (c["text"], "; ".join(inner))
    if c["flags"]:
        s += " [" + "; ".join(c["flags"]) + "]"
    return ("DRY: " + s) if dry else s


# ----------------------------------------------------------------------------------------------- validation
def bad_value(v, kind):
    nullable = kind.endswith("|null")
    k = kind[:-5] if nullable else kind
    if v is None:
        return None if nullable else "is missing or null"
    if k == "str":
        return None if isinstance(v, str) and v.strip() else "must be a non-empty string"
    if k == "bool":
        return None if isinstance(v, bool) else "must be true or false"
    if k == "dict":
        return None if isinstance(v, dict) else "must be an object"
    if k == "list":
        return None if isinstance(v, list) else "must be a list"
    if k == "kinds":
        if not isinstance(v, dict) or not v:
            return "must be a non-empty object of request kinds"
        for kk, vv in v.items():
            if kk not in S3_KINDS:
                return "has an unknown request kind %r (known: %s)" % (kk, ", ".join(S3_KINDS))
            if bad_value(vv, "nonneg"):
                return "kind %r must be a number >= 0" % kk
        return None
    if isinstance(v, bool) or not isinstance(v, (int, float)) or not math.isfinite(v):
        return "must be a number"
    if k == "posint":
        return None if isinstance(v, int) and v > 0 else "must be a whole number > 0"
    if k == "pos":
        return None if v > 0 else "must be > 0 (a 0 is a placeholder, not a measurement)"
    if k == "nonneg":
        return None if v >= 0 else "must be >= 0"
    raise ValueError(kind)


def record_problems(rec, schema, where, optional=OPTIONAL):
    if not isinstance(rec, dict):
        return ["%s must be an object" % where]
    out = []
    for f, kind in schema.items():
        if f not in rec:
            out.append("%s.%s is missing" % (where, f))
            continue
        why = bad_value(rec[f], kind)
        if why:
            out.append("%s.%s %s" % (where, f, why))
    for f in rec:
        if f not in schema and f not in optional:
            out.append("%s has an unknown field %r" % (where, f))
    return out


def close(a, b):
    return abs(a - b) <= TOLERANCE * max(abs(a), abs(b)) + 1e-9


def priced_total(kinds):
    return sum(v for k, v in kinds.items() if k in S3_PUT_CLASS + S3_GET_CLASS)


class Ctx:
    def __init__(self, fixture_ok):
        self.fixture_ok = fixture_ok
        self.problems = []
        self.missing = {}
        self.roots = {}
        self.fixtures = []
        self.files = {}
        self.inputs = None
        self.aws = None
        self.vendors = None
        self.ec2 = None
        self.instances = []

    def problem(self, line):
        self.problems.append(line)

    def miss(self, rid, why, quiet=False, root=None):
        if rid in self.missing:
            return
        self.missing[rid] = why
        if root:
            self.roots[rid] = root
        if not quiet:
            _, what, needed = _REQ[rid]
            self.problem("MISSING %s: %s (%s; needed by: %s)" % (rid, why, what, needed))
        for child in FILE_CHILDREN.get(rid, ()):
            self.miss(child, "%s is not usable" % rid, quiet=True, root=rid)

    def need(self, *ids):
        """Raises Missing with the root cause of every id that is missing (the file, when a file is missing)."""
        gone = []
        for i in ids:
            if i in self.missing:
                r = self.roots.get(i, i)
                if r not in gone:
                    gone.append(r)
        if gone:
            raise Missing(*gone)


def load_file(ctx, path, label, rid):
    try:
        with open(path, "rb") as f:
            raw = f.read()
    except OSError as e:
        ctx.miss(rid, "cannot read %s (%s): %s" % (label, path, e.strerror or e))
        return None
    ctx.files[label] = {"path": path, "sha256": hashlib.sha256(raw).hexdigest()}
    try:
        data = json.loads(raw)
    except ValueError as e:
        ctx.miss(rid, "%s is not JSON: %s" % (label, e))
        return None
    if not isinstance(data, dict):
        ctx.miss(rid, "%s is not a JSON object" % label)
        return None
    if data.get("format") != FORMAT:
        ctx.miss(rid, "%s has format %r, this tool reads format %d" % (label, data.get("format"), FORMAT))
        return None
    fx = data.get("fixture", False)
    if not isinstance(fx, bool):
        ctx.miss(rid, "%s `fixture` must be true or false" % label)
        return None
    if fx and not ctx.fixture_ok:
        ctx.problem("REFUSED %s: it is a fixture (\"fixture\": true), not a result; give --fixture-ok for a dry "
                    "run" % label)
        ctx.miss(rid, "%s refused (a fixture)" % label, quiet=True)
        return None
    if fx:
        ctx.fixtures.append(label)
    return data


def valid_records(ctx, data, key, schema, where):
    recs = data.get(key)
    if recs is None:
        return None
    if not isinstance(recs, list):
        ctx.problem("INVALID %s.%s must be a list" % (where, key))
        return []
    out = []
    for i, r in enumerate(recs):
        probs = record_problems(r, schema, "%s.%s[%d]" % (where, key, i))
        for p in probs:
            ctx.problem("INVALID " + p)
        if not probs:
            r = dict(r)
            r["_ptr"] = "/%s/%d" % (key, i)
            out.append(r)
    return out


def load_inputs(ctx, path):
    data = load_file(ctx, path, "inputs.json", "inputs.file")
    if data is None:
        return
    known = {"format", "fixture", "campaign_run", "measured_on", "disk", "ingest", "sustained", "memory",
             "queries", "s3", "ec2", "note"}
    for k in data:
        if k not in known:
            ctx.problem("INVALID inputs.json has an unknown field %r" % k)
    inp = {}
    if bad_value(data.get("campaign_run"), "str"):
        ctx.miss("inputs.campaign_run", "`campaign_run` is missing or empty")
    else:
        inp["campaign_run"] = data["campaign_run"]
    mo = data.get("measured_on")
    probs = record_problems(mo, {"machine": "str", "os": "str", "source": "str"}, "inputs.measured_on") \
        if mo is not None else ["`measured_on` is missing"]
    if probs:
        ctx.miss("inputs.measured_on", "; ".join(probs))
    else:
        inp["measured_on"] = mo

    disk = []
    for r in valid_records(ctx, data, "disk", DISK, "inputs") or ():
        if r["peak_disk_bytes"] is not None and r["peak_disk_bytes"] < r["allocated_bytes"]:
            ctx.problem("INVALID inputs.json#%s: peak_disk_bytes %s is below allocated_bytes %s"
                        % (r["_ptr"], fnum(r["peak_disk_bytes"]), fnum(r["allocated_bytes"])))
        else:
            disk.append(r)
    for s in TABLE_SPAN_BYTES:
        if not any(r["span_bytes"] == s for r in disk):
            ctx.miss("disk.%d" % s, "no valid disk record with span_bytes %d" % s)
    inp["disk"] = disk

    ingest = valid_records(ctx, data, "ingest", INGEST, "inputs") or []
    inp["ingest"] = ingest
    if not [r for r in ingest if r["door"] == "otlp-http" and r["durability"] == "disk"]:
        ctx.miss("ingest.otlp-http", "no valid ingest record with door otlp-http and durability disk")

    inp["sustained"] = valid_records(ctx, data, "sustained", SUSTAINED, "inputs") or []

    mem = valid_records(ctx, data, "memory", MEMORY, "inputs") or []
    inp["memory"] = mem
    if not mem:
        ctx.miss("memory", "no valid memory record")

    qs = []
    for r in valid_records(ctx, data, "queries", QUERY, "inputs") or ():
        if r["p99_ms"] < r["p50_ms"]:
            ctx.problem("INVALID inputs.json#%s: p99_ms is below p50_ms" % r["_ptr"])
        else:
            qs.append(r)
    inp["queries"] = qs
    if not qs:
        ctx.miss("queries", "no valid queries record")

    s3 = data.get("s3")
    if not isinstance(s3, dict):
        ctx.miss("s3.writer", "`s3` is missing or not an object")
        ctx.miss("s3.reader", "`s3` is missing or not an object")
    else:
        for k in s3:
            if k not in ("writer", "reader", "source", "note"):
                ctx.problem("INVALID inputs.s3 has an unknown field %r" % k)
        src_bad = bad_value(s3.get("source"), "str")
        for part, schema in (("writer", WRITER), ("reader", READER)):
            rid = "s3." + part
            rec = s3.get(part)
            if rec is None:
                ctx.miss(rid, "`s3.%s` is missing" % part)
                continue
            probs = record_problems(rec, schema, "inputs.s3." + part)
            if src_bad:
                probs.append("inputs.s3.source %s" % src_bad)
            if not probs:
                probs = s3_consistency(rec, part)
            if probs:
                for p in probs:
                    ctx.problem("INVALID " + p)
                ctx.miss(rid, "`s3.%s` is not valid" % part)
            else:
                inp["s3_" + part] = rec
        if not src_bad:
            inp["s3_source"] = s3["source"]

    ec2 = data.get("ec2")
    inp["ec2_raw"] = ec2
    ctx.inputs = inp


def s3_consistency(rec, part):
    out = []
    if part == "writer":
        if priced_total(rec["requests"]) <= 0:
            out.append("inputs.s3.writer.requests: no priced request was counted (a placeholder?)")
        checks = (("requests_per_hour", 3600 / rec["secs"]), ("requests_per_gb_uploaded", 1 / rec["uploaded_gb"]))
    else:
        if priced_total(rec["requests"]) <= 0:
            out.append("inputs.s3.reader.requests: no priced request was counted (a placeholder?)")
        checks = (("requests_per_query", 1 / rec["queries"]),)
        if not close(rec["fetched_bytes_per_query"], rec["fetched_bytes"] / rec["queries"]):
            out.append("inputs.s3.reader.fetched_bytes_per_query is not fetched_bytes / queries")
    for key, factor in checks:
        if set(rec[key]) != set(rec["requests"]):
            out.append("inputs.s3.%s.%s has other kinds than requests" % (part, key))
            continue
        for k, n in rec["requests"].items():
            if not close(rec[key][k], n * factor):
                out.append("inputs.s3.%s.%s[%s] = %s does not match requests (%s) x %s"
                           % (part, key, k, fnum(rec[key][k]), fnum(n), fnum(factor)))
    return out


def load_aws(ctx, path):
    data = load_file(ctx, path, "aws-prices.json", "aws.file")
    if data is None:
        return
    probs = []
    if data.get("region") != REGION:
        probs.append("region is %r, not %r" % (data.get("region"), REGION))
    if bad_value(data.get("fetched_at"), "str"):
        probs.append("fetched_at is missing")
    qs = data.get("queries")
    names = set()
    if not isinstance(qs, list) or not qs:
        probs.append("queries must be a non-empty list")
    else:
        for i, q in enumerate(qs):
            p = record_problems(q, AWS_QUERY, "queries[%d]" % i, optional=OPTIONAL | {"service", "filters", "at",
                                                                                      "products"})
            if not p and not re.fullmatch(r"[0-9a-f]{64}", q["raw_sha256"]):
                p.append("queries[%d].raw_sha256 is not a sha256 in hex" % i)
            if not p and q["name"] in names:
                p.append("queries[%d].name %r twice" % (i, q["name"]))
            probs += p
            if not p:
                names.add(q["name"])
    if probs:
        ctx.miss("aws.file", "aws-prices.json: " + "; ".join(probs))
        return
    aws = {"fetched_at": data["fetched_at"], "location": data.get("location")}

    inst = valid_records(ctx, data, "ec2", AWS_EC2, "aws-prices.json")
    seen = {}
    usable = []
    for e in inst or ():
        why_bad = None
        if e["family"] != e["instance_type"].split(".")[0]:
            why_bad = "family %r is not the prefix of %r" % (e["family"], e["instance_type"])
        elif e["burstable"] != e["family"].startswith("t"):
            why_bad = "burstable must be true exactly for the t families"
        elif e["query"] not in names:
            why_bad = "query %r is not in queries" % e["query"]
        elif e["instance_type"] in seen:
            why_bad = "%s is listed twice" % e["instance_type"]
        if why_bad:
            ctx.problem("INVALID aws-prices.json#%s: %s" % (e["_ptr"], why_bad))
            continue
        seen[e["instance_type"]] = e
        if PICK_BURSTABLE or not e["burstable"]:
            usable.append(e)
    aws["ec2_all"] = seen
    if not usable:
        ctx.miss("aws.ec2", "no valid instance that is not burstable in aws-prices.json")
    ctx.instances = usable

    def section(key, rid, schema, query_keys):
        sec = data.get(key)
        if sec is None:
            ctx.miss(rid, "`%s` is missing" % key)
            return None
        p = record_problems(sec, schema, "aws-prices.json " + key,
                            optional=OPTIONAL | {"query_iops", "query_throughput"})
        if not p:
            for f, kind in schema.items():
                if kind.endswith("|null") and sec[f] is None and not (
                        isinstance(sec.get("why_null"), dict) and sec["why_null"].get(f)):
                    p.append("aws-prices.json %s.%s is null without a reason in why_null" % (key, f))
            for qk in query_keys:
                if sec.get(qk) not in names:
                    p.append("aws-prices.json %s.%s does not name a query" % (key, qk))
        if p:
            for x in p:
                ctx.problem("INVALID " + x)
            ctx.miss(rid, "`%s` is not valid" % key)
            return None
        return sec

    aws["ebs_gp3"] = section("ebs_gp3", "aws.ebs_gp3", {"usd_per_gb_month": "pos", "included_iops": "pos|null",
                                                        "included_mibps": "pos|null", "why_null": "dict",
                                                        "query": "str"}, ("query",))
    aws["s3_standard"] = section("s3_standard", "aws.s3_storage", {"usd_per_gb_month": "pos",
                                                                   "first_tier_end_gb": "pos|null",
                                                                   "why_null": "dict", "query": "str"}, ("query",))
    aws["s3_requests"] = section("s3_requests", "aws.s3_requests", {"put_copy_post_list_usd_per_1000": "pos",
                                                                    "get_select_usd_per_1000": "pos",
                                                                    "query_put": "str", "query_get": "str"},
                                 ("query_put", "query_get"))
    known = {"format", "fixture", "region", "location", "fetched_at", "fetched_until", "tool", "aws_cli", "caller",
             "queries", "ec2", "ebs_gp3", "s3_standard", "s3_requests", "note"}
    for k in data:
        if k not in known:
            ctx.problem("INVALID aws-prices.json has an unknown field %r" % k)
    ctx.aws = aws


def load_vendors(ctx, path):
    data = load_file(ctx, path, "vendors.json", "vendors.file")
    if data is None:
        return
    if not isinstance(data.get("prices"), list):
        ctx.miss("vendors.file", "vendors.json `prices` must be a list")
        return
    for f in ("read_date", "source"):
        if bad_value(data.get(f), "str"):
            ctx.miss("vendors.file", "vendors.json `%s` is missing" % f)
            return
    byid = {}
    for i, e in enumerate(data["prices"]):
        where = "vendors.json prices[%d]" % i
        p = record_problems(e, VENDOR, where, optional=OPTIONAL | {"bands"})
        if not p:
            for f in ("per", "price_usd", "included", "retention_days"):
                if e[f] is None and not (isinstance(e["why_null"].get(f), str) and e["why_null"][f].strip()):
                    p.append("%s (%s).%s is null without a reason in why_null" % (where, e["id"], f))
            if not e["link"] or not all(isinstance(u, str) and u.startswith("https://") for u in e["link"]):
                p.append("%s (%s).link must be a non-empty list of https links" % (where, e["id"]))
            if e["included"] is not None:
                for k in VENDOR_PRICES.get(e["id"], ()):
                    if bad_value(e["included"].get(k), "nonneg"):
                        p.append("%s (%s).included needs %r" % (where, e["id"], k))
            if "bands" in e:
                p += band_problems(e, where)
            if e["id"] == "langfuse.overage" and "bands" not in e:
                p.append("%s (langfuse.overage) needs bands" % where)
            if e["id"] in byid:
                p.append("%s: id %r twice" % (where, e["id"]))
        for x in p:
            ctx.problem("INVALID " + x)
        if not p:
            byid[e["id"]] = e
    for pid in VENDOR_PRICES:
        if pid not in byid:
            ctx.miss("vendors." + pid, "no valid price %r in vendors.json" % pid)
    ctx.vendors = {"read_date": data["read_date"], "source": data["source"], "prices": byid}


def band_problems(e, where):
    b = e["bands"]
    if not isinstance(b, list) or not b or e["per"] is None:
        return ["%s (%s).bands must be a non-empty list, with per" % (where, e["id"])]
    last = 0
    for j, x in enumerate(b):
        if not isinstance(x, dict) or bad_value(x.get("price_usd"), "nonneg") or (
                x.get("up_to") is not None and (bad_value(x.get("up_to"), "posint") or x["up_to"] <= last)):
            return ["%s (%s).bands[%d] needs price_usd and a rising up_to" % (where, e["id"], j)]
        if x.get("up_to") is None and j != len(b) - 1:
            return ["%s (%s).bands: only the last band may have no up_to" % (where, e["id"])]
        last = x.get("up_to") or last
    if b[-1].get("up_to") is not None:
        return ["%s (%s).bands: the last band must have no up_to" % (where, e["id"])]
    return []


def check_ec2(ctx):
    raw = ctx.inputs.get("ec2_raw") if ctx.inputs else None
    if raw is None:
        return
    probs = record_problems(raw, EC2_IN, "inputs.ec2")
    recs = []
    if not probs:
        for i, r in enumerate(raw["ingest"]):
            p = record_problems(r, INGEST, "inputs.ec2.ingest[%d]" % i)
            probs += p
            if not p:
                r = dict(r)
                r["_ptr"] = "/ec2/ingest/%d" % i
                recs.append(r)
        if not [r for r in recs if r["door"] == "otlp-http" and r["durability"] == "disk"]:
            probs.append("inputs.ec2.ingest has no otlp-http record with durability disk")
    if not probs and ctx.aws is not None:
        e = ctx.aws["ec2_all"].get(raw["instance_type"])
        if e is None:
            probs.append("inputs.ec2.instance_type %r has no price in aws-prices.json" % raw["instance_type"])
        elif e["vcpu"] != raw["vcpu"] or not close(e["memory_gib"], raw["memory_gib"]):
            probs.append("inputs.ec2: %s has %s vCPU and %s GiB in aws-prices.json, not %s and %s"
                         % (raw["instance_type"], e["vcpu"], fnum(e["memory_gib"]), raw["vcpu"],
                            fnum(raw["memory_gib"])))
    if probs:
        for p in probs:
            ctx.problem("INVALID " + p)
        return
    ec2 = dict(raw)
    ec2["ingest"] = recs
    ec2["family"] = raw["instance_type"].split(".")[0]
    ctx.ec2 = ec2


# ----------------------------------------------------------------------------------------------- picks
def pick_store_size(sizes, held):
    above = [n for n in sizes if n >= held]
    if above:
        return min(above), False
    return max(sizes), True


def pick_span_size(sizes, s):
    if s in sizes:
        return s, "exact"
    above = [b for b in sizes if b > s]
    if above:
        return min(above), "above"
    return max(sizes), "below"


def extrap_flag(held, n, what):
    return ("extrapolated: the tier holds %s spans, the largest measured %s has %s (%s x)"
            % (fnum(held), what, fnum(n), fnum(held / n, 3)))


def src(r):
    return r["source"]


def held_of(t):
    return t["spans_per_day"] * t["days"]


def disk_pick(ctx, s, held):
    ctx.need("disk.%d" % s)
    recs = [r for r in ctx.inputs["disk"] if r["span_bytes"] == s]
    n, extrap = pick_store_size({r["spans"] for r in recs}, held)
    at = [r for r in recs if r["spans"] == n]
    worst = max(at, key=lambda r: (r["allocated_bytes"] / r["spans"], r["live_bytes"] / r["spans"]))
    return worst, extrap


def ingest_pick(records, s):
    recs = [r for r in records if r["door"] == "otlp-http" and r["durability"] == "disk"]
    m, how = pick_span_size({r["span_bytes"] for r in recs}, s)
    at = [r for r in recs if r["span_bytes"] == m]
    worst = max(at, key=lambda r: (r["server_cpu_us_per_span"], r["server_peak_mb"]))
    cpu = worst["server_cpu_us_per_span"]
    if how == "exact":
        note = None
        cpu_f = fnum(cpu)
    elif how == "above":
        note = ("measured at %s B spans, used for %s B (larger spans: an upper bound)" % (fnum(m), fnum(s)))
        cpu_f = fnum(cpu)
    else:
        cpu = cpu * s / m
        note = ("measured at %s B spans, scaled to %s B by bytes (assumption: CPU per span grows at most in "
                "proportion to its bytes)" % (fnum(m), fnum(s)))
        cpu_f = "%s x %s / %s" % (fnum(worst["server_cpu_us_per_span"]), fnum(s), fnum(m))
    return {"rec": worst, "m": m, "how": how, "cpu_us": cpu, "cpu_f": cpu_f, "peak_mb": worst["server_peak_mb"],
            "note": note}


def size_note(m, how, s):
    if how == "exact":
        return None
    return "measured at %s B spans, used for %s B (%s)" % (
        fnum(m), fnum(s), "the nearest larger size" if how == "above" else "the largest smaller size")


def memory_pick(ctx, s, held):
    ctx.need("memory")
    recs = ctx.inputs["memory"]
    m, how = pick_span_size({r["span_bytes"] for r in recs}, s)
    at_m = [r for r in recs if r["span_bytes"] == m]
    n, extrap = pick_store_size({r["spans"] for r in at_m}, held)
    at = [r for r in at_m if r["spans"] == n]
    worst = max(at, key=lambda r: r["peak_mb"])
    return {"rec": worst, "m": m, "how": how, "n": n, "extrap": extrap}


def basis(t, mem, ing, where):
    cores = t["peak"] * ing["cpu_us"] / 1e6 * CPU_HEADROOM
    ram_mb = max(mem["rec"]["peak_mb"], ing["peak_mb"])
    ram_gib = ram_mb * MB * RAM_HEADROOM / GIB
    return {"cores": cores, "ram_mb": ram_mb, "ram_gib": ram_gib, "ing": ing, "mem": mem, "where": where}


def sizing(ctx, t, s):
    held = held_of(t)
    ctx.need("ingest.otlp-http", "memory", "inputs.measured_on")
    mem = memory_pick(ctx, s, held)
    bases = {"laptop": basis(t, mem, ingest_pick(ctx.inputs["ingest"], s), "laptop")}
    if ctx.ec2:
        bases["ec2"] = basis(t, mem, ingest_pick(ctx.ec2["ingest"], s), "ec2")
    if "aws.ec2" in ctx.missing:   # the needs of RAM and CPU are still known; the pick is not
        return {"pick": None, "basis": bases["laptop"], "bases": bases}
    best = None
    for e in ctx.instances:
        b = bases["ec2"] if ctx.ec2 and e["family"] == ctx.ec2["family"] else bases["laptop"]
        if e["vcpu"] >= b["cores"] and e["memory_gib"] >= b["ram_gib"]:
            key = (e["usd_per_hour"], e["vcpu"], e["memory_gib"], e["instance_type"])
            if best is None or key < best[0]:
                best = (key, e, b)
    if best is None:
        return {"pick": None, "basis": bases["laptop"], "bases": bases}
    return {"pick": best[1], "basis": best[2], "bases": bases}


def where_flag(ctx, b):
    if b["where"] == "ec2":
        return "measured on %s (ec2 input: %s); the store's RAM part is from the laptop" % (
            ctx.ec2["instance_type"], ctx.ec2["source"])
    mo = ctx.inputs.get("measured_on", {})
    why = ("no EC2 measurement in the inputs" if not ctx.ec2 else
           "the EC2 test ran on %s, another family" % ctx.ec2["instance_type"])
    return ("extrapolated from the laptop (%s): %s; a laptop core is not an EC2 vCPU"
            % (mo.get("machine", "machine not given"), why))


def sizing_flags(ctx, b, s, held, cpu=True, ram=True):
    """The flags of every cell that rests on the sizing: where it was measured, other sizes, extrapolation."""
    mem, ing = b["mem"], b["ing"]
    out = [where_flag(ctx, b)]
    if cpu:
        out.append(ing["note"])
    if ram:
        out.append(size_note(mem["m"], mem["how"], s) and "memory " + size_note(mem["m"], mem["how"], s))
        if mem["extrap"]:
            out.append(extrap_flag(held, mem["n"], "memory measurement at this size") +
                       "; the measured value is used, not scaled: the real need can be higher")
    return out


def aws_src(ctx, ptr):
    return "aws-prices.json#%s (fetched %s)" % (ptr, ctx.aws["fetched_at"])


def instance_ptr(ctx, e):
    return aws_src(ctx, e["_ptr"] + " " + e["instance_type"])


# ----------------------------------------------------------------------------------------------- the rows
def rows_for(ctx, t):
    """[(row id, label, {span_bytes: cell})] for one tier."""
    rows = []

    def add(rid, label, fn):
        cells = {}
        for s in TABLE_SPAN_BYTES:
            try:
                cells[s] = fn(s)
            except Missing as e:
                c = cell(None, "MISSING", "missing")
                c["needs"] = list(e.ids)
                cells[s] = c
        rows.append((rid, label, cells))

    D, R, P = t["spans_per_day"], t["days"], t["peak"]
    H = held_of(t)
    est = "%s, section 2" % RESEARCH

    add("held_spans", "Spans held", lambda s: cell(
        H, fnum(H) + " spans", "derived", "%s spans/day x %s days (both estimates of the %s)" % (fnum(D), R, est),
        unit="spans"))
    add("raw_gb", "Raw span bytes held, GB", lambda s: cell(
        r9(H * s / GB), fnum(H * s / GB) + " GB", "derived", "%s spans x %s B / 1e9" % (fnum(H), fnum(s)), unit="GB"))

    def bytes_per_span(s):
        d, ex = disk_pick(ctx, s, H)
        a, l_ = d["allocated_bytes"] / d["spans"], d["live_bytes"] / d["spans"]
        return cell({"A": r9(a), "L": r9(l_)}, "A %s B, L %s B per span" % (fnum(a), fnum(l_)), "derived",
                    "A %s B / %s spans, L %s B / %s spans; measured store %r of %s spans at %s B"
                    % (fnum(d["allocated_bytes"]), fnum(d["spans"]), fnum(d["live_bytes"]), fnum(d["spans"]),
                       d["data"], fnum(d["spans"]), fnum(s)),
                    [src(d)], [extrap_flag(H, d["spans"], "store at this size") if ex else None], unit="B/span")
    add("bytes_per_span", "Measured bytes per span (A allocated, L live)", bytes_per_span)

    def store(s, which):
        d, ex = disk_pick(ctx, s, H)
        b = d["allocated_bytes"] if which == "A" else d["live_bytes"]
        v = H * b / (d["spans"] * GB)
        return cell(r9(v), "%s GB" % fnum(v), "derived", "%s held x %s B / %s spans / 1e9 (%s of %r)"
                    % (fnum(H), fnum(b), fnum(d["spans"]), which, d["data"]), [src(d)],
                    [extrap_flag(H, d["spans"], "store at this size") if ex else None], unit="GB")
    add("store_gb_a", "Store, allocated (A), GB", lambda s: store(s, "A"))
    add("store_gb_l", "Store, live (L), GB", lambda s: store(s, "L"))

    def disk_gb(s):
        d, ex = disk_pick(ctx, s, H)
        fl = [extrap_flag(H, d["spans"], "store at this size") if ex else None]
        if d["peak_disk_bytes"] is not None:
            v = H * d["peak_disk_bytes"] / (d["spans"] * GB)
            return cell(r9(v), "%s GB" % fnum(v), "derived", "%s held x measured peak disk %s B / %s spans / 1e9"
                        % (fnum(H), fnum(d["peak_disk_bytes"]), fnum(d["spans"])), [src(d)], fl, unit="GB")
        a = H * d["allocated_bytes"] / (d["spans"] * GB)
        v = a * REWRITE_FACTOR
        return cell(r9(v), "%s GB" % fnum(v), "derived", "store A %s GB x %d; assumption: one full rewrite (the "
                    "input has no measured peak disk)" % (fnum(a), REWRITE_FACTOR), [src(d)], fl, unit="GB")
    add("disk_gb", "Disk to provision, GB", disk_gb)

    def ram_mb(s):
        b = sizing(ctx, t, s)["basis"]
        mem, ing = b["mem"], b["ing"]
        return cell(r9(b["ram_mb"]), "%s MB" % fnum(b["ram_mb"]), "derived",
                    "max(%s MB %r at %s spans, %s MB ingest server peak)"
                    % (fnum(mem["rec"]["peak_mb"]), mem["rec"]["what"], fnum(mem["n"]), fnum(ing["peak_mb"])),
                    [src(mem["rec"]), src(ing["rec"])], sizing_flags(ctx, b, s, H), unit="MB")
    add("ram_mb", "RAM needed, MB", ram_mb)

    def ram_gib(s):
        b = sizing(ctx, t, s)["basis"]
        return cell(r9(b["ram_gib"]), "%s GiB" % fnum(b["ram_gib"]), "derived",
                    "%s MB x 1e6 x RAM_HEADROOM %s / 2^30" % (fnum(b["ram_mb"]), fnum(RAM_HEADROOM)), (),
                    sizing_flags(ctx, b, s, H), unit="GiB")
    add("instance_memory_gib", "Instance memory needed, GiB", ram_gib)

    def cpu(s):
        b = sizing(ctx, t, s)["basis"]
        ing = b["ing"]
        return cell(r9(b["cores"]), "%s cores" % fnum(b["cores"]), "derived",
                    "peak %s spans/s (estimate A3 of the research) x %s us/span / 1e6 x CPU_HEADROOM %s"
                    % (fnum(P), ing["cpu_f"], fnum(CPU_HEADROOM)), [src(ing["rec"])],
                    sizing_flags(ctx, b, s, H, ram=False), unit="cores")
    add("cpu_cores", "CPU at the tier's peak, cores", cpu)

    def instance(s):
        ctx.need("ingest.otlp-http", "memory", "inputs.measured_on", "aws.ec2")
        z = sizing(ctx, t, s)
        b, e = z["basis"], z["pick"]
        if e is None:
            return cell(None, "no instance in aws-prices.json fits", "derived",
                        "needs >= %s vCPU and >= %s GiB; none of the %d instances that are not burstable has both"
                        % (fnum(b["cores"]), fnum(b["ram_gib"]), len(ctx.instances)), (),
                        sizing_flags(ctx, b, s, H))
        return cell(e["instance_type"], "%s (%d vCPU, %s GiB, %s/hour)" % (
            e["instance_type"], e["vcpu"], fnum(e["memory_gib"]), fusd(e["usd_per_hour"])), "derived",
            "the cheapest of %d instances (not burstable) with vCPU >= %s and memory >= %s GiB"
            % (len(ctx.instances), fnum(b["cores"]), fnum(b["ram_gib"])), [instance_ptr(ctx, e)],
            sizing_flags(ctx, b, s, H))
    add("instance", "Smallest instance that fits", instance)

    def laptop_ingest(s):
        ctx.need("ingest.otlp-http")
        ing = ingest_pick(ctx.inputs["ingest"], s)
        best = ing["rec"]["best_spans_per_s"]
        ok = "covers" if best >= P else "DOES NOT cover"
        return cell(best, "best %s spans/s; %s the tier's peak of %s spans/s" % (fnum(best), ok, fnum(P)),
                    "derived", "measured best %s spans/s vs peak %s spans/s (estimate)" % (fnum(best), fnum(P)),
                    [src(ing["rec"])], [size_note(ing["m"], ing["how"], s)], unit="spans/s")
    add("laptop_ingest", "Laptop ingest, best rate (information)", laptop_ingest)

    def sustained(s):
        ctx.need("inputs.file")
        recs = [r for r in ctx.inputs["sustained"] if r["span_bytes"] == s and r["durability"] == "disk"]
        if not recs:
            return cell(None, "no fixed-rate run at %s B spans with durability disk in the inputs" % fnum(s),
                        "not_measured")
        passed = [r for r in recs if r["pass"]]
        failed_low = [r for r in recs if not r["pass"] and r["rate"] <= P]
        if failed_low:
            r = min(failed_low, key=lambda r: r["rate"])
            return cell(False, "FAILED a fixed rate of %s spans/s, at or below the peak of %s" % (
                fnum(r["rate"]), fnum(P)), "source", sources=[src(r)])
        if not passed:
            r = min(recs, key=lambda r: r["rate"])
            return cell(False, "no fixed rate passed (lowest tried %s spans/s, above the peak %s)" % (
                fnum(r["rate"]), fnum(P)), "source", sources=[src(r)])
        r = max(passed, key=lambda r: r["rate"])
        ok = "covers" if r["rate"] >= P else "is below"
        return cell(r["rate"], "held %s spans/s (%s cores, %s MB); %s the peak of %s" % (
            fnum(r["rate"]), fnum(r["server_cpu_cores"]), fnum(r["server_peak_mb"]), ok, fnum(P)), "source",
            sources=[src(r)], unit="spans/s")
    add("sustained", "Laptop fixed-rate run at this size (information)", sustained)

    if ctx.ec2:
        def ec2_ingest(s):
            ing = ingest_pick(ctx.ec2["ingest"], s)
            best = ing["rec"]["best_spans_per_s"]
            return cell(best, "best %s spans/s on %s, %s us/span" % (
                fnum(best), ctx.ec2["instance_type"], ing["cpu_f"]), "source", sources=[src(ing["rec"])],
                flags=[ing["note"]], unit="spans/s")
        add("ec2_ingest", "EC2 ingest, best rate (information)", ec2_ingest)

    def inst_month(s):
        ctx.need("ingest.otlp-http", "memory", "inputs.measured_on", "aws.ec2")
        z = sizing(ctx, t, s)
        e = z["pick"]
        if e is None:
            return cell(None, "no price", "derived", "no listed instance fits (see the instance row)", (),
                        sizing_flags(ctx, z["basis"], s, H))
        v = e["usd_per_hour"] * HOURS_PER_MONTH
        return cell(r9(v), fusd(v), "derived", "%s %s/hour x %d hours" % (
            e["instance_type"], fusd(e["usd_per_hour"]), HOURS_PER_MONTH), [instance_ptr(ctx, e)],
            sizing_flags(ctx, z["basis"], s, H), unit="USD/month")
    add("instance_usd_month", "Instance, per month", inst_month)

    def ebs(s):
        ctx.need("aws.ebs_gp3", "disk.%d" % s)
        g = disk_gb(s)
        p = ctx.aws["ebs_gp3"]["usd_per_gb_month"]
        v = g["value"] * p
        return cell(r9(v), fusd(v), "derived", "disk %s GB x %s/GB-month" % (fnum(g["value"]), fusd(p)),
                    g["sources"] + [aws_src(ctx, "/ebs_gp3")], g["flags"], unit="USD/month")
    add("ebs_usd_month", "EBS gp3 for the store, per month", ebs)

    def total_local(s):
        ctx.need("ingest.otlp-http", "memory", "inputs.measured_on", "aws.ec2", "aws.ebs_gp3", "disk.%d" % s)
        i, e = inst_month(s), ebs(s)
        if i["value"] is None:
            return cell(None, "no total", "derived", "no listed instance fits (see the instance row)")
        v = i["value"] + e["value"]
        return cell(r9(v), fusd(v), "derived", "instance %s + EBS %s" % (fusd(i["value"]), fusd(e["value"])),
                    (), i["flags"] + e["flags"], unit="USD/month")
    add("total_local_usd_month", "Total per month, local disk (EBS)", total_local)

    def s3_storage(s):
        ctx.need("aws.s3_storage", "disk.%d" % s)
        l_ = store(s, "L")
        st = ctx.aws["s3_standard"]
        p = st["usd_per_gb_month"]
        v = l_["value"] * p
        fl = list(l_["flags"])
        if st["first_tier_end_gb"] is not None and l_["value"] > st["first_tier_end_gb"]:
            fl.append("above the first price tier (%s GB): an upper bound" % fnum(st["first_tier_end_gb"]))
        fl.append("old files waiting for removal are not counted")
        return cell(r9(v), fusd(v), "derived", "store L %s GB x %s/GB-month (first price tier)" % (
            fnum(l_["value"]), fusd(p)), l_["sources"] + [aws_src(ctx, "/s3_standard")], fl, unit="USD/month")
    add("s3_storage_usd_month", "S3 Standard storage, per month", s3_storage)

    def class_price(k):
        rq = ctx.aws["s3_requests"]
        if k in S3_PUT_CLASS:
            return rq["put_copy_post_list_usd_per_1000"]
        if k in S3_GET_CLASS:
            return rq["get_select_usd_per_1000"]
        return 0.0

    def priced(kinds, mult):
        """(USD, formula) for request counts x mult, by price class; free and count-only kinds are skipped."""
        total = 0.0
        parts = []
        for k in S3_KINDS:
            n = kinds.get(k, 0)
            if not n or k in S3_FREE + S3_COUNT_ONLY:
                continue
            p = class_price(k)
            total += n * mult * p / 1000
            parts.append("%s %s x %s/1000" % (k, fnum(n * mult), fusd(p)))
        return total, " + ".join(parts) or "0"

    def s3_writer(s):
        ctx.need("s3.writer", "aws.s3_requests", "disk.%d" % s)
        d, ex = disk_pick(ctx, s, H)
        w = ctx.inputs["s3_writer"]
        a_time, f_time = priced(w["requests_per_hour"], HOURS_PER_MONTH)
        amp = w["uploaded_gb"] / (w["bucket_bytes"] / GB)
        up_gb = D * DAYS_PER_MONTH * d["live_bytes"] / d["spans"] / GB * amp
        a_vol, f_vol = priced(w["requests_per_gb_uploaded"], up_gb)
        v = max(a_time, a_vol)
        formula = ("the larger of (a) per hour x %d h: %s = %s and (b) per GB uploaded x %s GB/month "
                   "(%s spans/month x L %s B / 1e9 x upload ratio %s = uploaded %s GB / bucket %s GB): %s = %s; "
                   "DELETE kinds not billed" % (
                       HOURS_PER_MONTH, f_time, fusd(a_time), fnum(up_gb), fnum(D * DAYS_PER_MONTH),
                       fnum(d["live_bytes"] / d["spans"]), fnum(amp), fnum(w["uploaded_gb"]),
                       fnum(w["bucket_bytes"] / GB), f_vol, fusd(a_vol)))
        return cell(r9(v), fusd(v), "derived", formula,
                    [ctx.inputs["s3_source"], src(d), aws_src(ctx, "/s3_requests")],
                    ["the request rate was measured on the S3 run, not at this tier's rate: neither model is "
                     "exact", extrap_flag(H, d["spans"], "store at this size") if ex else None], unit="USD/month")
    add("s3_writer_usd_month", "S3 writer requests, per month", s3_writer)

    def total_s3(s):
        ctx.need("ingest.otlp-http", "memory", "inputs.measured_on", "aws.ec2", "aws.s3_storage",
                 "s3.writer", "aws.s3_requests", "disk.%d" % s)
        i, st, w = inst_month(s), s3_storage(s), s3_writer(s)
        if i["value"] is None:
            return cell(None, "no total", "derived", "no listed instance fits (see the instance row)")
        v = i["value"] + st["value"] + w["value"]
        return cell(r9(v), fusd(v), "derived", "instance %s + S3 storage %s + writer requests %s" % (
            fusd(i["value"]), fusd(st["value"]), fusd(w["value"])), (),
            ["assumption: the instance of local mode (CPU and RAM with S3 were not measured); its local disk for "
             "the write log and the cache is not counted (not measured); queries not counted"] + i["flags"],
            unit="USD/month")
    add("total_s3_usd_month", "Total per month, S3 (without queries)", total_s3)

    def s3_reader(s):
        ctx.need("s3.reader", "aws.s3_requests")
        rd = ctx.inputs["s3_reader"]
        v, f = priced(rd["requests_per_query"], 1000)
        return cell(r9(v), "%s per 1,000 queries" % fusd(v), "derived",
                    "requests per query x 1,000 queries: %s; measured over %s queries, %s B fetched per query, "
                    "first query %s ms cold" % (f, fnum(rd["queries"]), fnum(rd["fetched_bytes_per_query"]),
                                                fnum(rd["cold_first_query_ms"])),
                    [ctx.inputs["s3_source"], aws_src(ctx, "/s3_requests")],
                    ["measured on the S3 run's store, not at this tier's size; no query count is assumed; "
                     "S3 to EC2 transfer in one region is not priced"], unit="USD/1000 queries")
    add("s3_reader_usd_per_1000_queries", "S3 reader requests, per 1,000 queries", s3_reader)

    # Query latency, one row per (query, idle or under ingest).
    keys = []
    if ctx.inputs and "queries" not in ctx.missing:
        keys = sorted({(r["query"], "under ingest" if r["under_ingest_spans_per_s"] else "idle")
                       for r in ctx.inputs["queries"]})
    if not keys:
        def no_queries(s):
            ctx.need("queries")
            raise Missing("queries")
        add("queries", "Query latency", no_queries)
    for q, cond in keys:
        def lat(s, q=q, cond=cond):
            ctx.need("queries")
            recs = [r for r in ctx.inputs["queries"] if r["query"] == q and
                    ("under ingest" if r["under_ingest_spans_per_s"] else "idle") == cond]
            m, how = pick_span_size({r["span_bytes"] for r in recs}, s)
            at_m = [r for r in recs if r["span_bytes"] == m]
            n, ex = pick_store_size({r["spans"] for r in at_m}, H)
            r = max([x for x in at_m if x["spans"] == n],
                    key=lambda x: (x["p99_ms"], x["p50_ms"], x["under_ingest_spans_per_s"] or 0))
            under = (", under ingest of %s spans/s" % fnum(r["under_ingest_spans_per_s"])
                     if r["under_ingest_spans_per_s"] else ", idle")
            return cell({"p50_ms": r["p50_ms"], "p99_ms": r["p99_ms"]}, "p50 %s ms, p99 %s ms" % (
                fnum(r["p50_ms"]), fnum(r["p99_ms"])), "source", sources=[src(r)],
                flags=["store of %s spans at %s B%s; measured on the laptop with its file cache" % (
                    fnum(n), fnum(m), under), size_note(m, how, s),
                    extrap_flag(H, n, "query store at this size") if ex else None], unit="ms")
        add("query:%s:%s" % (q, cond), "Query %s (%s), latency" % (q, cond), lat)

    for vid, label, fn in VENDOR_ROWS:
        add("vendor:" + vid, label, (lambda f: lambda s: f(ctx, t, s))(fn))
    return rows


# ----------------------------------------------------------------------------------------------- vendors
def vp(ctx, pid):
    ctx.need("vendors." + pid)
    return ctx.vendors["prices"][pid]


def vsrc(ctx, *entries):
    links = []
    for e in entries:
        for u in e["link"]:
            if u not in links:
                links.append(u)
    return "vendors.json %s: %s, read %s" % (
        " + ".join(e["id"] for e in entries), " ".join(links), entries[0]["read_date"])


def why(e, f):
    return "%s (%s): %s" % (e["id"], f, e["why_null"][f])


def vendor_cell(ctx, value, text, formula, entries, flags):
    warns = []
    for e in entries:
        if e["warning"] not in warns:
            warns.append(e["warning"])
    return cell(r9(value), text, "derived", formula, [vsrc(ctx, *entries)],
                list(flags) + ["warning: " + w for w in warns], unit="USD/month")


def need_prices(entries):
    for e in entries:
        if e["price_usd"] is None and "bands" not in e:
            return cell(None, why(e, "price_usd"), "not_in_source")
        if e["per"] is None:
            return cell(None, why(e, "per"), "not_in_source")
    return None


def base_part(e):
    if e["price_usd"] is None:
        return 0.0, "base fee (not in the source)", "lower bound: the plan's base fee is not in the source (%s)" % (
            why(e, "price_usd"))
    return e["price_usd"], fusd(e["price_usd"]) + " base", None


def included(e, key):
    """The included amount, and a flag when the source gives none (0 is used: an upper bound)."""
    if e["included"] is None:
        return 0, "upper bound: the included amount is not in the source (%s)" % why(e, "included")
    return e["included"][key], None


def retention_note(plan, lr, tier_days):
    """A flag when the plan keeps less than the tier: the longer retention price is never guessed."""
    if lr["price_usd"] is None:
        return ("retention: the plan keeps %d days, the tier %d; the longer retention price is not in the source "
                "(%s): the cost is the %d-day price" % (plan["retention_days"], tier_days, why(lr, "price_usd"),
                                                        plan["retention_days"]))
    return ("retention: the plan keeps %d days, the tier %d; %s has a price but no formula here (its unit is not "
            "in the source): the cost is the %d-day price" % (plan["retention_days"], tier_days, lr["id"],
                                                              plan["retention_days"]))


def v_datadog(ctx, t, s):
    base, ov, lr = vp(ctx, "datadog.llm.pro_annual"), vp(ctx, "datadog.llm.overage_annual"), \
        vp(ctx, "datadog.llm.longer_retention")
    nf = need_prices([ov])
    if nf:
        return nf
    M = t["spans_per_day"] * DAYS_PER_MONTH
    inc, iflag = included(base, "LLM spans/month")
    b, bf, bflag = base_part(base)
    v = b + max(0, M - inc) * ov["price_usd"] / ov["per"]
    flags = [bflag, iflag, "upper bound for the span count: Datadog bills LLM (model-call) spans only; every span "
                           "is counted here"]
    if base["retention_days"] is not None and base["retention_days"] < t["days"]:
        flags.append(retention_note(base, lr, t["days"]))
    return vendor_cell(ctx, v, fusd(v) + "/month", "%s, %s LLM spans/month included + max(0, %s - %s) / %s x %s" % (
        bf, fnum(inc), fnum(M), fnum(inc), fnum(ov["per"]), fusd(ov["price_usd"])), [base, ov, lr], flags)


def v_langfuse(ctx, t, s):
    core, ov = vp(ctx, "langfuse.core"), vp(ctx, "langfuse.overage")
    M = t["spans_per_day"] * DAYS_PER_MONTH
    traces = M / A4_SPANS_PER_TRACE
    U = M + traces
    inc, iflag = included(core, "units/month")
    cost, parts, prev = 0.0, [], 0
    for band in ov["bands"]:
        top = band["up_to"] if band["up_to"] is not None else math.inf
        lo, hi = max(inc, prev), min(U, top)
        if hi > lo:
            cost += (hi - lo) * band["price_usd"] / ov["per"]
            parts.append("(%s - %s) / %s x %s" % (fnum(hi), fnum(lo), fnum(ov["per"]), fusd(band["price_usd"])))
        prev = top
    b, bf, bflag = base_part(core)
    v = b + cost
    flags = [bflag, iflag, "units = %s spans + %s traces (A4 = %d spans per trace, an estimate of the research); "
             "scores and facet results not counted" % (fnum(M), fnum(traces), A4_SPANS_PER_TRACE),
             "assumption: graduated bands (each band's price for the units inside it)"]
    if core["retention_days"] is not None and core["retention_days"] < t["days"]:
        flags.append("retention: Core gives %d days of access, the tier holds %d; a longer plan's price is not in "
                     "the source" % (core["retention_days"], t["days"]))
    return vendor_cell(ctx, v, fusd(v) + "/month", "%s + units %s, %s included: %s" % (
        bf, fnum(U), fnum(inc), " + ".join(parts) or "0"), [core, ov], flags)


def v_langsmith(ctx, t, s):
    plus, bt, ext = vp(ctx, "langsmith.plus"), vp(ctx, "langsmith.base_trace"), vp(ctx, "langsmith.extended_upgrade")
    nf = need_prices([bt])
    if nf:
        return nf
    M = t["spans_per_day"] * DAYS_PER_MONTH
    T = M / A4_SPANS_PER_TRACE
    inc, iflag = included(plus, "base traces/month")
    b, bf, bflag = base_part(plus)
    v = b + max(0, T - inc) * bt["price_usd"] / bt["per"]
    formula = "%s + max(0, %s traces - %s) / %s x %s" % (bf, fnum(T), fnum(inc), fnum(bt["per"]),
                                                         fusd(bt["price_usd"]))
    flags = [bflag, iflag, "traces = %s spans / A4 %d (spans per trace, an estimate of the research)" % (
        fnum(M), A4_SPANS_PER_TRACE)]
    entries = [plus, bt]
    if bt["retention_days"] is not None and bt["retention_days"] < t["days"]:
        nf = need_prices([ext])
        if nf:
            return nf
        v += T * ext["price_usd"] / ext["per"]
        formula += " + %s traces / %s x %s extended upgrade (%s days)" % (
            fnum(T), fnum(ext["per"]), fusd(ext["price_usd"]), fnum(ext["retention_days"]))
        flags.append("the tier keeps %d days, base traces %d: assumption: every trace is upgraded, the included "
                     "ones too" % (t["days"], bt["retention_days"]))
        entries.append(ext)
    return vendor_cell(ctx, v, fusd(v) + "/month", formula, entries, flags)


def v_braintrust(ctx, t, s):
    pro, pr, lr = vp(ctx, "braintrust.pro"), vp(ctx, "braintrust.pro.processed"), \
        vp(ctx, "braintrust.pro.longer_retention")
    nf = need_prices([pr])
    if nf:
        return nf
    M = t["spans_per_day"] * DAYS_PER_MONTH
    G = M * s / GB
    inc, iflag = included(pro, "GB processed/month")
    b, bf, bflag = base_part(pro)
    v = b + max(0, G - inc) * pr["price_usd"] / pr["per"]
    formula = "%s + max(0, %s GB - %s) / %s x %s (%s spans x %s B / 1e9)" % (
        bf, fnum(G), fnum(inc), fnum(pr["per"]), fusd(pr["price_usd"]), fnum(M), fnum(s))
    flags = [bflag, iflag, "assumption: processed bytes = span bytes"]
    entries = [pro, pr]
    if pro["retention_days"] is not None and pro["retention_days"] < t["days"]:
        nf = need_prices([lr])
        if nf:
            return nf
        extra_gb = t["spans_per_day"] * (t["days"] - pro["retention_days"]) * s / GB
        v += extra_gb * lr["price_usd"] / lr["per"]
        formula += " + %s GB held past %d days (%s spans/day x %d days x %s B / 1e9) / %s x %s/GB-month" % (
            fnum(extra_gb), pro["retention_days"], fnum(t["spans_per_day"]), t["days"] - pro["retention_days"],
            fnum(s), fnum(lr["per"]), fusd(lr["price_usd"]))
        flags.append("assumption: longer retention is billed on the GB held past %d days" % pro["retention_days"])
        entries.append(lr)
    return vendor_cell(ctx, v, fusd(v) + "/month", formula, entries, flags)


def v_opik(ctx, t, s):
    pro, ov, r400 = vp(ctx, "opik.pro"), vp(ctx, "opik.pro.overage"), vp(ctx, "opik.retention_400")
    nf = need_prices([ov])
    if nf:
        return nf
    M = t["spans_per_day"] * DAYS_PER_MONTH
    inc, iflag = included(pro, "spans/month")
    b, bf, bflag = base_part(pro)
    v = b + max(0, M - inc) * ov["price_usd"] / ov["per"]
    formula = "%s + max(0, %s - %s) / %s x %s" % (bf, fnum(M), fnum(inc), fnum(ov["per"]), fusd(ov["price_usd"]))
    flags = [bflag, iflag]
    entries = [pro, ov]
    if pro["retention_days"] is not None and pro["retention_days"] < t["days"]:
        nf = need_prices([r400])
        if nf:
            return nf
        v += M * r400["price_usd"] / r400["per"]
        formula += " + %s / %s x %s (retention to %s days)" % (fnum(M), fnum(r400["per"]), fusd(r400["price_usd"]),
                                                               fnum(r400["retention_days"]))
        flags.append("the tier keeps %d days, Pro %d: assumption: the retention price is paid for every span of "
                     "the month" % (t["days"], pro["retention_days"]))
        entries.append(r400)
    return vendor_cell(ctx, v, fusd(v) + "/month", formula, entries, flags)


def v_arize(ctx, t, s):
    pro, so, go, lr = vp(ctx, "arize.ax_pro"), vp(ctx, "arize.ax.span_overage"), vp(ctx, "arize.ax.gb_overage"), \
        vp(ctx, "arize.ax.longer_retention")
    nf = need_prices([so, go])
    if nf:
        return nf
    M = t["spans_per_day"] * DAYS_PER_MONTH
    G = M * s / GB
    inc_s, iflag = included(pro, "spans/month")
    inc_g, _ = included(pro, "GB/month")
    b, bf, bflag = base_part(pro)
    v = b + max(0, M - inc_s) * so["price_usd"] / so["per"] + max(0, G - inc_g) * go["price_usd"] / go["per"]
    formula = "%s + max(0, %s - %s) / %s x %s + max(0, %s GB - %s) / %s x %s (%s spans x %s B / 1e9)" % (
        bf, fnum(M), fnum(inc_s), fnum(so["per"]), fusd(so["price_usd"]), fnum(G), fnum(inc_g), fnum(go["per"]),
        fusd(go["price_usd"]), fnum(M), fnum(s))
    flags = [bflag, iflag, "assumption: billed GB = span bytes"]
    entries = [pro, so, go]
    if pro["retention_days"] is not None and pro["retention_days"] < t["days"]:
        flags.append(retention_note(pro, lr, t["days"]))
        entries.append(lr)
    return vendor_cell(ctx, v, fusd(v) + "/month", formula, entries, flags)


VENDOR_ROWS = (
    ("datadog", "Datadog LLM Observability, Pro (annual), list price", v_datadog),
    ("langfuse", "Langfuse Core, list price", v_langfuse),
    ("langsmith", "LangSmith Plus, list price", v_langsmith),
    ("braintrust", "Braintrust Pro, list price", v_braintrust),
    ("opik", "Opik Pro, list price", v_opik),
    ("arize", "Arize AX Pro, list price", v_arize),
)


# ----------------------------------------------------------------------------------------------- output
def build(ctx):
    dry = bool(ctx.fixtures) and ctx.fixture_ok
    status = "FAIL" if ctx.problems else "PASS"
    tiers = []
    for t in TIERS:
        rows = []
        for rid, label, cells in rows_for(ctx, t):
            out = {}
            for s, c in cells.items():
                c.setdefault("needs", [])
                c["md"] = render(c, dry)
                if dry:
                    c["text"] = "DRY: " + c["text"]
                out[str(s)] = c
            rows.append({"id": rid, "label": label, "cells": out})
        tiers.append({"id": t["id"], "label": t["label"], "spans_per_day": t["spans_per_day"],
                      "retention_days": t["days"], "peak_spans_per_s": t["peak"],
                      "estimate": "spans/day, retention and peak are estimates of the %s (sections 2 and 5), "
                                  "not measurements" % RESEARCH,
                      "rows": rows})
    inp = ctx.inputs or {}
    return {
        "format": FORMAT, "tool": "bench/launch-proof/cost.py", "status": status, "dry": dry,
        "label": DRY_LABEL if dry else None, "problems": list(ctx.problems),
        "estimates_line": ESTIMATES_LINE,
        "campaign_run": inp.get("campaign_run"), "measured_on": inp.get("measured_on"),
        "prices": {"aws_region": REGION, "aws_fetched_at": ctx.aws["fetched_at"] if ctx.aws else None,
                   "vendors_read_date": ctx.vendors["read_date"] if ctx.vendors else None,
                   "vendors_source": ctx.vendors["source"] if ctx.vendors else None},
        "files": ctx.files, "fixtures": list(ctx.fixtures), "missing_roots": dict(ctx.roots),
        "ec2": {k: ctx.ec2[k] for k in ("instance_type", "vcpu", "memory_gib", "source")} if ctx.ec2 else None,
        "conventions": {"KB": KB, "MB": MB, "GB": GB, "GiB": GIB, "days_per_month": DAYS_PER_MONTH,
                        "hours_per_month": HOURS_PER_MONTH, "table_span_bytes": list(TABLE_SPAN_BYTES)},
        "parameters": {"CPU_HEADROOM": CPU_HEADROOM, "RAM_HEADROOM": RAM_HEADROOM, "REWRITE_FACTOR": REWRITE_FACTOR,
                       "A4_SPANS_PER_TRACE": A4_SPANS_PER_TRACE, "PICK_BURSTABLE": PICK_BURSTABLE},
        "required": [{"id": r[0], "what": r[1], "needed_by": r[2], "missing": ctx.missing.get(r[0])}
                     for r in REQUIRED],
        "tiers": tiers,
    }


def md_escape(s):
    return s.replace("|", "\\|").replace("\n", " ")


def to_md(doc):
    dry = doc["dry"]
    L = ["# What Magpie costs to run, per tier", ""]
    if dry:
        L += ["**%s**" % DRY_LABEL, ""]
    if doc["status"] == "PASS":
        L.append("Status: PASS: every required input is there.")
    else:
        L.append("Status: FAIL (exit 1): %d problems. Cells that need a missing input say MISSING." % len(
            doc["problems"]))
    mo = doc["measured_on"] or {}
    roots = doc["missing_roots"]

    def header_missing(rid):
        return "MISSING (needs: %s)" % roots.get(rid, rid)
    pr = doc["prices"]
    L += [
        "",
        ESTIMATES_LINE,
        "",
        "- Campaign run: %s." % (doc["campaign_run"] or header_missing("inputs.campaign_run")),
        "- Measured on: %s." % ("%s, %s (source: %s)" % (mo["machine"], mo["os"], mo["source"]) if mo
                                 else header_missing("inputs.measured_on")),
        "- EC2 measurement: %s." % ("%s, %s vCPU, %s GiB (source: %s)" % (
            doc["ec2"]["instance_type"], doc["ec2"]["vcpu"], fnum(doc["ec2"]["memory_gib"]), doc["ec2"]["source"])
            if doc["ec2"] else "none in the inputs: every instance cell is extrapolated from the laptop"),
        "- AWS prices: %s, on-demand list prices, fetched %s (aws-prices.json)." % (
            REGION, pr["aws_fetched_at"] or "MISSING"),
        "- Vendor prices: read %s, copied from the %s (prices/vendors.json); not re-checked against the vendors' "
        "pages." % (pr["vendors_read_date"] or "MISSING", RESEARCH),
        "- Conventions: KB = 1,000 B, MB = 10^6 B, GB = 10^9 B, a %d-day month, %d hours a month for instance "
        "prices; instance memory in GiB (2^30 B). AWS storage is priced per GB-month with GB = 10^9 B here: if AWS "
        "counts 2^30 B, those cells are about 7%% high." % (DAYS_PER_MONTH, HOURS_PER_MONTH),
        "- Named parameters (assumptions, not measurements): CPU_HEADROOM = %s, RAM_HEADROOM = %s, REWRITE_FACTOR = "
        "%s (disk when no peak is measured: one full rewrite), A4 = %s spans per trace (an estimate of the "
        "research; LangSmith and Langfuse only), burstable instances (t*) are not picked (their CPU baseline is "
        "not in aws-prices.json)." % (fnum(CPU_HEADROOM), fnum(RAM_HEADROOM), REWRITE_FACTOR, A4_SPANS_PER_TRACE),
        "- Tiers: spans/day, days held and peak spans/s are estimates of the %s (sections 2 and 5), not "
        "measurements of companies. Span sizes 1 KB, 25 KB and 50 KB (50 KB: the research's typical, a vendor's "
        "example)." % RESEARCH,
        "- On-demand prices only: no savings plan, reserved price, tax, support, OS disk or data transfer. Query "
        "times were measured on the laptop with its file cache; an instance with less memory keeps less in its "
        "file cache (not measured).",
        "- Vendor cells are list prices for the same volume and retention, not a measured comparison: their units "
        "differ (see each cell's warnings), and overages are prorated (an assumption).",
    ]
    if doc["fixtures"]:
        L.append("- Fixture files: %s." % ", ".join(doc["fixtures"]))
    for name, f in sorted(doc["files"].items()):
        L.append("- %s: %s, sha256 %s." % (name, f["path"], f["sha256"]))
    if doc["problems"]:
        L += ["", "## Problems", ""] + ["- " + md_escape(p) for p in doc["problems"]]
    nis = []
    for t in doc["tiers"]:
        for r in t["rows"]:
            for c in r["cells"].values():
                for f in c["flags"]:
                    if "not in the source" in f and f not in nis:
                        nis.append(f)
                if c["kind"] == "not_in_source" and c["md"] not in nis:
                    nis.append(c["md"])
    if nis:
        L += ["", "## Not in the sources", ""] + ["- " + md_escape(x) for x in nis]
    for i, t in enumerate(doc["tiers"], 1):
        L += ["", "## Tier %d: %s" % (i, t["label"]), "",
              "%s spans/day, %d days held, peak %s spans/s (%s)." % (
                  fnum(t["spans_per_day"]), t["retention_days"], fnum(t["peak_spans_per_s"]), t["estimate"]), "",
              "| Item | " + " | ".join("%d KB spans" % (s // KB) for s in TABLE_SPAN_BYTES) + " |",
              "|---|" + "---|" * len(TABLE_SPAN_BYTES)]
        for r in t["rows"]:
            L.append("| %s | %s |" % (md_escape(r["label"]), " | ".join(
                md_escape(r["cells"][str(s)]["md"]) for s in TABLE_SPAN_BYTES)))
    return "\n".join(L) + "\n"


def write_atomic(path, text):
    tmp = path + ".tmp-%d" % os.getpid()
    with open(tmp, "w", encoding="utf-8") as f:
        f.write(text)
    os.replace(tmp, path)


def main(argv=None):
    ap = argparse.ArgumentParser(description="What Magpie costs to run per tier (bench/launch-proof/cost.py).")
    ap.add_argument("--inputs")
    ap.add_argument("--aws")
    ap.add_argument("--vendors")
    ap.add_argument("--out-md")
    ap.add_argument("--out-json")
    ap.add_argument("--fixture-ok", action="store_true", help="allow files with \"fixture\": true (a dry run)")
    ap.add_argument("--check-aws", metavar="FILE", help="only check an aws-prices.json")
    a = ap.parse_args(argv)
    if a.check_aws:
        ctx = Ctx(a.fixture_ok)
        load_aws(ctx, a.check_aws)
        for p in ctx.problems:
            print(p, file=sys.stderr)
        print("cost.py --check-aws: %s" % ("FAIL" if ctx.problems else "PASS"))
        return 1 if ctx.problems else 0
    for f in ("inputs", "aws", "vendors", "out_md", "out_json"):
        if not getattr(a, f):
            ap.error("--%s is required" % f.replace("_", "-"))
    ctx = Ctx(a.fixture_ok)
    load_inputs(ctx, a.inputs)
    load_aws(ctx, a.aws)
    load_vendors(ctx, a.vendors)
    check_ec2(ctx)
    doc = build(ctx)
    write_atomic(a.out_json, json.dumps(doc, indent=1, ensure_ascii=False) + "\n")
    write_atomic(a.out_md, to_md(doc))
    for p in ctx.problems:
        print(p, file=sys.stderr)
    if ctx.problems:
        print("cost.py: FAIL: %d problems; %s and %s written with a FAIL header" % (
            len(ctx.problems), a.out_md, a.out_json))
        return 1
    print("cost.py: %s: %d tiers x %d span sizes written to %s and %s" % (
        "PASS (DRY: FIXTURE INPUTS, NOT A RESULT)" if doc["dry"] else "PASS", len(TIERS), len(TABLE_SPAN_BYTES),
        a.out_md, a.out_json))
    return 0


if __name__ == "__main__":
    sys.exit(main())
