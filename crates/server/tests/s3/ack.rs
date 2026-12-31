//! `--s3-ack bucket` (docs/S3.md "An answer after the bucket"): a write is answered when it is in the bucket.
//!
//! The clients here (`Client`) send as real ones do: half over OTLP/HTTP, half over gRPC, each with traces of its own, and
//! a write that got no success is sent again with the same ids until it gets one. So after any number of kills the store
//! must be exactly the writes that were answered: none missing, none twice, no deleted trace back (`check`).
//!
//! `S3_ACK_KILLS=<n>` (default 24): the kills of `ack_lost_disks_lose_no_answered_write`. `S3_ACK_SEED=<n>`: other
//! moments. `S3_ACK_RESULT=<file>`: its counts. `S3_ACK_OFF_KILLS=<n>` (default 6) and `S3_ACK_OFF_RESULT=<file>`: the same
//! kills of a server without the option, which must lose writes. `S3_ACK_COUNT_SECONDS=<n>` (default 8) and
//! `S3_ACK_COUNT_RESULT=<file>`: the requests per second. `MAGPIE_RELEASE_BIN=<a magpie-server of 0.4.0>`: the tests with
//! an older server; without it they print NOT RUN.

use opentelemetry_proto::tonic::collector::trace::v1::trace_service_client::TraceServiceClient;
use opentelemetry_proto::tonic::collector::trace::v1::ExportTraceServiceRequest;
use tonic::transport::Channel;

use super::*;

const ROW: &str = "/cluster/wal/";
/// The flags of a writer that is replaced often, and cleans up often.
const QUICK: [&str; 11] = ["--s3-take-over", "--s3-ack", "bucket", "--s3-upload-interval", "1s", "--s3-lease", "4s", "--s3-gc-grace", "2s", "--s3-gc-interval", "300ms"];
/// No upload but the ones of a start, of the first commit after it and of a stop: every other write is in the log alone.
const RARE: [&str; 4] = ["--s3-upload-interval", "1h", "--s3-lease", "4h"];

fn quick_with<'a>(more: &[&'a str]) -> Vec<&'a str> {
    [&QUICK[..], more].concat()
}

fn env_number(name: &str, default: u64) -> u64 {
    std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(default)
}

/// Writes the counts of a test into the file that the variable `name` names.
fn result_file(name: &str, counts: &Value) -> Res<()> {
    match std::env::var_os(name) {
        Some(path) => std::fs::write(&path, format!("{}\n", serde_json::to_string_pretty(counts).map_err(s)?)).map_err(s),
        None => Ok(()),
    }
}

// ---------- clients ----------

/// The HTTP and the gRPC port of a server.
type Ports = (u16, u16);

fn ports(srv: &Srv) -> Res<Ports> {
    srv.output().lines().find_map(common::ports).ok_or_else(|| "the start message names no ports".into())
}

/// A gRPC client on one connection.
struct Grpc {
    rt: tokio::runtime::Runtime,
    to: Option<(u16, TraceServiceClient<Channel>)>,
}

impl Grpc {
    fn new() -> Res<Grpc> {
        Ok(Grpc { rt: tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(s)?, to: None })
    }

    fn put(&mut self, port: u16, op: &Op) -> Res<()> {
        let req: ExportTraceServiceRequest = serde_json::from_value(request(op).1).map_err(s)?;
        let to = self.to.take().filter(|(p, _)| *p == port);
        let (client, answer) = self.rt.block_on(async {
            let mut client = match to {
                Some((_, c)) => c,
                None => TraceServiceClient::connect(format!("http://127.0.0.1:{port}")).await.map_err(|_| "gRPC: no connection".to_string())?,
            };
            let answer = tokio::time::timeout(Duration::from_secs(120), client.export(req)).await.map_err(|_| "gRPC: no answer".to_string())?;
            Ok::<_, String>((client, answer))
        })?;
        let answer = answer.map_err(|e| format!("gRPC {:?}: {}", e.code(), e.message()))?;
        self.to = Some((port, client));
        match answer.into_inner().partial_success {
            Some(p) if p.rejected_spans > 0 => Err(format!("gRPC: spans refused: {}", p.error_message)),
            _ => Ok(()),
        }
    }
}

struct Client {
    writes: Writes,
    grpc: Option<Grpc>,
    /// The writes that got a success answer.
    ops: Vec<Op>,
    /// The write that was sent and has none. It goes again before any other.
    open: Option<Op>,
    purges: u64,
    /// Answers that were no success.
    failures: u64,
}

impl Client {
    fn send(&mut self, to: Ports, op: &Op) -> Res<()> {
        match (&mut self.grpc, op) {
            (Some(g), Op::Put { .. }) => g.put(to.1, op),
            _ => send(to.0, op),
        }
    }

    /// Sends one write after another, each to one of the servers in `to`, until `stop`.
    fn run(&mut self, to: &Mutex<Vec<Ports>>, stop: &AtomicBool) {
        while !stop.load(Relaxed) {
            let all = to.lock().unwrap().clone();
            let Some(port) = all.get(self.writes.rng.below(all.len() as u64) as usize).copied() else {
                std::thread::sleep(Duration::from_millis(5));
                continue;
            };
            if self.open.is_none() && self.writes.rng.below(50) == 0 {
                self.purges += u64::from(http(port.0, "POST", "/v1/purge", Some(&json!({}))).is_ok_and(|(code, _)| code == 200));
                continue;
            }
            let op = self.open.take().unwrap_or_else(|| self.writes.next());
            self.open = Some(op.clone());
            match self.send(port, &op) {
                Ok(()) => {
                    self.ops.push(op);
                    self.open = None;
                }
                Err(_) => {
                    self.failures += 1;
                    std::thread::sleep(Duration::from_millis(20));
                }
            }
        }
    }
}

/// `n` clients. Their traces are apart: client `k` makes the traces from `k` million on.
fn clients(n: u64, seed: u64) -> Res<Vec<Client>> {
    (0..n)
        .map(|k| {
            let mut writes = Writes::new(seed.wrapping_mul(0x9E37_79B9).wrapping_add(k * 7919 + 1), 120);
            writes.next_trace = k * 1_000_000;
            Ok(Client { writes, grpc: if k % 2 == 1 { Some(Grpc::new()?) } else { None }, ops: Vec::new(), open: None, purges: 0, failures: 0 })
        })
        .collect()
}

/// Runs the clients until `work` returns.
fn while_they_send<T>(clients: &mut [Client], to: &Mutex<Vec<Ports>>, work: impl FnOnce() -> T) -> T {
    let stop = AtomicBool::new(false);
    std::thread::scope(|scope| {
        for c in clients.iter_mut() {
            let stop = &stop;
            scope.spawn(move || c.run(to, stop));
        }
        // Also when `work` panics: the scope waits for the clients.
        struct Stop<'a>(&'a AtomicBool);
        impl Drop for Stop<'_> {
            fn drop(&mut self) {
                self.0.store(true, Relaxed);
            }
        }
        let _stop = Stop(&stop);
        work()
    })
}

/// What the store must hold: the answered writes of all clients.
fn told(clients: &[Client]) -> State {
    clients.iter().flat_map(|c| state(&c.ops)).collect()
}

fn answered(clients: &[Client]) -> u64 {
    clients.iter().map(|c| c.ops.len() as u64).sum()
}

/// The spans of `st` that `srv` does not have.
fn missing(srv: &Srv, st: &State) -> Res<u64> {
    let found = srv.post("/v1/traces/find", &json!({"limit": 10000}))?;
    let have: BTreeMap<&str, u64> = found["traces"].as_array().into_iter().flatten().filter_map(|t| Some((t["traceId"].as_str()?, t["spanCount"].as_u64()?))).collect();
    Ok(st.iter().map(|(t, trace)| (trace.spans.len() as u64).saturating_sub(have.get(trace_id(*t).as_str()).copied().unwrap_or(0))).sum())
}

