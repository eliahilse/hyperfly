//! Against serde_json on the same types and texts: what is read, what is refused, what is written,
//! and where a refusal says that something is wrong.

mod cross;
mod derive;
mod held;

use std::cell::Cell;
use std::collections::BTreeMap;

use serde::de::{DeserializeOwned, IgnoredAny};
use serde::{Deserialize, Serialize};

use super::reader::{read_whole, NOTE_EVERY};
use super::record::WriteFields;
use super::*;
use crate::{Error, ErrorCode, Value};

thread_local! {
    /// How often a value was looked at without being read.
    pub(super) static CHECKS: Cell<usize> = const { Cell::new(0) };
    /// How many of them were kept in mind at most.
    pub(super) static NOTES: Cell<usize> = const { Cell::new(0) };
    /// How often the name of a field was read letter by letter.
    pub(super) static NAMES: Cell<usize> = const { Cell::new(0) };
}

impl ReadJson for IgnoredAny {
    fn read_json(r: &mut TextReader<'_>) -> std::result::Result<Self, Refused> {
        r.skip_field().map(|()| Self)
    }
}

/// What an error says: the path of the value, what is wrong, and the line and column.
fn said(error: &Error) -> (&str, &str, [usize; 2]) {
    let message = error.message();
    let (message, place) = message.rsplit_once(" at line ").expect("a place");
    let (line, column) = place.split_once(" column ").expect("a column");
    let place = [line, column].map(|number| number.parse().expect("a number"));
    assert!(message.starts_with('$'), "{message}");
    // a name may have such a sign in it
    let mut quoted = false;
    let mut end = 0;
    for (at, letter) in message.char_indices() {
        match letter {
            '"' if !message[..at].ends_with('\\') => quoted = !quoted,
            ':' if !quoted => {
                end = at;
                break;
            }
            _ => {}
        }
    }
    (&message[..end], &message[end + 2..], place)
}

/// Both refuse `text`. The words are our own, so this looks at what they have to be true to.
fn both_refuse(old: &serde_json::Error, new: &Error, text: &str) {
    let (_, why, [line, column]) = said(new);
    assert!(!why.is_empty(), "{text}");
    let lines: Vec<_> = text.split('\n').collect();
    let length = lines[line - 1].chars().count();
    assert!((1..=length + 1).contains(&column), "{text}: {new}");
    if new.code() == ErrorCode::Syntax {
        let broken = serde_json::from_str::<serde_json::Value>(text).is_err();
        assert!(broken, "{text} is JSON: {new}, serde {old}");
    }
}

/// Whether both read `text`, and the same.
fn both<T: DeserializeOwned + ReadJson + PartialEq + std::fmt::Debug>(text: &str) -> bool {
    match (serde_json::from_str::<T>(text), from_str::<T>(text)) {
        (Ok(old), Ok(new)) => {
            assert_eq!(new, old, "{text}");
            true
        }
        (Err(old), Err(new)) => {
            both_refuse(&old, &new, text);
            false
        }
        (old, new) => panic!("{text}\n ours  {new:?}\n serde {old:?}"),
    }
}

/// As [`both`], for what can be written and may not be compared.
fn beside<T: ReadJson + WriteJson + DeserializeOwned + Serialize>(text: &str) {
    match (serde_json::from_str::<T>(text), from_str::<T>(text)) {
        (Ok(old), Ok(new)) => {
            assert_eq!(
                to_string(&new),
                serde_json::to_string(&old).unwrap(),
                "{text}"
            );
        }
        (Err(old), Err(new)) => both_refuse(&old, &new, text),
        (old, new) => panic!("{text}: {} {}", new.is_ok(), old.is_ok()),
    }
}

/// The values of serde_json and our own one.
fn value_beside(text: &str) {
    beside::<serde_json::Value>(text);
    let old = serde_json::from_str::<serde_json::Value>(text);
    match (from_str::<Value>(text), old) {
        (Ok(new), Ok(old)) => assert_eq!(to_string(&new), old.to_string(), "{text}"),
        (Err(new), Ok(_)) => {
            let ours = [ErrorCode::Duplicate, ErrorCode::Range];
            assert!(ours.contains(&new.code()), "{text}: {new}");
        }
        (Err(_), Err(_)) => {}
        (Ok(new), Err(old)) => panic!("{text}: {new:?} {old}"),
    }
}

