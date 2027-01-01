#![cfg(all(feature = "derive", feature = "serde_json"))]
//! `from_value` and `to_value` against `serde_json::from_value` and `serde_json::to_value`: the same
//! value, or an error. Every sample is also changed at random places, because what matters most is
//! that no input is read differently.

mod typed;

use hyperfly_core::typed::{from_value, to_value, Typed};
use hyperfly_core::{ErrorCode, Value as Plain};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Number, Value};
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::sync::Arc;

/// The value of a `serde_json::Value`, number for number.
fn plain(value: &Value) -> Plain {
    match value {
        Value::Null => Plain::Null,
        Value::Bool(value) => Plain::Bool(*value),
        Value::Number(number) => match number.as_i64() {
            Some(value) => Plain::Int(value),
            None => Plain::Float(number.as_f64().unwrap()),
        },
        Value::String(text) => Plain::Str(text.clone()),
        Value::Array(items) => Plain::Array(items.iter().map(plain).collect()),
        Value::Object(entries) => Plain::Object(
            entries
                .iter()
                .map(|(key, value)| (key.clone(), plain(value)))
                .collect(),
        ),
    }
}

/// Whether the value holds an integer that `hyperfly_core::Value` has no place for.
fn huge(value: &Value) -> bool {
    match value {
        Value::Number(number) => number.is_u64() && !number.is_i64(),
        Value::Array(items) => items.iter().any(huge),
        Value::Object(entries) => entries.values().any(huge),
        _ => false,
    }
}

trait Both: Typed + Serialize + for<'de> Deserialize<'de> {}
impl<T: Typed + Serialize + for<'de> Deserialize<'de>> Both for T {}

/// What became of one input.
#[derive(PartialEq, Debug, Clone, Copy)]
enum Outcome {
    /// Both read it, as the same value.
    Same,
    /// Both refuse it.
    Refused,
    /// Only serde reads it.
    Ours(ErrorCode),
}

/// Reads `input` both ways, from both kinds of value, and holds the results together.
fn compare<T: Both>(input: &Value) -> Outcome {
    let serde = serde_json::from_value::<T>(input.clone());
    let ours = from_value::<T>(input);
    if !huge(input) {
        let other = from_value::<T>(&plain(input));
        match (&ours, &other) {
            (Ok(ours), Ok(other)) => assert_eq!(text(ours), text(other), "{input}"),
            (Err(ours), Err(other)) => assert_eq!(ours.to_string(), other.to_string(), "{input}"),
            _ => panic!("the two kinds of value differ for {input}"),
        }
    }
    match (serde, ours) {
        (Ok(serde), Ok(ours)) => {
            assert_eq!(text(&serde), text(&ours), "{input}");
            // The way back is the one of serde as well.
            let written = serde_json::to_value(&ours).unwrap();
            let value: Value = to_value(&ours).unwrap_or_else(|error| panic!("{error}: {input}"));
            assert_eq!(value.to_string(), written.to_string(), "{input}");
            if !huge(&written) {
                let value: Plain = to_value(&ours).unwrap();
                assert_eq!(value, plain(&written), "{input}");
            }
            Outcome::Same
        }
        (Err(_), Err(_)) => Outcome::Refused,
        (Ok(_), Err(error)) => {
            assert!(error.message().starts_with('$'), "{error}");
            Outcome::Ours(error.code())
        }
        (Err(error), Ok(ours)) => panic!("serde: {error}; here {}: {input}", text(&ours)),
    }
}

/// Every bit of a value that serde shows.
fn text<T: Serialize>(value: &T) -> String {
    serde_json::to_string(value).unwrap()
}

/// A generator of test data that always runs the same.
struct Random(u64);

impl Random {
    fn below(&mut self, bound: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % bound as u64) as usize
    }
}

