//! One ingest POST with the contract's opt-in retry rule. Only a code from the contract's
//! errors table is surfaced; the message is dropped because it may echo request content.

use super::models::Rejection;
use crate::error::{Error, ErrorKind, Result};
use crate::json;
use crate::transport::{Transport, JSON_LIMIT};
use reqwest::Method;
use serde_json::{Map, Value};
use std::time::Duration;

const ERRORS: &[&str] = &[
    "validation_failed",
    "invalid_json",
    "invalid_event_name",
    "invalid_event_id",
    "invalid_anonymous_id",
    "invalid_user_id",
    "invalid_timestamp",
    "identity_missing",
    "properties_invalid",
    "properties_too_large",
    "traits_invalid",
    "trait_reserved",
    "consent_invalid",
    "context_invalid",
    "context_too_large",
    "item_invalid",
    "too_old",
    "attribute_unregistered",
    "attribute_limit_reached",
    "event_name_blocked",
    "event_name_limit_reached",
    "event_name_unregistered",
    "unauthorized",
    "identity_token_invalid",
    "forbidden",
    "origin_not_allowed",
    "app_id_not_allowed",
    "identity_token_required",
    "consent_not_allowed",
    "consent_wording_required",
    "not_found",
    "method_not_allowed",
    "event_id_conflict",
    "crm_identity_conflict",
    "profile_erasing",
    "phone_unlink_denied_consent",
    "payload_too_large",
    "batch_too_large",
    "unsupported_media_type",
    "rate_limited",
    "crm_quota_exceeded",
    "profile_cap_reached",
    "internal_error",
    "crm_unavailable",
];
const REJECTIONS: &[&str] = &[
    "item_invalid",
    "invalid_event_id",
    "invalid_timestamp",
    "invalid_anonymous_id",
    "invalid_user_id",
    "identity_missing",
    "invalid_event_name",
    "properties_invalid",
    "properties_too_large",
    "traits_invalid",
    "trait_reserved",
    "consent_invalid",
    "context_invalid",
    "context_too_large",
    "identity_token_required",
    "consent_not_allowed",
    "consent_wording_required",
    "too_old",
    "event_id_conflict",
    "dropped_consent",
    "attribute_unregistered",
    "attribute_limit_reached",
    "event_name_blocked",
    "event_name_limit_reached",
    "event_name_unregistered",
    "crm_identity_conflict",
    "profile_erasing",
    "profile_cap_reached",
    "phone_unlink_denied_consent",
];
const MAX_DELAY: u64 = 60_000;

pub(crate) struct Answered {
    pub accepted: usize,
    pub duplicate: usize,
    pub rejected: Vec<Rejection>,
}

/// The contract's schedule: min(60 s, 1 s * 2^attempt), equal jitter, at least Retry-After.
pub fn backoff(attempt: u32, random: f64, retry_after_ms: u64) -> u64 {
    let delay = MAX_DELAY.min(1000u64 << attempt.min(16));
    let jittered = (delay as f64 / 2.0 + random * delay as f64 / 2.0) as u64;
    MAX_DELAY.min(jittered.max(retry_after_ms))
}

fn code(body: Option<&Map<String, Value>>) -> Option<&str> {
    let inner = body.filter(|b| b.len() == 1)?.get("error")?.as_object()?;
    if inner.len() != 2 || !inner.get("message").is_some_and(Value::is_string) {
        return None;
    }
    inner.get("code")?.as_str().filter(|c| ERRORS.contains(c))
}

fn count(value: Option<&Value>, max: usize) -> Result<usize> {
    match value.and_then(Value::as_i64) {
        Some(n) if n >= 0 && n as usize <= max => Ok(n as usize),
        _ => Err(Error::protocol()),
    }
}

pub(crate) fn result(body: &Map<String, Value>, items: usize) -> Result<Answered> {
    let rows = body
        .get("rejected")
        .and_then(Value::as_array)
        .ok_or_else(Error::protocol)?;
    if body.len() != 3 || rows.len() > items {
        return Err(Error::protocol());
    }
    let (accepted, duplicate) = (
        count(body.get("accepted"), items)?,
        count(body.get("duplicate"), items)?,
    );
    let mut rejected = Vec::new();
    for row in rows {
        let m = row.as_object().filter(|m| m.len() == 2).ok_or_else(Error::protocol)?;
        let code = m.get("code").and_then(Value::as_str).filter(|c| REJECTIONS.contains(c));
        let code = code.ok_or_else(Error::protocol)?;
        rejected.push(Rejection {
            index: count(m.get("index"), items.saturating_sub(1))?,
            code: code.into(),
        });
    }
    if accepted + duplicate + rejected.len() > items {
        return Err(Error::protocol());
    }
    Ok(Answered {
        accepted,
        duplicate,
        rejected,
    })
}

