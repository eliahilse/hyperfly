#![cfg(all(feature = "derive", feature = "serde_json"))]
//! Shared pointers, sets, tuples and lists in other places than a `Vec`, against serde.

mod typed;

use hyperfly_core::typed::{hash, same, Key, Typed, TypedCodec};
use hyperfly_core::{ErrorCode, Limits, Node};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::Debug;
use std::rc::Rc;
use std::sync::Arc;
use typed::round_trip;

fn through<T>(input: Value) -> T
where
    T: Typed + Serialize + for<'de> Deserialize<'de> + PartialEq + Debug,
{
    let value: T = serde_json::from_value(input).unwrap();
    assert_eq!(round_trip(&value), value);
    value
}

fn schema<T: Typed>() -> Node {
    TypedCodec::<T>::schema()
}

#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone, Default)]
struct Point {
    x: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    y: Option<f64>,
}

#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
struct Pointers {
    point: Arc<Point>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    left_out: Option<Arc<Point>>,
    inside: Rc<Option<u8>>,
    null: Option<Rc<str>>,
    map: Arc<BTreeMap<String, Value>>,
    any: Arc<Value>,
    text: Arc<str>,
    cow: Cow<'static, str>,
    points: Vec<Arc<Point>>,
    list: Arc<[Point]>,
    rc_list: Rc<[u8]>,
    boxed: Box<[Option<String>]>,
    cow_list: Cow<'static, [u8]>,
}

#[test]
fn a_pointer_is_what_it_points_to() {
    let value = through::<Pointers>(json!({
        "point": {"x": 1.5, "y": 2.5}, "left_out": {"x": 0.5}, "inside": 1, "null": "n",
        "map": {"a": [1]}, "any": {"b": null}, "text": "t", "cow": "c",
        "points": [{"x": 1.5}, {"x": 2.5, "y": 3.5}], "list": [{"x": 4.5}], "rc_list": [1, 2],
        "boxed": ["b", null], "cow_list": [3]
    }));
    assert_eq!(value.points.len(), 2);
    let value = through::<Pointers>(json!({
        "point": {"x": 1.5}, "inside": null, "null": null, "map": {}, "any": null, "text": "",
        "cow": "", "points": [], "list": [], "rc_list": [], "boxed": [], "cow_list": []
    }));
    assert_eq!((value.inside, value.left_out), (Rc::new(None), None));
    assert_eq!(schema::<Arc<Point>>(), schema::<Point>());
    assert_eq!(schema::<Arc<[Point]>>(), schema::<Vec<Point>>());
    assert_eq!(schema::<Cow<'static, str>>(), Node::Str);
}

/// Shared content in variants, and a type that contains itself through a shared pointer.
#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
#[serde(tag = "type", rename_all = "camelCase")]
enum Block {
    Point(Arc<Point>),
    Group { blocks: Vec<Rc<Block>> },
}

#[test]
fn a_shared_struct_can_be_a_variant() {
    through::<Block>(json!({"type": "group", "blocks": [
        {"type": "point", "x": 1.5},
        {"type": "group", "blocks": []},
    ]}));
}

fn shared() -> Arc<Point> {
    thread_local!(static SHARED: Arc<Point> = Arc::new(Point { x: 7.0, y: Some(8.0) }));
    SHARED.with(Arc::clone)
}

#[test]
fn a_shared_default_is_not_written_into() {
    #[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
    struct Holder {
        #[serde(default = "shared")]
        point: Arc<Point>,
    }
    let value = through::<Holder>(json!({"point": {"x": 1.0}}));
    assert_eq!(value.point.y, None);
    assert_eq!(
        *shared(),
        Point {
            x: 7.0,
            y: Some(8.0)
        }
    );
    let codec = TypedCodec::<Holder>::new(Limits::default()).unwrap();
    let absent = codec.decode_body(&[0, 0, 0, 0, 0]).unwrap();
    assert!(Arc::ptr_eq(&absent.point, &shared()));
}

#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone, Default)]
struct Sets {
    names: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    numbers: Option<BTreeSet<u64>>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pairs: BTreeSet<(u32, u32)>,
    single: HashSet<bool>,
}

#[test]
fn a_set_is_a_list_without_repeats() {
    through::<Sets>(json!({
        "names": ["a", "b", ""], "numbers": [3, 1, 2], "pairs": [[2, 1], [1, 2]], "single": [true]
    }));
    through::<Sets>(json!({"names": [], "single": []}));
    assert_eq!(schema::<BTreeSet<String>>(), schema::<Vec<String>>());
    assert_eq!(schema::<HashSet<String>>(), schema::<Vec<String>>());
    // A peer may repeat an element, which changes nothing, as in serde.
    let lists = TypedCodec::<Vec<u8>>::new(Limits::default()).unwrap();
    let body = lists.encode_body(&vec![3, 1, 3]).unwrap();
    let sets = TypedCodec::<BTreeSet<u8>>::new(Limits::default()).unwrap();
    assert_eq!(sets.decode_body(&body).unwrap(), BTreeSet::from([1, 3]));
    let sets = TypedCodec::<HashSet<u8>>::new(Limits::default()).unwrap();
    assert_eq!(sets.decode_body(&body).unwrap(), HashSet::from([1, 3]));
    // The limits of a list hold for it.
    let error = sets.decode_body(&[5, 1, 0, 0, 0, 0]).unwrap_err();
    assert_eq!(error.code(), ErrorCode::Limit);
}

#[test]
fn equal_hash_sets_give_equal_bytes() {
    let codec = TypedCodec::<HashSet<String>>::new(Limits::default()).unwrap();
    let words: Vec<String> = (0..100).map(|number| format!("w{number}")).collect();
    let left: HashSet<_> = words.iter().cloned().collect();
    // Every set hashes with keys of its own, so the two have different orders.
    let right: HashSet<_> = words.iter().rev().cloned().collect();
    assert!(!left.iter().eq(right.iter()));
    let body = codec.encode_body(&left).unwrap();
    assert_eq!(body, codec.encode_body(&right).unwrap());
    assert!(same(&left, &right));
    assert_eq!(hash(&left), hash(&right));
    assert_eq!(codec.decode_body(&body).unwrap(), left);
    let other: HashSet<_> = words[1..].iter().cloned().collect();
    assert!(!same(&left, &other));
}

type Row = (f64, f64, f64);

#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone)]
struct Tuples {
    pair: (u32, u32),
    one: (String,),
    points: Vec<(Point, Point)>,
    options: (Option<u8>, Option<u8>, Option<u8>),
    #[serde(default, skip_serializing_if = "Option::is_none")]
    rows: Option<Vec<Row>>,
    by_name: BTreeMap<String, (u32, u32)>,
}

#[test]
fn a_tuple_of_one_type_is_an_array_with_a_length() {
    through::<Tuples>(json!({
        "pair": [1, 2], "one": ["a"], "points": [[{"x": 1.5, "y": 2.5}, {"x": 3.5}]],
        "options": [null, 1, null], "rows": [[1.5, 2.5, 3.5], [4.5, 5.5, 6.5]],
        "by_name": {"a": [1, 2]}
    }));
    assert_eq!(schema::<(u8, u8)>(), schema::<[u8; 2]>());
    // The longest one of serde, which the standard library no longer compares.
    #[rustfmt::skip]
    type Sixteen = (u8, u8, u8, u8, u8, u8, u8, u8, u8, u8, u8, u8, u8, u8, u8, u8);
    assert_eq!(schema::<Sixteen>(), schema::<[u8; 16]>());
    let numbers: Vec<u8> = (1..=16).collect();
    let long: Sixteen = serde_json::from_value(json!(numbers)).unwrap();
    assert_eq!(
        serde_json::to_value(round_trip(&long)).unwrap(),
        json!(numbers)
    );
    let codec = TypedCodec::<(u8, u8)>::new(Limits::default()).unwrap();
    assert_eq!(codec.encode_body(&(1, 2)).unwrap(), [1, 2, 0, 0, 0, 0]);
    let error = codec.decode_body(&[1, 0, 0, 0, 0]).unwrap_err();
    assert_eq!(error.code(), ErrorCode::Limit);
}

/// A key that is text in JSON, of which not every text is one.
#[derive(Serialize, Deserialize, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Clone, Copy)]
#[serde(rename_all = "camelCase")]
enum Slot {
    Accent,
    Hyperlink,
}

impl Key for Slot {
    fn parse(text: &str) -> Option<Self> {
        match text {
            "accent" => Some(Slot::Accent),
            "hyperlink" => Some(Slot::Hyperlink),
            _ => None,
        }
    }
    fn text(&self) -> Cow<'_, str> {
        Cow::Borrowed(match self {
            Slot::Accent => "accent",
            Slot::Hyperlink => "hyperlink",
        })
    }
}

