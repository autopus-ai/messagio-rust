//! Items and answers of contracts/v1/crm-ingest.schema.json for a customer backend.
//!
//! `event_id` and `timestamp` may be absent: the client then mints a lowercase UUIDv4 and the
//! current instant, and returns the minted id so the same event can be resent later and counted
//! as a duplicate. Property, trait and context maps hold JSON values; the contract's limits are
//! checked locally before anything is sent.

use crate::error::Error;
use serde_json::{Map, Value};
use std::time::SystemTime;

/// A named event for a user or an anonymous device.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Track {
    pub event: String,
    pub user_id: Option<String>,
    pub anonymous_id: Option<String>,
    pub event_id: Option<String>,
    pub timestamp: Option<SystemTime>,
    pub properties: Option<Map<String, Value>>,
    pub context: Option<Map<String, Value>>,
}

impl Track {
    /// The common case: a named event for a known user, stamped now with a minted id.
    pub fn new(event: &str, user_id: &str) -> Self {
        Track {
            event: event.into(),
            user_id: Some(user_id.into()),
            ..Default::default()
        }
    }
    pub fn with_properties(mut self, properties: Map<String, Value>) -> Self {
        self.properties = Some(properties);
        self
    }
    pub fn with_event_id(mut self, event_id: &str) -> Self {
        self.event_id = Some(event_id.into());
        self
    }
}

/// Grants or denials; an absent member leaves that consent unchanged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConsentValue {
    Granted,
    Denied,
}

impl ConsentValue {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            ConsentValue::Granted => "GRANTED",
            ConsentValue::Denied => "DENIED",
        }
    }
}

/// At least one member must be stated.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Consent {
    pub analytics: Option<ConsentValue>,
    pub marketing: Option<ConsentValue>,
}

/// Profile traits and consent for a user or an anonymous device.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Identify {
    pub user_id: Option<String>,
    pub anonymous_id: Option<String>,
    pub event_id: Option<String>,
    pub timestamp: Option<SystemTime>,
    pub traits: Option<Map<String, Value>>,
    pub consent: Option<Consent>,
    pub context: Option<Map<String, Value>>,
}

impl Identify {
    pub fn new(user_id: &str, traits: Map<String, Value>) -> Self {
        Identify {
            user_id: Some(user_id.into()),
            traits: Some(traits),
            ..Default::default()
        }
    }
    pub fn with_consent(mut self, consent: Consent) -> Self {
        self.consent = Some(consent);
        self
    }
}

/// One event or identity item; a batch may mix both.
#[derive(Debug, Clone, PartialEq)]
pub enum Item {
    Track(Track),
    Identify(Identify),
}

impl From<Track> for Item {
    fn from(value: Track) -> Self {
        Item::Track(value)
    }
}

impl From<Identify> for Item {
    fn from(value: Identify) -> Self {
        Item::Identify(value)
    }
}

/// A refused item. `index` points into the caller's own list. `code` is a contract rejection
/// code, or `item_too_large` for an item that could never fit in a request. `dropped_consent`
/// is not a failure: the profile denied analytics and the item must not be retried.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rejection {
    pub index: usize,
    pub code: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SingleResult {
    pub accepted: usize,
    pub duplicate: usize,
    pub rejected: Vec<Rejection>,
    pub event_id: String,
}

/// A batch is cut into requests that commit independently. `unsent` lists caller indexes never
/// delivered because a request failed as a whole, and `error` is that failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatchResult {
    pub accepted: usize,
    pub duplicate: usize,
    pub rejected: Vec<Rejection>,
    pub event_ids: Vec<String>,
    pub unsent: Vec<usize>,
    pub error: Option<Error>,
}
