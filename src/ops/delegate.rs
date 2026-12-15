//! Glue between the hand-written façade and the generated operations: the façade keeps its
//! curated inputs and projections, and every exchange goes through a generated method.

use crate::error::{Error, Result};
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::{Map, Value};

/// A generated answer as the JSON object the projections read.
pub(crate) fn object<T: Serialize>(value: T) -> Result<Map<String, Value>> {
    match serde_json::to_value(value) {
        Ok(Value::Object(map)) => Ok(map),
        _ => Err(Error::protocol()),
    }
}

/// A locally built JSON body as the generated request model.
pub(crate) fn body<T: DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    serde_json::from_slice(bytes).map_err(|_| Error::validation())
}

/// Locally checked query members as the generated params struct (`limit` is the only integer).
pub(crate) fn params<T: DeserializeOwned>(values: &[(&str, String)]) -> Result<T> {
    let mut map = Map::new();
    for (name, text) in values {
        let value = match *name {
            "limit" | "months" => Value::from(text.parse::<i64>().map_err(|_| Error::validation())?),
            _ => Value::String(text.clone()),
        };
        map.insert((*name).to_string(), value);
    }
    serde_json::from_value(Value::Object(map)).map_err(|_| Error::validation())
}
