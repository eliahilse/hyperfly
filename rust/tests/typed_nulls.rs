#![cfg(all(feature = "derive", feature = "serde_json"))]
//! Fields where null and a missing field are not the same: `#[hyperfly(required)]` and
//! `#[hyperfly(keep_null)]`, against the serde code they stand for.

mod typed;

use hyperfly_core::typed::{hash, same, walk, Event, Typed, TypedCodec};
use hyperfly_core::{ErrorCode, Field, Limits, Node};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{json, Value};
use std::fmt::Debug;
use typed::round_trip;

/// Null or a value, and an error when the field is missing.
fn required_option<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    input: D,
) -> Result<Option<T>, D::Error> {
    Option::deserialize(input)
}

/// Null as `Some(None)`; a missing field never gets here.
fn deserialize_override<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    input: D,
) -> Result<Override<T>, D::Error> {
    Option::deserialize(input).map(Some)
}

type Override<T> = Option<Option<T>>;

fn flags<T: Typed>() -> Vec<(String, bool, bool)> {
    let fields = match TypedCodec::<T>::schema() {
        Node::Struct(fields) => fields,
        other => panic!("{other:?}"),
    };
    let flags = |field: Field| (field.name, field.optional, field.nullable);
    fields.into_iter().map(flags).collect()
}

fn flag(name: &str, optional: bool, nullable: bool) -> (String, bool, bool) {
    (name.into(), optional, nullable)
}

/// Reads the JSON with serde and sends the value.
fn through<T>(input: Value) -> T
where
    T: Typed + Serialize + for<'de> Deserialize<'de> + PartialEq + Debug,
{
    let value: T = serde_json::from_value(input).unwrap();
    assert_eq!(round_trip(&value), value);
    value
}

#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone, Copy, Default)]
struct Point {
    x: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    y: Option<f64>,
}

/// An option under another name.
#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
struct Maybe(Option<u8>);

#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
#[serde(rename_all = "camelCase")]
struct Required {
    id: u8,
    #[serde(deserialize_with = "required_option")]
    #[hyperfly(required)]
    raw_block: Option<usize>,
    #[serde(deserialize_with = "required_option")]
    #[hyperfly(required)]
    name: Option<String>,
    #[serde(deserialize_with = "required_option")]
    #[hyperfly(required)]
    point: Option<Point>,
    #[serde(deserialize_with = "required_option")]
    #[hyperfly(required)]
    any: Option<Value>,
    #[hyperfly(required)]
    maybe: Maybe,
    plain: Option<u8>,
}

#[test]
fn a_required_option_is_null_or_a_value() {
    let full = json!({
        "id": 1, "rawBlock": 2, "name": "n", "point": {"x": 1.0}, "any": [1], "maybe": 3, "plain": 4
    });
    through::<Required>(full.clone());
    let null = json!({
        "id": 1, "rawBlock": null, "name": null, "point": null, "any": null, "maybe": null, "plain": null
    });
    let value = through::<Required>(null);
    assert_eq!((value.raw_block, value.name, value.any), (None, None, None));
    let expected = [
        flag("id", false, false),
        flag("rawBlock", false, true),
        flag("name", false, true),
        flag("point", false, true),
        // A `json` has a null of its own.
        flag("any", false, false),
        flag("maybe", false, true),
        flag("plain", true, true),
    ];
    assert_eq!(flags::<Required>(), expected);
    // serde does not read a message without one of them, and the schema has none.
    for name in ["rawBlock", "name", "point", "any"] {
        let mut input = full.clone();
        input.as_object_mut().unwrap().remove(name);
        let error = serde_json::from_value::<Required>(input.clone()).unwrap_err();
        assert!(error.to_string().contains("missing field"), "{error}");
    }
}

#[test]
fn a_required_option_costs_no_presence_bit() {
    #[derive(Typed, Debug, PartialEq)]
    struct One {
        #[hyperfly(required)]
        a: Option<u8>,
    }
    let codec = TypedCodec::<One>::new(Limits::default()).unwrap();
    // The null bitmap, the value, an empty block.
    assert_eq!(
        codec.encode_body(&One { a: Some(7) }).unwrap(),
        [0, 7, 0, 0, 0, 0]
    );
    assert_eq!(
        codec.encode_body(&One { a: None }).unwrap(),
        [1, 0, 0, 0, 0]
    );
    assert_eq!(
        codec.decode_body(&[1, 0, 0, 0, 0]).unwrap(),
        One { a: None }
    );
    let error = codec.decode_body(&[2, 0, 0, 0, 0]).unwrap_err();
    assert_eq!(error.code(), ErrorCode::Bitmap);
}

