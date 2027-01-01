#![cfg(all(feature = "derive", feature = "serde_json"))]
//! `from_value` and `to_value` against `serde_json::from_value` and `serde_json::to_value`: the same
//! value, or an error. Every sample is also changed at random places, because what matters most is
//! that no input is read differently.

mod typed;

use hyperfly_core::typed::{
    from_value, from_value_with_depth, to_value, to_value_with_depth, Bytes, Typed,
};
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
    explore::<Everything>(&[full, sparse], &[]);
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
    explore::<Missing>(std::slice::from_ref(&sample), &[]);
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

/// Null, or a number. Its default is a number.
#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
struct Three(Option<u8>);

impl Default for Three {
    fn default() -> Self {
        Three(Some(3))
    }
}

#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone, Default)]
struct Null(Option<u8>);

#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
struct Nulls<T: Default> {
    #[serde(default)]
    three: Three,
    #[serde(default)]
    boxed: Box<Three>,
    #[serde(default)]
    null: Null,
    #[serde(default)]
    generic: T,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    option: Option<u8>,
    #[serde(default, skip_serializing_if = "is_one")]
    left_out: Null,
}

fn is_one(value: &Null) -> bool {
    value.0 == Some(1)
}

/// Where a message has no place for the null, which the JSON has.
#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
struct NoPlace<T: Default> {
    #[serde(default, skip_serializing_if = "is_three")]
    value: Three,
    #[serde(default, skip_serializing_if = "is_never")]
    generic: T,
}

fn is_three(value: &Three) -> bool {
    value.0 == Some(3)
}

fn is_never<T>(_: &T) -> bool {
    false
}

#[test]
fn a_null_is_not_taken_for_a_default() {
    let nulls = json!({
        "three": null, "boxed": null, "null": null, "generic": null, "option": null, "left_out": null
    });
    let samples = [nulls, json!({}), json!([1, 2, null])];
    explore::<Nulls<Three>>(&samples, &[]);
    explore::<Nulls<Option<u8>>>(&samples, &[]);

    explore::<NoPlace<Null>>(&[json!({"value": 1, "generic": null})], &[ErrorCode::Type]);
    explore::<NoPlace<Three>>(&[json!({"value": 1, "generic": 2})], &[ErrorCode::Type]);
    let null = json!({"value": 1, "generic": null});
    assert_eq!(
        from_value::<NoPlace<Three>>(&null).unwrap_err().to_string(),
        "type: $.generic: null would be read as the default of the type"
    );
    // The way back has a place for it.
    let value = NoPlace {
        value: Three(None),
        generic: Three(None),
    };
    let written = json!({"value": null, "generic": null});
    assert_eq!(serde_json::to_value(&value).unwrap(), written);
    assert_eq!(to_value::<Value>(&value).unwrap(), written);
}

/// Types of one's own that have the names of well-known ones, which mean nothing.
macro_rules! named {
    ($($module:ident: $name:ident),*) => {
        $(mod $module {
            use super::{compare, is_never, Both, ErrorCode, Outcome};
            use hyperfly_core::typed::Typed;
            use serde::{Deserialize, Serialize};
            use serde_json::json;

            #[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
            pub struct $name(Option<u8>);

            impl Default for $name {
                fn default() -> Self {
                    $name(Some(3))
                }
            }

            #[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
            pub struct Kept {
                #[serde(default, skip_serializing_if = "is_never")]
                v: $name,
            }

            #[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
            pub struct Defaults {
                #[serde(default)]
                v: $name,
            }

            #[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
            pub struct Bare {
                v: $name,
            }

            pub fn check() {
                fn outcome<T: Both>(value: serde_json::Value) -> Outcome {
                    compare::<T>(&value)
                }
                let (null, none, one) = (json!({"v": null}), json!({}), json!({"v": 1}));
                let refused = Outcome::Ours(ErrorCode::Type);
                assert_eq!(outcome::<Kept>(null.clone()), refused);
                assert_eq!(outcome::<Kept>(none.clone()), Outcome::Same);
                assert_eq!(outcome::<Kept>(one.clone()), Outcome::Same);
                assert_eq!(outcome::<Defaults>(null.clone()), Outcome::Same);
                assert_eq!(outcome::<Defaults>(none.clone()), Outcome::Same);
                assert_eq!(outcome::<Bare>(null), Outcome::Same);
                assert_eq!(outcome::<Bare>(none), Outcome::Refused);
                assert_eq!(outcome::<Bare>(one), Outcome::Same);
            }
        })*

        #[test]
        fn a_name_says_nothing_about_a_type() {
            $($module::check();)*
        }
    };
}

