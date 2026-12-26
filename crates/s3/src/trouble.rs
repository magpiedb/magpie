//! What a loop that tries again and again says in the log while it fails. One line per try buried the other lines of
//! the server: up to 86,400 a day from an uploader with no permission.
//!
//! It makes no text of its own out of an error: the caller's line is cut down already (`redact`). The time is a
//! parameter, so the tests need no wait.

use std::time::{Duration, Instant};

/// While a trouble lasts, one line per this time says so.
const REMIND: Duration = Duration::from_secs(10 * 60);

/// The trouble of one loop, from its first failure to the next try that works.
#[derive(Debug, Default)]
pub struct Trouble(Option<Lasting>);

#[derive(Debug)]
struct Lasting {
    since: Instant,
    tries: u64,
    /// When the first line was printed, or the last reminder.
    said: Instant,
    /// The kinds printed since then. Two kinds that take turns (a network that times out and breaks) are two lines, not
    /// one per try. A reminder empties it, so it holds at most the failures of `REMIND`.
    kinds: Vec<String>,
}

impl Trouble {
    /// A try failed, and `line` says so. Returns what to print: the line for the first failure and for a new kind of
    /// trouble; the line with how long it has lasted for a reminder; None for the same trouble again. `always`: never
    /// None (the last tries of a server that stops).
    pub fn failed(&mut self, now: Instant, always: bool, line: String) -> Option<String> {
        let kind = kind(&line);
        let Some(t) = &mut self.0 else {
            self.0 = Some(Lasting { since: now, tries: 1, said: now, kinds: vec![kind] });
            return Some(line);
        };
        t.tries += 1;
        if now.saturating_duration_since(t.said) >= REMIND {
            (t.said, t.kinds) = (now, vec![kind]);
            return Some(format!("{line} (still failing: {})", t.lasted(now)));
        }
        let new = !t.kinds.contains(&kind);
        if new {
            t.kinds.push(kind);
        }
        (new || always).then_some(line)
    }

    /// A try worked. After a trouble: how long it lasted, for one line that says that it is over.
    pub fn worked(&mut self, now: Instant) -> Option<String> {
        self.0.take().map(|t| t.lasted(now))
    }
}

impl Lasting {
    fn lasted(&self, now: Instant) -> String {
        let s = now.saturating_duration_since(self.since).as_secs();
        let time = match (s / 3600, s / 60 % 60, s % 60) {
            (0, 0, s) => format!("{s}s"),
            (0, m, s) => format!("{m}m {s}s"),
            (h, m, _) => format!("{h}h {m}m"),
        };
        format!("for {time}, {} {}", self.tries, if self.tries == 1 { "try" } else { "tries" })
    }
}

/// The line without the numbers that change while the trouble stays the same: of a manifest (a writer of a newer format
/// makes one every few seconds), of a commit, of retries. Every other number stays: `HTTP 403` is not `HTTP 503`.
fn kind(line: &str) -> String {
    let (mut kind, mut counted) = (String::with_capacity(line.len()), false);
    for word in line.split_inclusive(' ') {
        kind += if counted { word.trim_start_matches(|c: char| c.is_ascii_digit()) } else { word };
        counted = matches!(word.trim_end(), "manifest" | "commit" | "after");
    }
    kind
}

#[cfg(test)]
mod tests {
    use super::*;

    const DENIED: &str = "upload failed: S3 request failed (PUT seg): no permission, HTTP 403 AccessDenied";
    const DOWN: &str = "upload failed: S3 request failed (PUT seg): could not connect, after 10 retries";

    fn at(start: Instant, s: u64) -> Instant {
        start + Duration::from_secs(s)
    }

    #[test]
    fn the_first_failure_then_silence_then_a_reminder_then_the_end() {
        let (mut t, t0) = (Trouble::default(), Instant::now());
        assert_eq!(t.worked(t0), None, "nothing failed");
        let said: Vec<(u64, String)> = (0..1500).filter_map(|s| Some((s, t.failed(at(t0, s), false, DENIED.into())?))).collect();
        assert_eq!(
            said,
            [
                (0, DENIED.to_string()),
                (600, format!("{DENIED} (still failing: for 10m 0s, 601 tries)")),
                (1200, format!("{DENIED} (still failing: for 20m 0s, 1201 tries)")),
            ]
        );
        assert_eq!(t.worked(at(t0, 7500)).as_deref(), Some("for 2h 5m, 1500 tries"));
        assert_eq!(t.worked(at(t0, 7501)), None, "said once");
        // The next trouble is a first failure again, whatever was said before.
        assert_eq!(t.failed(at(t0, 7502), false, DENIED.into()).as_deref(), Some(DENIED));
        assert_eq!(t.worked(at(t0, 7503)).as_deref(), Some("for 1s, 1 try"));
    }

    #[test]
    fn another_kind_of_trouble_is_said_at_once() {
        let (mut t, t0) = (Trouble::default(), Instant::now());
        let mut say = |s: u64, line: &str| t.failed(at(t0, s), false, line.into());
        assert_eq!(say(0, DENIED).as_deref(), Some(DENIED));
        assert_eq!(say(1, DOWN).as_deref(), Some(DOWN));
        assert!((2..600).all(|s| say(s, if s % 2 == 0 { DENIED } else { DOWN }).is_none()), "two kinds that take turns");
        assert!(say(600, DOWN).unwrap().starts_with(DOWN));
        assert_eq!(say(601, DENIED).as_deref(), Some(DENIED), "after a reminder every other kind is new");
        let slow = DENIED.replace("403 AccessDenied", "503 SlowDown");
        assert_eq!(say(602, &slow), Some(slow.clone()), "another status is another kind");
    }

    #[test]
    fn a_number_that_moves_on_is_the_same_trouble() {
        let (mut t, t0) = (Trouble::default(), Instant::now());
        let newer = |n: u64, format: u32| format!("not loaded: io: s3://b/p: manifest {n}, the span index: format version {format}, and this build reads format version 14 only.");
        assert_eq!(t.failed(t0, false, newer(9, 15)), Some(newer(9, 15)));
        assert!((10..200).all(|n| t.failed(at(t0, n), false, newer(n, 15)).is_none()));
        assert_eq!(t.failed(at(t0, 200), false, newer(200, 16)), Some(newer(200, 16)), "another format is another trouble");
        assert_eq!(t.failed(at(t0, 201), false, DOWN.into()).as_deref(), Some(DOWN));
        assert_eq!(t.failed(at(t0, 202), false, DOWN.replace("10", "7")), None, "other retries");
    }

    #[test]
    fn the_last_tries_of_a_stop_are_all_said() {
        let (mut t, t0) = (Trouble::default(), Instant::now());
        t.failed(t0, false, DENIED.into());
        assert_eq!(t.failed(at(t0, 1), false, DENIED.into()), None);
        assert!((2..5).all(|s| t.failed(at(t0, s), true, DENIED.into()).as_deref() == Some(DENIED)));
    }
}
