#!/bin/bash
# time.sh <old magpie-server> <new magpie-server> <store>...: wall and CPU time, peak memory, and the same bytes from both builds.
# The stores are copied first. F188 used a store of data/small (90,000 traces), one of 400,000 traces, and the two of gen.py.
exec python3 -I "$(dirname "$0")/time.py" "$@"
