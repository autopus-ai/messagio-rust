//! Exact projections of the declared answers; any deviation is a protocol failure.

use crate::advertising as ad;
use crate::error::{protocol, visible, Error, Result};
use crate::inputs::{quote_product, CHANNELS, STATES};
use crate::json::{array, boolean, number, object, signed, string};
use crate::models::*;
use crate::time;
use serde_json::{Map, Value};

pub(crate) fn message_type(m: &Map<String, Value>) -> Result<MessageType> {
    let s = string(m, "resolved_type")?;
    protocol(CHANNELS.contains(&s))?;
    MessageType::parse(s).ok_or_else(Error::protocol)
}

/// `********1234`: eight stars and four digits.
pub(crate) fn masked(s: &str) -> bool {
    s.len() == 12 && s[..8].bytes().all(|b| b == b'*') && s[8..].bytes().all(|b| b.is_ascii_digit())
}

/// A send answer adds the night reservation's `scheduled` state to the read states.
fn status(m: &Map<String, Value>) -> Result<MessageStatus> {
    let (state, mode, id) = (string(m, "state")?, string(m, "mode")?, string(m, "message_id")?);
    protocol((STATES.contains(&state) || state == "scheduled") && visible(id, 128))?;
    let mode = Mode::parse(mode).ok_or_else(Error::protocol)?;
    let mask = string(m, "recipient_mask")?;
    protocol(masked(mask))?;
    Ok(MessageStatus {
        message_id: id.into(),
        state: state.into(),
        resolved_type: Some(message_type(m)?),
        mode: Some(mode),
        title_bytes: number(m, "title_bytes")?,
        body_bytes: number(m, "body_bytes")?,
        media_count: number(m, "media_count")?,
        recipient_mask: mask.into(),
    })
}

const DEFERRAL_KEYS: [&str; 4] = ["status", "scheduled_at", "deferred_from", "compliance_warnings"];

pub(crate) fn message(m: &Map<String, Value>) -> Result<Message> {
    protocol(m.len() == 9 + ad::present(m, &DEFERRAL_KEYS) + ad::present(m, &["advertising", "price"]))?;
    let replayed = boolean(m, "replayed")?;
    let s = status(m)?;
    let deferral = ad::deferral(m)?;
    protocol(deferral.is_none() || s.state == "scheduled")?;
    Ok(Message {
        message_id: s.message_id,
        state: s.state,
        replayed,
        resolved_type: s.resolved_type.ok_or_else(Error::protocol)?,
        mode: s.mode.ok_or_else(Error::protocol)?,
        title_bytes: s.title_bytes,
        body_bytes: s.body_bytes,
        media_count: s.media_count,
        recipient_mask: s.recipient_mask,
        deferral,
        compliance_warnings: ad::warnings(m)?,
        advertising: ad::advertising(m)?,
        price: ad::price(m)?,
    })
}

fn excluded(m: &Map<String, Value>) -> Result<MessageStatus> {
    let mask = string(m, "recipient_mask")?;
    protocol(m.len() == 2 && masked(mask))?;
    Ok(MessageStatus {
        message_id: String::new(),
        state: "excluded".into(),
        resolved_type: None,
        mode: None,
        title_bytes: 0,
        body_bytes: 0,
        media_count: 0,
        recipient_mask: mask.into(),
    })
}

