"""Laptop control. The instance polls a single-use start object and publishes a final receipt last."""
import argparse
from datetime import datetime, timezone
import hashlib
import json
import os
from pathlib import Path
import re
import secrets
import shutil
import subprocess
import sys
import tarfile
import tempfile
import time
import urllib.request

from release_plan import BASE, HOST, OLD, PROFILES, inputs, read, require, sha, verify

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
DATA = Path.home() / "magpie-work-notes/launch-proof/qw-checkout/data"
REGION = "us-east-1"
RATE = 0.8543


def utc():
    return datetime.now(timezone.utc).isoformat(timespec="seconds")


def save(path, obj):
    with tempfile.NamedTemporaryFile(dir=path.parent, mode="w", delete=False) as f:
        json.dump(obj, f, indent=1)
    os.replace(f.name, path)


def git(*args):
    return subprocess.check_output(["git", "-C", ROOT, *args], text=True).strip()


def wheels(dry=False):
    def pypi(part):
        with urllib.request.urlopen("https://pypi.org/pypi/spurdb/" + part + "json", timeout=30) as res:
            return json.load(res)
    latest = pypi("")["info"]["version"]
    result = {}
    for v in dict.fromkeys([BASE, latest]):
        require(re.fullmatch(r"[0-9]+(?:\.[0-9]+)+", v), "review the new SpurDB version")
        platform = "macosx_12_0_arm64" if dry else "manylinux_2_28_aarch64"
        matches = [x for x in pypi(v + "/")["urls"] if not x["yanked"] and
                   x["filename"].endswith("-" + platform + ".whl") and x["url"].startswith("https://files.pythonhosted.org/")]
        require(len(matches) == 1 and re.fullmatch("[a-f0-9]{64}", matches[0]["digests"]["sha256"]),
                f"expected one hashed {platform} wheel for {v}")
        result[v] = dict(url=matches[0]["url"], sha256=matches[0]["digests"]["sha256"])
    return result


def package(folder, ref, name, dry=False):
    commit = git("rev-parse", "--verify", "--end-of-options", ref + "^{commit}")
    subprocess.run(["node", "bench/readme-check.mjs", "--preflight"], cwd=ROOT, check=True)
    versions = wheels(dry)
    hashes = inputs(ROOT)
    if dry:
        hashes = {k: v for k, v in hashes.items() if k.startswith("dev/")}
    for f, digest in hashes.items():
        if not dry:
            require(sha(DATA / f) == digest, "wrong data: " + f)
    subprocess.run(["git", "-C", ROOT, "archive", "--format=tar.gz", "-o", folder / "code.tgz",
                    commit, ":!results", ":!docs", ":!docs-site", ":!integrations"], check=True)
    files = {"code.tgz": folder / "code.tgz", "words": Path("/usr/share/dict/words"),
             "release_plan.py": HERE / "release_plan.py", "release_worker.py": HERE / "release_worker.py",
             "run-fair.sh": ROOT / "bench/run-fair.sh"}
    # Upload the two frozen real sets directly, without copying the data directory or any raw logs.
    files.update({f: DATA / f for f in hashes if f.startswith("real-")})
    sources = {k: sha(v) for k, v in files.items() if k not in hashes}
    plan = dict(run=name, commit=commit, versions=versions, inputs=hashes, sources=sources,
                dry=dry, created=utc())
    save(folder / "plan.json", plan)
    files["plan.json"] = folder / "plan.json"
    sums = folder / "SHA256SUMS"
    sums.write_text("".join(f"{hashes.get(k) or sources.get(k) or sha(v)}  {k}\n" for k, v in files.items()))
    files["SHA256SUMS"] = sums
    return plan, files


class CloudError(Exception):
    pass


def aws(*args, missing=(), raw=False):
    cmd = ["aws", "--region", REGION, "--no-cli-pager", "--output", "json", *map(str, args)]
    r = subprocess.run(cmd, capture_output=True)
    if r.returncode:
        text = r.stderr.decode(errors="replace")
        if any("(" + code + ")" in text for code in missing):
            return None
        # Never pass through account numbers, credentials or signed URLs from CLI diagnostics.
        code = re.search(r"\(([A-Za-z0-9.]+)\)", text)
        raise CloudError(f"{args[0]} {args[1]}: {code[1] if code else 'CLI or network error'}")
    if raw:
        return r.stdout
    return json.loads(r.stdout or b"{}")


