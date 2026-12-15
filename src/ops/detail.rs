//! The channel-aware single-message detail and the bounded day or sender aggregate.

use crate::error::{protocol, visible, Error, Result};
use crate::inputs::STATES;
use crate::json::{array, number, object, string};
use crate::models::{MessageType, Mode};
use crate::reports::{channels, state_total};
use crate::results::{masked, message_type};
use crate::time;
use serde_json::{Map, Value};
use std::collections::HashSet;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// One message of any stored channel: the safe row plus the stored channel, the delivery
/// classification, the send group and, for a Kakao Alimtalk row, the contract version. It
/// carries no content, only byte counts bounded by the channel's own contract ceiling.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageDetail {
    pub message_id: String,
    pub state: String,
    pub resolved_type: MessageType,
    pub mode: Mode,
    pub recipient_mask: String,
    pub title_bytes: i64,
    pub body_bytes: i64,
    pub media_count: i64,
    pub created_at: SystemTime,
    /// The resolved type in lower case, for example `alimtalk`.
    pub channel: String,
    /// `transactional` or `advertisement`.
    pub classification: String,
    pub message_group_id: Option<String>,
    pub alimtalk_contract_version: Option<String>,
}

/// The axis one bounded aggregate groups on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AggregateDimension {
    /// Korean calendar days (UTC+9) the window touches.
    Day,
    Sender,
}

impl AggregateDimension {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            AggregateDimension::Day => "day",
            AggregateDimension::Sender => "sender",
        }
    }
}

const REQUIRED: [&str; 11] = [
    "message_id",
    "state",
    "resolved_type",
    "mode",
    "recipient_mask",
    "title_bytes",
    "body_bytes",
    "media_count",
    "created_at",
    "channel",
    "classification",
];

/// The contract's per-channel stored body ceiling (contracts/v1/message-list).
fn ceiling(kind: MessageType) -> i64 {
    match kind {
        MessageType::Alimtalk | MessageType::Friendtalk | MessageType::Navertalk => 4000,
        _ => 2000,
    }
}

pub(crate) fn detail(m: &Map<String, Value>) -> Result<MessageDetail> {
    let optional = ["message_group_id", "alimtalk_contract_version"];
    protocol(REQUIRED.iter().all(|k| m.contains_key(*k)))?;
    protocol(
        m.keys()
            .all(|k| REQUIRED.contains(&k.as_str()) || optional.contains(&k.as_str())),
    )?;
    let (id, state, mode) = (string(m, "message_id")?, string(m, "state")?, string(m, "mode")?);
    protocol(visible(id, 128) && STATES.contains(&state))?;
    let mode = Mode::parse(mode).ok_or_else(Error::protocol)?;
    let kind = message_type(m)?;
    let (mask, channel) = (string(m, "recipient_mask")?, string(m, "channel")?);
    let classification = string(m, "classification")?;
    protocol(masked(mask) && channel == kind.as_str().to_ascii_lowercase())?;
    protocol(classification == "transactional" || classification == "advertisement")?;
    let (title, body, media) = (
        number(m, "title_bytes")?,
        number(m, "body_bytes")?,
        number(m, "media_count")?,
    );
    protocol(title <= 64 && body >= 1 && body <= ceiling(kind) && media <= 1)?;
    let group = match m.get("message_group_id") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) if visible(s, 128) => Some(s.clone()),
        Some(_) => return Err(Error::protocol()),
    };
    let contract = match m.get("alimtalk_contract_version") {
        None | Some(Value::Null) => None,
        Some(_) => {
            protocol(channel == "alimtalk" && string(m, "alimtalk_contract_version")? == "alimtalk-v1")?;
            Some("alimtalk-v1".to_string())
        }
    };
    Ok(MessageDetail {
        message_id: id.into(),
        state: state.into(),
        resolved_type: kind,
        mode,
        recipient_mask: mask.into(),
        title_bytes: title,
        body_bytes: body,
        media_count: media,
        created_at: time::canonical(string(m, "created_at")?)?,
        channel: channel.into(),
        classification: classification.into(),
        message_group_id: group,
        alimtalk_contract_version: contract,
    })
}

/// The server refuses a wider axis rather than truncating it.
const MAX_BUCKETS: usize = 200;
const SEOUL: u64 = 9 * 3600;

/// Every Korean calendar day the half-open window touches, in calendar order.
fn day_keys(from: SystemTime, to: SystemTime) -> Result<Vec<String>> {
    let seconds = |at: SystemTime| at.duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let last = to.checked_sub(Duration::from_micros(1)).ok_or_else(Error::protocol)?;
    let (first, last) = ((seconds(from) + SEOUL) / 86_400, (seconds(last) + SEOUL) / 86_400);
    protocol(last >= first && last - first < MAX_BUCKETS as u64)?;
    Ok((first..=last)
        .map(|day| {
            let (y, m, d) = time::civil(day as i64);
            format!("{y:04}-{m:02}-{d:02}")
        })
        .collect())
}

pub(crate) fn aggregate(
    m: Map<String, Value>,
    dimension: AggregateDimension,
    from: SystemTime,
    to: SystemTime,
) -> Result<Map<String, Value>> {
    protocol(m.len() == 5 && string(&m, "dimension")? == dimension.as_str())?;
    protocol(time::canonical(string(&m, "from")?)? == from && time::canonical(string(&m, "to")?)? == to)?;
    let rows = array(m.get("buckets"))?;
    protocol(rows.len() <= MAX_BUCKETS)?;
    let (mut keys, mut total) = (Vec::with_capacity(rows.len()), 0i64);
    for row in rows {
        let bucket = object(Some(row))?;
        let key = string(bucket, "key")?;
        protocol(bucket.len() == 4 && visible(key, 128))?;
        keys.push(key.to_string());
        let declared = number(bucket, "total")?;
        // A bucket whose states do not reconcile with its own total is refused, never coerced.
        protocol(state_total(bucket.get("state_counts"))? == declared)?;
        channels(bucket.get("channels"), declared)?;
        total = total.checked_add(declared).ok_or_else(Error::protocol)?;
    }
    protocol(total == number(&m, "total")?)?;
    match dimension {
        AggregateDimension::Day => protocol(keys == day_keys(from, to)?)?,
        AggregateDimension::Sender => protocol(keys.iter().collect::<HashSet<_>>().len() == keys.len())?,
    }
    Ok(m)
}
