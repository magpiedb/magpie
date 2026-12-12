//! The MCP login file (ANU-116): what the built-in authorization server (`oauth.rs`) must keep across restarts. The
//! apps that registered themselves (RFC 7591), the one-time login codes an admin made (`magpie-server mcp
//! login-code`), and the logins (OAuth grants) with the SHA-256 of their current tokens. Never a token, a code or a
//! key: a copy of the file lets nobody in (as the key file, `auth.rs`).
//!
//! One JSON file, mode 600, next to the key file (or `--logins-file`): the key file is the admin's and the store
//! folder is the data's (the engine owns it, and an S3 writer uploads it). Two processes change it: the server (a
//! login, a refresh, a revocation) and the admin commands (a login code, `mcp revoke`). Each change takes an exclusive
//! `flock` on `<file>.lock`, reads the file, changes it, writes a temporary file (mode 600), syncs it and renames it
//! over the file. The server reads the file again when it changed (every 2 s, `OAuth::reload`), so an admin's
//! revocation ends a login within about 2 s.
//!
//! Nothing grows without bound: expired codes, logins whose refresh token ended, and apps unused for 30 days with no
//! login are dropped at every change (`sweep`); at most `MAX_CLIENTS` apps (the one used longest ago with no login
//! goes first), `MAX_LOGINS` logins and `MAX_CODES` codes.

use std::path::{Path, PathBuf};

use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};

use crate::auth::{hex, sha256_hex};

/// The format of the file. A file with another number is refused (a newer server wrote it).
pub const FORMAT: u32 = 1;
/// At most this many registered apps. Registration is open to anyone (RFC 7591, no key): over it, the app used
/// longest ago that has no login is dropped. With at most 8 redirect URIs of 255 characters each, the apps of the
/// file stay under about 2.5 MB (review of ANU-116: 10,000 apps of 16 kB made a file of 153 MB and 1.4 GB of memory).
pub const MAX_CLIENTS: usize = 1_000;
/// At most this many logins: over it, a new login is refused until an admin takes some back or they end.
pub const MAX_LOGINS: usize = 10_000;
/// At most this many login codes that have not been used and not ended.
pub const MAX_CODES: usize = 1_000;
/// An app with no login that was not used this long is dropped.
pub const CLIENT_IDLE_MS: i64 = 30 * 86_400_000;
/// A login code is valid this long when `--valid` is left out, and at most `CODE_MAX_MS`.
pub const CODE_DEFAULT_MS: i64 = 10 * 60_000;
pub const CODE_MAX_MS: i64 = 86_400_000;

/// The whole file.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Book {
    pub format: u32,
    /// One more at every change: the server reads the file again when it differs.
    pub generation: u64,
    #[serde(default)]
    pub clients: Vec<Client>,
    #[serde(default)]
    pub codes: Vec<Code>,
    #[serde(default)]
    pub logins: Vec<Login>,
}

/// An app that registered itself (RFC 7591). Public: a client id is no secret.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Client {
    pub id: String,
    /// `client_name` as the app sent it, cleaned (`oauth::clean_name`): shown on the consent page as text.
    pub name: String,
    pub redirect_uris: Vec<String>,
    pub created_ms: i64,
    pub last_used_ms: i64,
}

/// A one-time login code that an admin made for a tenant.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Code {
    pub id: String,
    pub tenant: String,
    /// SHA-256 of the code in its normal form (`normal_code`).
    pub sha256: String,
    pub created_ms: i64,
    pub expires_ms: i64,
}

/// Who approved a login: an API key with the `read` right (its SHA-256, as in the key file), or a login code.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
pub enum Approver {
    Key { sha256: String },
    Code { id: String },
}

/// A token: its SHA-256 and its end (Unix ms).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Token {
    pub sha256: String,
    pub expires_ms: i64,
}

/// The refresh token before the last rotation (reuse detection, `oauth.rs`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Rotated {
    pub sha256: String,
    pub rotated_ms: i64,
}

/// A login: one app of one person, for one tenant, read-only.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Login {
    pub id: String,
    pub tenant: String,
    pub client_id: String,
    pub client_name: String,
    /// The redirect URI the approval went to (shown by `mcp logins`).
    pub redirect_uri: String,
    pub approved_by: Approver,
    pub created_ms: i64,
    pub last_used_ms: i64,
    /// The audience: the canonical URL of this server's `/mcp` (RFC 8707). Another URL (a new `--public-url`) is
    /// refused.
    pub resource: String,
    pub scope: String,
    pub access: Token,
    pub refresh: Token,
    #[serde(default)]
    pub previous: Option<Rotated>,
}

