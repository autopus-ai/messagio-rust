//! Summary, metrics and pricing answers: kept as JSON objects, checked for internal arithmetic
//! consistency, and the XLSX export signature.

use crate::error::{protocol, Error, Result};
use crate::inputs::{CHANNELS, STATES};
use crate::json::{array, number, object, string};
use crate::models::Download;
use crate::time;
use serde_json::{Map, Value};
use std::collections::HashSet;

pub(crate) fn state_total(value: Option<&Value>) -> Result<i64> {
    let counts = object(value)?;
    protocol(counts.len() == STATES.len())?;
    STATES.iter().try_fold(0i64, |sum, state| {
        sum.checked_add(number(counts, state)?).ok_or_else(Error::protocol)
    })
}

/// Every declared channel slice adds up to its own total and the slices to the whole.
pub(crate) fn channels(value: Option<&Value>, total: i64) -> Result<()> {
    let map = object(value)?;
    protocol(map.keys().all(|k| CHANNELS.contains(&k.as_str())))?;
    let mut sum = 0i64;
    for slice in map.values() {
        let slice = object(Some(slice))?;
        protocol(slice.len() == 2)?;
        let inner = state_total(slice.get("state_counts"))?;
        protocol(inner == number(slice, "total")?)?;
        sum = sum.checked_add(inner).ok_or_else(Error::protocol)?;
    }
    protocol(sum == total)
}

pub(crate) fn summary(m: Map<String, Value>, from: &str, to: &str) -> Result<Map<String, Value>> {
    protocol(m.len() == 5 && string(&m, "from")? == from && string(&m, "to")? == to)?;
    let total = state_total(m.get("state_counts"))?;
    protocol(total == number(&m, "total")?)?;
    channels(m.get("channels"), total)?;
    Ok(m)
}

pub(crate) fn metrics(m: Map<String, Value>, months: usize) -> Result<Map<String, Value>> {
    protocol(m.len() == 4)?;
    time::canonical(string(&m, "from")?)?;
    time::canonical(string(&m, "to")?)?;
    let rows = array(m.get("months"))?;
    protocol(rows.len() == months)?;
    let (mut total, mut previous) = (0i64, String::new());
    for row in rows {
        let month = object(Some(row))?;
        protocol(month.len() == 4)?;
        let label = string(month, "month")?;
        protocol(!label.is_empty() && label > previous.as_str())?;
        previous = label.to_string();
        let sum = state_total(month.get("state_counts"))?;
        protocol(sum == number(month, "total")?)?;
        channels(month.get("channels"), sum)?;
        total = total.checked_add(sum).ok_or_else(Error::protocol)?;
    }
    protocol(total == number(&m, "total")?)?;
    Ok(m)
}

fn instant(m: &Map<String, Value>, key: &str) -> Result<std::time::SystemTime> {
    time::parse(string(m, key)?).ok_or_else(Error::protocol)
}

pub(crate) fn pricing(m: Map<String, Value>) -> Result<Map<String, Value>> {
    protocol(m.len() == 2)?;
    let now = instant(&m, "as_of")?;
    let rates = array(m.get("rates"))?;
    protocol((2..=3).contains(&rates.len()))?;
    let mut products = HashSet::new();
    for rate in rates {
        let r = object(Some(rate))?;
        protocol(r.len() == 7)?;
        let code = string(r, "product_code")?;
        let scope = string(r, "scope")?;
        protocol(
            ["message.sms", "message.lms", "message.mms"].contains(&code)
                && products.insert(code.to_string())
                && (scope == "GLOBAL" || scope == "WORKSPACE")
                && !string(r, "rate_id")?.is_empty()
                && !string(r, "version_id")?.is_empty()
                && crate::results::money(r.get("unit"))?.amount_minor > 0
                && now >= instant(r, "effective_from")?,
        )?;
        match r.get("effective_until") {
            None | Some(Value::Null) => {}
            Some(_) => protocol(now < instant(r, "effective_until")?)?,
        }
    }
    protocol(products.contains("message.sms") && products.contains("message.lms"))?;
    Ok(m)
}

pub(crate) const XLSX: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet";

/// Wraps a workbook the generated export returned (8 MiB cap, declared media type) after
/// checking the ZIP container signature.
pub(crate) fn download(bytes: Vec<u8>, filename: &str) -> Result<Download> {
    protocol(bytes.starts_with(b"PK\x03\x04"))?;
    Ok(Download {
        bytes,
        filename: filename.into(),
        content_type: XLSX.into(),
    })
}
