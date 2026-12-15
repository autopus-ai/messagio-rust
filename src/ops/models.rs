//! Public request and response values of the API-key client.

use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::fmt;
use std::time::SystemTime;

pub use crate::advertising::{
    AdOptions, AdvertisingComposition, ComplianceWarning, Deferral, MessagePrice, PriceBefore,
};

macro_rules! wire_enum {
    ($(#[$m:meta])* $name:ident { $($variant:ident => $wire:literal),+ $(,)? }) => {
        $(#[$m])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum $name { $($variant),+ }
        impl $name {
            /// The contract's wire spelling.
            pub fn as_str(self) -> &'static str { match self { $($name::$variant => $wire),+ } }
            #[allow(dead_code)]
            pub(crate) fn parse(text: &str) -> Option<Self> {
                match text { $($wire => Some($name::$variant),)+ _ => None }
            }
        }
    };
}

wire_enum!(Classification { Transactional => "TRANSACTIONAL", Advertisement => "ADVERTISEMENT" });
wire_enum!(Mode { Normal => "NORMAL", Test => "TEST" });
wire_enum!(
    /// Compositions use SMS, LMS, MMS or AUTO; reporting axes accept every declared channel.
    MessageType {
        Sms => "SMS", Lms => "LMS", Mms => "MMS", Auto => "AUTO",
        Alimtalk => "ALIMTALK", Friendtalk => "FRIENDTALK", Rcs => "RCS", Navertalk => "NAVERTALK",
    }
);
wire_enum!(
    /// Page order of a search: the default identifier order, or newest first.
    MessageSort { Identifier => "identifier", Recent => "recent" }
);

/// One message to one recipient. `Debug` never shows the recipient, body or variables.
#[derive(Clone, PartialEq, Eq)]
pub struct Composition {
    pub sender_id: String,
    /// E.164, for example `+821012341234`.
    pub recipient: String,
    pub classification: Classification,
    pub mode: Mode,
    pub requested_type: MessageType,
    pub title: Option<String>,
    pub body: String,
    pub variables: BTreeMap<String, String>,
    pub asset_id: Option<String>,
    pub advertising: AdOptions,
}

impl Composition {
    /// A transactional NORMAL composition of the given type without title, variables or media.
    pub fn new(sender_id: &str, recipient: &str, requested_type: MessageType, body: &str) -> Self {
        Composition {
            sender_id: sender_id.into(),
            recipient: recipient.into(),
            classification: Classification::Transactional,
            mode: Mode::Normal,
            requested_type,
            title: None,
            body: body.into(),
            variables: BTreeMap::new(),
            asset_id: None,
            advertising: AdOptions::default(),
        }
    }
}

/// One recipient of a group send with its own variables.
#[derive(Clone, PartialEq, Eq)]
pub struct RecipientVariables {
    pub recipient: String,
    pub variables: BTreeMap<String, String>,
}

/// One request addressing one to a hundred distinct recipients under one idempotency key.
#[derive(Clone, PartialEq, Eq)]
pub struct GroupComposition {
    pub sender_id: String,
    pub recipients: Vec<RecipientVariables>,
    pub classification: Classification,
    pub mode: Mode,
    pub requested_type: MessageType,
    pub title: Option<String>,
    pub body: String,
    pub asset_id: Option<String>,
    pub advertising: AdOptions,
}

macro_rules! redacted {
    ($($name:ident),+) => {$(
        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str(concat!(stringify!($name), "[redacted]"))
            }
        }
    )+};
}
redacted!(Composition, RecipientVariables, GroupComposition, Preview);

/// Explicit page request; callers ask for each next page themselves.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PageQuery {
    /// 1-100; the server default is 50.
    pub limit: Option<u32>,
    pub cursor: Option<String>,
}

/// A half-open window of at most 31 days, with optional state and channel filters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageFilter {
    pub from: SystemTime,
    pub to: SystemTime,
    pub status: Option<String>,
    pub message_type: Option<MessageType>,
}

