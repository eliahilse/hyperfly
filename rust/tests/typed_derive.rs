#![cfg(all(feature = "derive", feature = "serde_json"))]
//! The derive against serde: the names, the fields that are left out, the nulls and the values
//! must be those of the JSON the same type gives. `typed::round_trip` does the comparing.

mod typed;

use hyperfly_core::typed::{same, Bytes, Typed, TypedCodec};
use hyperfly_core::{ErrorCode, Field, Limits, Named, Node};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Number, Value};
use std::collections::{BTreeMap, HashMap};
use std::fmt::Debug;
use std::ops::Range;
use typed::round_trip;

fn through<T>(input: Value) -> T
where
    T: Typed + Serialize + for<'de> Deserialize<'de> + PartialEq + Debug,
{
    let value: T = serde_json::from_value(input).unwrap();
    let back = round_trip(&value);
    assert_eq!(back, value);
    back
}

fn schema<T: Typed>() -> Node {
    TypedCodec::<T>::schema()
}

fn field(name: &str, ty: Node, optional: bool, nullable: bool) -> Field {
    Field {
        name: name.into(),
        ty,
        optional,
        nullable,
    }
}

fn code<T: Typed + Debug>(bytes: &[u8]) -> ErrorCode {
    let codec = TypedCodec::<T>::new(Limits::default()).unwrap();
    codec.decode_body(bytes).unwrap_err().code()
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
    #[allow(clippy::box_collection)]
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
fn every_field_type_reads_as_serde_reads_it() {
    let value = through::<Everything>(json!({
        "pageIndex": 3, "small": 255, "negative": -7, "wide": -9007199254740991i64, "ratio": 0.1,
        "single": 1.5, "type": "t", "ID": "t", "missing": "m", "nullable": null,
        "list": [{"x": 1.0}, {"x": 2.0, "y": 3.0}], "always": true, "pair": [-1, 2],
        "range": {"start": 1, "end": 9}, "boxed": [null, true],
        "byName": {"a": {"x": 0.0}, "": {"x": 5.0, "y": 6.0}}, "byNumber": {"-12": 0.5},
        "number": 12, "any": [1, "t", {"k": null}], "object": {"z": 1.5, "a": []}
    }));
    // JSON text has no `12.0`, so an integral number comes back as an integer.
    assert_eq!(value.number, Number::from(12));
    through::<Everything>(json!({
        "pageIndex": 0, "small": 0, "negative": 0, "wide": 0, "ratio": 0.0, "single": 0.0,
        "type": "", "ID": "", "byName": {}, "byNumber": {}, "number": -0.25, "object": {}
    }));
}

#[test]
fn fields_follow_the_serde_attributes() {
    // `Inner` is used twice, so it is a definition; the rest is written in place.
    let Node::Defs { defs, root } = schema::<Everything>() else {
        panic!("a definition")
    };
    assert_eq!(defs.len(), 1);
    let Node::Struct(fields) = *root else {
        panic!("a struct")
    };
    let find = |name: &str| fields.iter().find(|field| field.name == name).unwrap();
    let flags = |name: &str| (find(name).optional, find(name).nullable);
    assert_eq!(flags("pageIndex"), (false, false));
    assert_eq!(flags("missing"), (true, false));
    assert_eq!(flags("nullable"), (true, true));
    assert_eq!(flags("list"), (true, false));
    assert_eq!(flags("always"), (true, false));
    assert_eq!(flags("any"), (true, false));
    let int = |min, max| Node::Int { min, max };
    assert_eq!(find("small").ty, int(Some(0), Some(255)));
    assert_eq!(find("pageIndex").ty, int(Some(0), None));
    assert_eq!(find("negative").ty, int(None, None));
    assert_eq!(find("number").ty, Node::Float64);
    assert_eq!(find("object").ty, Node::Map(Box::new(Node::Json)));
    let inner = Node::Ref("Inner".into());
    assert_eq!(find("byName").ty, Node::Map(Box::new(inner)));
}

macro_rules! rules {
    ($($name:ident = $rule:literal),*) => { $(
        #[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
        #[serde(rename_all = $rule)]
        #[allow(non_snake_case)]
        struct $name {
            first_page_index: u8,
            x: u8,
            r#type: u8,
            _under__score: u8,
        }
        impl $name {
            fn check() {
                round_trip(&$name { first_page_index: 1, x: 2, r#type: 3, _under__score: 4 });
                mod variants {
                    use super::*;
                    #[derive(Typed, Serialize, Debug, PartialEq, Clone)]
                    #[serde(rename_all = $rule)]
                    pub enum Names { A, FirstPage, HTTPServer }
                }
                use variants::Names;
                round_trip(&vec![Names::A, Names::FirstPage, Names::HTTPServer]);
            }
        }
    )* };
}

rules!(
    Lower = "lowercase",
    Upper = "UPPERCASE",
    Pascal = "PascalCase",
    Camel = "camelCase",
    Snake = "snake_case",
    ScreamingSnake = "SCREAMING_SNAKE_CASE",
    Kebab = "kebab-case",
    ScreamingKebab = "SCREAMING-KEBAB-CASE"
);

#[test]
fn every_rename_rule_gives_the_names_serde_gives() {
    Lower::check();
    Upper::check();
    Pascal::check();
    Camel::check();
    Snake::check();
    ScreamingSnake::check();
    Kebab::check();
    ScreamingKebab::check();
}

fn is_zero(value: &f64) -> bool {
    *value == 0.0
}

fn hundred() -> f64 {
    100.0
}

fn is_hundred(value: &f64) -> bool {
    *value == 100.0
}

fn some_word() -> Option<String> {
    Some("word".into())
}

fn none_or_empty(list: &Option<Vec<u8>>) -> bool {
    list.as_ref().is_none_or(|list| list.is_empty())
}

fn starts_with_x(text: &Option<String>) -> bool {
    text.as_ref().is_some_and(|text| text.starts_with('x'))
}

fn full_inner() -> Inner {
    Inner {
        x: 7.0,
        y: Some(8.0),
    }
}

#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
struct Defaults {
    #[serde(default, skip_serializing_if = "is_zero")]
    kerning: f64,
    #[serde(default = "hundred", skip_serializing_if = "is_hundred")]
    scale: f64,
    #[serde(default = "some_word")]
    word: Option<String>,
    #[serde(default, skip_serializing_if = "none_or_empty")]
    features: Option<Vec<u8>>,
    #[serde(default = "some_word", skip_serializing_if = "starts_with_x")]
    odd: Option<String>,
    #[serde(default = "full_inner")]
    inner: Inner,
}

#[test]
fn defaults_fill_what_is_left_out() {
    let base = Defaults {
        kerning: 0.0,
        scale: 100.0,
        word: some_word(),
        features: None,
        odd: some_word(),
        inner: full_inner(),
    };
    assert_eq!(round_trip(&base), base);
    // A null must not read as the default, and a value must not be read into one: the default
    // has a `y` that this value has not.
    let other = Defaults {
        kerning: 1.5,
        scale: 0.0,
        word: None,
        features: Some(vec![1, 2]),
        odd: None,
        inner: Inner { x: 1.0, y: None },
    };
    assert_eq!(round_trip(&other), other);
    // Kept by its predicate, a `None` with a plain default is left out; both read as `None`.
    assert_eq!(schema::<Defaults>(), {
        let inner = Node::Struct(vec![
            field("x", Node::Float64, false, false),
            field("y", Node::Float64, true, false),
        ]);
        let byte = Node::Int {
            min: Some(0),
            max: Some(255),
        };
        let bytes = Node::Array {
            element: Box::new(byte),
            length: None,
        };
        Node::Struct(vec![
            field("kerning", Node::Float64, true, false),
            field("scale", Node::Float64, true, false),
            field("word", Node::Str, true, true),
            field("features", bytes, true, false),
            field("odd", Node::Str, true, true),
            field("inner", inner, true, false),
        ])
    });
    // An empty struct: both bitmaps, then nothing.
    let codec = TypedCodec::<Defaults>::new(Limits::default()).unwrap();
    assert_eq!(codec.decode_body(&[0, 0, 0, 0, 0, 0]).unwrap(), base);
}

#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
struct Options {
    line_height: f64,
    name: Option<String>,
    #[serde(default = "hundred")]
    scale: f64,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            line_height: 1.2,
            name: Some("body".into()),
            scale: 1.0,
        }
    }
}

#[test]
fn a_container_default_gives_every_field_one() {
    let codec = TypedCodec::<Options>::new(Limits::default()).unwrap();
    let empty = codec.decode_body(&[0, 0, 0, 0, 0, 0]).unwrap();
    assert_eq!(empty, serde_json::from_value(json!({})).unwrap());
    let named = Options {
        name: None,
        ..Options::default()
    };
    assert_eq!(round_trip(&named), named);
}

#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
struct Outer {
    first: u8,
    #[serde(flatten)]
    common: Common,
    #[serde(skip_serializing_if = "Option::is_none")]
    opacity: Option<f64>,
    #[serde(flatten, default)]
    more: More,
    last: u8,
}

#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone, Default)]
struct Common {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none", rename = "opacity")]
    hidden_by_outer: Option<f64>,
    #[serde(flatten)]
    nested: Nested,
}

#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone, Default)]
struct Nested {
    #[serde(default = "some_word")]
    word: Option<String>,
}

#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone, Default)]
struct More {
    #[serde(default)]
    extra: bool,
}

#[test]
fn flattened_fields_stand_in_place_and_give_way_to_equal_names() {
    let names = match schema::<Outer>() {
        Node::Struct(fields) => fields
            .into_iter()
            .map(|field| field.name)
            .collect::<Vec<_>>(),
        other => panic!("{other:?}"),
    };
    assert_eq!(names, ["first", "id", "word", "opacity", "extra", "last"]);
    // The name `opacity` belongs to `Outer`, wherever the field stands, as in serde.
    let value: Outer = serde_json::from_value(json!({
        "first": 1, "id": "a", "opacity": 0.5, "word": null, "extra": true, "last": 2
    }))
    .unwrap();
    assert_eq!(value.common.hidden_by_outer, None);
    let codec = TypedCodec::<Outer>::new(Limits::default()).unwrap();
    let back = codec.decode(&codec.encode(&value).unwrap()).unwrap();
    assert_eq!(back, value);
    let absent: Outer = serde_json::from_value(json!({"first": 1, "last": 2})).unwrap();
    assert_eq!(absent.common.nested.word, some_word());
    let back = codec.decode(&codec.encode(&absent).unwrap()).unwrap();
    assert_eq!(back, absent);
}

/// Contains itself, so that a schema that mentions it needs a definition of it.
#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone, Default)]
struct Chain {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    next: Option<Box<Chain>>,
    n: u8,
}

#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone, Default)]
struct Deepest {
    #[serde(default)]
    hidden: Chain,
    #[serde(default)]
    middle: Chain,
    depth: u8,
}

#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone, Default)]
struct Middle {
    #[serde(default)]
    hidden: Chain,
    /// Has the name of a field of `Deepest`, which is flattened in here.
    middle: u8,
    #[serde(flatten)]
    deepest: Deepest,
    word: String,
}

/// The names of the fields and the number of definitions, once the schema has been accepted.
fn outline<T: Typed>() -> (Vec<String>, usize) {
    TypedCodec::<T>::new(Limits::default()).unwrap();
    let (root, defs) = match schema::<T>() {
        Node::Defs { defs, root } => (*root, defs.len()),
        root => (root, 0),
    };
    let Node::Struct(fields) = root else {
        panic!("a struct")
    };
    (fields.into_iter().map(|field| field.name).collect(), defs)
}

fn owned(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| (*name).to_owned()).collect()
}

