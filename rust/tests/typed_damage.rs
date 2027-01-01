#![cfg(all(feature = "derive", feature = "serde_json"))]
//! Typed reading of damaged and hostile bodies: it must give the error the codec through `Value`
//! gives, never panic, and stop at the first failure.

mod typed;

use hyperfly_core::typed::{Bytes, Encode, Typed, TypedCodec};
use hyperfly_core::{ErrorCode, Limits};
use serde_json::{json, Value as Json};
use std::cell::Cell;
use std::collections::BTreeMap;

#[derive(Typed, Debug, Clone)]
#[serde(tag = "kind")]
enum Block {
    Paragraph {
        id: Id,
        #[serde(skip_serializing_if = "Option::is_none")]
        style: Option<String>,
        runs: Vec<Run>,
        align: Option<Align>,
    },
    Table {
        rows: Vec<Vec<Block>>,
        sizes: BTreeMap<String, f64>,
        nested: Option<Box<Block>>,
    },
    Break,
}

#[derive(Typed, Debug, Clone)]
#[serde(untagged)]
enum Id {
    Number(f64),
    Text(String),
}

#[derive(Typed, Debug, Clone, Copy)]
enum Align {
    Left,
    Right,
}

#[derive(Typed, Debug, Clone)]
struct Run {
    text: String,
    count: u64,
    offset: i64,
    bold: bool,
    marks: Vec<Option<bool>>,
    data: Bytes,
    any: Json,
    pair: [f64; 2],
}

fn document() -> Vec<Block> {
    let run = |text: &str, any: Json| Run {
        text: text.into(),
        count: 300,
        offset: -70_000,
        bold: true,
        marks: vec![None, Some(false), Some(true)],
        data: Bytes(vec![1, 2, 3]),
        any,
        pair: [0.5, -2.0],
    };
    let paragraph = Block::Paragraph {
        id: Id::Text("é🚀".into()),
        style: Some("body".into()),
        runs: vec![
            run(
                "naïve",
                json!({"a": [1, 2.5, "body", null, {"é🚀": true}], "b": -3}),
            ),
            run("body", json!(null)),
        ],
        align: Some(Align::Right),
    };
    let plain = Block::Paragraph {
        id: Id::Number(7.0),
        style: None,
        runs: vec![],
        align: None,
    };
    let table = Block::Table {
        rows: vec![vec![paragraph.clone(), Block::Break], vec![]],
        sizes: BTreeMap::from([("left".into(), 1.0), ("naïve".into(), 0.25)]),
        nested: Some(Box::new(plain.clone())),
    };
    vec![paragraph, table, plain, Block::Break]
}

/// Reads `body` both ways and compares the values, or the errors.
fn agree<T: Typed>(codecs: &(TypedCodec<T>, hyperfly_core::Codec), body: &[u8]) -> bool {
    let (typed, dynamic) = codecs;
    match (typed.decode_body(body), dynamic.decode_body(body)) {
        (Ok(value), Ok(through)) => {
            // The map of a type may order its entries anew, so the values are compared and not
            // the bytes.
            match (typed.encode_body(&value), dynamic.encode_body(&through)) {
                (Ok(written), Ok(expected)) => {
                    assert_eq!(written.len(), expected.len(), "{body:02x?}");
                    let written = typed::json(&dynamic.decode_body(&written).unwrap());
                    let expected = typed::json(&through);
                    assert!(typed::equal(&written, &expected), "{body:02x?}");
                }
                (written, expected) => assert_eq!(
                    written.map_err(|error| error.code()).err(),
                    expected.map_err(|error| error.code()).err(),
                    "{body:02x?}"
                ),
            }
            true
        }
        (Err(error), Err(expected)) => {
            assert_eq!(error.code(), expected.code(), "{body:02x?}");
            false
        }
        (typed, dynamic) => panic!(
            "typed {:?}, through Value {:?}: {body:02x?}",
            typed.map(|_| "reads").map_err(|error| error.code()),
            dynamic.map(|_| "reads").map_err(|error| error.code()),
        ),
    }
}

fn codecs<T: Typed>(limits: Limits) -> (TypedCodec<T>, hyperfly_core::Codec) {
    let dynamic = typed::dynamic::<T>(&limits);
    (TypedCodec::new(limits).unwrap(), dynamic)
}

/// A small generator with a fixed start, so that a failure can be repeated.
struct Random(u64);

impl Random {
    fn next(&mut self, below: usize) -> usize {
        self.0 = self.0.wrapping_mul(0x5851_f42d_4c95_7f2d).wrapping_add(1);
        ((self.0 >> 33) as usize) % below
    }
}

#[test]
fn every_truncation_and_every_changed_byte_agrees_with_the_dynamic_codec() {
    let codecs = codecs::<Vec<Block>>(Limits::default());
    let body = codecs.0.encode_body(&document()).unwrap();
    assert!(agree(&codecs, &body));
    let mut refused = 0;
    for size in 0..body.len() {
        refused += usize::from(!agree(&codecs, &body[..size]));
    }
    for at in 0..body.len() {
        for value in [
            0,
            1,
            2,
            7,
            0x7f,
            0x80,
            0xc3,
            0xff,
            body[at] ^ 1,
            body[at] ^ 0x80,
        ] {
            let mut damaged = body.clone();
            damaged[at] = value;
            refused += usize::from(!agree(&codecs, &damaged));
        }
    }
    assert!(refused > body.len());
}

