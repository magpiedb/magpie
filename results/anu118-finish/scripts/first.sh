#!/bin/bash
# The first look: the old stores, main against the new code, and the threads of the walk. usage: first.sh
. "$(dirname "$0")/lib.sh"
for s in small heavy real-swe-smith; do old_store $s; done
for s in small heavy real-swe-smith; do
  one "first-main-$s" main "$s"
  one "first-new-$s" new "$s"
  for w in 1 2 4 8; do one "first-w$w-$s" new "$s" MAGPIE_UPGRADE_WORKERS=$w; done
  auto "first-auto-main-$s" main "$s"; auto "first-auto-new-$s" new "$s"
done
echo FIRST DONE
