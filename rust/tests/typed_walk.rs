#![cfg(all(feature = "derive", feature = "serde_json"))]
//! Hashing, comparing and walking what a value would write.

use hyperfly_core::typed::{hash, same, walk, Typed};
use serde_json::{json, Value};
use std::collections::HashMap;

#[derive(Typed, Clone, Debug)]
struct Page {
    title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    width: Option<f64>,
    note: Option<u8>,
    blocks: Vec<Block>,
    index: HashMap<String, HashMap<i32, Vec<u8>>>,
    any: Value,
    #[hyperfly(skip)]
    cache: u64,
    #[hyperfly(via = "String")]
    letter: Letter,
}

#[derive(Typed, Clone, Debug)]
#[serde(tag = "kind")]
enum Block {
    Text { text: String },
    Break,
}

#[derive(Clone, Debug, Default)]
struct Letter(char);

impl From<Letter> for String {
    fn from(letter: Letter) -> String {
        letter.0.to_string()
    }
}

impl TryFrom<String> for Letter {
    type Error = ();
    fn try_from(text: String) -> Result<Letter, ()> {
        text.chars().next().map(Letter).ok_or(())
    }
}

fn page(names: impl IntoIterator<Item = usize>) -> Page {
    let inner = |name: usize| (0..20).map(|key| (key, vec![name as u8, 1])).collect();
    let index = names
        .into_iter()
        .map(|name| (format!("n{name}"), inner(name)));
    Page {
        title: "é".into(),
        width: Some(0.0),
        note: None,
        blocks: vec![Block::Text { text: "a".into() }, Block::Break],
        index: index.collect(),
        any: json!({"a": [1, 2.5], "b": null}),
        cache: 1,
        letter: Letter('x'),
    }
}

#[test]
fn the_order_of_a_map_does_not_count() {
    let left = page(0..30);
    // Another map has its own random order, and here another order of insertion as well.
    let right = page((0..30).rev());
    assert!(same(&left, &right));
    assert_eq!(hash(&left), hash(&right));
    assert!(same(&json!({"a": 1, "b": 2.0}), &json!({"b": 2, "a": 1.0})));
    assert_eq!(
        hash(&json!({"a": 1, "b": 2.0})),
        hash(&json!({"b": 2, "a": 1.0}))
    );
}

#[test]
fn every_field_that_travels_counts_and_no_other() {
    let base = page(0..3);
    let mut unsent = base.clone();
    unsent.cache = 2;
    unsent.width = Some(-0.0);
    assert!(same(&base, &unsent));
    assert_eq!(hash(&base), hash(&unsent));

    let changes: [fn(&mut Page); 14] = [
        |page| page.title.push('b'),
        |page| page.width = None,
        |page| page.width = Some(1.0),
        |page| page.note = Some(0),
        |page| page.note = Some(1),
        |page| page.any["b"] = json!(1),
        |page| page.any["b"] = json!(false),
        |page| page.blocks.swap(0, 1),
        |page| {
            page.blocks[1] = Block::Text {
                text: String::new(),
            }
        },
        |page| {
            page.index
                .get_mut("n1")
                .unwrap()
                .get_mut(&3)
                .unwrap()
                .push(0)
        },
        |page| {
            let one = page.index.remove("n1").unwrap();
            page.index.insert("n9".into(), one);
        },
        |page| {
            // Two values change places between two keys.
            let one = page.index.remove("n1").unwrap();
            let two = page.index.insert("n2".into(), one).unwrap();
            page.index.insert("n1".into(), two);
        },
        |page| page.any["a"][0] = json!("1"),
        |page| page.letter = Letter('y'),
    ];
    let mut hashes = vec![hash(&base)];
    for change in changes {
        let mut changed = base.clone();
        change(&mut changed);
        assert!(!same(&base, &changed), "{changed:?}");
        let hash = hash(&changed);
        assert!(!hashes.contains(&hash), "{changed:?}");
        hashes.push(hash);
    }
}

#[test]
fn numbers_of_json_differ_by_their_value() {
    let numbers = [
        json!(u64::MAX),
        json!(u64::MAX - 1),
        json!(i64::MAX as u64 + 1),
        json!(i64::MAX),
        json!(i64::MAX - 1),
        json!(-1),
        json!(-2),
        json!(i64::MIN),
        json!(0),
        json!(0.5),
        json!(null),
        json!(false),
        json!(""),
    ];
    for (at, left) in numbers.iter().enumerate() {
        for (other, right) in numbers.iter().enumerate() {
            assert_eq!(same(left, right), at == other, "{left} {right}");
            assert_eq!(hash(left) == hash(right), at == other, "{left} {right}");
            if let (Value::Number(left), Value::Number(right)) = (left, right) {
                assert_eq!(same(left, right), at == other, "{left} {right}");
                assert_eq!(hash(left) == hash(right), at == other, "{left} {right}");
            }
        }
    }
}

#[test]
fn a_hash_is_the_same_in_every_run() {
    // Worked out apart from the code, so that a stored hash stays good.
    assert_eq!(hash(&String::new()), 16_513_495_126_412_556_741);
    assert_eq!(hash(&vec![1u32, 2]), 6_177_862_793_832_642_080);
}

#[test]
fn a_walk_shows_the_value_in_wire_order() {
    let mut seen = Vec::new();
    let value = Page {
        index: HashMap::from([("k".into(), HashMap::from([(-1, vec![7])]))]),
        ..page([])
    };
    walk(&value, &mut |event| seen.push(format!("{event:?}")));
    let expected = [
        "Struct",
        "Field(0)",
        "Str(\"é\")",
        "Field(1)",
        "Float(0.0)",
        "Field(2)",
        "Null",
        "Field(3)",
        "Open(2)",
        "Variant(0)",
        "Struct",
        "Field(0)",
        "Str(\"a\")",
        "Close",
        "Variant(1)",
        "Struct",
        "Close",
        "Close",
        "Field(4)",
        "Open(1)",
        "Key(\"k\")",
        "Open(1)",
        "Key(\"-1\")",
        "Open(1)",
        "Unsigned(7)",
        "Close",
        "Close",
        "Close",
        "Field(5)",
        "Open(2)",
        "Key(\"a\")",
        "Open(2)",
        "Signed(1)",
        "Float(2.5)",
        "Close",
        "Key(\"b\")",
        "Null",
        "Close",
        "Field(6)",
        "Str(\"x\")",
        "Close",
    ];
    assert_eq!(seen, expected);
}
