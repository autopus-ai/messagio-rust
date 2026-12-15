//! One bounded HTTP exchange: no redirects, no retries, no content encodings, a fixed deadline,
//! a size cap enforced while reading, and the credential never echoed back.

use crate::error::{self, require, Error, Result};
use crate::generated::defaults;
use reqwest::header::{HeaderMap, HeaderValue, ACCEPT, AUTHORIZATION, CACHE_CONTROL, CONTENT_TYPE};
use reqwest::{redirect, Method, Url};

use std::time::Duration;

/// JSON answers are capped at 64 KiB.
pub(crate) const JSON_LIMIT: usize = 65_536;
const USER_AGENT: &str = concat!("msgmcp-sdk-rust/", env!("CARGO_PKG_VERSION"));

/// Timeouts of one client. Defaults: 10 s to connect, 30 s for the whole exchange.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Timeouts {
    pub connect: Duration,
    pub overall: Duration,
}

impl Default for Timeouts {
    fn default() -> Self {
        Timeouts {
            connect: Duration::from_secs(10),
            overall: defaults::TIMEOUT,
        }
    }
}

pub(crate) struct Raw {
    pub status: u16,
    pub headers: HeaderMap,
    pub body: Vec<u8>,
}

impl Raw {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).and_then(|v| v.to_str().ok())
    }
}

pub(crate) struct Transport {
    http: reqwest::Client,
    key: String,
    overall: Duration,
}

/// Validates an explicit origin: https, or http on a literal loopback host; no credentials,
/// path, query or fragment. Returns `scheme://authority` without a trailing slash.
pub(crate) fn origin(value: &str) -> Result<String> {
    let url = Url::parse(value).map_err(|_| Error::validation())?;
    let host = url.host_str().unwrap_or("");
    let loopback = matches!(host, "localhost" | "127.0.0.1" | "[::1]");
    require(
        !host.is_empty()
            && url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none()
            && url.path() == "/"
            && (url.scheme() == "https" || url.scheme() == "http" && loopback),
    )?;
    let authority = match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_string(),
    };
    Ok(format!("{}://{}", url.scheme(), authority))
}

impl Transport {
    pub fn new(key: &str, timeouts: Timeouts) -> Result<Self> {
        require(timeouts.connect > Duration::ZERO && timeouts.overall > Duration::ZERO)?;
        let http = reqwest::Client::builder()
            .redirect(redirect::Policy::none())
            .connect_timeout(timeouts.connect)
            .timeout(timeouts.overall)
            .user_agent(USER_AGENT)
            .build()
            .map_err(|_| Error::validation())?;
        Ok(Transport {
            http,
            key: key.to_string(),
            overall: timeouts.overall,
        })
    }

    pub async fn request(
        &self,
        url: &str,
        method: Method,
        body: Option<(Vec<u8>, String)>,
        idempotency: Option<&str>,
        limit: usize,
    ) -> Result<Raw> {
        let url = Url::parse(url).map_err(|_| Error::validation())?;
        let mut builder = self
            .http
            .request(method, url)
            .header(ACCEPT, "application/json")
            .header(CACHE_CONTROL, "no-store");
        let bearer = HeaderValue::from_str(&format!("Bearer {}", self.key)).map_err(|_| Error::validation())?;
        builder = builder.header(AUTHORIZATION, bearer);
        if let Some(key) = idempotency {
            require(error::visible(key, 128))?;
            builder = builder.header("Idempotency-Key", key);
        }
        if let Some((bytes, content_type)) = body {
            builder = builder.header(CONTENT_TYPE, content_type).body(bytes);
        }
        let exchange = async {
            let mut response = builder.send().await.map_err(|_| Error::network())?;
            let status = response.status().as_u16();
            let headers = response.headers().clone();
            if (300..400).contains(&status) || headers.contains_key("content-encoding") {
                return Err(Error::protocol());
            }
            let mut out = Vec::new();
            while let Some(chunk) = response.chunk().await.map_err(|_| Error::network())? {
                if chunk.len() > limit - out.len() {
                    return Err(Error::protocol());
                }
                out.extend_from_slice(&chunk);
            }
            if let Some(length) = headers.get("content-length") {
                if length.to_str().ok() != Some(out.len().to_string().as_str()) {
                    return Err(Error::protocol());
                }
            }
            Ok(Raw {
                status,
                headers,
                body: out,
            })
        };
        tokio::time::timeout(self.overall, exchange)
            .await
            .map_err(|_| Error::network())?
    }

    /// Refuses an answer that echoes the credential.
    pub fn reject_credential(&self, bytes: &[u8]) -> Result<()> {
        let key = self.key.as_bytes();
        let echoed = !key.is_empty() && bytes.windows(key.len()).any(|w| w == key);
        if echoed {
            Err(Error::protocol())
        } else {
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::origin;
    #[test]
    fn origins() {
        assert_eq!(origin("https://api.example.com/").unwrap(), "https://api.example.com");
        assert_eq!(origin("http://127.0.0.1:8080").unwrap(), "http://127.0.0.1:8080");
        assert_eq!(origin("http://[::1]:9").unwrap(), "http://[::1]:9");
        for bad in [
            "http://api.example.com",
            "https://user:pw@api.example.com",
            "https://api.example.com/v1",
            "https://api.example.com/?a=1",
            "https://api.example.com/#x",
            "ftp://api.example.com",
            "not a url",
        ] {
            assert!(origin(bad).is_err(), "{bad}");
        }
    }
}