#[test]
fn heavier_damage_agrees_under_tight_limits_too() {
    let tight = {
        let mut limits = Limits::default();
        limits.max_depth = 9;
        limits.max_items = 6;
        limits.max_total_items = 26;
        limits.max_byte_length = 8;
        limits.max_total_bytes = 75;
        limits
    };
    for limits in [Limits::default(), tight] {
        let codecs = codecs::<Vec<Block>>(limits);
        let (default, _) = self::codecs::<Vec<Block>>(Limits::default());
        let body = default.encode_body(&document()).unwrap();
        let mut random = Random(7);
        for _ in 0..20_000 {
            let mut damaged = body.clone();
            for _ in 0..1 + random.next(4) {
                let at = random.next(damaged.len());
                match random.next(4) {
                    0 => damaged[at] = random.next(256) as u8,
                    1 => damaged[at] ^= 1 << random.next(8),
                    2 => {
                        damaged.remove(at);
                    }
                    _ => damaged.insert(at, random.next(256) as u8),
                }
            }
            agree(&codecs, &damaged);
        }
    }
}

/// A struct with more optional fields than one word has flags for, some of them nullable and one
/// required behind them all.
macro_rules! many {
    ($($name:ident)*) => {
        #[derive(Typed, Debug, Clone, Default)]
        struct Many {
            first: u8,
            $(
                #[serde(default, skip_serializing_if = "Option::is_none")]
                $name: Option<u8>,
            )*
            #[serde(default)]
            null: Option<u8>,
            #[serde(default)]
            text: Option<String>,
            last: u8,
        }

        impl Many {
            /// One with these fields, counted in the order of the struct.
            fn with(present: impl Fn(usize) -> bool) -> Many {
                let mut many = Many::default();
                let mut at = 0;
                $(
                    many.$name = present(at).then_some(at as u8);
                    at += 1;
                )*
                many.text = present(at).then(|| "é".to_owned());
                many
            }
        }
    };
}

many! {
    a0 a1 a2 a3 a4 a5 a6 a7 b0 b1 b2 b3 b4 b5 b6 b7 c0 c1 c2 c3 c4 c5 c6 c7 d0 d1 d2 d3 d4 d5 d6 d7
    e0 e1 e2 e3 e4 e5 e6 e7 f0 f1 f2 f3 f4 f5 f6 f7 g0 g1 g2 g3 g4 g5 g6 g7 h0 h1 h2 h3 h4 h5 h6 h7
    i0 i1 i2 i3 i4 i5 i6 i7 j0 j1 j2 j3 j4 j5 j6 j7 k0 k1 k2 k3 k4 k5 k6 k7 l0 l1 l2 l3 l4 l5 l6 l7
    m0 m1 m2 m3 m4 m5 m6 m7 n0 n1 n2 n3 n4 n5 n6 n7
}

/// Structs inside the variants, which are read where they stay in a list.
#[derive(Typed, Debug, Clone)]
#[serde(tag = "kind")]
#[allow(clippy::large_enum_variant)]
enum Item {
    Many(Many),
    Boxed(Box<Run>),
    Shared(std::sync::Arc<Run>),
    Empty,
}

#[test]
fn variants_in_a_list_agree_whatever_is_damaged() {
    let codecs = codecs::<Vec<Item>>(Limits::default());
    let Block::Paragraph { runs, .. } = document().swap_remove(0) else {
        unreachable!()
    };
    let mut items = vec![
        Item::Boxed(Box::new(runs[0].clone())),
        Item::Empty,
        Item::Shared(runs[1].clone().into()),
    ];
    for step in [1, 2, 7, 55, 56, 57, 111, 112, 200] {
        items.push(Item::Many(Many::with(|at| at % step == step - 1)));
        items.push(Item::Many(Many::with(|at| at >= step)));
    }
    let body = codecs.0.encode_body(&items).unwrap();
    assert!(agree(&codecs, &body));
    let back = codecs.0.decode_body(&body).unwrap();
    assert_eq!(format!("{back:?}"), format!("{items:?}"));
    for at in 0..body.len() {
        agree(&codecs, &[&body[..at], &body[body.len() - 4..]].concat());
        for bit in 0..8 {
            let mut damaged = body.clone();
            damaged[at] ^= 1 << bit;
            agree(&codecs, &damaged);
        }
    }
}

#[test]
fn random_bytes_agree() {
    let codecs = codecs::<Block>(Limits::default());
    let json = self::codecs::<Json>(Limits::default());
    let mut random = Random(11);
    for _ in 0..20_000 {
        let size = random.next(40);
        let mut body: Vec<u8> = (0..size).map(|_| random.next(9) as u8).collect();
        let text = random.next(4).min(size) as u32;
        body.extend_from_slice(&text.to_le_bytes());
        agree(&codecs, &body);
        agree(&json, &body);
    }
}

