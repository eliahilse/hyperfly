#![cfg(all(feature = "derive", feature = "serde_json"))]
//! Typed reading of damaged and hostile bodies: it must give the error the codec through `Value`
//! gives, never panic, and stop at the first failure.

mod typed;

use hyperfly_core::typed::{Bytes, Typed, TypedCodec};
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

impl Typed for Counted {
    const CLASS: hyperfly_core::typed::Class = hyperfly_core::typed::Class::Boolean;

    fn blank() -> Self {
        MADE.with(|made| made.set(made.get() + 1));
        Counted
    }
    fn node(_: &mut hyperfly_core::typed::Shapes) -> hyperfly_core::Node {
        hyperfly_core::Node::Bool
    }
    fn read(&mut self, reader: &mut hyperfly_core::typed::Reader<'_>) {
        reader.bool();
    }
    fn view(&self) -> hyperfly_core::typed::Ref<'_> {
        hyperfly_core::typed::Ref::Bool(true)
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
fn a_count_reserves_no_more_than_the_input_can_pay_for() {
    // Large in memory, a few bytes on the wire: a count of one per byte must not make room for
    // all of them. 100,000 of these would take 100 MB.
    #[derive(Typed, Debug)]
    struct Wide {
        first: bool,
        #[hyperfly(skip = "wide")]
        #[allow(dead_code)]
        rest: [u64; 128],
    }
    fn wide() -> [u64; 128] {
        MADE.with(|made| made.set(made.get() + 1));
        [0; 128]
    }
    let mut rest = vec![1; 100_000];
    rest[10] = 9;
    assert_eq!(
        made::<Vec<Wide>>(&counted(100_000, &rest), ErrorCode::Marker),
        11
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
