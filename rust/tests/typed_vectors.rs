#![cfg(all(feature = "derive", feature = "serde_json"))]
//! The golden vectors of the pooled plan, for every schema a Rust type can express.

mod typed;

use hyperfly_core::typed::{hash, same, Bytes, Typed, TypedCodec};
use hyperfly_core::Limits;
use serde_json::Value as Json;
use std::collections::BTreeMap;

#[derive(Typed)]
#[serde(tag = "kind")]
enum Run {
    #[serde(rename = "text")]
    Text(Text),
    #[serde(rename = "tab")]
    Tab {
        #[serde(skip_serializing_if = "Option::is_none")]
        width: Option<f64>,
    },
    #[serde(rename = "break")]
    Break,
}

#[derive(Typed)]
struct Text {
    text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    bold: Option<bool>,
}

#[derive(Typed)]
#[serde(tag = "t")]
enum Single {
    #[serde(rename = "a")]
    A(X),
}

#[derive(Typed)]
struct X {
    x: i64,
}

#[derive(Typed)]
struct BytesAndString {
    b: Bytes,
    s: String,
}

#[derive(Typed)]
#[serde(untagged)]
enum Id {
    Number(f64),
    Text(String),
}

#[derive(Typed)]
#[serde(untagged)]
enum Underline {
    Flag(bool),
    Styled {
        #[serde(skip_serializing_if = "Option::is_none")]
        style: Option<String>,
    },
}

#[derive(Typed)]
#[serde(untagged)]
enum WithBytes {
    Bool(bool),
    Number(f64),
    Bytes(Bytes),
    List(Vec<i64>),
    Map(BTreeMap<String, i64>),
}

#[derive(Typed)]
#[serde(untagged)]
enum WithString {
    Bool(bool),
    Number(f64),
    Text(String),
    List(Vec<i64>),
    Map(BTreeMap<String, i64>),
}

#[derive(Typed)]
#[serde(untagged)]
enum NumberOrList {
    Number(f64),
    List(Vec<String>),
}

#[derive(Typed)]
struct StringAndMap {
    s: String,
    m: BTreeMap<String, String>,
}

#[derive(Typed)]
#[allow(non_camel_case_types)]
struct node {
    v: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    next: Option<Box<node>>,
}

#[derive(Typed)]
#[serde(tag = "kind", rename_all = "camelCase")]
#[allow(non_camel_case_types)]
enum block {
    Paragraph { id: Id, runs: Vec<Run> },
    Table { rows: Vec<Vec<Cell>> },
    PageBreak,
}

#[derive(Typed)]
struct Cell {
    blocks: Vec<block>,
}

#[derive(Typed)]
struct AnyField {
    x: Json,
}

#[derive(Typed)]
struct EmptyArray {
    a: [String; 0],
    b: bool,
}

#[derive(Typed)]
struct Optional {
    #[serde(skip_serializing_if = "Option::is_none")]
    #[allow(dead_code)]
    a: Option<bool>,
}

#[derive(Typed)]
struct OptionalNullable {
    #[allow(dead_code)]
    a: Option<bool>,
}

/// Rust has no type for a constant, and a field that is nullable but required reads as one that
/// may be missing as well.
const NO_TYPE: &[&str] = &[
    "no-value-bytes",
    "struct-flags",
    "enum-and-literal-not-pooled",
    "one-of-literals",
    "map-of-constants",
    "map-of-constants-count",
    "null-literal-field",
    "constants-are-not-charged",
];

/// A definition used once is written in place, so these types have the bytes of the vector and
/// another fingerprint.
const OTHER_SCHEMA: &[&str] = &[
    "union-ref-variant",
    "one-of-ref",
    "nullable-ref",
    "ref-depth-is-transparent",
    "json-null-field-through-ref",
];

fn hex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&text[at..at + 2], 16).unwrap())
        .collect()
}

fn limits(row: &Json) -> Limits {
    let mut limits = Limits::default();
    for (name, value) in row["limits"].as_object().into_iter().flatten() {
        let value = value.as_u64().unwrap();
        match name.as_str() {
            "maxDepth" => limits.max_depth = value as u32,
            "maxItems" => limits.max_items = value,
            "maxByteLength" => limits.max_byte_length = value,
            "maxAmplification" => limits.max_amplification = value,
            "maxTotalItems" => limits.max_total_items = value,
            "maxTotalBytes" => limits.max_total_bytes = value,
            "maxByteAmplification" => limits.max_byte_amplification = value,
            other => panic!("unknown limit {other}"),
        }
    }
    limits
}

