//! The two Magpie stores: the live one (every text, pieces on) and the facts store (no text of a packed row).
use crate::runs::{Runs, Source};
use crate::util::*;
use magpiedb::{Durability, Options, Store};
use serde_json::json;
use std::collections::BTreeMap;
use std::path::Path;

pub fn options(read_only: bool) -> Options {
    Options { pieces: true, read_only, durability: Durability::None, commit_interval: None, ..Default::default() }
}
pub fn read_only(dir: &str) -> Res<Store> { Ok(Store::open(dir, options(true))?) }

/// Waits until the merges of the store are done, as a store that was open for a while.
pub fn settle(dir: &str, o: Options) -> Res<()> {
    let s = Store::open(dir, o)?;
    std::thread::sleep(std::time::Duration::from_millis(250));
    while magpiedb::testing::joining(&s) { std::thread::sleep(std::time::Duration::from_millis(50)) }
    s.close()?;
    Ok(())
}
/// The bytes of the files that the last commit names: (the span index, the traces index), and by kind.
pub fn bytes(dir: &str) -> Res<(u64, u64, BTreeMap<String, u64>)> {
    let live = magpiedb::internals::live_folder(dir)?;
    let cp = magpiedb::CommitPoint { wal_seq: 0, spans_meta: std::fs::read(live.join("meta.json"))?, traces_meta: std::fs::read(live.join("traces/meta.json"))? };
    let (mut spans, mut traces, mut kinds) = (0, 0, BTreeMap::new());
    for f in cp.files()? {
        let n = std::fs::metadata(live.join(&f))?.len();
        let t = f.starts_with("traces");
        if t { traces += n } else { spans += n }
        *kinds.entry(format!("{}{}", if t { "traces " } else { "" }, f.extension().map_or("?".into(), |e| e.to_string_lossy()))).or_insert(0) += n;
    }
    Ok((spans, traces, kinds))
}

pub fn live(source: &str, dir: &str) -> Res<()> {
    let src = Source::open(source)?;
    let s = Store::open(dir, options(false))?;
    let (mut batch, mut size) = (vec![], 0);
    src.each(|_, line| {
        batch.push(src.span(line)?);
        size += line.len();
        if batch.len() == 1000 || size > 64 << 20 { s.write(std::mem::take(&mut batch))?; size = 0 }
        Ok(())
    })?;
    if !batch.is_empty() { s.write(batch)?; }
    s.commit()?;
    s.close()?;
    settle(dir, options(false))?;
    let b = bytes(dir)?;
    println!("{}", json!({"store": Path::new(dir).file_name().map(|n| n.to_string_lossy()), "span_index": b.0, "traces_index": b.1, "kinds": b.2}));
    Ok(())
}

/// The facts store: the packed rows in the order of the packs, each text as "." (the store then knows that the span has
/// one, and no word is indexed), then every other span as it is.
pub fn facts(runs: &Runs, packed: &[usize], stay: &[usize], dir: &str, o: impl Fn(bool) -> Options) -> Res<()> {
    let src = Source::open(&runs.source)?;
    let s = Store::open(dir, o(false))?;
    let lines: Vec<((u64, u32), bool)> = packed.iter().flat_map(|r| runs.runs[*r].lines.iter().map(|l| (*l, true))).collect();
    let mut rest: Vec<((u64, u32), bool)> = stay.iter().flat_map(|r| runs.runs[*r].lines.iter()).chain(&runs.live).map(|l| (*l, false)).collect();
    rest.sort();
    let all: Vec<_> = lines.into_iter().chain(rest).collect();
    for part in all.chunks(1000) {
        let spans = par(part.len(), THREADS, |i| src.at(part[i].0).map(|mut s| {
            if part[i].1 { for t in [&mut s.input, &mut s.output] { if !t.is_empty() { *t = ".".into() } } }
            s
        }));
        s.write(spans.into_iter().collect::<Res<Vec<_>>>()?)?;
    }
    s.commit()?;
    s.close()?;
    Ok(())
}