impl MessageFilter {
    pub fn new(from: SystemTime, to: SystemTime) -> Self {
        MessageFilter {
            from,
            to,
            status: None,
            message_type: None,
        }
    }
}

/// A closed monthly window ending at `until`; `months` is 1-12 (default 1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MetricsWindow {
    pub until: SystemTime,
    pub months: Option<u32>,
    pub message_type: Option<MessageType>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SuppressionQuery {
    pub sender_id: Option<String>,
    pub limit: Option<u32>,
    pub cursor: Option<String>,
}

/// `message.sms` or `message.lms`, quantity 1-1,000,000.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuoteInput {
    pub product_code: String,
    pub quantity: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WalletEntriesQuery {
    pub limit: Option<u32>,
    pub cursor: Option<String>,
}

/// An accepted (or replayed) single send. `delivery_unknown` is a state, not a retry signal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub message_id: String,
    pub state: String,
    pub replayed: bool,
    pub resolved_type: MessageType,
    pub mode: Mode,
    pub title_bytes: i64,
    pub body_bytes: i64,
    pub media_count: i64,
    pub recipient_mask: String,
    /// Set only when a night deferral reserved the send (state `scheduled`).
    pub deferral: Option<Deferral>,
    pub compliance_warnings: Vec<ComplianceWarning>,
    pub advertising: Option<AdvertisingComposition>,
    pub price: Option<MessagePrice>,
}

/// One recipient's status in a group answer. An ADVERTISEMENT recipient the consent rules skip
/// is state `excluded` with only its mask: the identifier is empty, the counts zero and the type
/// and mode `None`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageStatus {
    pub message_id: String,
    pub state: String,
    pub resolved_type: Option<MessageType>,
    pub mode: Option<Mode>,
    pub title_bytes: i64,
    pub body_bytes: i64,
    pub media_count: i64,
    pub recipient_mask: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageGroup {
    pub replayed: bool,
    pub statuses: Vec<MessageStatus>,
    pub deferral: Option<Deferral>,
    pub compliance_warnings: Vec<ComplianceWarning>,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Preview {
    pub resolved_type: MessageType,
    pub title: String,
    pub body: String,
    pub title_bytes: i64,
    pub body_bytes: i64,
    pub media_count: i64,
    pub composition_digest: String,
    pub compliance_warnings: Vec<ComplianceWarning>,
    /// Present only with `looks_like_advertisement`.
    pub ad_keywords: Vec<String>,
    pub advertising: Option<AdvertisingComposition>,
    pub price: Option<MessagePrice>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaAsset {
    pub asset_id: String,
    pub mime_type: String,
    pub byte_count: i64,
}

/// KRW at scale 2: `amount_minor` hundredths of a won.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Money {
    pub amount_minor: i64,
}

impl Money {
    pub const CURRENCY: &'static str = "KRW";
    pub const SCALE: u32 = 2;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WalletBalance {
    pub posted: Money,
    pub held: Money,
    pub available: Money,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Quote {
    pub quote_id: String,
    pub product_code: String,
    pub quantity: i64,
    pub unit: Money,
    pub total: Money,
    pub expires_at: SystemTime,
    pub replayed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WalletEntry {
    pub entry_id: String,
    /// Signed ledger delta.
    pub delta: Money,
    pub created_at: SystemTime,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WalletEntriesPage {
    pub entries: Vec<WalletEntry>,
    pub next_cursor: Option<String>,
}

/// A validated page of message, sender or suppression rows as immutable JSON objects.
#[derive(Debug, Clone, PartialEq)]
pub struct Page {
    pub items: Vec<Map<String, Value>>,
    pub next_cursor: Option<String>,
}

/// A bounded XLSX download.
#[derive(Clone, PartialEq, Eq)]
pub struct Download {
    pub bytes: Vec<u8>,
    pub filename: String,
    pub content_type: String,
}

impl fmt::Debug for Download {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "Download[filename={}]", self.filename)
    }
}
