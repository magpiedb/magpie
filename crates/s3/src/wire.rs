//! Every HTTP request that goes to the S3 service, counted where it leaves the process (S19, S20, docs/S3.md).
//!
//! One count for each try of a request: a request that `object_store` tries again counts each time, a list of
//! 2,500 objects counts its 3 pages, a multipart upload counts its start, each part and its end. That is what the
//! service bills, so a cost can be worked out from it. (The counts of `Reader` are requests of the reader's own
//! code: one per list, however many pages.) Requests of a credential provider (an instance role, a web identity)
//! go through the same client and are counted too: with keys in the environment there are none.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::Arc;

use async_trait::async_trait;
use object_store::client::{ClientOptions, HttpClient, HttpConnector, HttpError, HttpRequest, HttpResponse, HttpService, ReqwestConnector};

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

#[derive(Debug)]
struct Counting {
    inner: HttpClient,
    wire: Arc<Wire>,
}

#[async_trait]
impl HttpService for Counting {
    async fn call(&self, req: HttpRequest) -> Result<HttpResponse, HttpError> {
        let (method, query) = (req.method().as_str().to_string(), req.uri().query().unwrap_or_default().to_string());
        for wire in [&*self.wire, process()] {
            wire.slot(&method, &query).fetch_add(1, Relaxed);
        }
        let res = self.inner.execute(req).await;
        if res.as_ref().map_or(true, |r| r.status().as_u16() >= 400) {
            for wire in [&*self.wire, process()] {
                wire.failed.fetch_add(1, Relaxed);
            }
        }
        res
    }
}

/// The usual HTTP client of `object_store`, with a count in front of it.
#[derive(Debug)]
pub(crate) struct Connector(pub Arc<Wire>);

impl HttpConnector for Connector {
    fn connect(&self, options: &ClientOptions) -> object_store::Result<HttpClient> {
        let inner = ReqwestConnector::default().connect(options)?;
        Ok(HttpClient::new(Counting { inner, wire: self.0.clone() }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
