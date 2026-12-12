//! Settings per tenant (ANU-121, D442 to D448): the file of `--tenant-settings`. Today it holds one
//! thing, the retention of a tenant, over the server's `--retention`:
//!
//! ```json
//! {"tenants": {"acme": {"retention": "7d"}, "globex": {"retention": "forever"}}}
//! ```
//!
//! - `"retention"`: a time span as `--retention` takes it (`30d`, `12h`), or `"forever"`: keep everything, also when
//!   the server has `--retention`. A tenant that is not in the file, or has no `"retention"`, has the server's value.
//! - The file is the operator's, on the server's disk: a lower retention deletes data, and no API key has an admin
//!   right, so there is no route for it. No value of it goes into an answer to a client.
//! - It is read again when it changes (`Settings::reload`, every 2 s from `main.rs`, as the key file). A file that
//!   cannot be read or is wrong stops the start; at a reload it is logged once and the settings from before stay in
//!   use. A file that is half written is not JSON and never replaces good settings; write the new file next to the
//!   old one and rename it all the same.
//! - Strict on purpose: an unknown key, a tenant twice, a name that is no tenant id, a wrong time span and a time
//!   span under 1h (`SHORTEST`, D448) are each an error of the whole file. A typing error must not turn "keep 1 year"
//!   into the server's 30 days, nor "7d" into "7s".

use std::collections::HashMap;
use std::fmt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use serde::de::{self, MapAccess, Visitor};
use serde::{Deserialize, Deserializer};

/// The word for "keep everything" in the file.
pub const FOREVER: &str = "forever";

/// The shortest retention the file takes (D448). The file is edited live and a change holds within 2 s, so a
/// typing error such as `7s` for `7d` must not delete a tenant's data. A drop works on whole hours, so a shorter
/// value gives nothing real.
pub const SHORTEST: Duration = Duration::from_secs(3_600);

/// How long one tenant keeps its spans, as the file says it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Keep {
    /// `"forever"`: nothing is dropped, whatever `--retention` says.
    Forever,
    For(Duration),
}

/// What the file says of each tenant that has a value of its own.
pub type Table = HashMap<String, Keep>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    tenants: TenantMap,
}

/// One tenant of the file. A new setting per tenant is a new field here.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    #[serde(default)]
    retention: Option<String>,
}

/// The object `tenants`: a tenant that is there twice is an error (serde would keep the last one).
struct TenantMap(Table);

impl<'de> Deserialize<'de> for TenantMap {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<TenantMap, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = TenantMap;

            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("an object with one key per tenant id")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<TenantMap, A::Error> {
                let mut out = Table::new();
                let mut seen = std::collections::HashSet::new();
                while let Some(id) = map.next_key::<String>()? {
                    crate::tenants::check_id(&id).map_err(de::Error::custom)?;
                    let entry: Entry = map.next_value().map_err(|e| de::Error::custom(format!("tenant {id:?}: {e}")))?;
                    if !seen.insert(id.clone()) {
                        return Err(de::Error::custom(format!("tenant {id:?} is in the file twice")));
                    }
                    let keep = match entry.retention.as_deref() {
                        None => continue,
                        Some(FOREVER) => Keep::Forever,
                        Some(text) => {
                            let span = crate::duration(text).map_err(|_| de::Error::custom(format!("tenant {id:?}: \"retention\" {text:?} is not a time span: a whole number above 0 and s, m, h or d (30d, 12h), or \"{FOREVER}\"")))?;
                            if span < SHORTEST {
                                return Err(de::Error::custom(format!("tenant {id:?}: \"retention\" {text:?} is shorter than 1h, the shortest retention of this file (a typing error such as 7s for 7d would delete the tenant's data in seconds)")));
                            }
                            Keep::For(span)
                        }
                    };
                    out.insert(id, keep);
                }
                Ok(TenantMap(out))
            }
        }
        d.deserialize_map(V)
    }
}

/// Reads the text of a settings file.
pub fn parse(raw: &[u8]) -> Result<Table, String> {
    serde_json::from_slice::<File>(raw).map(|f| f.tenants.0).map_err(|e| e.to_string())
}

/// What a reload changed.
#[derive(Debug, PartialEq, Eq)]
pub struct Change {
    /// Tenants with a retention of their own now.
    pub own: usize,
    /// Tenants whose spans go sooner than before (a shorter value, or the server's value where the file said more).
    pub shorter: usize,
}

