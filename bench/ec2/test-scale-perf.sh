#!/bin/bash
# Test of scale-perf.sh with a fake `perf` and `top` (no Linux perf needed; macOS or Linux):
#   bash bench/ec2/test-scale-perf.sh
# A fake load runs as `scale-ab.sh` runs it: a wrapper (as /usr/bin/time -v) whose command line also holds
# `magpie-scale-<sha> run`, and its child, the load. The watcher must give perf the PID of the load, not of the
# wrapper (ANU-89: every profile of the A/B run of 2026-12-11 held 0 samples, the process `time` only).
# Exit 0 when every check passes.
set -uo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
T=$(mktemp -d)
pids=()
trap 'for p in "${pids[@]}"; do kill "$p" 2> /dev/null; done; rm -rf "$T"' EXIT
mkdir -p "$T/bin" "$T/out" "$T/load"
# the load: bash under the name of the build (a link: macOS kills a copy of a system binary), so that
# `magpie-scale-<sha> run` reads the script ./run (a sleep); its process name is the name of the link
ln -s "$(command -v bash)" "$T/bin/magpie-scale-0123456789ab"
echo 'sleep 30' > "$T/load/run"
# the wrapper: runs the load as its child and waits, as `time` does
printf '#!/bin/bash\n"$@"\n' > "$T/bin/timewrap"
cat > "$T/bin/perf" <<FAKE
#!/bin/bash
# fake perf: record writes the PID it was given; report refuses a --sort key that perf 6.1 does not have (perf takes
# a key by its first letters, util/sort.c: \`sym\` is \`symbol\`; a thread is \`pid\`, and \`tid\` is no key: the reports
# by thread of the 1 B run of 2026-12-12 were empty) and prints one line
if [ "\$1" = report ]; then
  while [ \$# -gt 0 ]; do
    if [ "\$1" = --sort ]; then
      for k in \$(echo "\$2" | tr , ' '); do
        ok=""; for d in pid comm dso symbol parent cpu socket srcline srcfile weight local_weight transaction trace sym_size dso_size cgroup cgroup_id time addr; do
          case \$d in "\$k"*) ok=1 ;; esac; done
        [ -n "\$ok" ] || { echo "Error: Unknown --sort key: \\\`\$k'" >&2; exit 255; }
      done
    fi
    shift
  done
  echo "    50.00%  fake report"; exit 0
fi
[ "\$1" = record ] || exit 0
while [ \$# -gt 0 ]; do [ "\$1" = -p ] && echo "\$2" >> "$T/perf-pids"; shift; done
FAKE
printf '#!/bin/bash\necho fake top\n' > "$T/bin/top"
chmod +x "$T/bin/perf" "$T/bin/top" "$T/bin/timewrap"
log=$T/out/load.log
printf '[  10s] spans     1000 traces 10\n[  20s] spans     5000 traces 40\n' > "$log"
(cd "$T/load" && exec bash "$T/bin/timewrap" "$T/bin/magpie-scale-0123456789ab" run) &
wrapper=$!
pids+=("$wrapper")
load=""
for i in $(seq 1 50); do load=$(pgrep -P "$wrapper" | head -1); [ -n "$load" ] && break; sleep 0.1; done
[ -n "$load" ] && pids+=("$load")
# the watcher, with a profile at 1000 spans; the load is stopped once perf was called
PATH="$T/bin:$PATH" SCALE_PERF_OUT="$T/out" bash "$HERE/scale-perf.sh" t "$log" 1000 &
watcher=$!
pids+=("$watcher")
for i in $(seq 1 100); do [ -s "$T/perf-pids" ] && break; sleep 0.1; done
kill "$load" "$wrapper" 2> /dev/null
for i in $(seq 1 100); do kill -0 "$watcher" 2> /dev/null || break; sleep 0.2; done
fails=0
check() { if eval "$2"; then echo "ok   $1"; else echo "FAIL $1"; fails=$((fails + 1)); fi; }
check "the fake load runs as a child of the wrapper (pid $load)" '[ -n "$load" ]'
check "perf was called" '[ -s "$T/perf-pids" ]'
got=$(sort -u "$T/perf-pids" 2> /dev/null | tr '\n' ' ')
check "perf got the PID of the load ($load), not of the wrapper ($wrapper): got $got" '[ "$got" = "$load " ]'
check "the notes name the PID of the load" 'grep -q "load pid $load;" "$T/out/perf-t.notes"'
check "the watcher ended after the load" '! kill -0 "$watcher" 2> /dev/null'
for r in flat-by-thread flat dwarf-callers dwarf-by-thread; do
  check "the report $r is not empty (perf took its --sort keys)" '[ -s "$T/out/perf-t-1000-$r.txt" ]'
done
[ "$fails" = 0 ] && echo "all checks passed" || echo "$fails check(s) failed"
exit $((fails > 0))
