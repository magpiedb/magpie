//! Flags, the result file, the verdict, small helpers. Shared by every subcommand.

use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// How a subcommand ends. The exit code of the tool: 0 PASS, 1 FAIL (a check failed: a wrong answer, a lost or
/// changed span, a refusal where none may be, a crash), 2 a usage error or a refused start (nothing measured),
/// 3 the setup failed (a server that does not start, a missing binary): nothing measured.
#[derive(Debug)]
pub enum Stop {
    Usage(String),
    Setup(String),
}
pub type Res<T> = Result<T, Stop>;

pub fn usage<T>(m: impl Into<String>) -> Res<T> {
    Err(Stop::Usage(m.into()))
}
pub fn setup<T>(m: impl Into<String>) -> Res<T> {
    Err(Stop::Setup(m.into()))
}
impl From<std::io::Error> for Stop {
    fn from(e: std::io::Error) -> Self {
        Stop::Setup(format!("io: {e}"))
    }
}

/// `--name value` flags. Every flag must be read by the subcommand: `finish` refuses one that was not (a typo must
/// not run the default, as `magpie-stress` does with an unknown flag).
pub struct Args {
    map: BTreeMap<String, String>,
    used: std::cell::RefCell<std::collections::BTreeSet<String>>,
}

impl Args {
    pub fn parse(v: Vec<String>) -> Res<Args> {
        let mut map = BTreeMap::new();
        let mut it = v.into_iter();
        while let Some(a) = it.next() {
            let Some(name) = a.strip_prefix("--") else { return usage(format!("{a:?}: flags are --name value")) };
            let (k, val) = match name.split_once('=') {
                Some((k, v)) => (k.to_string(), v.to_string()),
                None => (name.to_string(), it.next().ok_or_else(|| Stop::Usage(format!("--{name} needs a value")))?),
            };
            if map.insert(k.clone(), val).is_some() {
                return usage(format!("--{k} given twice"));
            }
        }
        Ok(Args { map, used: Default::default() })
    }
    fn take(&self, k: &str) -> Option<&String> {
        self.used.borrow_mut().insert(k.to_string());
        self.map.get(k)
    }
    pub fn str(&self, k: &str, d: &str) -> String {
        self.take(k).cloned().unwrap_or_else(|| d.to_string())
    }
    pub fn opt(&self, k: &str) -> Option<String> {
        self.take(k).cloned()
    }
    pub fn req(&self, k: &str) -> Res<String> {
        self.take(k).cloned().ok_or_else(|| Stop::Usage(format!("--{k} is required")))
    }
    pub fn path(&self, k: &str) -> Res<PathBuf> {
        Ok(PathBuf::from(self.req(k)?))
    }
    pub fn u64(&self, k: &str, d: u64) -> Res<u64> {
        match self.take(k) {
            None => Ok(d),
            Some(v) => num(v).ok_or_else(|| Stop::Usage(format!("--{k} {v:?}: a whole number (1000, 1k, 2M, 1G)"))),
        }
    }
    pub fn f64(&self, k: &str, d: f64) -> Res<f64> {
        match self.take(k) {
            None => Ok(d),
            Some(v) => v.parse().map_err(|_| Stop::Usage(format!("--{k} {v:?}: a number"))),
        }
    }
    /// A comma list of whole numbers: `1,2,4,8` or `1k,16k,1M`.
    pub fn list(&self, k: &str, d: &str) -> Res<Vec<u64>> {
        let v = self.str(k, d);
        v.split(',').filter(|s| !s.is_empty()).map(|s| num(s).ok_or_else(|| Stop::Usage(format!("--{k}: {s:?} is not a whole number")))).collect()
    }
    /// The flags as given, for the result file.
    pub fn record(&self) -> Value {
        Value::Object(self.map.iter().map(|(k, v)| (k.clone(), json!(v))).collect())
    }
    pub fn finish(&self) -> Res<()> {
        let used = self.used.borrow();
        let unknown: Vec<_> = self.map.keys().filter(|k| !used.contains(*k)).map(|k| format!("--{k}")).collect();
        if unknown.is_empty() { Ok(()) } else { usage(format!("unknown flags: {}", unknown.join(" "))) }
    }
}

