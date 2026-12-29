//! A NORMAL build (no packs) and the repairs of gate 9a of the tight pack (review/pack-fixes-9a.md): `CommitPoint`
//! gets no new error there. The tests of a build with packs: `tests/pack_copies_fixes.rs`.
#![cfg(not(feature = "test-next-format"))]

use std::sync::{Arc, Mutex};

use magpiedb::{CommitPoint, Options, Span, Store};

/// A payload that cannot be read: `files` gives the segment files as before, and `packs` nothing.
#[test]
fn a_payload_that_cannot_be_read_is_no_error_of_the_files() {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let dir = std::env::temp_dir().join(format!("magpie-pack-normal-{}-{nanos:x}", std::process::id()));
    let st = Store::open(&dir, Options::default()).unwrap();
    let last: Arc<Mutex<Option<CommitPoint>>> = Arc::default();
    let keep = last.clone();
    st.on_commit(move |cp| *keep.lock().unwrap() = Some(cp.clone())).unwrap();
    st.write(vec![Span::new("t", "s", "tool_call", 1_000)]).unwrap();
    st.commit().unwrap();
    let cp = last.lock().unwrap().clone().expect("a commit");
    let files = cp.files().unwrap();
    assert!(!files.is_empty());
    let mut meta: serde_json::Value = serde_json::from_slice(&cp.spans_meta).unwrap();
    meta["payload"] = "not a payload".into();
    let odd = CommitPoint { spans_meta: serde_json::to_vec(&meta).unwrap(), ..cp.clone() };
    assert_eq!((odd.files().unwrap(), odd.packs().unwrap().len()), (files, 0));
    drop(st);
    std::fs::remove_dir_all(&dir).unwrap();
}
