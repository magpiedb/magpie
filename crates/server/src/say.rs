//! What the commands say to a person on the terminal (D592, D594): the start message of the server, the last line of
//! an import, and the numbers in them. A program reads the JSON of a command or of the API, not these texts; the
//! readers of the start message in this repo are in `crates/server/AGENTS.md` ("Tests").

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use magpiedb::{DropReport, OnPackError, OnRetentionDrop};

use crate::import::Report;

/// 1234567 -> "1,234,567".
pub fn commas(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// "1 span", "2,000 spans".
pub fn count(n: u64, one: &str) -> String {
    format!("{} {one}{}", commas(n), if n == 1 { "" } else { "s" })
}

/// A number of bytes in the unit that fits: "512 bytes", "3.1 KB", "20 MB", "1.5 GB" (1 KB is 1,024 bytes, as in the
/// flags that count in MB).
pub fn size(bytes: u64) -> String {
    if bytes < 1 << 10 {
        return count(bytes, "byte");
    }
    let (mut n, mut unit) = (bytes as f64 / 1024.0, "KB");
    for next in ["MB", "GB", "TB"] {
        // 1023.96 KB would be shown as 1024 KB.
        if n < 1023.5 {
            break;
        }
        (n, unit) = (n / 1024.0, next);
    }
    if n < 9.95 {
        format!("{n:.1} {unit}")
    } else {
        format!("{n:.0} {unit}")
    }
}

/// "0.03 s", "12 s", "3 min 20 s", "2 h 5 min".
pub fn took(d: Duration) -> String {
    match d.as_secs() {
        0..=9 => format!("{:.2} s", d.as_secs_f64()),
        s @ 10..=119 => format!("{s} s"),
        s @ 120..=7199 => format!("{} min {} s", s / 60, s % 60),
        s => format!("{} h {} min", s / 3600, s % 3600 / 60),
    }
}

/// A time span of a flag in the largest unit that it is a whole number of: "30 days", "36 hours", "90 seconds".
pub fn period(d: Duration) -> String {
    let s = d.as_secs();
    let (n, unit) = [(86_400, "day"), (3600, "hour"), (60, "minute")].into_iter().find(|(u, _)| s > 0 && s % u == 0).map_or((s, "second"), |(u, name)| (s / u, name));
    count(n, unit)
}

/// The last line of `magpie-server import`: what came in, what did not and the first reason, and what the store holds.
pub fn imported(r: &Report, spans: u64, traces: u64, time: Duration) -> String {
    let what = match (r.spans, r.scores) {
        (0, 0) => "nothing".into(),
        (s, 0) => count(s, "span"),
        (0, c) => count(c, "score"),
        (s, c) => format!("{} and {}", count(s, "span"), count(c, "score")),
    };
    let mut out = format!("imported {what} from {} in {}.", count(r.files as u64, "file"), took(time));
    let mut left = Vec::new();
    if r.skipped_lines > 0 {
        left.push(format!("{} skipped", count(r.skipped_lines, "line")));
    }
    if r.refused > 0 {
        left.push(if r.refused == 1 { "1 span or score refused".into() } else { format!("{} spans or scores refused", commas(r.refused)) });
    }
    if !left.is_empty() {
        out += &format!(" {}", left.join(", "));
        if let Some(p) = r.first_problems.first() {
            out += &format!("; the first: {} line {}: {}", p.file, p.line, p.reason);
        }
        out.push('.');
    }
    out + &format!(" The store now has {} in {}.", count(spans, "span"), count(traces, "trace"))
}

/// The line of the log for one drop of the retention (D593). `tenant`: None for the server with one store.
fn dropped(r: &DropReport, tenant: Option<&str>) -> String {
    let of = tenant.map_or(String::new(), |t| format!(" of tenant {t:?}"));
    let cut = match r.traces_cut {
        0 => String::new(),
        1 => ", 1 keeps its newer spans".into(),
        n => format!(", {} keep their newer spans", commas(n)),
    };
    format!("retention{of}: dropped {} that started before {} ({} went whole{cut}).", count(r.spans_dropped, "span"), crate::import::iso(r.cutoff), count(r.traces_dropped, "trace"))
}

/// `Options::on_retention_drop` of a store of the server: one line of the log for each drop that removed a span.
pub fn log_drops(tenant: Option<&str>) -> OnRetentionDrop {
    let tenant = tenant.map(str::to_owned);
    OnRetentionDrop::new(move |r| eprintln!("magpie-server: {}", dropped(r, tenant.as_deref())))
}

/// The lines of failed pack work that the log had in the last minute (`log_pack_errors`), of every store of the server.
static PACK_ERRORS: Mutex<Option<HashMap<String, Instant>>> = Mutex::new(None);

/// Is this line new, or a minute old? A job is tried again each minute, and it can fail for the same reason each time.
fn once_a_minute(said: &mut HashMap<String, Instant>, line: &str, now: Instant) -> bool {
    said.retain(|_, at| now.duration_since(*at) < Duration::from_secs(60));
    if said.contains_key(line) {
        return false;
    }
    said.insert(line.to_owned(), now);
    true
}

/// `Options::on_pack_error` of a store of the server: one line of the log for each reason, at most once a minute.
pub fn log_pack_errors(tenant: Option<&str>) -> OnPackError {
    let of = tenant.map_or(String::new(), |t| format!(" of tenant {t:?}"));
    OnPackError::new(move |why| {
        let line = format!("the tight pack{of}: the pack work failed: {why}. Nothing of the store changed; it is tried again.");
        let mut said = PACK_ERRORS.lock().unwrap_or_else(|e| e.into_inner());
        if once_a_minute(said.get_or_insert_default(), &line, Instant::now()) {
            eprintln!("magpie-server: {line}");
        }
    })
}

/// Where a program on this computer reaches `addr`: `0.0.0.0` and `[::]` mean "every address of this computer" to the
/// server, and no browser opens them everywhere.
pub fn reach(addr: SocketAddr) -> String {
    if addr.ip().is_unspecified() {
        format!("localhost:{}", addr.port())
    } else {
        addr.to_string()
    }
}

/// The start message: one line, then one row for each name and text, then an empty line. The rows of `addresses` come
/// last: a program that reads it (a test, a script) has the whole message when it has that row.
pub fn started(rows: &[(&str, String)]) -> String {
    let rows: String = rows.iter().map(|(name, text)| format!("  {name:<13}{text}\n")).collect();
    format!("magpie-server {} is running. Stop it with Ctrl-C.\n{rows}\n", env!("CARGO_PKG_VERSION"))
}

/// The row of the start message with both addresses (`http`, `grpc`), or of a read-only server, which takes no traces.
pub fn addresses(http: SocketAddr, grpc: SocketAddr, tls: bool, read_only: bool) -> (&'static str, String) {
    let (scheme, secure) = if tls { ("https", ", TLS") } else { ("http", "") };
    let (name, what) = if read_only { ("Queries", "read-only: it takes no traces") } else { ("Send traces", "OTLP/HTTP") };
    (name, format!("{scheme}://{} ({what}), {} (OTLP/gRPC{secure})", reach(http), reach(grpc)))
}

/// The row of `--trusted-proxy`, when it is given: only how many (the addresses are in the admin's own command line).
pub fn mcp_proxies(n: usize) -> Option<(&'static str, String)> {
    (n > 0).then(|| ("MCP proxies", format!("{n} trusted (--trusted-proxy); the MCP login limits count the caller that their forwarding headers name")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_reason_of_failed_pack_work_is_said_once_a_minute() {
        let (mut said, t0) = (HashMap::new(), Instant::now());
        let at = |s: u64| t0 + Duration::from_secs(s);
        assert!(once_a_minute(&mut said, "a", at(0)) && once_a_minute(&mut said, "b", at(1)));
        assert!(!once_a_minute(&mut said, "a", at(59)) && once_a_minute(&mut said, "a", at(60)));
        assert!(once_a_minute(&mut said, "c", at(500)) && said.len() == 1, "old lines are forgotten");
    }

    #[test]
    fn numbers_as_a_person_reads_them() {
        assert_eq!([0, 999, 1000, 1234567].map(commas), ["0", "999", "1,000", "1,234,567"]);
        assert_eq!([count(0, "span"), count(1, "span"), count(2000, "span")], ["0 spans", "1 span", "2,000 spans"]);
        for (bytes, want) in [
            (0, "0 bytes"),
            (1, "1 byte"),
            (1023, "1,023 bytes"),
            (1024, "1.0 KB"),
            (3_200, "3.1 KB"),
            (20 * 1024, "20 KB"),
            (1024 * 1024 - 1, "1.0 MB"),
            (5 << 20, "5.0 MB"),
            (3 << 29, "1.5 GB"),
            (250 << 30, "250 GB"),
            (3 << 40, "3.0 TB"),
            (5000 << 40, "5000 TB"),
        ] {
            assert_eq!(size(bytes), want, "{bytes}");
        }
        for (ms, want) in [(28, "0.03 s"), (9_990, "9.99 s"), (12_400, "12 s"), (200_000, "3 min 20 s"), (7_500_000, "2 h 5 min")] {
            assert_eq!(took(Duration::from_millis(ms)), want);
        }
        for (s, want) in [(86_400, "1 day"), (30 * 86_400, "30 days"), (36 * 3600, "36 hours"), (90, "90 seconds"), (3600, "1 hour"), (0, "0 seconds")] {
            assert_eq!(period(Duration::from_secs(s)), want);
        }
    }

    #[test]
    fn the_last_line_of_an_import() {
        let r = Report { spans: 9, files: 1, ..Default::default() };
        assert_eq!(imported(&r, 9, 3, Duration::from_millis(28)), "imported 9 spans from 1 file in 0.03 s. The store now has 9 spans in 3 traces.");
        let problem = |line, reason: &str| crate::import::Problem { file: "in.ndjson".into(), line, reason: reason.into() };
        let r = Report { spans: 1, scores: 2000, files: 2, skipped_lines: 1, refused: 3, first_problems: vec![problem(4, "not JSON"), problem(5, "no start")], ..Default::default() };
        assert_eq!(
            imported(&r, 1_201, 1, Duration::from_secs(61)),
            "imported 1 span and 2,000 scores from 2 files in 61 s. 1 line skipped, 3 spans or scores refused; the first: in.ndjson line 4: not JSON. The store now has 1,201 spans in 1 trace."
        );
        assert_eq!(imported(&Report { files: 1, ..Default::default() }, 0, 0, Duration::ZERO), "imported nothing from 1 file in 0.00 s. The store now has 0 spans in 0 traces.");
    }

    #[test]
    fn the_line_of_a_retention_drop() {
        let r = DropReport { cutoff: 1_764_000_000_000, spans_dropped: 1234, traces_dropped: 56, traces_cut: 0, segments_removed: 1 };
        assert_eq!(dropped(&r, None), "retention: dropped 1,234 spans that started before 2025-11-24T16:00:00Z (56 traces went whole).");
        assert_eq!(dropped(&DropReport { spans_dropped: 1, traces_dropped: 0, traces_cut: 1, ..r.clone() }, Some("acme")), "retention of tenant \"acme\": dropped 1 span that started before 2025-11-24T16:00:00Z (0 traces went whole, 1 keeps its newer spans).");
        assert!(dropped(&DropReport { traces_cut: 2000, ..r }, None).ends_with("(56 traces went whole, 2,000 keep their newer spans)."));
    }

    #[test]
    fn the_start_message_names_an_address_that_a_browser_opens() {
        let a = |s: &str| s.parse::<SocketAddr>().unwrap();
        assert_eq!(addresses(a("127.0.0.1:4318"), a("127.0.0.1:4317"), false, false), ("Send traces", "http://127.0.0.1:4318 (OTLP/HTTP), 127.0.0.1:4317 (OTLP/gRPC)".into()));
        assert_eq!(addresses(a("0.0.0.0:4318"), a("[::]:4317"), true, false).1, "https://localhost:4318 (OTLP/HTTP), localhost:4317 (OTLP/gRPC, TLS)");
        assert_eq!(addresses(a("192.168.1.20:80"), a("[::1]:4317"), false, true), ("Queries", "http://192.168.1.20:80 (read-only: it takes no traces), [::1]:4317 (OTLP/gRPC)".into()));
        let text = started(&[("Viewer", "http://127.0.0.1:4318/".into()), ("Data", "/x (0 spans)".into())]);
        assert_eq!(text, format!("magpie-server {} is running. Stop it with Ctrl-C.\n  Viewer       http://127.0.0.1:4318/\n  Data         /x (0 spans)\n\n", env!("CARGO_PKG_VERSION")));
        assert_eq!(mcp_proxies(0), None);
        assert_eq!(mcp_proxies(2).unwrap().1, "2 trusted (--trusted-proxy); the MCP login limits count the caller that their forwarding headers name");
    }
}
