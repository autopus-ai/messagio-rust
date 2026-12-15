//! Local input checks and request encoding, mirroring the Java SDK's `Inputs`.

use crate::encoding::form;
use crate::error::{require, visible, Result};
use crate::models::*;
use crate::time;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashSet};
use std::time::Duration;

pub(crate) const STATES: [&str; 7] = [
    "accepted",
    "dispatching",
    "provider_accepted",
    "sent",
    "delivered",
    "failed",
    "delivery_unknown",
];
/// The declared reporting channel set, in contract order (contracts/v1/message-list).
pub(crate) const CHANNELS: [&str; 7] = ["SMS", "LMS", "MMS", "ALIMTALK", "FRIENDTALK", "RCS", "NAVERTALK"];

pub(crate) fn visible_input(value: &str, max: usize) -> Result<()> {
    require(visible(value, max))
}

/// One escaped path segment; inputs can never add segments, queries or another authority.
pub(crate) fn segment(value: &str) -> Result<String> {
    visible_input(value, 128)?;
    require(value != "." && value != ".." && !value.contains(['\\', '/', '?', '#', '%']))?;
    Ok(form(value))
}

pub(crate) fn e164(value: &str) -> bool {
    let b = value.as_bytes();
    b.len() >= 9
        && b.len() <= 16
        && b[0] == b'+'
        && (b'1'..=b'9').contains(&b[1])
        && b[2..].iter().all(u8::is_ascii_digit)
}

fn bytes(value: &str, max: usize, required: bool) -> Result<()> {
    require((!required || !value.is_empty()) && value.len() <= max)
}

fn variable_name(key: &str) -> bool {
    let b = key.as_bytes();
    !b.is_empty()
        && b.len() <= 32
        && b[0].is_ascii_alphabetic()
        && b.iter().all(|c| c.is_ascii_alphanumeric() || *c == b'_')
}

fn variables(values: &BTreeMap<String, String>) -> Result<Option<Value>> {
    require(values.len() <= 16)?;
    for (key, value) in values {
        require(variable_name(key))?;
        bytes(value, 512, false)?;
    }
    Ok((!values.is_empty()).then(|| json!(values)))
}

struct Shared<'a> {
    sender_id: &'a str,
    classification: Classification,
    mode: Mode,
    requested_type: MessageType,
    title: Option<&'a str>,
    body: &'a str,
    asset_id: Option<&'a str>,
    advertising: &'a AdOptions,
}

fn shared(c: &Shared) -> Result<Map<String, Value>> {
    bytes(c.sender_id, 128, true)?;
    require(matches!(
        c.requested_type,
        MessageType::Sms | MessageType::Lms | MessageType::Mms | MessageType::Auto
    ))?;
    bytes(c.body, 2000, true)?;
    let mut map = Map::new();
    map.insert("sender_id".into(), c.sender_id.into());
    Ok(map)
}

fn finish(mut map: Map<String, Value>, c: &Shared) -> Result<Vec<u8>> {
    map.insert("classification".into(), c.classification.as_str().into());
    map.insert("mode".into(), c.mode.as_str().into());
    map.insert("requested_type".into(), c.requested_type.as_str().into());
    map.insert("body".into(), c.body.into());
    crate::advertising::wire(c.classification, c.advertising, &mut map)?;
    if let Some(title) = c.title {
        bytes(title, 64, false)?;
        map.insert("title".into(), title.into());
    }
    match c.asset_id {
        Some(asset) => {
            visible_input(asset, 128)?;
            require(matches!(c.requested_type, MessageType::Mms | MessageType::Auto))?;
            map.insert("media".into(), json!([{ "asset_id": asset }]));
        }
        None => require(c.requested_type != MessageType::Mms)?,
    }
    bounded(&Value::Object(map))
}

pub(crate) fn bounded(value: &Value) -> Result<Vec<u8>> {
    let out = serde_json::to_vec(value).map_err(|_| crate::Error::validation())?;
    require(out.len() <= 16384)?;
    Ok(out)
}

pub(crate) fn composition(c: &Composition) -> Result<Vec<u8>> {
    let s = Shared {
        sender_id: &c.sender_id,
        classification: c.classification,
        mode: c.mode,
        requested_type: c.requested_type,
        title: c.title.as_deref(),
        body: &c.body,
        asset_id: c.asset_id.as_deref(),
        advertising: &c.advertising,
    };
    let mut map = shared(&s)?;
    require(e164(&c.recipient))?;
    map.insert("recipient".into(), c.recipient.clone().into());
    if let Some(v) = variables(&c.variables)? {
        map.insert("variables".into(), v);
    }
    finish(map, &s)
}

