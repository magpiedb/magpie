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
case $1 in without) p old '"=0.1.0"'; p new "{ path = \"$R/crates/core\" }"; L="old new";; *) p fixed "{ path = \"$R/crates/core\" }"; L=fixed;; esac
run() { timeout 60 "$@" 2>&1 | grep -v '^note\|^$' | cut -c1-260; echo "exit ${PIPESTATUS[0]}"; }
for v in $L; do for rel in "" --release; do (cd $v; cargo build --quiet $rel 2>&1 | grep -E '^error' -A8); done; D=$W/t/debug/$v Q=$W/t/release/$v; [ -x $D ] && [ -x $Q ] || exit 1; cd $W/$v
  for B in $D $Q; do echo "== $v, $(basename $(dirname $B)) build"; rm -rf s s2; $B make s | tail -1; run $B del s; cp -R s s2; echo "- the store opened again by a debug build:"; run $D open s; echo "- a copy of it opened by a release build:"; run $Q open s2; echo "- then the debug build opens that copy:"; run $D open s2; done; cd $W; done