/// The settings of the server's tenants: the file, and what it said at the last good read.
pub struct Settings {
    file: PathBuf,
    table: RwLock<Arc<Table>>,
    /// The file as last read (or the read error): an unchanged file is not parsed again, a bad one is told once.
    seen: Mutex<Option<Result<Vec<u8>, String>>>,
    /// Was the last read of the file good? (`/metrics`.)
    good: std::sync::atomic::AtomicBool,
}

impl Settings {
    /// Reads the file. A file that cannot be read or is wrong is an error here: the server does not start with it.
    pub fn open(file: PathBuf) -> Result<Settings, String> {
        let s = Settings { file, table: RwLock::new(Arc::new(Table::new())), seen: Mutex::new(None), good: std::sync::atomic::AtomicBool::new(true) };
        s.reload(None)?;
        Ok(s)
    }

    /// Reads the file again. `Ok(Some(..))`: it changed, and its values are in use from now on. `Ok(None)`: no
    /// change since the last call. `Err`: the file cannot be read or is wrong; the settings from before stay in
    /// use, and the same bad file gives `Ok(None)` next time. `default`: the server's `--retention`, to count the
    /// tenants whose spans go sooner.
    pub fn reload(&self, default: Option<Duration>) -> Result<Option<Change>, String> {
        let raw = std::fs::read(&self.file).map_err(|e| e.to_string());
        {
            let mut seen = self.seen.lock().unwrap();
            if seen.as_ref() == Some(&raw) {
                return Ok(None);
            }
            *seen = Some(raw.clone());
        }
        let new = raw.and_then(|raw| parse(&raw)).map_err(|e| {
            self.good.store(false, std::sync::atomic::Ordering::Relaxed);
            format!("tenant settings {}: {e}", self.file.display())
        })?;
        self.good.store(true, std::sync::atomic::Ordering::Relaxed);
        let old = self.table();
        // Longer is more: no drop at all is the most.
        let rank = |t: &Table, id: &str| effective(t.get(id).copied(), default).map_or(u128::MAX, |d| d.as_millis());
        let shorter = old.keys().chain(new.keys()).collect::<std::collections::HashSet<_>>().into_iter().filter(|id| rank(&new, id) < rank(&old, id)).count();
        let own = new.len();
        *self.table.write().unwrap() = Arc::new(new);
        Ok(Some(Change { own, shorter }))
    }

    fn table(&self) -> Arc<Table> {
        self.table.read().unwrap().clone()
    }

    /// How long this tenant keeps its spans (`Options::retention` of its store): its own value, else `default`
    /// (the server's `--retention`). None: everything.
    pub fn retention(&self, tenant: &str, default: Option<Duration>) -> Option<Duration> {
        effective(self.table().get(tenant).copied(), default)
    }

    /// Tenants with a value of their own.
    pub fn own(&self) -> usize {
        self.table().len()
    }