pub(crate) fn group(c: &GroupComposition) -> Result<Vec<u8>> {
    let s = Shared {
        sender_id: &c.sender_id,
        classification: c.classification,
        mode: c.mode,
        requested_type: c.requested_type,
        title: c.title.as_deref(),
        body: &c.body,
        asset_id: c.asset_id.as_deref(),
        advertising: &c.advertising,
    };
    let mut map = shared(&s)?;
    require(!c.recipients.is_empty() && c.recipients.len() <= 100)?;
    let mut seen = HashSet::new();
    let mut entries = Vec::with_capacity(c.recipients.len());
    for entry in &c.recipients {
        require(e164(&entry.recipient) && seen.insert(entry.recipient.as_str()))?;
        let mut one = Map::new();
        one.insert("recipient".into(), entry.recipient.clone().into());
        if let Some(v) = variables(&entry.variables)? {
            one.insert("variables".into(), v);
        }
        entries.push(Value::Object(one));
    }
    map.insert("recipients".into(), Value::Array(entries));
    finish(map, &s)
}

pub(crate) fn quote_product(value: &str) -> bool {
    value == "message.sms" || value == "message.lms"
}

pub(crate) fn quote(input: &QuoteInput) -> Result<Vec<u8>> {
    require(quote_product(&input.product_code) && (1..=1_000_000).contains(&input.quantity))?;
    bounded(&json!({ "product_code": input.product_code, "quantity": input.quantity }))
}

pub(crate) type Query = Vec<(&'static str, String)>;

fn limit(values: &mut Query, limit: Option<u32>) -> Result<()> {
    if let Some(limit) = limit {
        require((1..=100).contains(&limit))?;
        values.push(("limit", limit.to_string()));
    }
    Ok(())
}

pub(crate) fn page(query: &PageQuery, cursor_name: &'static str) -> Result<Query> {
    let mut values = Vec::new();
    limit(&mut values, query.limit)?;
    if let Some(cursor) = &query.cursor {
        visible_input(cursor, if cursor_name == "cursor" { 256 } else { 128 })?;
        values.push((cursor_name, cursor.clone()));
    }
    Ok(values)
}

pub(crate) fn wallet_entries(query: &WalletEntriesQuery, sort: Option<&str>, order: Option<&str>) -> Result<Query> {
    let mut values = Vec::new();
    limit(&mut values, query.limit)?;
    if let Some(cursor) = &query.cursor {
        require(wallet_cursor(cursor))?;
        values.push(("cursor", cursor.clone()));
    }
    require(matches!(sort, None | Some("created_at")) && matches!(order, None | Some("asc" | "desc")))?;
    if let Some(sort) = sort {
        values.push(("sort", sort.into()));
    }
    if let Some(order) = order {
        values.push(("order", order.into()));
    }
    Ok(values)
}

/// The ledger cursor is the signed envelope `<payload>.<signature>`, both base64url, at most 512 bytes.
pub(crate) fn wallet_cursor(value: &str) -> bool {
    value.len() <= 512
        && value
            .split_once('.')
            .is_some_and(|(payload, signature)| base64url_token(payload, 512) && base64url_token(signature, 512))
}

pub(crate) fn base64url_token(value: &str, max: usize) -> bool {
    !value.is_empty()
        && value.len() <= max
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn channel(values: &mut Query, kind: Option<MessageType>) -> Result<()> {
    if let Some(kind) = kind {
        require(CHANNELS.contains(&kind.as_str()))?;
        values.push(("type", kind.as_str().into()));
    }
    Ok(())
}

pub(crate) fn filter(f: &MessageFilter) -> Result<Query> {
    let span = f.to.duration_since(f.from).map_err(|_| crate::Error::validation())?;
    require(!span.is_zero() && span <= Duration::from_secs(31 * 86_400))?;
    let mut values: Query = vec![("from", time::format(f.from)?), ("to", time::format(f.to)?)];
    if let Some(status) = &f.status {
        require(STATES.contains(&status.as_str()))?;
        values.push(("status", status.clone()));
    }
    channel(&mut values, f.message_type)?;
    Ok(values)
}

pub(crate) fn metrics(w: &MetricsWindow) -> Result<(Query, usize)> {
    let months = w.months.unwrap_or(1);
    require((1..=12).contains(&months))?;
    let mut values: Query = vec![("until", time::format(w.until)?), ("months", months.to_string())];
    channel(&mut values, w.message_type)?;
    Ok((values, months as usize))
}