#[test]
fn a_field_that_gives_way_leaves_nothing_in_the_schema() {
    #[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
    struct Outer {
        hidden: u8,
        #[serde(flatten)]
        middle_part: Middle,
    }
    // `Chain` is reached only through fields that give way: by one level and by two.
    let names = owned(&["hidden", "middle", "depth", "word"]);
    assert_eq!(outline::<Outer>(), (names, 0));
    let input = json!({"hidden": 1, "middle": 2, "depth": 3, "word": "w"});
    let value: Outer = serde_json::from_value(input).unwrap();
    let codec = TypedCodec::<Outer>::new(Limits::default()).unwrap();
    assert_eq!(codec.decode(&codec.encode(&value).unwrap()).unwrap(), value);

    // Used once besides the hidden place, a type stays in place.
    #[derive(Typed)]
    #[allow(dead_code)]
    struct Once {
        inner: Inner,
        #[serde(flatten)]
        part: OncePart,
    }
    #[derive(Typed)]
    #[allow(dead_code)]
    struct OncePart {
        inner: Inner,
        rest: u8,
    }
    assert_eq!(outline::<Once>(), (owned(&["inner", "rest"]), 0));

    // A name is taken in the struct that has it, not in the types of the fields.
    #[derive(Typed)]
    #[allow(dead_code)]
    struct Around {
        x: u8,
        #[serde(flatten)]
        part: AroundPart,
    }
    #[derive(Typed)]
    #[allow(dead_code)]
    struct AroundPart {
        x: u8,
        inner: Inner,
    }
    let Node::Struct(fields) = schema::<Around>() else {
        panic!("a struct")
    };
    let inner = vec![
        field("x", Node::Float64, false, false),
        field("y", Node::Float64, true, false),
    ];
    assert_eq!(fields[1], field("inner", Node::Struct(inner), false, false));
}

