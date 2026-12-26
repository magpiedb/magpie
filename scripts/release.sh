#!/bin/sh
# Publishes a whole release with one command (docs/RELEASE.md). Only after Anurag says "publish".
#
#   scripts/release.sh 0.3.0 --check    looks only: is the commit ready, and what is out already
#   scripts/release.sh 0.3.0            the release
#   scripts/release.sh 0.3.0 server-release python-release    only these workflows; the rest with a later run
#
# 1. The commit (the tag v<version> when it is there, else the head of origin/main) has this version, a dated entry in
#    CHANGELOG.md, and a green `ci`.
# 2. The tag, and a draft GitHub release with the text of CHANGELOG.md.
# 3. Four workflows start from the tag: python-release, node-release, crate-release, server-release.
# 4. When all of them are built and tested, it approves the three that wait: PyPI, npm and crates.io. So one broken
#    build stops everything before a registry has a file.
# 5. When all four are done (in this run or before), the GitHub release goes public.
#
# It can run again after a stop: what is out already is skipped.
set -eu
R=magpiedb/magpie
ALL="server-release python-release node-release crate-release"
v=${1:-} check=
case "$v" in *.*.*) shift ;; *) echo "usage: scripts/release.sh <version> [--check | <workflow>...]"; exit 2 ;; esac
[ "${1:-}" != --check ] || { check=1; shift; }
only=${*:-$ALL}
for w in $only; do case " $ALL " in *" $w "*) ;; *) echo "release: no workflow $w in: $ALL"; exit 2 ;; esac; done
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
    # Its files are in the GitHub release (a draft too), and the run that also pushes the image was green.
    server-release) gh release view "$tag" -R $R --json assets --jq '.assets[].name' 2>/dev/null | grep -q SHA256SUMS &&
      [ "$(gh run list -R $R --workflow $1.yml --branch "$tag" --status success --limit 1 --json databaseId --jq length)" = 1 ] ;;
  esac
}
todo="" left=""
for w in $ALL; do
  if there $w; then say "$w: $v is out already"
  else case " $only " in *" $w "*) todo="$todo $w"; say "$w: to do" ;; *) left="$left $w"; say "$w: to do, not in this run" ;; esac; fi
done
[ "$ci" = "completed success" ] || stop "ci must pass on $commit first"
[ -z "$check" ] || exit 0

# GitHub makes a missing environment by itself, with no gate. So it must be there first (docs/RELEASE.md, step 0).
for w in $todo; do
  case $w in python-release) e=pypi ;; node-release) e=npm ;; crate-release) e=crates-io ;; *) continue ;; esac
  gh api "repos/$R/environments/$e" --jq '.protection_rules[].type' 2>/dev/null | grep -q required_reviewers || stop "the environment $e has no approval gate"
done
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

[ -z "$runs" ] || say "builds and tests run now"
state() { gh run view "$1" -R $R --json name,status,conclusion --jq '.name+" "+.status+" "+.conclusion'; }
approved=""
while [ -n "$runs" ]; do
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

for w in $todo; do there $w && say "$w: $v is out" || say "$w: done, but not visible yet: look again in some minutes"; done
[ -z "$left" ] || { say "still to do:$left. The GitHub release stays a draft until then"; exit 0; }
gh release edit "$tag" -R $R --draft=false --latest >/dev/null
say "done: https://github.com/$R/releases/tag/$tag"
