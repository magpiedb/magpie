#!/bin/bash
# time.sh <old magpie-server or tree> <new magpie-server or tree> : wall ms of one run diff, median, old and new in turns.
# The stores are made once by /tmp/hunt/agents/fixdiff/gen.py (st-long) and live.py (st-live) and a copy of the hunters' bigst (st-big).
bin() { if [ -d "$1" ]; then echo "$1/target/release/magpie-server"; else echo "$1"; fi; }
exec python3 "$(dirname "$0")/time.py" "$(bin "$1")" "$(bin "$2")" "${3:-/tmp/hunt/agents/fixdiff}"
