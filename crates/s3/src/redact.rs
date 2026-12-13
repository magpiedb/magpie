//! What an error of the S3 service may say in a log line and in the status of a server (S15, docs/S3.md).
//!
//! The text of an `object_store` error holds the URL of the request (the bucket, the whole object key, and for a
//! part of a multipart upload a query string with the upload id) and the body of the service's answer. AWS puts
//! the access key id into some bodies (`SignatureDoesNotMatch`, `InvalidAccessKeyId`), the string that was signed,
//! and for an expired session the token id. None of that goes into a log or into `GET /v1/storage`.
//!
//! So an error of the service is cut down HERE, where it enters Magpie's code, to a list of safe parts:
//! what Magpie did (a fixed text of the caller: "PUT manifest"), the kind of the error, the HTTP status, the error
//! code of the service (letters, digits and dots only), and how often the request was tried again. Nothing else of
//! the error is kept: a new shape of error text shows less, never more.

use std::fmt;

/// A request to the S3 service that failed, with only the parts that are safe to show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct S3Failure {
    /// What Magpie did, by the kind of object: "PUT manifest", "GET seg", "LIST manifest".
    pub what: &'static str,
    /// The kind of the error, in words.
    pub kind: &'static str,
    /// The HTTP status of the last answer, if there was one.
    pub status: Option<u16>,
    /// The error code of the service (`SlowDown`, `AccessDenied`). Only letters, digits and dots.
    pub code: Option<String>,
    /// How often the request was tried again before it was given up.
    pub retries: Option<u32>,
    /// True: the service has no such object.
    pub not_found: bool,
    /// True: the service may have done the request, or may still do it. No whole answer came back (not for a request
    /// that could not be sent: `object_store` tries that again by itself). Or the answer is a 409
    /// (`ConditionalRequestConflict`): another request for the key is on its way, which can be an earlier try of this
    /// one.
    pub(crate) unclear: bool,
}

impl fmt::Display for S3Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "S3 request failed ({}): {}", self.what, self.kind)?;
        if let Some(s) = self.status {
            write!(f, ", HTTP {s}")?;
        }
        if let Some(c) = &self.code {
            write!(f, " {c}")?;
        }
        if let Some(n) = self.retries {
            write!(f, ", after {n} retries")?;
        }
        Ok(())
    }
}

impl std::error::Error for S3Failure {}

/// The digits right after `mark` in `text`, at most `most` of them.
fn digits_after(text: &str, mark: &str, most: usize) -> Option<u32> {
    let rest = &text[text.find(mark)? + mark.len()..];
    let d: String = rest.chars().take(most).take_while(char::is_ascii_digit).collect();
    d.parse().ok()
}

/// The error code in an answer body of the service: `<Code>SlowDown</Code>`. Only a code of letters, digits and
/// dots, at most 64 of them (every code of AWS is; anything else is not shown).
fn code_in(text: &str) -> Option<String> {
    let rest = &text[text.find("<Code>")? + 6..];
    let code = &rest[..rest.find("</Code>")?];
    (!code.is_empty() && code.len() <= 64 && code.chars().all(|c| c.is_ascii_alphanumeric() || c == '.')).then(|| code.to_string())
}

