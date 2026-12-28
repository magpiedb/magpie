//! Every HTTP request that goes to the S3 service: counted where it leaves the process (S19, S20, docs/S3.md), and,
//! for a small request, how long it waits for its answer (`WAITS`).
//!
//! One count for each try of a request: a request that `object_store` tries again counts each time, a list of
//! 2,500 objects counts its 3 pages, a multipart upload counts its start, each part and its end. That is what the
//! service bills, so a cost can be worked out from it. (The counts of `Reader` are requests of the reader's own
//! code: one per list, however many pages.) Requests of a credential provider (an instance role, a web identity)
//! go through the same client and are counted too: with keys in the environment there are none.

use std::cell::Cell;
use std::collections::VecDeque;
use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures::TryStreamExt;
use object_store::client::{ClientOptions, HttpClient, HttpConnector, HttpError, HttpErrorKind, HttpRequest, HttpResponse, HttpService, ReqwestConnector};
use tokio::time::timeout;

/// How long a small request waits for its answer: at the first try, and at each try after one with no answer.
/// Then it is given up. The answer of S3 takes tens of milliseconds, so one that is not there after 2 s is lost, and
/// to wait for it longer only stops a start, a refresh or an upload. AWS: "retry a GET or PUT operation after 2
/// seconds", then "after an additional 4 seconds"
/// (<https://docs.aws.amazon.com/AmazonS3/latest/userguide/optimizing-performance-design-patterns.html#optimizing-performance-timeouts-retries>).
/// A service that is only slow gets more time at each try, at the end the 30 s of `object_store`; and its next
/// requests get more time at once (`Answers`).
pub(crate) const WAITS: [Duration; 5] = [Duration::from_secs(2), Duration::from_secs(4), Duration::from_secs(8), Duration::from_secs(16), Duration::from_secs(30)];

/// The most bytes of a file that a small request carries (AWS, the same page: "smaller requests (for example, less
/// than 512 KB)"). A request for more bytes keeps the limit of `object_store`.
pub(crate) const SMALL_BYTES: u64 = 512 << 10;

tokio::task_local! {
    /// Set in a small request: how many of its tries, one after the other, got no answer.
    static UNANSWERED: Cell<usize>;
}

/// Runs a request as a small one: each of its tries waits by `WAITS`. `object_store` tries a request again by itself
/// when it may be sent twice (a GET, a list, a PUT that replaces). `tries`: how often the CALLER sent this request
/// before with no answer (a PUT with a condition, a delete: `Bucket::until_clear`).
pub(crate) async fn small<T>(tries: usize, request: impl Future<Output = T>) -> T {
    if tries > 0 {
        tokio::time::sleep(Duration::from_millis(50 << tries)).await;
    }
    UNANSWERED.scope(Cell::new(tries), request).await
}

/// Runs the requests for `bytes` bytes of a file: as small ones, or with the limit of `object_store`.
pub(crate) async fn sized<T>(bytes: u64, request: impl Future<Output = T>) -> T {
    again(0, bytes, request).await
}

/// `sized`, for a request that the caller sends again itself: `tries` as in `small`.
pub(crate) async fn again<T>(tries: usize, bytes: u64, request: impl Future<Output = T>) -> T {
    if bytes <= SMALL_BYTES {
        return small(tries, request).await;
    }
    if tries > 0 {
        tokio::time::sleep(Duration::from_millis(50 << tries)).await;
    }
    request.await
}

/// How long the last eight answers to small requests took. The first wait of a request is twice the SECOND slowest of
/// them, at least 2 s and at most 30 s: a service that needs 3 s for every answer is asked twice for the first two
/// requests only. (With a first wait that is always 2 s it was asked twice for each one.) One slow answer alone changes
/// nothing: it says that one connection was bad, and the next answer that is lost must cost 2 s, not 20 (the lease of a
/// writer waits for such an answer). No later wait is shorter than the first.
#[derive(Debug, Default)]
struct Answers(Mutex<VecDeque<Duration>>);

impl Answers {
    const KEPT: usize = 8;

    fn lock(&self) -> std::sync::MutexGuard<'_, VecDeque<Duration>> {
        self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn took(&self, time: Duration) {
        let mut last = self.lock();
        if last.len() == Answers::KEPT {
            last.pop_front();
        }
        last.push_back(time);
    }

