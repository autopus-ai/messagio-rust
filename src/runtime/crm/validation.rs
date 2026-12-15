//! Local item checks in the contract's x-rejection-precedence order, so an item this client
//! refuses carries exactly the code the server would answer. The shared vectors under
//! contracts/v1/crm-vectors pin every rule; the server stays authoritative.

use super::json::bytes;
use crate::time;
use serde_json::{Map, Value};

fn chars(s: &str) -> usize {
    s.chars().count()
}

/// `^[a-z][a-z0-9_.:]{0,63}$` with no run of six ASCII digits.
pub fn event_name(name: &Value) -> bool {
    let Some(s) = name.as_str() else { return false };
    let b = s.as_bytes();
    let shape = !b.is_empty()
        && b.len() <= 64
        && b[0].is_ascii_lowercase()
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || b"_.:".contains(c));
    shape && !b.windows(6).any(|w| w.iter().all(u8::is_ascii_digit))
}

const PII: [&str; 10] = [
    "phone", "mobile", "tel", "email", "mail", "rrn", "jumin", "ssn", "card", "password",
];

/// Whether a key matches the contract's pii_hint_pattern, case-insensitively.
pub fn pii_hint(key: &str) -> bool {
    key.to_ascii_lowercase()
        .split(['_', '.', ':', '-'])
        .any(|part| PII.contains(&part) || part == "passwd")
}

fn event_id(s: &str) -> bool {
    !s.is_empty() && s.len() <= 128 && s.bytes().all(|b| (b'!'..=b'~').contains(&b))
}

fn anonymous_id(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 36
        && b.iter().enumerate().all(|(i, c)| match i {
            8 | 13 | 18 | 23 => *c == b'-',
            _ => c.is_ascii_digit() || (b'a'..=b'f').contains(c),
        })
        && b[14] == b'4'
        && b"89ab".contains(&b[19])
}

/// `[^\x00-\x1f\x7f]{1,128}` in code points.
pub fn user_id(s: &str) -> bool {
    (1..=128).contains(&chars(s)) && !s.chars().any(|c| c < ' ' || c == '\x7f')
}

fn timestamp(value: Option<&Value>) -> bool {
    let Some(s) = value.and_then(Value::as_str) else {
        return false;
    };
    matches!(s.len(), 20 | 22..=24) && (s.len() == 20 || s.as_bytes()[19] == b'.') && time::parse(s).is_some()
}

fn property_key(k: &str) -> bool {
    (1..=64).contains(&k.len()) && k.bytes().all(|b| b.is_ascii_alphanumeric() || b"_.:-".contains(&b))
}

fn scalar(value: &Value) -> bool {
    matches!(
        value,
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_)
    )
}

// Depth counts the properties object as 1 and each nested container as one more level.
fn property(value: &Value, depth: u32) -> bool {
    match value {
        Value::String(s) => s.len() <= 1024,
        v if scalar(v) => true,
        _ if depth >= 2 => false,
        Value::Array(list) => list.len() <= 64 && list.iter().all(|v| property(v, depth + 1)),
        Value::Object(map) => object(map, depth + 1),
        _ => false,
    }
}

fn object(map: &Map<String, Value>, depth: u32) -> bool {
    map.len() <= 64 && map.iter().all(|(k, v)| property_key(k) && property(v, depth))
}

fn properties(value: &Value) -> Option<&'static str> {
    match value {
        Value::Object(map) if object(map, 1) => (bytes(value) > 8192).then_some("properties_too_large"),
        _ => Some("properties_invalid"),
    }
}

fn trait_key(k: &str) -> bool {
    let b = k.as_bytes();
    (1..=40).contains(&b.len())
        && b[0].is_ascii_lowercase()
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'_')
}

/// A secret key's identify may carry `traits.email` (a non-empty string, or null to remove it)
/// where the email channel runs; a publishable key's is reserved (x-semantics.email_trait).
fn traits(value: &Value, secret: bool) -> Option<&'static str> {
    let Some(map) = value.as_object().filter(|m| m.len() <= 100) else {
        return Some("traits_invalid");
    };
    let mut reserved = false;
    for (k, v) in map {
        if !trait_key(k) || !scalar(v) || v.as_str().is_some_and(|s| chars(s) > 256) {
            return Some("traits_invalid");
        }
        if secret && k == "email" {
            if !v.is_null() && v.as_str().is_none_or(|s| s.is_empty()) {
                return Some("traits_invalid");
            }
            continue;
        }
        reserved |= ["email", "name", "external_id"].contains(&k.as_str());
    }
    reserved.then_some("trait_reserved")
}

fn consent(value: &Value) -> Option<&'static str> {
    let ok = value.as_object().is_some_and(|m| {
        !m.is_empty()
            && m.iter().all(|(k, v)| {
                (k == "analytics" || k == "marketing") && matches!(v.as_str(), Some("GRANTED" | "DENIED"))
            })
    });
    (!ok).then_some("consent_invalid")
}

fn short(value: &Value) -> bool {
    value.as_str().is_some_and(|s| chars(s) <= 64)
}

