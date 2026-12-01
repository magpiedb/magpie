#!/bin/sh
# A release must never be built with a test feature of magpiedb (`pieces-default`, crates/core/Cargo.toml: with it
# `Options::default().pieces` is true and every store cuts its long texts). A library built with the feature has a
# mark in its file (`testing::TEST_FEATURE_MARK`, crates/core/src/store.rs). This script refuses such a file.
#
#   .github/release-check.sh <file> ...     each file is a built library (.node, .so, .dylib, .dll) or a wheel (.whl).
#                                           Exit 1 when one of them has the mark. A file that is not there: exit 2.
#   .github/release-check.sh --manifests    no package of the workspace turns the feature on in its Cargo.toml (this
#                                           also covers a binary that this runner cannot load), and it is not a
#                                           default feature of the crate. Exit 1 if one does. Can stand before files.
#   .github/release-check.sh --self-test    the proof that the check works (the CI job
#                                           `a_release_refuses_the_test_feature`): builds the Node binding without the
#                                           feature (must pass) and with it (must be refused). Two release builds.
set -eu
MARK='magpiedb-built-with-test-feature:'
cd_root() { cd "$(dirname "$0")/.."; }

manifests() {
  (cd_root && cargo metadata --no-deps --format-version 1) | python3 -c '
import json, sys
bad = []
for p in json.load(sys.stdin)["packages"]:
    if p["name"] == "magpiedb":
        on, seen = list(p["features"].get("default", [])), set()
        while on:  # the default features, and the features they turn on
            f = on.pop()
            if f not in seen:
                seen.add(f)
                on += p["features"].get(f, [])
        if "pieces-default" in seen:
            bad.append("magpiedb: pieces-default is a default feature")
    for d in p["dependencies"]:
        if d["name"] == "magpiedb" and "pieces-default" in d["features"]:
            bad.append(p["name"] + ": its dependency on magpiedb turns pieces-default on")
    for name, turns_on in p["features"].items():
        if p["name"] != "magpiedb" and any(t.endswith("magpiedb/pieces-default") for t in turns_on):
            bad.append(p["name"] + ": its feature " + name + " turns pieces-default on")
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
    cargo build --release -p magpie-node
    "$me" --manifests "$(lib target)"
    cargo build --release -p magpie-node --features magpiedb/pieces-default --target-dir target/test-feature
    if "$me" "$(lib target/test-feature)"; then
      echo "release-check: SELF-TEST FAILED: a library built with pieces-default was not refused"
      exit 1
    fi
    echo "release-check: self-test passed: a library built with pieces-default is refused, one built without it is not"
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