/// The store of `srv` is exactly the answered writes. A write with no answer goes again first (it may be there or not).
/// A query sees a write after the next commit of the index, so a store that is not there yet is looked at again.
fn exactly_the_answered(srv: &Srv, clients: &mut [Client], what: &str) -> Res<Value> {
    let to = ports(srv)?;
    for c in clients.iter_mut() {
        if let Some(op) = c.open.take() {
            c.send(to, &op).map_err(|e| format!("{what}: a write that is sent again: {e}"))?;
            c.ops.push(op);
        }
    }
    let st = told(clients);
    let end = Instant::now() + Duration::from_secs(20 * scale());
    loop {
        match check(srv, &st, 60, what) {
            Err(_) if Instant::now() < end => std::thread::sleep(Duration::from_millis(100)),
            Err(e) => return Err(format!("{e}. Answered spans that are missing: {}", missing(srv, &st)?)),
            ok => return ok,
        }
    }
}

// ---------- kills ----------

/// Faults on the way to the bucket, at random places of the requests to come: answers that are lost after the service did
/// the request, requests that never arrive, and late ones.
fn some_faults(proxy: &Proxy, rng: &mut Rng) -> Vec<RuleId> {
    (0..1 + rng.below(4))
        .map(|_| {
            let fault = match rng.below(6) {
                0 | 1 => Fault::Lose,
                2 => Fault::done_then_internal_error(),
                3 => Fault::Cut,
                4 => Fault::slow_down(),
                _ => Fault::Delay(Duration::from_millis(50 + rng.below(900))),
            };
            let part = if rng.below(4) == 0 { MANIFEST } else { ROW };
            proxy.add(Rule::on("PUT", part, fault).skip(rng.below(8)).times(1 + rng.below(3)))
        })
        .collect()
}

/// Kills a server at a random moment, again and again, mostly with its whole folder; the next one starts on an empty folder
/// from the bucket. Some rounds: the kill comes in the start; the folder stays; the way to the bucket has faults. The store
/// must be exactly the answered writes, after each third kill and at the end.
pub fn lost_disks_lose_no_answered_write(env: &Env) -> Res<Value> {
    let kills = env_number("S3_ACK_KILLS", 24);
    let seed = env_number("S3_ACK_SEED", 1);
    let mut rng = Rng(0x0005_AFE5_AFE5_AFE5 ^ seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let (mut lost_disks, mut in_a_start, mut same_disk, mut faults, mut looks) = (0u64, 0u64, 0u64, 0u64, 0u64);
    let (mut writes, mut purges, mut failures, mut deletes, mut stores) = (0u64, 0u64, 0u64, 0u64, 0u64);
    let mut sent_again = 0;
    while lost_disks + in_a_start < kills {
        // Not all kills on one store: a check reads at most 10,000 traces.
        let p = format!("ack-kills-{stores}");
        let proxy = env.proxy()?;
        let interval = ["200ms", "1500ms"][stores as usize % 2];
        let args = quick_with(&["--s3-upload-interval", interval]);
        let mut all = clients(12, seed * 1000 + stores)?;
        let mut dir = env.dir(&format!("{p}-0"));
        let store_ends = (lost_disks + in_a_start + 40).min(kills);
        for round in 0.. {
            let last = lost_disks + in_a_start >= store_ends;
            let name = format!("{p}-w{round}");
            let rules = if rng.below(2) == 0 && !last { some_faults(&proxy, &mut rng) } else { Vec::new() };
            if !last && rng.below(5) == 0 {
                // Killed somewhere in its start.
                let srv = Srv::start_bin(env, Path::new(env!("CARGO_BIN_EXE_magpie-server")), Some(&proxy.endpoint()), &name, &p, &[&["--dir", dir.to_str().ok_or("a path")?, "--durability", "os"], &args[..]].concat(), &[])?;
                std::thread::sleep(Duration::from_millis(rng.below(500)));
                srv.kill();
                proxy.clear();
                in_a_start += 1;
                let _ = std::fs::remove_dir_all(&dir);
                dir = env.dir(&format!("{p}-{}", round + 1));
                continue;
            }
            let srv = Srv::writer_at(env, Some(&proxy.endpoint()), &name, &p, &dir, &args).map_err(|e| format!("{p}, round {round}: the server did not start: {e}"))?;
            if last || round % 3 == 0 {
                if last {
                    proxy.clear();
                }
                exactly_the_answered(&srv, &mut all, &format!("{p}, seed {seed}, start {round}"))?;
                looks += 1;
            }
            if last {
                srv.stop()?;
                break;
            }
            let to = Mutex::new(vec![ports(&srv)?]);
            let life = Duration::from_millis(rng.below(1400) * scale());
            sent_again += while_they_send(&mut all, &to, || {
                std::thread::sleep(life);
                let again = srv.storage().map_or(0, |v| v["log"]["sentAgain"].as_u64().unwrap_or(0));
                srv.kill();
                to.lock().unwrap().clear();
                again
            });
            faults += rules.iter().map(|r| proxy.fired(*r)).sum::<u64>();
            proxy.clear();
            if rng.below(4) == 0 {
                same_disk += 1;
            } else {
                lost_disks += 1;
                std::fs::remove_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
                dir = env.dir(&format!("{p}-{}", round + 1));
            }
        }
        writes += answered(&all);
        deletes += all.iter().flat_map(|c| &c.ops).filter(|op| matches!(op, Op::Delete { .. })).count() as u64;
        purges += all.iter().map(|c| c.purges).sum::<u64>();
        failures += all.iter().map(|c| c.failures).sum::<u64>();
        stores += 1;
    }
    ensure!(writes >= 5 * kills && deletes > 0, "{writes} writes and {deletes} deletes were answered in {kills} kills: too few to test anything");
    let out = json!({
        "test": "ack_lost_disks_lose_no_answered_write", "flag": "--s3-ack bucket", "service": env.service(), "seed": seed, "stores": stores,
        "killsWithTheDiskLost": lost_disks + in_a_start, "ofThoseInTheStart": in_a_start, "killsWithTheDiskKept": same_disk,
        "answeredWrites": writes, "ofThoseDeletes": deletes, "answeredPurges": purges, "answersThatWereNoSuccess": failures,
        "faultsMade": faults, "logObjectsSentAgain": sent_again, "wholeStoreChecks": looks,
        "answeredWritesLost": 0, "writesTwice": 0, "deletedTracesBack": 0,
    });
    result_file("S3_ACK_RESULT", &out)?;
    Ok(out)
}

/// The control: the same clients and the same kills, and a server without the option. It must lose answered writes: else
/// the test above shows nothing.
pub fn the_same_kills_with_the_option_off_lose_writes(env: &Env) -> Res<Value> {
    let kills = env_number("S3_ACK_OFF_KILLS", 6);
    let mut rng = Rng(0x0FF0_0FF0_0FF1);
    let mut rounds = Vec::new();
    for round in 0..kills {
        let p = format!("ack-off-{round}");
        let args = ["--s3-take-over", "--s3-upload-interval", "1500ms"];
        let dir = env.dir(&format!("{p}-a"));
        let srv = Srv::writer(env, &format!("{p}-a"), &p, &dir, &args)?;
        let mut all = clients(12, 77 + round)?;
        let to = Mutex::new(vec![ports(&srv)?]);
        while_they_send(&mut all, &to, || {
            std::thread::sleep(Duration::from_millis((300 + rng.below(1100)) * scale()));
            srv.kill();
            to.lock().unwrap().clear();
        });
        std::fs::remove_dir_all(&dir).map_err(s)?;
        let next = Srv::writer(env, &format!("{p}-b"), &p, &env.dir(&format!("{p}-b")), &args)?;
        let st = told(&all);
        rounds.push(json!({"answeredWrites": answered(&all), "answeredSpans": st.values().map(|t| t.spans.len()).sum::<usize>(), "answeredSpansLost": missing(&next, &st)?}));
        next.stop()?;
    }
    let lost: u64 = rounds.iter().map(|r| r["answeredSpansLost"].as_u64().unwrap_or(0)).sum();
    ensure!(lost > 0, "a server without the option lost nothing in {kills} kills with the disk lost: the kills test nothing");
    let out = json!({"test": "ack_the_same_kills_with_the_option_off_lose_writes", "flag": "--s3-ack disk (the default)", "uploadInterval": "1500ms", "service": env.service(), "kills": kills, "answeredSpansLost": lost, "rounds": rounds});
    result_file("S3_ACK_OFF_RESULT", &out)?;
    Ok(json!({"kills": kills, "answeredSpansLost": lost}))
}

/// `main` of a child of this test program: a start of a writer that ends right after its step `a[3]` (0: never). `a[4]`: the
/// mode. Its exit code: 86 stopped at its step, 0 it served.
pub fn child_main() -> ! {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let run = || -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let b = Bucket::open(&a[0], Some(a[1].as_str()).filter(|e| !e.is_empty()))?;
        magpie_s3::testing::SAY_STEPS.store(true, Relaxed);
        magpie_s3::testing::STOP_AT.store(a[3].parse()?, Relaxed);
        let ack = if a[4] == "bucket" { magpie_s3::Ack::Bucket } else { magpie_s3::Ack::Disk };
        let opts = magpie_s3::WriterOptions { ack, upload_interval: Duration::from_secs(3600), lease: Duration::from_secs(14_400), ..quick() };
        let (store, up) = magpie_s3::prepare(&b, Path::new(&a[2]), opts)?.open(magpiedb::Options { durability: magpiedb::Durability::Os, ..Default::default() })?;
        std::mem::forget((store, up));
        Ok(())
    };
    let res = run();
    if let Err(e) = &res {
        println!("{e}");
    }
    std::process::exit(i32::from(res.is_err()));
}

