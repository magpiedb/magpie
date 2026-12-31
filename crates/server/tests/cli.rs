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
        (&["start"], "\"start\" is no command and no flag"),
        (&["--dir", d, "traces", "x"], "\"traces\" is no command and no flag"),
        (&["keygen", "--tenant", "Acme", "--rights", "read"], "tenant"),
        (&["keygen", "--rights", "read", "--expires", "tomorrow"], "give a date (2027-01-31)"),
        (&["import", "--dir", d, "--format", "csv", "file"], "--format \"csv\""),
        (&["import", "--dir", d, "file"], "--format is required"),
        (&["--dir", d, "--pieces=no"], "--pieces \"no\": must be on or off"),
        (&["--dir", d, "--pieces", "no"], "\"no\" is no command and no flag"),
        (&["--dir", d, "--store-block-kb", "3"], "from 4 to 16384"),
        (&["--dir", d, "--store-block-kb", "262144"], "from 4 to 16384"),
        (&["--s3", "s3://b/p", "--read-only", "--cache-dir", d, "--store-block-kb", "256"], "--store-block-kb is for the writer"),
        (&["--s3", "s3://b/p", "--read-only", "--cache-dir", d, "--pack-after", "7d"], "--pack-after is for the writer"),
        (&["--s3", "s3://b/p", "--read-only", "--cache-dir", d, "--pack-scan-mb", "64"], "--pack-scan-mb is for the writer"),
        (&["import", "--dir", d, "--format", "magpie", "--store-block-kb", "256KB", "file"], "from 4 to 16384"),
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
    for help in ["--help", "help"] {
        let (code, out, _) = run(&[help]);
        assert!(code == Some(0) && out.starts_with("usage: magpie-server") && out.lines().count() > 50, "{help}");
    }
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