impl Book {
    fn empty() -> Book {
        Book { format: FORMAT, ..Book::default() }
    }

    /// Drops what has ended at `now` (module doc), and the apps over `MAX_CLIENTS`.
    pub fn sweep(&mut self, now: i64) {
        self.codes.retain(|c| c.expires_ms > now);
        self.logins.retain(|l| l.refresh.expires_ms > now);
        let logins = &self.logins;
        let has_login = |id: &str| logins.iter().any(|l| l.client_id == id);
        self.clients.retain(|c| has_login(&c.id) || now - c.last_used_ms < CLIENT_IDLE_MS);
        while self.clients.len() > MAX_CLIENTS {
            let oldest = self.clients.iter().enumerate().filter(|(_, c)| !has_login(&c.id)).min_by_key(|(_, c)| c.last_used_ms).map(|(i, _)| i);
            match oldest {
                Some(i) => drop(self.clients.remove(i)),
                None => break, // every app has a login: the logins' own cap holds them
            }
        }
    }

    /// A new login code for `tenant`, valid `valid_ms` from `now`: the code (shown once) and its record, which is
    /// added. Err: too many codes.
    pub fn new_code(&mut self, tenant: &str, valid_ms: i64, now: i64) -> Result<String, String> {
        crate::tenants::check_id(tenant)?;
        if !(60_000..=CODE_MAX_MS).contains(&valid_ms) {
            return Err("a login code is valid from 1 minute to 24 hours".into());
        }
        self.sweep(now);
        if self.codes.len() >= MAX_CODES {
            return Err(format!("there are {MAX_CODES} login codes that are not used and not ended: wait until some end"));
        }
        let code = new_login_code()?;
        let id = format!("lc_{}", random_hex(6)?);
        self.codes.push(Code { id, tenant: tenant.into(), sha256: sha256_hex(&normal_code(&code).expect("a new code is normal")), created_ms: now, expires_ms: now + valid_ms });
        Ok(code)
    }

    /// Takes back the logins that `pick` chooses. Returns how many.
    pub fn revoke(&mut self, pick: impl Fn(&Login) -> bool) -> usize {
        let before = self.logins.len();
        self.logins.retain(|l| !pick(l));
        before - self.logins.len()
    }
}

/// `n` random bytes as hex.
pub(crate) fn random_hex(n: usize) -> Result<String, String> {
    let mut b = vec![0u8; n];
    SystemRandom::new().fill(&mut b).map_err(|_| "the system gave no random bytes".to_string())?;
    Ok(hex(&b))
}

/// The letters of a login code: Crockford's base32 (no I, L, O, U), so a code read aloud or typed is not confused.
const CODE_LETTERS: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/// A new login code: 12 letters of `CODE_LETTERS` (60 random bits) in groups of four, `ABCD-EFGH-JKMN`.
fn new_login_code() -> Result<String, String> {
    let mut b = [0u8; 12];
    SystemRandom::new().fill(&mut b).map_err(|_| "the system gave no random bytes".to_string())?;
    let letters: Vec<char> = b.iter().map(|x| CODE_LETTERS[(x & 31) as usize] as char).collect();
    Ok(letters.chunks(4).map(|c| c.iter().collect::<String>()).collect::<Vec<_>>().join("-"))
}

/// The normal form of a login code as a person typed it: upper case, no `-` or spaces, `O` read as `0` and `I`, `L`
/// as `1`. None: not 12 letters of `CODE_LETTERS`.
pub(crate) fn normal_code(s: &str) -> Option<String> {
    let mut out = String::with_capacity(12);
    for c in s.chars() {
        let c = match c.to_ascii_uppercase() {
            '-' | ' ' => continue,
            'O' => '0',
            'I' | 'L' => '1',
            c => c,
        };
        if !c.is_ascii() || !CODE_LETTERS.contains(&(c as u8)) {
            return None;
        }
        out.push(c);
        if out.len() > 12 {
            return None;
        }
    }
    (out.len() == 12).then_some(out)
}

