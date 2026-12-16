//! Offline ANU-148 experiment. Run only on a closed benchmark store.
//! No changes to the engine, the source files or the live segment set.
mod boundary;
mod pages;
mod pool;
use serde_json::json;
fn read_trial() -> bool {
    !cfg!(test)
        && (instructions()
            || std::env::args_os().nth(2).as_deref() == Some(std::ffi::OsStr::new("--reads")))
}

fn instructions() -> bool {
    std::env::args_os().nth(2).as_deref() == Some(std::ffi::OsStr::new("--instructions"))
}

#[cfg(target_os = "macos")]
fn counter() -> u64 {
    // SAFETY: v4 is zero-initializable and the matching flavor writes one v4.
    let mut info: libc::rusage_info_v4 = unsafe { std::mem::zeroed() };
    let status = unsafe {
        libc::proc_pid_rusage(
            std::process::id() as i32,
            libc::RUSAGE_INFO_V4,
            &mut info as *mut _ as *mut libc::rusage_info_t,
        )
    };
    assert_eq!(status, 0);
    assert!(info.ri_instructions > 0);
    info.ri_instructions
}
#[cfg(not(target_os = "macos"))]
fn counter() -> u64 {
    panic!("--instructions needs macOS")
}

// Local codec microbench, separate from both the query harness and Gate 6.
// Rotate the first implementation on every repetition. Retain no data values.
struct Trials {
    counts: bool,
    samples: Vec<Vec<u64>>,
}
impl Trials {
    fn new(n: usize) -> Self {
        Self {
            counts: instructions(),
            samples: vec![vec![]; n],
        }
    }
    fn compare<T: PartialEq>(&mut self, want: &T, mut read: impl FnMut(usize) -> T) {
        let n = self.samples.len();
        for rep in 0..n {
            for i in 0..n {
                let side = (i + rep) % n;
                let start = (!self.counts).then(std::time::Instant::now);
                let before = self.counts.then(counter);
                let result = std::hint::black_box(read(side));
                let units = match start {
                    Some(t) => t.elapsed().as_nanos() as u64,
                    None => counter().checked_sub(before.unwrap()).unwrap(),
                };
                assert!(&result == want, "lookup differs");
                self.samples[side].push(units);
            }
        }
    }
    fn emit(&self, kind: &str) {
        let key = if self.counts {
            "instructions"
        } else {
            "samples_ns"
        };
        eprintln!("{}", json!({"trial":kind,(key):self.samples}));
    }
}
fn main() {
    let folder = std::env::args_os().nth(1).expect("closed benchmark store");
    let index = magpiedb::internals::open_index(&folder).unwrap();
    let search = magpiedb::internals::searcher(&index).unwrap();
    for seg in search.segment_readers() {
        assert_eq!(
            seg.num_deleted_docs(),
            0,
            "merge live documents before the experiment"
        );
        let id = seg.segment_id().uuid_string();
        let input = boundary::measure(seg, "x_in");
        let output = boundary::measure(seg, "x_out");
        let pool = pool::measure(seg);
        println!(
            "{}",
            json!({"segment":id,"input":input,"output":output,"pool":pool})
        );
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use magpiedb::{internals, Durability, Options, Span, Store};
    use std::path::Path;
    fn round_trip(d: &Path) -> (u64, u64, u64) {
        let idx = internals::open_index(d).unwrap();
        let s = internals::searcher(&idx).unwrap();
        let (mut docs, mut hits, mut refs) = (0, 0, 0);
        for seg in s.segment_readers() {
            assert_eq!(seg.num_deleted_docs(), 0);
            let pool = pool::measure(seg);
            docs += pool["docs"].as_u64().unwrap();
            refs += pool["refs"].as_u64().unwrap();
            hits += boundary::measure(seg, "x_in")["positions"]
                .as_u64()
                .unwrap();
            boundary::measure(seg, "x_out");
        }
        (docs, hits, refs)
    }
    #[test]
    fn rebuild_after_upsert_and_purge() {
        let root = tempfile::tempdir().unwrap();
        let open = || {
            Store::open(
                root.path(),
                Options {
                    pieces: true,
                    commit_interval: None,
                    durability: Durability::Os,
                    ..Default::default()
                },
            )
            .unwrap()
        };
        let st = open();
        let mut spans = vec![];
        let mut data = String::new();
        for i in 0..12 {
            for j in 0..400 {
                data.push_str(&format!("line{i}x{j} 雪 café "));
            }
            for t in ["first", "second", "third"] {
                let mut span = Span::new(t, i.to_string(), "llm", i);
                span.input = data.clone();
                if t == "first" {
                    span.output = "marker-for-deleted-trace".into();
                }
                spans.push(span);
            }
        }
        st.write(spans).unwrap();
        st.commit().unwrap();
        st.close().unwrap();
        let (docs, hits, refs) = round_trip(root.path());
        assert_eq!(docs, 36);
        assert!(hits > 0 && refs > 0);
        let st = open();
        let mut edited = Span::new("second", "0", "llm", 0);
        edited.input = "new version".into();
        st.upsert([edited]).unwrap();
        st.commit().unwrap();
        st.delete_trace("first").unwrap();
        st.commit().unwrap();
        assert_eq!(st.purge_deleted().unwrap().segments_with_deleted, 0);
        st.close().unwrap();
        let (docs, _, _) = round_trip(root.path());
        assert_eq!(docs, 24);
        let st = open();
        assert!(st.get_span("first", "11").unwrap().is_none());
        assert_eq!(
            st.get_span("second", "0").unwrap().unwrap().input,
            "new version"
        );
        for t in ["second", "third"] {
            assert!(st.get_span(t, "11").unwrap().unwrap().input == data);
        }
        st.close().unwrap();
    }
}
