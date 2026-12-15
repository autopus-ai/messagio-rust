//! The remaining API-key reads and writes of the façade: message detail, aggregates, sender
//! registration and history, and suppression create and release, each delegating to the
//! generated operation.

use crate::api as gen;
use crate::client::Client;
use crate::delegate::{body, object, params};
use crate::detail::{self, AggregateDimension, MessageDetail};
use crate::error::{require, Result};
use crate::inputs::{self, e164, segment, visible_input};
use crate::models::{MessageFilter, PageQuery};
use crate::senders::{self, *};
use serde_json::json;

impl Client {
    /// GET /v1/messages/{id} (P5) projected as the channel-aware detail.
    pub async fn get_message_detail(&self, id: &str) -> Result<MessageDetail> {
        segment(id)?;
        detail::detail(&object(self.api.get_message(id).await?)?)
    }

    /// GET /v1/messages/aggregate (P5): one bounded day or sender aggregate over the filter.
    pub async fn aggregate_messages(
        &self,
        dimension: AggregateDimension,
        filter: &MessageFilter,
    ) -> Result<serde_json::Map<String, serde_json::Value>> {
        let mut values: inputs::Query = vec![("dimension", dimension.as_str().into())];
        values.extend(inputs::filter(filter)?);
        let request: gen::AggregateMessagesParams = params(&values)?;
        let answer = object(self.api.aggregate_messages(&request).await?)?;
        detail::aggregate(answer, dimension, filter.from, filter.to)
    }

    /// POST /v1/senders (public): registers a sender number.
    pub async fn create_sender(&self, input: &SenderCreateInput) -> Result<Sender> {
        require(e164(&input.canonical_sender))?;
        let request: gen::PublicP3SenderCreateRequest = body(&inputs::bounded(
            &json!({ "canonical_sender": input.canonical_sender }),
        )?)?;
        senders::created_sender(&object(self.api.create_sender(&request).await?)?, input)
    }

    /// GET /v1/senders/{id} (public).
    pub async fn get_sender(&self, sender_id: &str) -> Result<Sender> {
        segment(sender_id)?;
        let result = senders::sender(&object(self.api.get_sender(sender_id).await?)?)?;
        crate::error::protocol(result.sender_id == sender_id)?;
        Ok(result)
    }

    /// GET /v1/senders/{id}/history (public), paged by `cursor`.
    pub async fn list_sender_history(&self, sender_id: &str, query: &SenderQuery) -> Result<SenderHistoryPage> {
        segment(sender_id)?;
        let page = PageQuery {
            limit: query.limit,
            cursor: query.cursor.clone(),
        };
        let request: gen::ListSenderHistoryParams = params(&inputs::page(&page, "cursor")?)?;
        let answer = object(self.api.list_sender_history(sender_id, &request).await?)?;
        senders::history(&answer, query.limit)
    }

    /// POST /v1/suppressions (public): 201 when created.
    pub async fn create_suppression(&self, input: &SuppressionCreateInput) -> Result<Suppression> {
        visible_input(&input.sender_id, 128)?;
        require(e164(&input.recipient))?;
        let value = json!({ "sender_id": input.sender_id, "recipient": input.recipient });
        let request: gen::PublicP3SuppressionCreateRequest = body(&inputs::bounded(&value)?)?;
        let answer = object(self.api.create_suppression(&request).await?)?;
        senders::created_suppression(201, &answer, input)
    }

    /// POST /v1/suppressions/{id}/release (public), compare-and-set on the expected version.
    pub async fn release_suppression(&self, id: &str, input: &SuppressionReleaseInput) -> Result<Suppression> {
        segment(id)?;
        require(input.expected_version > 0)?;
        let value = json!({ "expected_version": input.expected_version });
        let request: gen::PublicP3SuppressionReleaseRequest = body(&inputs::bounded(&value)?)?;
        let answer = object(self.api.release_suppression(id, &request).await?)?;
        senders::released_suppression(&answer, id, input)
    }
}
