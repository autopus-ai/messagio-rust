//! One sanitized error type. No variant carries upstream prose, a URL, request data, the API
//! key or the original transport error: only a closed kind, the HTTP status, a bounded refusal
//! code from the product's own vocabulary and, when the server stated one, its request id.

use serde_json::{Map, Value};

/// The closed failure kinds, matching the TypeScript and Java SDKs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ErrorKind {
    /// The caller's input was refused locally; nothing was sent.
    Validation,
    /// The server answered with a refusal status.
    Http,
    /// No complete answer arrived. After a mutation the outcome is unknown: reconcile with the
    /// persisted idempotency key instead of sending again under a new one.
    Network,
    /// The answer did not match the declared contract (framing, shape, size or redirects).
    Protocol,
}

/// Why 추가인증 (send authentication) is needed before this sender may send again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SendAuthRequirement {
    /// new_sender, expired, ip_changed, device_changed, bulk or another bounded token.
    pub reason: String,
    pub sender_id: Option<String>,
    pub bulk: bool,
}

/// A send held for a workspace OWNER or ADMIN (사후승인). Nothing was sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingApproval {
    pub approval_id: String,
    /// When the held send expires unsent, as the server's RFC 3339 instant.
    pub expires_at: String,
    pub replayed: bool,
}

/// A sanitized failure. `Display` is a fixed phrase per kind. Boxed so `Result` stays small.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("msgmcp {} error", kind_name(&.0.kind))]
pub struct Error(Box<Inner>);

#[derive(Debug, Clone, PartialEq, Eq)]
struct Inner {
    kind: ErrorKind,
    status: Option<u16>,
    code: String,
    request_id: Option<String>,
    send_auth: Option<SendAuthRequirement>,
    approval: Option<PendingApproval>,
    envelope: Option<&'static str>,
    retry_after: Option<u64>,
    idempotency_key: Option<String>,
    attempts: Option<u32>,
    no_retry: bool,
}

fn kind_name(kind: &ErrorKind) -> &'static str {
    match kind {
        ErrorKind::Validation => "validation",
        ErrorKind::Http => "http",
        ErrorKind::Network => "network",
        ErrorKind::Protocol => "protocol",
    }
}

/// Shorthand for results of this crate.
pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    pub(crate) fn new(kind: ErrorKind) -> Self {
        Error(Box::new(Inner {
            kind,
            status: None,
            code: kind_name(&kind).to_string(),
            request_id: None,
            send_auth: None,
            approval: None,
            envelope: None,
            retry_after: None,
            idempotency_key: None,
            attempts: None,
            no_retry: false,
        }))
    }
    pub(crate) fn validation() -> Self {
        Self::new(ErrorKind::Validation)
    }
    /// A local refusal that names the contract code the server would answer (CRM ingest).
    pub(crate) fn validation_code(code: &str) -> Self {
        let mut error = Self::validation();
        error.0.code = code.to_string();
        error
    }
    pub(crate) fn protocol() -> Self {
        Self::new(ErrorKind::Protocol)
    }
    /// A protocol failure with a finer code: `duplicate_key`, `depth_exceeded`, `token_limit`,
    /// `response_too_large`, `decode` or `redirect`.
    pub(crate) fn protocol_code(code: &str) -> Self {
        let mut error = Self::protocol();
        error.0.code = code.to_string();
        error
    }
    /// A refused 3xx answer: never followed, reported with its status.
    pub(crate) fn redirect(status: u16) -> Self {
        let mut error = Self::protocol_code("redirect");
        error.0.status = Some(status);
        error
    }
    pub(crate) fn network() -> Self {
        Self::new(ErrorKind::Network)
    }
    pub(crate) fn http(status: u16, code: Option<&str>) -> Self {
        let mut error = Self::new(ErrorKind::Http);
        error.0.status = Some(status);
        error.0.code = code.unwrap_or("http_error").to_string();
        error
    }
    pub fn kind(&self) -> ErrorKind {
        self.0.kind
    }
    /// The HTTP status of an `Http` failure.
    pub fn status(&self) -> Option<u16> {
        self.0.status
    }
    /// The declared refusal code, `http_error` for an unrecognised refusal, or the kind name.
    pub fn code(&self) -> &str {
        &self.0.code
    }
    /// The server's request id for support, when its refusal envelope stated one.
    pub fn request_id(&self) -> Option<&str> {
        self.0.request_id.as_deref()
    }
    /// Present only on `send_auth_required`.
    pub fn send_auth(&self) -> Option<&SendAuthRequirement> {
        self.0.send_auth.as_ref()
    }
    /// Present only on `post_approval_pending` (status 202).
    pub fn approval(&self) -> Option<&PendingApproval> {
        self.0.approval.as_ref()
    }
    /// The refusal envelope an `Http` failure arrived in: `p1` (flat `{code,message}`), `p2`
    /// (nested `{"error":{code,...}}`) or `error_string` (`{"error":"code",...}`).
    pub fn envelope(&self) -> Option<&'static str> {
        self.0.envelope
    }
    /// The server's `Retry-After` in seconds, when it stated one.
    pub fn retry_after(&self) -> Option<u64> {
        self.0.retry_after
    }
    /// The `Idempotency-Key` the failed request carried, if any. After an ambiguous failure, call
    /// again with it: it deduplicates acceptance of a request, not delivery.
    pub fn idempotency_key(&self) -> Option<&str> {
        self.0.idempotency_key.as_deref()
    }
    /// The attempts the call started.
    pub fn attempts(&self) -> Option<u32> {
        self.0.attempts
    }
    pub(crate) fn with_attempts(mut self, attempts: u32) -> Self {
        self.0.attempts = Some(attempts);
        self
    }
    pub(crate) fn refuses_retry(&self) -> bool {
        self.0.no_retry
    }
    /// Records the key the request carried; a local refusal sent nothing and keeps none.
    pub(crate) fn with_idempotency_key(mut self, key: Option<&str>) -> Self {
        if self.0.kind != ErrorKind::Validation {
            self.0.idempotency_key = key.map(str::to_string);
        }
        self
    }
}