/// A byte that travels as text.
#[derive(Typed)]
struct Text(String);

impl From<u8> for Text {
    fn from(value: u8) -> Text {
        Text(value.to_string())
    }
}

impl TryFrom<Text> for u8 {
    type Error = std::num::ParseIntError;
    fn try_from(text: Text) -> Result<u8, Self::Error> {
        text.0.parse()
    }
}

#[test]
fn a_required_option_can_be_converted_or_not_finite() {
    #[derive(Typed, Debug, PartialEq, Clone)]
    struct Both {
        #[hyperfly(required, via = "Text")]
        byte: Option<u8>,
        #[hyperfly(required, null_if_not_finite)]
        number: Option<f64>,
    }
    let expected = [flag("byte", false, true), flag("number", false, true)];
    assert_eq!(flags::<Both>(), expected);
    let codec = TypedCodec::<Both>::new(Limits::default()).unwrap();
    let send = |byte, number| {
        let body = codec.encode_body(&Both { byte, number }).unwrap();
        let back = codec.decode_body(&body).unwrap();
        (back.byte, back.number)
    };
    assert_eq!(send(Some(12), Some(0.5)), (Some(12), Some(0.5)));
    assert_eq!(send(None, None), (None, None));
    assert_eq!(send(Some(0), Some(f64::NAN)), (Some(0), None));
}

/// The variant of BetterOffice that needs it, and one that has it in a flattened struct.
#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
#[serde(tag = "type", rename_all = "camelCase")]
enum Source {
    Break {
        kind: u8,
        #[serde(deserialize_with = "required_option")]
        #[hyperfly(required)]
        revision: Option<Point>,
    },
    Story(Story),
    Nested {
        first: Option<u8>,
        #[serde(flatten)]
        story: Story,
    },
}

#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
struct Story {
    #[serde(deserialize_with = "required_option")]
    #[hyperfly(required)]
    part: Option<String>,
    #[serde(
        default,
        deserialize_with = "deserialize_override",
        skip_serializing_if = "Option::is_none"
    )]
    #[hyperfly(keep_null)]
    note: Override<String>,
}

#[test]
fn both_hold_in_variants_and_flattened_structs() {
    for input in [
        json!({"type": "break", "kind": 1, "revision": null}),
        json!({"type": "break", "kind": 1, "revision": {"x": 1.0, "y": 2.0}}),
        json!({"type": "story", "part": null}),
        json!({"type": "story", "part": "p", "note": null}),
        json!({"type": "nested", "first": 1, "part": null, "note": "n"}),
        json!({"type": "nested", "first": null, "part": "p", "note": null}),
        json!({"type": "nested", "first": null, "part": "p"}),
    ] {
        let value = through::<Source>(input.clone());
        assert_eq!(serde_json::to_value(&value).unwrap(), input);
    }
}

/// The options of BetterOffice's projection: absent, null or a value.
#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone, Default)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
struct Overrides {
    #[serde(
        deserialize_with = "deserialize_override",
        skip_serializing_if = "Option::is_none"
    )]
    #[hyperfly(keep_null)]
    font_table: Override<Point>,
    #[serde(
        deserialize_with = "deserialize_override",
        skip_serializing_if = "Option::is_none"
    )]
    #[hyperfly(keep_null)]
    warnings: Override<Vec<String>>,
    #[serde(
        deserialize_with = "deserialize_override",
        skip_serializing_if = "Option::is_none"
    )]
    #[hyperfly(keep_null)]
    any: Option<Option<Value>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[hyperfly(keep_null)]
    maybe: Option<Maybe>,
    #[serde(skip_serializing_if = "Option::is_none")]
    media: Option<u8>,
}