/// A start that ends right after each of its steps, on a lost disk, on its own disk, and with the option off; the next
/// start (on the folder that it left, or on an empty one) has every answered write.
pub fn a_start_killed_at_each_step(env: &Env) -> Res<Value> {
    let mut seen = BTreeMap::new();
    for (what, own_disk, ack) in [("first", true, "bucket"), ("empty", false, "bucket"), ("own", true, "bucket"), ("off", false, "disk"), ("off-own", true, "disk")] {
        let args = quick_with(&RARE);
        let mut writes = Writes::new(5, 200);
        let mut steps = 0;
        for stop_at in 1.. {
            // Each file of a download is a step. So each round has a store of its own: one store for all rounds grew with
            // them, and on a slow machine (fewer merges) its files came faster than this count.
            ensure!(stop_at < 100, "{what}: a start with more than 100 steps");
            let p = format!("ack-steps-{what}-{stop_at}");
            let mut ops: Vec<Op> = Vec::new();
            let mut dir = env.dir(&p);
            if what != "first" {
                // A server that stops, so its files and a manifest are in the bucket. Then one that dies: its writes are in
                // the log of the bucket alone.
                for dies in [false, true] {
                    let srv = Srv::writer(env, &format!("{p}-a{}", u8::from(dies)), &p, &dir, &args)?;
                    for _ in 0..3 {
                        ops.push(srv.write(writes.new_trace())?);
                    }
                    if dies {
                        srv.kill();
                    } else {
                        srv.stop()?;
                    }
                }
            }
            if !own_disk {
                let _ = std::fs::remove_dir_all(&dir);
                dir = env.dir(&format!("{p}-lost"));
            }
            let kid = Command::new(std::env::current_exe().map_err(s)?)
                .env("MAGPIE_S3_ACK_CHILD", "1")
                .envs(env.planted.as_ref().map(|bug| ("MAGPIE_S3_PLANT", bug)))
                .args([&env.url(&p), env.endpoint.as_deref().unwrap_or(""), &dir.to_string_lossy(), &stop_at.to_string(), ack])
                .output()
                .map_err(s)?;
            let said = String::from_utf8_lossy(&kid.stdout).into_owned();
            let code = kid.status.code().unwrap_or(-1);
            ensure!(code == magpie_s3::testing::STOPPED || code == 0, "{what}, step {stop_at}: the start ended with {code}: {said} {}", String::from_utf8_lossy(&kid.stderr));
            // The next start: on what is left, and every other time on an empty folder.
            if stop_at % 2 == 0 {
                let _ = std::fs::remove_dir_all(&dir);
                dir = env.dir(&format!("{p}-next"));
            }
            let at = said.lines().last().unwrap_or("").to_string();
            let srv = Srv::writer(env, &format!("{p}-b"), &p, &dir, &args).map_err(|e| format!("{what}: after a start that ended at {at:?}: {e}"))?;
            if what == "first" {
                let op = srv.write(writes.new_trace())?;
                srv.kill();
                let next = Srv::writer(env, &format!("{p}-c"), &p, &env.dir(&format!("{p}-empty")), &args)?;
                check(&next, &state(&[op]), 10, &format!("a first start that ended at {at:?}"))?;
            } else {
                check(&srv, &state(&ops), 100, &format!("{what}: after a start that ended at {at:?}"))?;
                srv.kill();
            }
            steps = stop_at;
            if code == 0 {
                break;
            }
        }
        seen.insert(what, steps);
    }
    ensure!(seen["empty"] > 5 && seen["off"] > 5, "too few steps: {seen:?}");
    Ok(json!({"stepsOfAStart": seen}))
}

// ---------- two writers ----------

fn signal(srv: &Srv, name: &str) -> Res<()> {
    let ok = Command::new("kill").args([name, &srv.child.id().to_string()]).status().map_err(s)?.success();
    ensure!(ok, "kill {name}");
    Ok(())
}

/// The process of a server that lost its store ends by itself with exit code 3.
fn ends_as_replaced(srv: &mut Srv, what: &str) -> Res<()> {
    let mut code = None;
    wait_for(&format!("{what}: the end of the server that lost the store"), 30, || {
        code = srv.child.try_wait().map_err(s)?;
        Ok(code.is_some())
    })?;
    ensure!(code.and_then(|c| c.code()) == Some(3), "{what}: the server that lost the store ended with {code:?}: {}", srv.output());
    Ok(())
}

/// Servers that take the store from each other with `--s3-take-over`, under clients that send to both: the one before must
/// answer no write after the next one started, or that write is lost. Every other time it is paused (SIGSTOP) with writes
/// on their way, wakes up seconds later, after a cleanup, and ends by itself.
pub fn servers_that_take_the_store_from_each_other(env: &Env) -> Res<Value> {
    let p = "ack-take-over";
    let args = quick_with(&["--s3-upload-interval", "300ms"]);
    let mut all = clients(12, 31)?;
    let mut now = Srv::writer(env, "ack-take-0", p, &env.dir("ack-take-0"), &args)?;
    let to = Mutex::new(vec![ports(&now)?]);
    let (rounds, mut paused_late) = (8, 0);
    let probes = while_they_send(&mut all, &to, || -> Res<Vec<Value>> {
        let mut probes = Vec::new();
        for round in 1..=rounds {
            pause(700);
            let mut paused = round % 2 == 0;
            if paused {
                to.lock().unwrap().clear();
                signal(&now, "-STOP")?;
            }
            let name = format!("ack-take-{round}");
            let next = std::thread::scope(|scope| -> Res<Srv> {
                let next = scope.spawn(|| Srv::writer(env, &name, p, &env.dir(&name), &args));
                // The new one claims the store between two manifests of the old one, 0.3 s apart. On a busy disk a claim takes
                // longer than that (seen: 18 tries of 20, 27 s). Then the old one is paused, as if a person had stopped it.
                let end = Instant::now() + Duration::from_secs(10);
                while !paused && !next.is_finished() && Instant::now() < end {
                    std::thread::sleep(Duration::from_millis(20));
                }
                if !paused && !next.is_finished() {
                    to.lock().unwrap().clear();
                    paused = signal(&now, "-STOP").is_ok(); // no: it lost the store meanwhile, and ended
                    paused_late += 1;
                }
                next.join().map_err(|_| "a panic")?
            })?;
            to.lock().unwrap().push(ports(&next)?);
            let mut old = std::mem::replace(&mut now, next);
            if paused {
                pause(3000); // longer than the grace time and some cleanups
                signal(&old, "-CONT")?;
            }
            // It may be gone already: then there is no answer.
            let probe = Op::Put { trace: 90_000_000 + round, spans: vec![(0, "a write to the server that was replaced".into())] };
            let answer = send(old.port, &probe);
            ensure!(answer.is_err(), "round {round}: the server that was replaced answered a write");
            probes.push(json!(answer.unwrap_err().chars().take(60).collect::<String>()));
            ends_as_replaced(&mut old, &format!("round {round}"))?;
            let gone = ports(&old)?;
            to.lock().unwrap().retain(|p| *p != gone);
        }
        Ok(probes)
    })?;
    let store = exactly_the_answered(&now, &mut all, "after the take-overs")?;
    // A server that gets no write finds out by its next manifest, and ends too.
    let next = Srv::writer(env, "ack-take-idle", p, &env.dir("ack-take-idle"), &args)?;
    ends_as_replaced(&mut std::mem::replace(&mut now, next), "a server with no writes")?;
    now.stop()?;
    Ok(json!({"takeOvers": rounds, "pausedLate": paused_late, "answeredWrites": answered(&all), "probes": probes, "store": store}))
}

