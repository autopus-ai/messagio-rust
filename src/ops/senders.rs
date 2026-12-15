//! Sender registration and suppression values and their exact projections.

use crate::error::{protocol, visible, Error, Result};
use crate::json::{array, number, object, string};
use crate::pages::{EFFECTIVE, REGISTRATION, REVIEW};
use crate::results::only_keys;
use serde_json::{Map, Value};
use std::fmt;

/// A sender number to register, in E.164. `Debug` never shows it.
#[derive(Clone, PartialEq, Eq)]
pub struct SenderCreateInput {
    pub canonical_sender: String,
}

impl fmt::Debug for SenderCreateInput {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("SenderCreateInput[redacted]")
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SenderQuery {
    pub limit: Option<u32>,
    pub cursor: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sender {
    pub sender_id: String,
    pub sender_mask: String,
    pub registration_status: String,
    pub registration_version: i64,
    pub review_state: String,
    pub policy_version: i64,
    pub effective_state: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SenderHistoryEntry {
    pub policy_version: i64,
    pub operation: String,
    pub reason: Option<String>,
    pub registration_status: String,
    pub review_state: String,
    pub effective_state: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SenderHistoryPage {
    pub events: Vec<SenderHistoryEntry>,
    pub next_cursor: Option<String>,
}

/// Suppresses one recipient for one sender. `Debug` never shows the recipient.
#[derive(Clone, PartialEq, Eq)]
pub struct SuppressionCreateInput {
    pub sender_id: String,
    pub recipient: String,
}

impl fmt::Debug for SuppressionCreateInput {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("SuppressionCreateInput[redacted]")
    }
}

/// Compare-and-set release of a customer suppression at `expected_version`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SuppressionReleaseInput {
    pub expected_version: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suppression {
    pub suppression_id: String,
    pub sender_id: String,
    pub recipient_mask: String,
    pub source: String,
    pub state: String,
    pub version: i64,
}

pub(crate) fn sender(m: &Map<String, Value>) -> Result<Sender> {
    crate::pages::sender(m)?;
    Ok(Sender {
        sender_id: string(m, "sender_id")?.into(),
        sender_mask: string(m, "sender_mask")?.into(),
        registration_status: string(m, "registration_status")?.into(),
        registration_version: number(m, "registration_version")?,
        review_state: string(m, "review_state")?.into(),
        policy_version: number(m, "policy_version")?,
        effective_state: string(m, "effective_state")?.into(),
    })
}

/// A created sender's mask must end in the requested number's last four digits.
pub(crate) fn created_sender(m: &Map<String, Value>, input: &SenderCreateInput) -> Result<Sender> {
    let result = sender(m)?;
    let canonical = &input.canonical_sender;
    protocol(result.sender_mask[8..] == canonical[canonical.len() - 4..])?;
    Ok(result)
}

const OPERATIONS: [&str; 6] = ["created", "assigned", "approved", "rejected", "blocked", "unblocked"];
const REASONS: [&str; 8] = [
    "identity_unverified",
    "ownership_unverified",
    "policy_risk",
    "risk_hold",
    "security_hold",
    "operator_hold",
    "issue_resolved",
    "false_positive",
];
const HISTORY_FIELDS: [&str; 6] = [
    "policy_version",
    "operation",
    "reason",
    "registration_status",
    "review_state",
    "effective_state",
];

fn history_entry(value: &Value) -> Result<SenderHistoryEntry> {
    let m = object(Some(value))?;
    let reason = match m.get("reason") {
        None => None,
        Some(_) => Some(string(m, "reason")?),
    };
    let size = if reason.is_some() { 6 } else { 5 };
    protocol(m.len() == size && only_keys(m, &HISTORY_FIELDS))?;
    let entry = SenderHistoryEntry {
        policy_version: number(m, "policy_version")?,
        operation: string(m, "operation")?.into(),
        reason: reason.map(Into::into),
        registration_status: string(m, "registration_status")?.into(),
        review_state: string(m, "review_state")?.into(),
        effective_state: string(m, "effective_state")?.into(),
    };
    protocol(
        entry.policy_version > 0
            && OPERATIONS.contains(&entry.operation.as_str())
            && entry.reason.as_deref().is_none_or(|r| REASONS.contains(&r))
            && REGISTRATION.contains(&entry.registration_status.as_str())
            && REVIEW.contains(&entry.review_state.as_str())
            && EFFECTIVE.contains(&entry.effective_state.as_str()),
    )?;
    Ok(entry)
}

pub(crate) fn history(m: &Map<String, Value>, limit: Option<u32>) -> Result<SenderHistoryPage> {
    protocol(only_keys(m, &["events", "next_cursor"]))?;
    let rows = array(m.get("events"))?;
    protocol(rows.len() <= limit.unwrap_or(50) as usize)?;
    let next_cursor = match m.get("next_cursor") {
        None => None,
        Some(Value::String(s)) if visible(s, 256) => Some(s.clone()),
        Some(_) => return Err(Error::protocol()),
    };
    let events = rows.iter().map(history_entry).collect::<Result<Vec<_>>>()?;
    Ok(SenderHistoryPage { events, next_cursor })
}

pub(crate) fn suppression(m: &Map<String, Value>) -> Result<Suppression> {
    crate::pages::suppression(m)?;
    Ok(Suppression {
        suppression_id: string(m, "suppression_id")?.into(),
        sender_id: string(m, "sender_id")?.into(),
        recipient_mask: string(m, "recipient_mask")?.into(),
        source: string(m, "source")?.into(),
        state: string(m, "state")?.into(),
        version: number(m, "version")?,
    })
}

/// A created suppression is ACTIVE for the requested sender and masks the requested recipient;
/// a fresh one (201) is the customer's first version.
pub(crate) fn created_suppression(
    status: u16,
    m: &Map<String, Value>,
    input: &SuppressionCreateInput,
) -> Result<Suppression> {
    let result = suppression(m)?;
    let (mask, recipient) = (&result.recipient_mask, &input.recipient);
    protocol(
        result.sender_id == input.sender_id
            && mask.len() == recipient.len()
            && mask[mask.len() - 4..] == recipient[recipient.len() - 4..]
            && result.state == "ACTIVE"
            && (status == 200 || result.source == "customer" && result.version == 1),
    )?;
    Ok(result)
}

pub(crate) fn released_suppression(
    m: &Map<String, Value>,
    id: &str,
    input: &SuppressionReleaseInput,
) -> Result<Suppression> {
    let result = suppression(m)?;
    let next = input.expected_version.checked_add(1).ok_or_else(Error::protocol)?;
    protocol(
        result.suppression_id == id
            && result.source == "customer"
            && result.state == "RELEASED"
            && result.version == next,
    )?;
    Ok(result)
}
