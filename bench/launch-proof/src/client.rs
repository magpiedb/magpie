//! The clients of the server: OTLP over HTTP (protobuf or JSON) and gRPC, and the JSON query API.
//!
//! A refusal is kept as a short class (`429 BUSY`, `413 TOO_MANY_SPANS`, `503 io`, `UNAVAILABLE BUSY`): the HTTP
//! status or gRPC code and the first word of the server's message, never the message itself.

use bytes::Bytes;
use futures_util::StreamExt;
use opentelemetry_proto::tonic::collector::trace::v1::trace_service_client::TraceServiceClient;
use opentelemetry_proto::tonic::collector::trace::v1::ExportTraceServiceRequest;
use serde_json::Value;
use std::time::{Duration, Instant};
use tonic::transport::Channel;

/// What the server said to one export.
#[derive(Clone, Debug)]
pub struct Answer {
    pub ok: bool,
    /// `OK`, or the refusal class.
    pub class: String,
    /// The server answered with a refusal (it wrote nothing of the request): 4xx, 429, an error status.
    pub refused: bool,
    /// The OTLP spec says to send it again (HTTP 429/502/503/504; gRPC UNAVAILABLE, DEADLINE_EXCEEDED, ...).
    pub retry: bool,
    /// No answer: a broken connection or a timeout. The request may or may not be written.
    pub unknown: bool,
    pub ms: f64,
}

#[derive(Clone, PartialEq, prost::Message)]
struct Status {
    #[prost(int32, tag = "1")]
    code: i32,
    #[prost(string, tag = "2")]
    message: String,
}

/// The first word of a server message, as a class: `BUSY`, `TOO_MANY_SPANS`, `io`, `body` ... (D262: the server's
/// messages never quote the request, but only the class is kept anyway).
pub fn word(msg: &str) -> String {
    // the first word with a letter: "100 tenant stores are open ..." is class "tenant", not "-"
    msg.split([':', ' ', ',', ';'])
        .map(|p| p.chars().filter(|c| c.is_ascii_alphabetic() || *c == '_').take(32).collect::<String>())
        .find(|w| w.chars().any(|c| c.is_ascii_alphabetic()))
        .unwrap_or_else(|| "-".into())
}

#[derive(Clone)]
pub struct Http {
    pub base: String,
    pub c: reqwest::Client,
    /// `x-magpie-tenant` (a server with `--auth trusted-header`).
    pub tenant: Option<String>,
}

impl Http {
    pub fn new(port: u16, timeout: Duration) -> Http {
        let c = reqwest::Client::builder().pool_max_idle_per_host(1024).timeout(timeout).build().expect("client");
        Http { base: format!("http://127.0.0.1:{port}"), c, tenant: None }
    }
    pub fn with_tenant(&self, t: &str) -> Http {
        Http { tenant: Some(t.to_string()), ..self.clone() }
    }
    fn req(&self, m: reqwest::Method, path: &str) -> reqwest::RequestBuilder {
        let r = self.c.request(m, format!("{}{path}", self.base));
        match &self.tenant {
            Some(t) => r.header("x-magpie-tenant", t),
            None => r,
        }
    }

    /// `POST /v1/traces` with a protobuf or a JSON body.
    pub async fn otlp(&self, body: Vec<u8>, json: bool) -> Answer {
        let t = Instant::now();
        let ct = if json { "application/json" } else { "application/x-protobuf" };
        let r = self.req(reqwest::Method::POST, "/v1/traces").header("content-type", ct).body(body).send().await;
        let ms = || t.elapsed().as_secs_f64() * 1000.0;
        match r {
            Err(_) => Answer { ok: false, class: "NO_ANSWER".into(), refused: false, retry: true, unknown: true, ms: ms() },
            Ok(resp) => {
                let st = resp.status().as_u16();
                let b = resp.bytes().await.unwrap_or_default();
                let ms = ms();
                if (200..300).contains(&st) {
                    return Answer { ok: true, class: "OK".into(), refused: false, retry: false, unknown: false, ms };
                }
                let msg = if json {
                    serde_json::from_slice::<Value>(&b).ok().and_then(|v| v["message"].as_str().map(String::from)).unwrap_or_default()
                } else {
                    <Status as prost::Message>::decode(b.as_ref()).map(|s| s.message).unwrap_or_default()
                };
                Answer { ok: false, class: format!("{st} {}", word(&msg)), refused: true, retry: matches!(st, 429 | 502 | 503 | 504), unknown: false, ms }
            }
        }
    }