#[test]
fn a_field_that_stays_at_home_leaves_nothing_in_the_schema() {
    #[derive(Typed)]
    #[allow(dead_code)]
    struct Skipping {
        a: u8,
        #[hyperfly(skip)]
        mine: Chain,
        #[serde(skip)]
        serdes: Chain,
        #[hyperfly(skip)]
        #[serde(flatten)]
        flat: Chain,
        inner: Inner,
        #[hyperfly(skip)]
        again: Inner,
    }
    assert_eq!(outline::<Skipping>(), (owned(&["a", "inner"]), 0));

    #[derive(Typed)]
    #[hyperfly(only(a, part))]
    #[allow(dead_code)]
    struct Only {
        a: u8,
        left_out: Chain,
        #[serde(flatten)]
        part: OnlyPart,
    }
    #[derive(Typed)]
    #[hyperfly(only(b, left_out))]
    #[allow(dead_code)]
    struct OnlyPart {
        b: u8,
        c: Chain,
        /// Travels by itself, but the field of `Only` has the name and stays at home.
        left_out: Chain,
    }
    assert_eq!(outline::<Only>(), (owned(&["a", "b"]), 0));

    // The same inside a variant of an enum.
    #[derive(Typed)]
    #[serde(tag = "kind")]
    #[allow(dead_code)]
    enum Variants {
        #[hyperfly(only(a, part))]
        One {
            a: u8,
            left_out: Chain,
            #[serde(flatten)]
            part: OnlyPart,
        },
    }
    TypedCodec::<Variants>::new(Limits::default()).unwrap();
    assert!(matches!(schema::<Variants>(), Node::Union { .. }));
}

