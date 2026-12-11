//! The admin commands of the MCP browser login (`oauth.rs`, ANU-116): `magpie-server mcp login-code` (a one-time code
//! that lets a person approve an agent for a tenant without an API key), `mcp logins` (the list) and `mcp revoke`
//! (take logins back). They change the login file under its lock (`oauth_book.rs`); a running server sees the change
//! within about 2 s. Run them as the user of the server: the file is mode 600.

use std::path::PathBuf;

use crate::auth::{now_ms, DEFAULT_TENANT};
use crate::oauth_book::{self, Approver, File, CODE_DEFAULT_MS};

pub const USAGE: &str = "Usage: magpie-server mcp login-code [--tenant default] [--valid 10m] (--logins-file FILE | --keys-file FILE)
       magpie-server mcp logins [--tenant ID] [--json] (--logins-file FILE | --keys-file FILE)
       magpie-server mcp revoke (LOGIN-ID... | --tenant ID | --key-sha256 HEX | --all) (--logins-file FILE | --keys-file FILE)

The MCP browser login of a server started with --auth keys --public-url (README: MCP, \"Log in from the browser\").

  login-code  prints a one-time login code for a tenant (shown once; the file keeps its hash). A person types it on
              the login page instead of an API key. --valid: 1m to 24h (default 10m); it works once.
  logins      lists the logins: id, tenant, app, where it sent the browser, who approved it, made, last used, end
  revoke      takes logins back: by id, every login of a tenant, every login approved by one API key (the sha256
              of its line in the key file), or all. The agent must log in again.

  --logins-file  the server's login file (its --logins-file)
  --keys-file    or the server's key file: the login file is then mcp-logins.json next to it (the server's default)";

/// `magpie-server mcp <command> <args>` for `login-code`, `logins` and `revoke`: the exit code, stdout and stderr.
pub fn main(command: &str, args: impl Iterator<Item = String>) -> (u8, String, String) {
    match run(command, args) {
        Ok((out, err)) => (0, out, err),
        Err(e) if e == USAGE => (0, USAGE.into(), String::new()),
        Err(e) => (2, String::new(), format!("mcp {command}: {e}")),
    }
}

struct Args {
    file: Option<PathBuf>,
    tenant: Option<String>,
    valid_ms: i64,
    json: bool,
    key_sha256: Option<String>,
    all: bool,
    ids: Vec<String>,
}

fn args(command: &str, args: impl Iterator<Item = String>) -> Result<Args, String> {
    let mut a = Args { file: None, tenant: None, valid_ms: CODE_DEFAULT_MS, json: false, key_sha256: None, all: false, ids: Vec::new() };
    let mut it = args;
    while let Some(arg) = it.next() {
        if arg == "-h" || arg == "--help" {
            return Err(USAGE.into());
        }
        match arg.as_str() {
            "--json" if command == "logins" => {
                a.json = true;
                continue;
            }
            "--all" if command == "revoke" => {
                a.all = true;
                continue;
            }
            _ => {}
        }
        if !arg.starts_with("--") {
            if command != "revoke" {
                return Err(format!("unknown argument (only revoke takes login ids)\n{USAGE}"));
            }
            a.ids.push(arg);
            continue;
        }
        let (flag, value) = match arg.split_once('=') {
            Some((f, v)) => (f.to_string(), v.to_string()),
            None => {
                let v = it.next().ok_or_else(|| format!("{arg} needs a value"))?;
                (arg, v)
            }
        };
        match flag.as_str() {
            "--logins-file" => a.file = Some(PathBuf::from(value)),
            "--keys-file" => a.file = Some(oauth_book::default_path(std::path::Path::new(&value))),
            "--tenant" => {
                crate::tenants::check_id(&value)?;
                a.tenant = Some(value);
            }
            "--valid" if command == "login-code" => {
                let d = crate::duration(&value)?;
                a.valid_ms = i64::try_from(d.as_millis()).unwrap_or(i64::MAX);
            }
            "--key-sha256" if command == "revoke" => {
                let h = value.trim().to_ascii_lowercase();
                if h.len() != 64 || !h.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return Err("--key-sha256 must be the 64 hex characters of the key's line in the key file".into());
                }
                a.key_sha256 = Some(h);
            }
            "--key" => return Err("there is no --key: a key on the command line is seen in `ps` and kept in the shell's history. Give --key-sha256 (the sha256 of its line in the key file)".into()),
            _ => return Err(format!("unknown flag {flag}\n{USAGE}")),
        }
    }
    Ok(a)
}

