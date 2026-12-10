//! `magpie-server query '<search>'`: the traces of a running server that match a search, in the syntax of the web
//! viewer (`input::parse`), one line each (ANU-100). It sends `POST /v1/traces/find` with `q` (or `/v1/search` with
//! `--spans`): the same answer as the API and the viewer. Keys, tenant and TLS as `doctor`.

use std::path::PathBuf;
use std::time::Duration;

use serde_json::{json, Value};

use crate::doctor;

pub const USAGE: &str = "usage: magpie-server query [flags] '<search>'
Prints the traces of a running server that match a search, newest first, one line each: start (UTC), trace id,
spans, errors, cost, name. The search is the syntax of the web viewer: words, \"a phrase\", refu* (start of a word),
*fund* (part of a word), model:<m> kind:<k> user:<u> session:<s> name:<trace name> tag:<t> service:<s> env:<e>
trace:<id>, is:error. Exit 0: the answer came (also with no trace); 1: the server refused or did not answer; 2: wrong
flags.
  [--from 24h]              traces that started at or after this time: ms, a day or day and time (UTC or with an
                            offset: 2026-12-10, 2026-12-10T09:30:00Z) or a time back from now (15m, 1h, 7d)
  [--to <time>]             traces that started before this time
  [--limit 20]              the most traces (or spans) printed
  [--spans]                 spans that match (POST /v1/search) instead of traces
  [--json]                  the answer of the API as it came (with the readable fields)
  [--url http://127.0.0.1:4318]  the server (its HTTP port)
  [--key-file <file>]       a file with an API key with the read right. Or the variable MAGPIE_KEY
  [--tenant <id>]           sends x-magpie-tenant (a server with --tenants-dir --auth trusted-header)
  [--ca <pem file>]         TLS: trust only this CA";

/// What `query` was asked.
pub struct Args {
    pub search: String,
    pub from: Option<String>,
    pub to: Option<String>,
    pub limit: usize,
    pub spans: bool,
    pub json: bool,
    pub server: doctor::Options,
}

/// The flags of `query`. Err: a message for a wrong flag.
pub fn args(mut it: impl Iterator<Item = String>) -> Result<Args, String> {
    let mut a = Args {
        search: String::new(),
        from: None,
        to: None,
        limit: 20,
        spans: false,
        json: false,
        server: doctor::Options { url: doctor::DEFAULT_URL.into(), key: None, read_key: None, tenant: None, ca: None, wait: Duration::from_secs(10) },
    };
    let (mut key_file, mut search) = (None::<PathBuf>, Vec::new());
    while let Some(arg) = it.next() {
        let mut value = |flag: &str| it.next().ok_or_else(|| format!("query: {flag} needs a value"));
        match arg.as_str() {
            "--help" | "-h" => return Err(USAGE.into()),
            "--spans" => a.spans = true,
            "--json" => a.json = true,
            "--from" => a.from = Some(value("--from")?),
            "--to" => a.to = Some(value("--to")?),
            "--limit" => a.limit = value("--limit")?.parse().map_err(|_| "query: --limit must be a whole number".to_string())?,
            "--url" => a.server.url = doctor::url(&value("--url")?).map_err(|e| format!("query: {e}"))?,
            "--key-file" => key_file = Some(PathBuf::from(value("--key-file")?)),
            "--tenant" => {
                let t = value("--tenant")?;
                crate::tenants::check_id(&t).map_err(|e| format!("query: --tenant: {e}"))?;
                a.server.tenant = Some(t);
            }
            "--ca" => a.server.ca = Some(PathBuf::from(value("--ca")?)),
            "--key" => return Err("query: there is no --key: a key on the command line is seen in `ps`. Set MAGPIE_KEY, or give --key-file <file>".into()),
            f if f.starts_with("--") => return Err(format!("query: unknown flag {f}")),
            _ => search.push(arg),
        }
    }
    a.search = search.join(" ");
    for (flag, t) in [("--from", &a.from), ("--to", &a.to)] {
        if t.as_deref().is_some_and(|t| crate::input::time(t, 0).is_none()) {
            return Err(format!("query: {flag} must be a time: {}", crate::input::TIME_FORMS));
        }
    }
    a.server.key = doctor::key(key_file.as_deref(), "MAGPIE_KEY").map_err(|e| format!("query: --key-file {e}"))?;
    Ok(a)
}

/// The body of the request (the API reads the times; `input.rs`).
pub fn body(a: &Args) -> Value {
    let mut b = json!({ "q": a.search, "limit": a.limit });
    if let Some(f) = &a.from {
        b["from"] = f.clone().into();
    }
    if let Some(t) = &a.to {
        b["to"] = t.clone().into();
    }
    b
}

/// Runs the query: the text to print, or the error.
pub async fn run(a: &Args) -> Result<String, String> {
    let (client, _) = doctor::client(&a.server)?;
    let path = if a.spans { "/v1/search" } else { "/v1/traces/find" };
    let mut req = client.post(format!("{}{path}", a.server.url)).header("content-type", "application/json").body(body(a).to_string());
    if let Some(k) = &a.server.key {
        req = req.header("authorization", format!("Bearer {}", k.secret));
    }
    if let Some(t) = &a.server.tenant {
        req = req.header(crate::tenants::TENANT_HEADER, t);
    }
    let resp = req.send().await.map_err(|e| format!("no answer from {}: {e}. Is the server running? (magpie-server doctor --url {} checks it)", a.server.url, a.server.url))?;
    let status = resp.status();
    let text = resp.text().await.map_err(|e| format!("the answer of {} cannot be read: {e}", a.server.url))?;
    let v: Value = magpiedb::internals::plain_json(&text).map_err(|_| format!("{status}: the answer is not JSON"))?;
    if !status.is_success() {
        return Err(format!("{status}: {}", v["error"].as_str().unwrap_or("no message")));
    }
    if a.json {
        return Ok(format!("{}\n", serde_json::to_string_pretty(&v).unwrap_or_default()));
    }
    Ok(if a.spans { spans_text(&v) } else { traces_text(&v) })
}

fn traces_text(v: &Value) -> String {
    let mut out = String::new();
    let traces = v["traces"].as_array().cloned().unwrap_or_default();
    for t in &traces {
        let cost = t["costUsd"].as_f64().map_or("-".to_string(), |c| format!("${c:.6}"));
        out += &format!(
            "{}  {}  spans {}  errors {}  {}  {}\n",
            t["startedAtIso"].as_str().unwrap_or("-"),
            t["traceId"].as_str().unwrap_or("-"),
            t["spanCount"],
            t["errorCount"],
            cost,
            one_line(t["name"].as_str().unwrap_or("-"))
        );
    }
    let count = v["count"].as_u64().unwrap_or(traces.len() as u64);
    out += &format!("{} of {count} matching traces{}\n", traces.len(), if v["nextCursor"].is_string() { " (more: --limit)" } else { "" });
    out
}

fn spans_text(v: &Value) -> String {
    let mut out = String::new();
    let spans = v["spans"].as_array().cloned().unwrap_or_default();
    for s in &spans {
        out += &format!(
            "{}  {}  {}  {}\n",
            s["startedAtIso"].as_str().unwrap_or("-"),
            s["traceId"].as_str().unwrap_or("-"),
            s["spanId"].as_str().unwrap_or("-"),
            one_line(s["inputPreview"].as_str().unwrap_or(""))
        );
    }
    out += &format!("{} spans{}\n", spans.len(), if v["nextCursor"].is_string() { " (more: --limit)" } else { "" });
    out
}

/// A text on one line of at most 80 characters.
fn one_line(s: &str) -> String {
    let flat: String = s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let mut cut: String = flat.chars().take(80).collect();
    if flat.chars().count() > 80 {
        cut.push('…');
    }
    cut
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flags_and_body() {
        let a = args(["refund", "model:m", "--from", "1h", "--limit", "5", "is:error"].into_iter().map(String::from)).unwrap();
        assert_eq!(body(&a), json!({"q": "refund model:m is:error", "limit": 5, "from": "1h"}));
        let err = |a: &[&str]| args(a.iter().map(|s| s.to_string())).err().unwrap();
        assert!(err(&["--from", "yesterday"]).contains("must be a time"));
        assert!(err(&["--key", "x"]).contains("no --key"));
        assert!(err(&["--bogus"]).contains("unknown flag"));
        assert_eq!(one_line("a\nb"), "a b");
    }
}
