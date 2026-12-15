//! A synchronous facade (feature `blocking`). Each client owns a private current-thread tokio
//! runtime and blocks the calling thread on the async operation. Do not call it from inside an
//! async runtime; use the async [`crate::Client`] there.

use crate::crm::{BatchResult, CrmIngest, Identify, Item, SingleResult, Track};
use crate::models::*;
use crate::{
    AggregateDimension, MessageDetail, Sender, SenderCreateInput, SenderHistoryPage, SenderQuery, Suppression,
    SuppressionCreateInput, SuppressionReleaseInput,
};
use crate::{ClientOptions, Error, Result, Timeouts};
use serde_json::{Map, Value};
use std::future::Future;
use std::time::SystemTime;
use tokio::runtime::{Builder, Runtime};

fn runtime() -> Result<Runtime> {
    Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| Error::network())
}

/// The blocking API-key client.
#[derive(Debug)]
pub struct Client {
    inner: crate::Client,
    runtime: Runtime,
}

macro_rules! blocking {
    ($($name:ident ( $($arg:ident : $ty:ty),* ) -> $out:ty;)+) => {$(
        #[doc = concat!("Blocking form of the async `", stringify!($name), "`.")]
        pub fn $name(&self $(, $arg: $ty)*) -> Result<$out> {
            self.block(self.inner.$name($($arg),*))
        }
    )+};
}

impl Client {
    pub fn new(public_origin: &str, p5_origin: &str, api_key: &str) -> Result<Self> {
        Self::with_timeouts(public_origin, p5_origin, api_key, Timeouts::default())
    }

    pub fn with_timeouts(public_origin: &str, p5_origin: &str, api_key: &str, timeouts: Timeouts) -> Result<Self> {
        let options = ClientOptions {
            timeouts,
            ..ClientOptions::default()
        };
        Self::with_options(public_origin, p5_origin, api_key, options)
    }

    /// Explicit origins and key with the given timeouts and retries.
    pub fn with_options(public_origin: &str, p5_origin: &str, api_key: &str, options: ClientOptions) -> Result<Self> {
        let runtime = runtime()?;
        let inner = {
            let _guard = runtime.enter();
            crate::Client::with_options(public_origin, p5_origin, api_key, options)?
        };
        Ok(Client { inner, runtime })
    }

    fn block<T>(&self, future: impl Future<Output = Result<T>>) -> Result<T> {
        self.runtime.block_on(future)
    }

    blocking! {
        send(input: &Composition, idempotency_key: &str) -> Message;
        send_group(input: &GroupComposition, idempotency_key: &str) -> MessageGroup;
        preview(input: &Composition) -> Preview;
        get_message(id: &str) -> Message;
        list_messages(query: &PageQuery) -> Page;
        search_messages(filter: &MessageFilter, query: &PageQuery) -> Page;
        search_messages_with(filter: &MessageFilter, query: &PageQuery, sort: MessageSort, body_contains: Option<&str>) -> Page;
        summarize_messages(filter: &MessageFilter) -> Map<String, Value>;
        message_metrics(window: &MetricsWindow) -> Map<String, Value>;
        export_messages(filter: &MessageFilter) -> Download;
        create_media(bytes: &[u8], idempotency_key: &str) -> MediaAsset;
        get_media(id: &str) -> MediaAsset;
        list_senders(query: &PageQuery) -> Page;
        list_suppressions(query: &SuppressionQuery) -> Page;
        get_wallet_balance() -> WalletBalance;
        get_current_pricing() -> Map<String, Value>;
        create_quote(input: &QuoteInput, idempotency_key: &str) -> Quote;
        list_wallet_entries(query: &WalletEntriesQuery) -> WalletEntriesPage;
        list_wallet_entries_sorted(query: &WalletEntriesQuery, sort: Option<&str>, order: Option<&str>) -> WalletEntriesPage;
        export_wallet_entries(from: SystemTime, until: SystemTime) -> Download;
        get_message_detail(id: &str) -> MessageDetail;
        aggregate_messages(dimension: AggregateDimension, filter: &MessageFilter) -> Map<String, Value>;
        create_sender(input: &SenderCreateInput) -> Sender;
        get_sender(sender_id: &str) -> Sender;
        list_sender_history(sender_id: &str, query: &SenderQuery) -> SenderHistoryPage;
        create_suppression(input: &SuppressionCreateInput) -> Suppression;
        release_suppression(id: &str, input: &SuppressionReleaseInput) -> Suppression;
    }
}

/// The blocking form of the contract-generated [`crate::ApiClient`]: the same methods, each
/// blocking the calling thread on the async operation.
#[derive(Debug)]
pub struct ApiClient {
    pub(crate) inner: crate::ApiClient,
    runtime: Runtime,
}

impl ApiClient {
    /// Builds the async client inside this facade's private runtime.
    pub fn new(builder: crate::ApiClientBuilder) -> Result<Self> {
        let runtime = runtime()?;
        let inner = {
            let _guard = runtime.enter();
            builder.build()?
        };
        Ok(ApiClient { inner, runtime })
    }

    pub(crate) fn block<T>(&self, future: impl Future<Output = Result<T>>) -> Result<T> {
        self.runtime.block_on(future)
    }
}

/// Generates blocking delegations for the generated operations (used by `src/generated`).
macro_rules! blocking_ops {
    ($($name:ident ( $($arg:ident : $ty:ty),* ) -> $out:ty;)+) => {$(
        #[doc = concat!("Blocking form of [`crate::ApiClient::", stringify!($name), "`].")]
        pub fn $name(&self $(, $arg: $ty)*) -> crate::Result<$out> {
            self.block(self.inner.$name($($arg),*))
        }
    )+};
}
pub(crate) use blocking_ops;

/// The blocking CRM ingest client.
#[derive(Debug)]
pub struct CrmIngestClient {
    inner: CrmIngest,
    runtime: Runtime,
}

impl CrmIngestClient {
    pub fn new(origin: &str, secret_key: &str) -> Result<Self> {
        Self::with_retries(origin, secret_key, 0)
    }

    pub fn with_retries(origin: &str, secret_key: &str, max_retries: u32) -> Result<Self> {
        let runtime = runtime()?;
        let inner = {
            let _guard = runtime.enter();
            CrmIngest::with_retries(origin, secret_key, max_retries)?
        };
        Ok(CrmIngestClient { inner, runtime })
    }

    pub fn track(&self, item: Track) -> Result<SingleResult> {
        self.runtime.block_on(self.inner.track(item))
    }

    pub fn identify(&self, item: Identify) -> Result<SingleResult> {
        self.runtime.block_on(self.inner.identify(item))
    }

    pub fn batch(&self, items: Vec<Item>) -> Result<BatchResult> {
        self.runtime.block_on(self.inner.batch(items))
    }
}
