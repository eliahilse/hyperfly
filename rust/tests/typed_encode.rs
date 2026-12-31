#![cfg(all(feature = "derive", feature = "serde_json"))]
//! Types that are only written, against serde and against a type of the same shape that is read.

mod typed;

use hyperfly_core::typed::{hash, same, Encode, Typed, TypedCodec};
use hyperfly_core::{Limits, Node};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Debug;

/// Writes `value`, and checks that a reader of the schema finds the JSON of serde in it.
fn written<T: Encode + Serialize>(value: &T) -> Vec<u8> {
    let limits = Limits::default();
    let codec = TypedCodec::<T>::new(limits.clone()).unwrap();
    let bytes = codec.encode(value).unwrap();
    let dynamic = typed::dynamic::<T>(&limits);
    let through = typed::json(&dynamic.decode(&bytes).unwrap());
    let expected = serde_json::to_value(value).unwrap();
    assert!(
        typed::equal(&through, &expected),
        "hyperfly wrote {through}\nserde wrote {expected}"
    );
    assert!(same(value, value));
    bytes
}

/// Writes `borrowed` and reads it as `owned`, whose type has the same schema.
fn read_as<B, O>(borrowed: &B, owned: &O)
where
    B: Encode + Serialize,
    O: Typed + PartialEq + Debug,
{
    assert_eq!(TypedCodec::<B>::schema(), TypedCodec::<O>::schema());
    let codec = TypedCodec::<O>::new(Limits::default()).unwrap();
    let bytes = written(borrowed);
    assert_eq!(codec.decode(&bytes).unwrap(), *owned);
    assert_eq!(codec.encode(owned).unwrap(), bytes);
    assert_eq!(hash(borrowed), hash(owned));
}

#[derive(Typed, Serialize, Deserialize, Debug, PartialEq, Clone, Default)]
#[serde(rename_all = "camelCase")]
struct Size {
    page_width: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    page_height: Option<f64>,
}

mod borrowed {
    use super::*;

    #[derive(Encode, Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct Request<'a> {
        pub digest: &'a str,
        pub size: &'a Size,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub margins: &'a Option<Size>,
        pub section_id: &'a Option<String>,
        pub label: Option<&'a str>,
        pub sizes: &'a [Size],
        pub places: Vec<&'a Size>,
        pub base: Option<&'a [u8]>,
        #[serde(skip_serializing_if = "Option::is_none")]
        pub any: Option<&'a Value>,
        #[serde(skip_serializing_if = "BTreeMap::is_empty")]
        pub identities: &'a BTreeMap<String, (u32, u32)>,
        pub cow: Cow<'a, str>,
        pub cows: Cow<'a, [u8]>,
        pub whole: Cow<'a, Size>,
        pub blocks: &'a [Block<'a>],
        pub ids: BTreeSet<&'a str>,
        #[serde(flatten)]
        pub place: Place<'a>,
        pub pair: (&'a str, &'a str),
        pub row: [&'a Size; 1],
        pub shared: Shared<'a, Size>,
    }

    #[derive(Encode, Serialize, Clone, Copy)]
    pub struct Place<'a> {
        pub story: &'a str,
    }

    #[derive(Encode, Serialize)]
    #[serde(tag = "type", rename_all = "camelCase")]
    pub enum Block<'a> {
        Size(&'a Size),
        Text {
            text: &'a str,
            inner: Vec<Block<'a>>,
        },
        Break,
    }

    #[derive(Encode, Serialize)]
    pub struct Shared<'a, T: Encode> {
        pub value: &'a T,
        pub list: &'a [T],
    }
}

mod owned {
    use super::*;

    #[derive(Typed, Debug, PartialEq)]
    #[serde(rename_all = "camelCase")]
    pub struct Request {
        pub digest: String,
        pub size: Size,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub margins: Option<Size>,
        pub section_id: Option<String>,
        pub label: Option<String>,
        pub sizes: Vec<Size>,
        pub places: Vec<Size>,
        pub base: Option<Vec<u8>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub any: Option<Value>,
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        pub identities: BTreeMap<String, (u32, u32)>,
        pub cow: String,
        pub cows: Vec<u8>,
        pub whole: Size,
        pub blocks: Vec<Block>,
        pub ids: BTreeSet<String>,
        #[serde(flatten)]
        pub place: Place,
        pub pair: (String, String),
        pub row: [Size; 1],
        pub shared: Shared<Size>,
    }

    #[derive(Typed, Debug, PartialEq)]
    pub struct Place {
        pub story: String,
    }

    #[derive(Typed, Debug, PartialEq)]
    #[serde(tag = "type", rename_all = "camelCase")]
    pub enum Block {
        Size(Size),
        Text { text: String, inner: Vec<Block> },
        Break,
    }

