//! `magpie-server contract check|verify`: a contract against a local store or a running server.
//!
//! Local: the store opens read-only, with no upgrade and no new folder. Remote: one POST. A key is never taken
//! from the command line.

use std::io::Read;
use std::path::PathBuf;
use std::time::Duration;

use magpiedb::{CheckReport, Options, Store, Upgrade, Verdict, VerifyReport};
use serde_json::Value;

use crate::doctor;

pub const USAGE: &str = "usage: magpie-server contract (check|verify) --file <path|-> (--dir <store> | --url <origin>)
Checks a JSON contract against the traces as they are now. PASS exits 0, FAIL exits 1, UNKNOWN or a bad contract exits 2,
and a store or a server that cannot answer exits 3. --help exits 0.
  --file <path|->           the contract (check) or the verify query (verify); - reads the standard input
  --dir <store>             a store folder, opened read-only; never created, repaired or upgraded
  --url <origin>            a running server, http(s)://host:port with no path
  [--json]                  the report as one JSON object and a newline
  [--key-env <name>]        the variable that holds the API key (default MAGPIE_KEY); remote only
  [--key-file <file>]       a file with the key; remote only. A key is never taken from the command line
  [--tenant <id>]           sends x-magpie-tenant; remote only
  [--ca <pem file>]         TLS: trust only this CA; remote only";

/// What `contract` was asked.
pub struct Args {
    pub verify: bool,
    pub file: String,
    pub dir: Option<PathBuf>,
    pub url: Option<String>,
    pub json: bool,
    pub key_env: String,
    pub key_file: Option<PathBuf>,
    pub tenant: Option<String>,
    pub ca: Option<PathBuf>,
}

/// The flags of `contract`. Err: a message, or `USAGE` for `--help`.
pub fn args(mut it: impl Iterator<Item = String>) -> Result<Args, String> {
    let kind = it.next().ok_or_else(|| "contract: give check or verify".to_string())?;
    let verify = match kind.as_str() {
        "check" => false,
        "verify" => true,
        "--help" | "-h" => return Err(USAGE.into()),
        _ => return Err("contract: give check or verify".into()),
    };
    let mut a = Args {
        verify,
        file: String::new(),
        dir: None,
        url: None,
        json: false,
        key_env: "MAGPIE_KEY".into(),
        key_file: None,
        tenant: None,
        ca: None,
    };
    while let Some(arg) = it.next() {
        let mut value = |flag: &str| it.next().ok_or_else(|| format!("contract: {flag} needs a value"));
        match arg.as_str() {
            "--help" | "-h" => return Err(USAGE.into()),
            "--json" => a.json = true,
            "--file" => a.file = value("--file")?,
            "--dir" => a.dir = Some(PathBuf::from(value("--dir")?)),
            "--url" => a.url = Some(value("--url")?),
            "--key-env" => a.key_env = value("--key-env")?,
            "--key-file" => a.key_file = Some(PathBuf::from(value("--key-file")?)),
            "--tenant" => {
                let t = value("--tenant")?;
                crate::tenants::check_id(&t).map_err(|e| format!("contract: --tenant: {e}"))?;
                a.tenant = Some(t);
            }
            "--ca" => a.ca = Some(PathBuf::from(value("--ca")?)),
            "--key" => return Err("contract: there is no --key: a key on the command line is seen in `ps`. Set MAGPIE_KEY, or give --key-file <file>".into()),
            f if f.starts_with("--") => return Err(format!("contract: unknown flag {f}")),
            _ => return Err(format!("contract: unexpected argument {arg}")),
        }
    }
    if a.file.is_empty() {
        return Err("contract: --file is needed".into());
    }
    match (&a.dir, &a.url) {
        (Some(_), None) => {
            if a.key_file.is_some() || a.tenant.is_some() || a.ca.is_some() || a.key_env != "MAGPIE_KEY" {
                return Err("contract: --key-env, --key-file, --tenant and --ca are for --url, not for --dir".into());
            }
        }
        (None, Some(url)) => {
            if url.contains('#') {
                return Err("contract: --url: no fragment in the address".into());
            }
            a.url = Some(doctor::url(url).map_err(|e| format!("contract: {e}"))?);
        }
        (None, None) => return Err("contract: give exactly one of --dir and --url".into()),
        (Some(_), Some(_)) => return Err("contract: give exactly one of --dir and --url".into()),
    }
    Ok(a)
}

/// The exit code, the text for stdout, and the text for stderr.
pub async fn run(a: &Args) -> (u8, String, String) {
    let body = match read_file(&a.file) {
        Ok(b) => b,
        Err(e) => return (2, String::new(), e),
    };
    let report = if a.dir.is_some() { local(a, &body) } else { remote(a, &body).await };
    match report {
        Ok(v) => {
            let verdict = v["verdict"].as_str().unwrap_or("");
            let code = match verdict {
                "PASS" => 0,
                "FAIL" => 1,
                "UNKNOWN" => 2,
                _ => return (3, String::new(), "the answer has no verdict".into()),
            };
            let out = if a.json { format!("{}\n", serde_json::to_string(&v).unwrap_or_default()) } else { human(&v) };
            (code, out, String::new())
        }
        Err((code, e)) => (code, String::new(), e),
    }
}

fn read_file(path: &str) -> Result<Vec<u8>, String> {
    if path == "-" {
        let mut buf = Vec::new();
        std::io::stdin().read_to_end(&mut buf).map_err(|e| format!("contract: the standard input: {e}"))?;
        return Ok(buf);
    }
    std::fs::read(path).map_err(|e| format!("contract: {path}: {e}"))
}