named! {
    own_three: Three, own_value: Value, own_map: Map, own_number: Number, own_bytes: Bytes,
    own_string: String, own_vec: Vec, own_hash_map: HashMap, own_set: BTreeSet, own_box: Box
}

/// The same for a parameter.
#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
struct Cache<Value: Default> {
    #[serde(default, skip_serializing_if = "is_never")]
    v: Value,
}

#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
struct Hold<String> {
    v: String,
}

#[test]
fn the_name_of_a_parameter_says_nothing_either() {
    let (null, none) = (json!({"v": null}), json!({}));
    let refused = Outcome::Ours(ErrorCode::Type);
    assert_eq!(compare::<Cache<Three>>(&null), refused);
    assert_eq!(compare::<Cache<Box<Three>>>(&null), refused);
    for value in [&null, &none] {
        assert_eq!(compare::<Cache<Null>>(value), Outcome::Same);
        assert_eq!(compare::<Cache<Option<u8>>>(value), Outcome::Same);
        assert_eq!(compare::<Hold<Option<u8>>>(value), Outcome::Same);
        assert_eq!(compare::<Hold<Box<Option<u8>>>>(value), Outcome::Same);
    }
    assert_eq!(compare::<Hold<Three>>(&none), Outcome::Refused);
    assert_eq!(compare::<Hold<Three>>(&null), Outcome::Same);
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
        // The cells are inside another enum with a tag, where serde takes a number for a tag.
        &[ErrorCode::Type],
    );
    explore::<Vec<StrictBlock>>(
        &[json!([
            {"kind": "Point", "x": 1.5}, {"kind": "Strict", "a": 1}, {"kind": "Empty"},
            {"kind": "Own", "a": 1, "b": 2}
        ])],
        &[],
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
    explore::<Vec<Held>>(&[held], &[]);
    let strict = json!([
        {"z": "Unit"}, {"z": "Fields", "c": {"a": 1}}, {"z": "Point", "c": {"x": 1}}, {"z": "new"}
    ]);
    explore::<Vec<StrictHeld>>(&[strict], &[]);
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
    explore::<Vec<Label>>(&[labels], &[]);
    let beside = json!([{"Point": {"x": 1}}, "Empty", {"Fields": {"a": 1}}]);
    explore::<Vec<Beside>>(&[beside], &[]);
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
    let ambiguous = json!([{"x": 1}, [1, 2], [1, 2, 3], ["a"], [[1, 2], [true]], 4, "t", false]);
    explore::<Vec<Ambiguous>>(&[ambiguous], &[]);
    let after = json!([{"kind": "Empty"}, ["Empty"], [1.5], ["one"], "one", {"one": null}]);
    explore::<Vec<AfterTag>>(&[after], &[]);
}

/// One thing or a list of them, in both orders.
#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
#[serde(untagged)]
enum OneOrMany<T> {
    One(T),
    Many(Vec<T>),
}

#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
#[serde(untagged)]
enum ManyOrOne<T> {
    Many(Vec<T>),
    One(T),
}

#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
#[serde(tag = "type")]
enum Item {
    Text { text: String },
    Image(Point),
    Rule,
}

/// No field is needed, so an empty list is this struct as well.
#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone, Default)]
#[serde(default)]
struct Loose {
    a: u8,
    b: Option<u8>,
}

/// The first field is an `Option` that has no default, which an empty list cannot leave out.
#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
struct Optional {
    name: Option<String>,
    #[serde(default)]
    next: Option<u8>,
}

#[test]
fn one_or_many() {
    let items = json!([{"type": "Text", "text": "a"}, {"type": "Image", "x": 1}, {"type": "Rule"}]);
    for value in [&items, &items[0], &json!([items[1]]), &json!([])] {
        assert_eq!(compare::<OneOrMany<Item>>(value), Outcome::Same, "{value}");
        assert_eq!(compare::<ManyOrOne<Item>>(value), Outcome::Same, "{value}");
    }
    let sample = json!([items, items[0], [], ["Text", "a"], ["Rule"]]);
    explore::<Vec<OneOrMany<Item>>>(std::slice::from_ref(&sample), &[]);
    explore::<Vec<ManyOrOne<Item>>>(&[json!([items, items[0], []])], &[]);
    let held = json!([{"t": "One", "c": 1}, {"t": "Unit"}]);
    explore::<Vec<OneOrMany<Held>>>(&[json!([held, held[0], ["One", 2], []])], &[]);
    let labels = json!([{"text": "t"}, "empty", {"fields": [1, 2]}]);
    explore::<Vec<OneOrMany<Label>>>(&[json!([labels, "empty", {"pair": [1, 2]}])], &[]);
    let points = json!([{"x": 1}, {"x": 2, "y": 3}]);
    explore::<Vec<OneOrMany<Point>>>(&[json!([points, points[0], [1], [1, 2]])], &[]);
    explore::<Vec<OneOrMany<Loose>>>(&[json!([[{"a": 1}], {"b": 2}, [], [3]])], &[]);
    explore::<Vec<OneOrMany<Optional>>>(&[json!([[{"name": "a"}], {"next": 2}, [], ["b"]])], &[]);
}

