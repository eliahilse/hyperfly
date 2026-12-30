#![cfg(all(feature = "derive", feature = "serde_json"))]
//! The corners where a type could quietly mean something else than it means to serde.

mod typed;

use hyperfly_core::typed::{hash, same, walk, Event, Typed, TypedCodec};
use hyperfly_core::{ErrorCode, Limits, Node};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fmt::Debug;
use typed::round_trip;

/// Reads the JSON with serde, sends the value, and compares it with what serde read.
fn like_serde<T>(input: Value) -> T
where
    T: Typed + Serialize + for<'de> Deserialize<'de> + PartialEq + Debug,
{
    let value: T = serde_json::from_value(input).unwrap();
    assert_eq!(round_trip(&value), value);
    value
}

#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
struct Tree(Vec<Tree>);

#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
#[serde(transparent)]
struct Names {
    map: BTreeMap<String, Names>,
}

/// Travels as a list of itself.
#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone, Default)]
#[serde(from = "Vec<Converted>", into = "Vec<Converted>")]
struct Converted {
    parts: Vec<Converted>,
}

impl From<Vec<Converted>> for Converted {
    fn from(parts: Vec<Converted>) -> Self {
        Converted { parts }
    }
}

impl From<Converted> for Vec<Converted> {
    fn from(value: Converted) -> Self {
        value.parts
    }
}

/// A newtype and the struct inside it lead to each other.
#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
struct Handle(Item);

#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
struct Item {
    n: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    next: Option<Box<Handle>>,
}

#[test]
fn a_type_that_contains_itself_needs_no_struct_around_it() {
    like_serde::<Tree>(json!([[], [[], []]]));
    like_serde::<Names>(json!({"a": {"b": {}}, "c": {}}));
    like_serde::<Converted>(json!([[], [[]]]));
    like_serde::<Handle>(json!({"n": 1, "next": {"n": 2}}));
    like_serde::<Vec<Handle>>(json!([{"n": 1, "next": {"n": 2}}, {"n": 3}]));
    let definitions = |node: Node| match node {
        Node::Defs { defs, .. } => defs.into_iter().map(|def| def.name).collect::<Vec<_>>(),
        _ => Vec::new(),
    };
    assert_eq!(definitions(TypedCodec::<Tree>::schema()), ["Tree"]);
    // The newtype is the struct it holds, so there is one definition for both.
    assert_eq!(definitions(TypedCodec::<Handle>::schema()), ["Item"]);
}

/// Any JSON, held as text.
#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone, Default)]
#[serde(from = "Value", into = "Value")]
struct Text(String);

impl From<Value> for Text {
    fn from(value: Value) -> Self {
        Text(value.to_string())
    }
}

impl From<Text> for Value {
    fn from(text: Text) -> Self {
        serde_json::from_str(&text.0).unwrap()
    }
}

#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
struct Nulls {
    plain: Text,
    maybe: Option<Text>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    left_out: Option<Text>,
    list: Vec<Option<Text>>,
}

#[test]
fn a_converted_type_keeps_the_nulls_of_the_type_it_travels_as() {
    let value = like_serde::<Nulls>(json!({
        "plain": null, "maybe": null, "left_out": null, "list": [null, 1]
    }));
    assert_eq!(value.plain, Text("null".into()));
    assert_eq!((value.maybe, value.left_out), (None, None));
    assert_eq!(value.list, [None, Some(Text("1".into()))]);
    like_serde::<Nulls>(json!({"plain": [1], "maybe": "a", "left_out": {"b": null}, "list": []}));
    // `None` is written as the null of `json`, so the field is there.
    let codec = TypedCodec::<Nulls>::new(Limits::default()).unwrap();
    let value = Nulls {
        plain: Text("1".into()),
        maybe: None,
        left_out: None,
        list: vec![None],
    };
    let body = codec.encode_body(&value).unwrap();
    assert_eq!(body[..2], [0b01, 3], "present, then the integer of `plain`");
    assert_eq!(codec.decode_body(&body).unwrap(), value);
}

