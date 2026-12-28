//! The packs of a store in a bucket (ANU-157, gate 9b; docs/agent-pack-bucket.md). A pack is one more file of a commit:
//! `packs/<id>-<generation>-<16 hex digits>.pack` in a manifest, `seg/<writer id>/packs/<the same>` in the bucket. It goes up,
//! comes down and is cleaned up as a segment file. This file has what is special about it.
//!
//! Only the test format has packs (the feature `test-next-format` of the core). In every other build no commit names one,
//! and a manifest that does is refused.

use std::fs::File;
use std::path::Path;

use magpiedb::internals::pack::{format, read};

/// The folder of the packs in the folder of the span index.
pub(crate) const DIR: &str = "packs/";

/// Is this the name of a pack as a manifest has it: `packs/`, two numbers as they are written, 16 small hex digits,
/// `.pack`? A name is a path in a download, so nothing else passes: no folder, no file in work, no other way to write a
/// number.
pub(crate) fn is_name(name: &str) -> bool {
    magpiedb::testing::NEXT_FORMAT && name.strip_prefix(DIR).is_some_and(is_file)
}

fn is_file(name: &str) -> bool {
    let number = |n: Option<&str>, most: u64| n.and_then(|n| n.parse::<u64>().ok().filter(|v| *v <= most && v.to_string() == n)).is_some();
    let mut parts = name.strip_suffix(".pack").unwrap_or_default().split('-');
    let (id, generation, random) = (parts.next(), parts.next(), parts.next());
    let random = random.is_some_and(|r| r.len() == 16 && r.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')));
    number(id, u64::MAX) && number(generation, u32::MAX.into()) && random && parts.next().is_none()
}

/// What a pack job or the check of a pack leaves in `packs/` when its process stops (docs/agent-pack-job.md of the core).
/// It holds text of users, and no commit names it.
pub(crate) fn in_work(name: &str) -> bool {
    name.ends_with(".source.tmp") || (name.starts_with("pack-") && name.ends_with(".tmp"))
}

/// Is `name` in the folder `packs/` a thing of this crate or of the core, so that a sweep may delete it?
pub(crate) fn is_ours(name: &str) -> bool {
    is_file(name) || in_work(name)
}

/// The bytes at the end of a pack file that its open reads (`FileAt::end`): from the first of the parts that the open
/// needs to the last byte. The writer puts those parts behind the frames and the lists (docs/pack-design.md 3.2).
/// None: not a pack that this build reads.
pub(crate) fn end_of(file: &File, len: u64) -> Option<u64> {
    let foot = format::Footer::read(len, |at, n| {
        let mut bytes = vec![0; n];
        read::Source::read(file, at, &mut bytes)?;
        Ok(bytes)
    })
    .ok()?;
    let needed = [format::START, format::DIRECTORY, format::WORD_PAGES, format::KEY_PAGES, format::BLOCKS];
    let first = foot.parts.iter().filter(|p| needed.contains(&p.kind)).map(|p| p.at).min()?;
    Some(len - first)
}

/// Is the pack at `path` whole, as `internals::file_ok` asks it of a segment file: its footer against its checksum, or with
/// `read_all` every byte of it.
pub(crate) fn file_ok(path: &Path, read_all: bool) -> bool {
    let Ok(file) = File::open(path) else { return false };
    let Ok(len) = file.metadata().map(|m| m.len()) else { return false };
    let foot = format::Footer::read(len, |at, n| {
        let mut bytes = vec![0; n];
        read::Source::read(&file, at, &mut bytes)?;
        Ok(bytes)
    });
    match foot {
        Ok(foot) if read_all => read::Pack::open(Box::new(file), foot.id, foot.generation).and_then(|p| p.whole()).is_ok(),
        other => other.is_ok(),
    }
}
