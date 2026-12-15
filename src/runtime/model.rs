//! Serde helpers the generated models use.

use serde::{Deserialize, Deserializer};

/// Deserialises an optional, nullable member as `Some(None)` for `null` and `Some(Some(v))` for a
/// value; an absent member stays `None` through `#[serde(default)]`.
pub(crate) fn nullable<'de, D, T>(d: D) -> Result<Option<Option<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(d).map(Some)
}

/// Implements `Deserialize` for a union whose branches carry a distinct string constant in one
/// member: the constant selects the branch, so overlapping shapes never decode as the wrong one.
macro_rules! discriminated {
    ($name:ident, $property:literal, $($value:literal => $variant:ident),+ $(,)?) => {
        impl<'de> serde::Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
                use serde::de::Error as _;
                let value = <serde_json::Value as serde::Deserialize>::deserialize(d)?;
                match value.get($property).and_then(serde_json::Value::as_str) {
                    $(Some($value) => serde_json::from_value(value).map(Self::$variant).map_err(D::Error::custom),)+
                    _ => Err(D::Error::custom("unknown discriminator")),
                }
            }
        }
    };
}
pub(crate) use discriminated;
