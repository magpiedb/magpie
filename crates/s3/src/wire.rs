//! Every HTTP request that goes to the S3 service: counted where it leaves the process (S19, S20, docs/S3.md), and,
//! for a small request, how long it waits for its answer (`WAITS`).
//!
//! One count for each try of a request: a request that `object_store` tries again counts each time, a list of
//! 2,500 objects counts its 3 pages, a multipart upload counts its start, each part and its end. That is what the
//! service bills, so a cost can be worked out from it. (The counts of `Reader` are requests of the reader's own
//! code: one per list, however many pages.) Requests of a credential provider (an instance role, a web identity)
//! go through the same client and are counted too: with keys in the environment there are none.

use std::cell::Cell;
use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::Arc;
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
/// A service that is only slow gets more time at each try, at the end the 30 s of `object_store`.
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
    if bytes <= SMALL_BYTES {
        small(0, request).await
    } else {
        request.await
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
}

impl Counting {
    /// One try of a small request, after `unanswered` tries with no answer. An error when no byte of the answer comes
    /// for the time of `WAITS`: an answer that comes slowly, on a thin line, is not cut.
    ///
    /// The drop of the request closes its connection (hyper 1.13: an HTTP/1 connection whose caller is gone ends and
    /// does not go back to the pool). The next try does not take another one of the pool either: it can be as dead as
    /// the first. AWS: "we recommend using a new connection to Amazon S3 and performing a fresh DNS lookup".
    async fn small(&self, req: HttpRequest, unanswered: usize) -> Result<HttpResponse, HttpError> {
        let wait = WAITS[unanswered.min(WAITS.len() - 1)];
        let client = if unanswered == 0 { &self.inner } else { &self.fresh };
        // The client has limits of its own (5 s to connect, 30 s in all). A try that they end got no answer either.
        let of_client = |e: HttpError| if e.kind() == HttpErrorKind::Timeout { no_answer(unanswered, e) } else { e };
        let (head, body) = timeout(wait, client.execute(req)).await.map_err(|e| no_answer(unanswered, e))?.map_err(of_client)?.into_parts();
        let (mut pieces, mut whole) = (body.bytes_stream(), Vec::new());
        while let Some(piece) = timeout(wait, pieces.try_next()).await.map_err(|e| no_answer(unanswered, e))?.map_err(of_client)? {
            whole.extend_from_slice(&piece);
        }
        UNANSWERED.with(|n| n.set(0));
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
        Ok(HttpClient::new(Counting { inner: connect(options)?, fresh: connect(&options.clone().with_pool_max_idle_per_host(0))?, wire: self.0.clone() }))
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
        (Counting { inner: HttpClient::new(s.clone()), fresh: HttpClient::new(Silent { client: "fresh", ..s.clone() }), wire: Arc::default() }, s)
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