#[test]
fn a_type_of_the_user_can_be_a_key() {
    through::<BTreeMap<Slot, u8>>(json!({"accent": 1, "hyperlink": 2}));
    let value = through::<HashMap<Slot, Vec<u8>>>(json!({"hyperlink": [2]}));
    assert_eq!(hash(&value), hash(&value.clone()));
    assert_eq!(
        schema::<BTreeMap<Slot, u8>>(),
        schema::<BTreeMap<String, u8>>()
    );
    through::<BTreeMap<Arc<str>, BTreeMap<Box<str>, u8>>>(json!({"a": {"b": 1}}));
    // `{"accept": true}`, a string that is no key.
    let codec = TypedCodec::<BTreeMap<Slot, bool>>::new(Limits::default()).unwrap();
    let body = [&[1, 12, 1][..], b"accept", &[6, 0, 0, 0]].concat();
    let error = codec.decode_body(&body).unwrap_err();
    assert_eq!(error.code(), ErrorCode::Range);
}

#[cfg(feature = "indexmap")]
#[test]
fn an_index_map_keeps_its_order() {
    use indexmap::IndexMap;
    let value = through::<IndexMap<String, Option<Point>>>(json!({"b": {"x": 1.5}, "a": null}));
    assert!(value.keys().eq(["b", "a"]));
    assert_eq!(
        schema::<IndexMap<u8, bool>>(),
        schema::<BTreeMap<u8, bool>>()
    );
    // The order is not part of what two maps have in common, as for the map itself.
    let other: IndexMap<_, _> = value.clone().into_iter().rev().collect();
    assert_eq!(value, other);
    assert!(same(&value, &other));
    assert_eq!(hash(&value), hash(&other));
    // A repeated key is an error, as in every other map.
    let twice = [2, 2, 0, 1, 0, b'a', 1, 0, 0, 0];
    let codec = TypedCodec::<IndexMap<String, bool>>::new(Limits::default()).unwrap();
    let error = codec.decode_body(&twice).unwrap_err();
    assert_eq!(error.code(), ErrorCode::Duplicate);
}