thread_local! {
    static MADE: Cell<usize> = const { Cell::new(0) };
}

/// Counts how many of it are made.
#[derive(Clone)]
struct Counted;

impl Encode for Counted {
    const CLASS: hyperfly_core::typed::derive::Class = hyperfly_core::typed::derive::Class::Boolean;
    type Identity = Self;

    fn hyperfly_shape<U: hyperfly_core::typed::derive::Use>(
    ) -> &'static hyperfly_core::typed::derive::Shape {
        &hyperfly_core::typed::derive::Shape::Bool
    }
    fn view(&self) -> hyperfly_core::typed::derive::Ref<'_> {
        hyperfly_core::typed::derive::Ref::Bool(true)
    }
}

impl Typed for Counted {
    fn blank() -> Self {
        MADE.with(|made| made.set(made.get() + 1));
        Counted
    }
    fn read(&mut self, reader: &mut hyperfly_core::typed::derive::Reader<'_>) {
        reader.bool();
    }
}

/// A body whose value is `count` as a `uvarint`, then `rest`, then an empty block.
fn counted(count: u32, rest: &[u8]) -> Vec<u8> {
    let mut body = Vec::new();
    let mut left = count;
    while left > 0x7f {
        body.push(left as u8 | 0x80);
        left >>= 7;
    }
    body.push(left as u8);
    body.extend_from_slice(rest);
    body.extend_from_slice(&[0; 4]);
    body
}

fn made<T: Typed>(body: &[u8], code: ErrorCode) -> usize {
    MADE.with(|made| made.set(0));
    let codec = TypedCodec::<T>::with_fingerprint([0; 16], Limits::default());
    assert_eq!(codec.decode_body(body).err().unwrap().code(), code);
    MADE.with(Cell::get)
}

#[test]
fn nothing_is_read_after_the_first_failure() {
    const MANY: u32 = 2_000_000;
    // The first element is no boolean; two million bytes follow that could be more of them.
    let mut rest = vec![1; MANY as usize];
    rest[0] = 9;
    let body = counted(MANY, &rest);
    assert_eq!(made::<Vec<Counted>>(&body, ErrorCode::Marker), 1);
    // The same in lists of one element: the count of the third is byte 4 and its element byte 5.
    let mut rest = vec![1; MANY as usize];
    rest[5] = 9;
    let body = counted(MANY, &rest);
    assert_eq!(made::<Vec<Vec<Counted>>>(&body, ErrorCode::Marker), 3);
    // A map stops as well: its first key is a string that was never introduced.
    let body = counted(MANY, &vec![1; MANY as usize * 2]);
    assert_eq!(
        made::<BTreeMap<String, Counted>>(&body, ErrorCode::Range),
        0
    );
    // An array of a fixed length keeps the blank values it was made of.
    let body = [&[9; 100][..], &[0; 4]].concat();
    assert_eq!(made::<[Counted; 100]>(&body, ErrorCode::Marker), 100);
}

#[test]
fn the_first_failure_is_the_one_reported() {
    let code = |body: &[u8]| {
        let codec = TypedCodec::<Vec<bool>>::new(Limits::default()).unwrap();
        codec.decode_body(body).unwrap_err()
    };
    // A bad marker, then missing bytes, then text that nothing uses.
    let error = code(&[3, 1, 9, 1, b'a', 1, 0, 0, 0]);
    assert_eq!(error.code(), ErrorCode::Marker);
    assert_eq!(error.message(), "body byte 3");
    // Without the bad marker the last of them is found.
    assert_eq!(
        code(&[3, 1, 0, 1, b'a', 1, 0, 0, 0]).code(),
        ErrorCode::Trailing
    );
}

#[test]
fn the_deepest_value_fits_a_small_stack() {
    #[derive(Typed, Debug, Clone)]
    #[serde(tag = "kind")]
    enum Deep {
        More {
            name: String,
            sizes: [f64; 16],
            next: Box<Deep>,
        },
        End,
    }
    let run = || {
        let mut value = Deep::End;
        for _ in 0..63 {
            value = Deep::More {
                name: "deep".into(),
                sizes: [1.0; 16],
                next: Box::new(value),
            };
        }
        let codec = TypedCodec::<Deep>::new(Limits::default()).unwrap();
        let bytes = codec.encode(&value).unwrap();
        codec.decode(&bytes).unwrap();
        let more = Deep::More {
            name: "deep".into(),
            sizes: [1.0; 16],
            next: Box::new(Deep::More {
                name: "deep".into(),
                sizes: [1.0; 16],
                next: Box::new(value),
            }),
        };
        assert_eq!(codec.encode(&more).unwrap_err().code(), ErrorCode::Depth);
    };
    let thread = std::thread::Builder::new().stack_size(1 << 20);
    thread.spawn(run).unwrap().join().unwrap();
}
