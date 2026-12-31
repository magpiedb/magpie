use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use magpiedb::{Durability, Options, Store};
use magpie_server::auth::{self, Keys, DEFAULT_TENANT};
use magpie_server::say::{self, commas, count, size};
use magpie_server::tenants::Tenants;
use magpie_server::tls::{self, TlsListener};
use magpie_server::{demo, doctor, genai, import, serve, setup, upgrading, Server};
use tokio::net::{TcpListener, TcpSocket};
use tokio::sync::watch;

/// The one line after the reason of a wrong flag (user review F8: the whole usage after it hid the reason).
const HINT: &str = "Run `magpie-server --help` for every flag.";

/// `--version`: the build, and the store format it reads and writes.
fn version() -> String {
    format!("magpie-server {} (store format {}, GenAI mapping v{})", env!("CARGO_PKG_VERSION"), magpiedb::internals::SCHEMA_VERSION, genai::MAPPING_VERSION)
}

const USAGE: &str = "usage: magpie-server [--dir <store directory>] | --tenants-dir <directory>
                     | --s3 <s3://bucket/prefix> --read-only --cache-dir <directory>
  [--dir <store directory>]      the store: one folder for all the data; made if it is not there. Default: the
                                 folder traces in the data folder of the user (macOS: ~/Library/Application
                                 Support/magpie/traces; Linux: $XDG_DATA_HOME/magpie/traces or
                                 ~/.local/share/magpie/traces)
  [--auth keys --keys-file <path>]  API keys on every request; the key decides the tenant (required: --auth, with
                                    --tenants-dir)
  [--auth trusted-header]        tenants: trust x-magpie-tenant (only behind a proxy that authenticates callers)
  [--public-url <https://host>]  with --auth keys: the MCP browser login (OAuth). The address MCP clients use
                                 (https; http only for 127.0.0.1, [::1] or localhost; no path): an agent then
                                 connects to <url>/mcp by its URL alone, and a person approves it once in the
                                 browser with a read key or a code of `mcp login-code` (README: MCP)
  [--logins-file <path>]         where the MCP logins are kept (hashes only, mode 600). Default: mcp-logins.json
                                 next to --keys-file; not in the store folder
  [--trusted-proxy <IP|CIDR>]    with --public-url: a proxy in front of the server (repeat for more). Its
                                 X-Forwarded-For or Forwarded names the caller that the login limits count; from
                                 any other peer they are ignored. Default: none, not even 127.0.0.1
  [--tls-cert <pem> --tls-key <pem>]  TLS on both ports. The server's certificate (the first of the file) not valid
                                 now stops the start; one that ends within 30 days (or a third of its time), or
                                 another certificate of the file that is not valid, gets a warning
  [--no-ui]                      do not serve the read-only web viewer at / (default: served on the HTTP port)
  [--no-mcp]                     do not serve MCP at POST /mcp: read-only tools for AI agents, with the keys and
                                 tenants of the query API (default: served on the HTTP port; README: MCP)
  [--max-open-tenants 100]       tenants: stores open at once; the one used longest ago closes first
  [--tenant-idle-secs 300]       tenants: a store not used this long closes
  [--http-addr 127.0.0.1:4318]   OTLP/HTTP (POST /v1/traces) and the JSON query API
  [--grpc-addr 127.0.0.1:4317]   OTLP/gRPC
  [--metrics-addr <ip:port>]     serve GET /metrics (Prometheus) on this address too, with no API key: an address
                                 that only Prometheus reaches. On the HTTP port /metrics needs a read key when the
                                 server has keys, and is not served with tenants (README: Metrics)
  [--durability disk|os|none]    what an accepted export survives (default disk: a machine crash)
  [--retention 30d]              keep spans this long (s, m, h or d), in every store; default: keep everything
  [--tenant-settings <json file>] with --tenants-dir: a retention per tenant, over --retention:
                                 {\"tenants\": {\"acme\": {\"retention\": \"7d\"}, \"globex\": {\"retention\": \"forever\"}}}
                                 At least 1h. Read again when the file changes; a bad file stops the start, and at a later
                                 read it is logged and the settings before stay (README: Retention)
  [--prices <json file>]         a price table over the one in the box: the cost of a span that comes with tokens
                                 and no cost is computed when the span is written (README: Cost). Read again when
                                 the file changes; a bad file is logged and the table before stays
  [--no-builtin-prices]          no price table in the box: only --prices (or no cost is computed)
  [--mask <json file>]           a mask policy: private data is replaced in every span and score before it is
                                 stored (README: Masking). One policy for all tenants. `mask-test` tries one
  [--pieces on|off]              keep a repeated piece of a long text once (a pointer), in every store. Default:
                                 on. off: new texts are stored whole. A store opens with either value
  [--pack-after 7d]              the tight pack: the texts of a trace go into a pack file when each of its spans
                                 started longer ago than this (s, m, h or d), in every store. Much less disk for
                                 old runs; every query answers as before, a text search in old runs is slower.
                                 Default: off, no pack is made. Off again: the packs that a store has stay
                                 readable. GET /v1/storage shows the packs. Not with
                                 --read-only. More: https://docs.magpiedb.com/operations/tight-pack
  [--pack-scan-mb 2048]          the most packed text that one text search may open, in MiB of plain text. A
                                 search over it gets 400 and the ways out, never a part of the answer. Not with
                                 --read-only, which has the default
  [--store-block-kb 1024]        the stored spans are packed in blocks of about this size (4 to 16384), in every
                                 store. Smaller, such as 256: spans and previews are read faster, more disk. For
                                 new files only; a store opens with any value
  [--upgrade auto|never]         a store that an older release of Magpie wrote (an older file format): never
                                 (default): the server does not start on it (with --tenants-dir: that tenant
                                 answers 503) and names the command `magpie-server upgrade`. auto: the server
                                 upgrades it in place at the start (with --tenants-dir: at the first request of
                                 the tenant, one tenant at a time). The ports are open meanwhile: requests get
                                 503, and GET /healthz says how far it is. With --s3 the new files then go up. With
                                 auto NO old copy is kept: there is no undo, and the older release refuses the
                                 store from then on. Make your own copy first
  [--min-free-mb N]              the free space that every store keeps on its volume: under it, new spans and
                                 scores are refused (503 DISK_FULL) while queries, deletes, drops and the purge
                                 go on, and /healthz is 503. Default: 5% of the volume, at least 16, at most
                                 1024. 0: off
                                 (README: A full disk)
  [--max-body-bytes 67108864]    largest request body, before and after gzip decoding (64 MiB, the OTLP spec's
                                 default: an SDK's full batch of 512 spans of 50 KB is about 26 MB)
  [--header-timeout 30s]         HTTP: the headers of a request must arrive in this time; an idle keep-alive
                                 connection is closed after it (ms, s, m, h or d)
  [--body-timeout 60s]           a request body must arrive in this time after its headers (OTLP over HTTP: 503
                                 with Retry-After; other routes: 408; gRPC: the whole export, DEADLINE_EXCEEDED)
  [--max-connections 1024]       connections at a time, on each port; the next one waits until one closes
  [--grpc-max-connection-age 10m]  a gRPC connection is asked to close (GOAWAY) after this time; the requests in
                                 progress end, clients open a new one (a gRPC connection must send its first
                                 request within --header-timeout)
  [--allowed-host <name>]        answer requests sent to this host name too (Host, gRPC :authority); again for
                                 more. With no keys on a loopback address the server answers only to localhost and
                                 IP addresses; with no keys this flag turns that check on for any address. With
                                 keys there is no check (README: Host names)
  [--cors-origin <origin>]       a browser app on this origin (https://dashboard.example.com, exact: scheme, host,
                                 port) may call the HTTP API (CORS); again for more. Not *. Needs --auth keys
                                 (README: CORS)
  [--cors-allow-no-keys]         --cors-origin on a server with no keys: those origins may only read
  [--ingest-memory-mb 512]       what the decodes of the writes in flight may take at once; a request that
                                 alone would take more: 413 / RESOURCE_EXHAUSTED (README: Limits)
  [--why-memory-mb N]            what one question of POST /v1/traces/why may take in memory; one that
                                 needs more answers on a sample of the runs. Default: a quarter of the memory of
                                 the container or the machine, at most 960
  [--max-list-items 10000]       most items of one list of a request (OTLP attributes, events, links, values; a
                                 JSON array of the query API); more: 413 / RESOURCE_EXHAUSTED before the decode
  [--max-spans-per-request 100000]  OTLP: most spans in one request (more: 413 / RESOURCE_EXHAUSTED)
  [--max-mapped-bytes <2 x --max-body-bytes>]  OTLP: most bytes of one request's spans with the copies of their
                                 resource and scope (README: Limits); more: 413 / RESOURCE_EXHAUSTED
  [--s3 s3://bucket/prefix]      with --dir: the store is also kept in a bucket (README: S3). Each commit is
                                 uploaded; an empty --dir starts from the bucket. Keys and region: the usual
                                 AWS_ variables. Not with --tenants-dir
  [--s3-endpoint <url>]          another S3 service (MinIO); default: AWS_ENDPOINT_URL if set, or else AWS
  [--s3-ack disk|bucket]         when a write is answered. disk (default): when it is on the local disk; a lost
                                 disk takes the writes since the last upload with it. bucket: when it is in the
                                 bucket; a lost disk takes no answered write, and each write waits for a request
                                 to the bucket (README: S3)
  [--s3-no-lifecycle-rule]       with --s3-ack bucket: you say that no lifecycle rule of the bucket deletes or
                                 moves objects under <prefix>/cluster/, for keys that may not read the rules
  [--s3-upload-interval 10s]     at most one upload per this time (ms, s, m, h or d): what is lost when the
                                 writer's disk is lost (not with --s3-ack bucket)
  [--s3-lease 60s]               a new writer does not start while the bucket's newest manifest is younger
  [--s3-take-over]               start although another writer may hold the store; that writer then stops
                                 accepting writes
  [--s3-gc-grace 30m]            an object that the store no longer needs is deleted after this time
  [--s3-gc-interval 10m]         how often old objects are deleted
  [--read-only --cache-dir <directory>]  with --s3 and no --dir: answer queries from the bucket; refuse writes
  [--cache-mb 1024]              read-only: the most megabytes in --cache-dir; the block used longest ago goes
  [--cache-block-kb 256]         read-only: the bucket is read in blocks of this size
  [--copy-dir <directory>]       read-only: also keep a full copy of the store in this folder. The server answers
                                 from the bucket at once and fills the copy meanwhile; then every question runs
                                 on the local disk. Needs room for the whole store, and more during a merge
  [--s3-refresh 5s]              read-only: how often the newest manifest is looked for. At most half of the
                                 writer's --s3-gc-grace: with more, the server does not start
   or: magpie-server demo [--dir <store directory>] [the flags of the server]
                                 writes sample agent runs (made-up text) into a store of their own and starts the
                                 server on it: open the viewer address it prints first. Default store: the folder
                                 demo next to the default one above (magpie/demo). A second run replaces the samples
                                 and keeps anything else in the store. Ports 4318 and 4317 in use: free ports
   or: magpie-server keygen --rights read|write|read,write --keys-file <file> [--tenant default]
         [--expires 2027-01-31]
                                 makes an API key, adds its line to the key file (a new file is for its owner only)
                                 and prints the key once (stdout). The file is the one of --auth keys --keys-file;
                                 a running server reads it again within 2 s. With no --keys-file: prints the line
                                 for the key file (stdout) and the key (stderr)
   or: magpie-server import --dir <store directory> | --tenants-dir <directory> --tenant <id>
         --format magpie|otlp|langsmith <file>...
                                 loads old traces from files, in time order, whatever the order in the files. The
                                 server must not run on the same store. `-` is the standard input; a `.gz` file is
                                 read as gzip. Safe to run again: a span replaces the stored span with its ids
         [--memory-mb <n>]       memory limit of the import (at least 64; default: a quarter of the memory of the
                                 machine or its container, from 1024 to 2048). More memory: more threads, faster
         [--max-list-items 10000]  most items of one list of an OTLP line (as the server's)
         [--temp-dir <dir>]      where the temporary files go (about the size of the input; default: next to the
                                 store directory)
         [--strict]              stop at the first bad line (default: skip it and report it at the end)
         [--durability none|os|disk]  default none: after a crash, run the import again
         [--prices <json file>]  the price table of the server, so a span with tokens and no cost gets the cost
                                 that live ingest gives it (over the table in the box, as the server)
         [--no-builtin-prices]   no price table in the box, as the server's flag
         [--mask <json file>]    the mask policy of the server, so old traces are masked as live ingest masks them
         [--pieces on|off]       keep a repeated piece of a long text once (a pointer), as the server's --pieces
                                 (default: on)
         [--store-block-kb 1024]  the size of the blocks of the stored spans, as the server's flag
   or: magpie-server backup [--dir <store directory> | --tenants-dir <directory> [--tenant <id>]] --to <new folder>
                                 copies a store while the server runs on it and takes writes: the last commit, into
                                 a new folder that opens as a store. Reads the folder (no API key); changes nothing
                                 in it. `magpie-server backup --help`: every flag
   or: magpie-server contract (check|verify) --file <path> (--dir <store> | --url <origin>)
                                 PASS, FAIL or UNKNOWN of a JSON contract on the traces. `magpie-server contract --help`
   or: magpie-server query [--url http://127.0.0.1:4318] [--from 24h] '<search>'
                                 prints the traces of a running server that match a search in the syntax of the
                                 web viewer (refund model:<m> is:error). `magpie-server query --help`: every flag
   or: magpie-server upgrade [--check | --finalize | --undo] (--dir <store directory> | --tenants-dir <directory>)
                                 the upgrade in place of a store that an older release wrote: what it takes
                                 (--check), the upgrade, the removal of the old copy (--finalize), the way back
                                 (--undo). `magpie-server upgrade --help`: every flag
   or: magpie-server --version   the build and the store format it reads
   or: magpie-server mask-test --mask <json file>
                                 reads a text on the standard input and prints it masked (stdout) and the count of
                                 matches per rule (stderr, JSON). Stores nothing
   or: magpie-server doctor [--url http://127.0.0.1:4318] [--json]
                                 checks a running server: it answers, the API key, the version, and ONE test span
                                 sent over OTLP/HTTP and found again. `magpie-server doctor --help`: every flag
   or: magpie-server setup [--dir .] [--json]
                                 prints how the app in a folder sends its traces (by its language and agent
                                 framework); writes no file. `magpie-server setup --help`: every flag
   or: magpie-server mcp configure [--client all|claude-code|codex|cursor] [--key-env NAME] [--print]
                                 connects a coding agent to this server's MCP: writes the agent's config file.
                                 `magpie-server mcp --help`: every flag
   or: magpie-server mcp login-code --tenant <id> | logins | revoke ... --logins-file <path>
                                 the MCP browser login: a one-time login code, the list of logins, take them back";

const DOCTOR_USAGE: &str = "usage: magpie-server doctor [--url http://127.0.0.1:4318] [--json]
Checks a running server in five steps: server (it answers, and its store does not refuse writes), auth (does it
need an API key, and does it take this one), version (the same build as this one), send (ONE test span over
OTLP/HTTP with protobuf) and query (the span is found by a word of its input). It changes nothing but that one test
span; the output says how to delete it.
  [--url <address>]         the OTLP/HTTP address of the server (default http://127.0.0.1:4318; a path /v1/traces
                            is taken off)
  [--key-file <file>]       a file with the API key (rights read,write). Or the variable MAGPIE_KEY. There is no
                            --key: a key on the command line is seen in `ps` and kept in the shell's history
  [--read-key-file <file>]  a key with the read right for the steps that read, when the key above has only write.
                            Or MAGPIE_READ_KEY
  [--tenant <id>]           sends x-magpie-tenant: for a server with --tenants-dir --auth trusted-header
  [--ca <pem file>]         TLS: trust only this CA, the one that signed the server's certificate (as
                            OTEL_EXPORTER_OTLP_CERTIFICATE). Default: the system's roots (Debian/Ubuntu: the package
                            ca-certificates; an http:// URL needs none)
  [--wait 10s]              how long the query looks for the test span (ms, s or m)
  [--json]                  one JSON object on stdout: {ok, url, doctorVersion, server, checks: [{name, status,
                            message, fix}], testSpan: {traceId, spanId, word, service, delete} or null}. The checks
                            are always the five above, in that order; status is pass, fail or skip
Exit code: 0 every check passed; 1 a check failed (each failed check has a fix); 2 wrong flags.";

const SETUP_USAGE: &str = "usage: magpie-server setup [--dir .] [--json]
Prints how an app sends its traces to Magpie. It reads package.json, pyproject.toml, requirements.txt and Cargo.toml
in the folder, finds the language and the agent framework (OpenAI Agents SDK, LangChain and LangGraph, LlamaIndex, Vercel
AI SDK, Mastra) or, with no framework, the model SDK it calls (OpenAI, Anthropic), and prints the install line, the
environment variables and the code from the docs, and whether that setup was tested. Another project: the plain
OpenTelemetry setup. It writes no file and connects to nothing.
  [--dir <folder>]    the folder of the app (default: the current folder); its sub-folders are not read
  [--url <address>]   the OTLP/HTTP address of the server, put into the setup (default http://127.0.0.1:4318)
  [--auth keys]       the server has API keys (--auth keys): the setup sends a key (OTEL_EXPORTER_OTLP_HEADERS)
  [--json]            one JSON object on stdout: {dir, url, files: [{file, language, problem}], frameworks:
                      [{framework, package, versionSpec, file}], setups: [{id, title, language, tested, testedNote,
                      install, env: [{name, value}], code, codeLanguage, notes, source, docs}], notes, check}
Exit code: 0 printed; 2 wrong flags, or --dir is not a folder.";

/// How often the key file is read again.
const KEYS_RELOAD: Duration = Duration::from_secs(2);
/// How often the spans with no price are told (pricing.rs).
const PRICES_REPORT: Duration = Duration::from_secs(60);
/// How often a running server looks at the dates of its TLS certificate.
const CERT_CHECK: Duration = Duration::from_secs(3600);
/// Retention: how often the stores of tenants with no requests are opened, so they drop their old spans too.
const RETENTION_VISIT: Duration = Duration::from_secs(3600);

enum AuthMode {
    None,
    Keys,
    TrustedHeader,
}

struct Args {
    dir: PathBuf,
    /// `--dir` was left out: `dir` is the default store (D374), whose data folder `main` makes (D416).
    default_dir: bool,
    /// One store per tenant in this folder, instead of `dir`.
    tenants: bool,
    max_open: usize,
    idle: Duration,
    http: SocketAddr,
    grpc: SocketAddr,
    /// `--metrics-addr`: `/metrics` alone, with no key (`metrics::router`).
    metrics: Option<SocketAddr>,
    durability: Durability,
    /// Keep spans this long (`Options::retention`), in every store. None: keep everything.
    retention: Option<Duration>,
    /// `--tenant-settings`: a retention per tenant (`tenant_settings.rs`).
    tenant_settings: Option<PathBuf>,
    /// A price table file over the table in the box (`pricing.rs`).
    prices: Option<PathBuf>,
    /// `--no-builtin-prices`.
    no_builtin_prices: bool,
    /// A mask policy file (`Options::mask`), for every store.
    mask: Option<PathBuf>,
    /// `Options::pieces`, for every store.
    pieces: bool,
    /// `--pack-after`: `Options::pack_after`, for every store. None: no pack is made.
    pack_after: Option<Duration>,
    /// `--pack-scan-mb` in bytes: `Options::pack_scan_bytes`, for every store. None: the default of the engine.
    pack_scan: Option<u64>,
    /// `--store-block-kb`: `Options::docstore_block_bytes`, for every store. None: the default of the engine.
    store_block: Option<usize>,
    /// `--upgrade auto`: a store of an older format is upgraded in place by the server (`Options::upgrade`).
    upgrade: magpiedb::Upgrade,
    /// `--min-free-mb` in bytes (`Options::min_free_bytes`). None: the default of the store.
    min_free: Option<u64>,
    max_body: usize,
    /// `--max-spans-per-request` and `--max-mapped-bytes` (None: `MAPPED_PER_BODY` times `max_body`).
    max_spans: u64,
    max_mapped: Option<u64>,
    /// `--allowed-host`: more host names; also turns the host check on for any address (D266).
    allowed_hosts: Vec<String>,
    /// `--max-list-items` (D271).
    max_list: u64,
    /// `--ingest-memory-mb` in bytes (D269).
    ingest_memory: u64,
    /// `--why-memory-mb` in bytes.
    why_memory: Option<u64>,
    /// Slow and idle clients (D264, `serve.rs`).
    header_timeout: Duration,
    body_timeout: Duration,
    max_connections: usize,
    grpc_max_age: Duration,
    auth: AuthMode,
    keys_file: Option<PathBuf>,
    tls: Option<(PathBuf, PathBuf)>,
    /// `s3://bucket/prefix`: the store is in a bucket too (a writer), or only there (`read_only`).
    s3: Option<String>,
    s3_endpoint: Option<String>,
    writer: magpie_s3::WriterOptions,
    read_only: bool,
    cache_dir: Option<PathBuf>,
    /// `--copy-dir`: a read-only server keeps a full copy here. None: no copy.
    copy_dir: Option<PathBuf>,
    cache: magpie_s3::ReaderOptions,
    refresh: Duration,
    /// Serve the web viewer at `/` (`--no-ui`: no).
    ui: bool,
    /// Serve MCP at `POST /mcp` (`--no-mcp`: no).
    mcp: bool,
    /// `--cors-origin`: browser apps on these origins may call the API (`cors.rs`, D420).
    cors_origins: Vec<String>,
    /// `--cors-allow-no-keys`: `--cors-origin` with no keys, read-only (D422).
    cors_no_keys: bool,
    /// `--public-url`: the MCP browser login (`oauth.rs`), checked by `oauth::public_url`.
    public_url: Option<String>,
    /// `--logins-file`: None, next to the key file.
    logins_file: Option<PathBuf>,
    /// `--trusted-proxy`: the peers whose forwarding headers name the caller of the MCP login (`oauth_caller.rs`).
    trusted_proxies: Vec<magpie_server::oauth::TrustedProxy>,
}

/// What `--http-addr` and `--grpc-addr` take (a host name is not looked up).
const ADDR: &str = "must be an IP address and a port, such as 127.0.0.1:4318 or 0.0.0.0:4318 (not a host name)";

/// Flags that take no value.
const SWITCHES: [&str; 7] = ["--read-only", "--s3-take-over", "--s3-no-lifecycle-rule", "--no-ui", "--no-mcp", "--no-builtin-prices", "--cors-allow-no-keys"];

/// The time span of an S3 flag: as `--retention`, and also milliseconds (`500ms`).
fn span(s: &str) -> Result<Duration, String> {
    match s.strip_suffix("ms") {
        Some(n) => n.parse().ok().filter(|n| *n > 0).map(Duration::from_millis).ok_or_else(|| format!("{s:?} is not a time span: a whole number above 0 and ms, s, m, h or d")),
        None => magpie_server::duration(s),
    }
}

/// `(flag, value)` pairs, from `--flag value` or `--flag=value`. `-h`/`--help` prints the usage and exits;
/// `-V`/`--version` the version.
fn flags(args: impl Iterator<Item = String>) -> Result<Vec<(String, String)>, String> {
    flags_of(args, &SWITCHES, USAGE)
}

/// As `flags`, with the flags that take no value and the usage of a subcommand.
fn flags_of(args: impl Iterator<Item = String>, switches: &[&str], usage: &str) -> Result<Vec<(String, String)>, String> {
    let mut it = args.peekable();
    let mut out = Vec::new();
    while let Some(arg) = it.next() {
        if arg == "-h" || arg == "--help" || arg == "help" && out.is_empty() {
            println!("{usage}");
            std::process::exit(0);
        }
        if arg == "-V" || arg == "--version" {
            println!("{}", version());
            std::process::exit(0);
        }
        out.push(match arg.split_once('=') {
            Some((f, v)) => (f.to_owned(), v.to_owned()),
            None if arg == "--pieces" => (arg, magpie_server::pieces_word(&mut it)),
            None if switches.contains(&arg.as_str()) => (arg, "true".to_owned()),
            // A word that is no command: `docker run <image> sh`, `magpie-server start`.
            None if !arg.starts_with('-') => return Err(format!("{arg:?} is no command and no flag")),
            None => {
                let v = it.next().ok_or_else(|| format!("{arg} needs a value"))?;
                (arg, v)
            }
        });
    }
    Ok(out)
}

/// `magpie-server keygen`: the key file line on stdout (so `>> keys.jsonl` appends it), the key on stderr. With
/// `--keys-file`: the line goes into that file and the key alone on stdout (D590).
fn keygen(args: impl Iterator<Item = String>) -> Result<(), String> {
    let (mut tenant, mut rights, mut expires, mut file) = (DEFAULT_TENANT.to_string(), None, None, None);
    for (flag, value) in flags(args)? {
        match flag.as_str() {
            "--tenant" => tenant = value,
            "--rights" => rights = Some(value),
            "--expires" => expires = Some(value), // ANU-104: the key is refused from then on
            "--keys-file" => file = Some(PathBuf::from(value)),
            _ => return Err(format!("keygen: unknown flag {flag}")),
        }
    }
    let rights = rights.ok_or("keygen: --rights is required: read, write or read,write")?;
    let (key, line) = auth::new_key_until(&tenant, &rights, expires.as_deref())?;
    if let Some(file) = file {
        if is_stdout(&file) {
            return Err(format!("keygen: --keys-file adds the line to {0} itself, and the key goes to stdout: leave out `>> {0}`", file.display()));
        }
        if let Err(e) = auth::add_line(&file, &line) {
            eprintln!("magpie-server: keygen: {e}. No key was made.");
            std::process::exit(1);
        }
        println!("{key}");
        eprintln!("magpie-server: keep this key, it is shown only now. Apps send it as \"Authorization: Bearer <key>\" to a server with --auth keys --keys-file {} (a running one takes it within 2 s).", file.display());
        return Ok(());
    }
    println!("{line}");
    eprintln!("magpie-server: a new API key of tenant {tenant:?} ({rights}). It is shown only now; the key file holds its hash:\n{key}");
    Ok(())
}

/// Whether stdout goes into `file` (`keygen --keys-file f >> f`, the habit from before the flag): the key itself
/// would then stand in the key file.
fn is_stdout(file: &std::path::Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::{fd::AsFd, unix::fs::MetadataExt};
        let out = std::io::stdout().as_fd().try_clone_to_owned().and_then(|fd| std::fs::File::from(fd).metadata());
        matches!((std::fs::metadata(file), out), (Ok(a), Ok(b)) if (a.dev(), a.ino()) == (b.dev(), b.ino()))
    }
    #[cfg(not(unix))]
    {
        let _ = file;
        false
    }
}

fn durability(value: &str) -> Result<Durability, String> {
    match value {
        "none" => Ok(Durability::None),
        "os" => Ok(Durability::Os),
        "disk" => Ok(Durability::Disk),
        _ => Err(format!("--durability {value:?}: must be none, os or disk")),
    }
}

struct ImportArgs {
    dir: PathBuf,
    temp: PathBuf,
    format: import::Format,
    memory: usize,
    strict: bool,
    durability: Durability,
    prices: Option<PathBuf>,
    no_builtin_prices: bool,
    mask: Option<PathBuf>,
    pieces: bool,
    /// `--store-block-kb`, as the server's.
    store_block: Option<usize>,
    /// `--max-list-items` (D271).
    max_list: u64,
    files: Vec<String>,
}

/// The value of `--store-block-kb`, in bytes. The engine takes any number; under 4 KB or over 16 MB is a typing error.
fn store_block(value: &str) -> Result<usize, &'static str> {
    value.parse::<usize>().ok().filter(|k| (4..=16_384).contains(k)).map(|k| k << 10).ok_or("a whole number of kilobytes, from 4 to 16384")
}

/// `opts` with the block size of `--store-block-kb`, if it was given.
fn with_store_block(opts: Options, block: Option<usize>) -> Options {
    Options { docstore_block_bytes: block.unwrap_or(opts.docstore_block_bytes), ..opts }
}

fn import_args(args: impl Iterator<Item = String>) -> Result<ImportArgs, String> {
    let mut it = args.peekable();
    let (mut dir, mut tenants_dir, mut tenant, mut format, mut temp, mut prices, mut mask) = (None, None, None, None, None, None, None);
    let mut max_list = magpie_server::MAX_LIST_ITEMS;
    let (mut memory, mut strict, mut pieces, mut dur, mut files) = (None, false, Options::default().pieces, Durability::None, Vec::new());
    let mut no_builtin_prices = false;
    let mut block = None;
    while let Some(arg) = it.next() {
        if arg == "-h" || arg == "--help" {
            println!("{USAGE}");
            std::process::exit(0);
        }
        if arg == "--strict" {
            strict = true;
            continue;
        }
        if arg == "--no-builtin-prices" {
            no_builtin_prices = true;
            continue;
        }
        if !arg.starts_with("--") {
            files.push(arg); // also `-`
            continue;
        }
        let (flag, value) = match arg.split_once('=') {
            Some((f, v)) => (f.to_owned(), v.to_owned()),
            None if arg == "--pieces" => {
                // Before the switch had a value, the word after it was a file. One is never left out with no error.
                if let Some(w) = it.peek().filter(|w| ["on", "off"].contains(&w.as_str()) && std::fs::metadata(w).is_ok_and(|m| !m.is_dir())) {
                    return Err(format!("import: --pieces {w}: this folder has a file named {w:?}. Write --pieces={w} for the value, or --pieces=on ./{w} for the file"));
                }
                (arg, magpie_server::pieces_word(&mut it))
            }
            None => {
                let v = it.next().ok_or_else(|| format!("{arg} needs a value"))?;
                (arg, v)
            }
        };
        let bad = |e: &dyn std::fmt::Display| format!("{flag} {value:?}: {e}");
        match flag.as_str() {
            "--dir" => dir = Some(PathBuf::from(&value)),
            "--tenants-dir" => tenants_dir = Some(PathBuf::from(&value)),
            "--tenant" => tenant = Some(value),
            "--format" => format = Some(value.parse::<import::Format>().map_err(|e| bad(&e))?),
            "--memory-mb" => memory = Some(value.parse::<usize>().ok().filter(|m| *m >= 64).ok_or_else(|| bad(&"a whole number, at least 64"))? << 20),
            "--max-list-items" => max_list = value.parse().ok().filter(|n| *n > 0).ok_or_else(|| bad(&"a whole number above 0"))?,
            "--temp-dir" => temp = Some(PathBuf::from(&value)),
            "--durability" => dur = durability(&value)?,
            "--prices" => prices = Some(PathBuf::from(&value)),
            "--mask" => mask = Some(PathBuf::from(&value)),
            "--pieces" => pieces = magpie_server::pieces(&value).map_err(|e| bad(&e))?,
            "--store-block-kb" => block = Some(store_block(&value).map_err(|e| bad(&e))?),
            _ => return Err(format!("import: unknown flag {flag}")),
        }
    }
    let dir = match (dir, tenants_dir, tenant) {
        (Some(d), None, None) => d,
        (None, Some(d), Some(id)) => {
            magpie_server::tenants::check_id(&id)?;
            d.join(id)
        }
        _ => return Err("import: give --dir <store directory>, or --tenants-dir <directory> with --tenant <id>".into()),
    };
    if files.is_empty() {
        return Err("import: give at least one file (or - for the standard input)".into());
    }
    // The temporary folder: `<store name>.import-tmp`, next to the store or in --temp-dir. A name with a dot is
    // never a tenant id, so the server does not take it for a tenant's store.
    let name = dir.file_name().map_or_else(|| "store".into(), |n| n.to_string_lossy().into_owned());
    let base = temp.unwrap_or_else(|| dir.parent().filter(|p| !p.as_os_str().is_empty()).map_or_else(|| PathBuf::from("."), PathBuf::from));
    Ok(ImportArgs {
        temp: base.join(format!("{name}.import-tmp")),
        dir,
        format: format.ok_or("import: --format is required: magpie, otlp or langsmith")?,
        memory: memory.unwrap_or_else(import::default_memory),
        strict,
        durability: dur,
        prices,
        no_builtin_prices,
        mask,
        pieces,
        store_block: block,
        max_list,
        files,
    })
}

/// `magpie-server mask-test`: the standard input as one text, masked as the `input` of a span would be. The masked
/// text goes to stdout, the counts per rule to stderr (one line of JSON). Nothing is stored.
fn mask_test(args: impl Iterator<Item = String>) -> Result<(), String> {
    let mut file = None;
    for (flag, value) in flags(args)? {
        match flag.as_str() {
            "--mask" => file = Some(PathBuf::from(value)),
            _ => return Err(format!("mask-test: unknown flag {flag}")),
        }
    }
    let policy = magpie_server::mask(&file.ok_or("mask-test: --mask <json file> is required")?)?;
    let mask = magpiedb::Mask::new(&policy).map_err(|e| e.to_string())?;
    let text = std::io::read_to_string(std::io::stdin()).map_err(|e| format!("mask-test: the standard input: {e}"))?;
    print!("{}", mask.text(&text));
    eprintln!("{}", serde_json::to_string(&mask.counts()).expect("counts"));
    Ok(())
}

/// `magpie-server doctor`: the options, and `--json`.
fn doctor_args(args: impl Iterator<Item = String>) -> Result<(doctor::Options, bool), String> {
    let mut o = doctor::Options { url: doctor::DEFAULT_URL.into(), key: None, read_key: None, tenant: None, ca: None, wait: Duration::from_secs(10) };
    let (mut json, mut key_file, mut read_key_file) = (false, None, None);
    for (flag, value) in flags_of(args, &["--json"], DOCTOR_USAGE)? {
        let bad = |e: &dyn std::fmt::Display| format!("doctor: {flag} {value:?}: {e}");
        match flag.as_str() {
            "--url" => o.url = doctor::url(&value).map_err(|e| format!("doctor: {e}"))?,
            "--key-file" => key_file = Some(PathBuf::from(&value)),
            "--read-key-file" => read_key_file = Some(PathBuf::from(&value)),
            "--tenant" => {
                magpie_server::tenants::check_id(&value).map_err(|e| bad(&e))?;
                o.tenant = Some(value);
            }
            "--ca" => o.ca = Some(PathBuf::from(&value)),
            "--wait" => o.wait = span(&value).map_err(|e| bad(&e))?,
            "--json" => json = value == "true",
            "--key" | "--read-key" => {
                return Err(format!(
                    "doctor: there is no {flag}: a key on the command line is seen in `ps` and kept in the shell's history. Set MAGPIE_KEY (MAGPIE_READ_KEY), or give --key-file <file> (--read-key-file)"
                ))
            }
            _ => return Err(format!("doctor: unknown flag {flag}")),
        }
    }
    o.key = doctor::key(key_file.as_deref(), "MAGPIE_KEY").map_err(|e| format!("doctor: --key-file {e}"))?;
    o.read_key = doctor::key(read_key_file.as_deref(), "MAGPIE_READ_KEY").map_err(|e| format!("doctor: --read-key-file {e}"))?;
    Ok((o, json))
}

/// `magpie-server doctor`: the report on stdout. Exit 0: every check passed; 1: one failed; 2: wrong flags.
async fn doctor_cmd(o: doctor::Options, json: bool) -> ExitCode {
    match doctor::run(&o).await {
        Ok(r) => {
            if json {
                println!("{}", serde_json::to_string_pretty(&r).expect("report"));
            } else {
                print!("{}", doctor::human(&r));
            }
            if r.ok {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        Err(e) => {
            eprintln!("magpie-server: doctor: {e}\nRun `magpie-server doctor --help` for every flag.");
            ExitCode::from(2)
        }
    }
}

/// `magpie-server setup`: the options, and `--json`.
fn setup_args(args: impl Iterator<Item = String>) -> Result<(setup::Options, bool), String> {
    let mut o = setup::Options { dir: PathBuf::from("."), url: doctor::DEFAULT_URL.into(), keys: false };
    let mut json = false;
    for (flag, value) in flags_of(args, &["--json"], SETUP_USAGE)? {
        match flag.as_str() {
            "--dir" => o.dir = PathBuf::from(&value),
            "--url" => o.url = doctor::url(&value).map_err(|e| format!("setup: {e}"))?,
            "--auth" if value == "keys" => o.keys = true,
            "--auth" => return Err(format!("setup: --auth {value:?}: must be keys (a server with --auth keys)")),
            "--json" => json = value == "true",
            _ => return Err(format!("setup: unknown flag {flag}")),
        }
    }
    Ok((o, json))
}

/// `magpie-server import`: progress on stderr, one line of JSON on stdout at the end, then one line for a person on
/// stderr (D592). Exit 0: done (lines that
/// were skipped are in the JSON); 1: failed, or nothing could be imported; 130: stopped by a signal.
async fn import_cmd(a: ImportArgs) -> ExitCode {
    let fail = |m: String| {
        eprintln!("magpie-server import: {m}");
        ExitCode::FAILURE
    };
    let mut inputs = Vec::new();
    for f in &a.files {
        match import::Input::open(f) {
            Ok(i) => inputs.push(i),
            Err(e) => return fail(format!("cannot open {f}: {e}")),
        }
    }
    // The spans are priced as live ingest prices them, before the store (pricing.rs): the store gets no table.
    match magpie_server::pricing::Book::open(a.prices.clone(), !a.no_builtin_prices) {
        Ok(b) => magpie_server::pricing::install(Arc::new(b)),
        Err(e) => return fail(e),
    }
    let prices = None;
    let mask = match a.mask.as_deref().map(magpie_server::mask).transpose() {
        Ok(m) => m,
        Err(e) => return fail(e),
    };
    if let Some(why) = lacks_writes(&a.dir) {
        return fail(why);
    }
    // The store first: a second writer on the directory (a running server) is refused here, before any work.
    let opts = with_store_block(Options { prices, mask, pieces: a.pieces, ..import::store_options(a.memory, a.durability) }, a.store_block);
    let store = match Store::open(&a.dir, opts) {
        Ok(s) => s,
        Err(e) => {
            // The hint about a server only when a writer holds the store (user review F8: it came after every
            // reason, with two dots).
            let e = e.to_string();
            let held = e.contains("another writer has this store open");
            let hint = if held { " A server on the same store must be stopped for an import." } else { "" };
            return fail(format!("cannot open store {}: {}.{hint}", a.dir.display(), e.trim_end_matches('.')));
        }
    };
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let mut opts = import::Options::new(a.format, a.memory, &a.temp);
    (opts.strict, opts.stop, opts.max_list_items) = (a.strict, Some(stop.clone()), a.max_list);
    if let Some(n) = std::env::var("MAGPIE_IMPORT_ABORT_AFTER_SPANS").ok().and_then(|v| v.parse().ok()) {
        import::testing::ABORT_AFTER_SPANS.store(n, std::sync::atomic::Ordering::Relaxed); // for the restart test
    }
    let started = std::time::Instant::now();
    eprintln!("magpie-server import: store {}, {} in it; format {}; temporary files in {}", a.dir.display(), count(store.span_count(), "span"), a.format.name(), a.temp.display());
    let work = tokio::task::spawn_blocking(move || {
        let mut last = std::time::Instant::now();
        let mut pass = 0;
        let mut show = |p: &import::Progress| {
            // One line per second, and the first and last of each pass.
            let end = (p.pass == 1 && p.total_bytes == Some(p.bytes)) || (p.pass == 2 && p.spans + p.scores == p.total);
            if p.pass == pass && !end && last.elapsed() < Duration::from_secs(1) {
                return;
            }
            (last, pass) = (std::time::Instant::now(), p.pass);
            if p.pass == 1 {
                let of = p.total_bytes.map_or(String::new(), |t| format!(" of {}", size(t)));
                eprintln!("magpie-server import: pass 1 (read): {}, {}{of}, {}, {}, {} skipped", count(p.lines, "line"), size(p.bytes), count(p.spans, "span"), count(p.scores, "score"), count(p.skipped_lines, "line"));
            } else {
                let upto = p.written_before.map_or(String::new(), |t| format!(", every span before {}", import::iso(t)));
                eprintln!("magpie-server import: pass 2 (write): {} of {} spans and scores written{upto}", commas(p.spans + p.scores), commas(p.total));
            }
        };
        let res = import::import(&store, inputs, &opts, &mut show);
        // Close in every case: what was written is committed, and an import that is run again replaces it.
        let counts = (store.span_count(), store.trace_count());
        (res, counts, store.close())
    });
    tokio::pin!(work);
    let mut signal = StopSignal::listen();
    let (res, counts, closed) = tokio::select! {
        r = &mut work => r.expect("import"),
        _ = signal.wait() => {
            stop.store(true, std::sync::atomic::Ordering::Relaxed);
            eprintln!("magpie-server import: stopping (the temporary files are removed; run the import again to finish it)");
            work.await.expect("import")
        }
    };
    if let Err(e) = closed {
        return fail(format!("closing the store failed: {e}"));
    }
    match res {
        Ok(report) => {
            let mut out = serde_json::to_value(&report).expect("report");
            out["spansInStore"] = counts.0.into();
            out["tracesInStore"] = counts.1.into();
            let time = started.elapsed();
            out["seconds"] = time.as_secs_f64().into();
            println!("{out}");
            if report.spans + report.scores == 0 && report.skipped_lines + report.refused > 0 {
                return fail(format!("nothing was imported: {} skipped. Is --format {} right? The first reason: {}", count(report.skipped_lines, "line"), report.format, report.first_problems.first().map_or("", |p| &p.reason)));
            }
            eprintln!("magpie-server import: {}", say::imported(&report, counts.0, counts.1, time));
            ExitCode::SUCCESS
        }
        Err(import::Error::Stopped) => {
            eprintln!("magpie-server import: stopped. The store keeps what was written; run the import again to finish it.");
            ExitCode::from(130)
        }
        Err(e) => fail(e.to_string()),
    }
}

/// The flags of the server. `demo`: the flags of `magpie-server demo` (after the word `demo`), whose default store is
/// the demo folder.
fn parse_args(demo: bool) -> Result<Args, String> {
    let mut dir = None;
    let mut a = Args {
        dir: PathBuf::new(),
        default_dir: false,
        tenants: false,
        max_open: 100,
        idle: Duration::from_secs(300),
        http: "127.0.0.1:4318".parse().unwrap(),
        grpc: "127.0.0.1:4317".parse().unwrap(),
        metrics: None,
        durability: Durability::Disk,
        retention: None,
        tenant_settings: None,
        prices: None,
        no_builtin_prices: false,
        mask: None,
        pieces: Options::default().pieces,
        pack_after: None,
        pack_scan: None,
        store_block: None,
        upgrade: magpiedb::Upgrade::Never,
        min_free: None,
        max_body: magpie_server::MAX_BODY,
        max_spans: magpie_server::MAX_SPANS,
        max_mapped: None,
        allowed_hosts: Vec::new(),
        ingest_memory: magpie_server::INGEST_MEMORY,
        why_memory: None,
        max_list: magpie_server::MAX_LIST_ITEMS,
        header_timeout: magpie_server::serve::HEADER_TIMEOUT,
        body_timeout: magpie_server::serve::BODY_TIMEOUT,
        max_connections: magpie_server::serve::MAX_CONNECTIONS,
        grpc_max_age: magpie_server::serve::GRPC_MAX_AGE,
        auth: AuthMode::None,
        keys_file: None,
        tls: None,
        s3: None,
        s3_endpoint: None,
        writer: magpie_s3::WriterOptions::default(),
        read_only: false,
        cache_dir: None,
        copy_dir: None,
        cache: magpie_s3::ReaderOptions::default(),
        refresh: Duration::from_secs(5),
        ui: true,
        mcp: true,
        cors_origins: Vec::new(),
        cors_no_keys: false,
        public_url: None,
        logins_file: None,
        trusted_proxies: Vec::new(),
    };
    let (mut cert, mut key) = (None, None);
    for (flag, value) in flags(std::env::args().skip(if demo { 2 } else { 1 }))? {
        let bad = |e: &dyn std::fmt::Display| format!("{flag} {value:?}: {e}");
        match flag.as_str() {
            "--dir" | "--tenants-dir" if dir.is_some() => return Err("give one of --dir and --tenants-dir".into()),
            "--dir" => dir = Some(PathBuf::from(&value)),
            "--tenants-dir" => {
                dir = Some(PathBuf::from(&value));
                a.tenants = true;
            }
            "--max-open-tenants" => a.max_open = value.parse().map_err(|e| bad(&e))?,
            "--tenant-idle-secs" => a.idle = Duration::from_secs(value.parse().map_err(|e| bad(&e))?),
            "--http-addr" => a.http = value.parse().map_err(|_| bad(&ADDR))?,
            "--grpc-addr" => a.grpc = value.parse().map_err(|_| bad(&ADDR))?,
            "--metrics-addr" => a.metrics = Some(value.parse().map_err(|_| bad(&ADDR))?),
            "--max-body-bytes" => a.max_body = value.parse().map_err(|e| bad(&e))?,
            "--max-spans-per-request" => a.max_spans = value.parse().ok().filter(|n| *n > 0).ok_or_else(|| bad(&"a whole number above 0"))?,
            "--max-list-items" => a.max_list = value.parse().ok().filter(|n| *n > 0).ok_or_else(|| bad(&"a whole number above 0"))?,
            "--ingest-memory-mb" => a.ingest_memory = value.parse::<u64>().ok().filter(|m| *m > 0).ok_or_else(|| bad(&"a whole number above 0"))? << 20,
            "--why-memory-mb" => a.why_memory = Some(value.parse::<u64>().ok().filter(|m| *m > 0).ok_or_else(|| bad(&"a whole number above 0"))? << 20),
            "--allowed-host" => a.allowed_hosts.push(value.trim().trim_end_matches('.').to_ascii_lowercase()),
            "--header-timeout" => a.header_timeout = span(&value).map_err(|e| bad(&e))?,
            "--body-timeout" => a.body_timeout = span(&value).map_err(|e| bad(&e))?,
            "--max-connections" => a.max_connections = value.parse().ok().filter(|n| *n > 0).ok_or_else(|| bad(&"a whole number above 0"))?,
            "--grpc-max-connection-age" => a.grpc_max_age = span(&value).map_err(|e| bad(&e))?,
            "--max-mapped-bytes" => a.max_mapped = Some(value.parse().ok().filter(|n| *n > 0).ok_or_else(|| bad(&"a whole number above 0"))?),
            "--durability" => a.durability = durability(&value)?,
            "--retention" => a.retention = Some(magpie_server::duration(&value).map_err(|e| bad(&e))?),
            "--tenant-settings" => a.tenant_settings = Some(PathBuf::from(&value)),
            "--prices" => a.prices = Some(PathBuf::from(&value)),
            "--mask" => a.mask = Some(PathBuf::from(&value)),
            "--pieces" => a.pieces = magpie_server::pieces(&value).map_err(|e| bad(&e))?,
            "--pack-after" => a.pack_after = Some(magpie_server::duration(&value).map_err(|e| bad(&e))?),
            "--pack-scan-mb" => a.pack_scan = Some(value.parse::<u64>().ok().filter(|n| *n > 0).and_then(|n| n.checked_mul(1 << 20)).ok_or_else(|| bad(&"must be a whole number of MiB above 0"))?),
            "--store-block-kb" => a.store_block = Some(store_block(&value).map_err(|e| bad(&e))?),
            "--upgrade" => {
                a.upgrade = match value.as_str() {
                    "auto" => magpiedb::Upgrade::Auto,
                    "never" => magpiedb::Upgrade::Never,
                    _ => return Err(bad(&"must be auto or never")),
                }
            }
            "--no-builtin-prices" => a.no_builtin_prices = value == "true",
            "--min-free-mb" => a.min_free = Some(value.parse::<u64>().ok().filter(|m| *m < 1 << 40).ok_or_else(|| bad(&"a whole number of megabytes (0: no reserve)"))? << 20),
            "--auth" => {
                a.auth = match value.as_str() {
                    "keys" => AuthMode::Keys,
                    "trusted-header" => AuthMode::TrustedHeader,
                    _ => return Err(bad(&"must be keys or trusted-header")),
                }
            }
            "--keys-file" => a.keys_file = Some(PathBuf::from(&value)),
            "--tls-cert" => cert = Some(PathBuf::from(&value)),
            "--tls-key" => key = Some(PathBuf::from(&value)),
            "--s3" => a.s3 = Some(value),
            "--s3-endpoint" => a.s3_endpoint = Some(value),
            "--s3-upload-interval" => a.writer.upload_interval = span(&value).map_err(|e| bad(&e))?,
            "--s3-lease" => a.writer.lease = span(&value).map_err(|e| bad(&e))?,
            "--s3-take-over" => a.writer.take_over = value == "true",
            "--s3-ack" => {
                a.writer.ack = match value.as_str() {
                    "disk" => magpie_s3::Ack::Disk,
                    "bucket" => magpie_s3::Ack::Bucket,
                    _ => return Err(bad(&"must be disk or bucket")),
                }
            }
            "--s3-no-lifecycle-rule" => a.writer.no_lifecycle_rule = value == "true",
            "--s3-gc-grace" => a.writer.gc_grace = span(&value).map_err(|e| bad(&e))?,
            "--s3-gc-interval" => a.writer.gc_interval = span(&value).map_err(|e| bad(&e))?,
            "--read-only" => a.read_only = value == "true",
            "--cache-dir" => a.cache_dir = Some(PathBuf::from(&value)),
            "--copy-dir" => a.copy_dir = Some(PathBuf::from(&value)),
            "--cache-mb" => a.cache.cache_bytes = value.parse::<u64>().ok().filter(|m| *m > 0).ok_or_else(|| bad(&"a whole number above 0"))? << 20,
            "--cache-block-kb" => a.cache.block_bytes = value.parse::<u64>().ok().filter(|k| *k > 0).ok_or_else(|| bad(&"a whole number above 0"))? << 10,
            "--s3-refresh" => a.refresh = span(&value).map_err(|e| bad(&e))?,
            "--no-ui" => a.ui = value != "true",
            "--no-mcp" => a.mcp = value != "true",
            "--cors-origin" => a.cors_origins.push(magpie_server::cors::origin(&value)?),
            "--cors-allow-no-keys" => a.cors_no_keys = value == "true",
            "--public-url" => a.public_url = Some(magpie_server::oauth::public_url(&value)?),
            "--logins-file" => a.logins_file = Some(PathBuf::from(&value)),
            // The message never quotes the value (`bad` does): it may be a network of the admin's own.
            "--trusted-proxy" => a.trusted_proxies.push(value.parse().map_err(|e: &str| e.to_owned())?),
            _ => return Err(format!("unknown flag {flag}")),
        }
    }
    if a.tenant_settings.is_some() && !a.tenants {
        return Err("--tenant-settings is for --tenants-dir: with one store, --retention is its retention".into());
    }
    if a.upgrade == magpiedb::Upgrade::Auto && a.read_only {
        return Err("--upgrade auto is for the writer: a read-only server changes no store. Upgrade the writer of the bucket, then start this server".into());
    }
    if a.copy_dir.is_some() && !a.read_only {
        return Err("--copy-dir is for --s3 with --read-only: the --dir of a writer is a full copy already".into());
    }
    if a.copy_dir.is_some() && a.copy_dir == a.cache_dir {
        return Err("--copy-dir and --cache-dir must be two folders".into());
    }
    if a.writer.ack == magpie_s3::Ack::Bucket {
        // Refused here is what cannot keep the promise "answered: it is in the bucket".
        if a.tenants {
            return Err("--s3-ack bucket works with one store (--dir) and --s3, not with --tenants-dir: a tenant's store is on the local disk only".into());
        }
        if a.s3.is_none() {
            return Err("--s3-ack bucket needs --s3 <s3://bucket/prefix>: a write is answered when it is in that bucket".into());
        }
        if a.read_only {
            return Err("--s3-ack is for the writer: a read-only server takes no writes".into());
        }
        if a.durability == Durability::None {
            return Err("--s3-ack bucket needs a write log, and --durability none has none: give os or disk".into());
        }
    } else if a.writer.no_lifecycle_rule {
        return Err("--s3-no-lifecycle-rule is for --s3-ack bucket".into());
    }
    match (&a.s3, a.read_only) {
        (None, true) => return Err("--read-only needs --s3 <s3://bucket/prefix>: a read-only server reads its store from a bucket".into()),
        (None, false) if a.cache_dir.is_some() => return Err("--cache-dir is for --s3 with --read-only".into()),
        (Some(_), _) if a.tenants => return Err("--s3 works with one store (--dir), not with --tenants-dir".into()),
        (Some(_), true) if dir.is_some() => return Err("--read-only reads the store from the bucket: give --cache-dir, not --dir".into()),
        (Some(_), true) if a.cache_dir.is_none() => return Err("--read-only needs --cache-dir <directory>".into()),
        (Some(_), true) if a.retention.is_some() => return Err("--retention is for the writer: a read-only server drops nothing".into()),
        (Some(_), true) if a.mask.is_some() => return Err("--mask is for the writer: a read-only server stores nothing".into()),
        (Some(_), true) if a.store_block.is_some() => return Err("--store-block-kb is for the writer: a read-only server writes no store (--cache-block-kb is the size of its reads)".into()),
        (Some(_), false) if a.cache_dir.is_some() => return Err("--cache-dir is for --read-only; a writer keeps its store in --dir".into()),
        (Some(_), true) if a.pack_after.is_some() => return Err("--pack-after is for the writer: a read-only server makes no pack".into()),
        (Some(_), true) if a.pack_scan.is_some() => return Err("--pack-scan-mb is for the writer: a read-only server searches packs with the default limit, 2048".into()),
        // While writes wait for the next upload, no other manifest is made: a longer wait would let the lease end.
        (Some(_), false) if a.writer.upload_interval > a.writer.lease / 2 => return Err("--s3-upload-interval must be at most half of --s3-lease".into()),
        _ => {}
    }
    if a.read_only {
        dir = a.cache_dir.clone();
    }
    a.default_dir = dir.is_none();
    a.dir = match dir {
        Some(d) => d,
        None => default_dir(&a, demo)?,
    };
    if demo && (a.tenants || a.s3.is_some() || !a.ui) {
        return Err("demo: the demo is one store on this machine, with the viewer: leave out --tenants-dir, --s3 and --no-ui".into());
    }
    match (&a.auth, &a.keys_file) {
        (AuthMode::Keys, None) => return Err("--auth keys needs --keys-file <path>".into()),
        (AuthMode::None | AuthMode::TrustedHeader, Some(_)) => return Err("--keys-file needs --auth keys".into()),
        (AuthMode::TrustedHeader, _) if !a.tenants => return Err("--auth trusted-header is for --tenants-dir".into()),
        (AuthMode::None, _) if a.tenants => {
            return Err("--tenants-dir needs --auth: `--auth keys --keys-file <path>` (API keys decide the tenant), or \
                `--auth trusted-header` (x-magpie-tenant is trusted: only behind a proxy that authenticates callers and sets it)"
                .into())
        }
        _ => {}
    }
    // CORS (D422): a page of an allowed origin acts with the key its code sends. With no keys it would act with
    // nothing: refused unless asked for, and then read-only. With a trusted tenant header a page could name any tenant:
    // the proxy that authenticates the callers answers CORS itself.
    match (&a.auth, a.cors_origins.is_empty(), a.cors_no_keys) {
        (_, true, true) => return Err("--cors-allow-no-keys is for --cors-origin".into()),
        (AuthMode::TrustedHeader, false, _) => {
            return Err("--cors-origin does not work with --auth trusted-header: the proxy that authenticates the callers and sets x-magpie-tenant must answer CORS itself".into())
        }
        (AuthMode::None, false, false) => {
            return Err("--cors-origin needs --auth keys: with no keys, a page of that origin could read every trace (and the server would take no key to tell its callers apart). Start with --auth keys --keys-file keys.jsonl, and give the page a key with the read right only. For a server on this computer only, add --cors-allow-no-keys: those origins may then only read".into())
        }
        (AuthMode::Keys, false, true) => return Err("--cors-allow-no-keys is for a server with no keys: this one has --auth keys".into()),
        _ => {}
    }
    // The MCP browser login (D432): it needs keys (a person approves with a read key, or a code that an admin made
    // for a tenant) and MCP. With a trusted tenant header the proxy in front authenticates: it must also do the login.
    match (&a.auth, &a.public_url) {
        (AuthMode::TrustedHeader, Some(_)) => {
            return Err("--public-url (the MCP browser login) does not work with --auth trusted-header: the proxy that authenticates the callers and sets x-magpie-tenant must also log in the MCP clients".into())
        }
        (AuthMode::None, Some(_)) => return Err("--public-url (the MCP browser login) needs --auth keys --keys-file <path>: a person approves an agent with a read key, or with a code of `magpie-server mcp login-code`".into()),
        (_, Some(_)) if !a.mcp => return Err("--public-url is the MCP browser login: it does not work with --no-mcp".into()),
        (_, None) if a.logins_file.is_some() => return Err("--logins-file is for --public-url (the MCP browser login)".into()),
        (_, None) if !a.trusted_proxies.is_empty() => return Err("--trusted-proxy is for --public-url (the MCP browser login)".into()),
        _ => {}
    }
    // On Linux both would be taken, and the second one fails only when it listens (`Ports::open`). A wildcard address
    // has every address of its family.
    let at = [("--http-addr", Some(a.http)), ("--grpc-addr", Some(a.grpc)), ("--metrics-addr", a.metrics)];
    let same = |a: SocketAddr, b: SocketAddr| {
        a.port() != 0 && a.port() == b.port() && (a.ip() == b.ip() || (a.is_ipv4() == b.is_ipv4() && (a.ip().is_unspecified() || b.ip().is_unspecified())))
    };
    for (i, (one, addr)) in at.iter().enumerate() {
        if let Some((other, _)) = at[i + 1..].iter().find(|(_, b)| addr.zip(*b).is_some_and(|(a, b)| same(a, b))) {
            return Err(format!("{one} and {other} need the same port of the same address: give each its own port"));
        }
    }
    a.tls = match (cert, key) {
        (Some(c), Some(k)) => Some((c, k)),
        (None, None) => None,
        _ => return Err("give both --tls-cert and --tls-key".into()),
    };
    Ok(a)
}

/// `--dir` left out (D374): the store in the data folder of the user (`demo::default_store`), or for the demo its
/// own folder next to it. Not with `--s3`: the local copy of a bucket's store is named on purpose.
fn default_dir(a: &Args, demo: bool) -> Result<PathBuf, String> {
    if a.s3.is_some() {
        return Err("--dir is required with --s3 (the local copy of the store)".into());
    }
    let dir = if demo { demo::demo_store() } else { demo::default_store() };
    dir.ok_or_else(|| "--dir or --tenants-dir is required: no home folder is known for the default store (HOME is not set)".into())
}

/// `magpie-server demo`: writes the samples into the store of `a`, with the options the server opens it with.
async fn write_demo(a: &Args, prices: Option<magpiedb::Prices>, mask: Option<magpiedb::MaskPolicy>) -> Result<demo::Written, String> {
    // Never with the retention: it drops old spans at the open, and the demo can still refuse this store (F171).
    let opts = with_store_block(Options { durability: a.durability, prices, mask, pieces: a.pieces, min_free_bytes: a.min_free, ..magpie_server::store_options() }, a.store_block);
    let dir = a.dir.clone();
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64);
    tokio::task::spawn_blocking(move || demo::prepare(&dir, opts, now)).await.expect("demo")
}

/// The ports of the server from the first moment of its start (D672). They are taken before anything of a store, a
/// bucket or a folder changes, so a port that is in use stops a start that has changed nothing. They are closed until the
/// store is there, so a probe that only connects (the Helm chart) does not take the server for ready: Linux and Windows
/// refuse a connection, as when no server runs, and macOS leaves the client waiting until the port opens.
struct Ports {
    taken: Option<(TcpSocket, TcpSocket)>,
    metrics: Option<TcpSocket>,
    /// Open: the server serves them, or an upgrade answers on them meanwhile (`upgrading.rs`).
    open: Option<upgrading::Ports>,
    open_metrics: Option<TcpListener>,
    http: SocketAddr,
    grpc: SocketAddr,
    /// The demo: a port was in use, so it has free ones.
    moved: bool,
}

/// How many connections wait at an open port until the server takes them: as `TcpListener::bind`.
const BACKLOG: u32 = 128;

impl Ports {
    /// Takes the ports. The demo takes free ones when one is in use (a server runs already on 4318). Err: a line for
    /// the user.
    fn take(a: &Args, demo: bool) -> Result<Ports, String> {
        let one = |addr: SocketAddr| {
            let s = if addr.is_ipv4() { TcpSocket::new_v4()? } else { TcpSocket::new_v6()? };
            // As `TcpListener::bind`: a restart takes a port whose old connections still end. (On Windows this option
            // means something else.)
            #[cfg(not(windows))]
            s.set_reuseaddr(true)?;
            s.bind(addr)?;
            Ok::<_, std::io::Error>(s)
        };
        let both = |h, g| Ok::<_, std::io::Error>((one(h)?, one(g)?));
        let free = |addr: SocketAddr| SocketAddr::new(addr.ip(), 0);
        let (taken, moved) = match both(a.http, a.grpc) {
            Err(e) if demo && e.kind() == std::io::ErrorKind::AddrInUse => (both(free(a.http), free(a.grpc)), true),
            r => (r, false),
        };
        let taken = taken.map_err(|e| cannot_listen(a.http, a.grpc, &e))?;
        let metrics = a.metrics.map(one).transpose().map_err(|e| cannot_listen_metrics(a, &e))?;
        Ok(Ports { taken: Some(taken), metrics, open: None, open_metrics: None, http: a.http, grpc: a.grpc, moved })
    }

    /// Opens the two ports (once; after an upgrade they are open already). It can fail on Linux: two programs can take
    /// the same port while neither listens, and the second one hears it here.
    fn open(&mut self) -> Result<upgrading::Ports, String> {
        if let Some(open) = self.open.take() {
            return Ok(open);
        }
        let (http, grpc) = self.taken.take().expect("taken at the start");
        let both = || Ok(upgrading::Ports { http: http.listen(BACKLOG)?, grpc: grpc.listen(BACKLOG)? });
        both().map_err(|e: std::io::Error| cannot_listen(self.http, self.grpc, &e))
    }

    /// Opens the port of `--metrics-addr` (once).
    fn open_metrics(&mut self, a: &Args) -> Result<Option<TcpListener>, String> {
        if let Some(open) = self.open_metrics.take() {
            return Ok(Some(open));
        }
        self.metrics.take().map(|m| m.listen(BACKLOG)).transpose().map_err(|e| cannot_listen_metrics(a, &e))
    }

    /// Opens every port now, for `open` and `open_metrics` later. A client that connects meanwhile waits.
    fn open_all(&mut self, a: &Args) -> Result<(), String> {
        self.open = Some(self.open()?);
        self.open_metrics = self.open_metrics(a)?;
        Ok(())
    }
}

fn cannot_listen(http: SocketAddr, grpc: SocketAddr, e: &std::io::Error) -> String {
    format!("cannot listen on {http} / {grpc}: {e}")
}

fn cannot_listen_metrics(a: &Args, e: &std::io::Error) -> String {
    format!("cannot listen on {} (--metrics-addr): {e}", a.metrics.expect("given"))
}

/// For the tests of `tests/upgrade.rs`, as MAGPIE_BACKUP_ABORT_AT_STEP: a kill after a step of an upgrade, a panic
/// before one, a wait before one while a file is there ("3:/a/file"), and a step that changes what a query means.
fn upgrade_tests() {
    use std::sync::atomic::Ordering::Relaxed;
    let get = |name: &str| std::env::var(name).ok();
    let number = |name: &str| get(name).and_then(|v| v.parse().ok());
    if let Some(n) = number("MAGPIE_UPGRADE_ABORT_AT_STEP") {
        magpiedb::testing::UPGRADE_ABORT_AT.store(n, Relaxed);
    }
    if let Some(n) = number("MAGPIE_UPGRADE_PANIC_AT_STEP") {
        magpiedb::testing::UPGRADE_PANIC_AT.store(n, Relaxed);
    }
    if let Some((n, file)) = get("MAGPIE_UPGRADE_HOLD").as_deref().and_then(|v| v.split_once(':')) {
        *magpiedb::testing::UPGRADE_HOLD.lock().unwrap() = n.parse().ok().map(|n| (n, file.into()));
    }
    if let Some(n) = number("MAGPIE_UPGRADE_WORKERS") {
        magpiedb::testing::UPGRADE_WORKERS.store(n as usize, Relaxed);
    }
    if number("MAGPIE_UPGRADE_QUERIES_CHANGE") == Some(1) {
        magpiedb::testing::QUERIES_CHANGE_ALL.store(true, Relaxed);
    }
}

/// For the tests of `tests/s3/packs.rs`, in a build with the test feature `test-pack-thread` only:
/// MAGPIE_TEST_PACK_EVERY=<ms> makes the server pack every span that it has, and look for more so often (the pack
/// thread of the product waits an hour after the last write of a trace). A release has no such feature, and reads
/// no such variable.
#[cfg(feature = "test-pack-thread")]
fn pack_tests(opts: Options) -> Options {
    match std::env::var("MAGPIE_TEST_PACK_EVERY").ok().and_then(|v| v.parse().ok()) {
        Some(ms) => magpiedb::testing::packs_for_a_test(opts, Duration::ZERO, Duration::from_millis(ms)),
        None => opts,
    }
}

#[cfg(not(feature = "test-pack-thread"))]
fn pack_tests(opts: Options) -> Options {
    opts
}

/// How the one store of the server is in a bucket.
enum S3 {
    No,
    Writer(magpie_s3::Uploader),
    Reader(Arc<magpie_s3::Reader>),
}

/// Why `open_store` gives no store.
enum NotOpen {
    /// The store of a writer has an older format (`Error::NeedsUpgrade`). Nothing of the bucket was changed.
    Older(magpiedb::Error),
    Other(String),
}

impl From<String> for NotOpen {
    fn from(e: String) -> NotOpen {
        NotOpen::Other(e)
    }
}

type S3Args = (String, Option<String>, bool, magpie_s3::WriterOptions, magpie_s3::ReaderOptions, Option<(PathBuf, magpie_s3::CopyOptions)>);

/// Opens the one store of the server. With `--s3`: a writer first checks its folder against the bucket, downloads
/// the store if the folder is empty and takes the store (`magpie_s3::prepare`); a read-only server opens the store
/// in the bucket, with `dir` as its cache, and starts to fill its full copy if it keeps one. Blocks on requests to the bucket.
fn open_store(dir: &std::path::Path, opts: Options, s3: Option<S3Args>) -> Result<(Store, S3), NotOpen> {
    let Some((url, endpoint, read_only, writer, cache, copy)) = s3 else {
        return Ok((Store::open(dir, opts).map_err(|e| format!("cannot open store {}: {e}", dir.display()))?, S3::No));
    };
    let bucket = magpie_s3::Bucket::open(&url, endpoint.as_deref()).map_err(|e| format!("--s3 {url}: {e}"))?;
    if read_only {
        // With the time between two refreshes, the reader holds the rule of the help text: at most half of the
        // writer's --s3-gc-grace (the manifest names it). A reader that breaks it does not start.
        let reader = magpie_s3::Reader::open(&bucket, dir, cache).map_err(|e| format!("cannot open the store in the bucket: {e}"))?;
        let store = reader.store().map_err(|e| format!("cannot open the store in {url}: {e}"))?;
        if let Some((dir, opts)) = copy {
            reader.keep_copy(&dir, opts).map_err(|e| format!("cannot keep a copy of {url}: {e}"))?;
        }
        return Ok((store, S3::Reader(reader)));
    }
    // The decision of the start, asked again right before the claim (ANU-130): a start that sees another writer
    // take the store during its download, or win the race to the claim, stops and keeps its download.
    let writer = magpie_s3::WriterOptions { before_claim: Some(magpie_s3::refuse_a_newer_epoch()), ..writer };
    let downloaded = |n: u64| eprintln!("magpie-server: {} was empty: the store is downloaded from {url} (manifest {n})", dir.display());
    let prepared = magpie_s3::prepare(&bucket, dir, writer).map_err(|e| match e.downcast::<magpie_s3::NeedsUpgrade>() {
        Ok(older) => {
            older.restored.iter().copied().for_each(downloaded);
            NotOpen::Older(older.error)
        }
        Err(e) => NotOpen::Other(format!("cannot start as the writer of {url}: {e}")),
    })?;
    if let Some(n) = prepared.restored {
        downloaded(n);
    }
    if let Some(c) = &prepared.caught_up {
        eprintln!(
            "magpie-server: {} was behind {url} and held no write that the bucket does not have: it caught up to manifest {} ({} of {} files were downloaded, {})",
            dir.display(),
            c.manifest,
            c.fetched_files,
            c.fetched_files + c.kept_files,
            size(c.fetched_bytes)
        );
    }
    eprintln!("magpie-server: this server is the writer of {url} (writer epoch {})", prepared.writer_epoch());
    let (older, grace) = (prepared.older, prepared.gc_grace());
    let (store, uploader) = prepared.open(opts).map_err(|e| e.to_string())?;
    if let Some(from) = older {
        say_when_upgraded(uploader.status(), from, url, grace);
    }
    Ok((store, S3::Writer(uploader)))
}

/// A store folder opened with no bucket, whose bucket can hold answered writes that the folder lacks: why not.
fn lacks_writes(dir: &std::path::Path) -> Option<String> {
    magpie_s3::log_of_the_bucket(dir).map(|url| {
        format!(
            "the store in {} was last written by a server with --s3 {url} --s3-ack bucket: the bucket can hold answered writes that this folder lacks (after a power cut), and without the bucket nobody would know. Start it once with --s3 {url} --s3-ack disk: that takes every write from the bucket. After that the folder also works without --s3. Nothing was changed",
            dir.display()
        )
    })
}

/// The end of a server with `--s3-ack bucket` that can answer no write any more: another writer has the store, or the log
/// in the bucket is damaged. A process that lives on would refuse every write and look alive; the next start reads the
/// bucket and says what is wrong. No answered write is only here, so it ends at once.
fn end_when_failed(status: Arc<magpie_s3::Status>, store: std::sync::Weak<Store>) {
    let failed = move || {
        status.failed().or_else(|| match store.upgrade()?.health() {
            magpiedb::Health::Failed(why) => Some(why),
            _ => None,
        })
    };
    let watch = move || loop {
        std::thread::sleep(Duration::from_millis(50));
        if let Some(why) = failed() {
            eprintln!("magpie-server: the server ends, because it can answer no write any more: {why}");
            std::process::exit(i32::from(CANNOT_ANSWER));
        }
    };
    std::thread::Builder::new().name("magpie-s3-watch".into()).spawn(watch).expect("a thread");
}

/// The exit code of `end_when_failed`.
const CANNOT_ANSWER: u8 = 3;
/// How long a stop waits for a bucket that does not take the last writes. Nobody was told that they are saved.
const STOP_WAIT: Duration = Duration::from_secs(10);

/// After an upgrade in place the whole store goes up again. The line that says that it is done tells what to do next:
/// the readers of the bucket are of the older release.
fn say_when_upgraded(status: Arc<magpie_s3::Status>, from: u32, url: String, grace: Duration) {
    let to = magpiedb::internals::SCHEMA_VERSION;
    eprintln!("magpie-server: {url} still holds the store with format version {from}. The new files (format version {to}) go up now; the read-only servers of the bucket answer from the old files until then.");
    let wait = move || {
        // The end of the server ends the wait too: the next start says it again.
        if let Ok(done) = status.wait_uploaded(Duration::MAX) {
            eprintln!(
                "magpie-server: the upgraded store is in {url} (manifest {}, {} uploaded). Now upgrade and restart the read-only servers of this bucket: a server of the older release answers from the old files for {} more (--s3-gc-grace), then its queries fail.",
                done.manifest,
                size(status.bytes.load(std::sync::atomic::Ordering::Relaxed)),
                say::took(grace)
            );
        }
    };
    let _ = std::thread::Builder::new().name("magpie-s3-upgraded".into()).spawn(wait);
}

/// Upgrades the one store of the server in `dir` when it has an older format, with both ports open and every request
/// answered 503 (`upgrading.rs`). Ok: the store can be opened now; `ports` are open and `stop` is held from here on when
/// there was an upgrade. Err: the server ends with this code (it said why).
async fn upgrade_first(a: &Args, dir: &std::path::Path, tls: &Option<tls::Tls>, limits: serve::Limits, ports: &mut Ports, stop: &mut Option<StopSignal>) -> Result<(), ExitCode> {
    // The options of the store. With the memory of a bulk load (`store_options` has none: a server takes small
    // writes): nothing else runs meanwhile, and the window is several times shorter.
    let opts = with_store_block(Options { durability: a.durability, pieces: a.pieces, min_free_bytes: a.min_free, load_memory_bytes: None, ..magpie_server::store_options() }, a.store_block);
    let (d, o) = (dir.to_path_buf(), opts.clone());
    let line = match tokio::task::spawn_blocking(move || upgrading::look(&d, &o)).await.expect("look") {
        Ok(None) => return Ok(()),
        Ok(Some(line)) => line,
        Err(e) => {
            eprintln!("magpie-server: {e}");
            return Err(ExitCode::FAILURE);
        }
    };
    let held = match ports.open() {
        Ok(held) => held,
        Err(e) => {
            eprintln!("magpie-server: {e}");
            return Err(ExitCode::FAILURE);
        }
    };
    let at = |l: &TcpListener, flag| say::reach(l.local_addr().unwrap_or(flag));
    let bucket = if a.s3.is_some() { " The read-only servers of the bucket go on with the old files." } else { "" };
    let signal = stop.get_or_insert_with(StopSignal::listen);
    eprintln!(
        "magpie-server: {line} Until it is done every request gets 503 ({}://{} and gRPC {}), and GET /healthz says how far it is. Then the server goes on by itself.{bucket} Ctrl-C stops it and leaves the store as it was.",
        if tls.is_some() { "https" } else { "http" },
        at(&held.http, a.http),
        at(&held.grpc, a.grpc)
    );
    let how = upgrading::How { tls: tls.as_ref().map(|t| (t.http.clone(), t.grpc.clone())), limits, max_connections: a.max_connections, grpc_max_age: a.grpc_max_age };
    match upgrading::upgrade(dir, opts, held, &how, signal.wait()).await {
        upgrading::End::Ready(held) => {
            ports.open = Some(held);
            Ok(())
        }
        upgrading::End::Stopped => Err(ExitCode::SUCCESS),
        upgrading::End::Error(e) => {
            eprintln!("magpie-server: {e}");
            Err(ExitCode::FAILURE)
        }
    }
}

/// Ctrl-C or SIGTERM, heard from the moment this is made: a signal that comes before `wait` is kept for it.
struct StopSignal {
    #[cfg(unix)]
    int: tokio::signal::unix::Signal,
    #[cfg(unix)]
    term: tokio::signal::unix::Signal,
}

impl StopSignal {
    fn listen() -> Self {
        #[cfg(unix)]
        {
            use tokio::signal::unix::{signal, SignalKind};
            StopSignal { int: signal(SignalKind::interrupt()).expect("SIGINT handler"), term: signal(SignalKind::terminate()).expect("SIGTERM handler") }
        }
        #[cfg(not(unix))]
        StopSignal {}
    }

    #[cfg(unix)]
    async fn wait(&mut self) {
        tokio::select! {
            _ = self.int.recv() => {}
            _ = self.term.recv() => {}
        }
    }

    #[cfg(not(unix))]
    async fn wait(&mut self) {
        let _ = tokio::signal::ctrl_c().await;
    }
}

#[tokio::main]
async fn main() -> ExitCode {
    if std::env::args().nth(1).as_deref() == Some("keygen") {
        return match keygen(std::env::args().skip(2)) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("magpie-server: {e}\n{HINT}");
                ExitCode::from(2)
            }
        };
    }
    if std::env::args().nth(1).as_deref() == Some("mask-test") {
        return match mask_test(std::env::args().skip(2)) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("magpie-server: {e}");
                ExitCode::from(2)
            }
        };
    }
    if std::env::args().nth(1).as_deref() == Some("doctor") {
        return match doctor_args(std::env::args().skip(2)) {
            Ok((o, json)) => doctor_cmd(o, json).await,
            Err(e) => {
                eprintln!("magpie-server: {e}\nRun `magpie-server doctor --help` for every flag.");
                ExitCode::from(2)
            }
        };
    }
    if std::env::args().nth(1).as_deref() == Some("mcp") {
        let (code, out, err) = magpie_server::mcp_configure::main(std::env::args().skip(2));
        if !out.is_empty() {
            println!("{}", out.trim_end());
        }
        if !err.is_empty() {
            eprintln!("magpie-server: {}", err.trim_end());
        }
        return ExitCode::from(code);
    }
    if std::env::args().nth(1).as_deref() == Some("contract") {
        let a = match magpie_server::contract_cli::args(std::env::args().skip(2)) {
            Ok(a) => a,
            Err(e) if e == magpie_server::contract_cli::USAGE => {
                println!("{e}");
                return ExitCode::SUCCESS;
            }
            Err(e) => {
                eprintln!("magpie-server: {e}\nRun `magpie-server contract --help` for every flag.");
                return ExitCode::from(2);
            }
        };
        let (code, out, err) = magpie_server::contract_cli::run(&a).await;
        if !out.is_empty() {
            print!("{out}");
        }
        if !err.is_empty() {
            eprintln!("magpie-server: {err}");
        }
        return ExitCode::from(code);
    }
    if std::env::args().nth(1).as_deref() == Some("query") {
        let a = match magpie_server::query_cli::args(std::env::args().skip(2)) {
            Ok(a) => a,
            Err(e) if e == magpie_server::query_cli::USAGE => {
                println!("{e}");
                return ExitCode::SUCCESS;
            }
            Err(e) => {
                eprintln!("magpie-server: {e}\nRun `magpie-server query --help` for every flag.");
                return ExitCode::from(2);
            }
        };
        return match magpie_server::query_cli::run(&a).await {
            Ok(out) => {
                print!("{out}");
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("magpie-server: query: {e}");
                ExitCode::FAILURE
            }
        };
    }
    if std::env::args().nth(1).as_deref() == Some("setup") {
        // Nothing is written and nothing is sent: the report only.
        let report = setup_args(std::env::args().skip(2)).and_then(|(o, json)| Ok((setup::run(&o).map_err(|e| format!("setup: {e}"))?, json)));
        return match report {
            Ok((r, json)) => {
                if json {
                    println!("{}", serde_json::to_string_pretty(&r).expect("report"));
                } else {
                    print!("{}", setup::human(&r));
                }
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("magpie-server: {e}\nRun `magpie-server setup --help` for every flag.");
                ExitCode::from(2)
            }
        };
    }
    if std::env::args().nth(1).as_deref() == Some("upgrade") {
        let a = match magpie_server::upgrade::args(std::env::args().skip(2), demo::default_store()) {
            Ok(a) => a,
            Err(e) if e == magpie_server::upgrade::USAGE => {
                println!("{e}");
                return ExitCode::SUCCESS;
            }
            Err(e) => {
                eprintln!("magpie-server: {e}\nRun `magpie-server upgrade --help` for every flag.");
                return ExitCode::from(2);
            }
        };
        upgrade_tests();
        magpie_server::backup::raise_open_files();
        // Ctrl-C: the upgrade ends at once, removes what it made and leaves the store as it was.
        let progress = std::sync::Arc::new(magpie_server::upgrade::Run::default());
        let (run, mut signal) = (progress.clone(), StopSignal::listen());
        let mut work = tokio::task::spawn_blocking(move || magpie_server::upgrade::run(&a, &run));
        let out = tokio::select! {
            out = &mut work => out,
            _ = signal.wait() => {
                progress.stop();
                work.await
            }
        }
        .expect("upgrade");
        // The plain lines first (what happened, what to do now), then the numbers.
        for line in &out.lines {
            eprintln!("magpie-server upgrade: {line}");
        }
        if let Some(json) = &out.json {
            println!("{json}");
        }
        return if out.ok { ExitCode::SUCCESS } else { ExitCode::FAILURE };
    }
    if std::env::args().nth(1).as_deref() == Some("backup") {
        let a = match magpie_server::backup::args(std::env::args().skip(2), demo::default_store()) {
            Ok(a) => a,
            Err(e) if e == magpie_server::backup::USAGE => {
                println!("{e}");
                return ExitCode::SUCCESS;
            }
            Err(e) => {
                eprintln!("magpie-server: {e}\nRun `magpie-server backup --help` for every flag.");
                return ExitCode::from(2);
            }
        };
        // For the tests of a crash in the middle of a backup (`tests/backup.rs`), as MAGPIE_IMPORT_ABORT_AFTER_SPANS.
        if let Some(n) = std::env::var("MAGPIE_BACKUP_ABORT_AT_STEP").ok().and_then(|v| v.parse().ok()) {
            magpiedb::testing::BACKUP_ABORT_AT.store(n, std::sync::atomic::Ordering::Relaxed);
        }
        magpie_server::backup::raise_open_files();
        return match tokio::task::spawn_blocking(move || magpie_server::backup::run(&a)).await.expect("backup") {
            Ok(out) => {
                println!("{out}");
                ExitCode::SUCCESS
            }
            Err((e, out)) => {
                if let Some(out) = out {
                    println!("{out}");
                }
                eprintln!("magpie-server backup: {e}");
                ExitCode::FAILURE
            }
        };
    }
    if std::env::args().nth(1).as_deref() == Some("import") {
        return match import_args(std::env::args().skip(2)) {
            Ok(a) => import_cmd(a).await,
            Err(e) => {
                eprintln!("magpie-server: {e}\n{HINT}");
                ExitCode::from(2)
            }
        };
    }
    let demo = std::env::args().nth(1).as_deref() == Some("demo");
    let a = match parse_args(demo) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("magpie-server: {e}\n{HINT}");
            return ExitCode::from(2);
        }
    };
    upgrade_tests();
    magpie_server::metrics::describe(a.dir.clone(), a.tenants.then_some(a.max_open));
    // Keys and certificates first: a bad file stops the server before it opens a store.
    let keys = match &a.keys_file {
        None => None,
        Some(path) => match Keys::open(path, !a.tenants) {
            Ok(k) => Some(Arc::new(k)),
            Err(e) => {
                eprintln!("magpie-server: {e}");
                return ExitCode::FAILURE;
            }
        },
    };
    let tls = match &a.tls {
        None => None,
        Some((cert, key)) => match tls::load(cert, key) {
            Ok(t) => Some(t),
            Err(e) => {
                eprintln!("magpie-server: {e}");
                return ExitCode::FAILURE;
            }
        },
    };
    // The dates of the certificate (D-ur-5): the server's own (the first of the file) not valid now stops the start;
    // ending soon is a warning. Any other certificate of the file only warns (review of the branch, M1).
    if let (Some(t), Some((cert, _))) = (&tls, &a.tls) {
        for w in tls::others(&t.others, &cert.display().to_string(), tls::now()) {
            eprintln!("magpie-server: {w}");
        }
        match t.valid {
            None => eprintln!("magpie-server: WARNING: the dates of the TLS certificate {} could not be read: the server cannot warn before it expires", cert.display()),
            Some(v) => match tls::judge(v, tls::now()) {
                Err(e) => {
                    eprintln!("magpie-server: {}: {e}", cert.display());
                    return ExitCode::FAILURE;
                }
                Ok(warning) => {
                    eprintln!("magpie-server: TLS certificate {}: valid until {}", cert.display(), import::iso(v.until.saturating_mul(1000)));
                    if let Some(w) = warning {
                        eprintln!("magpie-server: {w}");
                    }
                }
            },
        }
    }
    // The server prices a span before the store gets it (pricing.rs, ANU-101): the stores get no table, so the
    // table can change while they are open.
    let book = match magpie_server::pricing::Book::open(a.prices.clone(), !a.no_builtin_prices) {
        Ok(b) => Arc::new(b),
        Err(e) => {
            eprintln!("magpie-server: {e}");
            return ExitCode::FAILURE;
        }
    };
    magpie_server::pricing::install(book.clone());
    let prices = None;
    // A wrong rule stops the server here, not at the first write (and not at the first request of a tenant).
    let mask = match a.mask.as_deref().map(magpie_server::mask).transpose() {
        Ok(m) => m,
        Err(e) => {
            eprintln!("magpie-server: {e}");
            return ExitCode::FAILURE;
        }
    };
    let masked = mask.as_ref().map(|m| format!("{}, {}", count(m.rules.len() as u64, "rule"), count(m.drop_attributes.len() as u64, "dropped attribute path")));
    let cors = match (!a.cors_origins.is_empty()).then(|| magpie_server::cors::Cors::new(&a.cors_origins, keys.is_some())).transpose() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("magpie-server: {e}");
            return ExitCode::from(2);
        }
    };
    // The settings per tenant: a file that is wrong stops the start, before any store opens (a store that opens with the
    // wrong retention drops at once).
    let settings = match a.tenant_settings.clone().map(magpie_server::tenant_settings::Settings::open).transpose() {
        Ok(s) => s.map(Arc::new),
        Err(e) => {
            eprintln!("magpie-server: {e}");
            return ExitCode::FAILURE;
        }
    };
    let mut ports = match Ports::take(&a, demo) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("magpie-server: {e}");
            return ExitCode::FAILURE;
        }
    };
    // The MCP browser login (`oauth.rs`): its file is made now, so a folder the server cannot write stops the start.
    let oauth = match (&a.public_url, &a.keys_file) {
        (Some(url), Some(keys_file)) => {
            let file = a.logins_file.clone().unwrap_or_else(|| magpie_server::oauth_book::default_path(keys_file));
            match magpie_server::oauth::OAuth::open(url, &file, !a.tenants) {
                Ok(o) => Some(Arc::new(o.with_trusted_proxies(a.trusted_proxies.clone()))),
                Err(e) => {
                    eprintln!("magpie-server: the MCP browser login cannot start: {e}. Give --logins-file <path> in a folder this server can write (not the store folder)");
                    return ExitCode::FAILURE;
                }
            }
        }
        _ => None,
    };
    // The demo writes before the store is open for the server, so its ports must be sure before that: every one listens
    // now. (Nothing waits for a demo to be ready, as the Helm chart does for a server.)
    if demo {
        if let Err(e) = ports.open_all(&a) {
            eprintln!("magpie-server: {e}");
            return ExitCode::FAILURE;
        }
    }
    // From here on the start changes things: folders, the claim of a bucket, the files of a store. Everything that can
    // refuse the start by itself is above (D672), and what deletes is below: the retention starts when the ports are
    // open and the server is sure to run.
    //
    // `magpie-server demo`: the samples go into the store first (ANU-95); then the server opens it as usual.
    // After every check of the flags and files: a wrong flag makes no folder.
    if a.default_dir {
        if let Err(e) = demo::make_data_dir(&a.dir) {
            eprintln!("magpie-server: cannot make the data folder of {}: {e}", a.dir.display());
            return ExitCode::FAILURE;
        }
    }
    let demo_written = if demo {
        match write_demo(&a, prices.clone(), mask.clone()).await {
            Ok(w) => {
                if ports.moved {
                    eprintln!("magpie-server: demo: {} or {} is in use (another magpie-server?): the demo listens on free ports", a.http, a.grpc);
                }
                Some(w)
            }
            Err(e) => {
                eprintln!("magpie-server: {e}");
                return ExitCode::FAILURE;
            }
        }
    } else {
        None
    };
    // Tenants: one store per tenant, each with a smaller write budget than one store gets, since up to
    // `max_open` of them may take writes at once (README "Tenants").
    let (mut uploader, mut reader) = (None, None);
    let mut local = None;
    // Deadlines and the body limit of HTTP/1.1 (D264; D424: the rest of a refused body is read within them).
    let limits = serve::Limits { header_timeout: a.header_timeout, body_timeout: a.body_timeout, max_body: a.max_body as u64 };
    // The stop signal, when an upgrade of the store needed it before the store was there.
    let mut stop = None::<StopSignal>;
    if !a.tenants && a.s3.is_none() && a.upgrade == magpiedb::Upgrade::Auto {
        // An older store: its upgrade runs with the ports open (`upgrading.rs`), then the server opens it as usual.
        match upgrade_first(&a, &a.dir, &tls, limits, &mut ports, &mut stop).await {
            Ok(()) => {}
            Err(code) => return code,
        }
    }
    let (srv, store, tenants) = if a.tenants {
        let opts = with_store_block(Options { durability: a.durability, retention: a.retention, prices, mask, pieces: a.pieces, pack_after: a.pack_after, pack_scan_bytes: a.pack_scan.unwrap_or(magpiedb::PACK_SCAN_BYTES), upgrade: a.upgrade, min_free_bytes: a.min_free, writer_heap_bytes: 32 << 20, max_queued_bytes: 32 << 20, ..magpie_server::store_options() }, a.store_block);
        match Tenants::new(&a.dir, opts, a.max_open).map(|t| match settings {
            Some(s) => t.with_settings(s),
            None => t,
        }) {
            Ok(t) => {
                // The threads of `--max-open-tenants` open stores against the limit of the system (ANU-88,
                // `threads.rs`). A warning, not a refusal: the router asks again before every open, and closes
                // the store used longest ago or answers 503 `THREADS` when there is no room.
                if let Some(l) = magpie_server::threads::tightest() {
                    let fit = l.stores(l.used);
                    if (a.max_open as u64) > fit {
                        eprintln!(
                            "magpie-server: WARNING: --max-open-tenants {} needs about {} threads ({} for each open store; the search pool of the process is counted once), and this system allows {} ({}); {} are in use now and {} stay in reserve for requests and commits. About {fit} stores can be open at once: at that point a request for one more closes the store used longest ago, or gets 503 THREADS while all are in use. Raise the limit of threads or lower --max-open-tenants.",
                            a.max_open,
                            a.max_open as u64 * magpie_server::threads::store_threads(),
                            magpie_server::threads::store_threads(),
                            l.max,
                            l.what,
                            l.used,
                            l.reserve()
                        );
                    }
                }
                let t = Arc::new(t);
                (Server::with_tenants(t.clone(), a.max_body), None, Some(t))
            }
            Err(e) => {
                eprintln!("magpie-server: cannot use {} for tenants: {e}", a.dir.display());
                return ExitCode::FAILURE;
            }
        }
    } else if a.s3.is_none() {
        // One store on local disk: the server can open it again when its writer failed, and starts read-only on a
        // disk with no room (`local.rs`). With no retention yet: see below.
        let opts = with_store_block(Options { durability: a.durability, on_retention_drop: Some(say::log_drops(None)), prices, mask, pieces: a.pieces, pack_after: a.pack_after, pack_scan_bytes: a.pack_scan.unwrap_or(magpiedb::PACK_SCAN_BYTES), min_free_bytes: a.min_free, ..magpie_server::store_options() }, a.store_block);
        if let Some(why) = lacks_writes(&a.dir) {
            eprintln!("magpie-server: {why}");
            return ExitCode::FAILURE;
        }
        let dir = a.dir.clone();
        match tokio::task::spawn_blocking(move || magpie_server::local::Local::open(&dir, opts)).await.expect("open") {
            Ok(l) => {
                let l = Arc::new(l);
                local = Some(l.clone());
                (Server::local(l, a.max_body), None, None)
            }
            Err(e) => {
                eprintln!("magpie-server: {e}");
                return ExitCode::FAILURE;
            }
        }
    } else {
        let opts = with_store_block(Options { durability: a.durability, on_retention_drop: Some(say::log_drops(None)), prices, mask, pieces: a.pieces, pack_after: a.pack_after, pack_scan_bytes: a.pack_scan.unwrap_or(magpiedb::PACK_SCAN_BYTES), min_free_bytes: a.min_free, ..magpie_server::store_options() }, a.store_block);
        let cache = magpie_s3::ReaderOptions { refresh: Some(a.refresh), ..a.cache.clone() };
        let writer = magpie_s3::WriterOptions { upgrade: a.upgrade, min_free_bytes: a.min_free, ..a.writer.clone() };
        let copy = a.copy_dir.clone().map(|dir| (dir, magpie_s3::CopyOptions { min_free_bytes: a.min_free, ..Default::default() }));
        let s3 = a.s3.clone().map(|url| (url, a.s3_endpoint.clone(), a.read_only, writer, cache, copy));
        let mut upgraded = false;
        let opened = loop {
            let (dir, opts, s3) = (a.dir.clone(), pack_tests(opts.clone()), s3.clone());
            // The requests to the bucket block: not on the threads that serve.
            match tokio::task::spawn_blocking(move || open_store(&dir, opts, s3)).await.expect("open") {
                Ok(opened) => break Ok(opened),
                Err(NotOpen::Other(e)) => break Err(e),
                Err(NotOpen::Older(e)) if a.upgrade == magpiedb::Upgrade::Never || upgraded => break Err(magpie_server::local::needs_upgrade(&a.dir, &e)),
                // An older store of a writer: its upgrade runs as the one of a store with no bucket, with the ports
                // open, before anything of the bucket changes. Then the start begins again, and takes the store there.
                Err(NotOpen::Older(_)) => match upgrade_first(&a, &a.dir, &tls, limits, &mut ports, &mut stop).await {
                    Ok(()) => upgraded = true,
                    Err(code) => return code,
                },
            }
        };
        match opened {
            Ok((s, how)) => {
                let s = Arc::new(s);
                let srv = Server::new(s.clone(), a.max_body);
                match how {
                    S3::No => (srv, Some(s), None),
                    S3::Writer(up) => {
                        let srv = srv.with_s3_writer(up.status());
                        if up.status().answers_from_the_bucket() {
                            end_when_failed(up.status(), Arc::downgrade(&s));
                        }
                        uploader = Some(up);
                        (srv, Some(s), None)
                    }
                    S3::Reader(r) => {
                        reader = Some((r.clone(), s.clone()));
                        (srv.with_s3_reader(r), Some(s), None)
                    }
                }
            }
            Err(e) => {
                eprintln!("magpie-server: {e}");
                return ExitCode::FAILURE;
            }
        }
    };
    let mapped = a.max_mapped.unwrap_or((a.max_body as u64).saturating_mul(magpie_server::MAPPED_PER_BODY));
    let srv = srv.with_request_caps(a.max_spans, mapped).with_body_timeout(a.body_timeout).with_ingest_memory(a.ingest_memory).with_list_cap(a.max_list);
    let srv = match a.why_memory {
        Some(bytes) => srv.with_why_memory(bytes),
        None => srv,
    };
    let srv = match &keys {
        Some(k) => srv.with_keys(k.clone()),
        None => srv,
    };
    let srv = if a.ui { srv.with_ui() } else { srv };
    let srv = if a.mcp { srv.with_mcp() } else { srv };
    let srv = match &oauth {
        Some(o) => srv.with_oauth(o.clone()),
        None => srv,
    };
    let srv = match cors {
        Some(c) => srv.with_cors(c),
        None => srv,
    };
    // DNS rebinding (D266, D274): with no keys, on a loopback address or with --allowed-host, only localhost, IP
    // addresses and the names of --allowed-host. With keys, no check: a rebound page has no key.
    let checked = |addr: SocketAddr| keys.is_none() && (addr.ip().is_loopback() || !a.allowed_hosts.is_empty());
    let for_port = |addr| if checked(addr) { srv.clone().with_host_check(a.allowed_hosts.clone()) } else { srv.clone() };
    let (http_srv, grpc_srv) = (for_port(a.http), for_port(a.grpc));
    let listening = ports.open().and_then(|p| Ok((p, ports.open_metrics(&a)?)));
    let (upgrading::Ports { http, grpc }, metrics) = match listening {
        Ok(open) => open,
        Err(e) => {
            eprintln!("magpie-server: {e}");
            return ExitCode::FAILURE;
        }
    };
    // Only now: a drop cannot be taken back, so a start that ends before this line deletes nothing (D672). The stores
    // of tenants take their retention at their open, and none is open before the server serves (`visit` below).
    if let Some(keep) = a.retention {
        if let Some(l) = &local {
            l.start_retention(keep);
        }
        if let Some(Err(e)) = store.as_ref().map(|s| s.set_retention(Some(keep))) {
            eprintln!("magpie-server: the retention does not run: {e}");
        }
    }
    {
        // The price file is read again when it changes (as the key file), and the models with no price are told
        // once a minute (pricing.rs).
        let b = book.clone();
        tokio::spawn(async move {
            let mut last_report = std::time::Instant::now();
            loop {
                tokio::time::sleep(KEYS_RELOAD).await;
                let r = b.clone();
                match tokio::task::spawn_blocking(move || r.reload()).await {
                    Ok(Ok(Some(n))) => eprintln!("magpie-server: price file changed, {n} models"),
                    Ok(Err(e)) => eprintln!("magpie-server: {e}. The prices from before stay in use."),
                    _ => {}
                }
                if last_report.elapsed() >= PRICES_REPORT {
                    last_report = std::time::Instant::now();
                    if let Some(line) = b.report() {
                        eprintln!("magpie-server: {line}");
                    }
                }
            }
        });
    }
    if let Some(o) = &oauth {
        // The login file again now and then: a code or a revocation of an admin works without a restart.
        let o = o.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(KEYS_RELOAD).await;
                let file = o.clone();
                match tokio::task::spawn_blocking(move || file.reload()).await {
                    Ok(Ok(Some(n))) => eprintln!("magpie-server: MCP login file changed, {n} logins"),
                    Ok(Err(e)) => eprintln!("magpie-server: {e}. The logins from before stay in use."),
                    _ => {}
                }
            }
        });
    }
    if let Some(k) = &keys {
        // Read the key file again now and then: a new key works, and a removed key stops working, without a restart.
        let k = k.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(KEYS_RELOAD).await;
                let file = k.clone();
                match tokio::task::spawn_blocking(move || file.reload()).await {
                    Ok(Ok(Some(n))) => eprintln!("magpie-server: key file changed, {n} keys ({} expired)", k.expired()),
                    Ok(Err(e)) => eprintln!("magpie-server: {e}. The keys from before stay in use."),
                    _ => {}
                }
            }
        });
    }
    // Big answers and bodies leave free memory that glibc keeps: given back when the server rests (F193).
    tokio::spawn(magpie_server::give_back::run());
    // The health of the stores, once a second: the log line of a change, and a store that cannot write is opened
    // again (`local.rs`, `Tenants::look`).
    if local.is_some() || tenants.is_some() {
        let (l, t) = (local.clone(), tenants.clone());
        tokio::spawn(async move {
            loop {
                // The first look at once: a server that starts on a full disk says so in its first second.
                let (l, t) = (l.clone(), t.clone());
                let _ = tokio::task::spawn_blocking(move || {
                    if let Some(l) = l {
                        l.look();
                    }
                    if let Some(t) = t {
                        t.look();
                    }
                })
                .await;
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        });
    }
    if let (Some(t), Some((cert, _))) = (&tls, &a.tls) {
        // The certificates are read at the start only: say it while it runs too. The server's own: when it ends soon
        // (once a day) and when it has ended (once an hour). The others of the file: once a day.
        let (leaf, others, file) = (t.valid, t.others.clone(), cert.display().to_string());
        tokio::spawn(async move {
            let mut last: Option<(std::time::Instant, bool)> = None;
            let mut last_others: Option<std::time::Instant> = None;
            loop {
                tokio::time::sleep(CERT_CHECK).await;
                let lines = tls::others(&others, &file, tls::now());
                if !lines.is_empty() && last_others.is_none_or(|t| t.elapsed() >= Duration::from_secs(86_400)) {
                    for l in &lines {
                        eprintln!("magpie-server: {l}");
                    }
                    last_others = Some(std::time::Instant::now());
                }
                let Some(v) = leaf else { continue };
                let (line, expired) = match tls::judge(v, tls::now()) {
                    Ok(None) => continue,
                    Ok(Some(w)) => (w, false),
                    Err(e) => (format!("ERROR: {e}"), true),
                };
                let every = if expired { CERT_CHECK } else { Duration::from_secs(86_400) };
                if last.is_none_or(|(t, was)| was != expired || t.elapsed() >= every) {
                    eprintln!("magpie-server: {line}");
                    last = Some((std::time::Instant::now(), expired));
                }
            }
        });
    }
    if let Some(t) = &tenants {
        // Close stores that were idle for `idle`, checked four times per `idle`.
        let (t, idle) = (t.clone(), a.idle);
        tokio::spawn(async move {
            loop {
                tokio::time::sleep((idle / 4).max(Duration::from_secs(1))).await;
                let t = t.clone();
                let _ = tokio::task::spawn_blocking(move || t.sweep(idle)).await;
            }
        });
    }
    if let Some(t) = tenants.as_ref().filter(|t| a.retention.is_some() || t.settings().is_some()) {
        // A store drops its old spans while it is open. A tenant with no requests has no open store: open each
        // one that has a retention now and then (the idle sweep above closes it again). With a settings file
        // also right after the file changed: a retention that got shorter holds for those tenants at once, and
        // the open stores get their new value with no close.
        let (t, default) = (t.clone(), a.retention);
        tokio::spawn(async move {
            let mut visited: Option<std::time::Instant> = None;
            loop {
                let all = t.clone();
                let changed = tokio::task::spawn_blocking(move || {
                    let changed = match all.settings().map(|s| s.reload(default)) {
                        Some(Ok(Some(c))) => {
                            eprintln!(
                                "magpie-server: tenant settings file changed: {} with a retention of their own; for {} the spans go sooner than before.",
                                magpie_server::tenant_settings::plural(c.own),
                                magpie_server::tenant_settings::plural(c.shorter)
                            );
                            all.apply_settings();
                            true
                        }
                        Some(Err(e)) => {
                            eprintln!("magpie-server: {e}. The settings from before stay in use.");
                            false
                        }
                        _ => false,
                    };
                    if changed || visited.is_none_or(|v| v.elapsed() >= RETENTION_VISIT) {
                        all.visit();
                        return true;
                    }
                    false
                })
                .await;
                if changed.unwrap_or(false) {
                    visited = Some(std::time::Instant::now());
                }
                tokio::time::sleep(if t.settings().is_some() { KEYS_RELOAD } else { RETENTION_VISIT }).await;
            }
        });
    }
    // Read-only on a bucket: look for a newer manifest now and then. (A query that meets a deleted file also does.)
    let copier = reader.as_ref().map(|(r, _)| r.clone()).filter(|_| a.copy_dir.is_some());
    let refresher = reader.take().map(|(r, store)| {
        let every = a.refresh;
        tokio::spawn(async move {
            let mut trouble = magpie_s3::trouble::Trouble::default();
            loop {
                tokio::time::sleep(every).await;
                let (r, store) = (r.clone(), store.clone());
                let res = tokio::task::spawn_blocking(move || r.refresh(&store).map_err(|e| e.to_string())).await;
                let now = std::time::Instant::now();
                let say = match res {
                    Ok(Ok(_)) => trouble.worked(now).map(|how_long| format!("magpie-server: the newest manifest is loaded again (it failed {how_long})")),
                    Ok(Err(e)) => trouble.failed(now, false, format!("magpie-server: the newest manifest could not be loaded (the store stays as it is; tried again in {every:?}): {e}")),
                    Err(_) => None, // a panic: it has said so itself
                };
                if let Some(line) = say {
                    eprintln!("{line}");
                }
            }
        })
    });
    let scheme = if tls.is_some() { "https" } else { "http" };
    let bound = [http.local_addr().unwrap_or(a.http), grpc.local_addr().unwrap_or(a.grpc)];
    let viewer = format!("{scheme}://{}/", say::reach(bound[0]));
    if let Some(w) = demo_written {
        // The viewer address first (ANU-95).
        eprintln!("{}", demo::banner(&viewer, w));
    }
    // The start message (D594): what a person needs now, and what they set. The rest is in `--help`, `--version`,
    // `GET /v1/version`, `GET /v1/mask` and the README. Who reads it: `AGENTS.md` of this crate, "Tests".
    let spans = |n: u64| count(n, "span");
    let mut rows = vec![("Data", match (&store, &a.s3) {
        (Some(s), Some(url)) if a.read_only => format!("{url} ({}; read-only, cache in {}{})", spans(s.span_count()), a.dir.display(), a.copy_dir.as_ref().map_or(String::new(), |d| format!(", full copy in {}", d.display()))),
        (Some(s), Some(url)) => {
            let ack = if a.writer.ack == magpie_s3::Ack::Bucket { "; a write is answered when it is in the bucket" } else { "" };
            format!("{} ({}), uploaded to {url}{ack}", a.dir.display(), spans(s.span_count()))
        }
        (Some(s), None) => format!("{} ({})", a.dir.display(), spans(s.span_count())),
        (None, _) if local.is_some() => format!("{} ({})", a.dir.display(), spans(local.as_ref().and_then(|l| l.spans()).unwrap_or(0))),
        (None, _) => format!("{} (one store per tenant, at most {} open)", a.dir.display(), a.max_open),
    })];
    match (&a.auth, &keys) {
        (_, Some(k)) => {
            let file = a.keys_file.as_ref().expect("keys").display();
            rows.push(("API keys", match (k.len(), k.expired()) {
                (0, _) => format!("none in {file}, so every request is refused. Add one: magpie-server keygen --rights read,write --keys-file {}", magpiedb::upgrade::quoted(&file.to_string())),
                (n, 0) => format!("{n} in {file}"),
                (n, expired) => format!("{n} ({expired} expired) in {file}"),
            }));
        }
        (AuthMode::TrustedHeader, _) => rows.push(("API keys", "none: the header x-magpie-tenant is trusted (--auth trusted-header)".into())),
        _ => {}
    }
    rows.extend(a.retention.map(|d| ("Retention", format!("{}; older spans are dropped", say::period(d)))));
    rows.extend(tenants.as_ref().and_then(|t| t.settings()).map(|s| ("Tenants", s.describe())));
    if a.prices.is_some() || a.no_builtin_prices {
        rows.push(("Prices", book.describe()));
    }
    rows.extend(masked.map(|m| ("Masking", m)));
    // Plain HTTP and no key, whatever the HTTP port has (README "Metrics").
    rows.extend(metrics.as_ref().and_then(|l| l.local_addr().ok()).map(|m| ("Metrics", format!("http://{m}/metrics (no key)"))));
    if bound.iter().any(|b| b.ip().is_unspecified()) {
        rows.push(("Listens on", format!("{}, {} (0.0.0.0 or [::]: every network address of this computer)", bound[0], bound[1])));
    }
    rows.push(("Viewer", if a.ui { viewer } else { "off (--no-ui)".into() }));
    rows.extend(oauth.as_ref().and_then(|o| say::mcp_proxies(o.trusted_proxies())));
    // The last row: a reader that has it has the whole message, and the ports are bound.
    rows.push(say::addresses(bound[0], bound[1], tls.is_some(), a.read_only));
    // Before the start message: a supervisor may stop the server as soon as it reads it, and that stop must be a
    // clean one too (exit code 0, the store closed).
    let mut stop = stop.unwrap_or_else(StopSignal::listen);
    eprint!("{}", say::started(&rows));
    // ANU-104: a server that anyone on the network can read says so, loudly, with the fix.
    if let Some(w) = auth::open_warning(&bound, keys.is_some(), matches!(a.auth, AuthMode::TrustedHeader)) {
        eprintln!("magpie-server: {w}");
    }
    if let Some(o) = &oauth {
        eprintln!("magpie-server: MCP browser login: agents connect to {}/mcp by its URL; logins in {} ({} now)", o.public(), o.file().display(), o.logins());
    }
    if !a.cors_origins.is_empty() {
        // Which pages may call the API, and how.
        let how = if keys.is_some() { "with the key their code sends" } else { "with no key: they may only read (--cors-allow-no-keys)" };
        eprintln!("magpie-server: CORS: pages of {} may call the HTTP API, {how}", a.cors_origins.join(", "));
    }

    // Either server ending, or a signal, stops both. Then the store is closed: everything accepted is committed.
    let (tx, rx) = watch::channel(false);
    let stopped = || {
        let mut rx = rx.clone();
        async move {
            let _ = rx.wait_for(|v| *v).await;
        }
    };
    // Only `/metrics`. The host check as on a port with no keys: on a loopback address, or with --allowed-host. It
    // holds the stores: it ends before they close (below).
    let metrics_run = metrics.map(|l| {
        let addr = a.metrics.expect("given");
        let msrv = if addr.ip().is_loopback() || !a.allowed_hosts.is_empty() { srv.clone().with_host_check(a.allowed_hosts.clone()) } else { srv.clone() };
        tokio::spawn(serve::http(serve::Capped::new(l, 64), magpie_server::metrics::router(msrv), limits, stopped()))
    });
    let (http_tls, grpc_tls) = match tls {
        Some(t) => (Some(t.http), Some(t.grpc)),
        None => (None, None),
    };
    let http_run = async {
        // Deadlines and a cap on connections (D264, `serve.rs`).
        let r = match http_tls {
            None => {
                serve::http(serve::Capped::new(http, a.max_connections), http_srv.http(), limits, stopped()).await;
                Ok(())
            }
            Some(config) => match TlsListener::capped(http, config, a.max_connections, "HTTP") {
                Ok(l) => {
                    serve::http(l, http_srv.http(), limits, stopped()).await;
                    Ok(())
                }
                Err(e) => Err(e),
            },
        };
        tx.send_replace(true);
        r.map_err(|e| format!("HTTP server: {e}"))
    };
    let grpc_run = async {
        // Our own HTTP/2 connections (D270, `serve::grpc`): a graceful age, and a deadline for the first request.
        let router = magpie_server::metrics::count_grpc(grpc_srv.grpc_routes().prepare().into_axum_router());
        let r = match grpc_tls {
            None => {
                serve::grpc(serve::Capped::new(grpc, a.max_connections), router, a.header_timeout, a.grpc_max_age, stopped()).await;
                Ok(())
            }
            Some(config) => match TlsListener::capped(grpc, config, a.max_connections, "gRPC") {
                Ok(l) => {
                    serve::grpc(l, router, a.header_timeout, a.grpc_max_age, stopped()).await;
                    Ok(())
                }
                Err(e) => Err(e),
            },
        };
        tx.send_replace(true);
        r.map_err(|e| format!("gRPC server: {e}"))
    };
    let signal = async {
        tokio::select! {
            _ = stop.wait() => eprintln!("magpie-server: stopping"),
            _ = stopped() => {}
        }
        tx.send_replace(true);
    };
    let (h, g, ()) = tokio::join!(http_run, grpc_run, signal);
    drop((srv, http_srv, grpc_srv));
    if let Some(m) = metrics_run {
        let _ = m.await;
    }
    if let Some(r) = refresher {
        r.abort();
        let _ = r.await; // it holds the store
    }
    if let Some(r) = copier {
        // Not in the middle of a file: what it fetched stays for the next start.
        let _ = tokio::task::spawn_blocking(move || r.stop_copy()).await;
    }

    let mut ok = true;
    for e in [h.err(), g.err()].into_iter().flatten() {
        eprintln!("magpie-server: {e}");
        ok = false;
    }
    if let Some(l) = local {
        match tokio::task::spawn_blocking(move || l.close()).await.expect("close") {
            Ok(()) => eprintln!("magpie-server: store closed"),
            Err(magpiedb::Error::ReadOnly) => {} // held read-only (a full disk), or a request still holds it: nothing to commit
            Err(e) => {
                eprintln!("magpie-server: closing the store failed: {e}");
                ok = false;
            }
        }
    }
    if let Some(up) = uploader.as_ref().map(|up| up.status()).filter(|up| up.answers_from_the_bucket()) {
        // The close waits for the bucket. When that does not answer, the process ends: every answered write is there.
        let late = move || loop {
            std::thread::sleep(Duration::from_millis(250));
            if up.writes_wait().is_some_and(|d| d > STOP_WAIT) {
                eprintln!("magpie-server: the bucket does not take the last writes: the server ends without them. None of them was answered as saved.");
                std::process::exit(1);
            }
        };
        std::thread::spawn(late);
    }
    if let Some(store) = store {
        let closed = match Arc::try_unwrap(store) {
            Ok(s) => tokio::task::spawn_blocking(move || s.close()).await.expect("close"),
            Err(s) => s.commit().map(drop), // a request is still running; dropping the last handle stops the writer
        };
        match closed {
            Ok(()) => eprintln!("magpie-server: store closed"),
            Err(magpiedb::Error::ReadOnly) => {} // a request still holds a read-only store: nothing to commit
            Err(e) => {
                eprintln!("magpie-server: closing the store failed: {e}");
                ok = false;
            }
        }
    }
    if let Some(up) = uploader {
        // The store is closed: its last commit goes to the bucket now.
        let status = up.status();
        match tokio::task::spawn_blocking(move || up.finish().map_err(|e| e.to_string())).await.expect("upload") {
            Ok(()) => eprintln!("magpie-server: the last commit is in the bucket (manifest {})", status.manifest.load(std::sync::atomic::Ordering::Relaxed)),
            Err(e) => {
                eprintln!("magpie-server: the last commit is on the local disk, but NOT in the bucket: {e}");
                ok = false;
            }
        }
        // Every request this server sent to the bucket, each try counted: what the service bills.
        eprintln!("magpie-server: requests to the bucket: {}", status.json()["wire"]);
    }
    if let Some(t) = tenants {
        let all = tokio::task::spawn_blocking(move || t.close_all()).await.expect("close");
        eprintln!("magpie-server: tenant stores closed{}", if all { "" } else { ", with errors (above)" });
        ok &= all;
    }
    if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