def identity():
    return hashlib.sha256(aws("sts", "get-caller-identity")["Account"].encode()).hexdigest()


def price():
    # Public price list, Linux shared tenancy, no licensed software, on demand only.
    filters = ["instanceType=" + HOST, "regionCode=" + REGION, "tenancy=Shared", "operatingSystem=Linux",
               "preInstalledSw=NA", "capacitystatus=Used", "operation=RunInstances"]
    products = aws("pricing", "get-products", "--service-code", "AmazonEC2", "--filters",
                   *["Type=TERM_MATCH,Field=" + f.replace("=", ",Value=") for f in filters])["PriceList"]
    rates = {float(p["pricePerUnit"]["USD"]) for product in products
             for term in (json.loads(product) if isinstance(product, str) else product)["terms"]["OnDemand"].values()
             for p in term["priceDimensions"].values() if p["unit"] == "Hrs"}
    require(rates == {RATE}, f"review changed or missing price {rates}")


def policy(name):
    bucket = "arn:aws:s3:::" + name
    return json.dumps({"Version": "2012-10-17", "Statement": [
        {"Effect": "Allow", "Action": ["s3:ListBucket", "s3:GetBucketLocation", "s3:ListBucketMultipartUploads"],
         "Resource": bucket},
        {"Effect": "Allow", "Action": "s3:GetObject", "Resource": bucket + "/in/*"},
        {"Effect": "Allow", "Action": "s3:PutObject", "Resource": bucket + "/out/*"},
        {"Effect": "Allow", "Action": ["s3:GetObject", "s3:PutObject", "s3:DeleteObject", "s3:AbortMultipartUpload",
         "s3:ListMultipartUploadParts"], "Resource": [bucket + "/" + e + "-s3-long/*" for e in
          ("magpie", "spurdb-iceberg", "spurdb-parquet", "spurdb-iceberg-steady", "spurdb-parquet-steady")]}]})


