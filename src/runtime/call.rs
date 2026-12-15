//! One contract operation call. Generated methods describe the operation once (an [`Op`]), add
//! path values, query and header members, a body and the idempotency key, then `send`. Input
//! refusals are deferred to `send`, which fails before anything leaves the process.

use crate::api_client::ApiClient;
use crate::encoding::{percent, uuid_v4};
use crate::error::{self, Error, Result};
use crate::generated::defaults;

use crate::runtime::retry::drive;
pub(crate) use crate::runtime::retry::Retry;
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::Value;

/// `User-Agent` of every contract-generated request.
pub(crate) const USER_AGENT: &str = concat!("msgmcp-sdk-rust/", env!("CARGO_PKG_VERSION"));

/// Which caller-supplied origin an operation is served from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Origin {
    Public,
    P5,
    CrmIngest,
}

/// How an operation authenticates: a bearer key, or a publishable key in the named query member.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Credential {
    ApiKey,
    IngestKey,
    Publishable(&'static str),
}

/// The static facts of one operation, as the contract states them.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Op {
    pub method: &'static str,
    pub path: &'static str,
    pub origin: Origin,
    pub credential: Credential,
    /// Accepted success statuses; empty accepts any 2xx (the contract's `2XX`).
    pub statuses: &'static [u16],
    /// The contract's `x-msgmcp-retry`.
    pub retry: Retry,
    pub max_body: usize,
    pub max_response: usize,
    pub max_depth: usize,
    pub max_tokens: usize,
}

impl Op {
    /// Bounds used where the contract states none: a 1 MiB request, 262,144 values, and the
    /// answer cap and nesting depth every SDK shares (`generated::defaults`: 4 MiB, depth 64).
    pub const DEFAULT: Op = Op {
        method: "GET",
        path: "/",
        origin: Origin::Public,
        credential: Credential::ApiKey,
        statuses: &[200],
        retry: Retry::Never,
        max_body: 1 << 20,
        max_response: defaults::MAX_RESPONSE,
        max_depth: defaults::MAX_DEPTH,
        max_tokens: 262_144,
    };

    fn accepts(&self, status: u16) -> bool {
        if self.statuses.is_empty() {
            (200..300).contains(&status)
        } else {
            self.statuses.contains(&status)
        }
    }
}

/// One part of a `multipart/form-data` body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part {
    pub name: String,
    pub content_type: String,
    pub data: Vec<u8>,
}

pub(crate) struct Call<'a> {
    client: &'a ApiClient,
    op: &'static Op,
    path: String,
    query: Vec<(String, String)>,
    headers: Vec<(String, String)>,
    body: Option<(Vec<u8>, String)>,
    idempotency: Option<String>,
    error: Option<Error>,
}

impl ApiClient {
    pub(crate) fn call(&self, op: &'static Op) -> Call<'_> {
        let mut call = Call {
            client: self,
            op,
            path: op.path.to_string(),
            query: Vec::new(),
            headers: Vec::new(),
            body: None,
            idempotency: None,
            error: None,
        };
        if op.path.contains("{workspace_id}") {
            match self.workspace() {
                Ok(workspace) => call.path("workspace_id", workspace),
                Err(e) => call.fail(e),
            }
        }
        call
    }
}

/// Serialises params into `(wire name, text)` pairs; absent members are skipped.
fn members<T: Serialize>(value: &T) -> Result<Vec<(String, String)>> {
    let Value::Object(map) = serde_json::to_value(value).map_err(|_| Error::validation())? else {
        return Err(Error::validation());
    };
    let mut out = Vec::new();
    for (name, value) in map {
        let text = match value {
            Value::Null => continue,
            Value::String(s) => s,
            Value::Number(n) => n.to_string(),
            Value::Bool(b) => b.to_string(),
            _ => return Err(Error::validation()),
        };
        out.push((name, text));
    }
    Ok(out)
}

/// The canonical JSON body: refuses objects whose member names collide case-insensitively.
fn canonical<T: Serialize>(value: &T) -> Result<Vec<u8>> {
    fn check(value: &Value) -> Result<()> {
        match value {
            Value::Object(map) => {
                let mut seen = std::collections::HashSet::new();
                for (key, member) in map {
                    error::require(seen.insert(key.to_lowercase()))?;
                    check(member)?;
                }
                Ok(())
            }
            Value::Array(items) => items.iter().try_for_each(check),
            _ => Ok(()),
        }
    }
    let value = serde_json::to_value(value).map_err(|_| Error::validation())?;
    check(&value)?;
    serde_json::to_vec(&value).map_err(|_| Error::validation())
}

fn token(s: &str) -> bool {
    !s.is_empty() && s.len() <= 256 && !s.bytes().any(|b| b.is_ascii_control() || b == b'"')
}

impl Call<'_> {
    fn fail(&mut self, error: Error) {
        self.error.get_or_insert(error);
    }

