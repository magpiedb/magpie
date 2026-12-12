cd /tmp/rel-bar; N=~/magpie-work-notes/2026-12-12/release-bar; B=/tmp/rel-bar/own/magpie-server; ST=$N/own.status; : > $ST
late() { [ $(date +%H%M) -ge 1915 ]; }
t() { late && { echo "$1 skipped: late" >> $ST; return; }; local n=$1; shift; "$@" > $N/own-$n.log 2>&1; echo "$(date +%T) $n exit $?" >> $ST; }
run() { t $1-$2 python3 -I scripts/kill_check.py $B stores/$1 --work /tmp/rel-bar/work-killown ${@:3}; }
run kill-pieces pieces --pieces; run kill-pieces plain; run kill-one plain; run kill-one pieces --pieces; run kill-long plain; run kill-long pieces --pieces; run kill-tenants plain --tenants; run kill-tenants pieces --tenants --pieces
t back zsh scripts/a6_back.sh $B own; t backup zsh scripts/a7_backup.sh $B own; t s3 zsh scripts/a8_s3.sh $B own
rm -rf stores/own-one stores/own-pieces stores/own-tenants
t load-one python3 -I scripts/kill_load.py $B stores/own-one 6 --long; t load-pieces python3 -I scripts/kill_load.py $B stores/own-pieces 4 --pieces --long; t load-tenants python3 -I scripts/kill_load.py $B stores/own-tenants 2 --tenants --long
B=/tmp/rel-bar/srv010/magpie-server-0.1.0-macos-arm64/magpie-server
run own-one by010; run own-pieces by010 --pieces; run own-tenants by010 --tenants
echo end >> $ST
