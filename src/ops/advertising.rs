//! Head-122 advertising fields: the request options, and the strict projections of the
//! advertising composition, price, night deferral and compliance warnings an answer may carry.

use crate::error::{protocol, require, Error, Result};
use crate::json::{array, boolean, number, object, signed, string};
use crate::models::{Classification, MessageType};
use crate::results::only_keys;
use crate::time;
use serde_json::{Map, Value};
use std::collections::HashSet;
use std::time::SystemTime;

/// The advertising request fields. Each is valid only with ADVERTISEMENT; `None` keeps the
/// server default.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AdOptions {
    /// `auto` (server default) inserts the label, sender name and footer; `manual` checks them.
    pub compose: Option<String>,
    /// 1-20 characters, at most 60 UTF-8 bytes; overrides the workspace display name.
    pub sender_name: Option<String>,
    /// `defer` (server default), `refuse` or `allow` inside 20:50-08:01 KST.
    pub night_policy: Option<String>,
}

/// An advertising send asked inside the night window and reserved for the next 08:01 KST.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Deferral {
    /// Always `SCHEDULED`.
    pub status: String,
    pub scheduled_at: SystemTime,
    pub deferred_from: SystemTime,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComplianceWarning {
    pub code: String,
    /// ADVISORY or ENFORCED.
    pub severity: String,
}

/// What the server did to an ADVERTISEMENT message; the rendered prefix and suffix are the exact
/// text put before and after the member's body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdvertisingComposition {
    pub applied: bool,
    pub compose: Option<String>,
    pub sender_name: Option<String>,
    pub opt_out_number: Option<String>,
    /// Empty when there is no title.
    pub title_label_fix: String,
    pub label_fix: Option<String>,
    pub sender_inserted: bool,
    pub footer_appended: bool,
    pub rendered_prefix: String,
    pub rendered_suffix: String,
    /// Rendered body bytes minus member body bytes; may be negative.
    pub added_bytes: i64,
    pub type_before: Option<MessageType>,
    pub type_after: Option<MessageType>,
}

/// KRW minor units (scale 2). The unit and cost are absent while the product has no published
/// rate; `before` is present only when the advertising text changed the type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessagePrice {
    pub resolved_type: MessageType,
    pub unit_minor: Option<i64>,
    pub cost_minor: Option<i64>,
    pub before: Option<PriceBefore>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PriceBefore {
    pub resolved_type: MessageType,
    pub unit_minor: Option<i64>,
}

/// The contract's compliance_warning enum in answer order.
pub(crate) const WARNING_CODES: [&str; 7] = [
    "ad_prefix_missing",
    "ad_optout_missing",
    "ad_sender_missing",
    "ad_night_window",
    "ad_label_changed_type",
    "ad_night_deferred",
    "looks_like_advertisement",
];
const LABEL_FIXES: [&str; 4] = ["exact", "leading_space_removed", "lookalike_replaced", "inserted"];
const COMPOSE: [&str; 2] = ["auto", "manual"];
const NIGHT: [&str; 3] = ["defer", "refuse", "allow"];
const ADVERTISING_KEYS: [&str; 13] = [
    "applied",
    "compose",
    "sender_name",
    "opt_out_number",
    "title_label_fix",
    "label_fix",
    "sender_inserted",
    "footer_appended",
    "rendered_prefix",
    "rendered_suffix",
    "added_bytes",
    "type_before",
    "type_after",
];

/// Writes the advertising request fields; any of them on a TRANSACTIONAL send is refused.
pub(crate) fn wire(classification: Classification, ad: &AdOptions, map: &mut Map<String, Value>) -> Result<()> {
    if *ad == AdOptions::default() {
        return Ok(());
    }
    require(classification == Classification::Advertisement)?;
    if let Some(compose) = &ad.compose {
        require(COMPOSE.contains(&compose.as_str()))?;
        map.insert("ad_compose".into(), compose.as_str().into());
    }
    if let Some(name) = &ad.sender_name {
        require(!name.is_empty() && name.len() <= 60 && name.chars().count() <= 20)?;
        map.insert("ad_sender_name".into(), name.as_str().into());
    }
    if let Some(policy) = &ad.night_policy {
        require(NIGHT.contains(&policy.as_str()))?;
        map.insert("night_policy".into(), policy.as_str().into());
    }
    Ok(())
}

fn send_type(m: &Map<String, Value>, key: &str) -> Result<MessageType> {
    match MessageType::parse(string(m, key)?) {
        Some(t @ (MessageType::Sms | MessageType::Lms | MessageType::Mms)) => Ok(t),
        _ => Err(Error::protocol()),
    }
}

fn optional<'a, T>(
    m: &'a Map<String, Value>,
    key: &str,
    read: impl FnOnce(&'a Map<String, Value>, &str) -> Result<T>,
) -> Result<Option<T>> {
    m.contains_key(key).then(|| read(m, key)).transpose()
}