#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
enum Shape {
    Circle(Circle),
    LongName {
        side_length: f64,
        #[serde(flatten)]
        inner: Inner,
    },
    #[serde(rename_all = "SCREAMING_SNAKE_CASE")]
    Loud {
        side_length: f64,
    },
    #[serde(rename = "group")]
    Group {
        shapes: Vec<Shape>,
        parent: Option<Box<Shape>>,
    },
    #[serde(other)]
    Unknown,
}

#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
struct Circle {
    r: f64,
}

#[test]
fn tagged_enums_are_unions() {
    let circle = Shape::Circle(Circle { r: 1.0 });
    let long = Shape::LongName {
        side_length: 2.0,
        inner: Inner { x: 3.0, y: None },
    };
    let group = Shape::Group {
        shapes: vec![circle.clone(), Shape::Unknown, long.clone()],
        parent: Some(Box::new(Shape::Loud { side_length: 4.0 })),
    };
    for value in [circle, long, group.clone(), Shape::Unknown] {
        assert_eq!(round_trip(&value), value);
    }
    let Node::Defs { defs, root } = schema::<Shape>() else {
        panic!("a recursive type needs a definition")
    };
    assert_eq!(*root, Node::Ref("Shape".into()));
    assert_eq!(defs.len(), 1);
    // The struct of a variant that is used nowhere else stands in place.
    let Node::Union { tag, variants } = &defs[0].ty else {
        panic!("a union")
    };
    assert_eq!(tag, "kind");
    assert_eq!(
        variants[0],
        Named {
            name: "circle".into(),
            ty: Node::Struct(vec![field("r", Node::Float64, false, false)])
        }
    );
}

