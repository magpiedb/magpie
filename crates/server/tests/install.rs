//! `scripts/install.sh` (ANU-95) against a release made here: a folder in the layout of GitHub Releases
//! (`v<version>/magpie-server-<version>-<system>.tar.gz` and `SHA256SUMS`), read over `file://`. The program in the
//! archives is a small shell script that answers `--version` (and `demo --help`, like a release with the demo).
//! The download from GitHub itself is not run here (no network in the tests): `docs/FINDINGS.md`, F112.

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

/// A folder of fake programs (`name`, shell body) to put first on the PATH.
fn fakes(root: &Path, progs: &[(&str, &str)]) -> PathBuf {
    let dir = root.join("fake-bin");
    std::fs::create_dir_all(&dir).unwrap();
    for (name, body) in progs {
        let p = dir.join(name);
        std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
        assert!(Command::new("chmod").arg("755").arg(&p).status().unwrap().success());
    }
    dir
}

/// A download cut in the middle (`curl | sh` runs what came so far) runs nothing: the script is one function
/// called on its last line.
#[test]
fn a_script_cut_in_the_middle_runs_nothing() {
    let root = tempfile::tempdir().unwrap();
    release(root.path(), "9.9.9", true, false);
    let dest = root.path().join("bin");
    let text = std::fs::read_to_string(script()).unwrap();
    let cut = text.find("mkdir -p \"$dest\"").expect("the line that makes the folder") + "mkdir -p \"$dest\"\n".len();
    let half = root.path().join("half.sh");
    std::fs::write(&half, &text[..cut]).unwrap();
    let out = Command::new("sh")
        .arg(&half)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", root.path())
        .env("MAGPIE_DOWNLOAD_URL", format!("file://{}", root.path().display()))
        .env("MAGPIE_VERSION", "9.9.9")
        .env("MAGPIE_INSTALL_DIR", &dest)
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_ne!(out.status.code(), Some(0), "{err}");
    assert!(!dest.exists(), "a cut script made {}: {err}", dest.display());
}

/// Another `magpie-server` before the install folder on the PATH (an older install): the shell runs that one, so
/// the script says so and gives the full path.
#[test]
fn an_older_program_first_on_the_path_is_named() {
    let root = tempfile::tempdir().unwrap();
    release(root.path(), "9.9.9", true, false);
    let dest = root.path().join("bin");
    let old = fakes(root.path(), &[("magpie-server", "echo 'magpie-server 0.0.1 (old)'")]);
    let (code, err) = install(root.path(), &dest, "9.9.9", &format!("{}:{}:/usr/bin:/bin", old.display(), dest.display()));
    assert_eq!(code, Some(0), "{err}");
    assert!(err.contains(&format!("{}/magpie-server comes first on your PATH", old.display())) && err.contains("0.0.1 (old)"), "{err}");
    assert!(err.contains(&format!("next: {}/magpie-server demo", dest.display())), "{err}");
}

/// Linux: the release needs glibc 2.17 or newer. A glibc Linux (which can have musl installed too) installs; an
/// older glibc is refused before the download. `uname` and `getconf` are fakes on the PATH.
#[test]
fn linux_is_judged_by_its_glibc() {
    let root = tempfile::tempdir().unwrap();
    release(root.path(), "9.9.9", true, false);
    let uname = "case \"$1\" in -s) echo Linux ;; -m) echo x86_64 ;; esac";
    for (getconf, ok, want) in [
        ("[ \"$1\" = GNU_LIBC_VERSION ] && echo 'glibc 2.35' || exit 1", true, "installed magpie-server 9.9.9"),
        ("[ \"$1\" = GNU_LIBC_VERSION ] && echo 'glibc 2.17' || exit 1", true, "installed magpie-server 9.9.9"),
        ("[ \"$1\" = GNU_LIBC_VERSION ] && echo 'glibc 2.12' || exit 1", false, "glibc 2.12 is older than 2.17"),
        // musl (getconf does not know GNU_LIBC_VERSION, ldd says musl): `linux_with_no_getconf_asks_ldd`.
    ] {
        let case = tempfile::tempdir_in(root.path()).unwrap();
        let bin = fakes(case.path(), &[("uname", uname), ("getconf", getconf)]);
        let dest = case.path().join("bin");
        let (code, err) = install(root.path(), &dest, "9.9.9", &format!("{}:/usr/bin:/bin", bin.display()));
        assert_eq!(code, Some(if ok { 0 } else { 1 }), "{getconf}: {err}");
        assert!(err.contains(want), "{getconf}: {err}");
        assert_eq!(dest.join("magpie-server").exists(), ok, "{getconf}: {err}");
        if ok {
            assert!(err.contains("magpie-server-9.9.9-linux-x64.tar.gz"), "{err}");
        }
    }
}