fn noted() -> Noted {
    Noted {
        value: Some(1.0),
        note: "from the default".into(),
    }
}

/// One value in JSON, with a note that serde neither reads nor writes.
#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
#[serde(transparent)]
struct Noted {
    value: Option<f64>,
    #[serde(skip)]
    note: String,
}

#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
struct WithNote {
    #[serde(default = "noted")]
    noted: Noted,
}

#[test]
fn a_skipped_field_does_not_keep_the_value_of_a_default() {
    for input in [json!({"noted": 2.0}), json!({"noted": null}), json!({})] {
        let value: WithNote = serde_json::from_value(input.clone()).unwrap();
        let expected = if input == json!({}) {
            "from the default"
        } else {
            ""
        };
        assert_eq!(value.noted.note, expected);
        let codec = TypedCodec::<WithNote>::new(Limits::default()).unwrap();
        let value = codec.encode_body(&value).unwrap();
        // The field is always written, so only the note can tell the three apart.
        assert_eq!(codec.decode_body(&value).unwrap().noted.note, "");
    }
    // Absent, both the value and the note are those of the default.
    let codec = TypedCodec::<WithNote>::new(Limits::default()).unwrap();
    assert_eq!(codec.decode_body(&[0; 6]).unwrap().noted, noted());
}

/// A number that travels as text.
#[derive(Typed, Clone)]
struct Digits(String);

impl From<u8> for Digits {
    fn from(value: u8) -> Self {
        Digits(value.to_string())
    }
}

impl TryFrom<Digits> for u8 {
    type Error = std::num::ParseIntError;
    fn try_from(digits: Digits) -> Result<u8, Self::Error> {
        digits.0.parse()
    }
}

/// Leaves out 7 and keeps `None`, which reads the same as a missing field.
fn is_seven(value: &Option<u8>) -> bool {
    *value == Some(7)
}

#[derive(Typed, Debug, PartialEq, Clone)]
struct Sent {
    #[serde(default, skip_serializing_if = "is_seven")]
    #[hyperfly(via = "Digits")]
    converted: Option<u8>,
    #[serde(default, skip_serializing_if = "is_seven")]
    plain: Option<u8>,
    #[hyperfly(via = "Digits")]
    nullable: Option<u8>,
}

#[test]
fn walkers_see_what_the_encoder_writes() {
    let codec = TypedCodec::<Sent>::new(Limits::default()).unwrap();
    let choices = [None, Some(1), Some(7)];
    let mut values = Vec::new();
    for converted in choices {
        for plain in choices {
            for nullable in choices {
                values.push(Sent {
                    converted,
                    plain,
                    nullable,
                });
            }
        }
    }
    for left in &values {
        let body = codec.encode_body(left).unwrap();
        // The three presence bits lead the body; a walk must report the same fields.
        let mut fields = Vec::new();
        walk(left, &mut |event| {
            if let Event::Field(number) = event {
                fields.push(number);
            }
        });
        let present: Vec<_> = (0..3).filter(|bit| body[0] >> bit & 1 == 1).collect();
        assert_eq!(fields, present, "{left:?}");
        for right in &values {
            let equal = body == codec.encode_body(right).unwrap();
            assert_eq!(same(left, right), equal, "{left:?} {right:?}");
            assert_eq!(hash(left) == hash(right), equal, "{left:?} {right:?}");
        }
    }
}

