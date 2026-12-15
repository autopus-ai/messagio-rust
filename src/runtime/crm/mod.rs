//! CRM event ingest from a customer backend with a secret ingest key
//! (`msk_ev_<32 hex>.<43 base64url>`), per contracts/v1/crm-ingest.schema.json (head 108).
//! The routes are write-only. Items are checked locally in the contract's precedence order and
//! a batch is cut into requests within the 500-item and 512 KB caps. Retries are off unless
//! asked for; ingest deduplicates on event_id, so an opted-in retry resends the identical item.

pub(crate) mod json;
mod models;
mod transport;
pub mod validation;

pub use models::*;
pub use transport::backoff;

use crate::error::{require, Error, Result};
use crate::time;
use crate::transport::{origin, Timeouts, Transport};
use serde_json::{Map, Value};
use std::fmt;
use std::time::SystemTime;
use transport::Ingest;

const SINGLE_MAX_BYTES: usize = 32_768;
const BATCH_MAX_ITEMS: usize = 500;
const BATCH_MAX_BYTES: usize = 524_288;
// A runaway caller list must not become an unbounded request loop.
const CALL_MAX_ITEMS: usize = 10_000;

/// The CRM ingest client (track, identify, batch).
pub struct CrmIngest {
    ingest: Ingest,
}

impl fmt::Debug for CrmIngest {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("CrmIngest[credentials=redacted]")
    }
}

fn secret_key(key: &str) -> bool {
    let Some((head, secret)) = key.split_once('.') else {
        return false;
    };
    let id = head.strip_prefix("msk_ev_").unwrap_or("");
    id.len() == 32
        && id.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        && secret.len() == 43
        && secret
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn now() -> Result<String> {
    time::format_millis(SystemTime::now())
}

impl CrmIngest {
    /// No retries.
    pub fn new(origin: &str, secret_key: &str) -> Result<Self> {
        Self::with_retries(origin, secret_key, 0)
    }

    /// Up to ten retries of 429, 5xx and network failures with the contract backoff.
    pub fn with_retries(base: &str, key: &str, max_retries: u32) -> Result<Self> {
        require(secret_key(key) && max_retries <= 10)?;
        let ingest = Ingest {
            base: origin(base)?,
            http: Transport::new(key, Timeouts::default())?,
            max_retries,
        };
        Ok(CrmIngest { ingest })
    }

    /// POST /v1/track.
    pub async fn track(&self, item: Track) -> Result<SingleResult> {
        self.single("/v1/track", Item::Track(item)).await
    }

    /// POST /v1/identify.
    pub async fn identify(&self, item: Identify) -> Result<SingleResult> {
        self.single("/v1/identify", Item::Identify(item)).await
    }

    async fn single(&self, path: &str, input: Item) -> Result<SingleResult> {
        let item = map(&input)?;
        if let Some(code) = refusal(&item)? {
            return Err(Error::validation_code(code));
        }
        let body = || -> Result<Vec<u8>> {
            let mut copy = item.clone();
            copy.insert("sent_at".into(), now()?.into());
            Ok(json::to_string(&Value::Object(copy)).into_bytes())
        };
        if body()?.len() > SINGLE_MAX_BYTES {
            return Err(Error::validation_code("item_too_large"));
        }
        let answer = self.ingest.post(path, &body, 1).await?;
        let event_id = item
            .get("event_id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        Ok(SingleResult {
            accepted: answer.accepted,
            duplicate: answer.duplicate,
            rejected: answer.rejected,
            event_id,
        })
    }

    /// POST /v1/batch, cut into as many requests as the caps require. A request that fails as a
    /// whole stops delivery: the remaining indexes are returned as `unsent` with that failure.
    pub async fn batch(&self, items: Vec<Item>) -> Result<BatchResult> {
        require(!items.is_empty() && items.len() <= CALL_MAX_ITEMS)?;
        let envelope = json::bytes(&serde_json::json!({ "batch": [], "sent_at": "0000-00-00T00:00:00.000Z" }));
        let prepared = items.iter().map(map).collect::<Result<Vec<_>>>()?;
        let (mut rejected, mut valid, mut sizes) = (Vec::new(), Vec::new(), Vec::new());
        for (index, item) in prepared.iter().enumerate() {
            match refusal(item)? {
                Some(code) => rejected.push(Rejection {
                    index,
                    code: code.into(),
                }),
                None => {
                    valid.push(index);
                    sizes.push(json::bytes(&Value::Object(item.clone())));
                }
            }
        }
        let (chunks, oversize) = validation::split(&sizes, BATCH_MAX_ITEMS, BATCH_MAX_BYTES, envelope);
        rejected.extend(oversize.iter().map(|&p| Rejection {
            index: valid[p],
            code: "item_too_large".into(),
        }));
        let (mut accepted, mut duplicate, mut unsent, mut error) = (0, 0, Vec::new(), None);
        for positions in chunks {
            let chunk: Vec<usize> = positions.iter().map(|&p| valid[p]).collect();
            if error.is_some() {
                unsent.extend(chunk);
                continue;
            }
            let rows: Vec<Value> = chunk.iter().map(|&i| Value::Object(prepared[i].clone())).collect();
            let body = || -> Result<Vec<u8>> {
                let mut envelope = Map::new();
                envelope.insert("batch".into(), Value::Array(rows.clone()));
                envelope.insert("sent_at".into(), now()?.into());
                Ok(json::to_string(&Value::Object(envelope)).into_bytes())
            };
            match self.ingest.post("/v1/batch", &body, chunk.len()).await {
                Ok(answer) => {
                    accepted += answer.accepted;
                    duplicate += answer.duplicate;
                    rejected.extend(answer.rejected.into_iter().map(|r| Rejection {
                        index: chunk[r.index],
                        code: r.code,
                    }));
                }
                Err(failure) => {
                    error = Some(failure);
                    unsent.extend(chunk);
                }
            }
        }
        rejected.sort_by_key(|r| r.index);
        let event_ids = prepared
            .iter()
            .map(|item| {
                item.get("event_id")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string()
            })
            .collect();
        Ok(BatchResult {
            accepted,
            duplicate,
            rejected,
            event_ids,
            unsent,
            error,
        })
    }
}

