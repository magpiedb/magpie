//! `scripts/install.sh` (ANU-95) against a release made here: a folder in the layout of GitHub Releases
//! (`v<version>/magpie-server-<version>-<system>.tar.gz` and `SHA256SUMS`), read over `file://`. The program in the
//! archives is a small shell script that answers `--version` (and `demo --help`, like a release with the demo).
//! The download from GitHub itself is not run here (no network in the tests): `docs/FINDINGS.md`, F-anu95.

use std::path::{Path, PathBuf};
use std::process::Command;

const SYSTEMS: [&str; 4] = ["macos-arm64", "macos-x64", "linux-x64", "linux-arm64"];

fn script() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/install.sh")
}

fn sha256(file: &Path) -> String {
    for (cmd, args) in [("shasum", &["-a", "256"][..]), ("sha256sum", &[][..])] {
        if let Ok(out) = Command::new(cmd).args(args).arg(file).output() {
            if out.status.success() {
                return String::from_utf8(out.stdout).unwrap().split_whitespace().next().unwrap().to_owned();
            }
        }
    }
    panic!("no shasum or sha256sum");
}

/// A release `version` in `root`: an archive for each system with a fake `magpie-server`. `demo`: it has the demo.
/// `bad`: SHA256SUMS has a wrong sum for every archive.
fn release(root: &Path, version: &str, demo: bool, bad: bool) {
    let dir = root.join(format!("v{version}"));
    std::fs::create_dir_all(&dir).unwrap();
    let mut sums = String::new();
    for sys in SYSTEMS {
        let name = format!("magpie-server-{version}-{sys}");
        let inner = dir.join(&name);
        std::fs::create_dir_all(&inner).unwrap();
        let demo_line = if demo { "demo) exit 0 ;;" } else { "" };
        let bin = inner.join("magpie-server");
        std::fs::write(&bin, format!("#!/bin/sh\ncase \"$1\" in\n--version) echo \"magpie-server {version} (fake)\" ;;\n{demo_line}\n*) exit 2 ;;\nesac\n")).unwrap();
        let ok = Command::new("chmod").arg("755").arg(&bin).status().unwrap().success();
        assert!(ok);
        let ok = Command::new("tar").current_dir(&dir).args(["-czf", &format!("{name}.tar.gz"), &name]).status().unwrap().success();
        assert!(ok);
        std::fs::remove_dir_all(&inner).unwrap();
        let sum = if bad { "0".repeat(64) } else { sha256(&dir.join(format!("{name}.tar.gz"))) };
        sums.push_str(&format!("{sum}  {name}.tar.gz\n"));
    }
    std::fs::write(dir.join("SHA256SUMS"), sums).unwrap();
}

/// Runs the script: exit code and stderr.
fn install(root: &Path, dest: &Path, version: &str, path: &str) -> (Option<i32>, String) {
    let out = Command::new("sh")
        .arg(script())
        .env_clear()
        .env("PATH", path)
        .env("HOME", root)
        .env("MAGPIE_DOWNLOAD_URL", format!("file://{}", root.display()))
        .env("MAGPIE_VERSION", version)
        .env("MAGPIE_INSTALL_DIR", dest)
        .output()
        .unwrap();
    (out.status.code(), String::from_utf8_lossy(&out.stderr).into_owned())
}

#[test]
fn the_script_installs_the_checked_program_and_says_what_comes_next() {
    let root = tempfile::tempdir().unwrap();
    release(root.path(), "9.9.9", true, false);
    let dest = root.path().join("bin");
    let (code, err) = install(root.path(), &dest, "9.9.9", "/usr/bin:/bin");
    assert_eq!(code, Some(0), "{err}");
    assert!(err.contains("checksum OK") && err.contains("installed magpie-server 9.9.9 (fake)"), "{err}");
    let out = Command::new(dest.join("magpie-server")).arg("--version").output().unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "magpie-server 9.9.9 (fake)");
    // Not on the PATH: the line to add, and the full path in the next step.
    assert!(err.contains(&format!("export PATH=\"{}:$PATH\"", dest.display())), "{err}");
    assert!(err.contains(&format!("next: {}/magpie-server demo", dest.display())), "{err}");
    // No temporary file is left in the folder.
    let names: Vec<String> = std::fs::read_dir(&dest).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    assert_eq!(names, ["magpie-server"]);

    // On the PATH: the short command. Again over the old program: replaced.
    release(root.path(), "9.9.10", true, false);
    let (code, err) = install(root.path(), &dest, "v9.9.10", &format!("{}:/usr/bin:/bin", dest.display()));
    assert_eq!(code, Some(0), "{err}");
    assert!(err.contains("next: magpie-server demo") && !err.contains("export PATH"), "{err}");
    let out = Command::new(dest.join("magpie-server")).arg("--version").output().unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "magpie-server 9.9.10 (fake)");
}

/// A release with no demo (0.1.0): the start of the server with a store folder.
#[test]
fn a_release_with_no_demo_gets_the_old_start() {
    let root = tempfile::tempdir().unwrap();
    release(root.path(), "0.1.0", false, false);
    let dest = root.path().join("bin");
    let (code, err) = install(root.path(), &dest, "0.1.0", &format!("{}:/usr/bin:/bin", dest.display()));
    assert_eq!(code, Some(0), "{err}");
    assert!(err.contains("next: magpie-server --dir ~/magpie-traces") && !err.contains(" demo"), "{err}");
}

/// A wrong checksum installs nothing; a release that is not there says so.
#[test]
fn a_wrong_checksum_installs_nothing() {
    let root = tempfile::tempdir().unwrap();
    release(root.path(), "9.9.9", true, true);
    let dest = root.path().join("bin");
    let (code, err) = install(root.path(), &dest, "9.9.9", "/usr/bin:/bin");
    assert_eq!(code, Some(1), "{err}");
    assert!(err.contains("is wrong") && err.contains("nothing was installed"), "{err}");
    assert!(!dest.join("magpie-server").exists());

    let (code, err) = install(root.path(), &dest, "1.2.3", "/usr/bin:/bin");
    assert_eq!(code, Some(1), "{err}");
    assert!(err.contains("cannot download") && err.contains("v1.2.3"), "{err}");
    assert!(!dest.join("magpie-server").exists());
}
