//! The contract-generated client: [`ApiClient`] has one method per operation of
//! `contracts/openapi/msgmcp.v1.openapi.json` (generated into `src/generated` by
//! `tools/sdkgen`), and this module also exports every typed request and response model.
//!
//! The hand-written runtime core under it binds the workspace, escapes path segments, encodes
//! canonical JSON, requires the caller's idempotency key where the contract does (and generates
//! a UUID v4 where the key is optional and the caller passes `None`), retries only the calls the
//! contract marks safe, never follows redirects, bounds every answer, decodes strictly and maps refusals to one
//! sanitized [`crate::Error`]. A 202 hold for approval is the `post_approval_pending` error.

pub use crate::api_client::{ApiClient, ApiClientBuilder};
pub use crate::call::Part;
pub use crate::exchange::{Exchange, ExchangeError, ExchangeFuture, HttpRequest, HttpResponse};
pub use crate::generated::*;

/// Replays conformance vectors against the generated operations (feature `conformance`).
#[cfg(feature = "conformance")]
#[doc(hidden)]
pub mod conformance {
    pub use crate::runtime::dispatch::{base64_decode, base64_encode, invoke, Args, Handler, Invoked};
}