fn refusal(item: &Map<String, Value>) -> Result<Option<&'static str>> {
    let value = Value::Object(item.clone());
    if let Some(code) = validation::validate(&value, false, false) {
        return Ok(Some(code));
    }
    let now = now()?;
    let stamp = item.get("timestamp").and_then(Value::as_str).unwrap_or_default();
    let outcome = validation::adjust_clock(&now, Some(&now), stamp).map(|c| c.0);
    Ok((outcome == Some("too_old")).then_some("too_old"))
}

fn put<T: Into<Value>>(item: &mut Map<String, Value>, key: &str, value: Option<T>) {
    if let Some(value) = value {
        item.insert(key.into(), value.into());
    }
}

/// The wire item in the contract's member order, minting event_id and timestamp when absent.
/// A caller's malformed event id is kept so validation refuses it rather than replacing it.
fn map(input: &Item) -> Result<Map<String, Value>> {
    let mut item = Map::new();
    let (kind, event_id, timestamp) = match input {
        Item::Track(t) => ("track", &t.event_id, t.timestamp),
        Item::Identify(i) => ("identify", &i.event_id, i.timestamp),
    };
    item.insert("type".into(), kind.into());
    let id = match event_id {
        Some(id) => id.clone(),
        None => crate::encoding::uuid_v4()?,
    };
    item.insert("event_id".into(), id.into());
    let stamp = match timestamp {
        Some(at) => time::format_millis(at)?,
        None => now()?,
    };
    match input {
        Item::Track(t) => {
            item.insert("event".into(), t.event.clone().into());
            put(&mut item, "anonymous_id", t.anonymous_id.clone());
            put(&mut item, "user_id", t.user_id.clone());
            item.insert("timestamp".into(), stamp.into());
            put(&mut item, "properties", t.properties.clone());
            put(&mut item, "context", t.context.clone());
        }
        Item::Identify(i) => {
            put(&mut item, "anonymous_id", i.anonymous_id.clone());
            put(&mut item, "user_id", i.user_id.clone());
            item.insert("timestamp".into(), stamp.into());
            put(&mut item, "traits", i.traits.clone());
            if let Some(c) = i.consent {
                let mut consent = Map::new();
                put(&mut consent, "analytics", c.analytics.map(|v| v.as_str()));
                put(&mut consent, "marketing", c.marketing.map(|v| v.as_str()));
                item.insert("consent".into(), consent.into());
            }
            put(&mut item, "context", i.context.clone());
        }
    }
    Ok(item)
}
