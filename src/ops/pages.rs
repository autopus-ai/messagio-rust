//! Page projections of message, sender and suppression rows.

use crate::error::{protocol, visible, Error, Result};
use crate::json::{array, number, object, string};
use crate::models::Page;
use crate::results::{masked, message, only_keys};
use crate::time;
use serde_json::{Map, Value};
use std::collections::HashSet;

/// The row family of a page: messages pair with `next_after_id`, the others with `next_cursor`.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Rows {
    Messages { recent: bool },
    Senders,
    Suppressions,
}

pub(crate) const REGISTRATION: [&str; 3] = ["pending", "approved", "rejected"];
pub(crate) const REVIEW: [&str; 4] = ["pending", "in_review", "approved", "rejected"];
pub(crate) const EFFECTIVE: [&str; 5] = ["pending", "in_review", "approved", "rejected", "blocked"];

pub(crate) fn sender(m: &Map<String, Value>) -> Result<()> {
    protocol(
        m.len() == 7
            && !string(m, "sender_id")?.is_empty()
            && masked(string(m, "sender_mask")?)
            && REGISTRATION.contains(&string(m, "registration_status")?)
            && number(m, "registration_version")? > 0
            && REVIEW.contains(&string(m, "review_state")?)
            && number(m, "policy_version")? > 0
            && EFFECTIVE.contains(&string(m, "effective_state")?),
    )
}

/// `+**...1234`: a plus, two to eleven stars and four digits.
fn recipient_mask(s: &str) -> bool {
    let b = s.as_bytes();
    let stars = b.len().saturating_sub(5);
    b.len() >= 7
        && b[0] == b'+'
        && (2..=11).contains(&stars)
        && b[1..1 + stars].iter().all(|c| *c == b'*')
        && b[1 + stars..].iter().all(u8::is_ascii_digit)
}

pub(crate) fn suppression(m: &Map<String, Value>) -> Result<String> {
    let (source, state) = (string(m, "source")?, string(m, "state")?);
    protocol(
        m.len() == 6
            && !string(m, "suppression_id")?.is_empty()
            && !string(m, "sender_id")?.is_empty()
            && recipient_mask(string(m, "recipient_mask")?)
            && (source == "customer" || source == "provider_opt_out")
            && (state == "ACTIVE" || state == "RELEASED")
            && number(m, "version")? > 0,
    )?;
    Ok(string(m, "suppression_id")?.to_string())
}

pub(crate) fn page(m: &Map<String, Value>, rows: Rows) -> Result<Page> {
    let (key, cursor_key, max) = match rows {
        Rows::Messages { .. } => ("messages", "next_after_id", 128),
        Rows::Senders => ("senders", "next_cursor", 256),
        Rows::Suppressions => ("suppressions", "next_cursor", 256),
    };
    protocol(only_keys(m, &[key, cursor_key]))?;
    let values = array(m.get(key))?;
    protocol(values.len() <= 100)?;
    let next = match m.get(cursor_key) {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) if visible(s, max) => Some(s.clone()),
        _ => return Err(Error::protocol()),
    };
    let mut items = Vec::with_capacity(values.len());
    let mut ids = HashSet::new();
    for value in values {
        let item = object(Some(value))?.clone();
        match rows {
            Rows::Messages { .. } => {
                protocol(item.len() == 9)?;
                let mut copy = item.clone();
                copy.remove("created_at");
                copy.insert("replayed".into(), Value::Bool(false));
                message(&copy)?;
                let body = number(&item, "body_bytes")?;
                protocol(number(&item, "title_bytes")? <= 64 && (1..=2000).contains(&body))?;
                protocol(number(&item, "media_count")? <= 1)?;
                time::canonical(string(&item, "created_at")?)?;
            }
            Rows::Senders => sender(&item)?,
            Rows::Suppressions => protocol(ids.insert(suppression(&item)?))?,
        }
        items.push(item);
    }
    if let (Rows::Messages { recent }, Some(next)) = (rows, &next) {
        let last = items.last().ok_or_else(Error::protocol)?;
        let mut expected = string(last, "message_id")?.to_string();
        if recent {
            let at = time::canonical(string(last, "created_at")?)?;
            let micros = at
                .duration_since(std::time::UNIX_EPOCH)
                .map_err(|_| Error::protocol())?
                .as_micros();
            expected = format!("{micros}:{expected}");
        }
        protocol(*next == expected)?;
    }
    Ok(Page {
        items,
        next_cursor: next,
    })
}