/// Anything that may stand where something else is expected.
fn anything(random: &mut Random, names: &[String]) -> Value {
    let name = |random: &mut Random| names[random.below(names.len())].clone();
    match random.below(24) {
        0..=2 => Value::Null,
        3 => json!(true),
        4 => json!(0),
        5 => json!(1),
        6 => json!(-1),
        7 => json!(5.0),
        8 => json!(-0.0),
        9 => json!(0.1),
        10 => json!(300),
        11 => json!(1e300),
        12 => json!(u64::MAX),
        13 => json!(i64::MIN),
        14 => json!((1i64 << 53) + 1),
        15 => json!(16_777_217),
        16 => json!([]),
        17 => json!({}),
        18 => json!([1, 2]),
        19 => json!([name(random), 1.5]),
        20 => json!({ name(random): null }),
        21 => json!({ name(random): 2 }),
        _ => json!(name(random)),
    }
}

/// Changes one place of `value`.
fn change(value: &mut Value, random: &mut Random, names: &[String]) {
    if random.below(3) > 0 {
        match value {
            Value::Array(items) if !items.is_empty() => {
                let at = random.below(items.len());
                return change(&mut items[at], random, names);
            }
            Value::Object(entries) if !entries.is_empty() => {
                let at = random.below(entries.len());
                return change(entries.values_mut().nth(at).unwrap(), random, names);
            }
            _ => {}
        }
    }
    match value {
        Value::Object(entries) if random.below(6) > 0 => {
            let key = entries.keys().nth(random.below(entries.len().max(1)));
            match (random.below(4), key.cloned()) {
                (0, Some(key)) => drop(entries.remove(&key)),
                // The values alone, which serde reads as some structs.
                (1, _) => *value = entries.values().cloned().collect(),
                (2, Some(key)) => {
                    let value = entries.remove(&key).unwrap();
                    entries.insert(names[random.below(names.len())].clone(), value);
                }
                _ => {
                    let value = anything(random, names);
                    entries.insert(names[random.below(names.len())].clone(), value);
                }
            }
        }
        Value::Array(items) if random.below(6) > 0 => match random.below(3) {
            0 => drop(items.pop()),
            1 => items.push(anything(random, names)),
            _ => items.extend(items.first().cloned()),
        },
        value => *value = anything(random, names),
    }
}

/// The names in a value, and the strings.
fn names(value: &Value, into: &mut Vec<String>) {
    match value {
        Value::String(text) => into.push(text.clone()),
        Value::Array(items) => items.iter().for_each(|item| names(item, into)),
        Value::Object(entries) => entries.iter().for_each(|(key, value)| {
            into.push(key.clone());
            names(value, into);
        }),
        _ => {}
    }
}

/// Reads the samples, which must be read, and many values that are almost like them. Where only
/// serde reads one, the error must be one of `known`.
fn explore<T: Both>(samples: &[Value], known: &[ErrorCode]) {
    let mut words = vec!["nobody".to_owned(), "1".to_owned(), String::new()];
    for sample in samples {
        names(sample, &mut words);
    }
    let mut random = Random(0x9e37_79b9_7f4a_7c15);
    let mut read = 0;
    for sample in samples {
        assert_eq!(compare::<T>(sample), Outcome::Same, "{sample}");
        for _ in 0..4000 {
            let mut value = sample.clone();
            for _ in 0..1 + random.below(3) {
                change(&mut value, &mut random, &words);
            }
            match compare::<T>(&value) {
                Outcome::Same => read += 1,
                Outcome::Refused => {}
                // An integer beyond what a message holds, and an `f32` that would be infinite.
                Outcome::Ours(ErrorCode::Range) => {}
                Outcome::Ours(code) => assert!(known.contains(&code), "{code}: {value}"),
            }
        }
    }
    assert!(read > 100, "only {read} of the changed values are read");
}

