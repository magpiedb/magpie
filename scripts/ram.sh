#!/bin/sh
# Runs a test command with its temporary folder on a RAM disk: the stores of the tests are then in memory.
#
#   scripts/ram.sh cargo test --release -p magpiedb --test purge
#
# On macOS each commit waits for a full flush of the drive (F_FULLFSYNC), and every session on the machine waits for the
# same drive: most of the time of a test file is this wait. The tests stop a process, never the power, so a flush of the
# drive proves nothing in them. CI does the same with /dev/shm.
#
# Not for a timed run (AGENTS.md, rule 2), and not for `load_memory`: its stores are several GB.
# RAM_MB: the size (default 6144). Memory is used only for blocks that were written. MAGPIE_DISK_TMPDIR: the old TMPDIR.
set -eu
[ $# -gt 0 ] || { sed -n '2,4p' "$0" >&2; exit 2; }
MAGPIE_DISK_TMPDIR=${TMPDIR:-/tmp}
device=
if [ "$(uname)" = Darwin ]; then dir=$(mktemp -d "${TMPDIR:-/tmp}/magpie-ram.XXXXXX"); else dir=$(mktemp -d /dev/shm/magpie-ram.XXXXXX); fi
clean() {
  [ -z "$device" ] || hdiutil detach -force -quiet "$device" || echo "ram.sh: still there: hdiutil detach -force $device" >&2
  rm -rf "$dir"
}
trap clean EXIT
trap 'exit 130' INT
trap 'exit 143' TERM HUP
if [ "$(uname)" = Darwin ]; then
  device=$(hdiutil attach -nomount "ram://$((${RAM_MB:-6144} * 2048))" | awk '{print $1}')
  # APFS, as on the drive of a Mac: HFS+ keeps the time of a file in whole seconds.
  newfs_apfs -v magpie-ram "$device"
  volume=$(diskutil list | awk -v store="${device#/dev/}" '$1 == "Physical" && $3 == store { found = 1 } found && /APFS Volume/ { print $NF; exit }')
  mount -t apfs -o nobrowse,owners "/dev/$volume" "$dir"  # without `owners` a test cannot mount a disk image in it
fi
export MAGPIE_DISK_TMPDIR
TMPDIR=$dir "$@"
