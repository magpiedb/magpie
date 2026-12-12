//! Start, stop and kill the real `magpie-server` binary; read its memory.
//!
//! The server binds `127.0.0.1:0` and names its ports in its start line (crates/server/tests/common/mod.rs `ports`):
//! no port is chosen here. Only the pid this tool started is ever signalled; nothing is killed by name.

use crate::common::{setup, Res};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

pub struct Server {
    pub child: Child,
    pub pid: i32,
    pub http: u16,
    pub grpc: u16,
    /// What the server wrote up to and with its ports: the start message (0.1.0: the start line).
    pub start_line: String,
    pub started: Instant,
    pub args: Vec<String>,
    pub log: PathBuf,
}

/// The ports in the server's start message: "  Send traces  http://IP:PORT (OTLP/HTTP), IP:PORT (OTLP/gRPC)", or in the
/// start line of 0.1.0: "... OTLP/HTTP and query API on http://IP:PORT, OTLP/gRPC on IP:PORT ...".
pub fn ports(line: &str) -> Option<(u16, u16)> {
    // "127.0.0.1:53211, ..." or "127.0.0.1:53212. GenAI ...": the digits after the last ':' of the first word
    let port = |s: &str| -> Option<u16> {
        let word = s.split([' ', ',']).next()?;
        word.rsplit_once(':')?.1.chars().take_while(|c| c.is_ascii_digit()).collect::<String>().parse().ok()
    };
    let (http, grpc) = match line.split_once(" (OTLP/gRPC") {
        Some((addresses, _)) => (addresses, addresses.rsplit(' ').next()?),
        None => (line.split_once("OTLP/HTTP and query API on ")?.1, line.split_once("OTLP/gRPC on ")?.1),
    };
    Some((port(http.split_once("://")?.1)?, port(grpc)?))
}

/// `magpie-server --version`, for the result file.
pub fn version(bin: &Path) -> String {
    Command::new(bin).arg("--version").output().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_else(|e| format!("cannot run: {e}"))
}

impl Server {
    /// Starts `bin` with `args` (and the two `:0` addresses); its stderr goes to `log`. Waits up to `wait` for
    /// the start line.
    pub fn start(bin: &Path, args: &[String], log: &Path, wait: Duration) -> Res<Server> {
        if !bin.is_file() {
            return setup(format!("{}: no server binary (build it: cargo build --release -p magpie-server)", bin.display()));
        }
        let mut all = args.to_vec();
        all.extend(["--http-addr", "127.0.0.1:0", "--grpc-addr", "127.0.0.1:0", "--no-ui"].map(String::from));
        let mut child = Command::new(bin).args(&all).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn()?;
        let pid = child.id() as i32;
        let err = child.stderr.take().expect("stderr");
        let mut file = std::fs::OpenOptions::new().create(true).append(true).open(log)?;
        let (tx, rx) = mpsc::channel::<String>();
        std::thread::spawn(move || {
            // All lines up to the one with the ports: the start message has its span count in an earlier row.
            let mut text = Some(String::new());
            for line in BufReader::new(err).lines().map_while(Result::ok) {
                let _ = writeln!(file, "{line}");
                if let Some(t) = &mut text {
                    *t += &format!("{line}\n");
                    if ports(&line).is_some() {
                        let _ = tx.send(text.take().expect("some"));
                    }
                }
            }
        });
        let started = Instant::now();
        match rx.recv_timeout(wait) {
            Ok(line) => {
                let (http, grpc) = line.lines().find_map(ports).expect("ports");
                Ok(Server { child, pid, http, grpc, start_line: line, started, args: all, log: log.to_path_buf() })
            }
            Err(_) => {
                let status = child.try_wait().ok().flatten();
                if status.is_none() {
                    let _ = child.kill();
                    let _ = child.wait();
                }
                setup(format!("the server did not start within {wait:?} (exit {status:?}); its log: {}", log.display()))
            }
        }
    }

    pub fn alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    /// SIGTERM, then wait for the clean stop (the final commit). Returns the exit record. A server that does not
    /// stop within `wait` is killed (SIGKILL) and the record says so: that is a failed clean stop.
    pub fn stop(&mut self, wait: Duration) -> Value {
        let t = Instant::now();
        if let Ok(Some(st)) = self.child.try_wait() {
            return json!({"how": "had already exited", "code": st.code(), "signal": signal_of(&st)});
        }
        unsafe { libc::kill(self.pid, libc::SIGTERM) };
        while t.elapsed() < wait {
            if let Ok(Some(st)) = self.child.try_wait() {
                return json!({"how": "SIGTERM", "code": st.code(), "signal": signal_of(&st), "ms": t.elapsed().as_millis() as u64, "clean": st.code() == Some(0)});
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = self.child.kill();
        let st = self.child.wait().ok();
        json!({"how": "SIGTERM then SIGKILL after the wait", "code": st.and_then(|s| s.code()), "clean": false, "ms": t.elapsed().as_millis() as u64})
    }

    /// SIGKILL now (a crash), and wait for the exit.
    pub fn kill9(&mut self) {
        unsafe { libc::kill(self.pid, libc::SIGKILL) };
        let _ = self.child.wait();
    }

    /// The memory the server holds now and its peak since it started (phys_footprint, not RSS: mapped files are
    /// not counted; docs/agents/lessons.md). Bytes. None when the process is gone.
    pub fn footprint(&self) -> Option<(u64, u64)> {
        footprint(self.pid)
    }

    pub fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.http)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        // never leave a server of this run behind (its pid only)
        if let Ok(None) = self.child.try_wait() {
            unsafe { libc::kill(self.pid, libc::SIGKILL) };
            let _ = self.child.wait();
        }
    }
}

