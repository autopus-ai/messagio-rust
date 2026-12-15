//! The runtime core shared by every operation.

pub(crate) mod api_client;
pub(crate) mod call;
pub mod crm;
#[cfg(feature = "conformance")]
pub(crate) mod dispatch;
pub(crate) mod encoding;
pub(crate) mod error;
pub(crate) mod exchange;
pub(crate) mod identity_token;
pub(crate) mod json;
pub(crate) mod model;
pub(crate) mod retry;
pub(crate) mod time;
pub(crate) mod transport;
pub mod webhook;