fn context(value: &Value) -> Option<&'static str> {
    let Some(map) = value.as_object() else {
        return Some("context_invalid");
    };
    for (key, v) in map {
        if key == "locale" || key == "timezone" {
            if !short(v) {
                return Some("context_invalid");
            }
            continue;
        }
        let fields: &[&str] = match key.as_str() {
            "library" => &["name", "version"],
            "app" => &["id", "version", "build"],
            "os" => &["name", "version"],
            _ => return Some("context_invalid"),
        };
        let Some(inner) = v.as_object() else {
            return Some("context_invalid");
        };
        if !inner.iter().all(|(f, x)| fields.contains(&f.as_str()) && short(x)) {
            return Some("context_invalid");
        }
        let filled = |f: &str| inner.get(f).and_then(Value::as_str).is_some_and(|s| !s.is_empty());
        if key == "library" && !(filled("name") && filled("version")) {
            return Some("context_invalid");
        }
    }
    (bytes(value) > 1024).then_some("context_too_large")
}

const TRACK_KEYS: [&str; 8] = [
    "type",
    "event_id",
    "event",
    "anonymous_id",
    "user_id",
    "timestamp",
    "properties",
    "context",
];
const IDENTIFY_KEYS: [&str; 8] = [
    "type",
    "event_id",
    "anonymous_id",
    "user_id",
    "timestamp",
    "traits",
    "consent",
    "context",
];

/// The first refusal in precedence order, or `None`. `client` selects the publishable route.
pub fn validate(value: &Value, client: bool, token: bool) -> Option<&'static str> {
    let Some(item) = value.as_object() else {
        return Some("item_invalid");
    };
    let keys: &[&str] = match item.get("type").and_then(Value::as_str) {
        Some("track") => &TRACK_KEYS,
        Some("identify") => &IDENTIFY_KEYS,
        _ => return Some("item_invalid"),
    };
    let track = keys == TRACK_KEYS;
    if !item.keys().all(|k| keys.contains(&k.as_str())) {
        return Some("item_invalid");
    }
    if !item.get("event_id").and_then(Value::as_str).is_some_and(event_id) {
        return Some("invalid_event_id");
    }
    if !timestamp(item.get("timestamp")) {
        return Some("invalid_timestamp");
    }
    let (anonymous, user) = (item.get("anonymous_id"), item.get("user_id"));
    if anonymous.is_some_and(|a| !a.as_str().is_some_and(anonymous_id)) {
        return Some("invalid_anonymous_id");
    }
    if user.is_some_and(|u| !u.as_str().is_some_and(user_id)) {
        return Some("invalid_user_id");
    }
    if anonymous.is_none() && user.is_none() {
        return Some("identity_missing");
    }
    let checks = if track {
        let name = (!item.get("event").is_some_and(event_name)).then_some("invalid_event_name");
        [name, item.get("properties").and_then(properties)]
    } else {
        [
            item.get("traits").and_then(|t| traits(t, !client)),
            item.get("consent").and_then(consent),
        ]
    };
    if let Some(code) = checks.into_iter().flatten().next() {
        return Some(code);
    }
    if let Some(code) = item.get("context").and_then(context) {
        return Some(code);
    }
    if client && (user.is_some() || item.contains_key("traits")) && !token {
        return Some("identity_token_required");
    }
    let marketing = item
        .get("consent")
        .and_then(|c| c.get("marketing"))
        .and_then(Value::as_str);
    if client && marketing == Some("GRANTED") {
        return Some("consent_not_allowed");
    }
    None
}

/// The server's skew correction and window: (outcome, corrected timestamp, adjusted).
pub fn adjust_clock(
    received_at: &str,
    sent_at: Option<&str>,
    timestamp: &str,
) -> Option<(&'static str, Option<String>, bool)> {
    let received = time::millis(time::parse(received_at)?);
    let mut occurred = time::millis(time::parse(timestamp)?);
    let mut adjusted = false;
    if let Some(sent) = sent_at {
        let offset = received - time::millis(time::parse(sent)?);
        if offset.abs() > 60_000 {
            occurred += offset;
            adjusted = true;
        }
    }
    let stamp = |ms: i64| time::format_millis(time::from_millis(ms)).ok();
    Some(if occurred < received - 2_592_000_000 {
        ("too_old", None, adjusted)
    } else if occurred > received + 600_000 {
        ("clamped", stamp(received), true)
    } else {
        ("accepted", stamp(occurred), adjusted)
    })
}

/// Greedy in-order cutting: overhead plus every item plus one comma per item after the first.
/// Returns the chunks of positions and the positions too large for any request.
pub fn split(sizes: &[usize], max_items: usize, max_bytes: usize, overhead: usize) -> (Vec<Vec<usize>>, Vec<usize>) {
    let (mut chunks, mut oversize, mut current) = (Vec::new(), Vec::new(), Vec::new());
    let mut used = overhead;
    for (index, &size) in sizes.iter().enumerate() {
        if overhead + size > max_bytes {
            oversize.push(index);
            continue;
        }
        let cost = if current.is_empty() { size } else { size + 1 };
        if current.len() == max_items || used + cost > max_bytes {
            chunks.push(std::mem::take(&mut current));
            used = overhead;
        }
        used += if current.is_empty() { size } else { size + 1 };
        current.push(index);
    }
    if !current.is_empty() {
        chunks.push(current);
    }
    (chunks, oversize)
}