fn signal_of(st: &std::process::ExitStatus) -> Option<i32> {
    use std::os::unix::process::ExitStatusExt;
    st.signal()
}

#[cfg(target_os = "macos")]
pub fn footprint(pid: i32) -> Option<(u64, u64)> {
    let mut info: libc::rusage_info_v4 = unsafe { std::mem::zeroed() };
    let rc = unsafe { libc::proc_pid_rusage(pid, libc::RUSAGE_INFO_V4, &mut info as *mut _ as *mut libc::rusage_info_t) };
    (rc == 0).then_some((info.ri_phys_footprint, info.ri_lifetime_max_phys_footprint))
}
#[cfg(not(target_os = "macos"))]
pub fn footprint(pid: i32) -> Option<(u64, u64)> {
    // Linux: resident anonymous memory now, and the peak resident set (VmHWM; it counts file pages too)
    let s = std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    let kb = |k: &str| s.lines().find_map(|l| l.strip_prefix(k)).and_then(|v| v.trim().trim_end_matches("kB").trim().parse::<u64>().ok()).map(|v| v * 1024);
    Some((kb("RssAnon:")?, kb("VmHWM:")?))
}

/// CPU seconds (user + system) a process has used so far. None when it is gone.
#[cfg(target_os = "macos")]
pub fn cpu_secs(pid: i32) -> Option<f64> {
    let mut info: libc::rusage_info_v4 = unsafe { std::mem::zeroed() };
    let rc = unsafe { libc::proc_pid_rusage(pid, libc::RUSAGE_INFO_V4, &mut info as *mut _ as *mut libc::rusage_info_t) };
    if rc != 0 {
        return None;
    }
    // ri_user_time and ri_system_time are in Mach absolute time units (not ns on Apple silicon): scale by the timebase
    let mut tb = libc::mach_timebase_info { numer: 0, denom: 0 };
    #[allow(deprecated)]
    unsafe {
        libc::mach_timebase_info(&mut tb)
    };
    let ticks = (info.ri_user_time + info.ri_system_time) as f64;
    Some(ticks * tb.numer as f64 / tb.denom.max(1) as f64 / 1e9)
}
#[cfg(not(target_os = "macos"))]
pub fn cpu_secs(pid: i32) -> Option<f64> {
    let s = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let rest = s.rsplit_once(')')?.1;
    let f: Vec<&str> = rest.split_whitespace().collect();
    let (u, k): (f64, f64) = (f.get(11)?.parse().ok()?, f.get(12)?.parse().ok()?);
    let hz = unsafe { libc::sysconf(libc::_SC_CLK_TCK) } as f64;
    Some((u + k) / hz.max(1.0))
}

/// Open files of a process (`lsof -p`), for the tenant rows. None when lsof fails.
pub fn open_files(pid: i32) -> Option<u64> {
    let o = Command::new("lsof").args(["-n", "-P", "-p", &pid.to_string()]).output().ok()?;
    o.status.success().then(|| String::from_utf8_lossy(&o.stdout).lines().count().saturating_sub(1) as u64)
}

/// Threads of a process (`ps -M`), for the tenant rows.
pub fn threads(pid: i32) -> Option<u64> {
    let o = Command::new("ps").args(["-M", "-p", &pid.to_string()]).output().ok()?;
    o.status.success().then(|| String::from_utf8_lossy(&o.stdout).lines().count().saturating_sub(1) as u64)
}

/// Bytes of the files under a folder (st_size, each inode once, symlinks not followed).
pub fn dir_bytes(p: &Path) -> u64 {
    use std::os::unix::fs::MetadataExt;
    let mut seen = std::collections::HashSet::new();
    let mut total = 0;
    let mut stack = vec![p.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let Ok(m) = e.path().symlink_metadata() else { continue };
            if m.is_dir() {
                stack.push(e.path());
            } else if m.is_file() && seen.insert((m.dev(), m.ino())) {
                total += m.len();
            }
        }
    }
    total
}

#[cfg(test)]
mod tests {
    use super::ports;
    #[test]
    fn ports_of_the_start_line() {
        let l = "magpie-server: store /x, 0 spans; no API keys; no price table; nothing masked. OTLP/HTTP and query API on http://127.0.0.1:53211, OTLP/gRPC on 127.0.0.1:53212. GenAI mapping v2 (x). No viewer (--no-ui).";
        assert_eq!(ports(l), Some((53211, 53212)));
        let t = "magpie-server: x. OTLP/HTTP and query API on https://127.0.0.1:1, OTLP/gRPC on 127.0.0.1:2 (TLS). GenAI";
        assert_eq!(ports(t), Some((1, 2)));
        assert_eq!(ports("  Send traces  http://127.0.0.1:53211 (OTLP/HTTP), 127.0.0.1:53212 (OTLP/gRPC)"), Some((53211, 53212)));
        assert_eq!(ports("  Send traces  https://localhost:1 (OTLP/HTTP), localhost:2 (OTLP/gRPC, TLS)"), Some((1, 2)));
        assert_eq!(ports("  Viewer       http://127.0.0.1:53211/"), None);
    }
}