/// The safe parts of an error of the S3 service. `what`: a fixed text of the caller.
pub fn s3(what: &'static str, e: &object_store::Error) -> S3Failure {
    use object_store::client::HttpErrorKind as K;
    use object_store::Error as E;
    // The whole text is read for three marks only, and never kept.
    let text = e.to_string();
    let status = digits_after(&text, "status code: ", 3).filter(|s| (100..600).contains(s)).map(|s| s as u16);
    // How the request ended when the service gave no answer.
    let (mut transport, mut unclear) = (None, status == Some(409));
    let mut source: Option<&(dyn std::error::Error + 'static)> = std::error::Error::source(e);
    while let Some(s) = source {
        if let Some(h) = s.downcast_ref::<object_store::client::HttpError>() {
            unclear = !matches!(h.kind(), K::Connect | K::Request);
            transport = Some(match h.kind() {
                K::Connect => "could not connect",
                K::Request => "the request could not be sent",
                K::Timeout => "no answer in time",
                K::Interrupted => "the connection broke",
                K::Decode => "an answer that could not be read",
                _ => "no answer",
            });
        }
        source = s.source();
    }
    let kind = match e {
        E::NotFound { .. } => "no such object",
        E::AlreadyExists { .. } => "the object exists already",
        E::Precondition { .. } => "refused by a condition",
        E::NotModified { .. } => "not modified",
        E::PermissionDenied { .. } => "no permission",
        E::Unauthenticated { .. } => "no valid credentials",
        E::InvalidPath { .. } => "a key that cannot be used",
        E::NotSupported { .. } | E::NotImplemented { .. } => "not supported",
        // An error with no kind of its own (a list, a part of a multipart upload): by its status.
        _ => match (transport, status) {
            (_, Some(403)) => "no permission",
            (_, Some(401)) => "no valid credentials",
            (_, Some(404)) => "no such object or bucket",
            (Some(t), _) => t,
            (None, Some(_)) => "an error answer",
            (None, None) => "failed",
        },
    };
    S3Failure { what, kind, status, code: code_in(&text), retries: digits_after(&text, ", after ", 6).filter(|_| text.contains(" retries")), not_found: matches!(e, E::NotFound { .. }), unclear }
}

/// An error of a copy between a local file and the bucket (`object_store` hands its own errors on inside an
/// `io::Error`). An error of the service is cut down; an error of the local disk stays as it is.
pub fn io(what: &'static str, e: std::io::Error) -> Box<dyn std::error::Error + Send + Sync> {
    match e.get_ref().and_then(|inner| inner.downcast_ref::<object_store::Error>()) {
        Some(inner) => Box::new(s3(what, inner)),
        None => Box::new(e),
    }
}

/// For a `?` on a request: `.map_err(redact::on("GET manifest"))`.
pub fn on(what: &'static str) -> impl Fn(object_store::Error) -> Box<dyn std::error::Error + Send + Sync> {
    move |e| Box::new(s3(what, &e))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An error with the text of `object_store`'s retry error (its type cannot be made from outside the crate).
    #[derive(Debug)]
    struct Text(String);
    impl fmt::Display for Text {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str(&self.0)
        }
    }
    impl std::error::Error for Text {}

    const SECRETS: [&str; 7] = ["AKIACANARYCANARY0001", "canary-upload-id", "canary-session-token", "my-bucket", "team-a/prod", "127.0.0.1", "X-Amz"];

    fn body(code: &str) -> String {
        format!(
            "<?xml version=\"1.0\"?><Error><Code>{code}</Code><Message>The request signature we calculated does not match. team-a/prod</Message>\
             <AWSAccessKeyId>AKIACANARYCANARY0001</AWSAccessKeyId><StringToSign>AWS4-HMAC-SHA256 X-Amz-Date canary-session-token</StringToSign>\
             <RequestId>REQ1</RequestId><HostId>HOST1</HostId></Error>"
        )
    }

    fn retry_text(status: &str, code: &str) -> Text {
        Text(format!(
            "Error performing PUT http://127.0.0.1:9000/my-bucket/team-a/prod/seg/0123/abc.store?partNumber=3&uploadId=canary-upload-id in 12.5s, after 10 retries, max_retries: 10, retry_timeout: 180s  - Server returned non-2xx status code: {status}: {}",
            body(code)
        ))
    }

    fn clean(shown: &str) {
        for s in SECRETS {
            assert!(!shown.contains(s), "{s:?} is in {shown:?}");
        }
        assert!(!shown.contains("http") && !shown.contains('?') && !shown.contains('<'), "{shown:?}");
    }

    #[test]
    fn an_error_of_the_service_keeps_only_its_safe_parts() {
        let e = object_store::Error::Generic { store: "S3", source: Box::new(retry_text("503 Service Unavailable", "SlowDown")) };
        let shown = s3("PUT seg", &e).to_string();
        assert_eq!(shown, "S3 request failed (PUT seg): an error answer, HTTP 503 SlowDown, after 10 retries");
        clean(&shown);
        // A list has no error kind of its own in `object_store`: the status says it.
        let e = object_store::Error::Generic { store: "S3", source: Box::new(retry_text("403 Forbidden", "AccessDenied")) };
        assert_eq!(s3("LIST manifest", &e).to_string(), "S3 request failed (LIST manifest): no permission, HTTP 403 AccessDenied, after 10 retries");
        let path = "team-a/prod/manifest/00000000000000000007.json".to_string();
        for (e, want) in [
            (object_store::Error::PermissionDenied { path: path.clone(), source: Box::new(retry_text("403 Forbidden", "SignatureDoesNotMatch")) }, "S3 request failed (PUT manifest): no permission, HTTP 403 SignatureDoesNotMatch, after 10 retries"),
            (object_store::Error::Unauthenticated { path: path.clone(), source: Box::new(retry_text("401 Unauthorized", "ExpiredToken")) }, "S3 request failed (PUT manifest): no valid credentials, HTTP 401 ExpiredToken, after 10 retries"),
            (object_store::Error::NotFound { path: path.clone(), source: Box::new(retry_text("404 Not Found", "NoSuchKey")) }, "S3 request failed (PUT manifest): no such object, HTTP 404 NoSuchKey, after 10 retries"),
            (object_store::Error::AlreadyExists { path: path.clone(), source: Box::new(retry_text("412 Precondition Failed", "PreconditionFailed")) }, "S3 request failed (PUT manifest): the object exists already, HTTP 412 PreconditionFailed, after 10 retries"),
        ] {
            let f = s3("PUT manifest", &e);
            assert_eq!(f.to_string(), want);
            assert_eq!(f.not_found, want.contains("404"));
            clean(&f.to_string());
        }
    }

    #[test]
    fn a_code_that_is_not_a_plain_word_is_not_shown() {
        // A service that puts other text where the code is: none of it is shown.
        for code in ["AKIA CANARY", "a/b", "x<y", "", &"A".repeat(65), "team-a/prod"] {
            let e = object_store::Error::Generic { store: "S3", source: Box::new(retry_text("500 Internal Server Error", code)) };
            let f = s3("GET seg", &e);
            assert_eq!(f.code, None, "{code:?}");
            assert_eq!(f.to_string(), "S3 request failed (GET seg): an error answer, HTTP 500, after 10 retries");
        }
        // A text with none of the marks: only what the caller said, and "failed".
        let e = object_store::Error::Generic { store: "S3", source: Box::new(Text("my-bucket AKIACANARYCANARY0001 something new".into())) };
        assert_eq!(s3("LIST manifest", &e).to_string(), "S3 request failed (LIST manifest): failed");
    }

    #[test]
    fn an_error_of_the_local_disk_stays_as_it_is() {
        let local = std::io::Error::new(std::io::ErrorKind::PermissionDenied, "cannot read the file");
        assert_eq!(io("PUT seg", local).to_string(), "cannot read the file");
        let remote: std::io::Error = object_store::Error::Generic { store: "S3", source: Box::new(retry_text("503 Service Unavailable", "SlowDown")) }.into();
        let shown = io("PUT seg", remote).to_string();
        assert_eq!(shown, "S3 request failed (PUT seg): an error answer, HTTP 503 SlowDown, after 10 retries");
        clean(&shown);
    }
}
