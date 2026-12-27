#!/bin/sh
# A release must never be built with a test feature of magpiedb (crates/core/Cargo.toml): `pieces-off-default` (with
# it `Options::default().pieces` is false and a store keeps every repeat of a text whole), `test-record-blocks` (with it
# MAGPIE_TESTING_RECORD_BLOCK sets the size of the blocks of a log record), `test-pieces-by-hand` (with it a test
# can write span documents with pointers by hand, `testing::BY_HAND`), `test-gen-layout` (with it
# MAGPIE_TESTING_GEN_LAYOUT=1 makes every new store in the generation layout, with an old store beside it) or
# `test-next-format` (with it the store format is 15, a format that no release has). A library built with one has a mark in its
# file (`testing::TEST_FEATURE_MARK`, `testing::RECORD_BLOCK_MARK`, `testing::BY_HAND_MARK`,
# `testing::GEN_LAYOUT_MARK`, `testing::NEXT_FORMAT_MARK`, crates/core/src/store.rs). This script refuses such a file. (The tests of magpiedb itself turn
# `test-pieces-by-hand` on with a dev-dependency of the crate on itself: that is not a release, and `--manifests`
# allows it.) The published crate itself refuses the five features (D340: `compile_error!` without the cfg of
# `crates/core/build.rs`, which is not in the package); `.github/package-check.sh` proves that.
#
#   .github/release-check.sh <file> ...     each file is a built library (.node, .so, .dylib, .dll) or a wheel (.whl).
#                                           Exit 1 when one of them has the mark. A file that is not there: exit 2.
#   .github/release-check.sh --manifests    no package of the workspace turns the feature on in its Cargo.toml (this
#                                           also covers a binary that this runner cannot load), and it is not a
#                                           default feature of the crate. Exit 1 if one does. Can stand before files.
#   .github/release-check.sh --self-test    the proof that the check works (the CI job
#                                           `a_release_refuses_the_test_feature`): builds the Node binding without the
#                                           features (must pass) and with each (must be refused). Six release builds; the five with a
#                                           feature share a target folder, so they compile the dependencies once.
#   .github/release-check.sh --self-test 1/2|2/2    half of it, for two machines: the builds without a feature and with
#                                           the first one, or the builds with the other features.
set -eu
MARK='magpiedb-built-with-test-feature:'
cd_root() { cd "$(dirname "$0")/.."; }

manifests() {
  (cd_root && cargo metadata --no-deps --format-version 1) | python3 -c '
import json, sys
TEST = ["pieces-off-default", "test-record-blocks", "test-pieces-by-hand", "test-gen-layout", "test-next-format"]  # the test features of magpiedb
bad = []
for p in json.load(sys.stdin)["packages"]:
    if p["name"] == "magpiedb":
        on, seen = list(p["features"].get("default", [])), set()
        while on:  # the default features, and the features they turn on
            f = on.pop()
            if f not in seen:
                seen.add(f)
                on += p["features"].get(f, [])
        bad += ["magpiedb: " + t + " is a default feature" for t in TEST if t in seen]
    for d in p["dependencies"]:
        if d["name"] == "magpiedb" and not (p["name"] == "magpiedb" and d.get("kind") == "dev"):
            bad += [p["name"] + ": its dependency on magpiedb turns " + t + " on" for t in TEST if t in d["features"]]
    for name, turns_on in p["features"].items():
        if p["name"] != "magpiedb":
            bad += [p["name"] + ": its feature " + name + " turns " + t + " on" for t in TEST if any(x.endswith("magpiedb/" + t) for x in turns_on)]
for b in bad:
    print("release-check: " + b + ". Never release it.")
sys.exit(1 if bad else 0)'
  echo "release-check: no Cargo.toml of the workspace turns a test feature of magpiedb on"
}

files() {
  bad=0
  for f in "$@"; do
    [ -f "$f" ] || { echo "release-check: no file $f"; exit 2; }
    case "$f" in
      *.whl) hits=$(unzip -p "$f" | LC_ALL=C grep -a -c "$MARK" || true) ;;
      *) hits=$(LC_ALL=C grep -a -c "$MARK" "$f" || true) ;;
    esac
    if [ "$hits" != 0 ]; then
      echo "release-check: $f was built with a test feature of magpiedb. Never release it."
      bad=1
    else
      echo "release-check: $f: no test feature"
    fi
  done
  return $bad
}

case "${1:-}" in
  --self-test)
    me="$(cd "$(dirname "$0")" && pwd)/release-check.sh"
    cd_root
    lib() { ls "$1"/release/libmagpie_node.so "$1"/release/libmagpie_node.dylib "$1"/release/magpie_node.dll 2>/dev/null | head -1; }
    first=pieces-off-default
    others="test-record-blocks test-pieces-by-hand test-gen-layout test-next-format"
    case "${2:-}" in
      "") features="$first $others" ;;
      1/2) features="$first" ;;
      2/2) features="$others" ;;
      *) echo "release-check: no part $2: 1/2 or 2/2"; exit 2 ;;
    esac
    if [ "${2:-}" != 2/2 ]; then
      cargo build --release -p magpie-node
      "$me" --manifests "$(lib target)"
    fi
    # One folder for the builds with a feature, never `target`: no test library may lie where a release is built.
    dir=target/test-feature-self-test
    for feature in $features; do
      # Without the library of the feature before: if a build makes none, the check gets no file and stops.
      built="$(lib $dir)"
      [ -z "$built" ] || rm "$built"
      cargo build --release -p magpie-node --features magpiedb/$feature --target-dir $dir
      built="$(lib $dir)"
      [ -n "$built" ] || { echo "release-check: SELF-TEST FAILED: the build with $feature made no library"; exit 1; }
      if "$me" "$built"; then
        echo "release-check: SELF-TEST FAILED: a library built with $feature was not refused"
        exit 1
      fi
    done
    without=", one built without a feature is not"
    [ "${2:-}" != 2/2 ] || without=""
    echo "release-check: self-test passed: a library built with any of ($features) is refused$without"
    ;;
  --manifests)
    shift
    manifests
    [ $# -eq 0 ] || files "$@"
    ;;
  "")
    echo "usage: $0 [--manifests] <built library or wheel> ... | --self-test"
    exit 2
    ;;
  *) files "$@" ;;
esac
