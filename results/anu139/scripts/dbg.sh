# The program dbg/main.rs: `cargo run` with the published crate 0.1.0 and with the new crate, with the two profile lines, and with --release.
set -u; R=$PWD; W=/tmp/dbg; rm -rf $W; mkdir -p $W; export CARGO_TARGET_DIR=$W/t; cd $W
p() { mkdir -p $1/src; cp $R/results/anu139/scripts/dbg/main.rs $1/src/main.rs; printf '[package]\nname = "%s"\nversion = "0.0.0"\nedition = "2021"\n[workspace]\n[dependencies]\nmagpiedb = %s\n%b' "$1" "$2" "$3" > $1/Cargo.toml; }
p old '"=0.1.0"' ''; p new "{ path = \"$R/crates/core\" }" ''
p new-lines "{ path = \"$R/crates/core\" }" '[profile.dev.package.tantivy]\ndebug-assertions = false\noverflow-checks = false\n'
p new-checks "{ path = \"$R/crates/core\" }" '[profile.release]\noverflow-checks = true\n'
run() { echo "== $1 $2"; (cd $1 && rm -rf traces-dbg && cargo run --quiet $2 2>&1 | grep -v '^warning\|^$' | cut -c1-220; echo "exit ${PIPESTATUS[0]}"); }
run old ''; run new ''; run new-lines ''; run new --release; run new-checks --release
