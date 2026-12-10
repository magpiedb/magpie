//! The command line as an operator meets it (user review F7, F8): `--version`, the answer to a wrong flag, the words
//! of `--help`, the message of an import into a store that cannot be opened.

mod common;

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn server() -> Command {
    Command::new(env!("CARGO_BIN_EXE_magpie-server"))
}

/// Runs the binary to its end; returns its exit code, stdout and stderr.
fn run(args: &[&str]) -> (Option<i32>, String, String) {
    let out = server().args(args).stdin(Stdio::null()).output().unwrap();
    (out.status.code(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
}

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("magpie-server-cli-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// `--version` names the build and the store format it reads. Before: "--version needs a value" and the usage.
#[test]
fn version() {
    for flag in ["--version", "-V"] {
        let (code, out, err) = run(&[flag]);
        assert_eq!(code, Some(0), "{flag}: {err}");
        let want = format!("magpie-server {} (store format {}, GenAI mapping v{})", env!("CARGO_PKG_VERSION"), magpiedb::internals::SCHEMA_VERSION, magpie_server::genai::MAPPING_VERSION);
        assert_eq!(out.trim(), want, "{flag}");
    }
}

/// A wrong flag: the reason and one line that points to `--help`, exit code 2. Before: the reason, then the whole
/// usage (90 lines), so the reason scrolled away.
#[test]
fn a_wrong_flag_gives_the_reason_and_a_hint() {
    let dir = temp("flags");
    let d = dir.join("x");
    let d = d.to_str().unwrap();
    for (args, reason) in [
        (&["--dir", d, "--http-addr", "localhost:4318"][..], "an IP address and a port"),
        (&["--dir", d, "--no-such-flag", "1"], "unknown flag --no-such-flag"),
        (&["--dir", d, "--retention"], "--retention needs a value"),
        (&["keygen", "--tenant", "Acme", "--rights", "read"], "tenant"),
        (&["keygen", "--rights", "read", "--expires", "tomorrow"], "give a date (2027-01-31)"),
        (&["import", "--dir", d, "--format", "csv", "file"], "--format \"csv\""),
        (&["import", "--dir", d, "file"], "--format is required"),
    ] {
        let (code, out, err) = run(args);
        assert_eq!(code, Some(2), "{args:?}: {err}");
        assert!(out.is_empty(), "{args:?}: {out}");
        let lines: Vec<&str> = err.lines().collect();
        assert_eq!(lines.len(), 2, "{args:?}: the reason and one hint: {err}");
        assert!(lines[0].starts_with("magpie-server: ") && lines[0].contains(reason), "{args:?}: {err}");
        assert!(lines[1].contains("magpie-server --help"), "{args:?}: {err}");
    }
    assert!(!Path::new(d).exists(), "no store folder");
    // The usage itself is still there, on stdout, with exit code 0.
    let (code, out, _) = run(&["--help"]);
    assert!(code == Some(0) && out.starts_with("usage: magpie-server") && out.lines().count() > 50);
    std::fs::remove_dir_all(dir).unwrap();
}

/// `--help` says what the server does (the README and the code): a body that is too slow is a `503` with
/// `Retry-After` for OTLP over HTTP and `408` for the other routes, and `DEADLINE_EXCEEDED` over gRPC; with no keys
/// on a loopback address the server answers `localhost` and every IP address. Before: "408; gRPC ... CANCELLED" and
/// "only to localhost and loopback addresses".
#[test]
fn the_help_says_what_the_server_does() {
    let (_, out, _) = run(&["--help"]);
    let flag = |name: &str| -> String {
        let start = out.find(&format!("[{name} ")).unwrap_or_else(|| panic!("{name} is not in --help"));
        let end = out[start + 1..].find("\n  [").map_or(out.len(), |e| start + 1 + e);
        out[start..end].split_whitespace().collect::<Vec<_>>().join(" ")
    };
    let body = flag("--body-timeout");
    assert!(body.contains("503") && body.contains("Retry-After") && body.contains("408") && body.contains("DEADLINE_EXCEEDED") && !body.contains("CANCELLED"), "{body}");
    // The default body limit of the help is the one of the code (ANU-87: 64 MiB, the OTLP spec's default).
    let body_limit = flag("--max-body-bytes");
    assert!(body_limit.starts_with(&format!("[--max-body-bytes {}]", magpie_server::MAX_BODY)), "{body_limit}");
    let host = flag("--allowed-host");
    assert!(host.contains("localhost and IP addresses") && !host.contains("loopback addresses;") && !host.contains("only to localhost and loopback"), "{host}");
}

/// An import into a folder that is not a store of this build: the reason of the store, one dot, and no word about a
/// running server (none runs). Before: "... Nothing was changed.. (A server on the same store must be stopped for an
/// import.)". A store that a server holds: the hint about the server stays.
#[test]
fn an_import_into_a_store_it_cannot_open_says_why() {
    let dir = temp("import-open");
    let newer = dir.join("newer");
    copy_dir(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/stores/v14-newer"), &newer);
    std::fs::write(dir.join("in.ndjson"), "").unwrap();
    let input = dir.join("in.ndjson");
    let (code, _, err) = run(&["import", "--dir", newer.to_str().unwrap(), "--format", "magpie", input.to_str().unwrap()]);
    assert_eq!(code, Some(1), "{err}");
    assert!(err.contains("Nothing was changed.") && !err.contains("..") && !err.contains("A server on the same store"), "{err}");

    let held = dir.join("held");
    let mut cmd = server();
    cmd.args(["--dir", held.to_str().unwrap(), "--durability", "none"]);
    let started = common::start(cmd);
    let (code, _, err) = run(&["import", "--dir", held.to_str().unwrap(), "--format", "magpie", input.to_str().unwrap()]);
    assert_eq!(code, Some(1), "{err}");
    assert!(err.contains("another writer has this store open") && err.contains("A server on the same store must be stopped for an import") && !err.contains(".."), "{err}");
    assert!(Command::new("kill").args(["-TERM", &started.child.id().to_string()]).status().unwrap().success());
    let mut child = started.child;
    assert!(child.wait().unwrap().success());
    std::fs::remove_dir_all(dir).unwrap();
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        if e.file_type().unwrap().is_dir() {
            copy_dir(&e.path(), &to.join(e.file_name()));
        } else {
            std::fs::copy(e.path(), to.join(e.file_name())).unwrap();
        }
    }
}

/// ANU-88. With more open tenant stores allowed than the thread limit of the system has room for, the start says
/// so in one WARNING line with the numbers, and the server starts all the same (the router checks before each
/// open). With the default (100) there is no such line on a system with room (macOS: 6,144 threads).
#[test]
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn too_many_open_tenants_for_the_thread_limit_is_a_warning() {
    let limit = magpie_server::threads::tightest().expect("a thread limit");
    // More stores than the threads of the limit could hold even with no reserve.
    let too_many = limit.max / magpie_server::threads::store_threads() + 1;
    for (max_open, warned) in [(too_many.to_string(), true), ("1".to_string(), false)] {
        let dir = temp(&format!("threads-{warned}"));
        let mut cmd = server();
        cmd.args(["--tenants-dir", dir.to_str().unwrap(), "--auth", "trusted-header", "--no-ui", "--max-open-tenants", &max_open]);
        let mut started = common::start(cmd);
        started.child.kill().unwrap();
        started.child.wait().unwrap();
        let err = started.err.join().unwrap();
        assert_eq!(err.contains("WARNING: --max-open-tenants"), warned, "{err}");
        if warned {
            assert!(err.contains(&format!("{} for each open store", magpie_server::threads::store_threads())) && err.contains(&format!("allows {}", limit.max)), "{err}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
