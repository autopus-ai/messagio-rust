//! Signs the identity token a browser or app presents with a publishable ingest key to attach a
//! user id. The backend holds the workspace identity secret; the device holds only the token.
//! The format is a compact HS256 JWS whose header is exactly `{"alg","kid"}` and whose claims
//! are exactly `{"wid","sub","iat","exp"}`, in that order, so every SDK emits identical bytes.

use crate::crm::validation::user_id;
use crate::encoding::base64url;
use crate::error::{require, visible, Result};
use hmac::{Hmac, Mac};
use sha2::Sha256;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The longest lifetime the server accepts.
pub const MAX_TTL: Duration = Duration::from_secs(7 * 86_400);

fn secret_ok(s: &str) -> bool {
    s.len() == 50
        && s.starts_with("msk_id_")
        && s[7..]
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn kid_ok(s: &str) -> bool {
    s.len() == 19 && s.starts_with("ik_") && s[3..].bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn quoted(s: &str) -> String {
    let mut out = String::new();
    crate::crm::json::string(s, &mut out);
    out
}

/// Signs a token issued now.
pub fn sign_identity_token(
    external_id: &str,
    workspace_id: &str,
    ttl: Duration,
    secret: &str,
    kid: &str,
) -> Result<String> {
    sign_identity_token_at(external_id, workspace_id, ttl, SystemTime::now(), secret, kid)
}

/// Signs a token issued at `issued_at` (truncated to whole seconds). `ttl` is whole seconds from
/// one second to seven days. The HMAC key is the UTF-8 bytes of the whole secret string.
pub fn sign_identity_token_at(
    external_id: &str,
    workspace_id: &str,
    ttl: Duration,
    issued_at: SystemTime,
    secret: &str,
    kid: &str,
) -> Result<String> {
    require(secret_ok(secret) && kid_ok(kid) && user_id(external_id) && visible(workspace_id, 128))?;
    require(ttl.subsec_nanos() == 0 && ttl.as_secs() >= 1 && ttl <= MAX_TTL)?;
    let iat = issued_at
        .duration_since(UNIX_EPOCH)
        .map_err(|_| crate::Error::validation())?
        .as_secs();
    let header = format!("{{\"alg\":\"HS256\",\"kid\":{}}}", quoted(kid));
    let claims = format!(
        "{{\"wid\":{},\"sub\":{},\"iat\":{},\"exp\":{}}}",
        quoted(workspace_id),
        quoted(external_id),
        iat,
        iat + ttl.as_secs()
    );
    let signing = format!("{}.{}", base64url(header.as_bytes()), base64url(claims.as_bytes()));
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).expect("HMAC accepts any key length");
    mac.update(signing.as_bytes());
    Ok(format!("{signing}.{}", base64url(&mac.finalize().into_bytes())))
}