#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
#[serde(rename_all = "camelCase")]
struct Everything {
    flag: bool,
    small: u8,
    page_index: u64,
    size: usize,
    negative: i8,
    wide: i64,
    ratio: f64,
    single: f32,
    text: String,
    boxed: Box<str>,
    cow: Cow<'static, str>,
    option: Option<u32>,
    #[serde(default)]
    with_default: u16,
    #[serde(default = "seven")]
    with_seven: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    left_out: Option<Arc<String>>,
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    list: Vec<Point>,
    nested: Vec<Option<Vec<bool>>>,
    fixed: [i16; 3],
    pair: (f64, f64),
    set: BTreeSet<u8>,
    by_name: BTreeMap<String, Point>,
    by_number: BTreeMap<i32, f64>,
    range: Option<Range<u32>>,
}

fn seven() -> i32 {
    7
}

#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone, Default)]
struct Point {
    x: f64,
    #[serde(default)]
    y: f64,
}

#[test]
fn every_type_of_the_library() {
    let full = json!({
        "flag": true, "small": 255, "pageIndex": 9007199254740991i64, "size": 3, "negative": -128,
        "wide": -9007199254740991i64, "ratio": 0.1, "single": 0.1, "text": "ä\"", "boxed": "ä\"",
        "cow": "", "option": 4, "withDefault": 1, "withSeven": 2, "leftOut": "l",
        "list": [{"x": 1, "y": -0.0}, [2, 3], {"x": 5.0}], "nested": [null, [true], []],
        "fixed": [1, -2, 3], "pair": [1, 2.5], "set": [3, 1, 3],
        "byName": {"b": {"x": 1}, "a\\\"": {"x": 2}}, "byNumber": {"-12": 1, "0": 2.5},
        "range": {"start": 1, "end": 2}
    });
    let sparse = json!({
        "flag": false, "small": 0, "pageIndex": 0, "size": 0, "negative": 127, "wide": 1,
        "ratio": 16777217, "single": 16777217, "text": "", "boxed": "", "cow": "c", "option": null,
        "nested": [], "fixed": [0, 0, 0], "pair": [0, 0], "set": [], "byName": {}, "byNumber": {}
    });
    explore::<Everything>(&[full, sparse], &[ErrorCode::Required]);
}

/// A struct of one unnamed `Option`, which serde asks for.
#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
struct Maybe(Option<u8>);

#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
#[serde(transparent)]
struct Clear {
    value: Option<u8>,
}

#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone, Default)]
#[serde(default, deny_unknown_fields)]
struct Defaults {
    a: u8,
    b: Option<String>,
    #[serde(default = "seven")]
    c: i32,
    #[serde(skip)]
    d: u8,
    #[serde(skip_serializing_if = "Option::is_none")]
    e: Option<f32>,
}

#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
struct Missing {
    maybe: Maybe,
    clear: Clear,
    boxed: Box<Option<u8>>,
    #[serde(default = "some_nine")]
    nine: Option<u8>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    lost: Vec<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    fine: Option<u8>,
    defaults: Defaults,
    range: Range<Option<u8>>,
}

fn some_nine() -> Option<u8> {
    Some(9)
}

#[test]
fn a_field_may_be_missing_or_null_where_serde_says_so() {
    let sample = json!({
        "maybe": 1, "clear": 2, "boxed": 3, "nine": 4, "lost": [5], "fine": 6,
        "defaults": {"a": 1, "b": "b", "c": 3, "e": 1.5}, "range": {"start": 1, "end": null}
    });
    explore::<Missing>(std::slice::from_ref(&sample), &[ErrorCode::Required]);
    let without = |name: &str| {
        let mut sample = sample.clone();
        sample.as_object_mut().unwrap().remove(name);
        from_value::<Missing>(&sample).map_err(|error| error.to_string())
    };
    assert_eq!(
        without("maybe").unwrap_err(),
        "required: $.maybe: the field is missing"
    );
    assert_eq!(without("clear").unwrap().clear, Clear { value: None });
    assert_eq!(without("nine").unwrap().nine, Some(9));
}

#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
struct Outer {
    id: u32,
    #[serde(flatten)]
    place: Place,
    last: Option<bool>,
    #[serde(flatten)]
    style: Box<Style>,
}

#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
struct Place {
    page: u32,
    /// Hidden by the field of that name around it, so that serde never fills it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    id: Option<u32>,
    #[serde(flatten)]
    deep: Deep,
}