// ---------- a bucket that is away ----------

/// The bucket takes no log object: a write waits, then gets a 503 (gRPC: UNAVAILABLE) and never a success; a delete
/// waits for its manifest; reads go on; the status says it. When the bucket is back, writes are answered again. A stop
/// while the bucket is away ends the process, with an exit code that says so.
pub fn a_bucket_that_is_away(env: &Env) -> Res<Value> {
    let p = "ack-away";
    let proxy = env.proxy()?;
    let dir = env.dir(p);
    let srv = Srv::writer_at(env, Some(&proxy.endpoint()), p, p, &dir, &quick_with(&["--s3-upload-interval", "300ms"]))?;
    let mut writes = Writes::new(8, 300);
    let first = srv.write(writes.new_trace())?;
    let away = proxy.add(Rule::on("PUT", ROW, Fault::Cut));
    let (port, grpc) = ports(&srv)?;
    let (over_http, over_grpc) = (writes.new_trace(), writes.new_trace());
    let t = Instant::now();
    std::thread::scope(|scope| -> Res<()> {
        let h = scope.spawn(|| http(port, "POST", "/v1/traces", Some(&request(&over_http).1)));
        let g = scope.spawn(|| Grpc::new()?.put(grpc, &over_grpc));
        // (Before the first error shows, the object is sent a few times.)
        wait_for("a status that says that the bucket is away", 20, || {
            let log = srv.storage()?["log"].clone();
            Ok(log["state"] == "retrying" && log["lastError"].is_string() && log["waitingMs"].as_u64() > Some(500))
        })?;
        ensure!(count_of(&srv, json!({"traceId": trace_id(0)}))? > 0, "a read while the bucket is away");
        let (code, v) = h.join().map_err(|_| "a panic")??;
        ensure!(code == 503 && v.to_string().contains("BUCKET_SLOW"), "OTLP/HTTP while the bucket is away: {code} {v}");
        let e = g.join().map_err(|_| "a panic")?;
        ensure!(matches!(&e, Err(e) if e.contains("Unavailable") && e.contains("BUCKET_SLOW")), "gRPC while the bucket is away: {e:?}");
        Ok(())
    })?;
    let waited = t.elapsed().as_secs();
    ensure!((5..60).contains(&waited), "the writes waited {waited} s");
    // Memory: 48 writes of 6 MiB at once. At most 16 of them are in memory; the others get a 503 or a 429.
    let big = Op::Put { trace: 70_000_000, spans: vec![(0, "x".repeat(6 << 20))] };
    let body = request(&big).1;
    let codes = std::thread::scope(|scope| {
        let all: Vec<_> = (0..48).map(|_| scope.spawn(|| http(port, "POST", "/v1/traces", Some(&body)).map_or(0, |r| r.0))).collect();
        pause(4000);
        let kib = Command::new("ps").args(["-o", "rss=", "-p", &srv.child.id().to_string()]).output().ok().and_then(|o| String::from_utf8_lossy(&o.stdout).trim().parse::<u64>().ok());
        let codes: Vec<u16> = all.into_iter().map(|t| t.join().unwrap_or(1)).collect();
        (codes, kib.unwrap_or(0) / 1024)
    });
    ensure!(codes.0.iter().all(|c| [429, 503].contains(c)), "48 large writes while the bucket is away: {:?}", codes.0);
    ensure!(codes.1 < 1200, "the server takes {} MiB of memory with 48 writes of 6 MiB that wait", codes.1);
    // Back: the writes that waited go in, and new ones are answered.
    proxy.remove(away);
    let again = [srv.write(over_http)?, srv.write(over_grpc)?, srv.write(big)?];
    let st = state(&[vec![first.clone()], again.to_vec()].concat());
    wait_for("the writes in a query", 20, || Ok(check(&srv, &st, 10, "after the bucket was away").is_ok()))?;
    ensure!(srv.storage()?["log"]["state"] == "ok", "the status after the bucket came back: {}", srv.storage()?["log"]);
    // A stop while the bucket is away.
    proxy.add(Rule::on("PUT", "", Fault::Cut));
    let late = writes.new_trace();
    let (t, port) = (Instant::now(), srv.port);
    let answer = std::thread::spawn(move || send(port, &late));
    pause(500);
    let mut srv = srv;
    signal(&srv, "-TERM")?;
    let mut code = None;
    wait_for("the end of the server", 60, || {
        code = srv.child.try_wait().map_err(s)?;
        Ok(code.is_some())
    })?;
    ensure!(code.and_then(|c| c.code()) == Some(1), "a stop while the bucket is away ended with {code:?}: {}", srv.output());
    ensure!(answer.join().map_err(|_| "a panic")?.is_err(), "a write was answered while the bucket was away");
    let stop = t.elapsed().as_secs();
    let next = Srv::writer(env, "ack-away-next", p, &env.dir("ack-away-next"), &QUICK)?;
    check(&next, &st, 10, "from the bucket").or_else(|e| if missing(&next, &st)? == 0 { Ok(Value::Null) } else { Err(e) })?;
    Ok(json!({"aWriteWaitedSeconds": waited, "memoryMiB": codes.1, "stopSeconds": stop}))
}

/// One lost answer, one conflict and one late request on each kind of log object: the write is answered once it is there,
/// it is in the store once, and the server lives on.
pub fn lost_answers_of_the_log(env: &Env) -> Res<Value> {
    let p = "ack-answers";
    let proxy = env.proxy()?;
    let mut ops = Vec::new();
    let mut writes = Writes::new(12, 200);
    let mut cases = 0;
    for kind in ["records", "close", "start"] {
        for (how, fault) in [("done, then 500", Fault::done_then_internal_error()), ("done, then a reset", Fault::Lose), ("409, nothing made", Fault::conflict()), ("never there", Fault::Cut), ("5 s late", Fault::Delay(Duration::from_secs(5)))] {
            cases += 1;
            let what = format!("{kind}: {how}");
            let name = format!("{p}-{cases}");
            let rule = Rule::on("PUT", ROW, fault).body_has(&format!("\"kind\":\"{kind}\"")).times(1);
            let start = || Srv::writer_at(env, Some(&proxy.endpoint()), &name, p, &env.dir(&name), &quick_with(&RARE));
            let (srv, id) = if kind == "records" {
                let srv = start()?;
                (srv, proxy.add(rule))
            } else {
                let id = proxy.add(rule);
                (start().map_err(|e| format!("{what}: {e}"))?, id)
            };
            ops.push(srv.write(writes.new_trace()).map_err(|e| format!("{what}: {e}"))?);
            ops.push(srv.write(writes.new_trace()).map_err(|e| format!("{what}: {e}"))?);
            ensure!(proxy.fired(id) >= 1, "{what}: the fault was not made");
            let log = srv.storage()?["log"].clone();
            ensure!(log["state"] == "ok", "{what}: {log}");
            ensure!(!how.starts_with("done") || kind != "records" || log["readBack"].as_u64() >= Some(1), "{what}: the lost answer was not read back: {log}");
            srv.kill();
            proxy.clear();
        }
    }
    let srv = Srv::writer(env, "ack-answers-end", p, &env.dir("ack-answers-end"), &QUICK)?;
    let store = check(&srv, &state(&ops), 100, "after the lost answers")?;
    Ok(json!({"cases": cases, "store": store}))
}

// ---------- deletes, purges, masking ----------