/// An enum with tag and content before a pair, and a struct with defaults before a list.
#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
#[serde(untagged)]
enum Pairs {
    Held(Held),
    Name(Plainly),
    Pair([Option<u8>; 2]),
}

#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
struct Partial {
    a: u8,
    #[serde(default)]
    b: Option<u8>,
    #[serde(default = "seven")]
    c: i32,
}

#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
#[serde(untagged)]
enum Lists {
    First(Partial),
    Many(Vec<Option<f64>>),
    Number(i8),
}

/// One kind of tagged enum, or a list of another kind.
#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
#[serde(untagged)]
enum OverTags {
    Held(Held),
    Many(Vec<Block>),
    Word(String),
}

#[test]
fn a_list_goes_to_the_variant_serde_gives_it_to() {
    let pairs = json!([
        ["One", 1], [null, 3], [1, 2], "one", {"t": "Fields", "c": {"a": 1}}, ["Unit", null],
        ["Fields", {"a": 1}], ["Two", [1, 2]]
    ]);
    // serde reads the fields of a variant beside a tag from an object only.
    assert_eq!(
        compare::<Pairs>(&json!(["Fields", [1, "b"]])),
        Outcome::Refused
    );
    explore::<Vec<Pairs>>(&[pairs], &[]);
    let lists = json!([
        [1, 2, 3], [1, 2], [1], [1.5], [null, 3, 4, 5], {"a": 1}, [300, 1, 1], [1, 300, 1],
        [1, 2, 3, 4], -5, []
    ]);
    explore::<Vec<Lists>>(&[lists], &[]);
    let over = json!([
        {"t": "One", "c": 1}, [{"kind": "point", "x": 1}, {"kind": "new"}], [["new"]], [],
        ["Option", null], "Unit", {"t": "Unit"}
    ]);
    explore::<Vec<OverTags>>(&[over], &[]);
}

/// What serde takes for the number or the name of a variant, kind by kind.
#[test]
fn a_tag_in_a_list_is_a_name_or_a_number() {
    let tags = [
        json!(null),
        json!(true),
        json!(0),
        json!(1),
        json!(2),
        json!(3),
        json!(u64::MAX),
        json!(-1),
        json!(1.0),
        json!("Rule"),
        json!("nobody"),
        json!([]),
        json!({}),
        json!({"Rule": null}),
        json!({"Unit": null}),
        json!({"Unit": 1}),
        json!({"One": null}),
    ];
    for tag in tags {
        for rest in [vec![], vec![json!(1)], vec![json!(null)], vec![json!("a")]] {
            let list = Value::Array([vec![tag.clone()], rest.clone()].concat());
            compare_all(&list);
            compare_all(&json!([list]));
        }
        compare_all(&json!({"type": tag, "text": "a", "x": 1}));
        compare_all(&json!({"t": tag, "c": 1}));
        compare_all(&json!({"c": null, "t": tag}));
        compare_all(&json!({"z": tag}));
        compare_all(&json!({"kind": tag, "x": 1}));
    }
}

fn compare_all(value: &Value) {
    fn same<T: Both>(value: &Value) {
        let outcome = compare::<T>(value);
        // An integer that is too large for a message is the only thing that serde alone reads.
        let fine = !matches!(outcome, Outcome::Ours(code) if code != ErrorCode::Range);
        assert!(fine, "{value}: {outcome:?}");
    }
    same::<OneOrMany<Item>>(value);
    same::<OneOrMany<Held>>(value);
    same::<OneOrMany<StrictHeld>>(value);
    same::<OneOrMany<Block>>(value);
    same::<AfterTag>(value);
    same::<Item>(value);
    same::<Held>(value);
    same::<StrictHeld>(value);
    same::<Block>(value);
}

#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
struct Empty {}

#[test]
fn structs_without_fields() {
    for value in [
        json!([]),
        json!([{}]),
        json!([{}, {"a": 1}, []]),
        json!([1]),
        json!([[1]]),
    ] {
        assert_ne!(
            compare::<Vec<Empty>>(&value),
            Outcome::Ours(ErrorCode::Limit)
        );
    }
    let many = Value::Array(vec![json!({}); 1000]);
    assert_eq!(compare::<Vec<Empty>>(&many), Outcome::Same);
    assert_eq!(
        compare::<Vec<Vec<Empty>>>(&json!([many, [], [{}]])),
        Outcome::Same
    );
    explore::<Vec<OneOrMany<Empty>>>(&[json!([[{}, {}], {}, []])], &[]);
    explore::<BTreeMap<String, [Empty; 2]>>(&[json!({"a": [{}, []], "b": [{}, {}]})], &[]);
}