/// The login file and its lock file.
pub struct File {
    path: PathBuf,
    lock: PathBuf,
}

impl File {
    pub fn new(path: impl Into<PathBuf>) -> File {
        let path = path.into();
        let mut lock = path.clone().into_os_string();
        lock.push(".lock");
        File { path, lock: PathBuf::from(lock) }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The file as it is now. Not there: an empty book.
    pub fn read(&self) -> Result<Book, String> {
        let raw = match std::fs::read(&self.path) {
            Ok(r) => r,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Book::empty()),
            Err(e) => return Err(format!("login file {}: {e}", self.path.display())),
        };
        parse(&raw).map_err(|e| format!("login file {}: {e}", self.path.display()))
    }

    /// The modification time and length of the file (None: not there), to see a change cheaply.
    pub fn stamp(&self) -> Option<(std::time::SystemTime, u64)> {
        let m = std::fs::metadata(&self.path).ok()?;
        Some((m.modified().ok()?, m.len()))
    }

    /// Changes the file: under the lock, reads it, sweeps it at `now`, runs `f`, and writes it when it changed. Returns
    /// what `f` returned and the book as it is now.
    pub fn change<R>(&self, now: i64, f: impl FnOnce(&mut Book) -> R) -> Result<(R, Book), String> {
        let _lock = Lock::take(&self.lock).map_err(|e| format!("login file lock {}: {e}", self.lock.display()))?;
        let before = self.read()?;
        let mut book = before.clone();
        book.sweep(now);
        let r = f(&mut book);
        if book != before || !self.path.exists() {
            book.generation = before.generation + 1;
            self.write(&book).map_err(|e| format!("login file {}: {e}", self.path.display()))?;
        }
        Ok((r, book))
    }

    fn write(&self, book: &Book) -> std::io::Result<()> {
        use std::io::Write;
        let dir = self.path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
        let name = self.path.file_name().and_then(|n| n.to_str()).unwrap_or("logins");
        let tmp = dir.join(format!(".{name}.{}.tmp", std::process::id()));
        let result = (|| {
            let mut open = std::fs::OpenOptions::new();
            open.write(true).create(true).truncate(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                open.mode(0o600);
            }
            let mut f = open.open(&tmp)?;
            #[cfg(unix)]
            {
                // A temporary file left by an earlier run keeps its mode: set it again.
                use std::os::unix::fs::PermissionsExt;
                f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
            }
            let mut text = serde_json::to_vec_pretty(book).expect("the book is JSON");
            text.push(b'\n');
            f.write_all(&text)?;
            f.sync_all()?;
            drop(f);
            std::fs::rename(&tmp, &self.path)?;
            // The rename survives a crash only when the folder is synced too.
            if let Ok(d) = std::fs::File::open(dir) {
                let _ = d.sync_all();
            }
            Ok(())
        })();
        if result.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        result
    }
}

fn parse(raw: &[u8]) -> Result<Book, String> {
    // The server's own file, written by `File::write`: the plain reader of serde_json is enough (no client text).
    #[derive(Deserialize)]
    struct Head {
        format: u32,
    }
    let head: Head = serde_json::from_slice(raw).map_err(|e| format!("not a login file ({e})"))?;
    if head.format != FORMAT {
        return Err(format!("format {} is not the format of this build ({FORMAT}): a newer magpie-server wrote it", head.format));
    }
    serde_json::from_slice(raw).map_err(|e| format!("bad login file ({e})"))
}

/// An exclusive `flock` on the lock file, held until dropped.
struct Lock(#[allow(dead_code)] std::fs::File);

impl Lock {
    fn take(path: &Path) -> std::io::Result<Lock> {
        let mut open = std::fs::OpenOptions::new();
        open.read(true).write(true).create(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            open.mode(0o600);
        }
        let f = open.open(path)?;
        flock(&f)?;
        Ok(Lock(f))
    }
}

/// Waits for the exclusive `flock` of `f` (a file or a folder); it ends when `f` is closed.
pub(crate) fn flock(f: &std::fs::File) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::io::AsRawFd;
        // SAFETY: a valid file descriptor: `f` lives longer than the call.
        while unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX) } != 0 {
            let e = std::io::Error::last_os_error();
            if e.kind() != std::io::ErrorKind::Interrupted {
                return Err(e);
            }
        }
    }
    #[cfg(not(unix))]
    let _ = f;
    Ok(())
}

