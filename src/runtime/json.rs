//! Strict bounded JSON: duplicate members, non-integral numbers (unless admitted), integers
//! outside i64, nesting deeper than the limit and trailing data are refused as protocol failures.

use crate::error::{Error, Result};
use serde::de::{self, DeserializeSeed, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Value};
use std::cell::Cell;
use std::fmt;

use crate::generated::defaults::MAX_DEPTH;

/// Bounds of one strict parse. `floats` admits non-integral numbers (contract-generated
/// operations whose schema declares `number`); the hand-written projections refuse them.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Limits {
    pub depth: usize,
    pub tokens: usize,
    pub floats: bool,
}

const STRICT: Limits = Limits {
    depth: MAX_DEPTH,
    tokens: usize::MAX,
    floats: false,
};

/// Shared parse state: the limits, the values seen so far and the first refusal reason.
struct State {
    limits: Limits,
    tokens: Cell<usize>,
    reason: Cell<&'static str>,
}

#[derive(Clone, Copy)]
struct Strict<'s>(usize, &'s State);

impl Strict<'_> {
    fn fail<E: de::Error>(&self, reason: &'static str) -> E {
        self.1.reason.set(reason);
        E::custom(reason)
    }
    fn count<E: de::Error>(&self) -> std::result::Result<(), E> {
        let seen = self.1.tokens.get().saturating_add(1);
        self.1.tokens.set(seen);
        if seen > self.1.limits.tokens {
            return Err(self.fail("token_limit"));
        }
        Ok(())
    }
    fn enter<E: de::Error>(&self) -> std::result::Result<(), E> {
        self.count()?;
        if self.0 >= self.1.limits.depth {
            return Err(self.fail("depth_exceeded"));
        }
        Ok(())
    }
}

impl<'de> DeserializeSeed<'de> for Strict<'_> {
    type Value = Value;
    fn deserialize<D: de::Deserializer<'de>>(self, d: D) -> std::result::Result<Value, D::Error> {
        d.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for Strict<'_> {
    type Value = Value;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("strict JSON")
    }
    fn visit_bool<E: de::Error>(self, v: bool) -> std::result::Result<Value, E> {
        self.count()?;
        Ok(Value::Bool(v))
    }
    fn visit_i64<E: de::Error>(self, v: i64) -> std::result::Result<Value, E> {
        self.count()?;
        Ok(Value::from(v))
    }
    fn visit_u64<E: de::Error>(self, v: u64) -> std::result::Result<Value, E> {
        self.count()?;
        i64::try_from(v).map(Value::from).map_err(|_| self.fail("decode"))
    }
    fn visit_f64<E: de::Error>(self, v: f64) -> std::result::Result<Value, E> {
        self.count()?;
        match serde_json::Number::from_f64(v) {
            Some(n) if self.1.limits.floats => Ok(Value::Number(n)),
            _ => Err(self.fail("decode")),
        }
    }
    fn visit_str<E: de::Error>(self, v: &str) -> std::result::Result<Value, E> {
        self.count()?;
        Ok(Value::String(v.to_owned()))
    }
    fn visit_string<E: de::Error>(self, v: String) -> std::result::Result<Value, E> {
        self.count()?;
        Ok(Value::String(v))
    }
    fn visit_unit<E: de::Error>(self) -> std::result::Result<Value, E> {
        self.count()?;
        Ok(Value::Null)
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> std::result::Result<Value, A::Error> {
        self.enter()?;
        let mut out = Vec::new();
        while let Some(item) = seq.next_element_seed(Strict(self.0 + 1, self.1))? {
            out.push(item);
        }
        Ok(Value::Array(out))
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> std::result::Result<Value, A::Error> {
        self.enter()?;
        let mut out = Map::new();
        while let Some(key) = map.next_key::<String>()? {
            if out.contains_key(&key) {
                return Err(self.fail("duplicate_key"));
            }
            let value = map.next_value_seed(Strict(self.0 + 1, self.1))?;
            out.insert(key, value);
        }
        Ok(Value::Object(out))
    }
}

/// Parses UTF-8 JSON text strictly.
pub(crate) fn parse(bytes: &[u8]) -> Result<Value> {
    parse_with(bytes, STRICT)
}

/// Parses UTF-8 JSON text strictly within `limits`. A refusal is a protocol failure whose code
/// names the reason: `duplicate_key`, `depth_exceeded`, `token_limit` or `decode`.
pub(crate) fn parse_with(bytes: &[u8], limits: Limits) -> Result<Value> {
    let text = std::str::from_utf8(bytes).map_err(|_| Error::protocol_code("decode"))?;
    let state = State {
        limits,
        tokens: Cell::new(0),
        reason: Cell::new("decode"),
    };
    let mut de = serde_json::Deserializer::from_str(text);
    let parsed = Strict(0, &state).deserialize(&mut de).and_then(|v| de.end().map(|_| v));
    parsed.map_err(|_| Error::protocol_code(state.reason.get()))
}

/// Parses a document whose top level must be an object.
pub(crate) fn parse_object(bytes: &[u8]) -> Result<Map<String, Value>> {
    match parse(bytes)? {
        Value::Object(map) => Ok(map),
        _ => Err(Error::protocol()),
    }
}

pub(crate) fn object(value: Option<&Value>) -> Result<&Map<String, Value>> {
    value.and_then(Value::as_object).ok_or_else(Error::protocol)
}

pub(crate) fn array(value: Option<&Value>) -> Result<&Vec<Value>> {
    value.and_then(Value::as_array).ok_or_else(Error::protocol)
}

pub(crate) fn string<'a>(map: &'a Map<String, Value>, key: &str) -> Result<&'a str> {
    map.get(key).and_then(Value::as_str).ok_or_else(Error::protocol)
}

/// A non-negative integer member.
pub(crate) fn number(map: &Map<String, Value>, key: &str) -> Result<i64> {
    match map.get(key).and_then(Value::as_i64) {
        Some(n) if n >= 0 => Ok(n),
        _ => Err(Error::protocol()),
    }
}

pub(crate) fn signed(map: &Map<String, Value>, key: &str) -> Result<i64> {
    map.get(key).and_then(Value::as_i64).ok_or_else(Error::protocol)
}

pub(crate) fn boolean(map: &Map<String, Value>, key: &str) -> Result<bool> {
    map.get(key).and_then(Value::as_bool).ok_or_else(Error::protocol)
}
