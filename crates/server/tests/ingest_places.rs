//! How many writes run at once and how many wait (`Server::with_ingest_places`, ANU-144), for a program that embeds
//! the server: the writes that run at the same moment share one call of a slow log sink, the `429` and the gauges of
//! `/metrics` say the numbers in use, the memory limit of the decodes stays, and more places than the runtime has
//! threads lock nothing up.

use std::sync::atomic::{AtomicU64, Ordering::SeqCst};
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::body::{Body, Bytes};
use axum::http::{Request, StatusCode};
use axum::Router;
use magpie_server::Server;
use magpiedb::{Durability, LogRecords, LogSink, Options, SinkHolds, Store};
use opentelemetry_proto::tonic::collector::trace::v1::trace_service_client::TraceServiceClient;
use tower::ServiceExt;

/// A log sink that takes `takes` for each call, and counts its calls and the most records of one.
struct Slow {
    takes: Duration,
    calls: AtomicU64,
    most: AtomicU64,
}

impl LogSink for Slow {
    fn start(&self) -> std::io::Result<SinkHolds> {
        Ok(SinkHolds::Nothing)
    }

    fn keep(&self, first: u64, last: u64, _: &LogRecords<'_>) -> std::io::Result<()> {
        self.calls.fetch_add(1, SeqCst);
        self.most.fetch_max(last - first + 1, SeqCst);
        std::thread::sleep(self.takes);
        Ok(())
    }
}

/// A store whose writes wait for a sink that takes `ms` for each call.
fn slow_store(ms: u64) -> (Arc<Store>, Arc<Slow>, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let sink = Arc::new(Slow { takes: Duration::from_millis(ms), calls: AtomicU64::new(0), most: AtomicU64::new(0) });
    let opts = Options { durability: Durability::Os, commit_interval: None, log_sink: Some(sink.clone()), ..Options::default() };
    (Arc::new(Store::open(dir.path().join("s"), opts).unwrap()), sink, dir)
}

fn plain_store() -> (Arc<Store>, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let opts = Options { durability: Durability::None, commit_interval: None, ..Options::default() };
    (Arc::new(Store::open(dir.path().join("s"), opts).unwrap()), dir)
}

/// An export of one span, the only one of its trace.
fn export(n: u64) -> Request<Body> {
    let body = serde_json::json!({"resourceSpans": [{"scopeSpans": [{"spans": [{"traceId": format!("{:032x}", n + 1), "spanId": "1111111111111111", "name": "step", "startTimeUnixNano": "1765000000000000000", "endTimeUnixNano": "1765000000001000000"}]}]}]});
    Request::post("/v1/traces").header("content-type", "application/json").body(Body::from(body.to_string())).unwrap()
}

async fn answer(app: &Router, req: Request<Body>) -> (StatusCode, String) {
    let resp = app.clone().oneshot(req).await.unwrap();
    let status = resp.status();
    (status, String::from_utf8_lossy(&axum::body::to_bytes(resp.into_body(), 1 << 20).await.unwrap()).into_owned())
}

/// The value of a gauge of `/metrics`.
async fn gauge(app: &Router, name: &str) -> u64 {
    let (status, text) = answer(app, Request::get("/metrics").body(Body::empty()).unwrap()).await;
    assert_eq!(status, StatusCode::OK, "{text}");
    let line = text.lines().find_map(|l| l.strip_prefix(name)?.strip_prefix(' ')).unwrap_or_else(|| panic!("no {name} in {text}"));
    line.parse().unwrap()
}

/// The four gauges of the places: writes that run and their limit, writes that wait and their limit.
async fn places(app: &Router) -> [u64; 4] {
    [
        gauge(app, "magpie_ingest_writes_running").await,
        gauge(app, "magpie_ingest_writes_running_limit").await,
        gauge(app, "magpie_ingest_writes_waiting").await,
        gauge(app, "magpie_ingest_writes_waiting_limit").await,
    ]
}

/// 64 clients write at the same time, 3 exports each, through a sink that takes 200 ms for a call. The most records of
/// one call, and the time.
async fn sixty_four_writers(make: impl FnOnce(Server) -> Server) -> (u64, Duration) {
    let (store, sink, _dir) = slow_store(200);
    let app = make(Server::new(store.clone(), 1 << 20)).http();
    let t = Instant::now();
    let writers: Vec<_> = (0..64)
        .map(|w| {
            let app = app.clone();
            tokio::spawn(async move {
                for i in 0..3 {
                    let (status, text) = answer(&app, export(w * 3 + i)).await;
                    assert_eq!(status, StatusCode::OK, "{text}");
                }
            })
        })
        .collect();
    for w in writers {
        w.await.unwrap();
    }
    let took = t.elapsed();
    store.commit().unwrap();
    assert_eq!(store.trace_count(), 64 * 3, "an answered write is not in the store");
    (sink.most.load(SeqCst), took)
}

/// The writes that run at the same moment share a call of the sink: at most 16 of them without `with_ingest_places`,
/// and up to 64 with 64 places, so the same 192 writes take less time.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn more_places_share_a_call_of_a_slow_sink() {
    let (most, before) = sixty_four_writers(|srv| srv).await;
    assert!(most <= 16, "{most} records in one call with 16 places");
    let (most, after) = sixty_four_writers(|srv| srv.with_ingest_places(64, 64)).await;
    assert!((17..=64).contains(&most), "{most} records at most in one call with 64 places and 64 writers");
    // 192 writes: at least 12 calls of 200 ms with 16 places.
    assert!(before >= Duration::from_millis(2_400) && after < before, "16 places: {before:?}, 64 places: {after:?}");
    eprintln!("192 writes of 64 clients, a sink of 200 ms: 16 places {before:?}, 64 places {after:?}, at most {most} in one call");
}

