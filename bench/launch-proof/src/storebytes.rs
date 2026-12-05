//! `store-bytes`: the three sizes of a Magpie store folder at rest (the disk contract of bench/fair-disk.mjs, for
//! the stores of the scale rows, which have no rest plan of their own): W the file lengths, A the allocated bytes,
//! L the segment files that the two `meta.json` name (`CommitPoint::files`, the rule of bench/magpie
//! `named_files`). Each inode once; symlinks not followed. Run it only on a store no process has open.
//!
//! magpie-proof store-bytes --store <dir> --out <file.json> [--label TEXT]

use crate::common::*;
use serde_json::{json, Map};
use std::collections::HashSet;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

/// (W, A, files) of every regular file under `root`, each (device, inode) once.
pub fn walk(root: &Path) -> std::io::Result<(u64, u64, u64)> {
    let mut seen = HashSet::new();
    let (mut w, mut a, mut n) = (0u64, 0u64, 0u64);
    let mut stack = vec![root.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d)? {
            let e = e?;
            let m = e.path().symlink_metadata()?;
            if m.is_dir() {
                stack.push(e.path());
            } else if m.is_file() && seen.insert((m.dev(), m.ino())) {
                w += m.len();
                a += m.blocks() * 512; // st_blocks is in 512-byte units on macOS and Linux
                n += 1;
            }
        }
    }
    Ok((w, a, n))
}

pub fn run(a: Args) -> Res<bool> {
    let store = a.path("store")?;
    let out = a.path("out")?;
    let label = a.str("label", "");
    a.finish()?;
    let (w, al, files) = walk(&store)?;
    let mut checks = Checks::default();
    let named = (|| -> Result<Vec<std::path::PathBuf>, String> {
        let cp = magpiedb::CommitPoint {
            wal_seq: 0,
            spans_meta: std::fs::read(store.join("meta.json")).map_err(|e| format!("meta.json: {e}"))?,
            traces_meta: std::fs::read(store.join("traces").join("meta.json")).map_err(|e| format!("traces/meta.json: {e}"))?,
        };
        cp.files().map_err(|e| format!("CommitPoint::files: {e}"))
    })();
    let mut l = None;
    let mut why = None;
    match &named {
        Ok(fs) => {
            let mut seen = HashSet::new();
            let mut sum = 0u64;
            let mut missing = 0u64;
            for f in fs {
                match store.join(f).symlink_metadata() {
                    Ok(m) if seen.insert((m.dev(), m.ino())) => sum += m.len(),
                    Ok(_) => {}
                    Err(_) => missing += 1,
                }
            }
            if missing == 0 {
                l = Some(sum);
            } else {
                why = Some(format!("{missing} named files are missing"));
            }
        }
        Err(e) => why = Some(e.clone()),
    }
    checks.add("L read from the store's own meta.json files", l.is_some(), json!({"why_not": why}));
    checks.add("L is not above W", l.is_some_and(|l| l <= w), json!({"L": l, "W": w}));
    let mut head = Map::new();
    head.insert("store".into(), json!(store.display().to_string()));
    let measured = json!({
        "folder_file_bytes": w, "folder_allocated_bytes": al, "published_file_bytes": l, "files": files,
        "named_files": named.as_ref().map(|v| v.len()).ok(),
        "method": "W: st_size of every regular file, each inode once; A: st_blocks x 512 of the same files (as du); L: st_size of the segment files that meta.json and traces/meta.json name (CommitPoint::files)",
    });
    finish(&out, "store-bytes", &a, &label, head, &checks, measured)
}