#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
struct Deep {
    column: Option<u8>,
}

#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
#[serde(deny_unknown_fields)]
struct Style {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    color: Option<String>,
    weight: f32,
}

#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
#[serde(deny_unknown_fields)]
struct Strict {
    a: u8,
    #[serde(flatten)]
    style: Style,
}

#[test]
fn flattened_structs() {
    explore::<Outer>(
        &[json!({"id": 1, "page": 2, "column": 3, "last": true, "color": "red", "weight": 4})],
        &[],
    );
    explore::<Strict>(&[json!({"a": 1, "color": "red", "weight": 4})], &[]);
}

#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
enum Block {
    Point(Point),
    PageBreak,
    Table {
        row_count: u32,
        #[serde(default)]
        cells: Vec<Block>,
    },
    #[serde(other)]
    Unknown,
}

#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
#[serde(tag = "kind", deny_unknown_fields)]
enum StrictBlock {
    Point(Point),
    Strict(Defaults),
    Empty,
    Own { a: u8, b: Option<u8> },
}

#[test]
fn enums_with_a_tag() {
    explore::<Vec<Block>>(
        &[json!([
            {"kind": "point", "x": 1.5}, ["point", 1, 2], {"kind": "pageBreak", "more": 1},
            {"kind": "table", "rowCount": 1, "cells": [{"kind": "pageBreak"}, {"kind": "new"}]}
        ])],
        // The cells are inside another tagged enum, where serde takes a number for a tag.
        &[ErrorCode::Required, ErrorCode::Type],
    );
    explore::<Vec<StrictBlock>>(
        &[json!([
            {"kind": "Point", "x": 1.5}, {"kind": "Strict", "a": 1}, {"kind": "Empty"},
            {"kind": "Own", "a": 1, "b": 2}
        ])],
        &[ErrorCode::Required],
    );
}

#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
#[serde(tag = "t", content = "c")]
enum Held {
    Unit,
    One(f64),
    Option(Option<u8>),
    Maybe(Maybe),
    Two(u8, u8),
    Fields { a: u8, b: Option<String> },
    Point(Point),
    List(Vec<Held>),
}

#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
#[serde(tag = "z", content = "c", deny_unknown_fields)]
enum StrictHeld {
    Unit,
    Fields {
        a: u8,
    },
    Point(Point),
    #[serde(other)]
    Other,
}

#[test]
fn enums_with_a_tag_and_content() {
    let held = json!([
        {"t": "Unit"}, {"t": "Unit", "c": null}, {"c": 1.5, "t": "One"}, {"t": "Option"},
        {"t": "Option", "c": 3}, {"t": "Option", "c": null}, {"t": "Maybe", "c": 1},
        {"t": "Two", "c": [1, 2]}, {"t": "Fields", "c": {"a": 1}}, ["Point", [1, 2]],
        {"t": "Point", "c": {"x": 1}}, {"t": "List", "c": [{"t": "Unit"}]}
    ]);
    explore::<Vec<Held>>(&[held], &[ErrorCode::Required, ErrorCode::Type]);
    let strict = json!([
        {"z": "Unit"}, {"z": "Fields", "c": {"a": 1}}, {"z": "Point", "c": {"x": 1}}, {"z": "new"}
    ]);
    explore::<Vec<StrictHeld>>(&[strict], &[ErrorCode::Required, ErrorCode::Type]);
}

/// An enum whose JSON is the default form of serde.
#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
#[serde(rename_all = "camelCase")]
#[hyperfly(tag = "type", content = "value")]
enum Label {
    Text(String),
    Empty,
    Option(Option<u8>),
    Pair(u8, u8),
    Fields { a: u8, b: Option<u8> },
    Point(Point),
}

/// The same, where the fields stand beside the tag in a message.
#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
#[hyperfly(tag = "type")]
enum Beside {
    Point(Point),
    Empty,
    Fields { a: u8, b: Option<u8> },
}

