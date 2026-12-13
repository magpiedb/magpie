#!/bin/bash
# The last runs: a server with --upgrade auto on the two stores that are all write log, and the large store with the program of
# before (one thread).
. "$(dirname "$0")/lib.sh"
until grep -q "OPEN DONE" /var/log/open-small.log; do sleep 10; done
for s in small-tail heavy-tail; do auto "auto-merged-$s" merged "$s"; done
one r1-main-scale12m main scale12m
echo REST DONE
