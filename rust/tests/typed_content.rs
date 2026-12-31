#![cfg(all(feature = "derive", feature = "serde_json"))]
//! Enums with `tag` and `content`, against serde.

mod typed;

use hyperfly_core::typed::{walk, Event, Typed, TypedCodec};
use hyperfly_core::{ErrorCode, Field, Limits, Named, Node};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use typed::round_trip;

/// Reads the JSON with serde, sends the value, and holds it against the JSON again.
fn through<T>(input: Value)
where
    T: Typed + Serialize + for<'de> Deserialize<'de> + PartialEq + std::fmt::Debug,
{
    let value: T = serde_json::from_value(input.clone()).unwrap();
    assert_eq!(round_trip(&value), value);
    assert_eq!(serde_json::to_value(&value).unwrap(), input);
}

fn field(name: &str, ty: Node, optional: bool, nullable: bool) -> Field {
    Field {
        name: name.into(),
        ty,
        optional,
        nullable,
    }
}

#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone, Default)]
struct Point {
    x: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    y: Option<f64>,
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

mod as_text {
    pub fn serialize<S: serde::Serializer>(value: &u8, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&value.to_string())
    }
    pub fn deserialize<'de, D: serde::Deserializer<'de>>(reader: D) -> Result<u8, D::Error> {
        let text = <String as serde::Deserialize>::deserialize(reader)?;
        text.parse().map_err(serde::de::Error::custom)
    }
}

#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
#[serde(
    tag = "kind",
    content = "value",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
enum Change {
    LumMod(f64),
    Name(Option<String>),
    Point(Point),
    Points(Vec<Point>),
    Any(Value),
    MaybeAny(Option<Value>),
    Pair(f64, f64),
    Places(Point, Point, Point),
    Styled {
        // The name of the tag is free below `value`.
        kind: u8,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        font_name: Option<String>,
        #[serde(with = "as_text")]
        #[hyperfly(via = "Text")]
        byte: u8,
        #[serde(flatten)]
        point: Point,
    },
    Nothing {},
    Group {
        changes: Vec<Change>,
    },
    Inner(Box<Change>),
    #[serde(rename = "gray")]
    Unit,
}

#[test]
fn every_kind_of_variant_is_the_json_of_serde() {
    for input in [
        json!({"kind": "lumMod", "value": 0.5}),
        json!({"kind": "name", "value": "n"}),
        json!({"kind": "name", "value": null}),
        json!({"kind": "point", "value": {"x": 1.5}}),
        json!({"kind": "points", "value": [{"x": 1.5}, {"x": 2.5, "y": 3.5}]}),
        json!({"kind": "any", "value": null}),
        json!({"kind": "any", "value": {"a": [1]}}),
        json!({"kind": "maybeAny", "value": null}),
        json!({"kind": "maybeAny", "value": "a"}),
        json!({"kind": "pair", "value": [1.5, 2.5]}),
        json!({"kind": "places", "value": [{"x": 1.5}, {"x": 2.5, "y": 0.5}, {"x": 3.5}]}),
        json!({"kind": "styled", "value": {"kind": 1, "byte": "7", "x": 1.5}}),
        json!({"kind": "styled", "value": {
            "kind": 1, "fontName": "f", "byte": "255", "x": 1.5, "y": 2.5
        }}),
        json!({"kind": "nothing", "value": {}}),
        json!({"kind": "gray"}),
        json!({"kind": "inner", "value": {"kind": "gray"}}),
        json!({"kind": "group", "value": {"changes": [
            {"kind": "gray"},
            {"kind": "pair", "value": [0.5, 1.5]},
            {"kind": "group", "value": {"changes": []}},
        ]}}),
    ] {
        through::<Change>(input.clone());
        through::<Vec<Change>>(json!([input, {"kind": "gray"}]));
    }
}

#[test]
fn a_variant_is_a_struct_of_one_field() {
    #[derive(Typed)]
    #[serde(tag = "kind", content = "value")]
    #[allow(dead_code)]
    enum Transform {
        Tint(f64),
        Name(Option<String>),
        Pair(bool, bool),
        Both { a: bool },
        Gray,
    }
    let variant = |name: &str, fields: Vec<Field>| Named {
        name: name.into(),
        ty: Node::Struct(fields),
    };
    let pair = Node::Array {
        element: Box::new(Node::Bool),
        length: Some(2),
    };
    let both = Node::Struct(vec![field("a", Node::Bool, false, false)]);
    let expected = Node::Union {
        tag: "kind".into(),
        variants: vec![
            variant("Tint", vec![field("value", Node::Float64, false, false)]),
            variant("Name", vec![field("value", Node::Str, true, true)]),
            variant("Pair", vec![field("value", pair, false, false)]),
            variant("Both", vec![field("value", both, false, false)]),
            variant("Gray", vec![]),
        ],
    };
    assert_eq!(TypedCodec::<Transform>::schema(), expected);
    // The index of the variant and the number, or the index alone.
    let codec = TypedCodec::<Transform>::new(Limits::default()).unwrap();
    let mut body = vec![0];
    body.extend(0.5f64.to_le_bytes());
    body.extend([0; 4]);
    assert_eq!(codec.encode_body(&Transform::Tint(0.5)).unwrap(), body);
    let body = codec.encode_body(&Transform::Gray).unwrap();
    assert_eq!(body, [4, 0, 0, 0, 0]);
    // A name that a peer leaves out is `None`, as it is for serde.
    assert!(matches!(
        codec.decode_body(&[1, 0, 0, 0, 0, 0, 0]),
        Ok(Transform::Name(None))
    ));
    let error = codec.decode_body(&[0, 0, 0, 0, 0]).err().unwrap();
    assert_eq!(error.code(), ErrorCode::Truncated);
}

#[test]
fn walkers_go_below_the_content() {
    let value = Change::Styled {
        kind: 1,
        font_name: None,
        byte: 7,
        point: Point { x: 2.0, y: None },
    };
    let mut events = Vec::new();
    walk(&value, &mut |event| events.push(format!("{event:?}")));
    let expected = [
        Event::Variant(8),
        Event::Struct,
        Event::Field(0),
        Event::Struct,
        Event::Field(0),
        Event::Unsigned(1),
        Event::Field(2),
        Event::Str("7"),
        Event::Field(3),
        Event::Float(2.0),
        Event::Close,
        Event::Close,
    ];
    let expected: Vec<_> = expected.iter().map(|event| format!("{event:?}")).collect();
    assert_eq!(events, expected);
}

#[test]
fn depth_counts_the_struct_around_the_content() {
    // The union is at depth 0, the vector in it at 1 and its points at 2, their numbers at 3.
    let value = Change::Points(vec![Point { x: 1.0, y: None }]);
    let codec = |depth| {
        let mut limits = Limits::default();
        limits.max_depth = depth;
        let dynamic = typed::dynamic::<Change>(&limits);
        (TypedCodec::<Change>::new(limits).unwrap(), dynamic)
    };
    let (full, _) = codec(8);
    let body = full.encode_body(&value).unwrap();
    for depth in 0..8 {
        let (typed, dynamic) = codec(depth);
        let expected = dynamic.decode_body(&body).map(drop).map_err(|e| e.code());
        let read = typed.decode_body(&body).map(drop).map_err(|e| e.code());
        assert_eq!(read, expected, "depth {depth}");
        let written = typed.encode_body(&value).map(drop).map_err(|e| e.code());
        assert_eq!(written, expected, "depth {depth}");
    }
}
