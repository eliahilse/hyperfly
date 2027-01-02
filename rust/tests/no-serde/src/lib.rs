//! Types with the attributes of serde in a crate that does not have serde: messages, values without
//! a type and the way back, and JSON text.
#![cfg(test)]

use hyperfly_core::json::{from_str, to_string, ReadJson, WriteJson};
use hyperfly_core::typed::{from_value, to_value, Typed, TypedCodec};
use hyperfly_core::{ErrorCode, Limits, Value};
use std::collections::BTreeMap;

#[derive(Typed, WriteJson, ReadJson, Debug, PartialEq, Clone)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Page {
    page_number: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    title: Option<String>,
    #[serde(default)]
    blocks: Vec<Block>,
    #[serde(flatten)]
    size: Size,
    marks: BTreeMap<String, Option<bool>>,
}

#[derive(Typed, WriteJson, ReadJson, Debug, PartialEq, Clone)]
struct Size {
    width: f64,
    height: f32,
}

#[derive(Typed, WriteJson, ReadJson, Debug, PartialEq, Clone)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
enum Block {
    Text(Text),
    PageBreak,
    Table { rows: Vec<Vec<Block>> },
}

#[derive(Typed, WriteJson, ReadJson, Debug, PartialEq, Clone)]
struct Text {
    text: String,
    label: Label,
    id: Id,
}

/// As serde writes an enum without attributes.
#[derive(Typed, WriteJson, ReadJson, Debug, PartialEq, Clone)]
#[serde(rename_all = "camelCase")]
#[hyperfly(tag = "type", content = "value")]
enum Label {
    None,
    Named(String),
}

#[derive(Typed, WriteJson, ReadJson, Debug, PartialEq, Clone)]
#[serde(untagged)]
enum Id {
    Number(i64),
    Name(String),
}

fn object<const N: usize>(entries: [(&str, Value); N]) -> Value {
    Value::Object(entries.map(|(name, value)| (name.to_owned(), value)).into())
}

fn text(value: &str) -> Value {
    Value::Str(value.to_owned())
}

fn page() -> (Value, Page) {
    let block = object([
        ("kind", text("text")),
        ("text", text("a")),
        ("label", object([("named", text("b"))])),
        ("id", Value::Int(7)),
    ]);
    let row = Value::Array(vec![object([("kind", text("pageBreak"))]), block]);
    let value = object([
        ("pageNumber", Value::Int(3)),
        (
            "blocks",
            Value::Array(vec![object([
                ("kind", text("table")),
                ("rows", Value::Array(vec![row])),
            ])]),
        ),
        ("width", Value::Float(-0.0)),
        ("height", Value::Float(1.5)),
        (
            "marks",
            object([("a", Value::Null), ("b", Value::Bool(true))]),
        ),
    ]);
    let text = Text {
        text: "a".into(),
        label: Label::Named("b".into()),
        id: Id::Number(7),
    };
    let page = Page {
        page_number: 3,
        title: None,
        blocks: vec![Block::Table {
            rows: vec![vec![Block::PageBreak, Block::Text(text)]],
        }],
        size: Size {
            width: -0.0,
            height: 1.5,
        },
        marks: BTreeMap::from([("a".into(), None), ("b".into(), Some(true))]),
    };
    (value, page)
}

#[test]
fn a_value_becomes_the_type_and_the_type_the_value() {
    let (value, page) = page();
    let read: Page = from_value(&value).unwrap();
    assert_eq!(read, page);
    assert!(read.size.width.is_sign_negative());
    assert_eq!(to_value::<Value>(&page).unwrap(), value);
}

#[test]
fn messages_need_no_serde_either() {
    let (_, page) = page();
    let codec = TypedCodec::<Page>::new(Limits::default()).unwrap();
    let bytes = codec.encode(&page).unwrap();
    assert_eq!(codec.decode(&bytes).unwrap(), page);
}

/// Fields that hold any JSON.
#[derive(Typed, WriteJson, ReadJson, Debug, PartialEq, Clone)]
struct Note {
    any: Value,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    more: Vec<Value>,
}

