#!/bin/bash
# After extra.sh: the memory from which the rebuild uses several threads, a long write log in a small container, a full disk.
. "$(dirname "$0")/lib.sh"
"$J/containers.sh" 6G small 8G small 1G small-tail 2G small-tail 4G small-tail 2G heavy-tail
"$J/full-disk.sh" > $O/full-disk.txt 2>&1; cat $O/full-disk.txt
echo LAST DONE