fn local(a: &Args, body: &[u8]) -> Result<Value, (u8, String)> {
    let dir = a.dir.as_ref().expect("local");
    let store = Store::open(dir, Options { read_only: true, upgrade: Upgrade::Never, ..Options::default() }).map_err(|e| (3, format!("contract: {e}")))?;
    let answer = if a.verify {
        let q = magpiedb::read_verify(body).map_err(|e| (2, format!("contract: {e}")))?;
        store.verify_contract(&q).map(|r| serde_json::to_value(r).expect("a report"))
    } else {
        let c = magpiedb::read_contract(body).map_err(|e| (2, format!("contract: {e}")))?;
        store.check_contract(&c).map(|r| serde_json::to_value(r).expect("a report"))
    };
    let _ = store.close();
    answer.map_err(|e| {
        let code = if matches!(e, magpiedb::Error::InvalidQuery(_)) { 2 } else { 3 };
        (code, format!("contract: {e}"))
    })
}

async fn remote(a: &Args, body: &[u8]) -> Result<Value, (u8, String)> {
    // A bad body is refused here, before the request: the same reader as the library.
    if a.verify {
        magpiedb::read_verify(body).map_err(|e| (2, format!("contract: {e}")))?;
    } else {
        magpiedb::read_contract(body).map_err(|e| (2, format!("contract: {e}")))?;
    }
    let url = a.url.as_deref().expect("remote");
    let key = if a.key_file.is_some() || a.key_env == "MAGPIE_KEY" {
        doctor::key(a.key_file.as_deref(), "MAGPIE_KEY").map_err(|e| (3, format!("contract: --key-file {e}")))?
    } else {
        std::env::var(&a.key_env).ok().map(|v| v.trim().to_owned()).filter(|v| !v.is_empty()).map(|secret| doctor::Key { secret, shell: format!("${}", a.key_env) })
    };
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(30))
        .redirect(reqwest::redirect::Policy::none())
        .user_agent(concat!("magpie-server-contract/", env!("CARGO_PKG_VERSION")));
    let client = if let Some(path) = &a.ca {
        let pem = std::fs::read(path).map_err(|e| (3, format!("contract: --ca {}: {e}", path.display())))?;
        let certs = reqwest::Certificate::from_pem_bundle(&pem).map_err(|e| (3, format!("contract: --ca {}: {e}", path.display())))?;
        client.tls_certs_only(certs).build()
    } else {
        client.build()
    }
    .map_err(|e| (3, format!("contract: the HTTP client: {e}")))?;
    let path = if a.verify { "/v1/contracts/verify" } else { "/v1/contracts/check" };
    let mut req = client.post(format!("{url}{path}")).header("content-type", "application/json").body(body.to_vec());
    if let Some(k) = &key {
        req = req.header("authorization", format!("Bearer {}", k.secret));
    }
    if let Some(t) = &a.tenant {
        req = req.header(crate::tenants::TENANT_HEADER, t);
    }
    let resp = req.send().await.map_err(|e| (3, format!("contract: no answer from {url}: {e}")))?;
    let status = resp.status();
    let text = resp.text().await.map_err(|e| (3, format!("contract: the answer of {url} cannot be read: {e}")))?;
    let v: Value = magpiedb::internals::plain_json(&text).map_err(|_| (3, format!("contract: {status}: the answer is not JSON")))?;
    if status.as_u16() == 400 {
        return Err((2, format!("contract: {}", v["error"].as_str().unwrap_or("the server refused the contract"))));
    }
    if !status.is_success() {
        return Err((3, format!("contract: {status}: {}", v["error"].as_str().unwrap_or("no message"))));
    }
    // The shape of the report, not only a verdict word.
    if a.verify {
        serde_json::from_value::<VerifyReport>(v.clone()).map_err(|_| (3, "contract: the answer is not a verify report".into()))?;
    } else {
        serde_json::from_value::<CheckReport>(v.clone()).map_err(|_| (3, "contract: the answer is not a check report".into()))?;
    }
    let _ = Verdict::Pass;
    Ok(v)
}

fn human(v: &Value) -> String {
    let mut out = format!("{}\n", v["verdict"].as_str().unwrap_or("UNKNOWN"));
    if v.get("scopedTraces").is_some() {
        out.push_str(&format!(
            "scoped {}  checked {}  passed {}  failed {}  unknown {}\n",
            v["scopedTraces"], v["checkedTraces"], v["passedTraces"], v["failedTraces"], v["unknownTraces"]
        ));
        if v["belowMinimum"] == true {
            out.push_str("below the minimum number of traces\n");
        }
        if v["truncated"] == true {
            out.push_str(&format!("stopped at a bound: {}\n", v["limitHit"]));
        }
        for key in ["failures", "unknowns"] {
            if let Some(rows) = v[key].as_array() {
                for row in rows {
                    out.push_str(&line(row));
                }
            }
        }
    } else if let Some(check) = v.get("check") {
        out.push_str(&human(check));
        out.push_str(&format!("caught {}  missed {}  false positives {}\n", list(&v["caught"]), list(&v["missed"]), list(&v["falsePositives"])));
    }
    out
}

fn line(row: &Value) -> String {
    let mut s = format!("{}  {}", row["traceId"].as_str().unwrap_or(""), row["code"].as_str().unwrap_or(""));
    if let Some(id) = row["anchorSpanId"].as_str() {
        s.push_str(&format!("  anchor {id}"));
    }
    if let Some(spans) = row["stepSpans"].as_array().filter(|a| !a.is_empty()) {
        s.push_str(&format!("  spans {spans:?}"));
    }
    s.push('\n');
    s
}

fn list(v: &Value) -> String {
    v.as_array().map(|a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(",")).unwrap_or_default()
}