#[test]
fn a_bytes_length_is_compared_before_it_is_narrowed() {
    use hyperfly_core::typed::Bytes;
    let mut limits = Limits::default();
    limits.max_byte_length = 1 << 32;
    limits.max_total_bytes = u64::MAX;
    limits.max_byte_amplification = u64::MAX;
    let codec = TypedCodec::<Bytes>::with_fingerprint([0; 16], limits);
    let code = |body: &[u8]| codec.decode_body(body).unwrap_err().code();
    // 2^33 is over the limit; 2^32 is not, and the bytes are missing.
    assert_eq!(
        code(&[0x80, 0x80, 0x80, 0x80, 0x20, 0, 0, 0, 0]),
        ErrorCode::Limit
    );
    assert_eq!(
        code(&[0x80, 0x80, 0x80, 0x80, 0x10, 0, 0, 0, 0]),
        ErrorCode::Truncated
    );
}

fn is_hundred(value: &f64) -> bool {
    *value == 100.0
}

/// Fields that the predicate leaves out and that have no default.
#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
struct Lost {
    #[serde(skip_serializing_if = "is_hundred")]
    scale: f64,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    list: Vec<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    option: Option<u8>,
}

#[test]
fn a_field_without_a_default_is_not_read_when_it_is_missing() {
    let full = Lost {
        scale: 1.0,
        list: vec![1],
        option: None,
    };
    assert_eq!(round_trip(&full), full);

    let limits = Limits::default();
    let codec = TypedCodec::<Lost>::new(limits.clone()).unwrap();
    let dynamic = typed::dynamic::<Lost>(&limits);
    let scale = Lost {
        scale: 100.0,
        ..full.clone()
    };
    let list = Lost {
        list: vec![],
        ..full
    };
    for value in [scale, list] {
        // It is written without the field, and serde does not read what it wrote itself.
        let written = serde_json::to_value(&value).unwrap();
        assert!(serde_json::from_value::<Lost>(written.clone()).is_err());
        let body = codec.encode_body(&value).unwrap();
        let error = codec.decode_body(&body).unwrap_err();
        assert_eq!(error.code(), ErrorCode::Required);
        assert!(error.message().contains("serde(default)"), "{error}");
        // That is up to the type: the body is a valid one of the schema.
        let through = dynamic.decode_body(&body).unwrap();
        assert!(typed::equal(&typed::json(&through), &written));
    }
}

#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone, Default)]
struct Left {
    #[hyperfly(skip)]
    #[serde(default)]
    shared: Option<String>,
    left: u8,
}

#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone, Default)]
struct Right {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    shared: Option<String>,
    right: u8,
}

#[test]
fn a_name_goes_to_the_flattened_struct_that_sends_it() {
    #[derive(Typed, Serialize, Debug, PartialEq, Clone)]
    struct LeftFirst {
        #[serde(flatten)]
        left: Left,
        #[serde(flatten)]
        right: Right,
    }
    #[derive(Typed, Serialize, Debug, PartialEq, Clone)]
    struct RightFirst {
        #[serde(flatten)]
        right: Right,
        #[serde(flatten)]
        left: Left,
    }
    let left = Left {
        shared: Some("stays".into()),
        left: 1,
    };
    let right = Right {
        shared: Some("travels".into()),
        right: 2,
    };
    fn names<T: Typed>() -> Vec<String> {
        match TypedCodec::<T>::schema() {
            Node::Struct(fields) => fields.into_iter().map(|field| field.name).collect(),
            other => panic!("{other:?}"),
        }
    }
    fn send<T: Typed>(value: &T) -> T {
        let codec = TypedCodec::<T>::new(Limits::default()).unwrap();
        codec.decode(&codec.encode(value).unwrap()).unwrap()
    }
    assert_eq!(names::<LeftFirst>(), ["left", "shared", "right"]);
    assert_eq!(names::<RightFirst>(), ["shared", "right", "left"]);
    let read = send(&LeftFirst {
        left: left.clone(),
        right: right.clone(),
    });
    assert_eq!(
        (read.left.shared, read.right.shared),
        (None, right.shared.clone())
    );
    let read = send(&RightFirst {
        right: right.clone(),
        left,
    });
    assert_eq!((read.left.shared, read.right.shared), (None, right.shared));
}
