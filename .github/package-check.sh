#!/bin/sh
# The published crate `magpiedb` must refuse its test features (`pieces-off-default`, `test-record-blocks`,
# `test-pieces-by-hand`, `test-gen-layout`, `test-next-format`; docs/PLAN.md D309). This script builds against the package that
# `cargo publish` would upload, as a user of crates.io would: it makes the package and the one of our copy of Tantivy
# (`cargo package -p magpiedb-tantivy -p magpiedb`), unpacks them in a new folder, and builds a small program that
# depends on `magpiedb`. (The copy comes from the package next to it, not from crates.io: this version may not be there.)
#   - With no feature, the program must build, run, and see no test switch (`testing::PIECES_OFF_DEFAULT`,
#     `testing::RECORD_BLOCK_SWITCH`, `testing::BY_HAND_SWITCH`, `testing::GEN_LAYOUT_SWITCH`, `testing::NEXT_FORMAT`), and
#     `Options::default().pieces` must be on, as the docs say.
#   - With each test feature in the dependency line (`magpiedb = { version = "...", features = ["<feature>"] }`),
#     the build must fail at the guard of `crates/core/src/lib.rs`, and at nothing else.
# Exit 1 when one of them does not hold; exit 2 when the package cannot be made.
#
#   .github/package-check.sh     uncommitted changes are in the package too (`--allow-dirty`). The program and the
#                                dependencies are built in `target/package-check` (PACKAGE_CHECK_TARGET=<folder> for
#                                another one), so a second run builds the crate only.
set -eu
root="$(cd "$(dirname "$0")/.." && pwd)"
TEST="pieces-off-default test-record-blocks test-pieces-by-hand test-gen-layout test-next-format"
GUARD="is for the tests of the magpie repository only"
work="$(mktemp -d "${TMPDIR:-/tmp}/magpiedb-package-check.XXXXXX")"
trap 'rm -rf "$work"' EXIT INT TERM HUP
target="${PACKAGE_CHECK_TARGET:-$root/target/package-check}"

cd "$root"
if ! cargo package -p magpiedb-tantivy -p magpiedb --no-verify --allow-dirty --target-dir "$work/package" >"$work/package.log" 2>&1; then
  cat "$work/package.log"
  echo "package-check: cargo package -p magpiedb-tantivy -p magpiedb failed"
  exit 2
fi
crate="$(ls "$work"/package/package/magpiedb-[0-9]*.crate)"
copy="$(ls "$work"/package/package/magpiedb-tantivy-*.crate)"
tar xzf "$crate" -C "$work"
tar xzf "$copy" -C "$work"
pkg="${crate##*/}"
pkg="$work/${pkg%.crate}"
tantivy="${copy##*/}"
tantivy="$work/${tantivy%.crate}"
bad=0
if tar tzf "$crate" | grep -q '^[^/]*/build\.rs$'; then
  echo "package-check: FAILED: the package has build.rs: it must stay out of the package (exclude in crates/core/Cargo.toml)"
  bad=1
fi

# The license of Tantivy asks for its text in every copy.
for f in LICENSE AUTHORS CHANGES-FROM-TANTIVY.md; do
  [ -s "$tantivy/$f" ] || { echo "package-check: FAILED: the package of our copy of Tantivy has no $f"; bad=1; }
done

user="$work/user"
mkdir -p "$user/src"
# The versions of the repo: the build needs no new download.
cp "$root/Cargo.lock" "$user/Cargo.lock"
cat >"$user/src/main.rs" <<'EOF'
fn main() {
    let switches = [
        ("testing::PIECES_OFF_DEFAULT", magpiedb::testing::PIECES_OFF_DEFAULT),
        ("testing::RECORD_BLOCK_SWITCH", magpiedb::testing::RECORD_BLOCK_SWITCH),
        ("testing::BY_HAND_SWITCH", magpiedb::testing::BY_HAND_SWITCH),
        ("testing::GEN_LAYOUT_SWITCH", magpiedb::testing::GEN_LAYOUT_SWITCH),
        ("testing::NEXT_FORMAT", magpiedb::testing::NEXT_FORMAT),
        ("Options::default().pieces is off", !magpiedb::Options::default().pieces),
    ];
    let on: Vec<&str> = switches.iter().filter(|s| s.1).map(|s| s.0).collect();
    if on.is_empty() {
        println!("no test switch");
    } else {
        println!("test switches on: {}", on.join(", "));
        std::process::exit(1);
    }
}
EOF
manifest() {
  cat >"$user/Cargo.toml" <<EOF
[package]
name = "magpiedb-package-check"
version = "0.0.0"
edition = "2021"
publish = false

[dependencies]
magpiedb = { path = "$pkg"$1 }

[patch.crates-io]
magpiedb-tantivy = { path = "$tantivy" }

[workspace]
EOF
}
build() {
  cargo build --manifest-path "$user/Cargo.toml" --target-dir "$target" >"$work/build.log" 2>&1
}
program="$target/debug/magpiedb-package-check"

manifest ""
if ! build; then
  cat "$work/build.log"
  echo "package-check: FAILED: the published crate with no feature does not build"
  bad=1
elif "$program" >"$work/run.out" 2>&1; then
  echo "package-check: no feature: $(cat "$work/run.out")"
else
  echo "package-check: FAILED: the published crate with no feature sees a test switch: $(cat "$work/run.out")"
  bad=1
fi
for feature in $TEST; do
  manifest ", features = [\"$feature\"]"
  if build; then
    "$program" >"$work/run.out" 2>&1 || true
    echo "package-check: FAILED: a user of the published crate who turns $feature on gets a build, and its program says: $(cat "$work/run.out")"
    bad=1
  elif grep -q "$GUARD" "$work/build.log" && [ -z "$(grep '^error' "$work/build.log" | grep -v -e "$GUARD" -e '^error: could not compile')" ]; then
    echo "package-check: $feature: refused ($(grep -o "the feature \`$feature\` of magpiedb $GUARD" "$work/build.log" | head -1))"
  else
    cat "$work/build.log"
    echo "package-check: FAILED: the build with $feature failed, but not (only) at the guard"
    bad=1
  fi
done
[ $bad = 0 ] && echo "package-check: passed: the published crate builds with no feature and refuses each test feature"
exit $bad
