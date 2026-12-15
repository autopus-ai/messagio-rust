//! The API-key client: the curated customer façade. Inputs are checked locally and answers
//! projected into the models below, but every exchange is a generated [`ApiClient`] operation.

use crate::api::{self as gen, ApiClient, ApiClientBuilder};
use crate::delegate::{body, object, params};
use crate::error::{require, Result};
use crate::inputs::{self, segment, visible_input};
use crate::models::*;
use crate::pages::{self, Rows};
use crate::reports;
use crate::results;
use crate::transport::Timeouts;
use serde_json::{Map, Value};
use std::fmt;
use std::time::{Duration, SystemTime};

/// Async API-key client. It retries only the calls the contract marks safe (see
/// [`ClientOptions`]) and never follows redirects: after an ambiguous mutation failure, reconcile
/// with the same persisted idempotency key.
pub struct Client {
    pub(crate) api: ApiClient,
}

impl fmt::Debug for Client {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("Client[credentials=redacted]")
    }
}

fn key_shape(key: &str) -> bool {
    let Some((id, secret)) = key.split_once('.') else {
        return false;
    };
    let part = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    key.len() <= 249 && part(id) && part(secret)
}

/// Timeouts and retries of a [`Client`]. `max_retries` is 0-5, default 2, and 0 is one attempt;
/// `total_timeout` is the deadline of a retried call, up to 90 s, default 60 s.
#[derive(Debug, Clone, Copy, Default)]
pub struct ClientOptions {
    pub timeouts: Timeouts,
    pub max_retries: Option<u32>,
    pub total_timeout: Option<Duration>,
}