#[test]
fn numbers_keep_their_kind_and_sign() {
    for text in [
        "0",
        "-0",
        "0.0",
        "-0.0",
        "-0e5",
        "1.0",
        "1",
        "-1",
        "255",
        "256",
        "4294967296",
        "-9223372036854775808",
        "-9223372036854775809",
        "9223372036854775807",
        "9223372036854775808",
        "18446744073709551615",
        "18446744073709551616",
        "0.1",
        "1e21",
        "1.0000000596046448",
        "3.4028235e38",
        "1e39",
        "5e-324",
        "-1e-500",
        "1.7976931348623157e308",
        "1e309",
        "-1e999999999999",
        "1e-999999999999",
        "00",
        "-01",
        "+1",
        ".3",
        "0.",
        "1e",
        "1e+",
        "--2",
        "NaN",
        "Infinity",
        "",
        "2 3",
    ] {
        value_beside(text);
        beside::<u8>(text);
        beside::<u32>(text);
        beside::<i64>(text);
        beside::<u64>(text);
        beside::<f32>(text);
        beside::<f64>(text);
    }
}

#[test]
fn our_value_holds_what_it_can() {
    for (text, value) in [
        ("1", Value::Int(1)),
        ("-9223372036854775808", Value::Int(i64::MIN)),
        ("1.0", Value::Float(1.0)),
        ("1e0", Value::Float(1.0)),
        ("\"\\u00e9\"", Value::Str("é".into())),
        (
            r#"{"b":null,"a":[true]}"#,
            Value::Object(vec![
                ("b".into(), Value::Null),
                ("a".into(), Value::Array(vec![Value::Bool(true)])),
            ]),
        ),
    ] {
        assert_eq!(from_str::<Value>(text).unwrap(), value, "{text}");
    }
    let zero = from_str::<Value>("-0").unwrap();
    assert!(matches!(zero, Value::Float(zero) if zero.to_bits() == (-0.0_f64).to_bits()));
    for number in ["9223372036854775808", "-9223372036854775809", "1e999"] {
        let error = from_str::<Value>(number).unwrap_err();
        assert_eq!(error.code(), ErrorCode::Range, "{error}");
    }
    let error = from_str::<Value>(r#"[{"a":1,"b":2,"a":3}]"#).unwrap_err();
    assert_eq!(error.code(), ErrorCode::Duplicate);
    let words = "$[0]: the name `a` is there twice at line 1 column 2";
    assert_eq!(error.message(), words);
    for (bytes, text) in [
        (&b""[..], r#""""#),
        (b"f", r#""Zg==""#),
        (b"fo", r#""Zm8=""#),
        (b"foo", r#""Zm9v""#),
        (b"foob\xff\xfe", r#""Zm9vYv/+""#),
    ] {
        assert_eq!(to_string(&Value::Bytes(bytes.to_vec())), text);
    }
    assert_eq!(to_string(&Value::Float(f64::NAN)), "null");
}

fn float_beside<T: WriteJson + Serialize + ReadJson + Copy + std::fmt::Debug>(number: T) {
    let text = serde_json::to_string(&number).unwrap();
    assert_eq!(to_string(&number), text, "{number:?}");
    if text != "null" {
        assert_eq!(to_string(&from_str::<T>(&text).unwrap()), text);
    }
}

#[test]
fn float_digits_match_at_boundaries_subnormals_and_ties() {
    for number in [
        0.0_f32,
        -0.0,
        0.1,
        f32::MIN_POSITIVE,
        f32::from_bits(1),
        f32::MAX,
        f32::NAN,
        f32::INFINITY,
        f32::NEG_INFINITY,
    ] {
        float_beside(number);
    }
    for number in [
        0.0_f64,
        -0.0,
        0.1,
        f64::MIN_POSITIVE,
        f64::from_bits(1),
        f64::MAX,
        f64::NAN,
        f64::INFINITY,
        f64::NEG_INFINITY,
    ] {
        float_beside(number);
    }
    for power in -45..=38 {
        let n = format!("1e{power}").parse::<f32>().unwrap();
        for v in [n.next_down(), n, n.next_up()] {
            float_beside(v);
            float_beside(-v);
        }
    }
    for power in 1..32 {
        for part in (1_u16..1024).step_by(2) {
            float_beside(f32::from(part) / 2f32.powi(power));
        }
    }
    // decimals next to the middle between two neighbours, where the last bit decides
    for step in 0..4_000 {
        let low = 4.0_f32 + step as f32 * 2f32.powi(-21);
        let middle = (f64::from(low) + f64::from(low.next_up())) / 2.0;
        beside::<f32>(&format!("{middle:.15}"));
    }
    let mut bits = 1_u64;
    for _ in 0..20_000 {
        bits ^= bits << 13;
        bits ^= bits >> 7;
        bits ^= bits << 17;
        float_beside(f32::from_bits(bits as u32));
        float_beside(f64::from_bits(bits));
    }
}

#[test]
fn strings_and_the_last_entry_of_a_name() {
    for text in [
        r#" { "b": [], "a": 3, "\u0062": [{"x": -0, "x": true}, null]} "#,
        r#""\u0000\b\f\r\t\n\\\"\/\u007f""#,
        r#""\ud83d\ude00""#,
        r#""\ud83d""#,
        r#""\ud83d\ud83d""#,
        r#""\ud83d\n\ude00""#,
        r#""\ud83d\u""#,
        r#""\ud83d\udzzz""#,
        r#""\udc00""#,
        r#""\ude00\ud83d""#,
        r#""\ud800\u0061""#,
        r#""\u123""#,
        r#""\uZZZZ""#,
        r#""\u+123""#,
        r#""\u12é""#,
        r#""\é""#,
        r#""\"#,
        r#""\u"#,
        r#""\u12"#,
        "\"\n\"",
        "\"\u{1f}\"",
        "\"\u{7f}\u{80}\u{2028}\"",
        "\"abc",
        "[] []",
        r#"{"x":0,}"#,
        r#"{"x" 2}"#,
        r#"{"x":1e309,"x":2}"#,
        "[,]",
        "[1,]",
        "false!",
        r#"{"a":[true,"أهلاً",0.125,null],"🌱":{}}"#,
    ] {
        value_beside(text);
        beside::<String>(text);
        beside::<Known>(&format!(r#"{{"id":1,"later":{text}}}"#));
    }
    for letter in (0..=0x3000).filter_map(char::from_u32) {
        let text = format!("12345678{letter}\u{1}{letter}1234567{letter}");
        assert_eq!(to_string(&text), serde_json::to_string(&text).unwrap());
        beside::<String>(&to_string(&text));
        beside::<String>(&format!("\"1234567{letter}8\""));
    }
    let text = r#"{"z":[0,255],"a":[1],"z":[2],"\"\\":[]}"#;
    beside::<BTreeMap<String, Box<Vec<u8>>>>(text);
    beside::<BTreeMap<String, Box<Vec<u8>>>>(r#"{"a":[256]}"#);
}

#[test]
fn depth_limit_counts_objects_and_lists_together() {
    for depth in [1, 126, 127, 128, 129] {
        let mut text = String::from("0");
        for i in 0..depth {
            text = if i % 2 == 0 {
                format!("[{text}]")
            } else {
                format!(r#"{{"x":{text}}}"#)
            };
        }
        value_beside(&text);
        let skipped = read_whole(&text, |r| r.skip());
        assert_eq!(skipped.is_ok(), depth < 128);
        if let Err(error) = skipped {
            assert_eq!(error.code(), ErrorCode::Depth);
        }
    }
}

/// Reads its fields by hand.
#[derive(Serialize, Deserialize, WriteJson)]
#[serde(deny_unknown_fields)]
struct Request {
    id: u32,
    text: Option<String>,
    #[serde(default)]
    flag: bool,
}

impl ReadJson for Request {
    fn read_json(r: &mut TextReader<'_>) -> std::result::Result<Self, Refused> {
        fn put<T: ReadJson>(
            slot: &mut Option<T>,
            r: &mut TextReader<'_>,
        ) -> std::result::Result<(), Refused> {
            match slot.replace(T::read_json(r)?) {
                Some(_) => Err(r.refuse("a name that is there twice")),
                None => Ok(()),
            }
        }
        let (mut id, mut text, mut flag) = (None, None, None);
        r.object(|r, name| match name {
            "id" => put(&mut id, r),
            "text" => put(&mut text, r),
            "flag" => put(&mut flag, r),
            _ => Err(r.refuse("a name nobody knows")),
        })?;
        Ok(Self {
            id: id.ok_or_else(|| r.refuse("no id"))?,
            text: text.flatten(),
            flag: flag.unwrap_or_default(),
        })
    }
}

#[test]
fn readers_by_hand_say_what_they_refuse() {
    for text in [
        r#"{"id":1}"#,
        r#"{"text":null,"id":2}"#,
        r#"{"id":1,"\u0069d":2}"#,
        r#"{"id":1,"text":null,"text":"x"}"#,
        r#"{"extra":true,"id":0}"#,
        r#"{"flag":null,"id":1}"#,
        r#"{"text":"x"}"#,
    ] {
        beside::<Request>(text);
    }
    for (text, words) in [
        (
            r#"[{"id":1,"id":22}]"#,
            "$[0].id: a name that is there twice at line 1 column 15",
        ),
        (
            "[{\n \"extra\" :  true}]",
            "$[0].extra: a name nobody knows at line 2 column 13",
        ),
        (r#"[ { } ]"#, "$[0]: no id at line 1 column 3"),
        (
            r#"[{"id":"é"}]"#,
            "$[0].id: expected u32, found \"é\" at line 1 column 8",
        ),
    ] {
        let error = from_str::<Vec<Request>>(text).err().unwrap();
        assert_eq!(error.message(), words, "{text}");
    }
}

#[derive(Serialize, Deserialize, WriteJson, ReadJson)]
struct Known {
    id: u32,
}

#[test]
fn a_field_nobody_knows_is_skipped_however_deep_it_is() {
    let deep = format!("{}null{}", "[".repeat(100_000), "]".repeat(100_000));
    for field in [
        "null",
        "-1.5e400",
        r#""\ud800 \u05d0 \n""#,
        r#"{"\udfff":[42,true,{}],"k":[]}"#,
        r#"[ [ ] , { } , false ]"#,
        &deep,
        "nul",
        "01",
        "[0,]",
        "[1,2}",
        r#"{"x":0,}"#,
        r#"{"x" 0}"#,
        r#"{1:0}"#,
        r#""\ud80x""#,
        r#""\q""#,
        "\"a\nb\"",
        &deep[1..],
        "",
    ] {
        beside::<Known>(&format!(r#"{{"id":1,"later":{field}}}"#));
        beside::<Known>(&format!(r#"{{ "later" : {field} , "id":1}}"#));
    }
}

/// Tries one type and then another, by hand.
#[derive(Serialize, Deserialize, WriteJson)]
#[serde(untagged)]
enum Media {
    Bytes(Vec<u8>),
    Names(Vec<String>),
}

impl ReadJson for Media {
    fn read_json(r: &mut TextReader<'_>) -> std::result::Result<Self, Refused> {
        match r.attempt(Vec::read_json) {
            Some(bytes) => Ok(Self::Bytes(bytes)),
            None => Vec::read_json(r).map(Self::Names),
        }
    }
}

/// A tenth of a second where each of them is looked at once.
#[test]
fn a_long_list_of_failed_attempts_reads_in_one_go() {
    let text = format!("[{}[\"x\"]]", "[\"x\"],".repeat(200_000));
    beside::<Vec<Media>>(&text);
}

#[test]
fn numbers_as_names_and_what_is_passed_over() {
    assert!(read_whole(r#"{"id":1,"extra":1e400}"#, |r| r.skip_field()).is_ok());
    assert!(read_whole(r#"{"id":1,"extra":1e400}"#, |r| r.skip()).is_err());
    for text in [
        r#"{"\u0031":2}"#,
        r#"{"1\u0031":5}"#,
        r#"{"1":5}"#,
        r#"{" 1":5}"#,
        r#"{"1 ":5}"#,
        r#"{"01":5}"#,
        r#"{"":5}"#,
        r#"{"-":5}"#,
        r#"{"-0":5}"#,
        r#"{"1.0":5}"#,
        r#"{"1e0":5}"#,
        r#"{"4294967296":5}"#,
    ] {
        both::<BTreeMap<u32, u8>>(text);
        both::<BTreeMap<i8, u8>>(text);
    }
    // serde_json rounds it twice
    let number = "-9223372586610589697";
    let old = serde_json::from_str::<f32>(number).unwrap();
    assert_ne!(number.parse(), Ok(old));
    assert_eq!(from_str::<f32>(number).unwrap(), old);
}

/// Literal digits: the writer that serde_json has is the one that is used here, so the two of them
/// beside each other could not tell.
#[test]
fn digits_of_floats_are_these() {
    for (number, text) in [
        (0.1_f32, "0.1"),
        (-0.0, "-0.0"),
        (1.0, "1.0"),
        (15.066_667, "15.066667"),
        (35.066_666, "35.066666"),
        (1.0 / 3.0, "0.33333334"),
        (16_777_216.0, "16777216.0"),
        (123_456_790.0, "123456790.0"),
        (1e-5, "0.00001"),
        (1e-7, "1e-7"),
        (1e13, "1e+13"),
        (f32::MAX, "3.4028235e+38"),
        (f32::MIN_POSITIVE, "1.1754944e-38"),
        (f32::from_bits(1), "1e-45"),
        (f32::NAN, "null"),
    ] {
        assert_eq!(to_string(&number), text);
    }
    for (number, text) in [
        (0.1_f64, "0.1"),
        (-0.0, "-0.0"),
        (1.0 / 3.0, "0.3333333333333333"),
        (9_007_199_254_740_993.0, "9007199254740992.0"),
        (1e-5, "0.00001"),
        (1e-7, "1e-7"),
        (1e15, "1000000000000000.0"),
        (1e16, "1e+16"),
        (1e21, "1e+21"),
        (5e-324, "5e-324"),
        (f64::MAX, "1.7976931348623157e+308"),
        (f64::INFINITY, "null"),
    ] {
        assert_eq!(to_string(&number), text);
    }
}

#[test]
fn deep_text_opens_as_deep_as_the_caller_says() {
    #[derive(Debug, PartialEq, WriteJson, ReadJson)]
    struct Deep {
        inner: Vec<Deep>,
    }
    let nested = |depth: usize| {
        format!(
            "{}{{\"inner\":[]}}{}",
            "{\"inner\":[".repeat(depth),
            "]}".repeat(depth)
        )
    };
    // each level is an object and a list
    assert!(from_str::<Deep>(&nested(62)).is_ok());
    assert!(from_str::<Deep>(&nested(63)).is_err());
    let deep = from_str_with_depth::<Deep>(&nested(300), 602).unwrap();
    assert_eq!(to_string(&deep), nested(300));
    let error = from_str_with_depth::<Deep>(&nested(300), 601).unwrap_err();
    assert_eq!(error.code(), ErrorCode::Depth, "{error}");
    assert_eq!(from_str_with_depth::<u8>("1", 0).unwrap(), 1);
    assert!(from_str_with_depth::<Vec<u8>>("[]", 0).is_err());
    assert!(from_str_with_depth::<Vec<u8>>("[]", 1).is_ok());
    assert!(from_str_with_depth::<Vec<u8>>("[]", u32::MAX).is_ok());
}

/// A reader by hand that goes on behind a refusal finds the reader in one piece.
#[test]
fn a_reader_goes_on_behind_any_refusal() {
    for text in [
        r#""\u12é456789""#,
        "\"é\\é\"",
        "\"\\ud800é\"",
        "[[[[",
        "-é",
        "1.é",
        "{\"é",
        "\"\\",
        "\"\\u",
        "é",
        "nulé",
        "",
    ] {
        for depth in [0, 1, 127] {
            let mut r = TextReader::new(text, depth);
            for _ in 0..3 {
                let _ = r.list(|r| r.skip());
                let _ = r.object(|r, _| r.skip());
                let _ = (r.text(), r.number(), r.kind(), r.skip(), r.skip_field());
                let _ = (
                    bool::read_json(&mut r),
                    f32::read_json(&mut r),
                    u8::read_json(&mut r),
                );
                let _ = (
                    r.attempt(Vec::<Known>::read_json),
                    BTreeMap::<u8, u8>::read_json(&mut r),
                );
                let _ = r.list(|_| Ok(()));
            }
            r.refuse("done").into_error_of(r);
        }
    }
}

impl Refused {
    fn into_error_of(self, r: TextReader<'_>) {
        assert!(!r.into_error().message().is_empty());
    }
}
