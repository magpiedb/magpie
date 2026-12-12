#!/bin/bash
# Puts steps into the queue of a machine: M=a bench/spurdb/steps.sh <file>. A file has one step per line: a name
# (the steps run in the order of their names, each alone on the machine: queue.sh), a space, then a shell command.
# The files of the run of 2026-12-12 are in bench/spurdb/steps/.
set -euo pipefail
cd "$(dirname "$0")"
[ -f "$1" ] || { echo "no file $1" >&2; exit 2; }
b=$(grep -vE '^ *(#|$)' "$1" | python3 -c '
import base64, sys
o = ["set -e", "mkdir -p /mnt/nvme/queue", "cd /mnt/nvme/queue"]
for l in sys.stdin:
    n, c = l.rstrip("\n").split(" ", 1)
    o.append(f"echo {base64.b64encode(c.encode()).decode()} | base64 -d > .{n} && mv .{n} {n}")
print("\n".join(o + ["ls /mnt/nvme/queue"]))')
./aws.sh ssm "$b"