class Session:
    def __init__(self, folder):
        self.folder = folder.resolve()
        self.state = self.folder / "state.json"
        self.info = read(self.state) if self.state.exists() else {}
        self.name = self.info.get("run")
        if self.name:
            require(re.fullmatch("magpie-release-[a-f0-9]{24}", self.name), "invalid session")
            require(identity() == self.info["account"], "wrong AWS account")

    def update(self, **values):
        self.info.update(values)
        save(self.state, self.info)

    def up(self, ref, dry=False):
        require(not self.info, "existing session, use watch or down")
        self.folder.mkdir(parents=True, exist_ok=False)
        self.name = n = "magpie-release-" + secrets.token_hex(12)
        plan, files = package(self.folder, ref, n, dry)
        print(n, plan["commit"], "SpurDB", *plan["versions"], flush=True)
        price()
        vpc = aws("ec2", "describe-vpcs", "--filters", "Name=is-default,Values=true")["Vpcs"][0]["VpcId"]
        subnet = aws("ec2", "describe-subnets", "--filters", "Name=vpc-id,Values=" + vpc,
                     "Name=availability-zone,Values=us-east-1a")["Subnets"][0]["SubnetId"]
        ami = aws("ssm", "get-parameter", "--name",
                  "/aws/service/ami-amazon-linux-latest/al2023-ami-kernel-default-arm64")["Parameter"]["Value"]
        tags = [{"Key": "Project", "Value": "magpie-test"}, {"Key": "Name", "Value": n}]
        tag = lambda *kinds: json.dumps([{"ResourceType": k, "Tags": tags} for k in kinds])
        self.update(run=n, account=identity(), ami=ami, plan_sha256=sha(files["plan.json"]), created=utc())
        aws("s3api", "create-bucket", "--bucket", n)
        self.update(bucket=True)
        aws("s3api", "put-public-access-block", "--bucket", n, "--public-access-block-configuration",
            "BlockPublicAcls=true,IgnorePublicAcls=true,BlockPublicPolicy=true,RestrictPublicBuckets=true")
        aws("s3api", "put-bucket-lifecycle-configuration", "--bucket", n, "--lifecycle-configuration",
            '{"Rules":[{"ID":"release","Status":"Enabled","Filter":{"Prefix":""},"Expiration":{"Days":3},"AbortIncompleteMultipartUpload":{"DaysAfterInitiation":1}}]}')
        for key, path in files.items():
            aws("s3", "cp", "--only-show-errors", path, f"s3://{n}/in/{key}", raw=True)
        group = aws("ec2", "create-security-group", "--group-name", n, "--description", "no inbound",
                    "--vpc-id", vpc, "--tag-specifications", tag("security-group"))["GroupId"]
        self.update(group=group)
        require(aws("ec2", "describe-security-groups", "--group-ids", group)["SecurityGroups"][0]["IpPermissions"] == [],
                "security group has inbound rules")
        trust = '{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Principal":{"Service":"ec2.amazonaws.com"},"Action":"sts:AssumeRole"}]}'
        aws("iam", "create-role", "--role-name", n, "--tags", json.dumps(tags), "--assume-role-policy-document", trust)
        aws("iam", "put-role-policy", "--role-name", n, "--policy-name", "run", "--policy-document", policy(n))
        aws("iam", "create-instance-profile", "--instance-profile-name", n, "--tags", json.dumps(tags))
        aws("iam", "add-role-to-instance-profile", "--instance-profile-name", n, "--role-name", n)
        boot = self.folder / "boot.sh"
        boot.write_text((HERE / "release-boot.sh").read_text().replace("@BUCKET@", n).replace("@SHA@", sha(files["SHA256SUMS"])))
        self.update(launch=utc(), boot_sha256=sha(boot))
        for attempt in range(20):
            try:
                response = aws("ec2", "run-instances", "--image-id", ami, "--instance-type", HOST,
                    "--count", "1", "--client-token", n, "--iam-instance-profile", "Name=" + n,
                    "--network-interfaces", f"DeviceIndex=0,SubnetId={subnet},Groups={group},AssociatePublicIpAddress=true,DeleteOnTermination=true",
                    "--metadata-options", "HttpTokens=required,HttpEndpoint=enabled,HttpPutResponseHopLimit=1",
                    "--instance-initiated-shutdown-behavior", "terminate", "--user-data", "file://" + str(boot),
                    "--block-device-mappings", '[{"DeviceName":"/dev/xvda","Ebs":{"VolumeSize":40,"VolumeType":"gp3","DeleteOnTermination":true,"Encrypted":true}}]',
                    "--tag-specifications", tag("instance", "volume", "network-interface"))
                self.update(instance=response["Instances"][0]["InstanceId"])
                return
            except CloudError as ex:
                if attempt == 19 or "InvalidParameterValue" not in str(ex):
                    raise
                time.sleep(10)

    def status(self):
        n = self.name
        data = aws("s3api", "list-objects-v2", "--bucket", n, "--prefix", "out/status")
        if not data.get("Contents"):
            return {"state": "booting"}
        status = json.loads(aws("s3", "cp", "--only-show-errors", f"s3://{n}/out/status", "-", raw=True))
        require(status["state"] in ("ready", "running", "failed", "complete") and
                re.fullmatch(r"[a-zA-Z0-9./ _-]{1,128}", status["step"]), "invalid status")
        save(self.folder / "status.json", status)
        return status

    def start(self):
        require(not self.info.get("clean") and self.status()["state"] in ("ready", "booting"), "already started or stopped")
        require(self.info.get("instance") and not self.info.get("ended"), "no active launch")
        aws("s3api", "put-object", "--bucket", self.name, "--key", "start", "--if-none-match", "*")
        self.update(started=utc())

    def watch(self):
        last, absent = None, 0
        while True:
            s = self.status()
            if s != last:
                print(utc(), s["state"], s.get("step", ""), flush=True)
                last = s
            if s["state"] in ("failed", "complete"):
                return s["state"]
            # Also bound the watch if cloud-init never managed to arm its shutdown.
            age = (datetime.now(timezone.utc) - datetime.fromisoformat(self.info["launch"])).total_seconds()
            if age > 8 * 3600 or (s["state"] == "booting" and age > 3600):
                return "deadline"
            # A launch may be briefly invisible to describe-instances.
            absent = 0 if self.instances() else absent + 1
            if absent >= 3:
                return "stopped"
            time.sleep(30)

    def fetch(self):
        s = self.status()
        require(s["state"] == "complete", "fetch requires a verified complete run")
        plan = read(self.folder / "plan.json")
        require(sha(self.folder / "plan.json") == self.info["plan_sha256"] and plan["run"] == self.name, "plan mismatch")
        archive = self.folder / "result.tgz"
        aws("s3", "cp", "--only-show-errors", f"s3://{self.name}/out/result.tgz", archive, raw=True)
        require(sha(archive) == s["sha256"], "archive checksum")
        dest = self.folder / "out"
        if not dest.exists():
            with tempfile.TemporaryDirectory(dir=self.folder) as temp:
                out = Path(temp) / "out"
                out.mkdir()
                with tarfile.open(archive) as tg:
                    for member in tg:
                        if member.isdir():
                            continue
                        path = out / member.name
                        require(member.isfile() and out in path.resolve().parents and member.size < 16 * 2**20,
                                "unsafe result member")
                        path.parent.mkdir(parents=True, exist_ok=True)
                        with path.open("xb") as f:
                            shutil.copyfileobj(tg.extractfile(member), f)
                verify(out, plan)
                out.rename(dest)
        verify(dest, plan)
        self.update(verified=s["sha256"], receipt=sha(dest / "session.json"))
        print("Verified", dest)

    def instances(self):
        return [x["InstanceId"] for r in aws("ec2", "describe-instances", "--filters",
                "Name=client-token,Values=" + self.name)["Reservations"] for x in r["Instances"]
                if x["State"]["Name"] != "terminated"]

    def salvage(self):
        """Keep the steps of a run that failed, unverified and private, before its bucket is deleted."""
        key, dest = "out/unverified.tgz", self.folder / "unverified.tgz"
        if dest.exists() or aws("s3api", "head-bucket", "--bucket", self.name, missing=("404",)) is None:
            return
        if aws("s3api", "list-objects-v2", "--bucket", self.name, "--prefix", key).get("Contents"):
            aws("s3", "cp", "--only-show-errors", f"s3://{self.name}/{key}", dest, raw=True)
            print("The run failed. Its results, NOT verified:", dest)

    def down(self):
        self.salvage()
        n = self.name
        proof = self.folder / "cleanup-proof.json"
        proof.unlink(missing_ok=True)
        ids = self.instances()
        if self.info.get("launch") and not self.info.get("instance") and not ids:
            # RunInstances may have succeeded even when its response never reached the laptop.
            for _ in range(3):
                time.sleep(10)
                ids = self.instances()
                if ids:
                    break
        if self.info.get("instance") and self.info["instance"] not in ids:
            desc = aws("ec2", "describe-instances", "--instance-ids", self.info["instance"],
                       missing=("InvalidInstanceID.NotFound",))
            if desc:
                x = desc["Reservations"][0]["Instances"][0]
                require(x["ClientToken"] == n, "different instance owner")
                if x["State"]["Name"] != "terminated":
                    ids.append(x["InstanceId"])
        if ids:
            aws("ec2", "terminate-instances", "--instance-ids", *ids)
            aws("ec2", "wait", "instance-terminated", "--instance-ids", *ids)
        require(not self.instances(), "instance still live")
        self.update(ended=self.info.get("ended", utc()))
        missing = ("NoSuchEntity",)
        profile = ["--instance-profile-name", n]
        role = ["--role-name", n]
        aws("iam", "remove-role-from-instance-profile", *profile, *role, missing=missing)
        aws("iam", "delete-instance-profile", *profile, missing=missing)
        aws("iam", "delete-role-policy", *role, "--policy-name", "run", missing=missing)
        aws("iam", "delete-role", *role, missing=missing)
        tagged = ["--filters", "Name=tag:Name,Values=" + n]
        for sg in aws("ec2", "describe-security-groups", *tagged)["SecurityGroups"]:
            require(sg["GroupName"] == n, "foreign group")
            aws("ec2", "delete-security-group", "--group-id", sg["GroupId"])
        if aws("s3api", "head-bucket", "--bucket", n, missing=("404",)) is not None:
            if not self.info.get("bucket"):
                # If CreateBucket lost its reply we could not yet have uploaded anything.
                require(not aws("s3api", "list-objects-v2", "--bucket", n).get("Contents"), "unknown bucket ownership")
            # A new bucket with versioning off. No wildcard in a shared bucket.
            require(not aws("s3api", "get-bucket-versioning", "--bucket", n).get("Status"), "versioning changed")
            aws("s3", "rm", "--recursive", "--only-show-errors", "s3://" + n + "/", raw=True)
            for item in aws("s3api", "list-multipart-uploads", "--bucket", n).get("Uploads", []):
                aws("s3api", "abort-multipart-upload", "--bucket", n, "--key", item["Key"], "--upload-id", item["UploadId"])
            versions = aws("s3api", "list-object-versions", "--bucket", n)
            require(not versions.get("Versions") and not versions.get("DeleteMarkers")
                    and not aws("s3api", "list-multipart-uploads", "--bucket", n).get("Uploads"), "bucket not empty")
            aws("s3api", "delete-bucket", "--bucket", n)
        checks = {"live": self.instances(), "volumes": aws("ec2", "describe-volumes", *tagged)["Volumes"],
                  "interfaces": aws("ec2", "describe-network-interfaces", *tagged)["NetworkInterfaces"],
                  "groups": aws("ec2", "describe-security-groups", *tagged)["SecurityGroups"],
                  "profile_absent": aws("iam", "get-instance-profile", *profile, missing=missing) is None,
                  "role_absent": aws("iam", "get-role", *role, missing=missing) is None,
                  "bucket_absent": aws("s3api", "head-bucket", "--bucket", n, missing=("404",)) is None}
        require(all(value is True if k.endswith("_absent") else value == [] for k, value in checks.items()),
                "cleanup not proved, retry down")
        save(proof, dict(run=n, at=utc(), checks=checks, launch=self.info.get("launch"), ended=self.info["ended"],
                         boot_sha256=self.info.get("boot_sha256"), ami=self.info["ami"], region=REGION))
        self.update(clean=True, proof_sha256=sha(proof))
        print("Cleanup verified", proof)


