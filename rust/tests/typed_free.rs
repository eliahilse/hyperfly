//! `hyperfly_core::Value` as a typed value: free JSON, held against the codec that is compiled from
//! the schema, which reads and writes the same type.

use hyperfly_core::typed::{from_value, hash, same, to_value, walk, Encode, Typed, TypedCodec};
use hyperfly_core::{Codec, CompileOptions, ErrorCode, Limits, Node, Plan, Value};
use std::collections::BTreeMap;

fn dynamic<T: Encode>() -> Codec {
    let options = CompileOptions::new().with_plan(Plan::Pooled);
    Codec::compile(TypedCodec::<T>::schema(), options).unwrap()
}

fn object<const N: usize>(entries: [(&str, Value); N]) -> Value {
    Value::Object(entries.map(|(name, value)| (name.to_owned(), value)).into())
}

fn text(value: &str) -> Value {
    Value::Str(value.to_owned())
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

    /// Any value, now and then one that no message can hold.
    fn value(&mut self, depth: usize) -> Value {
        const NAMES: [&str; 6] = ["", "a", "b", "é🚀", "name", "__proto__"];
        match self.below(if depth == 0 { 14 } else { 22 }) {
            0 => Value::Null,
            1 => Value::Bool(self.below(2) == 1),
            2..=4 => Value::Int(self.below(600) as i64 - 300),
            5 => Value::Int([1 << 53, (1 << 53) - 1, i64::MIN][self.below(3)]),
            6 | 7 => Value::Float(self.below(9) as f64 / 2.0),
            8 => Value::Float([-0.0, 1e300, 9_007_199_254_740_992.0][self.below(3)]),
            9 if self.below(20) == 0 => Value::Float(f64::NAN),
            10 if self.below(20) == 0 => Value::Bytes(vec![1]),
            9..=13 => text(NAMES[self.below(6)]),
            14..=17 => Value::Array((0..self.below(4)).map(|_| self.value(depth - 1)).collect()),
            _ => {
                let mut entries: Vec<(String, Value)> = Vec::new();
                for _ in 0..self.below(5) {
                    let name = NAMES[self.below(6)];
                    // Most objects are sound.
                    if self.below(30) == 0 || !entries.iter().any(|(other, _)| other == name) {
                        entries.push((name.to_owned(), self.value(depth - 1)));
                    }
                }
                Value::Object(entries)
            }
        }
    }
}

#[test]
fn both_codecs_write_and_refuse_the_same() {
    assert_eq!(TypedCodec::<Value>::schema(), Node::Json);
    let codec = TypedCodec::<Value>::new(Limits::default()).unwrap();
    let dynamic = dynamic::<Value>();
    let mut random = Random(0x9e37_79b9_7f4a_7c15);
    let (mut written, mut refused) = (0, BTreeMap::new());
    for _ in 0..30_000 {
        let value = random.value(4);
        match (codec.encode(&value), dynamic.encode(&value)) {
            (Ok(bytes), Ok(other)) => {
                assert_eq!(bytes, other, "{value:?}");
                let read = codec.decode(&bytes).unwrap();
                assert_eq!(read, dynamic.decode(&bytes).unwrap(), "{value:?}");
                assert!(same(&read, &value));
                assert_eq!(hash(&read), hash(&value));
                written += 1;
            }
            (Err(error), Err(other)) => {
                assert_eq!(error.code(), other.code(), "{value:?}");
                *refused.entry(error.code().as_str()).or_insert(0) += 1;
            }
            (one, other) => panic!("{one:?} and {other:?} for {value:?}"),
        }
    }
    let codes: Vec<_> = refused.keys().copied().collect();
    assert!(written > 20_000, "{written} {refused:?}");
    assert_eq!(codes, ["duplicate", "float", "type"]);
}

#[test]
fn both_codecs_read_and_refuse_the_same() {
    let codec = TypedCodec::<Vec<Value>>::new(Limits::default()).unwrap();
    let dynamic = dynamic::<Vec<Value>>();
    let agree = |body: &[u8]| {
        let (ours, other) = (codec.decode_body(body), dynamic.decode_body(body));
        match (ours, other) {
            (Ok(ours), Ok(other)) => assert_eq!(Value::Array(ours), other),
            (Err(ours), Err(other)) => assert_eq!(ours.code(), other.code(), "{body:?}"),
            (ours, other) => panic!("{ours:?} and {other:?} for {body:?}"),
        }
    };
    let mut random = Random(0x1234_5678_9abc_def1);
    for _ in 0..3_000 {
        let value: Vec<Value> = (0..3).map(|_| random.value(3)).collect();
        let Ok(body) = codec.encode_body(&value) else {
            continue;
        };
        agree(&body);
        for _ in 0..8 {
            let mut body = body.clone();
            let at = random.below(body.len());
            match random.below(3) {
                0 => body[at] = random.below(256) as u8,
                1 => body[at] = body[at].wrapping_add(1),
                _ => body.truncate(at),
            }
            agree(&body);
        }
    }
}

