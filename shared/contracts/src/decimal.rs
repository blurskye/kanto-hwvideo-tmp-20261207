//! Decode floats buffered by internally tagged wire contracts. With serde_json's
//! arbitrary_precision feature, those decimals are preserved as Numbers before
//! Serde knows the target type.
use serde::{de, Deserialize, Deserializer};
use serde_json::Number;

fn finite<E: de::Error>(number: Number) -> Result<f64, E> {
    number
        .as_f64()
        .ok_or_else(|| E::custom("expected a finite number"))
}

pub(crate) fn required<'de, D: Deserializer<'de>>(de: D) -> Result<f64, D::Error> {
    finite(Number::deserialize(de)?)
}

pub(crate) fn optional<'de, D: Deserializer<'de>>(de: D) -> Result<Option<f64>, D::Error> {
    Option::<Number>::deserialize(de)?.map(finite).transpose()
}

pub(crate) fn list<'de, D: Deserializer<'de>>(de: D) -> Result<Vec<f64>, D::Error> {
    Vec::<Number>::deserialize(de)?
        .into_iter()
        .map(finite)
        .collect()
}
