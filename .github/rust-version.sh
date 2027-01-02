#!/bin/sh
# The crate `magpiedb` builds on the oldest Rust that it names (`rust-version` in crates/core/Cargo.toml), for a new app:
# `cargo new`, `cargo add magpiedb`, `cargo check`, all with that Rust. Cargo then takes versions of the dependencies that
# this Rust can build. Not `cargo check` in this repository: Cargo.lock has the newest versions, and some need more.
#
#   .github/rust-version.sh     installs that Rust with rustup when it is not there
set -eu
root="$(cd "$(dirname "$0")/.." && pwd)"
version="$(sed -n 's/^rust-version = "\([0-9.]*\)".*/\1/p' "$root/crates/core/Cargo.toml")"
[ -n "$version" ] || { echo "rust-version: FAILED: crates/core/Cargo.toml has no rust-version"; exit 1; }
# The pages for users name the same version.
for page in crates/core/README.md docs-site/libraries/overview.mdx docs-site/libraries/rust.mdx; do
  grep -q "Rust $version or newer" "$root/$page" || { echo "rust-version: FAILED: $page does not say \"Rust $version or newer\""; exit 1; }
done
rustup toolchain install "$version" --profile minimal --no-self-update
work="$(mktemp -d "${TMPDIR:-/tmp}/magpiedb-rust-version.XXXXXX")"
trap 'rm -rf "$work"' EXIT INT TERM HUP
cd "$work"
cargo "+$version" new --quiet --bin --vcs none app
cd app
cargo "+$version" add --quiet magpiedb --path "$root/crates/core"
cargo "+$version" check
echo "rust-version: passed: a new app with magpiedb builds on Rust $version"