/// The optional compliance_warnings member: 1-7 distinct known codes.
pub(crate) fn warnings(m: &Map<String, Value>) -> Result<Vec<ComplianceWarning>> {
    let mut warnings = Vec::new();
    if !m.contains_key("compliance_warnings") {
        return Ok(warnings);
    }
    let rows = array(m.get("compliance_warnings"))?;
    protocol(!rows.is_empty() && rows.len() <= WARNING_CODES.len())?;
    let mut seen = HashSet::new();
    for row in rows {
        let item = object(Some(row))?;
        let (code, severity) = (string(item, "code")?, string(item, "severity")?);
        protocol(
            item.len() == 2
                && WARNING_CODES.contains(&code)
                && (severity == "ADVISORY" || severity == "ENFORCED")
                && seen.insert(code),
        )?;
        warnings.push(ComplianceWarning {
            code: code.into(),
            severity: severity.into(),
        });
    }
    Ok(warnings)
}

/// The optional advertising composition object.
pub(crate) fn advertising(m: &Map<String, Value>) -> Result<Option<AdvertisingComposition>> {
    let Some(value) = m.get("advertising") else {
        return Ok(None);
    };
    let a = object(Some(value))?;
    protocol(only_keys(a, &ADVERTISING_KEYS))?;
    let text = |key: &str| optional(a, key, |m, k| string(m, k).map(String::from));
    let ad = AdvertisingComposition {
        applied: boolean(a, "applied")?,
        compose: text("compose")?,
        sender_name: text("sender_name")?,
        opt_out_number: text("opt_out_number")?,
        title_label_fix: string(a, "title_label_fix")?.into(),
        label_fix: text("label_fix")?,
        sender_inserted: boolean(a, "sender_inserted")?,
        footer_appended: boolean(a, "footer_appended")?,
        rendered_prefix: string(a, "rendered_prefix")?.into(),
        rendered_suffix: string(a, "rendered_suffix")?.into(),
        added_bytes: signed(a, "added_bytes")?,
        type_before: optional(a, "type_before", send_type)?,
        type_after: optional(a, "type_after", send_type)?,
    };
    let number_ok =
        |n: &str| n.len() >= 8 && n.len() <= 13 && n.starts_with("080") && n.bytes().all(|b| b.is_ascii_digit());
    protocol(
        ad.compose.as_deref().is_none_or(|c| COMPOSE.contains(&c))
            && ad.label_fix.as_deref().is_none_or(|l| LABEL_FIXES.contains(&l))
            && (ad.title_label_fix.is_empty() || LABEL_FIXES.contains(&ad.title_label_fix.as_str()))
            && ad
                .sender_name
                .as_deref()
                .is_none_or(|s| !s.is_empty() && s.chars().count() <= 20)
            && ad.opt_out_number.as_deref().is_none_or(number_ok),
    )?;
    Ok(Some(ad))
}

/// The optional price object.
pub(crate) fn price(m: &Map<String, Value>) -> Result<Option<MessagePrice>> {
    let Some(value) = m.get("price") else { return Ok(None) };
    let p = object(Some(value))?;
    protocol(only_keys(p, &["resolved_type", "unit_minor", "cost_minor", "before"]))?;
    let before = match p.get("before") {
        None => None,
        Some(value) => {
            let b = object(Some(value))?;
            protocol(only_keys(b, &["resolved_type", "unit_minor"]))?;
            Some(PriceBefore {
                resolved_type: send_type(b, "resolved_type")?,
                unit_minor: optional(b, "unit_minor", number)?,
            })
        }
    };
    Ok(Some(MessagePrice {
        resolved_type: send_type(p, "resolved_type")?,
        unit_minor: optional(p, "unit_minor", number)?,
        cost_minor: optional(p, "cost_minor", number)?,
        before,
    }))
}

/// The night deferral members, which come together or not at all.
pub(crate) fn deferral(m: &Map<String, Value>) -> Result<Option<Deferral>> {
    let present = ["status", "scheduled_at", "deferred_from"]
        .iter()
        .filter(|k| m.contains_key(**k))
        .count();
    if present == 0 {
        return Ok(None);
    }
    let instant = |key: &str| time::parse(string(m, key)?).ok_or_else(Error::protocol);
    let status = string(m, "status")?;
    protocol(present == 3 && status == "SCHEDULED")?;
    Ok(Some(Deferral {
        status: status.into(),
        scheduled_at: instant("scheduled_at")?,
        deferred_from: instant("deferred_from")?,
    }))
}

/// The optional ad_keywords list: 1-32 words of 1-32 characters.
pub(crate) fn keywords(m: &Map<String, Value>) -> Result<Vec<String>> {
    if !m.contains_key("ad_keywords") {
        return Ok(Vec::new());
    }
    let rows = array(m.get("ad_keywords"))?;
    protocol(!rows.is_empty() && rows.len() <= 32)?;
    rows.iter()
        .map(|row| match row.as_str() {
            Some(word) if !word.is_empty() && word.chars().count() <= 32 => Ok(word.to_string()),
            _ => Err(Error::protocol()),
        })
        .collect()
}

/// How many of the optional keys an answer carries, for the exact member-count checks.
pub(crate) fn present(m: &Map<String, Value>, keys: &[&str]) -> usize {
    keys.iter().filter(|k| m.contains_key(**k)).count()
}
