// From the pinned source of the engine, word for word: the matcher (requirements of a query part, and the test of a text
// against them), so there is no second copy of the match rules; and how a text becomes parts, to test `rules.rs` with.
fn main() {
    let of = "../crates/core/src";
    let cut = |file: &str, from: &str, to: &str| {
        println!("cargo:rerun-if-changed={of}/{file}");
        let all = std::fs::read_to_string(format!("{of}/{file}")).unwrap();
        let a = all.find(from).unwrap();
        all[a..a + all[a..].find(to).unwrap()].to_string()
    };
    let out = |name: &str, s: String| std::fs::write(format!("{}/{name}", std::env::var("OUT_DIR").unwrap()), s).unwrap();
    out("matcher.rs", cut("scan_stream.rs", "/// One requirement of a query part: a word at an offset", "// ----------"));
    let parts = cut("query.rs", "let (raw, between, inside): ", "if fields.len() == 2 && ones.is_some()");
    let words = cut("query.rs", "pub(crate) fn tokenize(", "\n}\n");
    out("parts.rs", format!("{words}\n}}\npub fn parts(text: &Text) -> Result<(Vec<Vec<(usize, String)>>, Option<bool>)> {{\n{parts}\nlet _ = (raw, &mut found);\nOk((parts, inside))\n}}\n"));
}