    #[derive(Typed, Debug, PartialEq)]
    pub struct Shared<T> {
        pub value: T,
        pub list: Vec<T>,
    }
}

fn size(page_width: f64) -> Size {
    Size {
        page_width,
        page_height: None,
    }
}

#[test]
fn a_borrowed_request_is_read_as_an_owned_one() {
    let (one, two) = (size(1.5), size(2.5));
    for full in [false, true] {
        let margins = full.then(|| two.clone());
        let section_id = full.then(|| "s".to_owned());
        let identities: BTreeMap<_, _> = [("a".to_owned(), (1, 2))].into_iter().collect();
        let (identities, any) = match full {
            true => (identities, Some(json!({"a": [null]}))),
            false => (BTreeMap::new(), None),
        };
        let list = [one.clone(), two.clone()];
        let blocks = [
            borrowed::Block::Size(&one),
            borrowed::Block::Text {
                text: "digest",
                inner: vec![borrowed::Block::Break],
            },
        ];
        let value = borrowed::Request {
            digest: "digest",
            size: &one,
            margins: &margins,
            section_id: &section_id,
            label: full.then_some("label"),
            sizes: &list,
            places: vec![&two, &one],
            base: full.then_some(&[1, 2]),
            any: any.as_ref(),
            identities: &identities,
            cow: Cow::Borrowed("cow"),
            cows: Cow::Borrowed(&[3]),
            whole: Cow::Borrowed(&two),
            blocks: &blocks,
            ids: BTreeSet::from(["b", "a"]),
            place: borrowed::Place { story: "body" },
            pair: ("a", "c"),
            row: [&one],
            shared: borrowed::Shared {
                value: &one,
                list: &list,
            },
        };
        let expected = owned::Request {
            digest: "digest".into(),
            size: one.clone(),
            margins: margins.clone(),
            section_id: section_id.clone(),
            label: full.then(|| "label".into()),
            sizes: list.to_vec(),
            places: vec![two.clone(), one.clone()],
            base: full.then(|| vec![1, 2]),
            any: any.clone(),
            identities: identities.clone(),
            cow: "cow".into(),
            cows: vec![3],
            whole: two.clone(),
            blocks: vec![
                owned::Block::Size(one.clone()),
                owned::Block::Text {
                    text: "digest".into(),
                    inner: vec![owned::Block::Break],
                },
            ],
            ids: BTreeSet::from(["a".into(), "b".into()]),
            place: owned::Place {
                story: "body".into(),
            },
            pair: ("a".into(), "c".into()),
            row: [one.clone()],
            shared: owned::Shared {
                value: one.clone(),
                list: list.to_vec(),
            },
        };
        read_as(&value, &expected);
    }
}

#[test]
fn a_codec_of_a_static_type_writes_shorter_lives() {
    let codec =
        TypedCodec::<borrowed::Place<'static>>::with_fingerprint([0; 16], Limits::default());
    fn write<'a>(codec: &TypedCodec<borrowed::Place<'a>>, story: &'a str) -> Vec<u8> {
        codec.encode_body(&borrowed::Place { story }).unwrap()
    }
    let text = String::from("s");
    assert_eq!(write(&codec, &text), [2, b's', 1, 0, 0, 0]);
}

/// What serde has for reading does not matter to a type that is only written.
#[derive(Encode, Serialize)]
#[serde(rename_all(serialize = "camelCase", deserialize = "snake_case"))]
struct OneWay<'a> {
    #[serde(borrow, alias = "old_name", deserialize_with = "nowhere")]
    new_name: &'a str,
    #[serde(rename(serialize = "written", deserialize = "read"))]
    renamed: u8,
    #[serde(rename(deserialize = "read"))]
    only_read: u8,
    #[serde(skip_deserializing)]
    not_read: u8,
    #[serde(skip_serializing)]
    #[allow(dead_code)]
    not_written: NoSchema,
    #[hyperfly(skip)]
    #[serde(skip_serializing)]
    #[allow(dead_code)]
    local: NoSchema,
}

struct NoSchema;

#[test]
fn attributes_for_reading_do_not_matter() {
    let value = OneWay {
        new_name: "n",
        renamed: 1,
        only_read: 2,
        not_read: 3,
        not_written: NoSchema,
        local: NoSchema,
    };
    written(&value);
    let Node::Struct(fields) = TypedCodec::<OneWay>::schema() else {
        panic!("a struct")
    };
    let names: Vec<_> = fields.iter().map(|field| &*field.name).collect();
    assert_eq!(names, ["newName", "written", "onlyRead", "notRead"]);
}

