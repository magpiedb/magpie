//! `magpie-server mcp configure`: one command that connects a coding agent (Claude Code, Codex, Cursor) to the MCP
//! server of `magpie-server` (`POST /mcp`, `mcp.rs`), as `uvx opik mcp configure` does for Opik (D372).
//!
//! It writes the agent's own user config file, in the format of its docs (checked 2026-12-10):
//! - Claude Code: `~/.claude.json` (or `$CLAUDE_CONFIG_DIR/.claude.json`), `mcpServers.<name>` with `"type": "http"`,
//!   `url` and `headers`; a header can name a variable as `${VAR}` (code.claude.com/docs/en/mcp, "Environment
//!   variable expansion").
//! - Codex: `~/.codex/config.toml` (or `$CODEX_HOME/config.toml`), the table `[mcp_servers.<name>]` with `url`,
//!   `bearer_token_env_var` and `http_headers` (developers.openai.com/codex/mcp).
//! - Cursor: `~/.cursor/mcp.json`, `mcpServers.<name>` with `url` and `headers`; a header can name a variable as
//!   `${env:VAR}` (cursor.com/docs/mcp, "Config interpolation").
//!
//! A key is never written: only the name of the variable that holds it. Only the entry `<name>` changes; the rest of
//! a file is kept (a JSON file is written again with its keys in sorted order). A file that cannot be read is not
//! changed. Each file is written to a temporary file next to it and renamed over it, with the old file's
//! permissions. `--print` writes nothing and prints what it would write.

use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};

pub const USAGE: &str = "Usage: magpie-server mcp configure [--client all|claude-code|codex|cursor] [--url URL] [--key-env NAME] [--tenant ID] [--name NAME] [--print]

Connects a coding agent to the MCP server of magpie-server: it writes the agent's user config file.

  --client    all (default: each agent whose config folder or file is there), claude-code, codex or cursor
  --url       the server (default http://127.0.0.1:4318); /mcp is added
  --key-env   the environment variable that holds an API key with the read right (servers with --auth keys).
              The key itself is never written; set the variable in the shell that starts the agent.
              Leave it out for a server with the MCP browser login (--auth keys --public-url): the entry then has
              no header, and the agent logs in from the browser at its first use.
  --tenant    sends x-magpie-tenant (servers with --tenants-dir and --auth trusted-header)
  --name      the name of the server in the agent (default magpie)
  --print     print the config of each agent; write nothing

Restart the agent after a change: it reads its MCP config when it starts.";

/// The agents.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Client {
    ClaudeCode,
    Codex,
    Cursor,
}

impl Client {
    pub const ALL: [Client; 3] = [Client::ClaudeCode, Client::Codex, Client::Cursor];

    pub fn id(self) -> &'static str {
        match self {
            Client::ClaudeCode => "claude-code",
            Client::Codex => "codex",
            Client::Cursor => "cursor",
        }
    }

    fn title(self) -> &'static str {
        match self {
            Client::ClaudeCode => "Claude Code",
            Client::Codex => "Codex",
            Client::Cursor => "Cursor",
        }
    }
}

/// What the command reads from the environment: given by the caller, so a test never touches a real home folder.
#[derive(Clone, Debug, Default)]
pub struct Env {
    pub home: Option<PathBuf>,
    pub claude_config_dir: Option<PathBuf>,
    pub codex_home: Option<PathBuf>,
}

impl Env {
    /// `HOME`, `CLAUDE_CONFIG_DIR` and `CODEX_HOME` of this process (an empty value counts as not set).
    pub fn from_process() -> Env {
        let var = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
        Env { home: var("HOME"), claude_config_dir: var("CLAUDE_CONFIG_DIR"), codex_home: var("CODEX_HOME") }
    }

    /// The user config file of `c`, and the folder whose presence says that `c` is installed (for `--client all`).
    fn paths(&self, c: Client) -> Result<(PathBuf, PathBuf), String> {
        let home = || self.home.clone().ok_or_else(|| "HOME is not set: cannot find the config files".to_string());
        Ok(match c {
            Client::ClaudeCode => match &self.claude_config_dir {
                Some(d) => (d.join(".claude.json"), d.clone()),
                None => {
                    let h = home()?;
                    (h.join(".claude.json"), h.join(".claude"))
                }
            },
            Client::Codex => {
                let d = match &self.codex_home {
                    Some(d) => d.clone(),
                    None => home()?.join(".codex"),
                };
                (d.join("config.toml"), d)
            }
            Client::Cursor => {
                let d = home()?.join(".cursor");
                (d.join("mcp.json"), d)
            }
        })
    }
}