/// `1000`, `1k` (1000), `2M`, `1G`; `16Mi` (16 MiB). Whole numbers only.
pub fn num(s: &str) -> Option<u64> {
    let s = s.trim().replace('_', "");
    let (n, m) = if let Some(x) = s.strip_suffix("Ki") {
        (x, 1u64 << 10)
    } else if let Some(x) = s.strip_suffix("Mi") {
        (x, 1 << 20)
    } else if let Some(x) = s.strip_suffix("Gi") {
        (x, 1 << 30)
    } else if let Some(x) = s.strip_suffix(['k', 'K']) {
        (x, 1_000)
    } else if let Some(x) = s.strip_suffix('M') {
        (x, 1_000_000)
    } else if let Some(x) = s.strip_suffix('G') {
        (x, 1_000_000_000)
    } else {
        (s.as_str(), 1)
    };
    n.parse::<u64>().ok()?.checked_mul(m)
}

pub fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// splitmix64: one u64 from another (ids, offsets). Deterministic on every machine.
pub fn mix(mut z: u64) -> u64 {
    z = z.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

pub struct Rng(pub u64);
impl Rng {
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(1);
        mix(self.0)
    }
    pub fn below(&mut self, n: u64) -> u64 {
        if n == 0 { 0 } else { self.next() % n }
    }
}

/// Nearest-rank percentile of sorted values (p in 0..=100). None for no values.
pub fn pct(sorted: &[f64], p: f64) -> Option<f64> {
    if sorted.is_empty() {
        return None;
    }
    let rank = ((p / 100.0) * sorted.len() as f64).ceil().max(1.0) as usize;
    Some(sorted[rank.min(sorted.len()) - 1])
}

pub fn summary(mut v: Vec<f64>) -> Value {
    v.sort_by(|a, b| a.total_cmp(b));
    json!({"n": v.len(), "p50": pct(&v, 50.0), "p90": pct(&v, 90.0), "p99": pct(&v, 99.0), "max": v.last()})
}

/// The 1-minute load of the machine (sysctl vm.loadavg), for the result file.
pub fn load1() -> Option<f64> {
    let mut a = [0f64; 3];
    let n = unsafe { libc::getloadavg(a.as_mut_ptr(), 3) };
    (n >= 1).then_some(a[0])
}

pub fn free_disk_bytes(p: &Path) -> Option<u64> {
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    let c = std::ffi::CString::new(p.to_str()?).ok()?;
    if unsafe { libc::statvfs(c.as_ptr(), &mut s) } != 0 {
        return None;
    }
    Some(s.f_bavail as u64 * s.f_frsize as u64)
}

/// A fresh work folder: refused when it exists and is not empty (never reuse or delete what another run made).
pub fn fresh_dir(p: &Path) -> Res<()> {
    if p.exists() && std::fs::read_dir(p)?.next().is_some() {
        return usage(format!("{}: exists and is not empty; give a new folder", p.display()));
    }
    std::fs::create_dir_all(p)?;
    Ok(())
}

/// The checks of one run. A run passes only when every check holds; a run with no check never passes.
#[derive(Default)]
pub struct Checks {
    list: Vec<Value>,
}
impl Checks {
    pub fn add(&mut self, name: &str, ok: bool, detail: Value) -> bool {
        if !ok {
            eprintln!("magpie-proof: CHECK FAILED {name}: {detail}");
        }
        self.list.push(json!({"name": name, "ok": ok, "detail": detail}));
        ok
    }
    /// A target of the campaign (a rate to hold, a size to accept), not an answer: when only targets are missed and
    /// every answer check passed, the run is a measured LOSS and keeps its numbers (`missed_targets`); exit 1 still.
    pub fn add_target(&mut self, name: &str, ok: bool, detail: Value) -> bool {
        if !ok {
            eprintln!("magpie-proof: TARGET MISSED {name}: {detail}");
        }
        self.list.push(json!({"name": name, "ok": ok, "kind": "target", "detail": detail}));
        ok
    }
    /// Every check that is not a target passed (and there is at least one): the answers are checked.
    pub fn answers_ok(&self) -> bool {
        let answers: Vec<&Value> = self.list.iter().filter(|c| c["kind"] != json!("target")).collect();
        !answers.is_empty() && answers.iter().all(|c| c["ok"] == json!(true))
    }
    pub fn pass(&self) -> bool {
        !self.list.is_empty() && self.list.iter().all(|c| c["ok"] == json!(true))
    }
    pub fn failed(&self) -> Vec<String> {
        self.list.iter().filter(|c| c["ok"] != json!(true)).map(|c| c["name"].as_str().unwrap_or("?").to_string()).collect()
    }
    pub fn value(&self) -> Value {
        Value::Array(self.list.clone())
    }
}