#[test]
fn absent_null_and_a_value_stay_three_things() {
    let expected = [
        flag("fontTable", true, true),
        flag("warnings", true, true),
        flag("any", true, false),
        flag("maybe", true, true),
        // The default of the struct could be a value, so `None` needs a null here.
        flag("media", true, true),
    ];
    assert_eq!(flags::<Overrides>(), expected);

    let absent = through::<Overrides>(json!({}));
    assert_eq!(absent, Overrides::default());
    let input = json!({"fontTable": null, "warnings": null, "any": null});
    let null = through::<Overrides>(input);
    assert_eq!(null.font_table, Some(None));
    assert_eq!(null.warnings, Some(None));
    assert_eq!(null.any, Some(None));
    let full = through::<Overrides>(json!({
        "fontTable": {"x": 1.0}, "warnings": [], "any": {"a": null}, "maybe": 1, "media": 2
    }));
    assert_eq!(full.warnings, Some(Some(vec![])));
    // serde has no code to tell the null of a struct of one option apart; the attribute does.
    let maybe = Overrides {
        maybe: Some(Maybe(None)),
        ..Overrides::default()
    };
    assert_eq!(round_trip(&maybe), maybe);

    let values = [absent, null, full, maybe];
    for (at, left) in values.iter().enumerate() {
        for (number, right) in values.iter().enumerate() {
            assert_eq!(same(left, right), at == number);
            assert_eq!(hash(left) == hash(right), at == number);
        }
    }
}

#[test]
fn walkers_see_a_null_that_is_kept() {
    let value = Overrides {
        warnings: Some(None),
        ..Overrides::default()
    };
    let mut nulls = Vec::new();
    let mut fields = Vec::new();
    walk(&value, &mut |event| match event {
        Event::Field(number) => fields.push(number),
        Event::Null => nulls.push(fields.len()),
        _ => {}
    });
    assert_eq!((fields, nulls), (vec![1], vec![1]));
}

#[test]
fn a_type_with_a_null_of_its_own_can_keep_it() {
    #[derive(Typed, Serialize, Debug, PartialEq, Clone)]
    struct Loose {
        #[serde(skip_serializing_if = "Option::is_none")]
        #[hyperfly(keep_null)]
        any: Option<Value>,
    }
    assert_eq!(flags::<Loose>(), [flag("any", true, false)]);
    for any in [None, Some(Value::Null), Some(json!([null, 1]))] {
        let value = Loose { any };
        assert_eq!(round_trip(&value), value);
    }
}

fn five() -> Override<u8> {
    Some(Some(5))
}

/// A missing field reads as its serde default, and null does not.
#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
struct Defaulted {
    #[serde(
        default = "five",
        deserialize_with = "deserialize_override",
        skip_serializing_if = "Option::is_none"
    )]
    #[hyperfly(keep_null)]
    value: Override<u8>,
}

#[test]
fn a_kept_null_is_not_the_default() {
    for input in [json!({"value": null}), json!({"value": 1})] {
        through::<Defaulted>(input);
    }
    let codec = TypedCodec::<Defaulted>::new(Limits::default()).unwrap();
    // Left out: both bitmaps are empty.
    let read = codec.decode_body(&[0, 0, 0, 0, 0, 0]).unwrap();
    assert_eq!(read, serde_json::from_value(json!({})).unwrap());
    assert_eq!(read.value, five());
    // Null and absent at once is damage.
    let error = codec.decode_body(&[0, 1, 0, 0, 0, 0]).unwrap_err();
    assert_eq!(error.code(), ErrorCode::Bitmap);
}

#[test]
fn a_kept_null_works_for_a_type_parameter() {
    #[derive(Typed, Debug, PartialEq, Clone)]
    struct Change<T> {
        #[hyperfly(keep_null)]
        to: Option<Option<T>>,
        #[hyperfly(required)]
        from: Option<T>,
    }
    let codec = TypedCodec::<Vec<Change<Point>>>::new(Limits::default()).unwrap();
    let point = Point { x: 1.0, y: None };
    let mut changes = Vec::new();
    for to in [None, Some(None), Some(Some(point))] {
        for from in [None, Some(point)] {
            changes.push(Change { to, from });
        }
    }
    let read = codec.decode(&codec.encode(&changes).unwrap()).unwrap();
    assert_eq!(read, changes);
}
