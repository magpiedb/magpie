//! A build that does not read a span of the write log back as it writes it opens no store (`json::check_build`,
//! D105). One test, in a file of its own, for two builds:
//!
//! - the build of every other test (`cargo test -p magpiedb`): the check passes, and a store opens;
//! - a build with a feature of `serde_json` that changes how a number is read:
//!   `cargo test --release -p magpiedb --features serde_json/arbitrary_precision --test build_check`
//!   There every writer open, read-only open and open on two folders must be refused, with an error that names the
//!   cause, and before anything is made on disk. (Every other test of the crate fails in that build: run this file
//!   only.)

use magpiedb::*;

#[test]
fn a_build_that_reads_json_in_another_way_opens_no_store() -> Result<()> {
    let d = std::env::temp_dir().join(format!("magpie-build-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let opts = |read_only: bool| Options { commit_interval: None, durability: Durability::Os, read_only, ..Default::default() };
    // What the build does to a number: with `arbitrary_precision` a number is kept as its text.
    let number_as_text = serde_json::to_string(&serde_json::from_str::<serde_json::Value>("1.0E+2").unwrap()).unwrap();
    let reads_back = testing::build_reads_back();
    eprintln!("this build reads a span back as it writes it: {reads_back} (the number 1.0E+2 is written again as {number_as_text})");
    assert_eq!(reads_back, number_as_text == "100.0", "the check of the build and the reader of this build do not agree");
    if reads_back {
        let st = Store::open(&d, opts(false))?;
        st.write(vec![Span::new("t", "s", "k", 1)])?;
        st.close()?;
        Store::open(&d, opts(true))?.close()?;
        std::fs::remove_dir_all(&d)?;
        return Ok(());
    }
    let refused = |e: Error| {
        let e = e.to_string();
        assert!(e.contains("does not read a span of its write log back as it wrote it") && e.contains("arbitrary_precision") && e.contains("No store opens"), "{e}");
    };
    refused(Store::open(&d, opts(false)).err().expect("a writer open in a build that reads JSON in another way"));
    assert!(!d.exists(), "the refused open made the store folder");
    refused(Store::open(&d, opts(true)).err().expect("a read-only open"));
    let folder = || tantivy::directory::RamDirectory::create();
    refused(Store::open_on(folder(), folder()).err().expect("an open on two folders"));
    Ok(())
}