impl Client {
    /// Explicit public and P5 origins plus the caller-owned API key, default timeouts.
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
        Self::with_builder(public_origin, p5_origin, api_key, options, |builder| builder)
    }

    /// Like [`Client::with_options`], and lets the caller finish the builder (an exchange, a clock).
    pub fn with_builder(
        public_origin: &str,
        p5_origin: &str,
        api_key: &str,
        options: ClientOptions,
        finish: impl FnOnce(ApiClientBuilder) -> ApiClientBuilder,
    ) -> Result<Self> {
        require(key_shape(api_key))?;
        let mut builder = ApiClient::builder()
            .public_origin(public_origin)
            .p5_origin(p5_origin)
            .api_key(api_key)
            .timeouts(options.timeouts);
        if let Some(value) = options.max_retries {
            builder = builder.max_retries(value);
        }
        if let Some(value) = options.total_timeout {
            builder = builder.total_timeout(value);
        }
        Ok(Client {
            api: finish(builder).build()?,
        })
    }

    /// The generated client this façade delegates to (same origins and key).
    pub fn api(&self) -> &ApiClient {
        &self.api
    }

    /// POST /v1/messages (P5). The idempotency key is required and must be persisted.
    pub async fn send(&self, input: &Composition, idempotency_key: &str) -> Result<Message> {
        visible_input(idempotency_key, 128)?;
        let request: gen::MessageComposition = body(&inputs::composition(input)?)?;
        results::message(&object(self.api.send(&request, idempotency_key).await?)?)
    }

    /// The group form of POST /v1/messages: one masked status per recipient, in request order.
    pub async fn send_group(&self, input: &GroupComposition, idempotency_key: &str) -> Result<MessageGroup> {
        visible_input(idempotency_key, 128)?;
        let request: gen::MessageComposition = body(&inputs::group(input)?)?;
        results::group(&object(self.api.send(&request, idempotency_key).await?)?)
    }

    /// POST /v1/messages/preview (P5).
    pub async fn preview(&self, input: &Composition) -> Result<Preview> {
        let request: gen::MessageComposition = body(&inputs::composition(input)?)?;
        results::preview(&object(self.api.preview(&request).await?)?)
    }

    /// GET /v1/messages/{id} (P5).
    pub async fn get_message(&self, id: &str) -> Result<Message> {
        segment(id)?;
        let answer = object(self.api.get_message(id).await?)?;
        // The read answers the channel-aware detail; a read is never a replay.
        crate::detail::detail(&answer)?;
        let mut status: Map<String, Value> = ["message_id", "state", "resolved_type", "mode", "title_bytes"]
            .iter()
            .chain(&["body_bytes", "media_count", "recipient_mask"])
            .filter_map(|k| Some(((*k).to_string(), answer.get(*k)?.clone())))
            .collect();
        status.insert("replayed".into(), Value::Bool(false));
        results::message(&status)
    }

    /// GET /v1/messages (P5), paged by `after_id`.
    pub async fn list_messages(&self, query: &PageQuery) -> Result<Page> {
        let request: gen::ListMessagesParams = params(&inputs::page(query, "after_id")?)?;
        let answer = object(self.api.list_messages(&request).await?)?;
        pages::page(&answer, Rows::Messages { recent: false })
    }

    /// GET /v1/messages/search (P5) in identifier order.
    pub async fn search_messages(&self, filter: &MessageFilter, query: &PageQuery) -> Result<Page> {
        self.search_messages_with(filter, query, MessageSort::Identifier, None)
            .await
    }

    /// The search read with an order and the opt-in body axis (2-100 characters, passed
    /// verbatim). A workspace without the opt-in is refused with `body_search_not_enabled`.
    pub async fn search_messages_with(
        &self,
        filter: &MessageFilter,
        query: &PageQuery,
        sort: MessageSort,
        body_contains: Option<&str>,
    ) -> Result<Page> {
        let mut values = inputs::filter(filter)?;
        values.extend(inputs::page(query, "after_id")?);
        if sort == MessageSort::Recent {
            values.push(("sort", "recent".into()));
        }
        if let Some(text) = body_contains {
            require((2..=100).contains(&text.chars().count()))?;
            values.push(("body_contains", text.into()));
        }
        let recent = sort == MessageSort::Recent;
        let request: gen::SearchMessagesParams = params(&values)?;
        let answer = object(self.api.search_messages(&request).await?)?;
        let page = pages::page(&answer, Rows::Messages { recent })?;
        for item in &page.items {
            let mms = results::message_type(item)? == MessageType::Mms;
            crate::error::protocol(!mms && crate::json::number(item, "media_count")? == 0)?;
        }
        Ok(page)
    }

    /// GET /v1/messages/summary (P5): state counts and per-channel slices for one window.
    pub async fn summarize_messages(&self, filter: &MessageFilter) -> Result<Map<String, Value>> {
        let values = inputs::filter(filter)?;
        let request: gen::SummarizeMessagesParams = params(&values)?;
        let answer = object(self.api.summarize_messages(&request).await?)?;
        reports::summary(answer, &values[0].1, &values[1].1)
    }

    /// GET /v1/messages/metrics (P5): one row per month of the closed window.
    pub async fn message_metrics(&self, window: &MetricsWindow) -> Result<Map<String, Value>> {
        let (values, months) = inputs::metrics(window)?;
        let request: gen::MessageMetricsParams = params(&values)?;
        reports::metrics(object(self.api.message_metrics(&request).await?)?, months)
    }

    /// GET /v1/messages/export (P5): the message result workbook.
    pub async fn export_messages(&self, filter: &MessageFilter) -> Result<Download> {
        let request: gen::ExportMessagesParams = params(&inputs::filter(filter)?)?;
        reports::download(self.api.export_messages(&request).await?, "message-results.xlsx")
    }

    /// POST /v1/media (P5): one JPEG of at most 200,000 bytes as multipart form data.
    pub async fn create_media(&self, bytes: &[u8], idempotency_key: &str) -> Result<MediaAsset> {
        visible_input(idempotency_key, 128)?;
        require(!bytes.is_empty() && bytes.len() <= 200_000)?;
        let part = gen::Part {
            name: "media".into(),
            content_type: "image/jpeg".into(),
            data: bytes.to_vec(),
        };
        results::media(&object(self.api.create_media(&[part], idempotency_key).await?)?)
    }

    /// GET /v1/media/{id} (P5).
    pub async fn get_media(&self, id: &str) -> Result<MediaAsset> {
        segment(id)?;
        results::media(&object(self.api.get_media(id).await?)?)
    }

    /// GET /v1/senders (public), paged by `cursor`.
    pub async fn list_senders(&self, query: &PageQuery) -> Result<Page> {
        let request: gen::ListSendersParams = params(&inputs::page(query, "cursor")?)?;
        pages::page(&object(self.api.list_senders(&request).await?)?, Rows::Senders)
    }

    /// GET /v1/suppressions (public), optionally for one sender.
    pub async fn list_suppressions(&self, query: &SuppressionQuery) -> Result<Page> {
        let page_query = PageQuery {
            limit: query.limit,
            cursor: query.cursor.clone(),
        };
        let mut values = inputs::page(&page_query, "cursor")?;
        if let Some(sender) = &query.sender_id {
            visible_input(sender, 128)?;
            values.push(("sender_id", sender.clone()));
        }
        let request: gen::ListSuppressionsParams = params(&values)?;
        let answer = object(self.api.list_suppressions(&request).await?)?;
        let page = pages::page(&answer, Rows::Suppressions)?;
        crate::error::protocol(page.items.len() <= query.limit.unwrap_or(50) as usize)?;
        if let Some(sender) = &query.sender_id {
            crate::error::protocol(
                page.items
                    .iter()
                    .all(|row| row.get("sender_id").and_then(Value::as_str) == Some(sender)),
            )?;
        }
        Ok(page)
    }

    /// GET /v1/wallet/balance (public).
    pub async fn get_wallet_balance(&self) -> Result<WalletBalance> {
        results::wallet(&object(self.api.get_wallet_balance().await?)?)
    }

    /// GET /v1/pricing/rates (public).
    pub async fn get_current_pricing(&self) -> Result<Map<String, Value>> {
        reports::pricing(object(self.api.get_current_pricing().await?)?)
    }

    /// POST /v1/pricing/quotes (public). Creation does not debit the wallet.
    pub async fn create_quote(&self, input: &QuoteInput, idempotency_key: &str) -> Result<Quote> {
        visible_input(idempotency_key, 128)?;
        let request: gen::BillingPublicQuoteRequest = body(&inputs::quote(input)?)?;
        let answer = object(self.api.create_quote(&request, idempotency_key).await?)?;
        // 201 creates and 200 replays; the answer's `replayed` member states which one it was.
        let status = if answer.get("replayed") == Some(&Value::Bool(true)) {
            200
        } else {
            201
        };
        results::quote(status, &answer, input)
    }

    /// GET /v1/wallet/entries (public): signed ledger rows and the next cursor, newest first.
    pub async fn list_wallet_entries(&self, query: &WalletEntriesQuery) -> Result<WalletEntriesPage> {
        self.list_wallet_entries_sorted(query, None, None).await
    }

    /// GET /v1/wallet/entries (public) sorted by `sort` (`created_at`, or `None` for it) in `order`
    /// (`asc`, `desc`, or `None` for newest first). A cursor only continues the sort and order it was made for.
    pub async fn list_wallet_entries_sorted(
        &self,
        query: &WalletEntriesQuery,
        sort: Option<&str>,
        order: Option<&str>,
    ) -> Result<WalletEntriesPage> {
        let request: gen::ListWalletEntriesParams = params(&inputs::wallet_entries(query, sort, order)?)?;
        let answer = object(self.api.list_wallet_entries(&request).await?)?;
        results::wallet_entries(&answer, query.limit)
    }

    /// GET /v1/wallet/entries/export (public): the wallet ledger workbook for `[from, until)`.
    pub async fn export_wallet_entries(&self, from: SystemTime, until: SystemTime) -> Result<Download> {
        let mut values = inputs::filter(&MessageFilter::new(from, until))?;
        values[1].0 = "until";
        let request: gen::ExportWalletEntriesParams = params(&values)?;
        reports::download(self.api.export_wallet_entries(&request).await?, "wallet-ledger.xlsx")
    }
}