#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
#[serde(untagged)]
enum Loose {
    Flag(bool),
    Number(f64),
    Text(String),
    List(Vec<Loose>),
    Object {
        style: String,
        next: Option<Box<Loose>>,
    },
}

#[test]
fn untagged_enums_are_told_apart_by_kind() {
    let value = Loose::List(vec![
        Loose::Flag(true),
        Loose::Number(0.5),
        Loose::Text("t".into()),
        Loose::Object {
            style: "wavy".into(),
            next: Some(Box::new(Loose::List(vec![]))),
        },
    ]);
    assert_eq!(round_trip(&value), value);
}

/// Travels as text; the empty text is none of its values.
#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
#[serde(try_from = "String", into = "String")]
#[hyperfly(blank = "Feature::any")]
struct Feature {
    tag: [u8; 4],
}

impl Feature {
    fn any() -> Feature {
        Feature { tag: *b"kern" }
    }
}

impl From<Feature> for String {
    fn from(feature: Feature) -> String {
        String::from_utf8_lossy(&feature.tag).into_owned()
    }
}

impl TryFrom<String> for Feature {
    type Error = &'static str;
    fn try_from(text: String) -> Result<Feature, &'static str> {
        let tag = text.as_bytes().try_into().map_err(|_| "four bytes")?;
        Ok(Feature { tag })
    }
}

#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone, Copy, Default)]
#[serde(from = "f64", into = "f64")]
struct Pixels(i32);

impl From<Pixels> for f64 {
    fn from(pixels: Pixels) -> f64 {
        f64::from(pixels.0) / 4.0
    }
}