fn run(command: &str, it: impl Iterator<Item = String>) -> Result<(String, String), String> {
    let a = args(command, it)?;
    let file = File::new(a.file.clone().ok_or("give --logins-file FILE (or --keys-file FILE: the login file is mcp-logins.json next to it)")?);
    let now = now_ms();
    match command {
        "login-code" => {
            let tenant = a.tenant.clone().unwrap_or_else(|| DEFAULT_TENANT.into());
            let (code, _) = file.change(now, |b| b.new_code(&tenant, a.valid_ms, now))?;
            let code = code?;
            let until = crate::import::iso(now + a.valid_ms);
            // The code on stdout (a script can take it), what it is on stderr.
            Ok((format!("{code}\n"), format!("A login code for tenant {tenant}: it works once, until {until}. It is shown only now. The person types it on the MCP login page instead of an API key.\n")))
        }
        "logins" => {
            let book = file.read()?;
            let logins: Vec<_> = book.logins.iter().filter(|l| l.refresh.expires_ms > now).filter(|l| a.tenant.as_deref().is_none_or(|t| t == l.tenant)).collect();
            if a.json {
                let rows: Vec<serde_json::Value> = logins
                    .iter()
                    .map(|l| {
                        serde_json::json!({
                            "id": l.id, "tenant": l.tenant, "app": l.client_name, "redirectUri": l.redirect_uri,
                            "approvedBy": approved_by(&l.approved_by), "created": crate::import::iso(l.created_ms),
                            "lastUsed": crate::import::iso(l.last_used_ms), "refreshEnds": crate::import::iso(l.refresh.expires_ms),
                        })
                    })
                    .collect();
                return Ok((serde_json::to_string_pretty(&rows).expect("JSON") + "\n", String::new()));
            }
            if logins.is_empty() {
                return Ok((String::new(), "No MCP logins.\n".into()));
            }
            let mut out = String::from("ID\tTENANT\tAPP\tSENDS TO\tAPPROVED BY\tMADE\tLAST USED\tENDS IF UNUSED\n");
            for l in logins {
                let to = reqwest::Url::parse(&l.redirect_uri).ok().map_or_else(|| "?".into(), |u| u.host_str().map_or_else(|| format!("{}:", u.scheme()), str::to_owned));
                // The app's name is the app's own text: no control character reaches the terminal.
                let app: String = l.client_name.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
                out += &format!(
                    "{}\t{}\t{app}\t{to}\t{}\t{}\t{}\t{}\n",
                    l.id,
                    l.tenant,
                    approved_by(&l.approved_by),
                    crate::import::iso(l.created_ms),
                    crate::import::iso(l.last_used_ms),
                    crate::import::iso(l.refresh.expires_ms)
                );
            }
            Ok((out, String::new()))
        }
        "revoke" => {
            let picks = usize::from(!a.ids.is_empty()) + usize::from(a.tenant.is_some()) + usize::from(a.key_sha256.is_some()) + usize::from(a.all);
            if picks != 1 {
                return Err("give login ids, or one of --tenant, --key-sha256 and --all".into());
            }
            let (n, _) = file.change(now, |b| {
                b.revoke(|l| {
                    a.all
                        || a.ids.contains(&l.id)
                        || a.tenant.as_deref() == Some(l.tenant.as_str())
                        || matches!((&l.approved_by, &a.key_sha256), (Approver::Key { sha256 }, Some(k)) if sha256 == k)
                })
            })?;
            Ok((format!("{n} MCP login(s) taken back. A running server ends them within about 2 s; the agents must log in again.\n"), String::new()))
        }
        _ => Err(USAGE.into()),
    }
}

fn approved_by(a: &Approver) -> String {
    match a {
        Approver::Key { sha256 } => format!("key sha256:{}", &sha256[..16.min(sha256.len())]),
        Approver::Code { id } => format!("code {id}"),
    }
}