    /// The wait of a try after `unanswered` tries with no answer.
    fn wait(&self, unanswered: usize) -> Duration {
        let mut last: Vec<Duration> = self.lock().iter().copied().collect();
        last.sort_unstable_by(|a, b| b.cmp(a));
        let usual = last.get(1).copied().unwrap_or_default();
        (usual * 2).clamp(WAITS[0], WAITS[WAITS.len() - 1]).max(WAITS[unanswered.min(WAITS.len() - 1)])
    }
}

/// The requests of one `Bucket` so far, by the kind that the price list of S3 knows.
#[derive(Debug, Default)]
pub struct Wire {
    /// GET of an object (whole or a range).
    pub get: AtomicU64,
    pub head: AtomicU64,
    /// One page of a list.
    pub list: AtomicU64,
    /// PUT of a whole object (a manifest, a small file, the test object of a start).
    pub put: AtomicU64,
    /// PUT of one part of a multipart upload.
    pub part: AtomicU64,
    /// The start or the end of a multipart upload (POST).
    pub multipart: AtomicU64,
    /// A delete of up to 1,000 objects in one request (POST).
    pub delete_batch: AtomicU64,
    /// DELETE of one object, or of a multipart upload that is given up.
    pub delete: AtomicU64,
    pub other: AtomicU64,
    /// Of all the above: tries that ended with no answer, or with a status of 400 or above.
    pub failed: AtomicU64,
}

impl Wire {
    fn slot(&self, method: &str, query: &str) -> &AtomicU64 {
        let has = |name: &str| query.split('&').any(|p| p == name || p.strip_prefix(name).is_some_and(|rest| rest.starts_with('=')));
        match method {
            "GET" if has("list-type") || has("uploads") || has("versions") => &self.list,
            "GET" => &self.get,
            "HEAD" => &self.head,
            "PUT" if has("partNumber") => &self.part,
            "PUT" => &self.put,
            "POST" if has("delete") => &self.delete_batch,
            "POST" if has("uploads") || has("uploadId") => &self.multipart,
            "DELETE" => &self.delete,
            _ => &self.other,
        }
    }

    pub fn json(&self) -> serde_json::Value {
        let n = |a: &AtomicU64| a.load(Relaxed);
        serde_json::json!({
            "get": n(&self.get), "head": n(&self.head), "list": n(&self.list), "put": n(&self.put), "multipartParts": n(&self.part),
            "multipartCalls": n(&self.multipart), "deleteBatches": n(&self.delete_batch), "delete": n(&self.delete), "other": n(&self.other),
            "failed": n(&self.failed),
        })
    }
}

/// Every request of every `Bucket` of this process: for a test run that adds up what it sent.
pub(crate) fn process() -> &'static Wire {
    static ALL: std::sync::OnceLock<Wire> = std::sync::OnceLock::new();
    ALL.get_or_init(Wire::default)
}

/// Counts a try with no answer, after `unanswered` others. `object_store` tries again after `Timeout`, and not after
/// `Unknown`.
fn no_answer(unanswered: usize, e: impl std::error::Error + Send + Sync + 'static) -> HttpError {
    UNANSWERED.with(|n| n.set(unanswered + 1));
    HttpError::new(if unanswered + 1 < WAITS.len() { HttpErrorKind::Timeout } else { HttpErrorKind::Unknown }, e)
}

#[derive(Debug)]
struct Counting {
    inner: HttpClient,
    /// The same client with no pool: each request makes a connection of its own, with a DNS lookup of its own.
    fresh: HttpClient,
    wire: Arc<Wire>,
    answers: Answers,
}

impl Counting {
    fn new(inner: HttpClient, fresh: HttpClient, wire: Arc<Wire>) -> Counting {
        Counting { inner, fresh, wire, answers: Answers::default() }
    }