/// A delete and a purge are answered when a manifest that holds them is in the bucket: a server that starts from the
/// bucket after the answer shows no deleted trace, and no file of that manifest has the deleted text.
pub fn deletes_and_purges_wait_for_the_manifest(env: &Env) -> Res<Value> {
    let p = "ack-deletes";
    let proxy = env.proxy()?;
    let direct = env.bucket(p)?;
    let srv = Srv::writer_at(env, Some(&proxy.endpoint()), p, p, &env.dir(p), &quick_with(&["--s3-upload-interval", "200ms"]))?;
    let mut writes = Writes::new(3, 200);
    let ops: Vec<Op> = (0..6).map(|_| srv.write(writes.new_trace())).collect::<Res<_>>()?;
    srv.uploaded(records(&ops))?;
    let mut answers = Vec::new();
    for (path, body) in [("/v1/traces/delete", json!({"traceIds": [trace_id(2)]})), ("/v1/purge", json!({}))] {
        let held = proxy.add(Rule::on("PUT", MANIFEST, Fault::Delay(Duration::from_secs(600))));
        let port = srv.port;
        let call = std::thread::spawn(move || http(port, "POST", path, Some(&body)));
        pause(2000);
        ensure!(!call.is_finished(), "{path} was answered while its manifest was not in the bucket: {:?}", call.join());
        proxy.remove(held);
        let (code, v) = call.join().map_err(|_| "a panic")??;
        ensure!(code == 200, "{path}: {code} {v}");
        // At the answer: the newest manifest has it.
        let (m, _) = direct.newest().map_err(s)?.ok_or("no manifest")?;
        ensure!(m.wal_seq >= records(&ops) + DELETE_RECORDS, "{path} was answered, and the newest manifest ends at record {}", m.wal_seq);
        answers.push(with_deleted(&m.spans_meta)?);
    }
    ensure!(answers[1] == 0, "the purge was answered, and the newest manifest names {} segments with deleted spans", answers[1]);
    srv.kill();
    let next = Srv::writer(env, "ack-deletes-next", p, &env.dir("ack-deletes-next"), &QUICK)?;
    let left = [ops, vec![Op::Delete { trace: 2, records: DELETE_RECORDS }]].concat();
    check(&next, &state(&left), 10, "after the delete and the purge")?;
    Ok(json!({"segmentsWithDeletedSpans": answers}))
}

/// What `--retention` dropped does not come back on a lost disk: the drop is a record of the log too.
pub fn a_retention_drop_is_in_the_log(env: &Env) -> Res<Value> {
    let (p, b) = ("ack-retention", env.bucket("ack-retention")?);
    let srv = Srv::writer(env, p, p, &env.dir(p), &quick_with(&RARE))?;
    in_the_log_alone(&srv, &b, &mut Writes::new(8, 100), &mut Vec::new(), 4)?;
    srv.kill();
    // The spans of these tests are years old. The next server drops them, and its disk is lost right after.
    let srv = Srv::writer(env, "ack-retention-1", p, &env.dir("ack-retention-1"), &quick_with(&[&RARE[..], &["--retention", "30d"]].concat()))?;
    wait_for("the drop of the old spans", 60, || Ok(count_of(&srv, json!({}))? == 0))?;
    let kept = b.newest().map_err(s)?.ok_or("no manifest")?.0.wal_seq;
    let last = srv.storage()?["log"]["lastRecord"].as_u64().unwrap_or(0);
    srv.kill();
    let next = Srv::writer(env, "ack-retention-2", p, &env.dir("ack-retention-2"), &QUICK)?;
    let back = count_of(&next, json!({}))?;
    ensure!(back == 0, "{back} spans that the retention dropped are back");
    Ok(json!({"lastRecordOfTheManifest": kept, "lastRecordOfTheLog": last}))
}

/// The records of the log in the bucket are masked, and so is the store that a new server makes from them.
pub fn the_log_in_the_bucket_is_masked(env: &Env) -> Res<Value> {
    let p = "ack-mask";
    let policy = env.dir("ack-mask.json");
    std::fs::write(&policy, r#"{"rules": [{"builtin": "email"}]}"#).map_err(s)?;
    let args = quick_with(&[&RARE[..], &["--mask", policy.to_str().ok_or("a path")?]].concat());
    let srv = Srv::writer(env, p, p, &env.dir(p), &args)?;
    let mail = "qzxjvwqz.owner@example.com";
    send(srv.port, &Op::Put { trace: 1, spans: vec![(0, format!("write to {mail} about seven"))] })?;
    srv.post("/v1/scores", &json!({"scores": [{"traceId": trace_id(1), "name": "q", "value": 1.0, "comment": format!("from {mail}")}]}))?;
    srv.kill();
    let b = env.bucket(p)?;
    let mut bytes = Vec::new();
    for o in b.list("cluster/wal").map_err(s)? {
        bytes.extend_from_slice(&std::fs::read(on_minio(env, &format!("{p}/{}", o.key))?).map_err(s)?);
    }
    let has = |word: &str| bytes.windows(word.len()).any(|w| w == word.as_bytes());
    ensure!(has("about seven") && has("\"comment\""), "the log in the bucket does not hold the writes: the test tests nothing");
    ensure!(!has("qzxjvwqz"), "the log in the bucket holds the text that the policy masks");
    let next = Srv::writer(env, "ack-mask-next", p, &env.dir("ack-mask-next"), &QUICK)?; // no policy
    ensure!(count_of(&next, json!({"text": {"words": "seven"}}))? == 1 && count_of(&next, json!({"text": {"words": "qzxjvwqz"}}))? == 0, "the store from the log");
    Ok(json!({"logBytes": bytes.len()}))
}

/// The file in the data folder of the MinIO of this run that holds the bytes of object `key` (one drive, a small object:
/// its bytes are in `xl.meta`; a larger one: in its part).
fn on_minio(env: &Env, key: &str) -> Res<PathBuf> {
    ensure!(env.minio.is_some(), "this test reads the data folder of a MinIO of its own");
    let at = env.work.join("minio").join(&env.bucket).join(key);
    let part = std::fs::read_dir(&at).map_err(s)?.flatten().map(|e| e.path().join("part.1")).find(|p| p.is_file());
    Ok(part.unwrap_or_else(|| at.join("xl.meta")))
}

// ---------- the option on, off, on; what is refused ----------

/// Runs the server until it ends by itself, and returns its exit code and its output.
pub fn refused(env: &Env, bin: &Path, args: &[&str]) -> Res<(i32, String)> {
    let mut child = Command::new(bin)
        .args(["--http-addr", "127.0.0.1:0", "--grpc-addr", "127.0.0.1:0"])
        .args(args)
        .envs([("AWS_ACCESS_KEY_ID", USER), ("AWS_SECRET_ACCESS_KEY", PASS), ("AWS_REGION", "us-east-1")])
        .envs(env.planted.as_ref().map(|bug| ("MAGPIE_S3_PLANT", bug)))
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(s)?;
    let mut err = child.stderr.take().ok_or("no stderr")?;
    let text = std::thread::spawn(move || {
        let mut t = String::new();
        let _ = err.read_to_string(&mut t);
        t
    });
    let end = Instant::now() + Duration::from_secs(60 * scale());
    let code = loop {
        match child.try_wait().map_err(s)? {
            Some(code) => break code.code().unwrap_or(-1),
            None if Instant::now() > end => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("{args:?}: the server started, and it must refuse: {}", text.join().unwrap_or_default()));
            }
            None => std::thread::sleep(Duration::from_millis(20)),
        }
    };
    Ok((code, text.join().map_err(|_| "a panic")?))
}

/// Every combination of flags that cannot keep the promise is refused, with a text that says why.
pub fn flags_that_cannot_keep_the_promise(env: &Env) -> Res<Value> {
    let bin = Path::new(env!("CARGO_BIN_EXE_magpie-server"));
    let (url, dir) = (env.url("ack-flags"), env.dir("ack-flags"));
    let dir = dir.to_str().ok_or("a path")?;
    let endpoint = env.endpoint.clone().unwrap_or_default();
    let s3 = ["--s3", &url, "--s3-endpoint", &endpoint];
    let cases: Vec<(Vec<&str>, &str)> = vec![
        (vec!["--tenants-dir", dir, "--auth", "trusted-header", "--s3-ack", "bucket"], "not with --tenants-dir"),
        (vec!["--dir", dir, "--s3-ack", "bucket"], "needs --s3"),
        ([&s3[..], &["--read-only", "--cache-dir", dir, "--s3-ack", "bucket"]].concat(), "is for the writer"),
        ([&s3[..], &["--dir", dir, "--s3-ack", "bucket", "--durability", "none"]].concat(), "needs a write log"),
        ([&s3[..], &["--dir", dir, "--s3-ack", "both"]].concat(), "must be disk or bucket"),
        ([&s3[..], &["--dir", dir, "--s3-no-lifecycle-rule"]].concat(), "is for --s3-ack bucket"),
    ];
    for (args, why) in &cases {
        let (code, text) = refused(env, bin, args)?;
        ensure!(code != 0 && text.contains(why), "{args:?}: exit {code}, {text}");
    }
    ensure!(!Path::new(dir).exists() && env.bucket("ack-flags")?.list("").map_err(s)?.is_empty(), "a refused start left something");
    Ok(json!({"refused": cases.len()}))
}