pub(crate) struct Ingest {
    pub base: String,
    pub http: Transport,
    pub max_retries: u32,
}

impl Ingest {
    /// Posts with the retry rule; the body is rebuilt per attempt so only sent_at changes.
    pub async fn post(&self, path: &str, body: &dyn Fn() -> Result<Vec<u8>>, items: usize) -> Result<Answered> {
        let mut attempt = 0u32;
        loop {
            let (status, map, retry_after) = self.send(path, body()?).await?;
            if status == 200 {
                return result(map.as_ref().ok_or_else(Error::protocol)?, items);
            }
            // A 429 profile_cap_reached is the item's rejection, not back-pressure.
            let capped = status == 429 && code(map.as_ref()) == Some("profile_cap_reached");
            let retryable = status == 0 || status == 429 && !capped || status >= 500;
            if !retryable || attempt >= self.max_retries {
                if status == 0 {
                    return Err(Error::network());
                }
                return Err(Error::http(status, code(map.as_ref())));
            }
            let random = f64::from(u32::from_le_bytes(crate::encoding::random::<4>()?)) / f64::from(u32::MAX);
            tokio::time::sleep(Duration::from_millis(backoff(attempt, random, retry_after))).await;
            attempt += 1;
        }
    }

    /// (status, parsed body, Retry-After in ms); status 0 is a network failure.
    async fn send(&self, path: &str, body: Vec<u8>) -> Result<(u16, Option<Map<String, Value>>, u64)> {
        let url = format!("{}{}", self.base, path);
        let raw = match self
            .http
            .request(
                &url,
                Method::POST,
                Some((body, "application/json".into())),
                None,
                JSON_LIMIT,
            )
            .await
        {
            Ok(raw) => raw,
            Err(e) if e.kind() == ErrorKind::Network => return Ok((0, None, 0)),
            Err(e) => return Err(e),
        };
        let header = raw.header("retry-after").unwrap_or("");
        let retry_after = if (1..=6).contains(&header.len()) && header.bytes().all(|b| b.is_ascii_digit()) {
            header.parse::<u64>().unwrap_or(0) * 1000
        } else {
            0
        };
        let parsed = (|| {
            if raw.header("content-type") != Some("application/json") {
                return Err(Error::protocol());
            }
            self.http.reject_credential(&raw.body)?;
            json::parse_object(&raw.body)
        })();
        match parsed {
            Ok(map) => Ok((raw.status, Some(map), retry_after)),
            // An intermediary's 429 or 5xx often carries an HTML page; it is still retryable.
            Err(_) if raw.status == 429 || raw.status >= 500 => Ok((raw.status, None, retry_after)),
            Err(e) => Err(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{ERRORS, REJECTIONS};
    use serde_json::Value;
    use std::collections::BTreeSet;

    /// The transport keeps its own copy of the contract's two code vocabularies. A code the
    /// contract gains and the copy lacks turns a valid answer into a protocol failure, so both
    /// copies are held to contracts/v1/crm-ingest.schema.json here.
    #[test]
    fn code_sets_are_the_contract() {
        let path = format!(
            "{}/../../contracts/v1/crm-ingest.schema.json",
            env!("CARGO_MANIFEST_DIR")
        );
        let contract: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let strings = |value: &Value| -> Vec<String> {
            value
                .as_array()
                .unwrap()
                .iter()
                .map(|code| code.as_str().unwrap().to_owned())
                .collect()
        };
        let own = |codes: &[&str]| -> BTreeSet<String> { codes.iter().map(|code| (*code).to_owned()).collect() };
        let rejections: BTreeSet<String> = strings(&contract["$defs"]["rejection_code"]["enum"])
            .into_iter()
            .collect();
        let errors: BTreeSet<String> = contract["errors"]
            .as_object()
            .unwrap()
            .values()
            .flat_map(strings)
            .collect();
        assert!(!rejections.is_empty() && !errors.is_empty());
        assert_eq!(own(REJECTIONS), rejections);
        assert_eq!(own(ERRORS), errors);
    }
}
