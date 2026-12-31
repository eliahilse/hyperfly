//! What the tests of typed values share.
#![allow(dead_code)]

use hyperfly_core::typed::{hash, same, Encode, Typed, TypedCodec};
use hyperfly_core::{Codec, CompileOptions, Limits, Plan, Value};
use serde_json::Value as Json;

/// The codec of `T` that goes through [`Value`], compiled from the schema `T` gives.
pub fn dynamic<T: Encode>(limits: &Limits) -> Codec {
    let options = CompileOptions::new()
        .with_plan(Plan::Pooled)
        .with_limits(limits.clone());
    Codec::compile(TypedCodec::<T>::schema(), options).unwrap()
}

/// `value` as JSON.
pub fn json(value: &Value) -> Json {
    match value {
        Value::Null => Json::Null,
        Value::Bool(value) => Json::Bool(*value),
        Value::Int(value) => (*value).into(),
        Value::Float(value) => (*value).into(),
        Value::Str(value) => value.as_str().into(),
        Value::Bytes(value) => value.as_slice().into(),
        Value::Array(items) => items.iter().map(json).collect(),
        Value::Object(entries) => entries
            .iter()
            .map(|(key, value)| (key.clone(), json(value)))
            .collect(),
    }
}

/// Whether two JSON values are equal when `1.0` and `1` are one number.
pub fn equal(left: &Json, right: &Json) -> bool {
    match (left, right) {
        (Json::Number(left), Json::Number(right)) => left.as_f64() == right.as_f64(),
        (Json::Array(left), Json::Array(right)) => {
            left.len() == right.len() && left.iter().zip(right).all(|(l, r)| equal(l, r))
        }
        (Json::Object(left), Json::Object(right)) => {
            left.len() == right.len()
                && left
                    .iter()
                    .all(|(key, l)| right.get(key).is_some_and(|r| equal(l, r)))
        }
        (left, right) => left == right,
    }
}

/// Sends `value` through the codec and back, and holds the bytes against the codec that goes
/// through [`Value`]: it must read the same JSON from them that serde writes for `value`, and
/// write the same bytes again.
pub fn round_trip<T: Typed + serde::Serialize>(value: &T) -> T {
    let limits = Limits::default();
    let codec = TypedCodec::<T>::new(limits.clone()).unwrap();
    let dynamic = dynamic::<T>(&limits);
    let bytes = codec.encode(value).unwrap();
    let through = dynamic.decode(&bytes).unwrap();
    let written = serde_json::to_value(value).unwrap();
    assert!(
        equal(&json(&through), &written),
        "typed wrote {}\nserde wrote {written}",
        json(&through)
    );
    assert_eq!(dynamic.encode(&through).unwrap(), bytes);
    let back = codec.decode(&bytes).unwrap();
    assert!(same(value, &back));
    assert_eq!(hash(value), hash(&back));
    back
}