/// The option on, off and on again, on lost disks: every answered write is there. After "off" the bucket is as if the option
/// had never been on. A start of the folder without the bucket, and an import into it, are refused while the bucket can
/// hold more than the folder. A read-only server sees the uploads.
pub fn on_off_and_on_again(env: &Env) -> Res<Value> {
    let p = "ack-on-off";
    let b = env.bucket(p)?;
    let bin = Path::new(env!("CARGO_BIN_EXE_magpie-server"));
    let on = quick_with(&RARE);
    let off = ["--s3-take-over", "--s3-upload-interval", "200ms"];
    let mut writes = Writes::new(41, 200);
    let mut ops: Vec<Op> = Vec::new();
    let folder = |n: u32| env.dir(&format!("{p}-{n}"));
    // A store with uploads, then the option on, on the same folder.
    let srv = Srv::writer(env, "ack-on-off-0", p, &folder(0), &off)?;
    ops.push(srv.write(writes.new_trace())?);
    srv.kill();
    let srv = Srv::writer(env, "ack-on-off-1", p, &folder(0), &on)?;
    in_the_log_alone(&srv, &b, &mut writes, &mut ops, 2)?;
    let st = srv.storage()?;
    ensure!(st["ack"] == "bucket" && st["log"]["records"].as_u64() >= Some(1), "the status with the option on: {st}");
    srv.kill();
    // The folder without its bucket.
    let dir = folder(0);
    let dir = dir.to_str().ok_or("a path")?;
    let (code, text) = refused(env, bin, &["--dir", dir])?;
    ensure!(code != 0 && text.contains("can hold answered writes that this folder lacks") && text.contains("--s3-ack disk"), "a start without the bucket: {code} {text}");
    let file = env.dir("ack-on-off.ndjson");
    std::fs::write(&file, "").map_err(s)?;
    let out = Command::new(bin).args(["import", "--dir", dir, "--format", "magpie", file.to_str().ok_or("a path")?]).output().map_err(s)?;
    ensure!(!out.status.success() && String::from_utf8_lossy(&out.stderr).contains("lacks"), "an import without the bucket: {}", String::from_utf8_lossy(&out.stderr));
    // Off, on an empty folder: the log goes into the store.
    let srv = Srv::writer(env, "ack-on-off-2", p, &folder(2), &off)?;
    check(&srv, &state(&ops), 10, "the option off, on an empty folder")?;
    ensure!(srv.storage()?["ack"] == "disk" && srv.storage()?["log"].is_null(), "the status with the option off: {}", srv.storage()?);
    ops.push(srv.write(writes.new_trace())?);
    srv.stop()?;
    let m = b.newest().map_err(s)?.ok_or("no manifest")?.0;
    ensure!(!m.log_in_use(), "after a run with the option off the manifest still says that the log is in use");
    // The folder works alone again.
    let mut alone = Command::new(bin);
    alone.arg("--dir").arg(folder(2));
    let mut alone = common::start(alone);
    let _ = alone.child.kill();
    let _ = alone.child.wait();
    // On again, twice on an empty folder; a reader.
    let srv = Srv::writer(env, "ack-on-off-3", p, &folder(3), &on)?;
    in_the_log_alone(&srv, &b, &mut writes, &mut ops, 2)?;
    srv.kill();
    let srv = Srv::writer(env, "ack-on-off-4", p, &folder(4), &quick_with(&["--s3-upload-interval", "200ms"]))?;
    check(&srv, &state(&ops), 10, "the option on again")?;
    ops.push(srv.write(writes.new_trace())?);
    srv.uploaded(records(&ops))?;
    let reader = Srv::reader(env, "ack-on-off-r", p, &env.dir("ack-on-off-cache"), &["--s3-refresh", "200ms"])?;
    check(&reader, &state(&ops), 10, "a read-only server")?;
    srv.kill();
    Ok(json!({"writes": ops.len()}))
}

/// A lifecycle rule that can delete the log stops the start, before anything is changed; so does a bucket that does not
/// tell, unless the flag says that there is no such rule.
pub fn a_lifecycle_rule_stops_the_start(env: &Env) -> Res<Value> {
    let p = "ack-rules"; // (the word "lifecycle" is only in the question: the rules of the proxy name it)
    let proxy = env.proxy()?;
    let bin = Path::new(env!("CARGO_BIN_EXE_magpie-server"));
    let (url, dir, endpoint) = (env.url(p), env.dir(p), proxy.endpoint());
    let args = ["--s3", &url, "--s3-endpoint", &endpoint, "--dir", dir.to_str().ok_or("a path")?, "--s3-ack", "bucket"];
    let rule = r#"<?xml version="1.0"?><LifecycleConfiguration><Rule><ID>all-old</ID><Status>Enabled</Status><Filter></Filter><Expiration><Days>30</Days></Expiration></Rule></LifecycleConfiguration>"#;
    proxy.add(Rule::on("GET", "lifecycle", Fault::Refuse { status: 200, body: rule.into() }));
    let (code, text) = refused(env, bin, &args)?;
    ensure!(code != 0 && text.contains("all-old") && text.contains("cluster/"), "a rule that deletes the log: {code} {text}");
    proxy.clear();
    proxy.add(Rule::on("GET", "lifecycle", Fault::Refuse { status: 403, body: magpie_s3_fault::aws_error("AccessDenied", "Access Denied") }));
    let (code, text) = refused(env, bin, &args)?;
    ensure!(code != 0 && text.contains("--s3-no-lifecycle-rule") && text.contains("s3:GetLifecycleConfiguration"), "a bucket that does not tell: {code} {text}");
    // A service that does not know the question, and never will.
    proxy.clear();
    proxy.add(Rule::on("GET", "lifecycle", Fault::Refuse { status: 501, body: magpie_s3_fault::aws_error("NotImplemented", "A header you provided implies functionality that is not implemented") }));
    let (code, text) = refused(env, bin, &args)?;
    ensure!(code != 0 && text.contains("--s3-no-lifecycle-rule") && text.contains("501"), "a bucket that cannot tell: {code} {text}");
    let left = env.bucket(p)?.manifests().map_err(s)?.len();
    ensure!(left == 0, "a refused start made {left} manifests");
    let srv = Srv::writer_at(env, Some(&endpoint), "ack-rules-ok", p, &dir, &quick_with(&["--s3-no-lifecycle-rule"]))?;
    srv.write(Writes::new(1, 50).new_trace())?;
    srv.stop()?;
    Ok(json!({"refused": 3}))
}

/// `n` more writes that the log of the bucket alone has (a server with `RARE`). The first commit after a start goes up at
/// once, so one write and its upload come before them.
pub fn in_the_log_alone(srv: &Srv, b: &Bucket, writes: &mut Writes, ops: &mut Vec<Op>, n: usize) -> Res<()> {
    ops.push(srv.write(writes.new_trace())?);
    pause(1500);
    for _ in 0..n {
        ops.push(srv.write(writes.new_trace())?);
    }
    let (m, _) = b.newest().map_err(s)?.ok_or("no manifest")?;
    ensure!(m.wal_seq + n as u64 <= records(ops), "manifest {} holds write {} of {}: the test tests nothing", m.n, m.wal_seq, records(ops));
    Ok(())
}

/// The keys under a folder of the store, sorted: `Bucket::list` has them in the order of the service.
fn keys(b: &Arc<Bucket>, folder: &str) -> Res<Vec<String>> {
    let mut keys: Vec<String> = b.list(folder).map_err(s)?.into_iter().map(|o| o.key).collect();
    keys.sort();
    Ok(keys)
}

