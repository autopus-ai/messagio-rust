//! The Idempotency-Key of a call. A required key is the caller's own, persisted key (1-128
//! visible ASCII). An optional key (the customer email writes, 1-256) is used verbatim when the
//! caller supplies one; otherwise the client generates a lowercase UUID v4 once for the call.
//! Every attempt of a retried call repeats the key; a failure reports the key it carried.

use super::Call;
use crate::encoding::uuid_v4;
use crate::error::{visible, Error};

impl Call<'_> {
    /// The caller-supplied, persisted idempotency key (1-128 visible ASCII).
    pub fn idempotency(&mut self, key: &str) {
        if visible(key, 128) {
            self.idempotency = Some(key.to_string());
        } else {
            self.fail(Error::validation());
        }
    }

    /// An optional key: the caller's (1-256 visible ASCII) or a fresh UUID v4.
    pub fn optional_idempotency(&mut self, key: Option<&str>) {
        match key {
            Some(key) if visible(key, 256) => self.idempotency = Some(key.to_string()),
            Some(_) => self.fail(Error::validation()),
            None => match uuid_v4() {
                Ok(generated) => self.idempotency = Some(generated),
                Err(e) => self.fail(e),
            },
        }
    }
}
