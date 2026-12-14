//! Counts of small filters on one made-up store, for `work.py`: a copy goes into `crates/core/tests/` of each build.
//! The words are made up, one segment of 16,384 spans, no pieces. `CASE` names the filter, `TIMES` how often it is
//! counted, `WORK_STORE` the folder. Each answer is checked with the number that the shape of the spans gives.

use magpiedb::*;
use serde_json::json;

const N: usize = 16_384;

fn folder() -> std::path::PathBuf {
    std::env::var_os("WORK_STORE").unwrap().into()
}

fn word(w: impl Into<String>) -> Filter {
    Filter { text: Some(Text::words(w)), ..Default::default() }
}

fn case(name: &str) -> (Filter, usize) {
    let ors = |n: usize| Some((0..n).map(|i| word(format!("w{i}"))).collect::<Vec<_>>());
    let many = |n: usize| word((0..n).map(|i| format!("k{i:04} ")).collect::<String>());
    let starts = |p: &str| vec![Filter { text: Some(Text::prefix(p)), ..Default::default() }];
    let user = |u: &str| Some(u.to_string());
    match name {
        "a word that is nowhere" => (word("unknown"), 0),
        "a word of every span" => (word("common"), N),
        "a word twice, every time" => (Filter { from: Some(-1), to: Some(10_000_000), ..word("id443 id443") }, 1),
        "a word, 5 times of the range" => (Filter { from: Some(8_190), to: Some(8_195), ..word("common") }, 5),
        "a word and an attribute" => (Filter { attributes: vec![("group".into(), json!("red"))], ..word("common") }, N / 8),
        "a word and a phrase" => (word("common north-west"), N / 2),
        "1,024 words" => (many(1_024), 1),
        "3,000 words" => (many(3_000), 1),
        "or of 128 words" => (Filter { or: ors(128), ..Default::default() }, N / 2),
        "two words and a nested prefix" => (Filter { and: starts("id1"), ..word("north west") }, (0..N).filter(|i| i % 2 == 0 && i.to_string().starts_with('1')).count()),
        "two words and an or of 32" => (Filter { or: ors(32), ..word("north west") }, N / 16),
        "a user, a word and an or of 32" => (Filter { user_id: user("u1"), or: ors(32), ..word("common") }, 16),
        "no such user, a word and an or of 32" => (Filter { user_id: user("absent"), or: ors(32), ..word("common") }, 0),
        "no such user, a word and a nested prefix" => (Filter { user_id: user("absent"), and: starts("id"), ..word("common") }, 0),
        _ => panic!("{name}"),
    }
}

#[test]
#[ignore]
fn make() {
    let d = folder();
    assert!(!d.exists());
    let opts = Options { pieces: false, commit_interval: None, durability: Durability::None, ..Default::default() };
    let st = Store::open(&d, opts).unwrap();
    let span = |i: usize| {
        let mut s = Span::new(format!("t{}", i / 32), format!("s{i}"), "llm", i as i64);
        s.user_id = Some(format!("u{}", i / 16));
        s.input = format!("common w{} id{i} {} west", i % 256, if i % 2 == 0 { "north" } else { "south" });
        s.output = format!("w{} done", i % 256);
        if i == 123 {
            s.input.extend((0..3_000).map(|k| format!(" k{k:04}")));
        }
        s.attributes = (i % 8 == 0).then(|| json!({"group": "red"}));
        s
    };
    st.write((0..N).map(span)).unwrap();
    st.commit().unwrap();
    st.close().unwrap();
    let _lock = internals::writer_lock(&d).unwrap();
    let mut writer: tantivy::IndexWriter = internals::open_index(&d).unwrap().writer(50_000_000).unwrap();
    writer.set_merge_policy(Box::new(tantivy::merge_policy::NoMergePolicy));
    let ids = writer.index().searchable_segment_ids().unwrap();
    if ids.len() > 1 {
        writer.merge(&ids).wait().unwrap();
    }
    writer.wait_merging_threads().unwrap();
}

#[test]
#[ignore]
fn count() {
    let (name, times) = (std::env::var("CASE").unwrap(), std::env::var("TIMES").unwrap().parse::<usize>().unwrap());
    let (f, want) = case(&name);
    let st = Store::open(folder(), Options { read_only: true, ..Default::default() }).unwrap();
    assert_eq!(st.segments().unwrap().iter().filter(|s| s.index == "spans").count(), 1);
    for _ in 0..times {
        assert_eq!(st.count(&f).unwrap(), want as u64, "{name}");
    }
}