pub(crate) fn group(m: &Map<String, Value>) -> Result<MessageGroup> {
    protocol(m.len() == 2 + ad::present(m, &DEFERRAL_KEYS))?;
    let replayed = boolean(m, "replayed")?;
    let rows = array(m.get("statuses"))?;
    protocol(!rows.is_empty() && rows.len() <= 100)?;
    let statuses = rows
        .iter()
        .map(|row| {
            let one = object(Some(row))?;
            if one.get("state").and_then(Value::as_str) == Some("excluded") {
                return excluded(one);
            }
            protocol(one.len() == 8)?;
            status(one)
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(MessageGroup {
        replayed,
        statuses,
        deferral: ad::deferral(m)?,
        compliance_warnings: ad::warnings(m)?,
    })
}

pub(crate) fn preview(m: &Map<String, Value>) -> Result<Preview> {
    let optional = ["compliance_warnings", "ad_keywords", "advertising", "price"];
    protocol(m.len() == 7 + ad::present(m, &optional))?;
    Ok(Preview {
        resolved_type: message_type(m)?,
        title: string(m, "title")?.into(),
        body: string(m, "body")?.into(),
        title_bytes: number(m, "title_bytes")?,
        body_bytes: number(m, "body_bytes")?,
        media_count: number(m, "media_count")?,
        composition_digest: string(m, "composition_digest")?.into(),
        compliance_warnings: ad::warnings(m)?,
        ad_keywords: ad::keywords(m)?,
        advertising: ad::advertising(m)?,
        price: ad::price(m)?,
    })
}

pub(crate) fn media(m: &Map<String, Value>) -> Result<MediaAsset> {
    let (id, size) = (string(m, "asset_id")?, number(m, "byte_count")?);
    protocol(m.len() == 3 && visible(id, 128) && size > 0 && size <= 200_000)?;
    protocol(string(m, "mime_type")? == "image/jpeg")?;
    Ok(MediaAsset {
        asset_id: id.into(),
        mime_type: "image/jpeg".into(),
        byte_count: size,
    })
}

fn money_with(value: Option<&Value>, signed_amount: bool) -> Result<Money> {
    let m = object(value)?;
    protocol(m.len() == 3 && string(m, "currency")? == "KRW" && number(m, "scale")? == 2)?;
    let amount_minor = if signed_amount {
        signed(m, "amount_minor")?
    } else {
        number(m, "amount_minor")?
    };
    Ok(Money { amount_minor })
}

pub(crate) fn money(value: Option<&Value>) -> Result<Money> {
    money_with(value, false)
}

pub(crate) fn wallet(m: &Map<String, Value>) -> Result<WalletBalance> {
    let (posted, held, available) = (
        money(m.get("posted"))?,
        money(m.get("held"))?,
        money(m.get("available"))?,
    );
    let difference = posted.amount_minor.checked_sub(held.amount_minor);
    protocol(m.len() == 3 && difference == Some(available.amount_minor))?;
    Ok(WalletBalance {
        posted,
        held,
        available,
    })
}

pub(crate) fn quote(status: u16, m: &Map<String, Value>, input: &QuoteInput) -> Result<Quote> {
    protocol(m.len() == 7)?;
    let (id, product, quantity) = (
        string(m, "quote_id")?,
        string(m, "product_code")?,
        number(m, "quantity")?,
    );
    let (unit, total) = (money(m.get("unit"))?, money(m.get("total"))?);
    let replayed = boolean(m, "replayed")?;
    protocol(
        visible(id, 128)
            && quote_product(product)
            && product == input.product_code
            && quantity == input.quantity
            && unit.amount_minor > 0
            && total.amount_minor > 0,
    )?;
    let expected = unit.amount_minor.checked_mul(quantity).ok_or_else(Error::protocol)?;
    protocol(expected == total.amount_minor && (status == 201 && !replayed || status == 200 && replayed))?;
    Ok(Quote {
        quote_id: id.into(),
        product_code: product.into(),
        quantity,
        unit,
        total,
        expires_at: time::canonical(string(m, "expires_at")?)?,
        replayed,
    })
}

pub(crate) fn only_keys(m: &Map<String, Value>, keys: &[&str]) -> bool {
    m.keys().all(|k| keys.contains(&k.as_str()))
}

pub(crate) fn wallet_entries(m: &Map<String, Value>, limit: Option<u32>) -> Result<WalletEntriesPage> {
    protocol(only_keys(m, &["entries", "next_cursor"]))?;
    let rows = array(m.get("entries"))?;
    protocol(rows.len() <= limit.unwrap_or(50) as usize)?;
    let next_cursor = match m.get("next_cursor") {
        None => None,
        Some(_) => {
            let cursor = string(m, "next_cursor")?;
            protocol(crate::inputs::wallet_cursor(cursor))?;
            Some(cursor.to_string())
        }
    };
    let entries = rows
        .iter()
        .map(|row| {
            let e = object(Some(row))?;
            let id = string(e, "entry_id")?;
            protocol(e.len() == 3 && !id.is_empty())?;
            Ok(WalletEntry {
                entry_id: id.into(),
                delta: money_with(e.get("delta"), true)?,
                created_at: time::canonical(string(e, "created_at")?)?,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(WalletEntriesPage { entries, next_cursor })
}
