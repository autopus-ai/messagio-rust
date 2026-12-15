//! Server-side Rust SDK for Messagio.
//!
//! - [`ApiClient`]: every operation of the OpenAPI contract, generated with typed models
//!   (see [`api`]), over explicit origins and one bound workspace.
//! - [`Client`]: the API-key operations (send, preview, message reads and exports, media,
//!   senders, suppressions, wallet, pricing and quotes) over explicit public and P5 origins.
//! - [`crm::CrmIngest`]: CRM track / identify / batch with a secret ingest key, and
//!   [`sign_identity_token`] for devices that use a publishable key.
//! - [`webhook::verify`]: receiver-side webhook signature verification.
//!
//! Semantics match the TypeScript and Java SDKs: a caller-supplied idempotency key for every
//! send, automatic retries of only the calls the contract marks safe, no redirects, bounded and strictly parsed answers, path segments
//! that cannot change the URL authority, and sanitized errors. `delivery_unknown` is a state,
//! not a retry signal. Dropping a pending future cancels its request.

// The hand-written runtime core: configuration and origins, transport bounds, the retry rule and
// idempotency headers, strict JSON, sanitized errors, webhook verification, CRM ingest and
// identity tokens. It never depends on `ops`.
mod runtime;
// The hand-written customer façade: per-operation methods with local input checks, curated
// models and response projections over the same runtime core.
mod ops;
// Contract-generated operations and models (tools/sdkgen); public through `api`.
mod generated;

pub mod api;
pub(crate) use ops::{advertising, client, delegate, detail, inputs, models, pages, reports, results, senders};
pub(crate) use runtime::{api_client, call, exchange, model};
pub use runtime::{crm, webhook};
pub(crate) use runtime::{encoding, error, identity_token, json, time, transport};

#[cfg(feature = "blocking")]
pub mod blocking;

pub use api::{ApiClient, ApiClientBuilder};
pub use client::{Client, ClientOptions};
pub use detail::{AggregateDimension, MessageDetail};
pub use error::{Error, ErrorKind, PendingApproval, Result, SendAuthRequirement};
pub use identity_token::{sign_identity_token, sign_identity_token_at, MAX_TTL};
pub use models::*;
pub use runtime::retry::RetryClock;
pub use senders::{
    Sender, SenderCreateInput, SenderHistoryEntry, SenderHistoryPage, SenderQuery, Suppression, SuppressionCreateInput,
    SuppressionReleaseInput,
};
pub use transport::Timeouts;
