#!/usr/bin/env python3
"""Strictly local AWS CLI double for test-release.py. No fallback."""
import json
import os
from pathlib import Path
import shutil
import sys

d = Path(os.environ["FAKE_CLOUD"])
args = sys.argv[1:]
if args[0] == "--region":
    assert args[:5] == ["--region", "us-east-1", "--no-cli-pager", "--output", "json"]
    args = args[5:]
service, action, *rest = args
with (d / "calls").open("a") as f:
    print(service, action, file=f)


def opt(key):
    return rest[rest.index(key) + 1]


def error(code):
    sys.exit("fake AWS (" + code + ")")


def obj(path):
    return d / "bucket" / path.split("/", 3)[3] if path.startswith("s3://") else Path(path)


def touch(k):
    (d / k).touch(exist_ok=False)


reply = {}
if action == "get-caller-identity":
    reply = {"Account": "918273645546"}  # not zeros: 0.30000000000000004 of a result holds 12 of them
elif action == "get-products":
    assert "Type=TERM_MATCH,Field=instanceType,Value=m7gd.4xlarge" in rest
    reply = {"PriceList": [json.dumps({"terms": {"OnDemand": {"t": {"priceDimensions": {
        "p": {"unit": "Hrs", "pricePerUnit": {"USD": "0.8543"}}}}}}})]}
elif action == "describe-vpcs":
    reply = {"Vpcs": [{"VpcId": "vpc-test"}]}
elif action == "describe-subnets":
    reply = {"Subnets": [{"SubnetId": "subnet-test"}]}
elif action == "get-parameter":
    reply = {"Parameter": {"Value": "ami-test"}}
elif action == "create-bucket":
    (d / "bucket").mkdir()
    (d / "name").write_text(opt("--bucket"))
elif action == "head-bucket":
    if not (d / "bucket").exists():
        error("404")
elif action == "create-security-group":
    touch("sg")
    reply = {"GroupId": "sg-test"}
elif action == "describe-security-groups":
    reply = {"SecurityGroups": [{"GroupName": (d / "name").read_text(), "GroupId": "sg-test",
                                 "IpPermissions": []}] if (d / "sg").exists() else []}
elif action == "create-role":
    touch("role")
elif action == "create-instance-profile":
    touch("profile")
elif action in ("get-role", "get-instance-profile"):
    if not (d / ("role" if action == "get-role" else "profile")).exists():
        error("NoSuchEntity")
elif action == "run-instances":
    assert opt("--count") == "1" and opt("--instance-type") == "m7gd.4xlarge"
    assert opt("--instance-initiated-shutdown-behavior") == "terminate" and "--key-name" not in rest
    assert "HttpTokens=required" in opt("--metadata-options") and "Groups=sg-test" in opt("--network-interfaces")
    assert opt("--client-token") == (d / "name").read_text()
    boot = Path(opt("--user-data")[7:]).read_text()
    assert "shutdown -h +480" in boot and "AWS_SECRET_ACCESS_KEY" not in boot and "@BUCKET@" not in boot
    touch("live")
    reply = {"Instances": [{"InstanceId": "i-test"}]}
elif action == "describe-instances":
    reply = {"Reservations": [{"Instances": [{"InstanceId": "i-test", "ClientToken": (d / "name").read_text(),
             "State": {"Name": "running" if (d / "live").exists() else "terminated"}}]}]}
elif action == "describe-volumes":
    if (d / "denied").exists():
        error("AccessDenied")
    reply = {"Volumes": []}
elif action == "describe-network-interfaces":
    reply = {"NetworkInterfaces": []}
elif action == "put-object":
    assert opt("--if-none-match") == "*" and opt("--key") == "start"
    if (d / "bucket/start").exists():
        error("PreconditionFailed")
    touch("bucket/start")
elif action == "list-objects-v2":
    key = opt("--prefix")
    exists = (d / "bucket" / key).exists()
    if "--output" in rest:
        print(key if exists else "None")
        sys.exit()
    if exists:
        reply = {"Contents": [{"Key": key}]}
elif action == "cp":
    if "--recursive" in rest:
        assert opt("--recursive") == "s3://" + (d / "name").read_text() + "/in/" and rest[-1] == "in/"
        shutil.copytree(d / "bucket/in", d / "machine/in", dirs_exist_ok=True)
        sys.exit()
    source, dest = [x for x in rest if x != "--only-show-errors"]
    if dest == "-":
        sys.stdout.buffer.write(obj(source).read_bytes())
    else:
        target = obj(dest)
        target.parent.mkdir(parents=True, exist_ok=True)
        temp = target.with_suffix(".tmp")
        shutil.copyfile(obj(source), temp)
        temp.replace(target)
    sys.exit()
elif action == "rm":
    assert rest[-1] == "s3://" + (d / "name").read_text() + "/"
    shutil.rmtree(d / "bucket")
    (d / "bucket").mkdir()
elif action == "delete-bucket":
    (d / "bucket").rmdir()
elif action in ("delete-role", "delete-instance-profile", "terminate-instances", "delete-security-group"):
    (d / {"delete-role": "role", "delete-instance-profile": "profile",
          "terminate-instances": "live", "delete-security-group": "sg"}[action]).unlink(missing_ok=True)
elif action not in ("put-role-policy", "add-role-to-instance-profile", "remove-role-from-instance-profile",
                    "delete-role-policy", "wait", "put-public-access-block", "put-bucket-lifecycle-configuration",
                    "get-bucket-versioning", "list-object-versions", "list-multipart-uploads"):
    error("UnexpectedOperation")
print(json.dumps(reply))
