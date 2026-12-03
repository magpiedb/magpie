# The server lane of the fair re-run (ANU-70, bench/FAIR-RUN.md "Resources"). Sourced (bash) by every
# bench/<server engine>/run.sh:   . "$HERE/../lane.sh"
# - ONE container limit for every server engine: SERVER_MEM (default 6g) and SERVER_CPUS (default 8), swap off
#   (--memory-swap = --memory). A harness sizes its engine's own budgets (heap, buffers) from lane_mib.
# - Every container of a run has the labels magpie.fair=1 and magpie.fair.run=$FAIR_RUN_ID: cleanup removes only the
#   containers of this run (bench/run-fair.sh, lane_rm), never by name or pattern.
# - lane_record writes what Docker applied (image digest, platform, limits) for the result file (runtimeFields).
SERVER_MEM=${SERVER_MEM:-6g}
SERVER_CPUS=${SERVER_CPUS:-8}
FAIR_RUN_ID=${FAIR_RUN_ID:-solo-$$-$(date +%s)}
export SERVER_MEM SERVER_CPUS FAIR_RUN_ID
LANE_ARGS=(--memory "$SERVER_MEM" --memory-swap "$SERVER_MEM" --cpus "$SERVER_CPUS" --label magpie.fair=1 --label "magpie.fair.run=$FAIR_RUN_ID")

# The container memory in MiB (6g -> 6144), for the budgets inside it.
lane_mib() {
  case "$SERVER_MEM" in
    *g) echo $(( ${SERVER_MEM%g} * 1024 )) ;;
    *m) echo "${SERVER_MEM%m}" ;;
    *) echo "SERVER_MEM must be <n>g or <n>m, not $SERVER_MEM" >&2; return 2 ;;
  esac
}

# Before `docker run --name NAME`: a container of that name may only be a leftover of a fair run that is stopped, or
# one of this run. Anything else (another session's container) stops the harness: it is not ours to remove.
lane_free_name() {
  local st
  st=$(docker inspect -f '{{.State.Running}} {{index .Config.Labels "magpie.fair"}} {{index .Config.Labels "magpie.fair.run"}}' "$1" 2>/dev/null) || return 0
  # shellcheck disable=SC2086
  set -- "$1" $st
  if [ "${3:-}" = 1 ] && { [ "$2" = false ] || [ "${4:-}" = "$FAIR_RUN_ID" ]; }; then
    docker rm -f "$1" >/dev/null
    return 0
  fi
  echo "a container named $1 exists and is not a stopped leftover of a fair run: not ours, stop (remove it by hand if it is yours)" >&2
  exit 2
}

# Removes every container of this run (label magpie.fair.run), then checks that none is left. For the trap of a harness:
# with a failed status it first prints the last lines of each container's log to stderr (bench/run-fair.sh keeps the
# stderr of a real-* profile out of results/).
lane_rm() {
  local rc=${1:-0} ids
  ids=$(docker ps -aq --filter "label=magpie.fair.run=$FAIR_RUN_ID" 2>/dev/null) || return 0
  [ -z "$ids" ] && return 0
  if [ "$rc" != 0 ]; then for i in $ids; do echo "--- docker logs --tail 40 $i" >&2; docker logs --tail 40 "$i" >&2 2>&1 || true; done; fi
  # shellcheck disable=SC2086
  docker rm -f $ids >/dev/null 2>&1 || true
  [ -z "$(docker ps -aq --filter "label=magpie.fair.run=$FAIR_RUN_ID")" ] || { echo "containers of run $FAIR_RUN_ID are still there" >&2; return 1; }
}

# lane_record <container> <file>: the image reference, image id, repo digests, platform, and the memory/CPU limits as
# Docker applied them, plus the Docker VM (CPUs, memory, server version). Fails when the limits are not the lane's.
lane_record() {
  local img
  img=$(docker inspect -f '{{.Image}}' "$1") || return 1
  node -e '
    const { execFileSync } = require("node:child_process"); const fs = require("node:fs");
    const [name, img, out] = process.argv.slice(1);
    const j = (args) => JSON.parse(execFileSync("docker", args, { encoding: "utf8" }));
    const [c] = j(["inspect", name]); const [i] = j(["image", "inspect", img]); const vm = j(["info", "-f", "{{json .}}"]);
    const mib = { g: 1024, m: 1 }; const m = /^(\d+)([gm])$/.exec(process.env.SERVER_MEM);
    const want = { memory_bytes: Number(m[1]) * mib[m[2]] * 1048576, nano_cpus: Math.round(Number(process.env.SERVER_CPUS) * 1e9) };
    const rec = { name: c.Name.replace(/^\//, ""), image_ref: c.Config.Image, image_id: c.Image, repo_digests: i.RepoDigests,
      platform: [i.Os, i.Architecture, i.Variant].filter(Boolean).join("/"),
      memory_bytes: c.HostConfig.Memory, memory_swap_bytes: c.HostConfig.MemorySwap, nano_cpus: c.HostConfig.NanoCpus,
      lane: { server_mem: process.env.SERVER_MEM, server_cpus: process.env.SERVER_CPUS, run: process.env.FAIR_RUN_ID },
      docker_vm: { ncpu: vm.NCPU, mem_total_bytes: vm.MemTotal, server_version: vm.ServerVersion, os: vm.OperatingSystem } };
    if (rec.memory_bytes !== want.memory_bytes || rec.memory_swap_bytes !== want.memory_bytes || rec.nano_cpus !== want.nano_cpus)
      throw new Error(`container ${rec.name}: limits ${rec.memory_bytes}/${rec.memory_swap_bytes}/${rec.nano_cpus} are not the lane ${JSON.stringify(want)}`);
    fs.writeFileSync(out, JSON.stringify(rec, null, 1));
  ' "$1" "$img" "$2"
}
