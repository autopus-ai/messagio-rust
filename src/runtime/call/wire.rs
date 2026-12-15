//! Turns a prepared call into its one request and applies the checks every answer must pass,
//! whichever exchange carried it: no redirect, no content encoding, the byte limit, and no echo
//! of the credential. Every attempt of a retried call sends that same request.

use super::{Call, Credential, Op, Origin, USER_AGENT};
use crate::api_client::ApiClient;
use crate::encoding::percent;
use crate::error::{self, Error, Result};
use crate::exchange::{ExchangeError, HttpRequest, HttpResponse};
use crate::json::{self, Limits};
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};
use std::time::Duration;

/// One built request, ready to send any number of times.
pub(super) struct Prepared<'a> {
    client: &'a ApiClient,
    op: &'static Op,
    request: HttpRequest,
    secret: String,
}

impl<'a> Call<'a> {
    pub(super) fn prepare(self, accept: &str) -> Result<Prepared<'a>> {
        if let Some(error) = self.error {
            return Err(error);
        }
        let (client, op) = (self.client, self.op);
        let origin = match op.origin {
            Origin::Public => client.public.as_deref(),
            Origin::P5 => client.p5.as_deref(),
            Origin::CrmIngest => client.crm_ingest.as_deref(),
        };
        let origin = origin.ok_or_else(Error::validation)?;
        let mut query = Vec::new();
        let mut headers = vec![
            ("Accept".to_string(), accept.to_string()),
            ("Cache-Control".to_string(), "no-store".to_string()),
            ("User-Agent".to_string(), USER_AGENT.to_string()),
        ];
        let secret = match op.credential {
            Credential::ApiKey => client.api_key.as_deref(),
            Credential::IngestKey => client.ingest_key.as_deref(),
            Credential::Publishable(_) => client.publishable_key.as_deref(),
        };
        let secret = secret.ok_or_else(Error::validation)?;
        match op.credential {
            Credential::Publishable(name) => query.push((name.to_string(), secret.to_string())),
            _ => headers.push(("Authorization".to_string(), format!("Bearer {secret}"))),
        }
        query.extend(self.query);
        if let Some(key) = self.idempotency {
            headers.push(("Idempotency-Key".to_string(), key));
        }
        let body = self.body.map(|(bytes, content_type)| {
            headers.push(("Content-Type".to_string(), content_type));
            bytes
        });
        headers.extend(self.headers);
        let mut url = format!("{origin}{}", self.path);
        if !query.is_empty() {
            let pairs: Vec<String> = query
                .iter()
                .map(|(k, v)| format!("{}={}", percent(k), percent(v)))
                .collect();
            url = format!("{url}?{}", pairs.join("&"));
        }
        let request = HttpRequest {
            method: op.method,
            url,
            headers,
            body,
        };
        Ok(Prepared {
            client,
            op,
            request,
            secret: secret.to_string(),
        })
    }
}

impl Prepared<'_> {
    pub(super) async fn exchange(&self, timeout: Duration) -> Result<HttpResponse> {
        let op = self.op;
        let answer = self
            .client
            .exchange
            .exchange_within(self.request.clone(), op.max_response, timeout)
            .await;
        let raw = answer.map_err(|e| match e {
            ExchangeError::Network => Error::network(),
            ExchangeError::TooLarge => Error::protocol_code("response_too_large"),
            ExchangeError::Malformed => Error::protocol(),
        })?;
        if (300..400).contains(&raw.status) {
            return Err(Error::redirect(raw.status));
        }
        if raw.header("content-encoding").is_some() {
            return Err(Error::protocol());
        }
        if raw.body.len() > op.max_response {
            return Err(Error::protocol_code("response_too_large"));
        }
        let key = self.secret.as_bytes();
        if !key.is_empty() && raw.body.windows(key.len()).any(|w| w == key) {
            return Err(Error::protocol());
        }
        Ok(raw)
    }
}

pub(super) fn is_json(raw: &HttpResponse) -> bool {
    let media = raw.header("content-type").and_then(|t| t.split(';').next());
    media.is_some_and(|t| t.trim().eq_ignore_ascii_case("application/json"))
}

pub(super) fn refusal(raw: &HttpResponse, parsed: Option<&Result<Value>>) -> Error {
    let body = match parsed {
        Some(Ok(Value::Object(map))) => Some(map),
        _ => None::<&Map<String, Value>>,
    };
    error::api_error(raw.status, body, raw.header("x-request-id"), raw.header("retry-after"))
}

pub(super) fn decode_json<T: DeserializeOwned>(op: &Op, raw: &HttpResponse) -> Result<T> {
    let limits = Limits {
        depth: op.max_depth,
        tokens: op.max_tokens,
        floats: true,
    };
    let parsed = (is_json(raw) && !raw.body.is_empty()).then(|| json::parse_with(&raw.body, limits));
    if let Some(Ok(Value::Object(map))) = &parsed {
        error::pending_approval(raw.status, map)?;
    }
    if !op.accepts(raw.status) {
        return Err(refusal(raw, parsed.as_ref()));
    }
    let value = match parsed {
        Some(result) => result?,
        None if raw.body.is_empty() => Value::Null,
        None => return Err(Error::protocol_code("decode")),
    };
    serde_json::from_value(value).map_err(|_| Error::protocol_code("decode"))
}

pub(super) fn decode_bytes(op: &Op, raw: HttpResponse, media: &str) -> Result<Vec<u8>> {
    if !op.accepts(raw.status) {
        let parsed = (is_json(&raw) && !raw.body.is_empty()).then(|| json::parse(&raw.body));
        return Err(refusal(&raw, parsed.as_ref()));
    }
    let declared = raw
        .header("content-type")
        .and_then(|t| t.split(';').next())
        .map(str::trim);
    error::protocol(declared.is_some_and(|t| t.eq_ignore_ascii_case(media)))?;
    Ok(raw.body)
}
