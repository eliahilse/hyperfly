#![cfg(all(feature = "derive", feature = "serde_json"))]
//! The derive against serde: the same JSON, the same values, and the schema the mapping promises.

use hyperfly_core::typed::{Bytes, Typed, TypedCodec};
use hyperfly_core::{Field, Limits, Node};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Number, Value};
use std::collections::{BTreeMap, HashMap};
use std::fmt::Debug;
use std::ops::Range;

fn codec<T: Typed>() -> TypedCodec<T> {
    TypedCodec::new(Limits::default()).unwrap()
}

/// `json` read by serde, sent through the codec, and both compared.
fn through<T>(json: &str) -> T
where
    T: Typed + Serialize + for<'de> Deserialize<'de> + PartialEq + Debug,
{
    let value: T = serde_json::from_str(json).unwrap();
    let codec = codec::<T>();
    let back = codec.decode(&codec.encode(&value).unwrap()).unwrap();
    assert_eq!(back, value, "{json}");
    assert_eq!(
        serde_json::to_string(&back).unwrap(),
        serde_json::to_string(&value).unwrap()
    );
    back
}

#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
#[serde(rename_all = "camelCase")]
struct Everything {
    page_index: u64,
    small: u8,
    negative: i32,
    wide: i64,
    ratio: f64,
    single: f32,
    r#type: String,
    #[serde(rename = "ID")]
    id: Box<str>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    missing: Option<String>,
    nullable: Option<u32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    list: Vec<Inner>,
    #[serde(default)]
    always: bool,
    pair: Option<[i64; 2]>,
    range: Option<Range<usize>>,
    boxed: Option<Box<Vec<Option<bool>>>>,
    by_name: BTreeMap<String, Inner>,
    by_number: HashMap<i32, f64>,
    number: Number,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    any: Option<Box<Value>>,
    object: Map<String, Value>,
}

#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone, Default)]
struct Inner {
    x: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    y: Option<f64>,
}

#[test]
fn every_field_type_survives() {
    let value = through::<Everything>(
        r#"{"pageIndex":3,"small":255,"negative":-7,"wide":-9007199254740991,"ratio":0.1,
        "single":1.5,"type":"t","ID":"t","missing":"m","nullable":null,"list":[{"x":1},{"x":2,"y":3}],
        "always":true,"pair":[-1,2],"range":{"start":1,"end":9},"boxed":[null,true],
        "by_name":{"a":{"x":0}},"byName":{"a":{"x":0},"":{"x":5,"y":6}},"byNumber":{"-12":0.5,"0":1},
        "number":12,"any":[1,"t",{"k":null}],"object":{"z":1.5,"a":[]}}"#,
    );
    assert_eq!(value.number, Number::from(12));
    through::<Everything>(
        r#"{"pageIndex":0,"small":0,"negative":0,"wide":0,"ratio":0,"single":0,"type":"","ID":"",
        "byName":{},"byNumber":{},"number":-0.25,"object":{}}"#,
    );
}