    /// Was the last read of the file good?
    pub fn good(&self) -> bool {
        self.good.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// For the start message.
    pub fn describe(&self) -> String {
        format!("{} with a retention of their own ({}, read again when it changes)", plural(self.own()), self.file.display())
    }
}

fn effective(own: Option<Keep>, default: Option<Duration>) -> Option<Duration> {
    match own {
        Some(Keep::Forever) => None,
        Some(Keep::For(d)) => Some(d),
        None => default,
    }
}

/// "1 tenant", "3 tenants".
pub fn plural(n: usize) -> String {
    format!("{n} tenant{}", if n == 1 { "" } else { "s" })
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: Duration = Duration::from_secs(86_400);

    #[test]
    fn the_file_is_read_strictly() {
        let t = parse(br#"{"tenants": {"acme": {"retention": "7d"}, "globex": {"retention": "forever"}, "plain": {}}}"#).unwrap();
        assert_eq!(t, Table::from([("acme".to_string(), Keep::For(7 * DAY)), ("globex".to_string(), Keep::Forever)]));
        assert_eq!(parse(br#"{"tenants": {}}"#).unwrap(), Table::new());
        assert_eq!(parse(br#"{"tenants": {"a": {"retention": "1h"}, "b": {"retention": "60m"}, "c": {"retention": "3600s"}}}"#).unwrap().values().collect::<Vec<_>>(), [&Keep::For(SHORTEST); 3]);
        for (bad, says) in [
            (r#"{"tenants": {"Acme": {"retention": "7d"}}}"#, "tenant id \"Acme\""),
            (r#"{"tenants": {"": {"retention": "7d"}}}"#, "tenant id"),
            (r#"{"tenants": {"a/b": {}}}"#, "tenant id"),
            (r#"{"tenants": {"acme": {"retention": "7"}}}"#, "tenant \"acme\": \"retention\" \"7\" is not a time span"),
            (r#"{"tenants": {"acme": {"retention": "0d"}}}"#, "is not a time span"),
            (r#"{"tenants": {"acme": {"retention": "7s"}}}"#, "tenant \"acme\": \"retention\" \"7s\" is shorter than 1h"),
            (r#"{"tenants": {"acme": {"retention": "59m"}}}"#, "is shorter than 1h"),
            (r#"{"tenants": {"acme": {"retention": "3599s"}}}"#, "is shorter than 1h"),
            (r#"{"tenants": {"acme": {"retention": "Forever"}}}"#, "is not a time span"),
            (r#"{"tenants": {"acme": {"retention": ""}}}"#, "is not a time span"),
            (r#"{"tenants": {"acme": {"retention": 7}}}"#, "tenant \"acme\": invalid type"),
            (r#"{"tenants": {"acme": {"retention": null, "retention": "7d"}}}"#, "duplicate field"),
            (r#"{"tenants": {"acme": {"retentoin": "7d"}}}"#, "unknown field `retentoin`"),
            (r#"{"tenants": {"acme": {"retention": "7d"}, "acme": {"retention": "30d"}}}"#, "tenant \"acme\" is in the file twice"),
            (r#"{"tenants": {"acme": {"retention": "7d"}, "acme": {}}}"#, "twice"),
            (r#"{"tenants": {"acme": "7d"}}"#, "tenant \"acme\": invalid type"),
            (r#"{"tenants": {}, "retention": "7d"}"#, "unknown field `retention`"),
            (r#"{"tenants": [], "x": 1}"#, "invalid type"),
            (r#"{}"#, "missing field `tenants`"),
            (r#"{"tenants": {"acme": {"retention": "7d"}}"#, "EOF"),
            (r#""#, "EOF"),
            (r#"{"tenants": {}} x"#, "trailing characters"),
        ] {
            let e = parse(bad.as_bytes()).expect_err(bad);
            assert!(e.contains(says), "{bad}: {e}");
        }
    }

    #[test]
    fn a_reload_keeps_the_settings_of_before_when_the_file_is_bad() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("tenants.json");
        assert!(Settings::open(file.clone()).err().unwrap().contains("tenants.json"), "no file");
        std::fs::write(&file, r#"{"tenants": {"acme": {"retention": "7d"}, "big": {"retention": "forever"}, "long": {"retention": "90d"}}}"#).unwrap();
        let s = Settings::open(file.clone()).unwrap();
        let default = Some(30 * DAY);
        assert_eq!([s.retention("acme", default), s.retention("big", default), s.retention("other", default), s.retention("other", None)], [Some(7 * DAY), None, default, None]);
        assert_eq!(s.reload(default), Ok(None), "no change");
        // Half a file, no file, a wrong value: each is told once, and the settings stay.
        for bad in [Some(r#"{"tenants": {"acme": {"retention": "1d"}"#), None, Some(r#"{"tenants": {"acme": {"retention": "1 day"}}}"#)] {
            match bad {
                Some(text) => std::fs::write(&file, text).unwrap(),
                None => std::fs::remove_file(&file).unwrap(),
            }
            assert!(s.reload(default).unwrap_err().starts_with("tenant settings "));
            assert!(!s.good());
            assert_eq!(s.reload(default), Ok(None));
            assert_eq!((s.retention("acme", default), s.own()), (Some(7 * DAY), 3));
        }
        // acme shorter (7d to 1d); big from forever to the server's 30 days; long from 90d to forever (not shorter).
        std::fs::write(&file, r#"{"tenants": {"acme": {"retention": "1d"}, "long": {"retention": "forever"}}}"#).unwrap();
        assert_eq!(s.reload(default), Ok(Some(Change { own: 2, shorter: 2 })));
        assert!(s.good());
        assert_eq!([s.retention("acme", default), s.retention("big", default), s.retention("long", default)], [Some(DAY), default, None]);
    }
}