/// The result file. `measured` holds the times and rates: when a check failed it is written under
/// `withheld_unchecked` instead, with the reason, so no reader takes a time of a run with a wrong answer.
pub fn finish(out: &Path, command: &str, args: &Args, label: &str, mut head: Map<String, Value>, checks: &Checks, measured: Value) -> Res<bool> {
    let pass = checks.pass();
    head.insert("tool".into(), json!("magpie-proof"));
    head.insert("format".into(), json!(1));
    head.insert("command".into(), json!(command));
    head.insert("label".into(), json!(label));
    head.insert("args".into(), args.record());
    head.insert("finished_at_ms".into(), json!(now_ms()));
    head.insert("load1_at_end".into(), json!(load1()));
    head.insert("checks".into(), checks.value());
    head.insert("pass".into(), json!(pass));
    head.insert("answers_checked".into(), json!(checks.answers_ok()));
    if pass {
        head.insert("measured".into(), measured);
    } else if checks.answers_ok() {
        // every answer right, a target missed: a measured LOSS keeps its numbers
        head.insert("measured".into(), measured);
        head.insert("missed_targets".into(), json!(checks.failed()));
    } else {
        head.insert("withheld_unchecked".into(), measured);
        head.insert("withheld_because".into(), json!(format!("checks failed: {}", checks.failed().join(", "))));
    }
    let text = serde_json::to_string_pretty(&Value::Object(head)).expect("json");
    let tmp = out.with_extension("json.tmp");
    if let Some(d) = out.parent() {
        std::fs::create_dir_all(d)?;
    }
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, out)?;
    if pass {
        eprintln!("magpie-proof {command}: PASS ({} checks); result {}", checks.list.len(), out.display());
    } else if checks.answers_ok() {
        eprintln!("magpie-proof {command}: LOSS: every answer right, target missed: {}; result {}", checks.failed().join(", "), out.display());
    } else {
        eprintln!("magpie-proof {command}: FAIL: {}; no time is reported; result {}", checks.failed().join(", "), out.display());
    }
    Ok(pass)
}

/// The run's own fault, planted on purpose to prove that a check catches it (docs/launch-proof.md "Planted faults").
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Plant {
    None,
    /// The ledger counts one trace as accepted that was never sent: the read-back must miss it.
    Lost,
    /// The reference of one span differs by one byte: the read-back must see a changed span.
    Wrong,
    /// One request that the server must refuse (a body over the server's limit) is counted as one that must pass.
    Refused,
}
impl Plant {
    pub fn parse(s: &str) -> Res<Plant> {
        Ok(match s {
            "none" => Plant::None,
            "lost" => Plant::Lost,
            "wrong" => Plant::Wrong,
            "refused" => Plant::Refused,
            _ => return usage(format!("--plant {s:?}: none, lost, wrong or refused")),
        })
    }
    pub fn name(self) -> &'static str {
        match self {
            Plant::None => "none",
            Plant::Lost => "lost",
            Plant::Wrong => "wrong",
            Plant::Refused => "refused",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn written(checks: &Checks, name: &str) -> Value {
        let dir = std::env::temp_dir().join(format!("magpie-proof-common-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let out = dir.join("r.json");
        let args = Args::parse(vec![]).unwrap();
        finish(&out, "t", &args, "test", Map::new(), checks, json!({"spans_per_s": 123.0})).unwrap();
        let v: Value = serde_json::from_slice(&std::fs::read(&out).unwrap()).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        v
    }

    #[test]
    fn a_wrong_answer_withholds_every_number() {
        let mut c = Checks::default();
        c.add("answer", false, json!(null));
        c.add_target("rate", true, json!(null));
        let v = written(&c, "wrong");
        assert_eq!(v["pass"], json!(false));
        assert_eq!(v["answers_checked"], json!(false));
        assert!(v.get("measured").is_none());
        assert!(v.get("withheld_unchecked").is_some());
    }

    #[test]
    fn a_missed_target_with_right_answers_is_a_loss_with_numbers() {
        let mut c = Checks::default();
        c.add("answer", true, json!(null));
        c.add_target("rate", false, json!(null));
        let v = written(&c, "loss");
        assert_eq!(v["pass"], json!(false));
        assert_eq!(v["answers_checked"], json!(true));
        assert_eq!(v["measured"]["spans_per_s"], json!(123.0));
        assert_eq!(v["missed_targets"], json!(["rate"]));
    }

    #[test]
    fn only_targets_is_not_checked_answers() {
        let mut c = Checks::default();
        c.add_target("rate", false, json!(null));
        assert!(!c.answers_ok());
        assert!(!c.pass());
    }
}
