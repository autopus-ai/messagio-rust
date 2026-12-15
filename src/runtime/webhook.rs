//! Receiver-side verification of a head 106 webhook delivery.
//!
//! A delivery carries `Msgmcp-Timestamp` (unix seconds) and `Msgmcp-Signature`: one or more
//! comma-separated `v1=<64 lowercase hex>` entries, each an HMAC-SHA256 of
//! `<timestamp>.<raw body>` keyed by the UTF-8 bytes of the whole `whsec_` secret. Any one
//! matching v1 entry is enough; entries of another version are ignored.
//!
//! Everything that arrived with the request is untrusted, so verification answers `Ok(false)`
//! for it and never fails: missing, oversized or malformed headers, a stale or future timestamp
//! and a mismatch. Only the caller's own misuse is an error of kind `Validation`: a malformed
//! secret. Verify over the raw received bytes, never re-serialised JSON.

use crate::encoding::hex_lower;
use crate::error::{require, Result};
use hmac::{Hmac, Mac};
use sha2::Sha256;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The window senders and receivers agree on when none is stated.
pub const DEFAULT_TOLERANCE: Duration = Duration::from_secs(300);
const MAXIMUM_HEADER: usize = 2048;

fn secret_ok(secret: &str) -> bool {
    secret.len() == 49
        && secret.starts_with("whsec_")
        && secret[6..]
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn entries(header: Option<&str>) -> Vec<Vec<u8>> {
    let Some(header) = header.filter(|h| h.len() <= MAXIMUM_HEADER) else {
        return Vec::new();
    };
    header
        .split(',')
        .filter_map(|raw| {
            let entry = raw.trim().strip_prefix("v1=")?;
            (entry.len() == 64).then(|| hex_lower(entry)).flatten()
        })
        .collect()
}

/// Verifies against the system clock with [`DEFAULT_TOLERANCE`].
pub fn verify(payload: &[u8], signature: Option<&str>, timestamp: Option<&str>, secret: &str) -> Result<bool> {
    verify_at(
        payload,
        signature,
        timestamp,
        secret,
        DEFAULT_TOLERANCE,
        SystemTime::now(),
    )
}

/// The check every form reaches. A timestamp exactly `tolerance` away from `now`, in either
/// direction, is still accepted.
pub fn verify_at(
    payload: &[u8],
    signature: Option<&str>,
    timestamp: Option<&str>,
    secret: &str,
    tolerance: Duration,
    now: SystemTime,
) -> Result<bool> {
    // Configuration first, so a mis-copied secret is reported even for a forged request.
    require(secret_ok(secret))?;
    let Some(stamp) = timestamp.filter(|t| (1..=12).contains(&t.len()) && t.bytes().all(|b| b.is_ascii_digit())) else {
        return Ok(false);
    };
    let candidates = entries(signature);
    if candidates.is_empty() {
        return Ok(false);
    }
    // The header is unauthenticated here, so the instant is built with `checked_add`:
    // `SystemTime + Duration` panics where the platform cannot represent the result (Windows
    // for a 12-digit value). An unrepresentable instant is outside every window.
    let signed_at = stamp
        .parse::<u64>()
        .ok()
        .and_then(|seconds| UNIX_EPOCH.checked_add(Duration::from_secs(seconds)));
    // The signature is checked even for a stale delivery so timing does not reveal which check
    // refused it. `verify_slice` compares in constant time.
    let mut matched = false;
    for candidate in &candidates {
        let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("HMAC accepts any key length");
        mac.update(stamp.as_bytes());
        mac.update(b".");
        mac.update(payload);
        matched |= mac.verify_slice(candidate).is_ok();
    }
    let fresh = signed_at.is_some_and(|signed_at| {
        let skew = match now.duration_since(signed_at) {
            Ok(d) => d,
            Err(e) => e.duration(),
        };
        skew <= tolerance
    });
    Ok(matched && fresh)
}
