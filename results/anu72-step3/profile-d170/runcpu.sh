#!/bin/zsh
cd /Users/anuragojha/.t3/worktrees/magpie/t3-55d1deb8
P=0; [ $2 = on ] && P=1
L=${3:-$2}
S=/tmp/prof/index/$1-$L; rm -rf $S; mkdir -p /tmp/prof/index
( MAGPIE_BENCH_PIECES=$P /usr/bin/time -l ${BIN:-/tmp/prof/magpie-bench} ingest data/$1 $S zstd9-b1048576 > /tmp/prof/$1-$L-ingest.txt 2> /tmp/prof/$1-$L-time.txt ) &
sleep 0.3
PID=$(pgrep -n -f "ingest data/$1 $S ")
python3 /tmp/prof/cpu.py $PID /tmp/prof/$1-$L.cpu.json &
CP=$!
wait; 
rm -rf $S
python3 - $1 $L <<'PY'
import json, re, sys
s, m = sys.argv[1:]
t = open(f'/tmp/prof/{s}-{m}-time.txt').read()
real = float(re.search(r'([\d.]+) real', t).group(1)); user = float(re.search(r'([\d.]+) user', t).group(1)); sys_ = float(re.search(r'([\d.]+) sys', t).group(1))
d = json.load(open(f'/tmp/prof/{s}-{m}.cpu.json'))
named = {k: v for k, v in d.items() if v >= 0.05}
rest = user + sys_ - sum(d.values())
ing = re.search(r'"ingest_seconds":([\d.]+)', open(f'/tmp/prof/{s}-{m}-ingest.txt').read()).group(1)
print(f"{s} {m}: wall {float(ing):.1f} s; CPU {user+sys_:.1f} s = " + ", ".join(f"{k} {v:.1f}" for k, v in sorted(named.items(), key=lambda x: -x[1])) + f", rest (index threads, merges, other) {rest:.1f}")
json.dump({"wall": float(ing), "cpu": user + sys_, "threads": d, "rest": rest}, open(f'/tmp/prof/{s}-{m}.cpu-all.json', 'w'))
PY
