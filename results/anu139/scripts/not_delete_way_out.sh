set -u; R=$PWD; W=/tmp/del2; rm -rf $W; mkdir -p $W; export CARGO_TARGET_DIR=$W/t; cd $W
p() { mkdir -p $1/src; cat > $1/src/main.rs <<'E'
use magpiedb::{Options, Span, Store};
// make: writes and commits. del: deletes by 60 filters, one after another, until the writer stops; then one more write. open: opens and counts.
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let st = match Store::open(&a[2], Options::default()) { Ok(s) => s, Err(e) => { println!("open: ERROR {e}"); return } };
    println!("open: {} spans", st.span_count());
    if a[1] == "make" {
        for b in 0..3 { st.upsert((0..400u64).map(|i| { let mut s = Span::new(format!("t{b}-{i}"), "s", "model_generation", 1_700_000_000_000 + b * 1000 + i as i64);
            s.user_id = Some(format!("u{}", i % 7)); s.input_tokens = (i * 37 + 11) % 101; s.output_tokens = (i * 53 + 5) % 97; s }).collect::<Vec<_>>()).unwrap(); st.commit().unwrap(); }
    }
    if a[1] == "del" { for n in 0..60u64 {
        let (x, y) = ((n * 31) % 100, (n * 17) % 97); let side = |v: u64, up: bool| if up { format!(r#"{{"min":{v}}}"#) } else { format!(r#"{{"max":{v}}}"#) };
        let f = format!(r#"{{"filter":{{"userId":"u{}","not":{{"inputTokens":{},"outputTokens":{}}}}}}}"#, n % 7, side(x, n % 2 == 0), side(y, n % 3 == 0));
        let r = st.delete_traces(&serde_json::from_str(&f).unwrap());
        if let Err(e) = r { println!("delete {n} {f}: ERROR {e}"); println!("a write after it: {:?}", st.upsert(vec![Span::new("after", "a", "tool_call", 1_700_000_000_000)]).map_err(|e| e.to_string())); return }
    } println!("60 deletes: all fine, {} spans left", { st.commit().unwrap(); st.span_count() }) }
}
E
printf '[package]\nname = "%s"\nversion = "0.0.0"\nedition = "2021"\n[workspace]\n[dependencies]\nserde_json = "1"\nmagpiedb = %s\n' "$1" "$2" > $1/Cargo.toml; }
p old '"=0.1.0"'; p lines '"=0.1.0"'; printf '[profile.dev.package.tantivy]\ndebug-assertions = false\noverflow-checks = false\n' >> lines/Cargo.toml; p fixed "{ path = \"$R/crates/core\" }"
run() { timeout 60 "$@" 2>&1 | grep -v '^note\|^$' | cut -c1-260; echo "exit ${PIPESTATUS[0]}"; }
for v in old fixed lines; do (cd $v; CARGO_TARGET_DIR=$W/t-$v cargo build --quiet 2>&1 | grep -E '^error' -A8); done
O=$W/t-old/debug/old F=$W/t-fixed/debug/fixed L=$W/t-lines/debug/lines; $O make s | tail -1; run $O del s; cp -R s s1; cp -R s s2; cp -R s s3
echo "- 0.1.0, debug build, opens it again:"; run $O open s1; echo "- 0.1.0, debug build with the three lines:"; run $L open s2; echo "- the new code with the fix, debug build:"; run $F open s3; echo "- 0.1.0 with the three lines, all deletes:"; $L make s4 | tail -1; run $L del s4
