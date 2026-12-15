//! The HTTP exchange under [`crate::ApiClient`]: one request, one answer. The default is a
//! `reqwest` client with redirects off, fixed timeouts and a size cap enforced while reading.
//! A custom [`Exchange`] (a proxy, a recorder, a test fake) receives fully built requests; the
//! client still refuses redirects, oversized bodies and content encodings on whatever it returns.

use crate::error::{Error, Result};
use crate::transport::Timeouts;
use reqwest::{redirect, Method, Url};
use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

/// One request exactly as the client built it: method, absolute URL, headers and body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpRequest {
    pub method: &'static str,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<Vec<u8>>,
}

/// One answer: status, headers in arrival order and the complete body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl HttpResponse {
    /// The first header with this name, compared case-insensitively.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

/// Why an exchange produced no answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExchangeError {
    /// No complete answer arrived (connect, reset, timeout). After a mutation the outcome is
    /// unknown: reconcile with the same idempotency key.
    Network,
    /// The body exceeded the operation's byte limit while it was read.
    TooLarge,
    /// The answer's framing was inconsistent (for example a wrong `Content-Length`).
    Malformed,
}

/// The boxed future an [`Exchange`] returns.
pub type ExchangeFuture<'a> =
    Pin<Box<dyn Future<Output = std::result::Result<HttpResponse, ExchangeError>> + Send + 'a>>;

/// Sends one request. Implementations must not retry or follow redirects, and should stop
/// reading once the body exceeds `limit` bytes.
pub trait Exchange: Send + Sync {
    fn exchange(&self, request: HttpRequest, limit: usize) -> ExchangeFuture<'_>;

    /// Sends one attempt, which should end within `timeout`: it can be shorter than the client's
    /// timeout when a retried call nears its deadline. An exchange that ignores it may run its
    /// attempt longer; a new attempt still starts only inside the deadline.
    fn exchange_within(&self, request: HttpRequest, limit: usize, timeout: Duration) -> ExchangeFuture<'_> {
        let _ = timeout;
        self.exchange(request, limit)
    }
}

/// The default exchange.
pub(crate) struct ReqwestExchange {
    http: reqwest::Client,
    overall: Duration,
}

impl ReqwestExchange {
    pub fn new(timeouts: Timeouts) -> Result<Self> {
        crate::error::require(timeouts.connect > Duration::ZERO && timeouts.overall > Duration::ZERO)?;
        let http = reqwest::Client::builder()
            .redirect(redirect::Policy::none())
            .connect_timeout(timeouts.connect)
            .timeout(timeouts.overall)
            .build()
            .map_err(|_| Error::validation())?;
        Ok(ReqwestExchange {
            http,
            overall: timeouts.overall,
        })
    }

    async fn run(
        &self,
        request: HttpRequest,
        limit: usize,
        timeout: Duration,
    ) -> std::result::Result<HttpResponse, ExchangeError> {
        let method = Method::from_bytes(request.method.as_bytes()).map_err(|_| ExchangeError::Malformed)?;
        let url = Url::parse(&request.url).map_err(|_| ExchangeError::Malformed)?;
        let mut builder = self.http.request(method, url).timeout(timeout);
        for (name, value) in &request.headers {
            builder = builder.header(name.as_str(), value.as_str());
        }
        if let Some(body) = request.body {
            builder = builder.body(body);
        }
        let mut response = builder.send().await.map_err(|_| ExchangeError::Network)?;
        let status = response.status().as_u16();
        let headers: Vec<(String, String)> = response
            .headers()
            .iter()
            .filter_map(|(k, v)| Some((k.as_str().to_string(), v.to_str().ok()?.to_string())))
            .collect();
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| ExchangeError::Network)? {
            if chunk.len() > limit - body.len() {
                return Err(ExchangeError::TooLarge);
            }
            body.extend_from_slice(&chunk);
        }
        let answer = HttpResponse { status, headers, body };
        if let Some(length) = answer.header("content-length") {
            if length != answer.body.len().to_string() {
                return Err(ExchangeError::Malformed);
            }
        }
        Ok(answer)
    }
}

impl Exchange for ReqwestExchange {
    fn exchange(&self, request: HttpRequest, limit: usize) -> ExchangeFuture<'_> {
        self.exchange_within(request, limit, self.overall)
    }

    fn exchange_within(&self, request: HttpRequest, limit: usize, timeout: Duration) -> ExchangeFuture<'_> {
        Box::pin(async move {
            tokio::time::timeout(timeout, self.run(request, limit, timeout))
                .await
                .map_err(|_| ExchangeError::Network)?
        })
    }
}
