#!/bin/sh
# Publishes a whole release with one command (docs/RELEASE.md). Only after Anurag says "publish".
#
#   scripts/release.sh 0.2.1 --check    looks only: is the commit ready, and what is out already
#   scripts/release.sh 0.2.1            the release
#
# 1. The commit (the tag v<version> when it is there, else the head of origin/main) has this version, a dated entry in
#    CHANGELOG.md, and a green `ci`.
# 2. The tag, and a draft GitHub release with the text of CHANGELOG.md.
# 3. Four workflows start from the tag: python-release, node-release, crate-release, server-release.
# 4. When all of them are built and tested, it approves the three that wait: PyPI, npm and crates.io. So one broken
#    build stops everything before a registry has a file.
# 5. When all four are done, the GitHub release goes public.
#
# It can run again after a stop: what is out already is skipped.
set -eu
R=magpiedb/magpie
v=${1:-} mode=${2:-}
case "$v" in *.*.*) ;; *) echo "usage: scripts/release.sh <version> [--check]"; exit 2 ;; esac
tag=v$v
cd "$(dirname "$0")/.."
say() { echo "release: $*"; }
stop() { say "STOP: $*"; exit 1; }

git fetch -q origin --tags
commit=$(git rev-parse -q --verify "refs/tags/$tag^{commit}" || git rev-parse origin/main)
[ "$(git show "$commit:Cargo.toml" | sed -n 's/^version = "\([0-9.]*\)".*/\1/p' | head -1)" = "$v" ] || stop "$commit is not version $v"
notes=$(git show "$commit:CHANGELOG.md" | awk -v h="## $v (20" 'index($0, "## ") == 1 { on = index($0, h) == 1; next } on')
[ -n "$notes" ] || stop "CHANGELOG.md has no entry '## $v (<date>)'"
ci=$(gh run list -R $R --workflow ci.yml --commit "$commit" --limit 1 --json status,conclusion --jq '.[0]|.status+" "+.conclusion')
say "$v is commit $commit, ci: ${ci:-not started}"

there() { # there <workflow>: 0 when its files of this version are out
  case $1 in
    python-release) curl -fs -o /dev/null "https://pypi.org/pypi/magpiedb/$v/json" ;;
    node-release) curl -fs -o /dev/null "https://registry.npmjs.org/magpiedb/$v" ;;
    crate-release) curl -fs "https://index.crates.io/ma/gp/magpiedb" | grep -q "\"vers\":\"$v\"" ;;
    server-release) [ "$(gh release view "$tag" -R $R --json isDraft --jq .isDraft 2>/dev/null)" = false ] ;;
  esac
}
todo=""
for w in server-release python-release node-release crate-release; do
  if there $w; then say "$w: $v is out already"; else todo="$todo $w"; say "$w: to do"; fi
done
[ "$ci" = "completed success" ] || stop "ci must pass on $commit first"
[ "$mode" != --check ] || exit 0
[ -n "$todo" ] || { say "nothing to do"; exit 0; }

if ! git rev-parse -q --verify "refs/tags/$tag" >/dev/null; then
  git tag -a "$tag" -m "Magpie $v" "$commit"
  git push -q origin "$tag"
  say "tag $tag"
fi
gh release view "$tag" -R $R >/dev/null 2>&1 || gh release create "$tag" -R $R --draft --verify-tag --title "Magpie $v" --notes "$notes"

runs=""
for w in $todo; do
  url=$(gh workflow run $w.yml -R $R --ref "$tag" -f publish=true)
  say "$w: $url"
  runs="$runs ${url##*/}"
done

state() { gh run view "$1" -R $R --json name,status,conclusion --jq '.name+" "+.status+" "+.conclusion'; }
approved=""
while :; do
  sleep 30
  all=$(for r in $runs; do state "$r"; done) || continue
  if echo "$all" | grep -Eq 'completed (failure|cancelled|timed_out)'; then echo "$all"; stop "a workflow failed. Fix it and run this again"; fi
  [ "$(echo "$all" | grep -c 'completed success')" != "$(echo $runs | wc -w | tr -d ' ')" ] || break
  if [ -z "$approved" ] && ! echo "$all" | grep -Evq ' waiting |completed success'; then
    for r in $runs; do
      for e in $(gh api "repos/$R/actions/runs/$r/pending_deployments" --jq '.[].environment.id'); do
        gh api -X POST "repos/$R/actions/runs/$r/pending_deployments" -F "environment_ids[]=$e" -f state=approved -f comment="release $v" >/dev/null
      done
    done
    approved=1
    say "everything is built and tested: approved"
  fi
done

gh release edit "$tag" -R $R --draft=false --latest >/dev/null
for w in server-release python-release node-release crate-release; do there $w && say "$w: $v is out" || say "$w: not visible yet, look again in some minutes"; done
say "done: https://github.com/$R/releases/tag/$tag"