    /// One try of a small request, after `unanswered` tries with no answer. An error when no byte of the answer comes
    /// for the time of `Answers::wait`: an answer that comes slowly, on a thin line, is not cut.
    ///
    /// The drop of the request closes its connection (hyper 1.13: an HTTP/1 connection whose caller is gone ends and
    /// does not go back to the pool). The next try does not take another one of the pool either: it can be as dead as
    /// the first. AWS: "we recommend using a new connection to Amazon S3 and performing a fresh DNS lookup".
    async fn small(&self, req: HttpRequest, unanswered: usize) -> Result<HttpResponse, HttpError> {
        let (wait, sent) = (self.answers.wait(unanswered), tokio::time::Instant::now());
        let client = if unanswered == 0 { &self.inner } else { &self.fresh };
        // The client has limits of its own (5 s to connect, 30 s in all). A try that they end got no answer either.
        let of_client = |e: HttpError| if e.kind() == HttpErrorKind::Timeout { no_answer(unanswered, e) } else { e };
        let (head, body) = timeout(wait, client.execute(req)).await.map_err(|e| no_answer(unanswered, e))?.map_err(of_client)?.into_parts();
        let mut slowest = sent.elapsed(); // the longest time with no byte
        let (mut pieces, mut whole) = (body.bytes_stream(), Vec::new());
        loop {
            let from = tokio::time::Instant::now();
            let piece = timeout(wait, pieces.try_next()).await.map_err(|e| no_answer(unanswered, e))?.map_err(of_client)?;
            slowest = slowest.max(from.elapsed());
            let Some(piece) = piece else { break };
            whole.extend_from_slice(&piece);
        }
        UNANSWERED.with(|n| n.set(0));
        // "Slow down" comes at once and says nothing about how long an answer takes.
        if !head.status.is_server_error() {
            self.answers.took(slowest);
        }
        Ok(HttpResponse::from_parts(head, whole.into()))
    }
}

#[async_trait]
impl HttpService for Counting {
    async fn call(&self, req: HttpRequest) -> Result<HttpResponse, HttpError> {
        let (method, query) = (req.method().as_str().to_string(), req.uri().query().unwrap_or_default().to_string());
        for wire in [&*self.wire, process()] {
            wire.slot(&method, &query).fetch_add(1, Relaxed);
        }
        let res = match UNANSWERED.try_with(Cell::get) {
            Ok(unanswered) => self.small(req, unanswered).await,
            Err(_) => self.inner.execute(req).await,
        };
        if res.as_ref().map_or(true, |r| r.status().as_u16() >= 400) {
            for wire in [&*self.wire, process()] {
                wire.failed.fetch_add(1, Relaxed);
            }
        }
        res
    }
}

/// The usual HTTP client of `object_store`, with the count and the waits of small requests in front of it.
#[derive(Debug)]
pub(crate) struct Connector(pub Arc<Wire>);

