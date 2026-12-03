//! Helpers of the tests that look at every byte of a store folder (`compat.rs`, `fixtures.rs`).
#![allow(dead_code)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let t = to.join(e.file_name());
        match e.file_type().unwrap().is_dir() {
            true => copy_dir(&e.path(), &t),
            // A file that Tantivy removed while this copied (a temporary file of an open store) is passed over.
            false => match std::fs::copy(e.path(), &t) {
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                r => {
                    r.unwrap();
                }
            },
        }
    }
}

/// Every file and folder under `d`: the bytes of a file, None for a folder.
pub fn files(d: &Path) -> BTreeMap<PathBuf, Option<Vec<u8>>> {
    let mut out = BTreeMap::new();
    let mut todo = vec![d.to_path_buf()];
    while let Some(p) = todo.pop() {
        let Ok(list) = std::fs::read_dir(&p) else { continue };
        for e in list {
            let e = e.unwrap();
            let rel = e.path().strip_prefix(d).unwrap().to_path_buf();
            if e.file_type().unwrap().is_dir() {
                todo.push(e.path());
                out.insert(rel, None);
            } else {
                out.insert(rel, Some(std::fs::read(e.path()).unwrap()));
            }
        }
    }
    out
}

/// What differs between two looks at a folder. The one exception of the door (A-I3): an open may make the empty
/// lock file of a writer.
pub fn changes(before: &BTreeMap<PathBuf, Option<Vec<u8>>>, after: &BTreeMap<PathBuf, Option<Vec<u8>>>) -> Vec<String> {
    let lock = |p: &PathBuf, v: &Option<Vec<u8>>| [".magpie-writer.lock", "s3-writer.lock"].iter().any(|l| p == Path::new(l)) && v.as_ref().is_some_and(|b| b.is_empty());
    let mut out = Vec::new();
    for (p, v) in before {
        match after.get(p) {
            None => out.push(format!("{} is gone", p.display())),
            Some(w) if w != v => out.push(format!("{} changed", p.display())),
            _ => {}
        }
    }
    out.extend(after.iter().filter(|(p, v)| !before.contains_key(*p) && !lock(p, v)).map(|(p, _)| format!("{} is new", p.display())));
    out
}