#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
struct Keys {
    small: BTreeMap<u8, u8>,
    signed: BTreeMap<i64, u8>,
    wide: BTreeMap<u64, Option<u8>>,
}

#[test]
fn integer_keys_are_spelled_as_serde_spells_them() {
    for key in [
        "1",
        "01",
        "+1",
        " 1",
        "1 ",
        "1.0",
        "1e0",
        "-0",
        "0",
        "00",
        "256",
        "-1",
        "",
        "0x1",
        "true",
        "\u{661}",
        "9007199254740993",
        "18446744073709551615",
        "18446744073709551616",
        "-9223372036854775808",
    ] {
        for field in ["small", "signed", "wide"] {
            let mut value = json!({"small": {}, "signed": {}, "wide": {}});
            value[field] = json!({ key: 1 });
            let outcome = compare::<Keys>(&value);
            assert!(!matches!(outcome, Outcome::Ours(_)), "{key:?} in {field}");
        }
    }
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

/// The same types with each of the two values for free JSON.
#[derive(Typed, Debug, PartialEq, Clone)]
struct Holder<T> {
    any: T,
    option: Option<T>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[hyperfly(keep_null)]
    kept: Option<T>,
    map: BTreeMap<String, T>,
    list: Vec<Option<T>>,
}

#[test]
fn both_kinds_of_free_json_are_one_in_a_message() {
    use hyperfly_core::typed::TypedCodec;
    let codecs = (
        TypedCodec::<Holder<Value>>::new(Default::default()).unwrap(),
        TypedCodec::<Holder<Plain>>::new(Default::default()).unwrap(),
    );
    assert_eq!(codecs.0.fingerprint(), codecs.1.fingerprint());
    let any = json!({"b": [1, 2.5, 5.0, null, true], "a": {"z": "t", "": {}}});
    for sample in [
        json!({"any": any, "option": any, "kept": null, "map": {"k": any}, "list": [any, null]}),
        json!({"any": null, "option": null, "map": {}, "list": []}),
    ] {
        let serde: Holder<Value> = from_value(&sample).unwrap();
        let own: Holder<Plain> = from_value(&sample).unwrap();
        assert_eq!(own, from_value(&plain(&sample)).unwrap());
        assert_eq!(own.kept.is_some(), sample.get("kept").is_some());
        let (one, other) = (
            codecs.0.encode(&serde).unwrap(),
            codecs.1.encode(&own).unwrap(),
        );
        assert_eq!(one, other);
        // Each reads what the other has written.
        let (serde, own) = (
            codecs.0.decode(&other).unwrap(),
            codecs.1.decode(&one).unwrap(),
        );
        let (one, other): (Value, Value) = (to_value(&serde).unwrap(), to_value(&own).unwrap());
        assert_eq!(one.to_string(), other.to_string());
    }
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

/// Nests in every way that lists and objects can.
#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
#[serde(tag = "kind")]
enum Tree {
    Leaf,
    Table {
        rows: Vec<Row>,
        caption: Option<Box<Row>>,
    },
    Group(Group),
}

#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone, Default)]
#[serde(default)]
struct Row {
    cells: Vec<Option<Tree>>,
    height: f64,
    style: BTreeMap<String, Value>,
    names: [Option<String>; 4],
}

#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
struct Group {
    label: Adjacent,
    #[serde(flatten)]
    size: Point,
}

#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
#[serde(tag = "t", content = "c")]
enum Adjacent {
    Tree(Box<Tree>),
    Other(Plainly),
}

/// A value whose lists and objects nest `levels` deep.
fn nested(levels: usize) -> Value {
    let (mut value, mut depth) = match levels % 2 {
        1 => (json!({"kind": "Leaf"}), 1),
        _ => (json!({"kind": "Table", "rows": []}), 2),
    };
    while depth < levels {
        (value, depth) = match (levels - depth) % 4 {
            // The object, its list of rows, a row and its list of cells.
            0 if depth % 8 < 4 || levels - depth < 4 => {
                let row = json!({"cells": [value]});
                (json!({"kind": "Table", "rows": [row]}), depth + 4)
            }
            // The object and the one of its label.
            _ => {
                let label = json!({"t": "Tree", "c": value});
                let group = json!({"kind": "Group", "label": label, "x": 1});
                (group, depth + 2)
            }
        };
    }
    value
}

fn levels(value: &Value) -> usize {
    match value {
        Value::Array(items) => 1 + items.iter().map(levels).max().unwrap_or(0),
        Value::Object(entries) => 1 + entries.values().map(levels).max().unwrap_or(0),
        _ => 0,
    }
}

/// Runs `test` on a thread with a stack of this many megabytes.
fn with_stack(megabytes: usize, test: fn()) {
    let thread = std::thread::Builder::new().stack_size(megabytes << 20);
    thread.spawn(test).unwrap().join().unwrap();
}

#[test]
fn values_nest_as_deep_as_json_text_does() {
    with_stack(2, || {
        let value = nested(127);
        assert_eq!(levels(&value), 127);
        let whole = json!([value]);
        let read: Vec<Tree> = from_value(&whole).unwrap();
        let back: Value = to_value(&read).unwrap();
        assert!(read == from_value::<Vec<Tree>>(&back).unwrap());

        let deeper = json!([whole]);
        let error = from_value::<Vec<Vec<Tree>>>(&deeper).unwrap_err();
        assert_eq!(error.code(), ErrorCode::Depth);
        assert!(error.message().starts_with("$[0][0]."), "{error}");
        let error = to_value::<Value>(&vec![read]).unwrap_err();
        assert_eq!(error.code(), ErrorCode::Depth);
        assert!(error.message().starts_with("$[0][0]."), "{error}");

        // Free JSON, as `serde_json` reads it from text.
        let text = "[".repeat(127) + &"]".repeat(127);
        let free: Value = serde_json::from_str(&text).unwrap();
        assert!(from_value::<Value>(&free).unwrap() == free);
        assert!(to_value::<Value>(&free).unwrap() == free);
    });
}

#[test]
fn the_caller_says_how_deep_a_value_may_be() {
    with_stack(16, || {
        let value = nested(1000);
        assert_eq!(levels(&value), 1000);
        let read: Tree = from_value_with_depth(&value, 1000).unwrap();
        let error = from_value_with_depth::<Tree>(&value, 999).unwrap_err();
        assert_eq!(error.code(), ErrorCode::Depth);
        let back: Value = to_value_with_depth(&read, 1000).unwrap();
        assert!(read == from_value_with_depth(&back, 1000).unwrap());
        let error = to_value_with_depth::<Value>(&read, 999).unwrap_err();
        assert_eq!(error.code(), ErrorCode::Depth);
    });
}

#[test]
fn a_value_that_is_much_too_deep_is_an_error() {
    let mut value = Value::Null;
    for _ in 0..200_000 {
        value = Value::Array(vec![value]);
    }
    let error = from_value::<Value>(&value).unwrap_err();
    assert_eq!(error.code(), ErrorCode::Depth);
    assert!(error.message().starts_with("$[0][0]"), "{error}");
    // Nobody looks into a field that the type does not have.
    let mut object = json!({"x": 1});
    object.as_object_mut().unwrap().insert("deep".into(), value);
    assert_eq!(from_value::<Point>(&object).unwrap().x, 1.0);
    // Dropping a value this deep takes more stack than a thread has.
    std::mem::forget(object);
}

#[test]
fn an_error_names_the_place() {
    let message = |value: Value| from_value::<Everywhere>(&value).unwrap_err().to_string();
    assert_eq!(
        message(json!({"blocks": [{"levels": [1]}, {"levels": [3, 12]}]})),
        "range: $.blocks[1].levels[1]: the type refuses the value"
    );
    assert_eq!(
        message(json!({"blocks": [], "by_number": {"1": "a", "x\"y": "b"}})),
        r#"range: $.by_number["x\"y"]: the type refuses the value"#
    );
    assert_eq!(
        message(json!({"blocks": [{"levels": null}]})),
        "type: $.blocks[0].levels: the value does not fit the type"
    );
    assert_eq!(
        message(json!({"blocks": [{}]})),
        "required: $.blocks[0].levels: the field is missing"
    );
    assert_eq!(
        message(json!([])),
        "required: $: the list has too few elements"
    );
    assert_eq!(
        message(json!(3)),
        "type: $: the value does not fit the type"
    );
    assert_eq!(
        message(json!({"blocks": [{"levels": []}, 7]})),
        "type: $.blocks[1]: the value does not fit the type"
    );
    // Of an untagged enum the place that lies deepest, however long the names are.
    #[derive(Typed, Debug)]
    #[serde(untagged)]
    enum Either {
        Struct(Named),
        Lists(Vec<Vec<u8>>),
    }
    #[derive(Typed, Debug)]
    struct Named {
        a_name_that_is_longer_than_two_numbers: u8,
    }
    assert_eq!(
        from_value::<Either>(&json!([["x"]]))
            .unwrap_err()
            .to_string(),
        "type: $[0][0]: the value does not fit the type"
    );
    assert_eq!(
        from_value::<Either>(&json!({"a_name_that_is_longer_than_two_numbers": "x"}))
            .unwrap_err()
            .to_string(),
        "type: $.a_name_that_is_longer_than_two_numbers: the value does not fit the type"
    );
    let message = |value: Value| from_value::<Versions>(&value).unwrap_err().to_string();
    assert_eq!(
        message(json!({"version": 2})),
        "range: $.version: the type refuses the value"
    );
    assert_eq!(
        message(json!({"version": 1, "older": 2})),
        "range: $.older: the type refuses the value"
    );
    let versions: Versions = from_value(&json!({"version": 1, "older": null})).unwrap();
    assert_eq!((versions.version, versions.older), (1, None));
    let wrong = to_value::<Value>(&vec![Skipped::Here, Skipped::Gone]).unwrap_err();
    assert_eq!(wrong.to_string(), "type: $[1]: the value cannot be written");
    let large = BTreeMap::from([("a".to_owned(), u64::MAX)]);
    assert_eq!(
        to_value::<Plain>(&large).unwrap_err().to_string(),
        r#"range: $["a"]: the integer has no place in the value"#
    );
    assert_eq!(to_value::<Value>(&large).unwrap(), json!({"a": u64::MAX}));
}

#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
struct Everywhere {
    blocks: Vec<Leveled>,
    #[serde(default)]
    by_number: BTreeMap<i32, String>,
}

#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
struct Leveled {
    levels: Vec<Level>,
}

/// Fields that are checked on their way in, where the message has nothing but the number.
#[derive(Typed, Debug)]
struct Versions {
    #[hyperfly(via = "Version")]
    version: u8,
    #[hyperfly(via = "Version")]
    older: Option<u8>,
}

#[derive(Typed)]
struct Version(u8);

impl From<u8> for Version {
    fn from(version: u8) -> Self {
        Version(version)
    }
}

impl TryFrom<Version> for u8 {
    type Error = &'static str;
    fn try_from(version: Version) -> Result<u8, &'static str> {
        match version.0 {
            1 => Ok(1),
            _ => Err("no such version"),
        }
    }
}

#[derive(Typed)]
enum Skipped {
    Here,
    #[serde(skip)]
    Gone,
}

/// The attributes that say something in place of serde are taken at their word.
#[derive(Typed, Deserialize, Serialize, Debug, PartialEq, Clone)]
struct Declared {
    #[serde(deserialize_with = "required")]
    #[hyperfly(required)]
    required: Option<u8>,
    #[serde(
        default,
        deserialize_with = "kept",
        skip_serializing_if = "Option::is_none"
    )]
    #[hyperfly(keep_null)]
    kept: Option<Option<u8>>,
    #[serde(deserialize_with = "nan", default)]
    #[hyperfly(null_if_not_finite, ignore_serde)]
    ratio: f64,
    #[serde(with = "seconds")]
    #[hyperfly(via = "Seconds")]
    time: std::time::Duration,
}

