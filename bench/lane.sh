# Shared shell code of every harness run.sh (bash), sourced first:  . "$HERE/../lane.sh"
#
# The run root (review RB1): every invocation, by hand or in bench/run-fair.sh, makes its OWN fresh folder with mktemp
# (bench/<engine>/.data/run-XXXXXXXX) and keeps its path in memory. The store, the state files, the logs and the run
# token are inside it. At the end it deletes that folder, and only that folder (KEEP_STORES=1 keeps it; then remove it
# by hand). Nothing that existed before is ever reused, taken over or deleted.
#
# Containers (review RB1): a container is removed only by the id that Docker itself wrote into a cidfile of this run
# root (docker run --cidfile "$(lane_cidfile)"): never by a name, a label or a listing. The Docker daemon is never
# stopped. A removal that cannot be checked is a failed cleanup: exit 97, and the run root is kept (a container may
# still use it).
#
# The server lane: ONE container limit for every server engine: SERVER_MEM (default 6g) and SERVER_CPUS (default 8),
# swap off. A harness sizes its engine's own budgets (heap, buffers) from lane_mib. lane_record writes what Docker
# applied (image digest, platform, limits) for the result file (runtimeFields).
SERVER_MEM=${SERVER_MEM:-6g}
SERVER_CPUS=${SERVER_CPUS:-8}
FAIR_RUN_ID=${FAIR_RUN_ID:-solo-$$-$(date +%s)}
export SERVER_MEM SERVER_CPUS FAIR_RUN_ID
LANE_ARGS=(--memory "$SERVER_MEM" --memory-swap "$SERVER_MEM" --cpus "$SERVER_CPUS" --label magpie.fair=1 --label "magpie.fair.run=$FAIR_RUN_ID")

# fair_root_start <harness dir>: the run root, the run token, FAIR_STORE (not created: the engine or the harness makes
# it), the EXIT trap. bench/run-fair.sh gives FAIR_ROOT_REPORT: the root's path is written there at once, so the runner
# can clean up the containers of a step that was killed before its trap ran.
fair_root_start() {
  mkdir -p "$1/.data"
  FAIR_RUN_ROOT=$(mktemp -d "$1/.data/run-XXXXXXXX") || { echo "fair: mktemp failed" >&2; exit 2; }
  printf '%s\n' "$FAIR_RUN_ID" > "$FAIR_RUN_ROOT/.fair-run"
  FAIR_STORE=$FAIR_RUN_ROOT/store
  export FAIR_RUN_ROOT FAIR_STORE
  [ -z "${FAIR_ROOT_REPORT:-}" ] || printf '%s\n' "$FAIR_RUN_ROOT" > "$FAIR_ROOT_REPORT"
  trap 'fair_exit $?' EXIT
}

# A new cidfile path in the run root, for one `docker run --cidfile`.
lane_cidfile() { mktemp -u "$FAIR_RUN_ROOT/cid.XXXXXXXX"; }

# Removes the containers whose ids Docker wrote into the cidfiles of a run root ($1, default this run's), then checks
# each one by its id: gone, with a docker call that succeeded. Returns 1 when any of them cannot be shown gone.
lane_rm() {
  local root=${1:-$FAIR_RUN_ROOT} f id left ok=0
  for f in "$root"/cid.*; do
    [ -e "$f" ] || continue
    id=$(cat "$f") || { echo "lane: cannot read $f" >&2; ok=1; continue; }
    [ -n "$id" ] || continue # docker run failed before it made a container
    lane_daemon || return 1 # "gone" on another daemon proves nothing (review TM1)
    docker rm -f "$id" >/dev/null 2>&1 || true # "no such container" is fine: the check below decides
    if ! left=$(docker ps -aq --no-trunc --filter "id=$id"); then echo "lane: docker ps failed: container $id not shown gone" >&2; ok=1
    elif [ -n "$left" ]; then echo "lane: container $id is still there" >&2; ok=1; fi
  done
  return $ok
}

# The Docker daemon must be the run's (bench/run-fair.sh docker_freeze sets FAIR_DOCKER_ID; a run by hand has none).
lane_daemon() {
  [ -z "${FAIR_DOCKER_ID:-}" ] || [ "$(docker info -f '{{.ID}}' 2>/dev/null)" = "$FAIR_DOCKER_ID" ] \
    || { echo "lane: the Docker daemon is not the run's ($FAIR_DOCKER_ID)" >&2; return 1; }
}

