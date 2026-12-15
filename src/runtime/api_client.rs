//! The contract-generated API client: explicit origins, the caller's credentials and one bound
//! workspace. Its operations are generated from the OpenAPI contract into `src/generated`.

use crate::error::{require, visible, Error, Result};
use crate::exchange::{Exchange, ReqwestExchange};
use crate::runtime::retry::{RetryClock, RetrySettings, SystemClock};
use crate::transport::{origin, Timeouts};
use std::fmt;
use std::sync::Arc;
use std::time::Duration;

/// Async client for every API-key, CRM ingest and publishable-key operation of the contract.
/// It retries only the calls the contract marks safe (see [`ApiClientBuilder::max_retries`]) and
/// never follows redirects: after an ambiguous mutation failure, reconcile with the same persisted
/// idempotency key. `workspace_id` is bound once and never an argument.
#[derive(Clone)]
pub struct ApiClient {
    pub(crate) public: Option<String>,
    pub(crate) p5: Option<String>,
    pub(crate) crm_ingest: Option<String>,
    pub(crate) api_key: Option<String>,
    pub(crate) ingest_key: Option<String>,
    pub(crate) publishable_key: Option<String>,
    pub(crate) workspace_id: Option<String>,
    pub(crate) exchange: Arc<dyn Exchange>,
    pub(crate) timeout: Duration,
    pub(crate) retry: RetrySettings,
    pub(crate) clock: Arc<dyn RetryClock>,
}

impl fmt::Debug for ApiClient {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("ApiClient[credentials=redacted]")
    }
}

/// Configures an [`ApiClient`]. Only the origins and credentials an operation needs must be set;
/// a call whose origin, credential or workspace is missing is refused before anything is sent.
#[derive(Default, Clone)]
pub struct ApiClientBuilder {
    public: Option<String>,
    p5: Option<String>,
    crm_ingest: Option<String>,
    api_key: Option<String>,
    ingest_key: Option<String>,
    publishable_key: Option<String>,
    workspace_id: Option<String>,
    timeouts: Timeouts,
    exchange: Option<Arc<dyn Exchange>>,
    retry: RetrySettings,
    clock: Option<Arc<dyn RetryClock>>,
}

impl fmt::Debug for ApiClientBuilder {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("ApiClientBuilder[credentials=redacted]")
    }
}

impl ApiClient {
    pub fn builder() -> ApiClientBuilder {
        ApiClientBuilder::default()
    }

    /// A copy of this client with another `max_retries`, for one call or a group of them. It cannot
    /// make a call retry that the contract marks never.
    pub fn with_max_retries(&self, value: u32) -> ApiClient {
        let mut copy = self.clone();
        copy.retry.max_retries = Some(value);
        copy
    }
}

impl ApiClientBuilder {
    /// The public API origin (`https://host[:port]`).
    pub fn public_origin(mut self, value: &str) -> Self {
        self.public = Some(value.to_string());
        self
    }
    /// The P5 messaging origin.
    pub fn p5_origin(mut self, value: &str) -> Self {
        self.p5 = Some(value.to_string());
        self
    }
    /// The CRM ingest origin.
    pub fn crm_ingest_origin(mut self, value: &str) -> Self {
        self.crm_ingest = Some(value.to_string());
        self
    }
    /// The workspace API key `<key_id>.<secret>`, sent as `Authorization: Bearer`.
    pub fn api_key(mut self, value: &str) -> Self {
        self.api_key = Some(value.to_string());
        self
    }
    /// The secret CRM ingest key, sent as `Authorization: Bearer`.
    pub fn ingest_key(mut self, value: &str) -> Self {
        self.ingest_key = Some(value.to_string());
        self
    }
    /// The publishable CRM key, sent as the query member the contract names.
    pub fn publishable_key(mut self, value: &str) -> Self {
        self.publishable_key = Some(value.to_string());
        self
    }
    /// The workspace every `/v1/workspaces/{workspace_id}/...` operation is bound to.
    pub fn workspace_id(mut self, value: &str) -> Self {
        self.workspace_id = Some(value.to_string());
        self
    }
    /// Timeouts of the default exchange. Defaults: 10 s connect, 30 s overall.
    pub fn timeouts(mut self, value: Timeouts) -> Self {
        self.timeouts = value;
        self
    }
    /// Replaces the default `reqwest` exchange (a proxy, a recorder or a test fake).
    pub fn exchange(mut self, value: Arc<dyn Exchange>) -> Self {
        self.exchange = Some(value);
        self
    }

    /// How many times a call the contract marks safe may be retried: 0-5, default 2. 0 is one
    /// attempt and also turns the total deadline off. A value out of range refuses the call.
    pub fn max_retries(mut self, value: u32) -> Self {
        self.retry.max_retries = Some(value);
        self
    }
    /// The deadline of a retried call from its first attempt: above zero and at most 90 s, default
    /// 60 s. A value out of range refuses the call.
    pub fn total_timeout(mut self, value: Duration) -> Self {
        self.retry.total_timeout = Some(value);
        self
    }
    /// Replaces the time source of the retry rule, for tests.
    pub fn retry_clock(mut self, value: Arc<dyn RetryClock>) -> Self {
        self.clock = Some(value);
        self
    }

    /// Validates origins (https, or http on a literal loopback host), credentials (visible
    /// ASCII, at most 512 bytes) and the workspace id (1-256 bytes, no control characters).
    pub fn build(self) -> Result<ApiClient> {
        let checked = |v: Option<String>| v.map(|o| origin(&o)).transpose();
        let key = |v: Option<String>| -> Result<Option<String>> {
            if let Some(k) = &v {
                require(visible(k, 512))?;
            }
            Ok(v)
        };
        if let Some(ws) = &self.workspace_id {
            require(!ws.is_empty() && ws.len() <= 256 && !ws.chars().any(char::is_control))?;
        }
        let exchange: Arc<dyn Exchange> = match self.exchange {
            Some(exchange) => exchange,
            None => Arc::new(ReqwestExchange::new(self.timeouts)?),
        };
        Ok(ApiClient {
            public: checked(self.public)?,
            p5: checked(self.p5)?,
            crm_ingest: checked(self.crm_ingest)?,
            api_key: key(self.api_key)?,
            ingest_key: key(self.ingest_key)?,
            publishable_key: key(self.publishable_key)?,
            workspace_id: self.workspace_id,
            exchange,
            timeout: self.timeouts.overall,
            retry: self.retry,
            clock: self.clock.unwrap_or_else(|| Arc::new(SystemClock::new())),
        })
    }
}

impl ApiClient {
    /// The bound workspace, or a local refusal when none was configured.
    pub(crate) fn workspace(&self) -> Result<&str> {
        self.workspace_id.as_deref().ok_or_else(Error::validation)
    }
}