def estimate():
    fair = 0
    for pieces in ("", "pieces-on"):
        for profile in PROFILES:
            m = read(ROOT / "results/fair" / OLD / pieces / f"manifest-{profile}-nodocker.json")
            [step] = [s for s in m["steps"] if s["step"] == "magpie:zstd9-b1048576"]
            require(not step["codes"] and step["exit"] == 0, "invalid F105 step")
            fair += step["seconds"]
    steps = {}
    for machine in ("c", "d", "j"):
        for line in (ROOT / f"results/spurdb-2026-12-12/{machine}/steps.txt").read_text().splitlines():
            m = re.search(r" end (\d+)-.* exit 0 after (\d+) s$", line)
            if m:
                steps[m[1]] = int(m[2])
    # 060 includes the invalid Magpie stores. Charge 0602 again. 040..044 include the extra OS variant.
    local = sum(steps[k] for k in "040 041 042 043 044 050 0601 060 0602 090 091".split())
    eight = sum(steps[k] for k in "081 082 0822".split())
    s3 = sum(steps[k] for k in "120 084 085 092".split())
    steady = sum(steps[k] for k in "052 053 0821 110".split())
    hours = (fair + local + eight + s3 + steady) / 3600
    print(f"Saved step proxies in seconds: F105 {fair:.3f}, F145 local {local}, 8 CPU {eight}, S3 {s3}, steady {steady}.")
    print(f"One SpurDB version: {hours:.2f} h plus setup, gates and trace view. With 1 h allowance: {hours+1:.2f} h.")
    for h in (hours, hours + 1, 8):
        print(f"{h:.2f} h x USD {RATE} = USD {h * RATE:.2f} compute. With IPv4 and 40 GiB gp3: "
              f"USD {h * (RATE + .005 + 40 * .08 / 720):.2f} before S3, transfer and taxes.")