#[test]
fn an_object_keeps_its_order_and_has_no_name_twice() {
    let codec = TypedCodec::<Value>::new(Limits::default()).unwrap();
    for count in [2usize, 15, 16, 17, 18, 400] {
        // Names that are not in the order of their text.
        let names: Vec<String> = (0..count)
            .map(|at| (at * 7919 % 1009).to_string())
            .collect();
        let entry = |name: &String| (name.clone(), Value::Null);
        let value = Value::Object(names.iter().map(entry).collect());
        let bytes = codec.encode(&value).unwrap();
        assert_eq!(codec.decode(&bytes).unwrap(), value);
        for twice in [0, count / 2, count - 1] {
            let mut entries: Vec<_> = names.iter().map(entry).collect();
            entries.push(entry(&names[twice]));
            let value = Value::Object(entries);
            let error = codec.encode(&value).unwrap_err();
            assert_eq!(error.code(), ErrorCode::Duplicate);
            let place = format!("$[\"{}\"]: ", names[twice]);
            for error in [
                from_value::<Value>(&value).unwrap_err(),
                to_value::<Value>(&value).unwrap_err(),
            ] {
                assert_eq!(error.code(), ErrorCode::Duplicate);
                assert!(error.message().starts_with(&place), "{error}");
            }
        }
    }
    // The body of the object above with both names, which no encoder writes.
    let body = [7, 2, 2, 0, 1, 0, b'a', 1, 0, 0, 0];
    let error = codec.decode_body(&body).unwrap_err();
    assert_eq!(error.code(), ErrorCode::Duplicate);
}

#[test]
fn bytes_are_no_json() {
    let value = object([("data", Value::Bytes(vec![1]))]);
    let codec = TypedCodec::<Value>::new(Limits::default()).unwrap();
    assert_eq!(codec.encode(&value).unwrap_err().code(), ErrorCode::Type);
    assert_eq!(
        from_value::<Value>(&value).unwrap_err().to_string(),
        r#"type: $["data"]: the value does not fit the type"#
    );
    assert_eq!(
        to_value::<Value>(&value).unwrap_err().to_string(),
        r#"type: $["data"]: the value cannot be written"#
    );
    // As with a skipped variant, nothing is the same as what cannot be sent.
    assert!(!same(&value, &value));
}

#[test]
fn numbers_are_kept_outside_of_messages() {
    let value = Value::Array(vec![
        Value::Float(5.0),
        Value::Int(5),
        Value::Float(-0.0),
        object([("a", Value::Float(1e300))]),
    ]);
    let exact = |value: &Value| format!("{value:?}");
    assert_eq!(exact(&from_value::<Value>(&value).unwrap()), exact(&value));
    assert_eq!(exact(&to_value::<Value>(&value).unwrap()), exact(&value));
    let codec = TypedCodec::<Value>::new(Limits::default()).unwrap();
    let message = codec.decode(&codec.encode(&value).unwrap()).unwrap();
    let kept = object([("a", Value::Float(1e300))]);
    let integers = [5, 5, 0].map(Value::Int);
    assert_eq!(message, Value::Array([&integers[..], &[kept]].concat()));
}

#[test]
fn null_is_a_value_of_its_own() {
    fn through<T: Typed>(value: &T) -> T {
        let codec = TypedCodec::<T>::new(Limits::default()).unwrap();
        codec.decode(&codec.encode(value).unwrap()).unwrap()
    }
    assert_eq!(through(&vec![Value::Null]), [Value::Null]);
    // As serde has it, an option of free JSON reads null as `None`.
    assert_eq!(through(&Some(Value::Null)), None);
    assert_eq!(through(&Some(Value::Int(1))), Some(Value::Int(1)));
    assert_eq!(TypedCodec::<Option<Value>>::schema(), Node::Json);
    let mut events = Vec::new();
    walk(&object([("a", Value::Float(2.0))]), &mut |event| {
        events.push(format!("{event:?}"));
    });
    assert_eq!(events, ["Open(1)", "Key(\"a\")", "Signed(2)", "Close"]);
}

#[test]
fn free_json_that_is_too_deep_is_an_error() {
    let mut value = Value::Null;
    for _ in 0..100_000 {
        value = Value::Array(vec![value]);
    }
    let codec = TypedCodec::<Value>::new(Limits::default()).unwrap();
    assert_eq!(codec.encode(&value).unwrap_err().code(), ErrorCode::Depth);
    let codes = [
        from_value::<Value>(&value).unwrap_err().code(),
        to_value::<Value>(&value).unwrap_err().code(),
    ];
    assert_eq!(codes, [ErrorCode::Depth; 2]);
    // Dropping a value this deep takes more stack than a thread has.
    std::mem::forget(value);
}