#[derive(Clone, Debug)]
pub struct Options {
    /// None: every agent that is installed.
    pub client: Option<Client>,
    /// The MCP endpoint: the server's URL and `/mcp`.
    pub url: String,
    pub key_env: Option<String>,
    pub tenant: Option<String>,
    pub name: String,
    pub print: bool,
}

/// Reads the flags after `mcp configure`.
pub fn options(args: impl Iterator<Item = String>) -> Result<Options, String> {
    let mut o = Options { client: None, url: format!("{}/mcp", crate::doctor::DEFAULT_URL), key_env: None, tenant: None, name: "magpie".into(), print: false };
    let mut args = args.peekable();
    while let Some(flag) = args.next() {
        if flag == "--print" {
            o.print = true;
            continue;
        }
        if flag == "-h" || flag == "--help" {
            return Err(USAGE.into());
        }
        let (flag, value) = match flag.split_once('=') {
            Some((f, v)) => (f.to_string(), v.to_string()),
            None => {
                let v = args.next().ok_or_else(|| format!("mcp configure: {flag} needs a value"))?;
                (flag, v)
            }
        };
        match flag.as_str() {
            "--client" => {
                o.client = match value.as_str() {
                    "all" => None,
                    v => Some(Client::ALL.into_iter().find(|c| c.id() == v).ok_or("mcp configure: --client must be all, claude-code, codex or cursor")?),
                }
            }
            "--url" => o.url = format!("{}/mcp", crate::doctor::url(&value).map_err(|e| format!("mcp configure: {e}"))?.trim_end_matches('/')),
            "--key-env" => {
                let ok = value.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_') && value.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
                if !ok || value.len() > 100 {
                    return Err("mcp configure: --key-env must be the name of an environment variable (letters, digits and _)".into());
                }
                o.key_env = Some(value);
            }
            "--tenant" => {
                crate::tenants::check_id(&value).map_err(|e| format!("mcp configure: --tenant: {e}"))?;
                o.tenant = Some(value);
            }
            "--name" => {
                if value.is_empty() || value.len() > 64 || !value.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
                    return Err("mcp configure: --name must be 1 to 64 letters, digits, - or _".into());
                }
                o.name = value;
            }
            "--key" => return Err("mcp configure: there is no --key: a key on the command line is seen in `ps` and kept in the shell's history, and a key in a config file is a secret on disk. Put a read key in a variable and give --key-env NAME".into()),
            _ => return Err(format!("mcp configure: unknown flag {flag}\n{USAGE}")),
        }
    }
    Ok(o)
}

/// The entry of a JSON config (Claude Code, Cursor).
fn json_entry(c: Client, o: &Options) -> Value {
    let mut headers = Map::new();
    if let Some(k) = &o.key_env {
        let var = match c {
            Client::Cursor => format!("${{env:{k}}}"),
            _ => format!("${{{k}}}"),
        };
        headers.insert("Authorization".into(), format!("Bearer {var}").into());
    }
    if let Some(t) = &o.tenant {
        headers.insert("x-magpie-tenant".into(), t.clone().into());
    }
    let mut e = match c {
        Client::ClaudeCode => json!({"type": "http", "url": o.url}),
        _ => json!({"url": o.url}),
    };
    if !headers.is_empty() {
        e["headers"] = Value::Object(headers);
    }
    e
}

