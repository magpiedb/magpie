//! In the repository only: `Cargo.toml` keeps this file out of the published package (`exclude`), so a build of
//! the crate from crates.io has no build script and never this cfg. It sets `magpiedb_repo`, without which the
//! crate refuses its test features `pieces-off-default`, `test-record-blocks`, `test-pieces-by-hand`, `test-gen-layout` and `test-next-format` (the guard in
//! `src/lib.rs`; docs/PLAN.md D340). `.github/package-check.sh` proves that the package refuses them.
fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rustc-cfg=magpiedb_repo");
}