/// A log object that is gone or cut stops the next start with a text that names it: never a store with a gap.
pub fn a_damaged_log_stops_the_start(env: &Env) -> Res<Value> {
    let p = "ack-damage";
    let b = env.bucket(p)?;
    let srv = Srv::writer(env, p, p, &env.dir(p), &quick_with(&RARE))?;
    in_the_log_alone(&srv, &b, &mut Writes::new(6, 100), &mut Vec::new(), 4)?;
    srv.kill();
    let row = keys(&b, "cluster/wal")?;
    ensure!(row.len() >= 5, "the log has {} objects", row.len());
    let gone = row[row.len() - 2].clone();
    magpie_s3::testing::delete(&b, &gone).map_err(s)?;
    let manifests = b.manifests().map_err(s)?.len();
    let endpoint = env.endpoint.clone().unwrap_or_default();
    let (url, dir) = (env.url(p), env.dir("ack-damage-next"));
    let (code, text) = refused(env, Path::new(env!("CARGO_BIN_EXE_magpie-server")), &["--s3", &url, "--s3-endpoint", &endpoint, "--dir", dir.to_str().ok_or("a path")?, "--s3-ack", "bucket", "--s3-take-over"])?;
    ensure!(code != 0 && text.contains("has a gap or damage"), "a start on a log with a gap ({gone} of {row:?} was deleted; now {:?}, {manifests} manifests): {code} {text}", keys(&b, "cluster/wal")?);
    Ok(json!({"objects": row.len()}))
}

/// A records object does not get to the bucket, and the read back does not get through either. Nothing is
/// known then, so the write is not answered. When the bucket is back the write is answered, it is in the store once,
/// the server lives on, and a server that starts from the bucket has it.
pub fn a_read_back_that_fails(env: &Env) -> Res<Value> {
    let p = "ack-read-back";
    let proxy = env.proxy()?;
    let srv = Srv::writer_at(env, Some(&proxy.endpoint()), p, p, &env.dir(p), &quick_with(&RARE))?;
    let mut writes = Writes::new(61, 200);
    let mut ops = vec![srv.write(writes.new_trace())?];
    let no_put = proxy.add(Rule::on("PUT", ROW, Fault::Cut).body_has("\"kind\":\"records\""));
    let no_read = proxy.add(Rule::on("GET", ROW, Fault::Cut));
    let (op, port) = (writes.new_trace(), srv.port);
    let (sent, answer) = (op.clone(), Arc::new(Mutex::new(None)));
    let told = answer.clone();
    std::thread::spawn(move || *told.lock().unwrap() = Some(send(port, &op).is_ok()));
    // `object_store` reads again by itself for a while. The faults stay until the read back has failed for good: the
    // status then says that the object is sent again. (Or the write was answered as saved, which is the bug.)
    let saved = || *answer.lock().unwrap() == Some(true);
    wait_for("a read back that failed", 120, || Ok(saved() || srv.storage()?["log"]["state"] == "retrying"))?;
    ensure!(proxy.fired(no_put) >= 1 && proxy.fired(no_read) >= 1, "the faults were not made: {} {}", proxy.fired(no_put), proxy.fired(no_read));
    ensure!(!saved(), "a write was answered while its object was not in the bucket, and the read back had failed");
    let said = srv.storage()?["log"]["lastError"].clone();
    proxy.remove(no_put);
    proxy.remove(no_read);
    ops.push(srv.write(sent)?);
    ops.push(srv.write(writes.new_trace())?);
    let log = srv.storage()?["log"].clone();
    ensure!(log["state"] == "ok", "{log}");
    srv.kill();
    proxy.clear();
    let next = Srv::writer(env, "ack-read-back-next", p, &env.dir("ack-read-back-next"), &QUICK)?;
    let store = check(&next, &state(&ops), 100, "after a read back that failed")?;
    Ok(json!({"store": store, "log": log, "theStatusSaid": said}))
}

/// A server was replaced and ended with exit code 3. Its supervisor starts it again on the same folder, which
/// holds writes that no manifest of its own has. The start must not go on with the folder's own log. It is refused with
/// a text that says what to do, it changes nothing in the bucket, and the server that has the store works on.
pub fn the_folder_of_a_replaced_server(env: &Env) -> Res<Value> {
    let p = "ack-replaced";
    let b = env.bucket(p)?;
    let args = quick_with(&RARE);
    let mut writes = Writes::new(71, 200);
    let mut ops: Vec<Op> = Vec::new();
    let old_dir = env.dir("ack-replaced-0");
    let mut old = Srv::writer(env, "ack-replaced-0", p, &old_dir, &args)?;
    in_the_log_alone(&old, &b, &mut writes, &mut ops, 2)?;
    let new = Srv::writer(env, "ack-replaced-1", p, &env.dir("ack-replaced-1"), &args)?;
    // It finds out with its next write.
    let probe = Op::Put { trace: 91_000_000, spans: vec![(0, "a write to the server that was replaced".into())] };
    ensure!(send(old.port, &probe).is_err(), "the server that was replaced answered a write");
    ends_as_replaced(&mut old, "the old server")?;
    in_the_log_alone(&new, &b, &mut writes, &mut ops, 2)?;
    let before = (keys(&b, "cluster/wal")?, keys(&b, "manifest")?);
    let endpoint = env.endpoint.clone().unwrap_or_default();
    let (url, dir) = (env.url(p), old_dir.to_str().ok_or("a path")?.to_string());
    let again = [&["--s3", &url, "--s3-endpoint", &endpoint, "--dir", &dir, "--durability", "os"][..], &args].concat();
    let (code, text) = refused(env, Path::new(env!("CARGO_BIN_EXE_magpie-server")), &again)?;
    ensure!(code != 0 && text.contains("empty --dir") && text.contains("Every write that was answered with --s3-ack bucket is in the bucket"), "the start of the old folder: {code} {text}");
    ensure!(before == (keys(&b, "cluster/wal")?, keys(&b, "manifest")?), "the refused start changed the bucket");
    ops.push(new.write(writes.new_trace())?);
    new.kill();
    let last = Srv::writer(env, "ack-replaced-2", p, &env.dir("ack-replaced-2"), &QUICK)?;
    let store = check(&last, &state(&ops), 100, "after the start of the old folder")?;
    Ok(json!({"exitCodeOfTheOldFolder": code, "store": store}))
}

// ---------- a release that knows nothing of the log ----------

/// The server of release 0.4.0, if the caller has it.
pub fn release() -> Res<PathBuf> {
    std::env::var_os("MAGPIE_RELEASE_BIN").map(PathBuf::from).filter(|p| p.is_file()).ok_or_else(|| "MAGPIE_RELEASE_BIN names no server of release 0.4.0".into())
}