/// `keygen --keys-file` (D590): the key alone on stdout, its line in the file, and one line that says what to do.
/// The file is made for its owner only; a file that is there keeps every byte, its mode and the link to it.
#[cfg(unix)]
#[test]
fn keygen_adds_the_key_to_the_key_file() {
    use std::os::unix::fs::PermissionsExt;
    let dir = temp("keygen");
    let file = dir.join("keys.jsonl");
    let path = file.to_str().unwrap();
    let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    let left = || {
        let mut names: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        names.sort();
        names
    };

    let (code, out, err) = run(&["keygen", "--rights", "read,write", "--keys-file", path]);
    assert_eq!(code, Some(0), "{err}");
    let key = out.trim_end().to_owned();
    assert!(key.len() == 68 && key.starts_with("mgp_") && out == format!("{key}\n"), "the key alone: {out}");
    assert!(err.lines().count() == 1 && !err.contains(&key[4..]), "{err}");
    for part in ["shown only now", "Authorization: Bearer <key>", &format!("--auth keys --keys-file {path}")] {
        assert!(err.contains(part), "{part}: {err}");
    }
    assert_eq!(mode(&file), 0o600);
    assert_eq!(left(), ["keys.jsonl"], "no temporary file and no lock file");
    let first = std::fs::read_to_string(&file).unwrap();
    assert!(!first.contains(&key[4..]) && first.ends_with("}\n") && first.lines().count() == 1, "{first}");

    // A file that is there: a comment, no newline at the end, another mode, reached over a link.
    let mine = format!("# the keys of production\n\n{}", first.trim_end());
    std::fs::write(&file, &mine).unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o640)).unwrap();
    let link = dir.join("link.jsonl");
    std::os::unix::fs::symlink("keys.jsonl", &link).unwrap();
    let (code, second, err) = run(&["keygen", "--tenant", "acme", "--rights", "read", "--expires", "2099-01-31", "--keys-file", link.to_str().unwrap()]);
    assert_eq!(code, Some(0), "{err}");
    let now = std::fs::read_to_string(&file).unwrap();
    let added = now.strip_prefix(&format!("{mine}\n")).unwrap_or_else(|| panic!("the old bytes changed: {now}"));
    assert!(added.starts_with(r#"{"tenant": "acme", "rights": ["read"], "sha256": ""#) && added.ends_with("\"expires\": \"2099-01-31T00:00:00Z\"}\n"), "{added}");
    assert!(std::fs::symlink_metadata(&link).unwrap().is_symlink() && mode(&file) == 0o640, "{:o}", mode(&file));
    let keys = magpie_server::auth::Keys::open(&file, false).unwrap();
    assert_eq!(keys.len(), 2);
    assert_ne!(second.trim_end(), key);

    // Not a key file, a folder, a folder that is not there, a link to nothing: refused, no key, nothing changed.
    let notes = dir.join("notes.txt");
    std::fs::write(&notes, "my notes\n").unwrap();
    let nowhere = dir.join("nowhere.jsonl");
    std::os::unix::fs::symlink("gone.jsonl", &nowhere).unwrap();
    let before = left();
    for (bad, why) in [(notes.clone(), "is not a key file of magpie-server, so nothing was changed: line 1"), (dir.clone(), "not a file"), (dir.join("no/keys.jsonl"), "cannot open the folder"), (nowhere, "cannot read")] {
        let (code, out, err) = run(&["keygen", "--rights", "read", "--keys-file", bad.to_str().unwrap()]);
        assert!(code == Some(1) && out.is_empty() && err.contains(why) && err.contains("No key was made"), "{bad:?}: {code:?} {out} {err}");
    }
    assert_eq!(std::fs::read_to_string(&notes).unwrap(), "my notes\n");
    assert_eq!(left(), before);

    // `>> keys.jsonl` with the flag would put the key itself into the key file.
    let out = server().args(["keygen", "--rights", "read", "--keys-file", path]).stdout(std::fs::OpenOptions::new().append(true).open(&file).unwrap()).output().unwrap();
    assert!(out.status.code() == Some(2) && String::from_utf8_lossy(&out.stderr).contains("leave out `>>"), "{out:?}");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), now);

    // Many at once: no key is lost.
    let runs: Vec<_> = (0..12).map(|_| server().args(["keygen", "--rights", "write", "--keys-file", path]).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap()).collect();
    for mut r in runs {
        assert!(r.wait().unwrap().success());
    }
    assert_eq!(magpie_server::auth::Keys::open(&file, false).unwrap().len(), 14);
    assert_eq!(left(), before);

    // With no flag: as in 0.1.0, the line on stdout and the key on stderr.
    let (code, out, err) = run(&["keygen", "--rights", "read"]);
    assert!(code == Some(0) && out.starts_with(r#"{"tenant": "default""#) && err.lines().last().unwrap().starts_with("mgp_"), "{out} {err}");
    std::fs::remove_dir_all(dir).unwrap();
}

/// A key that `keygen --keys-file` adds works on a running server with no restart.
#[test]
fn a_running_server_takes_a_key_of_keygen() {
    let dir = temp("keygen-live");
    let file = dir.join("keys.jsonl");
    let path = file.to_str().unwrap();
    assert_eq!(run(&["keygen", "--rights", "read", "--keys-file", path]).0, Some(0));
    let mut cmd = server();
    cmd.args(["--dir", dir.join("store").to_str().unwrap(), "--durability", "none", "--auth", "keys", "--keys-file", path]);
    let mut started = common::start(cmd);
    let (code, key, err) = run(&["keygen", "--rights", "read,write", "--keys-file", path]);
    assert_eq!(code, Some(0), "{err}");
    let status = |key: &str| {
        use std::io::{Read, Write};
        let mut c = std::net::TcpStream::connect(("127.0.0.1", started.http)).unwrap();
        write!(c, "GET /v1/version HTTP/1.1\r\nhost: localhost\r\nauthorization: Bearer {key}\r\nconnection: close\r\n\r\n").unwrap();
        let mut all = String::new();
        c.read_to_string(&mut all).unwrap();
        all.split(' ').nth(1).unwrap().to_owned()
    };
    let until = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while status(key.trim_end()) != "200" {
        assert!(std::time::Instant::now() < until, "the server did not take the new key");
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert!(Command::new("kill").args(["-TERM", &started.child.id().to_string()]).status().unwrap().success());
    assert!(started.child.wait().unwrap().success());
    let log = started.err.join().unwrap();
    assert!(!log.contains(&key.trim_end()[4..]), "a key in the log");
    std::fs::remove_dir_all(dir).unwrap();
}

/// The start message (D594): what a person needs, and a row more only for what they set. Before: one line of 500
/// characters with the price table, the mapping version and "no mask policy".
#[test]
fn the_start_message_is_short_and_for_a_person() {
    let dir = temp("start-message");
    let d = dir.to_str().unwrap();
    let start = |args: &[&str]| {
        let mut cmd = server();
        cmd.args(["--durability", "none"]).args(args);
        let mut s = common::start(cmd);
        let _ = s.child.kill();
        let _ = s.child.wait();
        (s.line, s.http, s.grpc, s.err.join().unwrap())
    };
    let (line, http, grpc, err) = start(&["--dir", &format!("{d}/a")]);
    let want = [
        format!("magpie-server {} is running. Stop it with Ctrl-C.", env!("CARGO_PKG_VERSION")),
        format!("  Data         {d}/a (0 spans)"),
        format!("  Viewer       http://127.0.0.1:{http}/"),
        format!("  Send traces  http://127.0.0.1:{http} (OTLP/HTTP), 127.0.0.1:{grpc} (OTLP/gRPC)"),
    ];
    assert_eq!(line.lines().collect::<Vec<_>>(), want);
    assert_eq!(err, want.join("\n") + "\n\n", "nothing more on a first start");

    // What the user set has a row.
    let (keys, mask) = (format!("{d}/keys.jsonl"), format!("{d}/mask.json"));
    std::fs::write(&keys, "").unwrap();
    std::fs::write(&mask, r#"{"rules": [{"builtin": "email"}], "dropAttributes": ["a", "b"]}"#).unwrap();
    let set = ["--dir", &format!("{d}/b"), "--no-ui", "--auth", "keys", "--keys-file", &keys, "--mask", &mask, "--retention", "36h", "--metrics-addr", "127.0.0.1:0"];
    let (line, ..) = start(&set);
    let row = |name: &str| common::row(&line, name).unwrap_or_else(|| panic!("no {name}: {line}"));
    assert_eq!(row("API keys"), format!("none in {keys}, so every request is refused. Add one: magpie-server keygen --rights read,write --keys-file {keys}"));
    assert_eq!((row("Retention"), row("Masking"), row("Viewer")), ("36 hours; older spans are dropped", "1 rule, 2 dropped attribute paths", "off (--no-ui)"));
    assert!(common::metrics_port(&line).is_some(), "{line}");
    assert_eq!(run(&["keygen", "--rights", "read", "--keys-file", &keys]).0, Some(0));
    assert_eq!(run(&["keygen", "--rights", "write", "--expires", "2020-01-01", "--keys-file", &keys]).0, Some(0));
    let (line, ..) = start(&set);
    assert_eq!(common::row(&line, "API keys"), Some(format!("2 (1 expired) in {keys}").as_str()), "{line}");

    // One store per tenant.
    let (line, ..) = start(&["--tenants-dir", &format!("{d}/t"), "--auth", "trusted-header", "--max-open-tenants", "3"]);
    assert_eq!(common::row(&line, "Data"), Some(format!("{d}/t (one store per tenant, at most 3 open)").as_str()), "{line}");
    assert_eq!(common::row(&line, "API keys"), Some("none: the header x-magpie-tenant is trusted (--auth trusted-header)"), "{line}");
    std::fs::remove_dir_all(dir).unwrap();
}