#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
struct Seconds(u32);

impl From<std::time::Duration> for Seconds {
    fn from(time: std::time::Duration) -> Self {
        Seconds(time.as_secs() as u32)
    }
}

impl From<Seconds> for std::time::Duration {
    fn from(seconds: Seconds) -> Self {
        std::time::Duration::from_secs(seconds.0.into())
    }
}

mod seconds {
    use serde::{Deserialize, Deserializer, Serializer};
    use std::time::Duration;

    pub fn serialize<S: Serializer>(time: &Duration, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_u32(time.as_secs() as u32)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(reader: D) -> Result<Duration, D::Error> {
        u32::deserialize(reader).map(|seconds| Duration::from_secs(seconds.into()))
    }
}

fn required<'de, D: serde::Deserializer<'de>>(reader: D) -> Result<Option<u8>, D::Error> {
    Option::deserialize(reader)
}

fn kept<'de, D: serde::Deserializer<'de>>(reader: D) -> Result<Option<Option<u8>>, D::Error> {
    Option::deserialize(reader).map(Some)
}

fn nan<'de, D: serde::Deserializer<'de>>(reader: D) -> Result<f64, D::Error> {
    Ok(Option::deserialize(reader)?.unwrap_or(f64::NAN))
}

#[test]
fn what_stands_in_place_of_serde_is_taken_at_its_word() {
    explore::<Declared>(
        &[
            json!({"required": 1, "kept": 2, "ratio": 1.5, "time": 3}),
            json!({"required": null, "kept": null, "ratio": null, "time": 0}),
        ],
        &[],
    );
}

/// What stays at home.
#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
#[serde(deny_unknown_fields)]
struct Partly {
    a: u8,
    #[hyperfly(skip = "seven")]
    b: i32,
}

#[test]
fn a_field_that_does_not_travel_is_not_looked_at() {
    let with = |b: Value| from_value::<Partly>(&json!({"a": 1, "b": b})).unwrap();
    assert_eq!(with(json!(2)), Partly { a: 1, b: 7 });
    assert_eq!(with(json!("no number")), Partly { a: 1, b: 7 });
    assert_eq!(to_value::<Value>(&with(json!(2))).unwrap(), json!({"a": 1}));
    assert!(from_value::<Partly>(&json!({"a": 1, "c": 2})).is_err());
}

/// Fields that do not travel have their places in a list.
#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
struct Gaps {
    #[hyperfly(skip)]
    first: u8,
    a: u8,
    #[hyperfly(skip)]
    between: Option<u8>,
    #[serde(default)]
    b: Option<u8>,
    #[serde(skip)]
    unknown: u8,
    c: String,
    #[serde(default)]
    #[hyperfly(skip)]
    last: u8,
}

#[test]
fn a_list_has_places_for_fields_that_do_not_travel() {
    let read = |value: Value| from_value::<Gaps>(&value).map_err(|error| error.to_string());
    let list = json!([0, 1, 0, 2, "c"]);
    let gaps = read(list.clone()).unwrap();
    assert_eq!((gaps.a, gaps.b, gaps.c.as_str()), (1, Some(2), "c"));
    // serde reads `between` as well, which is blank here.
    let serde: Gaps = serde_json::from_value(list.clone()).unwrap();
    assert_eq!(serde.between, Some(0));
    let between = None;
    assert_eq!(gaps, Gaps { between, ..serde });
    assert_eq!(
        read(json!([0, 1])).unwrap_err(),
        "required: $: the list has too few elements"
    );
    assert!(read(json!([0, 1, 0, 2, "c", 0, 0])).is_err());
    // In an untagged enum the list is no such struct for certain, or nobody knows.
    let many = json!([{"first": 0, "a": 1, "between": 0, "c": "c"}]);
    assert!(matches!(from_value(&many), Ok(OneOrMany::<Gaps>::Many(_))));
    let error = from_value::<OneOrMany<Gaps>>(&list).unwrap_err();
    assert_eq!(
        error.to_string(),
        "type: $: the struct is not read from a list"
    );
}

/// serde does not support `deny_unknown_fields` with a flattened struct that flattens another one: it
/// takes the fields of both for unknown.
#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
#[serde(deny_unknown_fields)]
struct Closed {
    a: u8,
    #[serde(flatten)]
    place: Place,
}

#[test]
fn the_fields_of_all_flattened_structs_are_known() {
    let value = json!({"a": 1, "page": 2, "column": 3});
    assert!(serde_json::from_value::<Closed>(value.clone()).is_err());
    let closed: Closed = from_value(&value).unwrap();
    assert_eq!(to_value::<Value>(&closed).unwrap(), value);
    let error = from_value::<Closed>(&json!({"a": 1, "page": 2, "pages": 3})).unwrap_err();
    assert_eq!(
        error.to_string(),
        "unknown: $.pages: there is no such field, only `a`, `page`, `id`, `column`"
    );
}

/// What a newer sender may write has a code of its own, and the message says what would have done.
#[test]
fn an_unknown_name_is_told_from_a_wrong_value() {
    #[derive(Typed, Debug)]
    #[serde(rename_all = "camelCase")]
    enum Side {
        Left,
        FarRight,
    }
    #[derive(Typed, Debug)]
    #[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
    enum Block {
        Text { side: Side },
        PageBreak,
    }
    #[derive(Typed, Debug)]
    #[serde(tag = "kind", content = "value", deny_unknown_fields)]
    enum Held {
        One(u8),
    }
    #[derive(Typed, Debug)]
    #[hyperfly(tag = "kind", content = "value")]
    enum Plain {
        One(u8),
    }
    #[derive(Typed, Debug)]
    #[serde(untagged)]
    enum Either {
        Side(Side),
        Blocks(Vec<Block>),
    }
    fn message<T: Typed + std::fmt::Debug>(value: Value) -> String {
        let error = from_value::<T>(&value).unwrap_err();
        assert_eq!(
            error.code() == ErrorCode::Unknown,
            error.message().contains(" no ")
        );
        error.to_string()
    }
    assert_eq!(
        message::<Side>(json!("up")),
        "unknown: $: no variant has this name, only `left`, `farRight`"
    );
    assert_eq!(
        message::<Vec<Block>>(json!([{"kind": "pageBreak"}, {"kind": "table"}])),
        "unknown: $[1].kind: no variant has this name, only `text`, `pageBreak`"
    );
    // The tag is known, and is not one of the fields.
    assert_eq!(
        message::<Block>(json!({"kind": "text", "side": "left", "size": 1})),
        "unknown: $.size: there is no such field, only `side`"
    );
    assert_eq!(
        message::<Held>(json!({"kind": "One", "value": 1, "size": 1})),
        "unknown: $.size: there is no such field"
    );
    assert_eq!(
        message::<Held>(json!({"kind": "Two", "value": 1})),
        "unknown: $.kind: no variant has this name, only `One`"
    );
    assert_eq!(
        message::<Plain>(json!({"Two": 1})),
        "unknown: $: no variant has this name, only `One`"
    );
    assert_eq!(
        message::<Either>(json!([{"kind": "text", "side": "up"}])),
        "unknown: $[0].side: no variant has this name, only `left`, `farRight`"
    );
    // A variant that has data is a new one as well.
    assert_eq!(
        message::<Side>(json!({"up": 1})),
        "unknown: $: no variant has this name, only `left`, `farRight`"
    );
    // A wrong value stays one.
    assert_eq!(
        message::<Side>(json!({"left": 1})),
        "type: $: the value does not fit the type"
    );
    assert_eq!(
        message::<Side>(json!({"up": 1, "left": null})),
        "type: $: the value does not fit the type"
    );
    assert_eq!(
        message::<Either>(json!([{"kind": 99}])),
        "type: $[0].kind: the value does not fit the type"
    );
    assert_eq!(
        message::<Block>(json!({"kind": 1.5})),
        "type: $.kind: the value does not fit the type"
    );
    assert_eq!(
        message::<Block>(json!({"kind": "text", "side": null})),
        "type: $.side: the value does not fit the type"
    );
}

/// Maps with integer keys inside what serde reads twice: it looks for an integer there and finds
/// text, so it refuses what it has written itself.
#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
#[serde(tag = "kind")]
enum Counts {
    Of { by_number: BTreeMap<i32, u8> },
}

#[test]
fn integer_keys_work_in_every_place() {
    let counts = Counts::Of {
        by_number: BTreeMap::from([(-3, 1)]),
    };
    let value: Value = to_value(&counts).unwrap();
    assert_eq!(value, serde_json::to_value(&counts).unwrap());
    assert_eq!(from_value::<Counts>(&value).unwrap(), counts);
    assert!(serde_json::from_value::<Counts>(value).is_err());
}

#[test]
fn bytes_are_what_serde_json_makes_of_them() {
    let bytes = Bytes(vec![0, 255]);
    assert_eq!(to_value::<Value>(&bytes).unwrap(), json!([0, 255]));
    assert_eq!(from_value::<Bytes>(&json!([0, 255])).unwrap(), bytes);
    assert_eq!(
        to_value::<Plain>(&bytes).unwrap(),
        Plain::Bytes(vec![0, 255])
    );
    assert_eq!(
        from_value::<Bytes>(&Plain::Bytes(vec![0, 255])).unwrap(),
        bytes
    );
    for wrong in [json!([256]), json!("AP8="), json!([1.0])] {
        assert_eq!(
            from_value::<Bytes>(&wrong).unwrap_err().code(),
            ErrorCode::Type
        );
    }
}

/// Strings that come after a variant was given up have to find their place among any number of
/// strings before it.
#[test]
fn strings_are_found_after_a_variant_that_did_not_fit() {
    #[derive(Typed, Debug, PartialEq)]
    #[serde(untagged)]
    enum Id {
        Both { name: String, number: u8 },
        Many(Vec<String>),
    }
    /// Gives up a variant that holds one that gave up a variant.
    #[derive(Typed, Debug, PartialEq)]
    #[serde(untagged)]
    enum Ids {
        Two { first: Id, second: Id, last: u8 },
        All(Vec<Id>),
    }
    #[derive(Typed, Debug, PartialEq)]
    struct List {
        before: Vec<String>,
        id: Id,
        ids: Ids,
        after: Vec<String>,
    }
    for count in 0..70 {
        let strings = |kind: &str| -> Vec<String> {
            // Each of them twice, the second time as a reference.
            (0..count * 2)
                .map(|at| format!("{kind} {}", at % count))
                .collect()
        };
        let many = |names: [&str; 2]| Id::Many(names.map(str::to_owned).into());
        let list = List {
            before: strings("before"),
            id: many(["new", "before 0"]),
            ids: Ids::All(vec![
                many(["new", "newer"]),
                many(["after 0", "newest"]),
                many(["newer", "x"]),
            ]),
            after: strings("after"),
        };
        let value = json!({
            "before": list.before,
            "id": ["new", "before 0"],
            "ids": [["new", "newer"], ["after 0", "newest"], ["newer", "x"]],
            "after": list.after,
        });
        assert_eq!(from_value::<List>(&value).unwrap(), list, "{count}");
    }
}