fn check<T: Typed>(row: &Json) {
    let name = row["name"].as_str().unwrap();
    let limits = limits(row);
    let codec = TypedCodec::<T>::new(limits.clone()).unwrap();
    let dynamic = typed::dynamic::<T>(&limits);
    let body = hex(row["hex"].as_str().unwrap());
    if let Some(code) = row["error"].as_str() {
        let error = codec.decode_body(&body).err().expect(name);
        assert_eq!(error.code().as_str(), code, "{name}");
        assert_eq!(
            dynamic.decode_body(&body).unwrap_err().code().as_str(),
            code,
            "{name}"
        );
        return;
    }
    let value = codec.decode_body(&body).expect(name);
    assert_eq!(codec.encode_body(&value).unwrap(), body, "{name}");
    let through = dynamic.decode_body(&body).unwrap();
    assert_eq!(dynamic.encode_body(&through).unwrap(), body, "{name}");
    let again = codec.decode_body(&body).unwrap();
    assert!(same(&value, &again), "{name}");
    assert_eq!(hash(&value), hash(&again), "{name}");
    if !OTHER_SCHEMA.contains(&name) {
        let fingerprint = hex(row["fingerprint"].as_str().unwrap());
        assert_eq!(codec.fingerprint()[..], fingerprint, "{name}");
    }
}

/// The check for a row, by its schema.
fn check_of(ir: &Json) -> Option<fn(&Json)> {
    macro_rules! types {
        ($($type:ty),* $(,)?) => { [$((schema::<$type>(), check::<$type> as fn(&Json))),*] };
    }
    fn schema<T: Typed>() -> String {
        let mut text = String::new();
        hyperfly_core::serialize_node(&TypedCodec::<T>::schema(), &mut text);
        text
    }
    let checks = types![
        bool, String, f64, i64, Json, Vec<String>, Vec<bool>, [bool; 2], Run, Vec<Run>, Single, BytesAndString, Id,
        Underline, WithBytes, WithString, NumberOrList, BTreeMap<String, f64>, BTreeMap<String, i64>,
        BTreeMap<String, bool>, BTreeMap<String, BTreeMap<String, i64>>, BTreeMap<String, BTreeMap<String, bool>>,
        StringAndMap, Option<X>, node, Vec<block>, AnyField, EmptyArray, Optional, OptionalNullable,
    ];
    let text = serde_json::to_string(&inline(ir.clone())).unwrap();
    let found = checks.into_iter().find(|(schema, _)| *schema == text);
    found.map(|(_, check)| check)
}

/// Writes the definitions of a schema that are used once in place, as a Rust type does.
fn inline(ir: Json) -> Json {
    if ir["kind"] != "defs" {
        return ir;
    }
    let text = ir.to_string();
    let def = &ir["defs"][0];
    let name = def["name"].as_str().unwrap();
    let reference = format!(r#"{{"kind":"ref","name":"{name}"}}"#);
    if text.matches(&reference).count() > 1 {
        return ir;
    }
    let root = ir["root"].to_string();
    serde_json::from_str(&root.replace(&reference, &def["type"].to_string())).unwrap()
}

#[test]
fn every_vector_a_rust_type_can_express() {
    let file = concat!(env!("CARGO_MANIFEST_DIR"), "/../spec/vectors/pooled.json");
    let file = std::fs::read_to_string(file).unwrap();
    let mut reader = serde_json::Deserializer::from_str(&file);
    // Some schemas nest up to the 512 levels an artifact may have.
    reader.disable_recursion_limit();
    let reader = serde_stacker::Deserializer::new(&mut reader);
    let file = <Json as serde::Deserialize>::deserialize(reader).unwrap();
    let mut checked = 0;
    for section in ["valid", "invalidDecode"] {
        for row in file[section].as_array().unwrap() {
            let name = row["name"].as_str().unwrap();
            match check_of(&row["ir"]) {
                Some(check) => {
                    check(row);
                    checked += 1;
                    assert!(!NO_TYPE.contains(&name), "{name} has a type");
                }
                None => assert!(NO_TYPE.contains(&name), "no type for {name}"),
            }
        }
    }
    assert!(checked > 100, "{checked}");
}

#[test]
fn encoding_refuses_what_the_vectors_refuse() {
    fn refused<T: Typed>(value: T, set: impl FnOnce(&mut Limits), code: &str) {
        let mut limits = Limits::default();
        set(&mut limits);
        let codec = TypedCodec::<T>::new(limits).unwrap();
        assert_eq!(codec.encode_body(&value).unwrap_err().code().as_str(), code);
    }
    let map = |keys: &[&str]| -> BTreeMap<String, bool> {
        keys.iter().map(|key| ((*key).to_owned(), true)).collect()
    };
    refused("🚀".to_owned(), |l| l.max_byte_length = 3, "limit");
    refused(map(&["a", "b"]), |l| l.max_total_items = 1, "limit");
    refused(
        vec!["abcd".to_owned(); 3],
        |l| l.max_total_bytes = 8,
        "limit",
    );
    refused(vec!["x".repeat(1000); 200], |_| {}, "limit");
    refused(
        BTreeMap::from([("a".to_owned(), map(&["a"]))]),
        |l| l.max_depth = 1,
        "depth",
    );
    refused(serde_json::json!([[[null]]]), |l| l.max_depth = 2, "depth");
    let list = |v, next| node { v, next };
    let deep = list(0, Some(Box::new(list(0, Some(Box::new(list(0, None)))))));
    refused(deep, |l| l.max_depth = 2, "depth");
    refused(f64::NAN, |_| {}, "float");
    refused(serde_json::json!(1u64 << 60), |_| {}, "type");
    refused(1i64 << 53, |_| {}, "type");
    refused(1u64 << 53, |_| {}, "type");
}