/// 3 places and 2 that wait: of 6 exports whose bodies never end, one gets the `429`, at once, with these numbers in
/// its text. A gRPC export gets them too. The gauges say the same numbers, and go back to 0.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_busy_answer_and_the_gauges_say_the_numbers_in_use() {
    let (store, _dir) = plain_store();
    let srv = Server::new(store, 1 << 20).with_ingest_places(3, 2);
    let app = srv.http();
    assert_eq!(places(&app).await, [0, 3, 0, 2]);
    let (tx, mut done) = tokio::sync::mpsc::channel(6);
    let held: Vec<_> = (0..6)
        .map(|_| {
            let (app, tx) = (app.clone(), tx.clone());
            tokio::spawn(async move {
                let endless = Body::from_stream(tokio_stream::pending::<Result<Bytes, std::io::Error>>());
                let req = Request::post("/v1/traces").header("content-type", "application/json").body(endless).unwrap();
                tx.send(answer(&app, req).await).await.unwrap();
            })
        })
        .collect();
    let (status, text) = tokio::time::timeout(Duration::from_secs(30), done.recv()).await.expect("no write was refused").unwrap();
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{text}");
    assert!(text.contains("BUSY: 3 writes run and 2 wait"), "{text}");
    let t = Instant::now();
    while places(&app).await != [3, 3, 2, 2] {
        assert!(t.elapsed() < Duration::from_secs(30), "the gauges: {:?}", places(&app).await);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(done.try_recv().is_err(), "a second write was answered");

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let grpc = tokio::spawn(tonic::transport::Server::builder().add_service(srv.grpc()).serve_with_incoming(tonic::transport::server::TcpIncoming::from(listener)));
    let e = TraceServiceClient::connect(format!("http://{addr}")).await.unwrap().export(opentelemetry_proto::tonic::collector::trace::v1::ExportTraceServiceRequest::default()).await.unwrap_err();
    assert_eq!(e.code(), tonic::Code::Unavailable, "{e:?}");
    assert!(e.message().contains("BUSY: 3 writes run and 2 wait"), "{e:?}");
    grpc.abort();

    for h in held {
        h.abort();
        let _ = h.await;
    }
    assert_eq!(places(&app).await, [0, 3, 0, 2]);
    let (status, text) = answer(&app, export(0)).await;
    assert_eq!(status, StatusCode::OK, "{text}");
}

/// The places and the memory of the decodes are two limits: each stays as it was set, whichever was set last.
#[tokio::test]
async fn the_places_and_the_memory_of_the_decodes_keep_each_other() {
    let (store, _dir) = plain_store();
    let srv = || Server::new(store.clone(), 16 << 20);
    for (order, srv) in [("memory first", srv().with_ingest_memory(8 << 20).with_ingest_places(5, 7)), ("places first", srv().with_ingest_places(5, 7).with_ingest_memory(8 << 20))] {
        let app = srv.http();
        assert_eq!(places(&app).await, [0, 5, 0, 7], "{order}");
        assert_eq!(gauge(&app, "magpie_ingest_memory_limit_bytes").await, 8 << 20, "{order}");
        // 10,000 empty scores: 1 KiB each once read, more than the 8 MiB.
        let scores = format!(r#"{{"scores": [{}]}}"#, vec!["{}"; 10_000].join(","));
        let (status, text) = answer(&app, Request::post("/v1/scores").header("content-type", "application/json").body(Body::from(scores)).unwrap()).await;
        assert!(status == StatusCode::PAYLOAD_TOO_LARGE && text.contains("DECODE_TOO_LARGE"), "{order}: {status} {text}");
    }
}

/// 32 places on a runtime with 2 threads for blocking work: the writes take turns on them, 2 at a time, and a query
/// gets its turn too. Every write is answered and stored.
#[test]
fn more_places_than_threads_lock_nothing_up() {
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).max_blocking_threads(2).enable_all().build().unwrap();
    let (store, sink, _dir) = slow_store(20);
    rt.block_on(async {
        let app = Server::new(store.clone(), 1 << 20).with_ingest_places(32, 32).http();
        let writes: Vec<_> = (0..64)
            .map(|n| {
                let app = app.clone();
                tokio::spawn(async move { answer(&app, export(n)).await })
            })
            .collect();
        let query = Request::post("/v1/traces/find").header("content-type", "application/json").body(Body::from("{}")).unwrap();
        let all = async {
            let (status, text) = answer(&app, query).await;
            assert_eq!(status, StatusCode::OK, "{text}");
            for w in writes {
                let (status, text) = w.await.unwrap();
                assert_eq!(status, StatusCode::OK, "{text}");
            }
        };
        tokio::time::timeout(Duration::from_secs(60), all).await.expect("64 writes on 2 threads: no end in 60 s");
        assert_eq!(places(&app).await, [0, 32, 0, 32]);
    });
    assert!(sink.most.load(SeqCst) <= 2, "2 threads wait for a call of the sink, and it got {} records", sink.most.load(SeqCst));
    assert!(sink.calls.load(SeqCst) >= 32);
    store.commit().unwrap();
    assert_eq!(store.trace_count(), 64);
}

/// No place to run is a bug of the program: it panics where it is set, and says what to use.
#[test]
#[should_panic(expected = "at least 1 write must be able to run")]
fn no_place_to_run_is_refused() {
    let (store, _dir) = plain_store();
    let _ = Server::new(store, 1 << 20).with_ingest_places(0, 64);
}