pub(crate) fn require(valid: bool) -> Result<()> {
    if valid {
        Ok(())
    } else {
        Err(Error::validation())
    }
}

pub(crate) fn protocol(valid: bool) -> Result<()> {
    if valid {
        Ok(())
    } else {
        Err(Error::protocol())
    }
}

pub(crate) fn token(value: Option<&Value>, max: usize) -> Option<String> {
    match value {
        Some(Value::String(s)) if visible(s, max) => Some(s.clone()),
        _ => None,
    }
}

pub(crate) fn visible(s: &str, max: usize) -> bool {
    !s.is_empty() && s.len() <= max && s.bytes().all(|b| (b'!'..=b'~').contains(&b))
}

fn lower_token(s: &str, max: usize) -> bool {
    !s.is_empty() && s.len() <= max && s.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
}

/// The refusal of a contract-generated operation. Its codes come from the operation's declared
/// vocabulary, so any bounded lowercase token is kept (prose still collapses to `http_error`).
/// The request id falls back to the `X-Request-Id` header.
pub(crate) fn api_error(
    status: u16,
    body: Option<&Map<String, Value>>,
    request_id: Option<&str>,
    retry_after: Option<&str>,
) -> Error {
    let mut error = refusal(status, body);
    if error.0.request_id.is_none() {
        error.0.request_id = request_id.filter(|id| visible(id, 128)).map(str::to_string);
    }
    error.0.retry_after = retry_after
        .filter(|s| !s.is_empty() && s.len() <= 6 && s.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|s| s.parse().ok());
    error
}

/// Reads a refusal body in any envelope the product uses: the nested `{"error":{code,...}}`
/// member/P5/gate envelope, the flat public `{code,message}` one and the foreign-access
/// `{"error":"foreign_access_denied",...}` one.
fn refusal(status: u16, body: Option<&Map<String, Value>>) -> Error {
    let Some(body) = body else {
        return Error::http(status, None);
    };
    let (code, envelope, shape) = match body.get("error") {
        Some(Value::Object(inner)) => (inner.get("code"), Some(inner), "p2"),
        Some(code @ Value::String(_)) => (Some(code), None, "error_string"),
        _ if flat_p1(body) => (body.get("code"), None, "p1"),
        // Not an envelope the contract declares: the status alone, no code and no envelope.
        _ => return Error::http(status, None),
    };
    let stated = code.and_then(Value::as_str);
    let mut error = Error::http(status, stated.filter(|c| lower_token(c, 64)));
    error.0.envelope = stated.map(|_| shape);
    error.0.no_retry = shape == "p1" && body.get("retryable") == Some(&Value::Bool(false));
    let source = envelope.unwrap_or(body);
    error.0.request_id = token(source.get("request_id"), 128);
    if error.0.code == "send_auth_required" {
        if let Some(Value::String(reason)) = source.get("reason") {
            if lower_token(reason, 32) {
                error.0.send_auth = Some(SendAuthRequirement {
                    reason: reason.clone(),
                    sender_id: token(source.get("sender_id"), 128),
                    bulk: source.get("bulk") == Some(&Value::Bool(true)),
                });
            }
        }
    }
    error
}

/// The flat P1 refusal: `code` and a non-empty `message`, optionally `field`, `reason`, a
/// non-negative integer `index` and `request_id`, and the email guidance
/// (`impact`, `next_action`, `actor` strings, a boolean `retryable`, a non-negative integer
/// `retry_after_seconds`; their values are not kept). Any other or wrong-typed member is not P1.
fn flat_p1(body: &Map<String, Value>) -> bool {
    let text = |v: &Value| v.is_string();
    body.get("code").is_some_and(text)
        && body
            .get("message")
            .and_then(Value::as_str)
            .is_some_and(|m| !m.is_empty())
        && body.iter().all(|(name, value)| match name.as_str() {
            "code" | "message" | "field" | "reason" | "request_id" | "impact" | "next_action" | "actor" => text(value),
            "retryable" => value.is_boolean(),
            "index" | "retry_after_seconds" => value.is_u64(),
            _ => false,
        })
}

/// A 202 that is a hold rather than an acceptance; a malformed hold is a protocol failure.
pub(crate) fn pending_approval(status: u16, body: &Map<String, Value>) -> Result<()> {
    if status != 202 || body.get("status").and_then(Value::as_str) != Some("post_approval_pending") {
        return Ok(());
    }
    let id = token(body.get("approval_id"), 128).ok_or_else(Error::protocol)?;
    let expires = match body.get("expires_at") {
        Some(Value::String(s)) if !s.is_empty() && s.len() <= 64 => s.clone(),
        _ => return Err(Error::protocol()),
    };
    let mut error = Error::http(202, Some("post_approval_pending"));
    error.0.request_id = token(body.get("request_id"), 128);
    error.0.approval = Some(PendingApproval {
        approval_id: id,
        expires_at: expires,
        replayed: body.get("replayed") == Some(&Value::Bool(true)),
    });
    Err(error)
}