/// The default login file: `mcp-logins.json` in the folder of the key file.
pub fn default_path(keys_file: &Path) -> PathBuf {
    keys_file.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new(".")).join("mcp-logins.json")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_login_code_is_read_as_a_person_types_it() {
        let c = new_login_code().unwrap();
        assert_eq!(c.len(), 14);
        assert_eq!(c.matches('-').count(), 2);
        let n = normal_code(&c).unwrap();
        assert_eq!(normal_code(&c.to_lowercase()), Some(n.clone()));
        assert_eq!(normal_code(&c.replace('-', " ")), Some(n.clone()));
        assert_eq!(normal_code("ABCD-EFGH-JKMO"), Some("ABCDEFGHJKM0".into()));
        assert_eq!(normal_code("ABCD-EFGH-JKLI"), Some("ABCDEFGHJK11".into()));
        for bad in ["", "ABCD-EFGH-JKM", "ABCD-EFGH-JKMNP", "ABCD-EFGH-JKMU", "ABCD-EFGH-JKM!", "mgp_00", "ABCD-EFGH-JKMÉ"] {
            assert_eq!(normal_code(bad), None, "{bad}");
        }
    }

    #[test]
    fn the_file_is_changed_under_its_lock_and_holds_no_secret() {
        let dir = tempfile::tempdir().unwrap();
        let file = File::new(dir.path().join("mcp-logins.json"));
        assert_eq!(file.read().unwrap(), Book::empty(), "no file: an empty book");
        let (code, book) = file.change(1_000, |b| b.new_code("acme", CODE_DEFAULT_MS, 1_000)).unwrap();
        let code = code.unwrap();
        assert_eq!((book.generation, book.codes.len()), (1, 1));
        let text = std::fs::read_to_string(file.path()).unwrap();
        assert!(!text.contains(&code) && !text.contains(&normal_code(&code).unwrap()), "the code is not in the file");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(file.path()).unwrap().permissions().mode() & 0o777, 0o600);
        }
        // No change: no write, the same generation.
        let ((), book) = file.change(2_000, |_| ()).unwrap();
        assert_eq!(book.generation, 1);
        // The code ends: swept at the next change.
        let ((), book) = file.change(1_000 + CODE_DEFAULT_MS, |_| ()).unwrap();
        assert_eq!((book.generation, book.codes.len()), (2, 0));
        // Another format: refused, not overwritten.
        std::fs::write(file.path(), r#"{"format": 2, "generation": 9}"#).unwrap();
        assert!(file.read().unwrap_err().contains("format 2"));
        assert!(file.change(3_000, |_| ()).is_err());
        assert!(std::fs::read_to_string(file.path()).unwrap().contains("\"format\": 2"));
    }

    #[test]
    fn apps_are_capped_and_the_oldest_with_no_login_goes() {
        let mut b = Book::empty();
        for i in 0..MAX_CLIENTS + 2 {
            b.clients.push(Client { id: format!("c{i}"), name: "x".into(), redirect_uris: vec![], created_ms: i as i64, last_used_ms: i as i64 + 10 });
        }
        b.logins.push(Login {
            id: "l".into(),
            tenant: "t".into(),
            client_id: "c0".into(),
            client_name: "x".into(),
            redirect_uri: "http://127.0.0.1/cb".into(),
            approved_by: Approver::Code { id: "lc".into() },
            created_ms: 0,
            last_used_ms: 0,
            resource: "r".into(),
            scope: "read".into(),
            access: Token { sha256: "a".into(), expires_ms: 100 },
            refresh: Token { sha256: "b".into(), expires_ms: i64::MAX },
            previous: None,
        });
        b.sweep(100);
        assert_eq!(b.clients.len(), MAX_CLIENTS);
        let ids: Vec<&str> = b.clients.iter().take(2).map(|c| c.id.as_str()).collect();
        assert_eq!(ids, ["c0", "c3"], "c0 has a login; c1 and c2 were the oldest with none");
        // Unused for 30 days with no login: dropped; with a login: kept.
        b.sweep(CLIENT_IDLE_MS + 20 + MAX_CLIENTS as i64);
        assert_eq!(b.clients.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), ["c0"]);
    }
}