/// A TOML basic string.
fn toml_string(s: &str) -> String {
    let mut out = String::from("\"");
    for ch in s.chars() {
        match ch {
            '"' => out += "\\\"",
            '\\' => out += "\\\\",
            c if c.is_control() => out += &format!("\\u{:04X}", c as u32),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The table of Codex.
fn toml_table(o: &Options) -> String {
    let mut t = format!("[mcp_servers.{}]\nurl = {}\n", o.name, toml_string(&o.url));
    if let Some(k) = &o.key_env {
        t += &format!("bearer_token_env_var = {}\n", toml_string(k));
    }
    if let Some(tenant) = &o.tenant {
        t += &format!("http_headers = {{ \"x-magpie-tenant\" = {} }}\n", toml_string(tenant));
    }
    t
}

/// The name of a table header line (`[a.b]`, `[[a]]`, `[ "a" . b ]` -> `a.b`), or None for another line.
fn header(line: &str) -> Option<String> {
    let t = line.trim();
    let t = t.split_once('#').map_or(t, |(a, _)| a).trim();
    let inner = t.strip_prefix("[[").and_then(|r| r.strip_suffix("]]")).or_else(|| t.strip_prefix('[').and_then(|r| r.strip_suffix(']')))?;
    Some(inner.chars().filter(|c| !c.is_whitespace() && *c != '"' && *c != '\'').collect())
}

/// `text` (a Codex `config.toml`) with the table of `o.name` set to `table`: its old table and sub-tables are taken
/// out, and the new one is put at the end. Err: the server is defined in a form this edit does not take out (a dotted
/// key, an inline table).
fn set_toml(text: &str, o: &Options, table: &str) -> Result<String, String> {
    let ours = format!("mcp_servers.{}", o.name);
    let mut kept = Vec::new();
    let (mut skip, mut current) = (false, String::new());
    for line in text.lines() {
        if let Some(h) = header(line) {
            skip = h == ours || h.starts_with(&format!("{ours}."));
            current = h;
            if skip {
                continue;
            }
        }
        if skip {
            continue;
        }
        // A key line: is it the server in another form?
        let key: String = line.split('=').next().unwrap_or("").chars().filter(|c| !c.is_whitespace() && *c != '"' && *c != '\'').collect();
        let full = if current.is_empty() { key.clone() } else { format!("{current}.{key}") };
        if line.contains('=') && !line.trim_start().starts_with('#') && (full == ours || full.starts_with(&format!("{ours}.")) || full == "mcp_servers") {
            return Err(format!("it defines mcp_servers.{} (or mcp_servers) in a form this command does not edit: change it by hand, or remove it and run this again", o.name));
        }
        kept.push(line);
    }
    while kept.last().is_some_and(|l| l.trim().is_empty()) {
        kept.pop();
    }
    let mut out = kept.join("\n");
    if !out.is_empty() {
        out += "\n\n";
    }
    out += table;
    Ok(out)
}

/// `text` (a JSON config) with `mcpServers.<name>` set to `entry`. Err: not a JSON object, or `mcpServers` not an
/// object.
fn set_json(text: &str, name: &str, entry: Value) -> Result<String, String> {
    let mut root = if text.trim().is_empty() {
        Value::Object(Map::new())
    } else {
        // A file of the user: read as any JSON from outside the process (crates/core/AGENTS.md, "JSON").
        magpiedb::internals::plain_json(text).map_err(|_| "it is not valid JSON".to_string())?
    };
    let obj = root.as_object_mut().ok_or("it is not a JSON object")?;
    let servers = obj.entry("mcpServers").or_insert_with(|| Value::Object(Map::new()));
    servers.as_object_mut().ok_or("its mcpServers is not a JSON object")?.insert(name.into(), entry);
    Ok(serde_json::to_string_pretty(&root).expect("JSON") + "\n")
}

/// What happened to one agent.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Written(PathBuf),
    Unchanged(PathBuf),
    /// `--client all` and the agent's folder is not there.
    NotInstalled(PathBuf),
    Printed,
    Failed(PathBuf, String),
}

/// The new text of `c`'s file, from its old text.
fn new_text(c: Client, old: &str, o: &Options) -> Result<String, String> {
    match c {
        Client::Codex => set_toml(old, o, &toml_table(o)),
        _ => set_json(old, &o.name, json_entry(c, o)),
    }
}

/// What `--print` shows for `c`.
fn snippet(c: Client, o: &Options) -> String {
    match c {
        Client::Codex => toml_table(o),
        _ => serde_json::to_string_pretty(&json!({"mcpServers": {&o.name: json_entry(c, o)}})).expect("JSON") + "\n",
    }
}

/// Writes `text` to `path` through a temporary file in the same folder, with the permissions of the old file (or
/// 0600 for a new one on Unix: a config file of an agent can hold secrets of other servers). When `path` is a symlink
/// (a config kept in a dotfiles folder), the file it points to is written and the link stays.
fn write_file(path: &Path, text: &str) -> std::io::Result<()> {
    let target;
    let path = match std::fs::symlink_metadata(path) {
        Ok(m) if m.file_type().is_symlink() => {
            target = std::fs::canonicalize(path).map_err(|e| {
                std::io::Error::new(e.kind(), format!("{} is a symlink to a file that cannot be read ({e}); not changed", path.display()))
            })?;
            target.as_path()
        }
        _ => path,
    };
    let dir = path.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir)?;
    let tmp = dir.join(format!(".{}.magpie-{}.tmp", path.file_name().and_then(|n| n.to_str()).unwrap_or("config"), std::process::id()));
    let result = (|| {
        use std::io::Write;
        let mut open = std::fs::OpenOptions::new();
        open.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            open.mode(0o600);
        }
        let mut f = open.open(&tmp)?;
        f.write_all(text.as_bytes())?;
        f.sync_all()?;
        drop(f);
        if let Ok(m) = std::fs::metadata(path) {
            std::fs::set_permissions(&tmp, m.permissions())?;
        }
        std::fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

/// Configures each agent of `o`. The outcomes, in the order of `Client::ALL`.
pub fn run(o: &Options, env: &Env) -> Result<Vec<(Client, Outcome)>, String> {
    let clients: Vec<Client> = match o.client {
        Some(c) => vec![c],
        None => Client::ALL.to_vec(),
    };
    let mut out = Vec::new();
    for c in clients {
        if o.print {
            out.push((c, Outcome::Printed));
            continue;
        }
        let (file, marker) = env.paths(c)?;
        if o.client.is_none() && !marker.exists() && !file.exists() {
            out.push((c, Outcome::NotInstalled(marker)));
            continue;
        }
        let old = match std::fs::read_to_string(&file) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => {
                out.push((c, Outcome::Failed(file, format!("cannot read it ({})", e.kind()))));
                continue;
            }
        };
        let outcome = match new_text(c, &old, o) {
            Err(e) => Outcome::Failed(file, e),
            Ok(new) if new == old => Outcome::Unchanged(file),
            Ok(new) => match write_file(&file, &new) {
                Ok(()) => Outcome::Written(file),
                Err(e) => Outcome::Failed(file, format!("cannot write it ({})", e.kind())),
            },
        };
        out.push((c, outcome));
    }
    Ok(out)
}

/// The report for a person. Err when an agent's file could not be changed, or none was found.
pub fn human(o: &Options, outcomes: &[(Client, Outcome)]) -> Result<String, String> {
    let mut s = String::new();
    let mut failed = false;
    for (c, outcome) in outcomes {
        match outcome {
            Outcome::Printed => s += &format!("# {} ({})\n{}\n", c.title(), match c {
                Client::ClaudeCode => "in ~/.claude.json",
                Client::Codex => "in ~/.codex/config.toml",
                Client::Cursor => "in ~/.cursor/mcp.json",
            }, snippet(*c, o)),
            Outcome::Written(p) => s += &format!("{}: added the MCP server {:?} ({}) to {}\n", c.title(), o.name, o.url, p.display()),
            Outcome::Unchanged(p) => s += &format!("{}: {} already has this MCP server\n", c.title(), p.display()),
            Outcome::NotInstalled(p) => s += &format!("{}: skipped ({} is not there; give --client {} to add it anyway)\n", c.title(), p.display(), c.id()),
            Outcome::Failed(p, e) => {
                failed = true;
                s += &format!("{}: {} was not changed: {e}\n", c.title(), p.display());
            }
        }
    }
    if o.print {
        return Ok(s);
    }
    if !outcomes.iter().any(|(_, x)| matches!(x, Outcome::Written(_) | Outcome::Unchanged(_))) && !failed {
        return Err(format!("{s}No agent config was found. Give --client claude-code, codex or cursor."));
    }
    match &o.key_env {
        Some(k) => s += &format!("Set {k} to a key with the read right in the shell that starts the agent (`magpie-server keygen --rights read`).\n"),
        None if o.tenant.is_none() => {
            s += "No key is sent. A server with --auth keys and --public-url asks the agent to log in from the browser (in Claude Code run /mcp, then Authenticate; run codex mcp login <name> for Codex; in Cursor log in to it in its MCP settings).\n"
        }
        None => {}
    }
    s += "Restart the agent. Then ask in your own words, for example: \"Find my failed agent runs of today and tell me why they failed.\"\n";
    let done: Vec<Client> = outcomes.iter().filter(|(_, x)| matches!(x, Outcome::Written(_) | Outcome::Unchanged(_))).map(|(c, _)| *c).collect();
    for c in done {
        s += &match c {
            Client::ClaudeCode => format!("Claude Code: the ready-made prompts are commands, for example /mcp__{}__find_silent_failures\n", o.name),
            Client::Cursor => "Cursor: type / in the Agent chat to pick a ready-made prompt (find_silent_failures, why_did_this_run_fail, cost_spikes).\n".to_string(),
            Client::Codex => "Codex: it shows no MCP prompts; ask in your own words and it uses the tools.\n".to_string(),
        };
    }
    if failed {
        Err(s)
    } else {
        Ok(s)
    }
}

/// `magpie-server mcp <args>`: the exit code and what to print (stdout, stderr).
pub fn main(mut args: impl Iterator<Item = String>) -> (u8, String, String) {
    match args.next().as_deref() {
        Some("configure") => {}
        // The MCP browser login (ANU-116): the admin's commands.
        Some(c @ ("login-code" | "logins" | "revoke")) => return crate::oauth_cli::main(c, args),
        Some("-h" | "--help") | None => return (0, format!("{USAGE}\n\n{}", crate::oauth_cli::USAGE), String::new()),
        Some(_) => return (2, String::new(), format!("magpie-server mcp: the commands are configure, login-code, logins and revoke\n{USAGE}")),
    }
    let o = match options(args) {
        Ok(o) => o,
        Err(e) if e == USAGE => return (0, USAGE.into(), String::new()),
        Err(e) => return (2, String::new(), e),
    };
    match run(&o, &Env::from_process()).and_then(|r| human(&o, &r)) {
        Ok(s) => (0, s, String::new()),
        Err(e) => (1, String::new(), e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opts(client: Option<Client>) -> Options {
        Options { client, url: "http://127.0.0.1:4318/mcp".into(), key_env: Some("MAGPIE_KEY".into()), tenant: None, name: "magpie".into(), print: false }
    }

    #[test]
    fn a_codex_table_is_replaced_and_the_rest_is_kept() {
        let o = opts(Some(Client::Codex));
        let old = "model = \"gpt-5\"\n\n[mcp_servers.other]\nurl = \"http://x/mcp\"\n\n[mcp_servers.magpie]\nurl = \"http://old/mcp\"\n\n[mcp_servers.magpie.env]\nA = \"b\"\n\n[profiles.fast]\nmodel = \"x\"\n";
        let new = set_toml(old, &o, &toml_table(&o)).unwrap();
        assert_eq!(
            new,
            "model = \"gpt-5\"\n\n[mcp_servers.other]\nurl = \"http://x/mcp\"\n\n[profiles.fast]\nmodel = \"x\"\n\n[mcp_servers.magpie]\nurl = \"http://127.0.0.1:4318/mcp\"\nbearer_token_env_var = \"MAGPIE_KEY\"\n"
        );
        // Again: the same text.
        assert_eq!(set_toml(&new, &o, &toml_table(&o)).unwrap(), new);
        // Forms it does not edit: refused, nothing changed.
        for t in ["mcp_servers.magpie.url = \"x\"\n", "[mcp_servers]\nmagpie = { url = \"x\" }\n", "mcp_servers = { magpie = { url = \"x\" } }\n"] {
            assert!(set_toml(t, &o, &toml_table(&o)).is_err(), "{t}");
        }
        // A tenant, and a value that needs escapes.
        let mut o = o;
        o.tenant = Some("acme".into());
        o.url = "http://h/\"mcp".into();
        assert!(toml_table(&o).contains("url = \"http://h/\\\"mcp\"\n") && toml_table(&o).contains("http_headers = { \"x-magpie-tenant\" = \"acme\" }"));
    }

    #[test]
    fn a_json_entry_is_set_and_the_rest_is_kept() {
        let o = opts(Some(Client::ClaudeCode));
        let old = r#"{"numStartups": 3, "mcpServers": {"other": {"type": "stdio", "command": "x"}}}"#;
        let new: Value = serde_json::from_str(&set_json(old, "magpie", json_entry(Client::ClaudeCode, &o)).unwrap()).unwrap();
        assert_eq!(new["numStartups"], 3);
        assert_eq!(new["mcpServers"]["other"]["command"], "x");
        assert_eq!(new["mcpServers"]["magpie"], json!({"type": "http", "url": "http://127.0.0.1:4318/mcp", "headers": {"Authorization": "Bearer ${MAGPIE_KEY}"}}));
        assert_eq!(json_entry(Client::Cursor, &o)["headers"]["Authorization"], "Bearer ${env:MAGPIE_KEY}");
        assert!(set_json("[1]", "magpie", json!({})).is_err());
        assert!(set_json("{\"mcpServers\": 1}", "magpie", json!({})).is_err());
        assert!(set_json("{not json", "magpie", json!({})).is_err());
    }

    #[test]
    fn flags_are_checked_and_a_key_is_never_taken() {
        let args = |a: &[&str]| options(a.iter().map(|s| s.to_string()));
        assert!(args(&["--key", "secret"]).unwrap_err().contains("--key-env"));
        assert!(args(&["--key-env", "A B"]).is_err());
        assert!(args(&["--client", "vim"]).is_err());
        assert!(args(&["--name", "a/b"]).is_err());
        assert!(args(&["--tenant", "ACME"]).is_err());
        let o = args(&["--client", "codex", "--url", "https://magpie.example:8443/", "--key-env=MAGPIE_READ_KEY"]).unwrap();
        assert_eq!((o.client, o.url.as_str(), o.key_env.as_deref()), (Some(Client::Codex), "https://magpie.example:8443/mcp", Some("MAGPIE_READ_KEY")));
    }
}