def report(folder, stage=False):
    out = folder / "out"
    state = read(folder / "state.json")
    plan = read(folder / "plan.json")
    require(not plan["dry"] and state.get("clean") and read(folder / "cleanup-proof.json")["run"] == plan["run"]
            and sha(folder / "cleanup-proof.json") == state["proof_sha256"]
            and sha(folder / "plan.json") == state["plan_sha256"] and sha(folder / "result.tgz") == state["verified"]
            and sha(out / "session.json") == state["receipt"]
            and plan["inputs"] == inputs(ROOT), "unverified release")
    verify(out, plan)
    report_dir = folder / "report"
    subprocess.run(["node", "bench/readme-check.mjs", "--release", out, report_dir], check=True)
    for v in plan["versions"]:
        tables = subprocess.check_output([sys.executable, "bench/spurdb/report.py", out / "spur", "release", v], text=True)
        title = (f"# SpurDB {v} and Magpie {plan['commit'][:12]}\n\n"
                 f"All rows share session {plan['run']}, started {plan['created']}. "
                 "Question times are median / p95 milliseconds. A difference under 10% is a tie. "
                 "Each row compares default Magpie (pieces on) to the better SpurDB format. "
                 "SpurDB acknowledges S3 writes after upload. Magpie acknowledges on local disk.\n")
        (report_dir / f"SpurDB-{v}.md").write_text(title + tables)
    if stage:
        # Allow-list the verified payload and generated tables. Never copy logs, user data or the state directory.
        dest = ROOT / "results/release" / plan["run"]
        dest.parent.mkdir(parents=True, exist_ok=True)
        require(not dest.exists(), "release folder already exists")
        with tempfile.TemporaryDirectory(dir=dest.parent) as tmp:
            new = Path(tmp) / "out"
            for name in ["session.json", *read(out / "session.json")["files"]]:
                (new / name).parent.mkdir(parents=True, exist_ok=True)
                shutil.copyfile(out / name, new / name)
            verify(new, plan)
            shutil.copyfile(folder / "cleanup-proof.json", new / "cleanup-proof.json")
            for name in ["ROWS.md", *[f"SpurDB-{v}.md" for v in plan["versions"]]]:
                shutil.copyfile(report_dir / name, new / name)
            new.rename(dest)
        print("Review before committing", dest)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("action", choices=["all", "up", "run", "watch", "fetch", "down", "estimate", "report", "stage"])
    parser.add_argument("commit", nargs="?")
    args = parser.parse_args()
    action = args.action
    if action == "estimate":
        return estimate()
    require(bool(os.environ.get("NOTES")) and Path(os.environ["NOTES"]).is_absolute(), "export NOTES to a new absolute folder outside the repo")
    folder = Path(os.environ["NOTES"]).resolve()
    require(ROOT != folder and ROOT not in folder.parents, "keep notes outside the repo")
    if action in ("report", "stage"):
        return report(folder, action == "stage")
    s = Session(folder)
    if action in ("up", "all"):
        require(not s.info, "existing session, use watch or down")
        require(args.commit, "give a release commit")
        try:
            s.up(args.commit)
        except Exception:
            if s.info:
                s.down()
            raise
        if action == "up":
            return
    require(s.name, "no session")
    if action == "all":
        s.start()
        end = s.watch()
        if end != "complete":
            s.down()
            raise ValueError("worker " + end)
        s.fetch()
        s.down()
        report(folder)
    elif action == "watch":
        require(s.watch() == "complete", "worker stopped")
    else:
        {"run": s.start, "fetch": s.fetch, "down": s.down}[action]()


if __name__ == "__main__":
    try:
        main()
    except (Exception, KeyboardInterrupt) as error:
        print("release stopped:", re.sub(r"\d{12}", "<account>", str(error)), file=sys.stderr)
        print("Keep NOTES. Reconnect with watch and fetch. Always finish with down.", file=sys.stderr)
        sys.exit(1)