    /// A JSON route. Err: no answer (a broken connection, a timeout).
    pub async fn post(&self, path: &str, body: &Value) -> Result<(u16, Value), String> {
        let r = self.req(reqwest::Method::POST, path).header("content-type", "application/json").body(body.to_string()).send().await.map_err(|e| format!("no answer: {}", e.is_timeout()))?;
        let st = r.status().as_u16();
        let b = r.bytes().await.map_err(|_| "body broke off".to_string())?;
        Ok((st, serde_json::from_slice(&b).unwrap_or(Value::Null)))
    }
    pub async fn get(&self, path: &str) -> Result<(u16, Value), String> {
        let r = self.req(reqwest::Method::GET, path).send().await.map_err(|e| format!("no answer: {}", e.is_timeout()))?;
        let st = r.status().as_u16();
        let b = r.bytes().await.map_err(|_| "body broke off".to_string())?;
        Ok((st, serde_json::from_slice(&b).unwrap_or(Value::Null)))
    }

    /// `POST /v1/export` with `filter`: calls `f` with each line (one span). Returns the number of lines.
    pub async fn export(&self, filter: &Value, mut f: impl FnMut(&[u8])) -> Result<u64, String> {
        let body = serde_json::json!({ "filter": filter });
        let r = self.req(reqwest::Method::POST, "/v1/export").header("content-type", "application/json").body(body.to_string()).send().await.map_err(|_| "export: no answer".to_string())?;
        if !r.status().is_success() {
            return Err(format!("export: status {}", r.status().as_u16()));
        }
        let mut s = r.bytes_stream();
        let mut buf: Vec<u8> = Vec::new();
        let mut n = 0;
        while let Some(chunk) = s.next().await {
            let chunk: Bytes = chunk.map_err(|_| "export: the stream broke off".to_string())?;
            buf.extend_from_slice(&chunk);
            let mut start = 0;
            while let Some(p) = buf[start..].iter().position(|c| *c == b'\n') {
                let line = &buf[start..start + p];
                if !line.is_empty() {
                    f(line);
                    n += 1;
                }
                start += p + 1;
            }
            buf.drain(..start);
        }
        if !buf.is_empty() {
            f(&buf);
            n += 1;
        }
        Ok(n)
    }
}

pub struct Grpc {
    c: TraceServiceClient<Channel>,
    tenant: Option<String>,
}

impl Grpc {
    pub async fn connect(port: u16, tenant: Option<String>) -> Result<Grpc, String> {
        let ch = tonic::transport::Endpoint::from_shared(format!("http://127.0.0.1:{port}"))
            .map_err(|e| e.to_string())?
            .timeout(Duration::from_secs(300))
            .connect()
            .await
            .map_err(|_| "gRPC: cannot connect".to_string())?;
        Ok(Grpc { c: TraceServiceClient::new(ch).max_encoding_message_size(usize::MAX).max_decoding_message_size(64 << 20), tenant })
    }
    pub async fn export(&mut self, req: ExportTraceServiceRequest) -> Answer {
        let t = Instant::now();
        let mut r = tonic::Request::new(req);
        if let Some(t) = &self.tenant {
            r.metadata_mut().insert("x-magpie-tenant", t.parse().expect("tenant id"));
        }
        let res = self.c.export(r).await;
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        match res {
            Ok(_) => Answer { ok: true, class: "OK".into(), refused: false, retry: false, unknown: false, ms },
            Err(st) => {
                use tonic::Code::*;
                let code = st.code();
                // A transport failure has no server message: tonic gives Unknown/Unavailable with its own text.
                let transport = st.metadata().is_empty() && matches!(code, Unknown | Unavailable | Cancelled) && st.message().contains("transport");
                Answer {
                    ok: false,
                    class: format!("{code:?} {}", if transport { "transport".into() } else { word(st.message()) }),
                    refused: !transport && !matches!(code, DeadlineExceeded | Cancelled | Unknown),
                    retry: matches!(code, Cancelled | DeadlineExceeded | Aborted | OutOfRange | Unavailable | DataLoss),
                    unknown: transport || matches!(code, DeadlineExceeded | Cancelled | Unknown),
                    ms,
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn word_keeps_only_the_class() {
        assert_eq!(super::word("BUSY: 16 writes run and 64 wait; send it again later"), "BUSY");
        assert_eq!(super::word("io: No space left on device (os error 28)"), "io");
        assert_eq!(super::word("TOO_MANY_SPANS: the request has 9 spans"), "TOO_MANY_SPANS");
        assert_eq!(super::word(""), "-");
        assert_eq!(super::word("100 tenant stores are open and all in use; try again"), "tenant");
        assert_eq!(super::word("42"), "-");
        assert_eq!(super::word("cannot open the store of tenant \"t1\": x"), "cannot");
    }
}
