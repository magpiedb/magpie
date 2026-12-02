#!/bin/zsh
cd "$(dirname "$0")/../../.."
for P in small real-wildchat; do for M in off on; do results/disk-nonrepeat/load.sh base $P $M || echo "FAIL $P $M"; done; done
echo BASE-DONE