/// Travels as another type, with no way back.
#[derive(Encode, Serialize, Clone)]
#[serde(into = "Wire<'a>")]
struct Feature<'a> {
    tag: &'a [u8; 4],
}

#[derive(Encode, Serialize)]
#[serde(transparent)]
struct Wire<'a> {
    text: Cow<'a, str>,
    #[serde(skip)]
    #[allow(dead_code)]
    note: u8,
}

impl<'a> From<Feature<'a>> for Wire<'a> {
    fn from(feature: Feature<'a>) -> Self {
        let text = String::from_utf8_lossy(feature.tag);
        Wire { text, note: 1 }
    }
}

#[derive(Encode, Serialize)]
struct Features<'a> {
    list: Vec<Feature<'a>>,
    #[serde(with = "as_text")]
    #[hyperfly(via = "String")]
    byte: Byte,
}

#[derive(Clone, Copy)]
struct Byte(u8);

impl From<Byte> for String {
    fn from(byte: Byte) -> String {
        byte.0.to_string()
    }
}

mod as_text {
    pub fn serialize<S: serde::Serializer>(
        value: &super::Byte,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&value.0.to_string())
    }
}

#[test]
fn a_conversion_needs_no_way_back() {
    let list = vec![Feature { tag: b"liga" }, Feature { tag: b"kern" }];
    written(&Features {
        list,
        byte: Byte(7),
    });
}

#[derive(Encode, Serialize)]
#[serde(tag = "kind", content = "value", rename_all = "camelCase")]
enum Step<'a> {
    Insert(&'a str),
    Move(u32, u32),
    Style {
        name: &'a str,
        size: &'a Option<Size>,
    },
    Undo,
    #[serde(skip_serializing)]
    #[allow(dead_code)]
    Local(NoSchema),
}

#[derive(Encode, Serialize)]
#[serde(untagged)]
enum Loose<'a> {
    Text(&'a str),
    Number(f64),
    Step { step: Step<'a> },
}

#[derive(Encode, Serialize, Clone, Copy)]
#[serde(rename_all = "camelCase")]
enum Side {
    TopLeft,
    Right,
}

#[test]
fn every_form_of_an_enum_can_be_written() {
    written(&vec![
        Step::Insert("a"),
        Step::Move(1, 2),
        Step::Style {
            name: "n",
            size: &None,
        },
        Step::Undo,
    ]);
    written(&[Loose::Text("a"), Loose::Number(0.5)].as_slice());
    written(&Loose::Step { step: Step::Undo });
    written(&HashMap::from([("a".to_owned(), Side::TopLeft)]));
    written(&(Side::Right, Side::TopLeft));
    let codec = TypedCodec::<Step>::new(Limits::default()).unwrap();
    assert!(codec.encode(&Step::Local(NoSchema)).is_err());
}

/// Contains itself through a borrow, once in a newtype and once in a struct.
#[derive(Encode, Serialize)]
struct Tree<'a>(&'a [Tree<'a>]);

#[derive(Encode, Serialize)]
struct Chain<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    next: Option<&'a Chain<'a>>,
}

#[derive(Encode)]
struct Pair<'a, A: Encode, B: Encode, const N: usize> {
    a: &'a A,
    b: &'a [B; N],
}

#[test]
fn types_are_told_apart_without_their_lifetimes() {
    let leaves = [Tree(&[]), Tree(&[])];
    written(&Tree(&leaves));
    written(&Chain {
        next: Some(&Chain { next: None }),
    });
    // One generic type with several arguments is several definitions, or none when used once.
    #[derive(Encode)]
    struct Pairs<'a> {
        one: Pair<'a, u8, &'a str, 1>,
        two: Pair<'a, u8, &'a str, 2>,
        lists: Pair<'a, Vec<u8>, Option<u8>, 1>,
        again: Pair<'a, &'a [u8], Option<u8>, 1>,
    }
    let (list, options) = (vec![1], [None]);
    let pairs = Pairs {
        one: Pair { a: &1, b: &["a"] },
        two: Pair {
            a: &2,
            b: &["a", "b"],
        },
        lists: Pair {
            a: &list,
            b: &options,
        },
        again: Pair {
            a: &&list[..],
            b: &options,
        },
    };
    let codec = TypedCodec::<Pairs>::new(Limits::default()).unwrap();
    codec.encode(&pairs).unwrap();
    let Node::Defs { defs, .. } = TypedCodec::<Pairs>::schema() else {
        panic!("a definition")
    };
    // The last two have one schema, and so one definition.
    let names: Vec<_> = defs.iter().map(|def| &*def.name).collect();
    assert_eq!(names, ["Pair"]);
}