/// Linux with no `getconf` (a slim glibc image such as Wolfi): `ldd --version` names the C library; with neither
/// tool the script cannot tell, says so and installs (as before the glibc check). musl's `ldd` is refused.
#[test]
fn linux_with_no_getconf_asks_ldd() {
    let root = tempfile::tempdir().unwrap();
    release(root.path(), "9.9.9", true, false);
    let uname = "case \"$1\" in -s) echo Linux ;; -m) echo aarch64 ;; esac";
    // getconf of macOS (and of musl) does not know GNU_LIBC_VERSION: as if there were none for glibc.
    let no_getconf = "exit 1";
    for (ldd, ok, want) in [
        (Some("echo 'ldd (GNU libc) 2.44'"), true, "installed magpie-server 9.9.9"),
        (Some("echo 'ldd (Ubuntu GLIBC 2.39-0ubuntu8) 2.39'"), true, "installed magpie-server 9.9.9"),
        (Some("echo 'ldd (GNU libc) 2.12'"), false, "glibc 2.12 is older than 2.17"),
        (Some("echo 'musl libc (aarch64)' >&2; echo 'Version 1.2.5' >&2; exit 1"), false, "no glibc"),
        (None, true, "cannot tell the C library"),
    ] {
        let case = tempfile::tempdir_in(root.path()).unwrap();
        let mut progs = vec![("uname", uname), ("getconf", no_getconf)];
        if let Some(l) = ldd {
            progs.push(("ldd", l));
        }
        let bin = fakes(case.path(), &progs);
        let dest = case.path().join("bin");
        // Not /usr/bin: a Linux test machine has its own ldd there. sh, tar, curl and the checksum tool are linked in.
        let tools = case.path().join("tools");
        std::fs::create_dir_all(&tools).unwrap();
        for t in ["sh", "tar", "curl", "shasum", "sha256sum", "awk", "mktemp", "rm", "mkdir", "cp", "chmod", "mv", "cat", "head", "dirname", "basename", "gzip"] {
            if let Some(p) = ["/usr/bin", "/bin"].iter().map(|d| Path::new(d).join(t)).find(|p| p.exists()) {
                std::os::unix::fs::symlink(&p, tools.join(t)).unwrap();
            }
        }
        let (code, err) = install(root.path(), &dest, "9.9.9", &format!("{}:{}", bin.display(), tools.display()));
        assert_eq!(code, Some(if ok { 0 } else { 1 }), "{ldd:?}: {err}");
        assert!(err.contains(want), "{ldd:?}: {err}");
        assert_eq!(dest.join("magpie-server").exists(), ok, "{ldd:?}: {err}");
    }
}

/// The folder of the new program on the PATH written another way (a `/` at its end, a symbolic link to it): it is
/// the same program, not "another one first on your PATH".
#[test]
fn the_same_folder_written_another_way_is_not_another_program() {
    let root = tempfile::tempdir().unwrap();
    release(root.path(), "9.9.9", true, false);
    let dest = root.path().join("bin");
    std::fs::create_dir_all(&dest).unwrap();
    let link = root.path().join("bin-link");
    std::os::unix::fs::symlink(&dest, &link).unwrap();
    for (inst, path) in [
        (format!("{}/", dest.display()), format!("{}/:/usr/bin:/bin", dest.display())),
        (dest.display().to_string(), format!("{}:/usr/bin:/bin", link.display())),
        (link.display().to_string(), format!("{}:/usr/bin:/bin", dest.display())),
    ] {
        let (code, err) = install(root.path(), Path::new(&inst), "9.9.9", &path);
        assert_eq!(code, Some(0), "{inst} {path}: {err}");
        assert!(!err.contains("comes first on your PATH") && !err.contains("export PATH"), "{inst} {path}: {err}");
        assert!(err.contains("next: magpie-server demo"), "{inst} {path}: {err}");
    }
}