#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
enum Plainly {
    #[serde(rename = "one")]
    A,
    #[serde(rename = "1")]
    B,
    #[serde(other)]
    C,
}

#[test]
fn enums_in_the_default_form_of_serde() {
    let labels = json!([
        {"text": "t"}, "empty", {"empty": null}, {"option": 1}, {"option": null},
        {"pair": [1, 2]}, {"fields": {"a": 1, "b": 2}}, {"point": [1, 2]}, {"point": {"x": 2}}
    ]);
    explore::<Vec<Label>>(&[labels], &[ErrorCode::Required]);
    let beside = json!([{"Point": {"x": 1}}, "Empty", {"Fields": {"a": 1}}]);
    explore::<Vec<Beside>>(&[beside], &[ErrorCode::Required]);
    explore::<Vec<Plainly>>(&[json!(["one", {"one": null}, "1", "two"])], &[]);
}

#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
#[serde(untagged)]
enum Shape {
    Point { x: f64, y: f64 },
    Named(Plainly),
    List(Vec<f64>),
    Number(f32),
}

/// A struct before a list, which serde reads from a list as well.
#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
#[serde(untagged)]
enum Ambiguous {
    Point(Point),
    List(Vec<Ambiguous>),
    Whole(u8),
    Text(String),
    Flag(bool),
}

#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
#[serde(untagged)]
enum AfterTag {
    Block(StrictBlock),
    List(Vec<Value>),
    Name(Plainly),
}

#[test]
fn untagged_enums_take_the_variant_serde_takes() {
    let shapes = json!([{"x": 1, "y": 2}, [1, 2], "one", 3, {"one": null}]);
    explore::<Vec<Shape>>(&[shapes], &[]);
    let known = [ErrorCode::Required, ErrorCode::Type];
    let ambiguous = json!([{"x": 1}, [1, 2], [1, 2, 3], ["a"], [[1, 2], [true]], 4, "t", false]);
    explore::<Vec<Ambiguous>>(&[ambiguous], &known);
    let after = json!([{"kind": "Empty"}, ["Empty"], [1.5], ["one"], "one", {"one": null}]);
    explore::<Vec<AfterTag>>(&[after], &known);
}

#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
struct Free {
    any: Value,
    option: Option<Value>,
    number: Number,
    object: Map<String, Value>,
    list: Vec<Value>,
}

#[test]
fn free_json_keeps_its_numbers() {
    let sample = json!({
        "any": {"a": 5.0, "b": [5, -0.0, 0.5, null, {"c": "d"}]}, "option": [1.0],
        "number": 5.0, "object": {"z": 1e300, "a": 1}, "list": [null, true, "t"]
    });
    explore::<Free>(std::slice::from_ref(&sample), &[]);
    let free: Free = from_value(&sample).unwrap();
    assert_eq!(text(&free), text(&sample));
    // A message makes an integer of a whole float, and zero of negative zero.
    let codec = hyperfly_core::typed::TypedCodec::<Value>::new(Default::default()).unwrap();
    let back = codec.decode(&codec.encode(&free.any).unwrap()).unwrap();
    assert_eq!(text(&back), r#"{"a":5,"b":[5,0,0.5,null,{"c":"d"}]}"#);
}

#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone, Default)]
#[serde(try_from = "u8", into = "u8")]
struct Level(u8);

impl TryFrom<u8> for Level {
    type Error = &'static str;
    fn try_from(value: u8) -> Result<Level, &'static str> {
        match value {
            0..=9 => Ok(Level(value)),
            _ => Err("no such level"),
        }
    }
}

impl From<Level> for u8 {
    fn from(level: Level) -> u8 {
        level.0
    }
}

#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
struct Levels {
    level: Level,
    list: Vec<Level>,
    option: Option<Level>,
    by_name: BTreeMap<String, Level>,
}

#[test]
fn converted_types() {
    explore::<Levels>(
        &[json!({"level": 1, "list": [2, 3], "option": 4, "by_name": {"a": 5}})],
        &[],
    );
}