#[test]
fn free_json_needs_no_serde_either() {
    let any = object([
        ("z", Value::Array(vec![Value::Null, Value::Float(5.0)])),
        ("a", text("b")),
    ]);
    let value = object([("any", any), ("more", Value::Array(vec![Value::Int(1)]))]);
    let note: Note = from_value(&value).unwrap();
    assert_eq!(to_value::<Value>(&note).unwrap(), value);
    let codec = TypedCodec::<Note>::new(Limits::default()).unwrap();
    let read = codec.decode(&codec.encode(&note).unwrap()).unwrap();
    // A message has no 5.0 in free JSON.
    let items = Value::Array(vec![Value::Null, Value::Int(5)]);
    assert_eq!(read.any, object([("z", items), ("a", text("b"))]));
    assert_eq!(read.more, note.more);
}

#[test]
fn an_error_names_the_place() {
    let (value, _) = page();
    let refuse = |path: &[usize], with: Value, code: ErrorCode, place: &str| {
        let mut value = value.clone();
        let mut at = &mut value;
        for step in path {
            at = match at {
                Value::Array(items) => &mut items[*step],
                Value::Object(entries) => &mut entries[*step].1,
                _ => panic!("no such place"),
            };
        }
        *at = with;
        let error = from_value::<Page>(&value).unwrap_err();
        assert_eq!(error.code(), code);
        let message = error.message();
        assert_eq!(message.split(": ").next(), Some(place), "{message}");
    };
    let rows = [1, 0, 1, 0, 1];
    refuse(&[0], text("3"), ErrorCode::Type, "$.pageNumber");
    refuse(&[0], Value::Int(-1), ErrorCode::Range, "$.pageNumber");
    refuse(
        &[1, 0, 0],
        text("image"),
        ErrorCode::Unknown,
        "$.blocks[0].kind",
    );
    let label = [&rows[..], &[2, 0]].concat();
    let place = "$.blocks[0].rows[0][1].label.named";
    refuse(&label, Value::Null, ErrorCode::Type, place);
    let id = [&rows[..], &[3]].concat();
    let place = "$.blocks[0].rows[0][1].id";
    refuse(&id, Value::Bool(true), ErrorCode::Type, place);
    refuse(&[4, 1], Value::Int(1), ErrorCode::Type, r#"$.marks["b"]"#);
}

#[test]
fn a_name_that_is_there_twice_is_refused() {
    let (value, _) = page();
    let twice = |at: &[usize], name: &str, place: &str| {
        let mut value = value.clone();
        let mut inner = &mut value;
        for step in at {
            inner = match inner {
                Value::Array(items) => &mut items[*step],
                Value::Object(entries) => &mut entries[*step].1,
                _ => panic!("no such place"),
            };
        }
        let Value::Object(entries) = inner else {
            panic!("no object")
        };
        let entry = entries.iter().find(|(key, _)| key == name).unwrap();
        entries.push(entry.clone());
        let error = from_value::<Page>(&value).unwrap_err();
        assert_eq!(error.code(), ErrorCode::Duplicate, "{error}");
        assert!(error.message().starts_with(place), "{error}");
    };
    twice(&[], "pageNumber", "$.pageNumber: ");
    twice(&[], "width", "$.width: ");
    twice(&[1, 0], "kind", "$.blocks[0].kind: ");
    twice(&[4], "a", r#"$.marks["a"]: "#);
}

#[test]
fn json_text_needs_no_serde_either() {
    let (_, page) = page();
    let text = to_string(&page);
    assert_eq!(
        text,
        concat!(
            r#"{"pageNumber":3,"blocks":[{"kind":"table","rows":[[{"kind":"pageBreak"},"#,
            r#"{"kind":"text","text":"a","label":{"named":"b"},"id":7}]]}],"#,
            r#""width":-0.0,"height":1.5,"marks":{"a":null,"b":true}}"#,
        )
    );
    assert_eq!(from_str::<Page>(&text).unwrap(), page);
    let error = from_str::<Page>(&text.replace("\"id\":7", "\"id\":null")).unwrap_err();
    assert_eq!(error.code(), ErrorCode::Type);
    let words = "$.blocks[0].rows[0][1].id: the value fits no variant at line 1 column 126";
    assert_eq!(error.message(), words);
}
