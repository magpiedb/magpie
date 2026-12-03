# The server lane of the fair re-run (ANU-70, bench/FAIR-RUN.md "Resources"). Sourced (bash) by every
# bench/<server engine>/run.sh:   . "$HERE/../lane.sh"
# - ONE container limit for every server engine: SERVER_MEM (default 6g) and SERVER_CPUS (default 8), swap off
#   (--memory-swap = --memory). A harness sizes its engine's own budgets (heap, buffers) from lane_mib.
# - Ownership: every container of a run has the labels magpie.fair=1 and magpie.fair.run=$FAIR_RUN_ID and a name
#   with the run id in it (lane_name). This file only ever removes a container whose run label is EXACTLY this run's,
#   and only by the immutable id it checked. A container of another run, stopped or not, or one with no label, is
#   refused and reported, never removed. The Docker daemon is never stopped. This Mac is shared: other containers and
#   volumes are not ours.
# - Every docker call is checked: a failed listing, removal or check is a failure (return 1), never "clean".
# - lane_record writes what Docker applied (image digest, platform, limits) for the result file (runtimeFields).
SERVER_MEM=${SERVER_MEM:-6g}
SERVER_CPUS=${SERVER_CPUS:-8}
FAIR_RUN_ID=${FAIR_RUN_ID:-solo-$$-$(date +%s)}
export SERVER_MEM SERVER_CPUS FAIR_RUN_ID
LANE_ARGS=(--memory "$SERVER_MEM" --memory-swap "$SERVER_MEM" --cpus "$SERVER_CPUS" --label magpie.fair=1 --label "magpie.fair.run=$FAIR_RUN_ID")

# The container name of an engine in this run: two runs never share a name.
lane_name() { echo "tracestore-$1-$FAIR_RUN_ID"; }

# The container memory in MiB (6g -> 6144), for the budgets inside it.
lane_mib() {
  case "$SERVER_MEM" in
    *g) echo $(( ${SERVER_MEM%g} * 1024 )) ;;
    *m) echo "${SERVER_MEM%m}" ;;
    *) echo "SERVER_MEM must be <n>g or <n>m, not $SERVER_MEM" >&2; return 2 ;;
  esac
}

# The run label of a container (by id or name), or empty when it has none. Fails when Docker does not answer.
lane_label_of() {
  local v
  v=$(docker inspect --format '{{index .Config.Labels "magpie.fair.run"}}' "$1") || return 1
  [ "$v" = "<no value>" ] && v=
  printf '%s' "$v"
}

# Before `docker run --name NAME`: no container may have the name, or it must be one of THIS run (a leftover of an
# earlier step of the run): that one is removed by the id that was checked, so a container that takes the name in
# the meantime is not touched. Anything else is refused (exit 2): it is not ours to remove.
lane_free_name() {
  local out id running run
  if ! out=$(docker inspect --format '{{.Id}}|{{.State.Running}}|{{index .Config.Labels "magpie.fair.run"}}' "$1" 2>/dev/null); then
    # No such container, or Docker failed: tell them apart with a listing that must succeed.
    docker ps -aq >/dev/null || { echo "lane: docker does not answer: cannot check the name $1" >&2; exit 2; }
    return 0
  fi
  IFS='|' read -r id running run <<< "$out"
  if [ -n "$id" ] && [ "$run" = "$FAIR_RUN_ID" ]; then
    docker rm -f "$id" >/dev/null || { echo "lane: could not remove the container $id of this run" >&2; exit 2; }
    return 0
  fi
  echo "lane: a container named $1 exists (running=$running, run label '${run:-none}') and is not of this run ($FAIR_RUN_ID): refused, not removed" >&2
  exit 2
}

# Removes every container of THIS run (label magpie.fair.run=$FAIR_RUN_ID, each checked by id before its removal),
# then checks that none is left. Returns 1 when any docker call fails or a container of the run is still there.
# With a failed status ($1) it first prints the last lines of each container's log to stderr (bench/run-fair.sh keeps
# the stderr of a real-* profile out of results/).
lane_rm() {
  local rc=${1:-0} ids left i
  ids=$(docker ps -aq --no-trunc --filter "label=magpie.fair.run=$FAIR_RUN_ID") || { echo "lane: docker ps failed: the containers of run $FAIR_RUN_ID are not known" >&2; return 1; }
  for i in $ids; do
    [ "$(lane_label_of "$i")" = "$FAIR_RUN_ID" ] || { echo "lane: container $i is not of run $FAIR_RUN_ID (or Docker failed): not removed" >&2; return 1; }
    [ "$rc" = 0 ] || { echo "--- docker logs --tail 40 $i" >&2; docker logs --tail 40 "$i" >&2 2>&1 || true; }
    docker rm -f "$i" >/dev/null || { echo "lane: docker rm $i failed" >&2; return 1; }
  done
  left=$(docker ps -aq --no-trunc --filter "label=magpie.fair.run=$FAIR_RUN_ID") || { echo "lane: docker ps failed after the removal: cleanup not proven" >&2; return 1; }
  [ -z "$left" ] || { echo "lane: containers of run $FAIR_RUN_ID are still there: $left" >&2; return 1; }
}

# The EXIT trap of a server harness: removes the containers of this run; a cleanup that fails turns the exit status
# into 97 (bench/fair-manifest.mjs: EXIT_97, not publishable), whatever the harness's own status was.
lane_trap() {
  local rc=$?
  lane_rm "$rc" || { echo "lane: CLEANUP_FAILED for run $FAIR_RUN_ID" >&2; exit 97; }
  exit "$rc"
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