impl From<f64> for Pixels {
    fn from(value: f64) -> Pixels {
        Pixels((value * 4.0) as i32)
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

#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
struct Converted {
    features: Vec<Feature>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    one: Option<Feature>,
    width: Pixels,
    #[serde(with = "as_text")]
    #[hyperfly(via = "Text")]
    byte: u8,
    #[serde(skip)]
    #[hyperfly(via = "Text")]
    ignored: Option<u8>,
}

#[derive(Typed, Debug, PartialEq, Clone)]
struct ConvertedOption {
    #[hyperfly(via = "Text")]
    kept: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[hyperfly(via = "Text")]
    left_out: Option<u8>,
}

#[test]
fn values_travel_as_other_types() {
    let value = Converted {
        features: vec![Feature { tag: *b"liga" }, Feature { tag: *b"kern" }],
        one: Some(Feature { tag: *b"smcp" }),
        width: Pixels(7),
        byte: 200,
        ignored: None,
    };
    assert_eq!(round_trip(&value), value);

    let codec = TypedCodec::<ConvertedOption>::new(Limits::default()).unwrap();
    for (kept, left_out) in [
        (None, None),
        (Some(1), None),
        (None, Some(2)),
        (Some(3), Some(4)),
    ] {
        let value = ConvertedOption { kept, left_out };
        let bytes = codec.encode(&value).unwrap();
        assert_eq!(codec.decode(&bytes).unwrap(), value);
        assert!(same(&value, &codec.decode(&bytes).unwrap()));
    }
    let fields = vec![
        field("kept", Node::Str, true, true),
        field("left_out", Node::Str, true, false),
    ];
    assert_eq!(schema::<ConvertedOption>(), Node::Struct(fields));

    // Text of three bytes is a string of the schema and no value of the type.
    assert_eq!(code::<Feature>(b"\x06abc\x03\0\0\0"), ErrorCode::Range);
    assert_eq!(
        code::<Vec<Feature>>(b"\x01\x06abc\x03\0\0\0"),
        ErrorCode::Range
    );
}

fn seven() -> u8 {
    7
}

#[derive(Debug, PartialEq, Clone, Default)]
struct NoSchema;

#[derive(Typed, Serialize, Debug, PartialEq, Clone)]
struct Partly {
    sent: u8,
    #[serde(skip)]
    by_serde: u8,
    #[serde(skip, default = "seven")]
    by_serde_with_default: u8,
    #[hyperfly(skip)]
    #[serde(skip_serializing)]
    color: String,
    #[hyperfly(skip)]
    #[serde(skip_serializing)]
    side: Side,
    #[hyperfly(skip = "seven")]
    #[serde(skip_serializing)]
    count: u8,
    #[serde(skip)]
    foreign: Option<NoSchema>,
}

#[derive(Typed, Serialize, Debug, PartialEq, Clone, Copy)]
enum Side {
    Left,
    Right,
}

#[derive(Typed, Debug, PartialEq, Clone)]
#[hyperfly(only(opacity, common))]
struct Narrow {
    first: u8,
    opacity: Option<f64>,
    unsent: Option<String>,
    side: Side,
    #[serde(flatten)]
    common: NarrowCommon,
}

#[derive(Typed, Debug, PartialEq, Clone, Default)]
#[hyperfly(only(id, first))]
struct NarrowCommon {
    id: Option<String>,
    /// Hidden by the field of `Narrow` although that one stays at home: serde would give the
    /// value to `Narrow`, so nobody may find it here.
    first: Option<u8>,
    other: Option<String>,
}

#[test]
fn fields_that_stay_at_home_have_a_value() {
    let value = Partly {
        sent: 1,
        by_serde: 2,
        by_serde_with_default: 3,
        color: "red".into(),
        side: Side::Right,
        count: 4,
        foreign: Some(NoSchema),
    };
    let read = round_trip(&value);
    let expected = Partly {
        sent: 1,
        by_serde: 0,
        by_serde_with_default: 7,
        color: String::new(),
        side: Side::Left,
        count: 7,
        foreign: None,
    };
    assert_eq!(read, expected);

    let Node::Struct(fields) = schema::<Narrow>() else {
        panic!("a struct")
    };
    let names: Vec<_> = fields.iter().map(|field| field.name.as_str()).collect();
    assert_eq!(names, ["opacity", "id"]);
    let value = Narrow {
        first: 9,
        opacity: None,
        unsent: Some("no".into()),
        side: Side::Right,
        common: NarrowCommon {
            id: Some("yes".into()),
            first: Some(1),
            other: Some("no".into()),
        },
    };
    let codec = TypedCodec::<Narrow>::new(Limits::default()).unwrap();
    let read = codec.decode(&codec.encode(&value).unwrap()).unwrap();
    assert_eq!(read.common.id.as_deref(), Some("yes"));
    assert_eq!(
        (read.first, read.unsent.clone(), read.common.first),
        (0, None, None)
    );
    assert!(same(&read, &value));
}

#[derive(Typed, Serialize, Debug, Clone)]
struct Numbers {
    #[hyperfly(null_if_not_finite)]
    plain: f64,
    #[hyperfly(null_if_not_finite)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    maybe: Option<f64>,
    #[hyperfly(null_if_not_finite)]
    #[serde(default)]
    with_default: f64,
    strict: f64,
}

#[test]
fn a_number_that_is_not_finite_can_travel_as_null() {
    let value = |odd: f64, strict: f64| Numbers {
        plain: odd,
        maybe: Some(odd),
        with_default: odd,
        strict,
    };
    let codec = TypedCodec::<Numbers>::new(Limits::default()).unwrap();
    for odd in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let read = codec
            .decode(&codec.encode(&value(odd, 1.0)).unwrap())
            .unwrap();
        assert!(read.plain.is_nan() && read.with_default.is_nan());
        assert_eq!(read.maybe, None);
        assert_eq!(read.strict, 1.0);
        let refused = codec.encode(&value(1.0, odd)).unwrap_err();
        assert_eq!(refused.code(), ErrorCode::Float);
    }
    round_trip(&value(2.5, 0.0));
}

mod first {
    #[derive(hyperfly_core::typed::Typed, serde::Serialize, Debug, PartialEq, Clone)]
    pub struct Cell {
        pub a: u8,
    }
}

mod second {
    #[derive(hyperfly_core::typed::Typed, serde::Serialize, Debug, PartialEq, Clone)]
    pub struct Cell {
        pub b: String,
    }
}

#[derive(Typed, Serialize, Debug, PartialEq, Clone)]
struct Cells {
    first: first::Cell,
    second: second::Cell,
    firsts: Vec<first::Cell>,
    seconds: Vec<second::Cell>,
    wrapped: Wrapped<first::Cell>,
    other: Wrapped<u8>,
}

#[derive(Typed, Serialize, Debug, PartialEq, Clone)]
struct Wrapped<T> {
    value: T,
    list: Vec<T>,
}

#[test]
fn types_of_one_name_are_two_definitions() {
    let (a, b) = (first::Cell { a: 1 }, second::Cell { b: "b".into() });
    let value = Cells {
        first: a.clone(),
        second: b.clone(),
        firsts: vec![a.clone()],
        seconds: vec![b],
        wrapped: Wrapped {
            value: a,
            list: vec![],
        },
        other: Wrapped {
            value: 1,
            list: vec![2],
        },
    };
    assert_eq!(round_trip(&value), value);
    let Node::Defs { defs, .. } = schema::<Cells>() else {
        panic!("definitions")
    };
    let names: Vec<_> = defs.iter().map(|def| def.name.as_str()).collect();
    assert_eq!(names, ["Cell", "Cell2"]);
}

#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
#[serde(transparent)]
struct Meters {
    value: f64,
    #[serde(skip)]
    note: Option<String>,
}

#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
struct Named2(Option<String>);

#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
struct Thin {
    length: Meters,
    name: Named2,
    list: Vec<Named2>,
}

#[test]
fn a_struct_of_one_value_is_that_value() {
    through::<Thin>(json!({"length": 1.5, "name": null, "list": [null, "a"]}));
    assert_eq!(schema::<Meters>(), Node::Float64);
}

/// Two variants hold the enum itself, so a blank value has to start from the third.
#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
#[serde(tag = "op")]
enum Expression {
    Negate {
        of: Box<Expression>,
    },
    Add {
        left: Box<Expression>,
        right: Box<Expression>,
    },
    Literal(Inner),
}

#[test]
fn a_type_may_contain_itself() {
    let literal = |x| Box::new(Expression::Literal(Inner { x, y: None }));
    let value = Expression::Add {
        left: Box::new(Expression::Negate { of: literal(1.0) }),
        right: literal(2.0),
    };
    assert_eq!(round_trip(&value), value);
}

#[derive(Typed, Serialize, Debug, PartialEq, Clone)]
#[serde(tag = "kind")]
enum WithSkipped {
    Sent {
        a: u8,
    },
    #[serde(skip)]
    Local(#[allow(dead_code)] NoSchema),
}

#[test]
fn a_skipped_variant_cannot_be_written() {
    round_trip(&WithSkipped::Sent { a: 1 });
    let codec = TypedCodec::<WithSkipped>::new(Limits::default()).unwrap();
    let refused = codec.encode(&WithSkipped::Local(NoSchema)).unwrap_err();
    assert_eq!(refused.code(), ErrorCode::Type);
}

#[test]
fn integers_outside_the_type_are_range() {
    // 256 and -129 as `uvarint` and `svarint`, and 2^32.
    assert_eq!(code::<u8>(&[0x80, 0x02, 0, 0, 0, 0]), ErrorCode::Range);
    assert_eq!(code::<i8>(&[0x81, 0x02, 0, 0, 0, 0]), ErrorCode::Range);
    let wide = [0x80, 0x80, 0x80, 0x80, 0x10, 0, 0, 0, 0];
    assert_eq!(code::<u32>(&wide), ErrorCode::Range);
    assert_eq!(
        code::<i32>(&[0x80, 0x80, 0x80, 0x80, 0x20, 0, 0, 0, 0]),
        ErrorCode::Range
    );
    // 1e300 has no `f32`.
    let codec = TypedCodec::<f64>::new(Limits::default()).unwrap();
    let huge = codec.encode_body(&1e300).unwrap();
    assert_eq!(code::<f32>(&huge), ErrorCode::Range);
}

#[test]
fn map_keys_are_the_integers_json_spells() {
    let key = |text: &str| {
        let mut body = vec![1, text.len() as u8 * 2, 1];
        body.extend_from_slice(text.as_bytes());
        body.extend_from_slice(&(text.len() as u32).to_le_bytes());
        body
    };
    let codec = TypedCodec::<BTreeMap<i8, bool>>::new(Limits::default()).unwrap();
    for text in ["0", "7", "-1", "-128", "127"] {
        let map = codec.decode_body(&key(text)).unwrap();
        assert_eq!(map, BTreeMap::from([(text.parse().unwrap(), true)]));
        assert_eq!(codec.encode_body(&map).unwrap(), key(text));
    }
    for text in ["", "-", "+1", "01", "-0", "1.0", "128", " 1", "a"] {
        let error = codec.decode_body(&key(text)).unwrap_err();
        assert_eq!(error.code(), ErrorCode::Range, "{text:?}");
    }
}

#[test]
fn bytes_are_bytes_and_lists_of_numbers_are_lists() {
    let codec = TypedCodec::<Bytes>::new(Limits::default()).unwrap();
    let body = codec.encode_body(&Bytes(vec![0, 255])).unwrap();
    assert_eq!(body, [2, 0, 255, 0, 0, 0, 0]);
    assert_eq!(codec.decode_body(&body).unwrap(), Bytes(vec![0, 255]));
    assert!(matches!(schema::<Vec<u8>>(), Node::Array { .. }));
}

#[test]
fn a_constant_fingerprint_is_checked_against_the_type() {
    let codec = TypedCodec::<Inner>::new(Limits::default()).unwrap();
    let right = TypedCodec::<Inner>::with_fingerprint(*codec.fingerprint(), Limits::default());
    right.check().unwrap();
    let wrong = TypedCodec::<Inner>::with_fingerprint([0; 16], Limits::default());
    let error = wrong.check().unwrap_err();
    assert_eq!(error.code(), ErrorCode::Fingerprint);
    assert!(error.fingerprint_mismatch().is_some());
    let message = codec.encode(&Inner::default()).unwrap();
    assert_eq!(
        wrong.decode(&message).unwrap_err().code(),
        ErrorCode::Fingerprint
    );
    assert_eq!(right.decode(&message).unwrap(), Inner::default());
    assert_eq!(
        right.decode(&message[..18]).unwrap_err().code(),
        ErrorCode::Header
    );
}

#[test]
fn the_example_of_the_readme_is_the_tested_one() {
    let root = env!("CARGO_MANIFEST_DIR");
    let module = std::fs::read_to_string(format!("{root}/src/typed/mod.rs")).unwrap();
    let lines = module.lines().filter_map(|line| line.strip_prefix("//!"));
    let docs: Vec<_> = lines
        .map(|line| line.strip_prefix(' ').unwrap_or(line))
        .collect();
    let start = docs
        .iter()
        .position(|line| line.starts_with("use "))
        .unwrap();
    let end = docs.iter().rposition(|line| *line == "```").unwrap();
    let example = docs[start..end].join("\n");
    let readme = std::fs::read_to_string(format!("{root}/README.md")).unwrap();
    assert!(
        readme.contains(&format!("```rust,ignore\n{example}\n```")),
        "{example}"
    );
}