impl HttpConnector for Connector {
    fn connect(&self, options: &ClientOptions) -> object_store::Result<HttpClient> {
        let connect = |options: &ClientOptions| ReqwestConnector::default().connect(options);
        Ok(HttpClient::new(Counting::new(connect(options)?, connect(&options.clone().with_pool_max_idle_per_host(0))?, self.0.clone())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A service that never answers, but the try with the number `answers`. It notes the name of the client and the time
    /// of each try.
    #[derive(Debug, Clone)]
    struct Silent {
        client: &'static str,
        tries: Arc<std::sync::Mutex<Vec<(&'static str, tokio::time::Instant)>>>,
        answers: usize,
        /// The limit of the client itself.
        limit: Duration,
    }

    #[async_trait]
    impl HttpService for Silent {
        async fn call(&self, _: HttpRequest) -> Result<HttpResponse, HttpError> {
            let n = {
                let mut tries = self.tries.lock().unwrap();
                tries.push((self.client, tokio::time::Instant::now()));
                tries.len()
            };
            if n != self.answers {
                tokio::time::sleep(self.limit).await;
                return Err(HttpError::new(HttpErrorKind::Timeout, std::io::Error::from(std::io::ErrorKind::TimedOut)));
            }
            Ok(HttpResponse::new(Vec::new().into()))
        }
    }

    fn silent(answers: usize) -> (Counting, Silent) {
        limited(answers, Duration::from_secs(86_400))
    }

    fn limited(answers: usize, limit: Duration) -> (Counting, Silent) {
        let s = Silent { client: "pool", tries: Arc::default(), answers, limit };
        (Counting::new(HttpClient::new(s.clone()), HttpClient::new(Silent { client: "fresh", ..s.clone() }), Arc::default()), s)
    }

    fn empty() -> HttpRequest {
        HttpRequest::new(object_store::client::HttpRequestBody::empty())
    }

    /// The waits of a small request whose tries all get no answer: 2, 4, 8, 16 and 30 s, each after the first on a new
    /// connection, and the last error is one that `object_store` does not try again after. An answer starts them again.
    #[tokio::test(start_paused = true)]
    async fn a_small_request_waits_2_4_8_16_and_30_s() {
        let (counting, service) = silent(0);
        let t = tokio::time::Instant::now();
        let mut kinds = Vec::new();
        small(0, async {
            for _ in WAITS {
                kinds.push(counting.call(empty()).await.unwrap_err().kind());
            }
        })
        .await;
        use HttpErrorKind::{Timeout, Unknown};
        assert_eq!(kinds, [Timeout, Timeout, Timeout, Timeout, Unknown]);
        let seconds = |tries: &[(&'static str, tokio::time::Instant)]| tries.iter().map(|(client, at)| (*client, (*at - t).as_secs())).collect::<Vec<_>>();
        assert_eq!(seconds(&service.tries.lock().unwrap()), [("pool", 0), ("fresh", 2), ("fresh", 6), ("fresh", 14), ("fresh", 30)]);
        assert_eq!(t.elapsed().as_secs(), 60);

        // The second try is answered: the request after it (the next page of a list) starts with 2 s again.
        let (counting, service) = silent(2);
        let t = tokio::time::Instant::now();
        small(0, async {
            counting.call(empty()).await.unwrap_err();
            counting.call(empty()).await.unwrap();
            counting.call(empty()).await.unwrap_err();
        })
        .await;
        assert_eq!(t.elapsed().as_secs(), 4);
        assert_eq!(service.tries.lock().unwrap().iter().map(|x| x.0).collect::<Vec<_>>(), ["pool", "fresh", "pool"]);
    }

    /// A try that the client's own limit ends (5 s to connect, 30 s in all) counts too: the fifth one is the last.
    #[tokio::test(start_paused = true)]
    async fn a_try_that_the_client_ends_is_counted() {
        for (limit, seconds) in [(30, 60), (5, 21)] {
            let (counting, service) = limited(0, Duration::from_secs(limit));
            let t = tokio::time::Instant::now();
            let mut kinds = Vec::new();
            small(0, async {
                for _ in WAITS {
                    kinds.push(counting.call(empty()).await.unwrap_err().kind());
                }
            })
            .await;
            use HttpErrorKind::{Timeout, Unknown};
            assert_eq!(kinds, [Timeout, Timeout, Timeout, Timeout, Unknown], "the client's limit is {limit} s");
            assert_eq!((t.elapsed().as_secs(), service.tries.lock().unwrap().len()), (seconds, 5));
        }
    }

    /// A service that needs the given time for each answer, one after the other.
    #[derive(Debug)]
    struct Slow(std::sync::Mutex<std::vec::IntoIter<u64>>, Arc<AtomicU64>);

    #[async_trait]
    impl HttpService for Slow {
        async fn call(&self, _: HttpRequest) -> Result<HttpResponse, HttpError> {
            self.1.fetch_add(1, Relaxed);
            let ms = self.0.lock().unwrap().next().expect("more tries than the test planned");
            tokio::time::sleep(Duration::from_millis(ms)).await;
            Ok(HttpResponse::new(Vec::new().into()))
        }
    }

    fn slow(answers: Vec<u64>) -> (Counting, Arc<AtomicU64>) {
        let tries = Arc::new(AtomicU64::new(0));
        let client = HttpClient::new(Slow(std::sync::Mutex::new(answers.into_iter()), tries.clone()));
        (Counting::new(client.clone(), client, Arc::default()), tries)
    }

    /// One small request, tried again until it has its answer. The seconds it took, and the number of its tries.
    async fn answered(c: &Counting, tries: &AtomicU64) -> (f64, u64) {
        let (t, before) = (tokio::time::Instant::now(), tries.load(Relaxed));
        small(0, async { while c.call(empty()).await.is_err() {} }).await;
        (t.elapsed().as_secs_f64(), tries.load(Relaxed) - before)
    }

    /// A service that needs 3 s for every answer is asked twice for the first two requests only: the first wait is then
    /// twice the second slowest of the last eight answers. It is back at 2 s after seven quick answers, and never above
    /// 30 s.
    #[tokio::test(start_paused = true)]
    async fn a_slow_service_is_asked_once_for_each_request() {
        let (c, tries) = slow(vec![3000; 14]);
        for n in 0..2 {
            assert_eq!(answered(&c, &tries).await, (5.0, 2), "request {n}: given up after 2 s, answered 3 s later");
        }
        for n in 2..12 {
            assert_eq!(answered(&c, &tries).await, (3.0, 1), "request {n}");
        }
        // Seven quick answers: 2 s again. Six are not enough.
        for (quick, want) in [(6, (3.0, 1)), (7, (5.0, 2))] {
            let mut plan = vec![3000; 4];
            plan.extend(vec![10; quick]);
            plan.extend([3000, 3000]);
            let (c, tries) = slow(plan);
            for _ in 0..quick + 2 {
                answered(&c, &tries).await;
            }
            assert_eq!(answered(&c, &tries).await, want, "after {quick} quick answers");
        }
        // An answer of 29 s (the fifth try): the next first wait is 30 s, not 58 s, and no later wait is shorter.
        let mut plan = vec![29_000; 10];
        plan.extend([86_400_000, 1]);
        let (c, tries) = slow(plan);
        for _ in 0..2 {
            assert_eq!(answered(&c, &tries).await, (59.0, 5));
        }
        let (seconds, n) = answered(&c, &tries).await;
        assert!((30.0..30.1).contains(&seconds) && n == 2, "{seconds} s, {n} tries");
    }

    /// One slow answer between quick ones (a bad moment of the network) does not make the next lost answer dear: it
    /// costs 2 s, as after quick answers only.
    #[tokio::test(start_paused = true)]
    async fn one_slow_answer_does_not_change_the_first_wait() {
        // The slow one: given up after 2 and 4 s, then its answer comes in 7 s. Then three quick ones, and a lost one.
        let (c, tries) = slow(vec![10, 10, 7000, 7000, 7000, 10, 10, 10, 86_400_000, 10]);
        for want in [(0.01, 1), (0.01, 1), (13.0, 3), (0.01, 1), (0.01, 1), (0.01, 1)] {
            assert_eq!(answered(&c, &tries).await, want);
        }
        let (seconds, n) = answered(&c, &tries).await;
        assert!((2.0..2.1).contains(&seconds) && n == 2, "{seconds} s, {n} tries");
    }

    /// A request for more than 512 KiB of a file has no wait of its own: the client's limit ends it, not this code.
    #[tokio::test(start_paused = true)]
    async fn a_whole_file_waits_as_long_as_the_client_does() {
        let (counting, _) = silent(0);
        let hour = Duration::from_secs(3600);
        assert!(timeout(hour, sized(SMALL_BYTES, counting.call(empty()))).await.unwrap().is_err());
        assert!(timeout(hour, sized(SMALL_BYTES + 1, counting.call(empty()))).await.is_err(), "a whole file was cut");
    }

    #[test]
    fn a_request_is_counted_by_its_kind() {
        let w = Wire::default();
        for (method, query, want) in [
            ("GET", "", "get"),
            ("GET", "list-type=2&prefix=a%2Fmanifest%2F", "list"),
            ("GET", "uploads&prefix=a", "list"),
            ("HEAD", "", "head"),
            ("PUT", "", "put"),
            ("PUT", "partNumber=2&uploadId=x", "multipartParts"),
            ("POST", "uploads", "multipartCalls"),
            ("POST", "uploadId=x", "multipartCalls"),
            ("POST", "delete", "deleteBatches"),
            ("DELETE", "", "delete"),
            ("DELETE", "uploadId=x", "delete"),
            ("PATCH", "", "other"),
            // A name inside another word is not that name.
            ("GET", "x-uploads-y=1", "get"),
        ] {
            let before = w.json()[want].as_u64().unwrap();
            w.slot(method, query).fetch_add(1, Relaxed);
            assert_eq!(w.json()[want].as_u64().unwrap(), before + 1, "{method} ?{query} must count as {want}");
        }
    }
}
