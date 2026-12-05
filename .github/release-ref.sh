#!/bin/sh
# A PyPI upload comes only from the release tag (docs/RELEASE.md, step 3). `python-release` with publish=true calls
# this before any build (job `release_ref`) and again on the downloaded files, right before the upload (job
# `publish`). publish=false, a dry run, may run from any branch and does not call it.
#
#   .github/release-ref.sh --version              the version of the Python package (`cargo metadata`, package
#                                                 magpie-python: the version line of the root Cargo.toml)
#   .github/release-ref.sh <ref>                  exit 0 only when <ref> is refs/tags/v<that version>
#   .github/release-ref.sh <ref> <dist folder>    the same, and every file in the folder is magpiedb-<version>.tar.gz
#                                                 or magpiedb-<version>-*.whl, with at least one of each
#   .github/release-ref.sh --self-test            the cases above, on made-up refs and folders
#
# The version must be plain MAJOR.MINOR.PATCH: Cargo and PyPI write a pre-release part in two ways (0.2.0-alpha.1,
# 0.2.0a1), so such a version is refused here until a release needs one.
set -eu
cd_root() { cd "$(dirname "$0")/.."; }

version() {
  (cd_root && cargo metadata --no-deps --format-version 1) | python3 -c '
import json, sys
v = [p["version"] for p in json.load(sys.stdin)["packages"] if p["name"] == "magpie-python"]
print(v[0] if len(v) == 1 else "")'
}

# check <ref> <version> [<dist folder>]
check() {
  ref=$1 v=$2 dist=${3:-}
  case "$v" in
    ''|*[!0-9.]*|.*|*.|*..*) echo "release-ref: the package version '$v' is not MAJOR.MINOR.PATCH: no upload"; return 1 ;;
  esac
  [ "$(printf '%s' "$v" | tr -cd . | wc -c | tr -d ' ')" = 2 ] || { echo "release-ref: the package version '$v' is not MAJOR.MINOR.PATCH: no upload"; return 1; }
  if [ "$ref" != "refs/tags/v$v" ]; then
    echo "release-ref: this run is of $ref; publish=true needs the tag refs/tags/v$v (the package version $v). No upload. A dry run: publish=false"
    return 1
  fi
  if [ -n "$dist" ]; then
    [ -d "$dist" ] || { echo "release-ref: no folder $dist"; return 1; }
    wheels=0 sdists=0
    for f in "$dist"/* "$dist"/.[!.]*; do
      [ -e "$f" ] || continue
      n=$(basename "$f")
      case "$n" in
        "magpiedb-$v.tar.gz") sdists=$((sdists + 1)) ;;
        "magpiedb-$v-"*.whl) wheels=$((wheels + 1)) ;;
        *) echo "release-ref: $n in $dist is not a file of magpiedb $v: no upload"; return 1 ;;
      esac
    done
    if [ "$sdists" != 1 ] || [ "$wheels" = 0 ]; then
      echo "release-ref: $dist has $sdists sdist(s) and $wheels wheel(s) of magpiedb $v; it needs 1 and at least 1: no upload"
      return 1
    fi
    echo "release-ref: $ref, package $v, $wheels wheel(s) and the sdist of $v in $dist"
  else
    echo "release-ref: $ref is the tag of the package version $v"
  fi
}

case "${1:-}" in
  --version) version ;;
  --self-test)
    v=$(version)
    t=$(mktemp -d)
    trap 'rm -rf "$t"' EXIT
    fails=0
    expect() { # expect <ok|refused> <what> <args of check...>
      want=$1 what=$2
      shift 2
      if out=$(check "$@" 2>&1); then got=ok; else got=refused; fi
      if [ "$got" = "$want" ]; then echo "  ok: $what ($got)"; else echo "  WRONG: $what: $got, want $want: $out"; fails=$((fails + 1)); fi
    }
    mkdir "$t/good" "$t/other" "$t/no-sdist" "$t/no-wheel" "$t/extra"
    touch "$t/good/magpiedb-$v.tar.gz" "$t/good/magpiedb-$v-cp39-abi3-macosx_11_0_arm64.whl" "$t/good/magpiedb-$v-cp39-abi3-manylinux_2_17_x86_64.whl"
    touch "$t/other/magpiedb-$v.tar.gz" "$t/other/magpiedb-9.9.9-cp39-abi3-macosx_11_0_arm64.whl"
    touch "$t/no-sdist/magpiedb-$v-cp39-abi3-macosx_11_0_arm64.whl"
    touch "$t/no-wheel/magpiedb-$v.tar.gz"
    touch "$t/extra/magpiedb-$v.tar.gz" "$t/extra/magpiedb-$v-cp39-abi3-macosx_11_0_arm64.whl" "$t/extra/notes.txt"
    echo "release-ref: self-test with the package version $v"
    expect refused "a branch (main)" refs/heads/main "$v"
    expect refused "a branch named like the tag" "refs/heads/v$v" "$v"
    expect refused "a tag of another version" refs/tags/v9.9.9 "$v"
    expect refused "the tag without v" "refs/tags/$v" "$v"
    expect refused "an empty ref" "" "$v"
    expect ok "the release tag" "refs/tags/v$v" "$v"
    expect refused "a pre-release version" refs/tags/v0.2.0-alpha.1 0.2.0-alpha.1
    expect refused "an empty version" refs/tags/v ""
    expect ok "the release tag and its files" "refs/tags/v$v" "$v" "$t/good"
    expect refused "a branch, with good files" refs/heads/main "$v" "$t/good"
    expect refused "a wheel of another version" "refs/tags/v$v" "$v" "$t/other"
    expect refused "no sdist" "refs/tags/v$v" "$v" "$t/no-sdist"
    expect refused "no wheel" "refs/tags/v$v" "$v" "$t/no-wheel"
    expect refused "a file that is not a distribution" "refs/tags/v$v" "$v" "$t/extra"
    expect refused "no folder" "refs/tags/v$v" "$v" "$t/missing"
    [ "$fails" = 0 ] || { echo "release-ref: SELF-TEST FAILED ($fails)"; exit 1; }
    echo "release-ref: self-test passed"
    ;;
  ""|-*) echo "usage: $0 --version | <ref> [<dist folder>] | --self-test"; exit 2 ;;
  *) check "$1" "$(version)" "${2:-}" ;;
esac
