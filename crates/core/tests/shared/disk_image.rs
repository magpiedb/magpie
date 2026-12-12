//! An APFS disk image of a test, mounted (`hdiutil`, so macOS only, no root needed): a disk that really fills.
//! One copy for `disk_space.rs`, `backup.rs` and `crates/server/tests/disk_full.rs`: the helper was once fixed in one
//! of three copies, and gate 6 stopped on another one (`LEFTOVER_PROCESSES`, 2026-12-12). The tests of this file are
//! in `disk_space.rs` (`a_dropped_disk_leaves_no_process` and the ones after it).

use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};

/// A disk image of some megabytes, mounted at `mnt`. It goes when this is dropped. If the test process ends before that
/// (a kill, an abort, a time limit), a helper detaches the image within about a second and ends.
pub struct Disk {
    pub root: PathBuf,
    pub mnt: PathBuf,
    pub helper: Child,
}

/// The script of the helper of a `Disk`: `$1` the pid of the test process, then the command it runs when that
/// process is gone: when it is no longer the helper's parent (an orphan gets another parent). Not `kill -0`: the
/// pid of a process that ended can belong to another process soon, and the helper would wait for that one
/// (`the_helper_does_not_wait_for_a_pid_that_is_not_its_parent`). A `ps` that fails ends the wait too.
const HELPER: &str = "p=$1; shift; while [ \"$(ps -o ppid= -p $$ | tr -d ' ')\" = \"$p\" ]; do sleep 1; done; exec \"$@\"";

/// The helper, in a process group of its own, for the test process `pid`.
pub fn helper(pid: &str, then: &[&str]) -> std::io::Result<Child> {
    Command::new("sh").args(["-c", HELPER, "sh", pid]).args(then).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).process_group(0).spawn()
}

impl Disk {
    /// An image of `mb` megabytes in the folder `root`, which is there and goes with the disk.
    pub fn at(root: PathBuf, mb: u32) -> Disk {
        let (image, mnt) = (root.join("disk.dmg"), root.join("mnt"));
        std::fs::create_dir(&mnt).unwrap();
        let run = |args: &[&str]| {
            let out = Command::new("hdiutil").args(args).output().expect("hdiutil");
            assert!(out.status.success(), "hdiutil {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        };
        run(&["create", "-size", &format!("{mb}m"), "-fs", "APFS", "-volname", "magpie-test", "-quiet", image.to_str().unwrap()]);
        run(&["attach", image.to_str().unwrap(), "-mountpoint", mnt.to_str().unwrap(), "-nobrowse", "-quiet"]);
        // The helper looks once a second if this process is still its parent, and detaches the image when it is
        // not (`HELPER`). It runs in its own process group: the drop ends the whole group, the shell and its
        // `sleep` (the old helper `sleep 900; hdiutil detach ..` had a kill of the shell only, and its `sleep`
        // stayed 15 minutes; test `a_dropped_disk_leaves_no_process`), and a runner that ends the group of the
        // test does not end the helper. No pipe whose end it waits for: on macOS another test thread can get a
        // copy of a pipe before it is close-on-exec (docs/agents/lessons.md), and that end could then never come.
        let me = std::process::id().to_string();
        let helper = helper(&me, &["hdiutil", "detach", mnt.to_str().unwrap(), "-force", "-quiet"]).expect("the helper");
        Disk { root, mnt, helper }
    }
}

impl Drop for Disk {
    fn drop(&mut self) {
        // The process group of the helper of this value (its pid): the shell and its `sleep`.
        unsafe { libc::killpg(self.helper.id() as libc::pid_t, libc::SIGKILL) };
        let _ = self.helper.wait();
        let _ = Command::new("hdiutil").args(["detach", self.mnt.to_str().unwrap(), "-force", "-quiet"]).status();
        let _ = std::fs::remove_dir_all(&self.root);
    }
}