# The EXIT trap: $1 = the harness's own status, passed in (review RM1: never re-made with a failing command under
# set -e). The containers of the run go first; then the run root, unless KEEP_STORES=1 or the cleanup failed.
fair_exit() {
  local rc=$1
  trap - EXIT
  if ! lane_rm; then
    echo "fair: CLEANUP_FAILED: the containers of $FAIR_RUN_ROOT are not shown gone; the root is kept" >&2
    exit 97
  fi
  if [ "${KEEP_STORES:-0}" = 1 ]; then echo "fair: kept $FAIR_RUN_ROOT (KEEP_STORES=1): remove it by hand" >&2
  else rm -rf "$FAIR_RUN_ROOT"; fi
  exit "$rc"
}

# The container memory in MiB (6g -> 6144), for the budgets inside it.
lane_mib() {
  case "$SERVER_MEM" in
    *g) echo $(( ${SERVER_MEM%g} * 1024 )) ;;
    *m) echo "${SERVER_MEM%m}" ;;
    *) echo "SERVER_MEM must be <n>g or <n>m, not $SERVER_MEM" >&2; return 2 ;;
  esac
}

# fair_rest <harness dir> [<container id>]: the disk snapshot of the store at rest (reviews RB5, TB3), between the load
# and the queries. bench/fair-disk.mjs `rest` waits for nothing: it refuses while the load process still runs; a server's
# container it stops itself (docker stop -t 300) and records the real shutdown outcome, which the gate checks. Then the
# container is started again (the queries start on a fresh server process).
fair_rest() {
  node "$1/../fair-disk.mjs" rest "$FAIR_STORE.ingest.json" ${2:+--container "$2"} || return 1
  [ -z "${2:-}" ] || docker start "$2" >/dev/null || { echo "fair: docker start $2 failed" >&2; return 1; }
}

# lane_record <container id> <file>: the image reference, image id, repo digests, platform, and the memory/CPU limits as
# Docker applied them, plus the Docker daemon (its id and endpoint, CPUs, memory, server version). Fails when the limits
# are not the lane's or the daemon is not the run's.
lane_record() {
  local img
  lane_daemon || return 1
  img=$(docker inspect -f '{{.Image}}' "$1") || return 1
  node -e '
    const { execFileSync } = require("node:child_process"); const fs = require("node:fs");
    const [id, img, out] = process.argv.slice(1);
    const j = (args) => JSON.parse(execFileSync("docker", args, { encoding: "utf8" }));
    const [c] = j(["inspect", id]); const [i] = j(["image", "inspect", img]); const vm = j(["info", "-f", "{{json .}}"]);
    const mib = { g: 1024, m: 1 }; const m = /^(\d+)([gm])$/.exec(process.env.SERVER_MEM);
    const want = { memory_bytes: Number(m[1]) * mib[m[2]] * 1048576, nano_cpus: Math.round(Number(process.env.SERVER_CPUS) * 1e9) };
    const rec = { id: c.Id, name: c.Name.replace(/^\//, ""), image_ref: c.Config.Image, image_id: c.Image, repo_digests: i.RepoDigests,
      platform: [i.Os, i.Architecture, i.Variant].filter(Boolean).join("/"),
      memory_bytes: c.HostConfig.Memory, memory_swap_bytes: c.HostConfig.MemorySwap, nano_cpus: c.HostConfig.NanoCpus,
      lane: { server_mem: process.env.SERVER_MEM, server_cpus: process.env.SERVER_CPUS, run: process.env.FAIR_RUN_ID },
      docker_vm: { id: vm.ID, host: process.env.DOCKER_HOST ?? null, ncpu: vm.NCPU, mem_total_bytes: vm.MemTotal, server_version: vm.ServerVersion, os: vm.OperatingSystem } };
    if (rec.memory_bytes !== want.memory_bytes || rec.memory_swap_bytes !== want.memory_bytes || rec.nano_cpus !== want.nano_cpus)
      throw new Error(`container ${rec.id}: limits ${rec.memory_bytes}/${rec.memory_swap_bytes}/${rec.nano_cpus} are not the lane ${JSON.stringify(want)}`);
    fs.writeFileSync(out, JSON.stringify(rec, null, 1));
  ' "$1" "$img" "$2"
}
