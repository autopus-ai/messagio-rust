//! The retry rule of generated operations. The contract's `x-msgmcp-retry` on the
//! [`crate::call::Op`] decides whether a call may repeat at all; nothing here looks at the method
//! or the key. Only 429, 5xx and network failures repeat, the key and the body bytes stay the ones
//! the first attempt sent, and `max_retries` 0 is one attempt. Dropping the future cancels a wait.

use crate::api_client::ApiClient;
use crate::call::Op;
use crate::error::{Error, ErrorKind, Result};
use std::future::Future;
use std::pin::Pin;
use std::time::{Duration, Instant};

const DEFAULT_MAX_RETRIES: u32 = 2;
const MAX_MAX_RETRIES: u32 = 5;
const DEFAULT_TOTAL_TIMEOUT: Duration = Duration::from_secs(60);
const MAX_TOTAL_TIMEOUT: Duration = Duration::from_secs(90);
/// A longer `Retry-After` is not waited out: the failure returns at once, with `retry_after`.
const MAX_RETRY_AFTER_WAIT: Duration = Duration::from_secs(30);
const BACKOFF_BASE_MS: u64 = 500;
const BACKOFF_CAP_MS: u64 = 8_000;

/// The contract's `x-msgmcp-retry` of one operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Retry {
    /// A read.
    Safe,
    /// A POST whose idempotency key the server deduplicates.
    Keyed,
    /// Everything else: one attempt, whatever the client says.
    Never,
}

/// The monotonic time, sleep and randomness the rule runs on. The default uses the system clock;
/// a test passes a fake through [`crate::ApiClientBuilder::retry_clock`].
pub trait RetryClock: Send + Sync {
    /// Time since an arbitrary fixed start.
    fn now(&self) -> Duration;
    fn sleep(&self, wait: Duration) -> Pin<Box<dyn Future<Output = ()> + Send + '_>>;
    /// A value in `[0, 1]`.
    fn random(&self) -> f64;
}

/// The system clock.
pub(crate) struct SystemClock(Instant);

impl SystemClock {
    pub fn new() -> Self {
        SystemClock(Instant::now())
    }
}

impl RetryClock for SystemClock {
    fn now(&self) -> Duration {
        self.0.elapsed()
    }
    fn sleep(&self, wait: Duration) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        Box::pin(tokio::time::sleep(wait))
    }
    fn random(&self) -> f64 {
        // A failed random source only loses the jitter's spread.
        crate::encoding::random::<4>().map_or(0.5, |b| f64::from(u32::from_be_bytes(b)) / f64::from(u32::MAX))
    }
}

/// The retry settings of one client, read when a call uses them.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct RetrySettings {
    pub max_retries: Option<u32>,
    pub total_timeout: Option<Duration>,
}

struct Run<'a> {
    clock: &'a dyn RetryClock,
    timeout: Duration,
    max_retries: u32,
    attempts: u32,
    deadline: Option<Duration>,
}

impl<'a> Run<'a> {
    fn new(client: &'a ApiClient, op: &Op) -> Result<Self> {
        let wanted = client.retry.max_retries.unwrap_or(DEFAULT_MAX_RETRIES);
        let total = client.retry.total_timeout.unwrap_or(DEFAULT_TOTAL_TIMEOUT);
        if wanted > MAX_MAX_RETRIES || total.is_zero() || total > MAX_TOTAL_TIMEOUT {
            return Err(Error::validation());
        }
        let clock = client.clock.as_ref();
        let max_retries = if op.retry == Retry::Never { 0 } else { wanted };
        let deadline = (max_retries > 0).then(|| clock.now() + total);
        Ok(Run {
            clock,
            timeout: client.timeout,
            max_retries,
            attempts: 0,
            deadline,
        })
    }

    fn remaining(&self) -> Option<Duration> {
        self.deadline.map(|d| d.saturating_sub(self.clock.now()))
    }

    /// Starts an attempt and answers its timeout: what remains of the deadline when shorter.
    fn begin(&mut self) -> Duration {
        self.attempts += 1;
        self.remaining().map_or(self.timeout, |left| self.timeout.min(left))
    }

    /// How long to wait before the next attempt, or `None` when the failure is final.
    fn wait_after(&self, error: &Error) -> Option<Duration> {
        if self.attempts > self.max_retries || !retryable(error) {
            return None;
        }
        let base = BACKOFF_CAP_MS.min(BACKOFF_BASE_MS << (self.attempts - 1));
        let jitter = Duration::from_millis(base / 2) + Duration::from_millis(base / 2).mul_f64(self.clock.random());
        let wait = jitter.max(Duration::from_secs(error.retry_after().unwrap_or(0)));
        (wait <= MAX_RETRY_AFTER_WAIT && wait < self.remaining()?).then_some(wait)
    }
}

fn retryable(error: &Error) -> bool {
    match error.kind() {
        ErrorKind::Network => true,
        ErrorKind::Http => error.status().is_some_and(|s| s == 429 || s >= 500) && !error.refuses_retry(),
        _ => false,
    }
}

/// Runs `attempt` until it answers or a failure is final, which then reports the attempts.
pub(crate) async fn drive<T, F, Fut>(client: &ApiClient, op: &Op, mut attempt: F) -> Result<T>
where
    F: FnMut(Duration) -> Fut,
    Fut: Future<Output = Result<T>>,
{
    let mut run = Run::new(client, op)?;
    loop {
        let timeout = run.begin();
        let failure = match attempt(timeout).await {
            Ok(value) => return Ok(value),
            Err(error) => error.with_attempts(run.attempts),
        };
        let Some(wait) = run.wait_after(&failure) else {
            return Err(failure);
        };
        run.clock.sleep(wait).await;
        if run.remaining().is_some_and(|left| left.is_zero()) {
            return Err(failure);
        }
    }
}