    /// Substitutes one path parameter as a single escaped segment.
    pub fn path(&mut self, name: &str, value: &str) {
        if value.is_empty() || value == "." || value == ".." {
            return self.fail(Error::validation());
        }
        self.path = self.path.replace(&format!("{{{name}}}"), &percent(value));
    }

    pub fn query<T: Serialize>(&mut self, params: &T) {
        match members(params) {
            Ok(pairs) => self.query.extend(pairs),
            Err(e) => self.fail(e),
        }
    }

    pub fn headers<T: Serialize>(&mut self, headers: &T) {
        match members(headers) {
            Ok(pairs) if pairs.iter().all(|(_, v)| token(v)) => self.headers.extend(pairs),
            Ok(_) => self.fail(Error::validation()),
            Err(e) => self.fail(e),
        }
    }

    pub fn json<T: Serialize>(&mut self, body: &T) {
        match canonical(body) {
            Ok(bytes) if bytes.len() <= self.op.max_body => self.body = Some((bytes, "application/json".into())),
            Ok(_) => self.fail(Error::validation()),
            Err(e) => self.fail(e),
        }
    }

    pub fn multipart(&mut self, parts: &[Part]) {
        let valid = !parts.is_empty() && parts.iter().all(|p| token(&p.name) && token(&p.content_type));
        let boundary = uuid_v4().map(|id| format!("msgmcp-{id}"));
        let Ok(boundary) = boundary.and_then(|b| error::require(valid).map(|_| b)) else {
            return self.fail(Error::validation());
        };
        let mut body = Vec::new();
        for part in parts {
            let head = format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"{}\"\r\nContent-Type: {}\r\n\r\n",
                part.name, part.content_type
            );
            body.extend_from_slice(head.as_bytes());
            body.extend_from_slice(&part.data);
            body.extend_from_slice(b"\r\n");
        }
        body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
        let collides = parts
            .iter()
            .any(|p| p.data.windows(boundary.len()).any(|w| w == boundary.as_bytes()));
        if collides || body.len() > self.op.max_body {
            return self.fail(Error::validation());
        }
        self.body = Some((body, format!("multipart/form-data; boundary={boundary}")));
    }

    /// The one part of a binary upload (an image) as the raw body with its own content type;
    /// its name is not sent.
    pub fn binary(&mut self, parts: &[Part]) {
        match parts {
            [part] if token(&part.content_type) && part.data.len() <= self.op.max_body => {
                self.body = Some((part.data.clone(), part.content_type.clone()));
            }
            _ => self.fail(Error::validation()),
        }
    }

    /// Sends the request and decodes a JSON answer into `T`. A 202 hold is raised as
    /// `post_approval_pending`; a refusal becomes a typed `Http` error. Any failure after the
    /// request was built reports the Idempotency-Key it carried.
    pub async fn send<T: DeserializeOwned>(self) -> Result<T> {
        let key = self.idempotency.clone();
        self.send_json()
            .await
            .map_err(|e| e.with_idempotency_key(key.as_deref()))
    }

    async fn send_json<T: DeserializeOwned>(self) -> Result<T> {
        let (client, op) = (self.client, self.op);
        let prepared = self.prepare("application/json")?;
        drive(client, op, |timeout| {
            let prepared = &prepared;
            async move {
                let raw = prepared.exchange(timeout).await?;
                decode_json(op, &raw)
            }
        })
        .await
    }

    /// Sends the request and returns a binary answer of the declared media type.
    pub async fn bytes(self, media: &str) -> Result<Vec<u8>> {
        let key = self.idempotency.clone();
        self.send_bytes(media)
            .await
            .map_err(|e| e.with_idempotency_key(key.as_deref()))
    }

    async fn send_bytes(self, media: &str) -> Result<Vec<u8>> {
        let (client, op) = (self.client, self.op);
        let prepared = self.prepare(media)?;
        drive(client, op, |timeout| {
            let prepared = &prepared;
            async move {
                let raw = prepared.exchange(timeout).await?;
                decode_bytes(op, raw, media)
            }
        })
        .await
    }
}

// Building the request and the transport-level answer checks.
mod wire;
// The required and the optional Idempotency-Key.
mod idempotency;

use wire::{decode_bytes, decode_json};