/// The server of 0.4.0 on a bucket whose log is in use: refused, as writer and as reader, and nothing in the bucket is
/// changed. On the folder of the writer it is refused before that, by the format of the store (15 since the packs; 0.4.0
/// reads 14). After a run with the option off the log is no reason any more, and 0.4.0 is still refused, by the format,
/// and again changes nothing.
pub fn an_older_server_is_refused(env: &Env) -> Res<Value> {
    let old = release()?;
    let p = "ack-older";
    let b = env.bucket(p)?;
    let mut writes = Writes::new(17, 100);
    let mut ops = Vec::new();
    let srv = Srv::writer(env, p, p, &env.dir(p), &quick_with(&RARE))?;
    in_the_log_alone(&srv, &b, &mut writes, &mut ops, 3)?;
    srv.kill();
    let objects = || -> Res<Vec<(String, u64)>> { Ok(b.list("").map_err(s)?.into_iter().map(|o| (o.key, o.size)).collect()) };
    let before = objects()?;
    let (url, endpoint) = (env.url(p), env.endpoint.clone().unwrap_or_default());
    let (own, new, cache) = (env.dir(p), env.dir("ack-older-new"), env.dir("ack-older-cache"));
    let mut texts = Vec::new();
    for (what, dir) in [("on the folder of the writer", &own), ("on an empty folder", &new)] {
        let (code, text) = refused(env, &old, &["--s3", &url, "--s3-endpoint", &endpoint, "--dir", dir.to_str().ok_or("a path")?, "--s3-take-over"])?;
        ensure!(code != 0 && (text.contains("magpie-s3-2") || text.contains("format version 15")), "0.4.0 {what}: exit {code}, {text}");
        texts.push(text.lines().last().unwrap_or("").to_string());
    }
    let (code, text) = refused(env, &old, &["--s3", &url, "--s3-endpoint", &endpoint, "--read-only", "--cache-dir", cache.to_str().ok_or("a path")?])?;
    ensure!(code != 0 && text.contains("magpie-s3-2"), "0.4.0 as a reader: exit {code}, {text}");
    // (A probe object of the start check may be there: it is under `probe/`.)
    let after: Vec<_> = objects()?.into_iter().filter(|(k, _)| !k.starts_with("probe")).collect();
    ensure!(after == before, "0.4.0 changed the bucket: {before:?} and then {after:?}");
    // Off with this build, then the older one.
    let srv = Srv::writer(env, "ack-older-off", p, &env.dir("ack-older-off"), &["--s3-take-over"])?;
    check(&srv, &state(&ops), 10, "the option off")?;
    srv.stop()?;
    let formats: Vec<_> = b.manifests().map_err(s)?.into_iter().map(|(n, _)| (n, b.manifest(n).map(|m| (m.format, m.wal_seq)).map_err(s))).collect();
    ensure!(formats.last().is_some_and(|(_, m)| m.as_ref().is_ok_and(|m| m.0 == "magpie-s3-1")), "the manifests after a run with the option off: {formats:?}");
    let before = objects()?;
    let last = env.dir("ack-older-last");
    let (code, text) = refused(env, &old, &["--s3", &url, "--s3-endpoint", &endpoint, "--dir", last.to_str().ok_or("a path")?, "--s3-take-over"])?;
    ensure!(code != 0 && !text.contains("magpie-s3-2"), "0.4.0 after the option was off: exit {code}, {text}");
    texts.push(text.lines().last().unwrap_or("").to_string());
    let after: Vec<_> = objects()?.into_iter().filter(|(k, _)| !k.starts_with("probe")).collect();
    let before: Vec<_> = before.into_iter().filter(|(k, _)| !k.starts_with("probe")).collect();
    ensure!(after == before, "0.4.0 changed the bucket after the option was off: {before:?} and then {after:?}");
    Ok(json!({"refused": texts}))
}

/// With the option off, this build and 0.4.0 send the same requests for the same work, and leave the same kinds of objects
/// and manifests with the same fields.
pub fn off_is_as_the_release_before(env: &Env) -> Res<Value> {
    let old = release()?;
    let mut both = Vec::new();
    for (bin, p) in [(old.as_path(), "ack-off-old"), (Path::new(env!("CARGO_BIN_EXE_magpie-server")), "ack-off-new")] {
        let proxy = env.proxy()?;
        // One upload in a run, at its stop: the requests do not depend on the time.
        let run = |name: &str, dir: &Path| Srv::start_bin(env, bin, Some(&proxy.endpoint()), name, p, &["--dir", dir.to_str().ok_or("a path")?, "--durability", "os", "--s3-upload-interval", "1h", "--s3-lease", "2h", "--s3-gc-interval", "1h", "--s3-take-over"], &[])?.served(name);
        let mut writes = Writes::new(9, 200);
        for round in 0..3 {
            let name = format!("{p}-{round}");
            let srv = run(&name, &env.dir(&format!("{p}-{}", round / 2)))?;
            for _ in 0..3 {
                srv.write(writes.new_trace())?;
            }
            pause(1500); // the commit of these writes
            srv.stop()?;
        }
        // Every request: its verb and the kind of its key (numbers, ids and file names differ from run to run).
        let mut kinds: BTreeMap<String, u64> = BTreeMap::new();
        for r in proxy.seen() {
            let key = r.target.split('?').next().unwrap_or("");
            let kind = ["manifest", "seg", "probe", "cluster"].into_iter().find(|k| key.contains(&format!("/{k}/"))).unwrap_or(if r.target.contains("lifecycle") { "lifecycle" } else { "list or batch" });
            let ext = if kind == "seg" { key.rsplit('.').next().unwrap_or("") } else { "" };
            *kinds.entry(format!("{} {kind} {ext}", r.method)).or_default() += 1;
        }
        let b = env.bucket(p)?;
        let names: Vec<String> = b.manifests().map_err(s)?.into_iter().map(|(n, _)| n.to_string()).collect();
        let mut fields = BTreeSet::new();
        for (n, _) in b.manifests().map_err(s)? {
            let m: Value = serde_json::to_value(b.manifest(n).map_err(s)?).map_err(s)?;
            fields.extend(m.as_object().into_iter().flatten().map(|(k, v)| if k == "format" { format!("{k}={v}") } else { k.clone() }));
        }
        both.push((kinds, names, fields));
    }
    ensure!(both[0].1 == both[1].1 && both[0].2 == both[1].2, "manifests: {:?} and {:?}, {:?} and {:?}", both[0].1, both[1].1, both[0].2, both[1].2);
    ensure!(both[0].0 == both[1].0, "the requests of 0.4.0 and of this build differ:\n{:?}\n{:?}", both[0].0, both[1].0);
    ensure!(!both[1].0.keys().any(|k| k.contains("cluster") || k.contains("lifecycle")), "a server with the option off asked for the log: {:?}", both[1].0);
    Ok(json!({"requests": both[1].0}))
}

// ---------- counts ----------

/// How many requests a second a server sends to the bucket: with many clients that write as fast as they can, and with none.
/// Counts, no times.
pub fn requests_per_second(env: &Env) -> Res<Value> {
    let seconds = env_number("S3_ACK_COUNT_SECONDS", 8);
    let mut out = serde_json::Map::new();
    for (ack, log) in [("bucket", true), ("disk", false)] {
        let p = format!("ack-count-{ack}");
        // The defaults of the server, but for the mode.
        let srv = Srv::writer(env, &p, &p, &env.dir(&p), &["--s3-ack", ack])?;
        let wire = || -> Res<BTreeMap<String, u64>> { Ok(srv.storage()?["wire"].as_object().into_iter().flatten().filter_map(|(k, v)| Some((k.clone(), v.as_u64()?))).collect()) };
        let during = |from: &BTreeMap<String, u64>, to: &BTreeMap<String, u64>| -> BTreeMap<String, u64> { to.iter().map(|(k, v)| (k.clone(), v - from.get(k).unwrap_or(&0))).filter(|(_, n)| *n > 0).collect() };
        let mut all = clients(64, 3)?;
        let to = Mutex::new(vec![ports(&srv)?]);
        let objects = || -> Res<u64> { Ok(srv.storage()?["log"]["objects"].as_u64().unwrap_or(0)) };
        // Counted while all of them send, from a moment after the first ones to one before the last ones.
        let counted = while_they_send(&mut all, &to, || -> Res<_> {
            pause(1000);
            let (a, first, t) = (wire()?, objects()?, Instant::now());
            std::thread::sleep(Duration::from_secs(seconds));
            let (last, took) = (objects()?, t.elapsed().as_secs_f64());
            Ok((during(&a, &wire()?), last - first, took))
        });
        let (under_load, objects, took) = counted?;
        ensure!(log == (objects > 0) && objects as f64 <= took * 4.0 + 1.0, "{objects} log objects in {took} s: at most 4 a second");
        // The last upload of the load, and the one of the merges after it (one upload interval later): then nothing to do.
        srv.uploaded(srv.storage()?["localWalSeq"].as_u64().unwrap_or(0))?;
        std::thread::sleep(Duration::from_secs(25));
        let c = wire()?;
        std::thread::sleep(Duration::from_secs(seconds));
        let d = wire()?;
        let idle = during(&c, &d);
        ensure!(idle.values().sum::<u64>() <= 2 + seconds / 10, "an idle server sent {idle:?} in {seconds} s");
        out.insert(ack.into(), json!({"clients": 64, "seconds": seconds, "answeredWrites": answered(&all), "requestsUnderLoad": under_load, "secondsUnderLoad": took, "logObjects": objects, "requestsWhenIdle": idle}));
        srv.kill();
    }
    let out = json!({"test": "ack_requests_per_second", "what": "requests of the server to the bucket, with the default flags", "service": env.service(), "ack": out});
    result_file("S3_ACK_COUNT_RESULT", &out)?;
    Ok(out)
}
