//! `or_missing`, `keep_null` and `required` beside the functions that users write for serde to get the
//! same: one type has both, and every text goes through both.

use serde::de::IgnoredAny;
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::BTreeMap;

use super::derive::*;
use super::{both, from_str, to_string, ReadJson, WriteJson};
use crate::{ErrorCode, Value};

#[derive(Deserialize)]
#[serde(untagged)]
enum Field<T> {
    Known(T),
    Other(IgnoredAny),
}

/// What fits, and otherwise none. Null is a value where `T` has one.
fn field<'de, D: Deserializer<'de>, T: Deserialize<'de>>(from: D) -> Result<Option<T>, D::Error> {
    Ok(match Field::deserialize(from)? {
        Field::Known(value) => Some(value),
        Field::Other(_) => None,
    })
}

/// As [`field`], where a list never fits.
fn object<'de, D: Deserializer<'de>, T: Deserialize<'de>>(from: D) -> Result<Option<T>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    #[allow(dead_code)] // that it is a list is all
    enum Record<T> {
        List(Vec<IgnoredAny>),
        Item(T),
        Other(IgnoredAny),
    }
    Ok(match Record::deserialize(from)? {
        Record::Item(item) => Some(item),
        Record::List(_) | Record::Other(_) => None,
    })
}

fn optional_object<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    from: D,
) -> Result<Option<T>, D::Error> {
    object::<D, Option<T>>(from).map(Option::flatten)
}

fn optional_field<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    from: D,
) -> Result<Option<T>, D::Error> {
    field::<D, Option<T>>(from).map(Option::flatten)
}

/// The value that fits, or the one it has without.
fn or_default<'de, D: Deserializer<'de>, T: Deserialize<'de> + Default>(
    from: D,
) -> Result<T, D::Error> {
    field(from).map(Option::unwrap_or_default)
}

fn required_option<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    from: D,
) -> Result<Option<T>, D::Error> {
    Option::deserialize(from)
}

/// Null is a value of `T`, or an error.
fn present<'de, D: Deserializer<'de>, T: Deserialize<'de>>(from: D) -> Result<Option<T>, D::Error> {
    T::deserialize(from).map(Some)
}

/// What their functions read from the buffer of an untagged enum, where serde takes and refuses other
/// things than in the type itself. A word reads the type as it reads without one: see
/// [`a_word_reads_what_the_type_reads`].
fn reads_as_a_buffer(text: &str, behind_a_tag: bool) -> bool {
    let too_large = text.contains("e400") || text.contains("1e39");
    // an `f32` goes by way of an `f64` there
    let between_two = text.contains("1.0000000596") || text.contains("4.00000023841");
    // behind a tag an empty object is the value of a variant without one, but not in a second buffer
    let empty = || {
        text.split_ascii_whitespace()
            .collect::<String>()
            .contains(":{}")
    };
    let number_as_a_name = ["urn", "ype"].iter().any(|name| {
        text.match_indices(name).any(|(at, _)| {
            let rest = text[at + 3..].trim_start_matches(['"', ':', ' ', '\n', '\r', '\t']);
            rest.starts_with(|first: char| first.is_ascii_digit())
        })
    });
    let odd = too_large || between_two || number_as_a_name || text.contains("\\ud");
    odd || behind_a_tag && empty()
}

macro_rules! with_words {
    ($($name:ident: $ty:ty, $option:literal, $both:literal, $default:literal, $texts:expr;)+) => {$(
        #[test]
        fn $name() {
            /// Missing fields are none or the default.
            #[derive(Debug, Default, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
            #[serde(default, rename_all = "camelCase")]
            struct Words {
                #[serde(deserialize_with = $option)]
                #[json(or_missing)]
                the_option: Option<$ty>,
                #[serde(deserialize_with = $both, skip_serializing_if = "Option::is_none")]
                #[json(or_missing, keep_null)]
                both: Option<Option<$ty>>,
                #[serde(deserialize_with = "present", skip_serializing_if = "Option::is_none")]
                #[json(keep_null)]
                null: Option<Option<$ty>>,
                // a value without `Option` takes the default of its own, null included
                #[serde(default, deserialize_with = $default)]
                #[json(default, or_missing)]
                value: Kept<$ty>,
                last: u8,
            }
            /// The field has to be there.
            #[derive(Debug, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
            struct Strict {
                #[serde(deserialize_with = "required_option")]
                #[json(required)]
                the_option: Option<$ty>,
                free: Option<u8>,
            }
            let mut texts = Vec::new();
            for value in $texts.iter().chain(ODD) {
                for name in ["theOption", "both", "null", "value"] {
                    for text in [
                        format!(r#"{{"{name}":{value}}}"#),
                        format!(r#"{{"last":1,"{name}": {value} ,"other":{value}}}"#),
                        format!(r#"{{"{name}":{value},"{name}":{value}}}"#),
                        format!(r#"{{"{name}":"no such value","{name}":{value}}}"#),
                        format!(r#"[{value},{value}]"#),
                    ] {
                        beside::<Words>(&text);
                        beside::<Vec<Words>>(&format!("[{text},{text}]"));
                    }
                }
                for text in [
                    format!(r#"{{"the_option":{value}}}"#),
                    format!(r#"{{"free":1,"the_option":{value}}}"#),
                    format!(r#"{{"the_option":{value},"the_option":{value}}}"#),
                    format!("[{value},1]"),
                ] {
                    beside::<Strict>(&text);
                }
            }
            for text in ["{}", "[]", r#"{"free":1}"#, r#"{"last":2}"#] {
                beside::<Words>(text);
                beside::<Strict>(text);
            }
            for value in $texts {
                texts.push(format!(
                    r#"{{"theOption":{value},"both":{value},"null":{value},"value":{value},"last":1}}"#
                ));
            }
            texts.push(r#"{"theOption":null,"both":null,"null":null}"#.to_owned());
            let texts: Vec<_> = texts.iter().map(String::as_str).collect();
            bend_and_judge_but::<Words>(&texts, 6_000, reads_as_a_buffer);
            bend_and_judge::<Strict>(&[r#"{"the_option":null,"free":1}"#], 2_000);
        }
    )+};
}

/// Values that fit few types, and texts that are no JSON or none that is read.
const ODD: &[&str] = &[
    "null",
    "true",
    "7",
    "-1",
    "1.5",
    "300",
    "\"\"",
    "\"a\"",
    "[]",
    "[1]",
    "[1,2]",
    "{}",
    "{\"a\":1}",
    "{\"a\":\"x\"}",
    "{\"a\":1,\"a\":2}",
    "[[[]]]",
    "1e400",
    "[1e400]",
    "\"\\ud800\"",
    "{\"a\":1e400}",
    "nul",
    "",
    "[1",
    "[1,]",
    "{\"a\"}",
    "01",
    "\"a",
];

/// Any value, and one of its own where there is none.
#[derive(Debug, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
#[serde(transparent)]
struct Kept<T>(Option<T>);

impl<T> Default for Kept<T> {
    fn default() -> Self {
        Self(None)
    }
}

/// As [`object`], where there is a default.
fn object_or_default<'de, D: Deserializer<'de>, T: Deserialize<'de> + Default>(
    from: D,
) -> Result<T, D::Error> {
    object(from).map(Option::unwrap_or_default)
}

with_words! {
    small_numbers: u8, "optional_field", "field", "or_default", ["0", "255"];
    numbers: f64, "optional_field", "field", "or_default", ["0.5", "3"];
    texts: String, "optional_field", "field", "or_default", ["\"b\""];
    flags: bool, "optional_field", "field", "or_default", ["false"];
    words: Shade, "optional_field", "field", "or_default", ["\"center\"", "{\"LIGHT\":null}"];
    lists: Vec<u8>, "optional_field", "field", "or_default", ["[1,2]", "[]"];
    lists_of_objects: Vec<One>, "optional_field", "field", "or_default", ["[{\"a\":1}]", "[[1]]"];
    pairs: (u8, String), "optional_field", "field", "or_default", ["[1,\"a\"]"];
    maps: BTreeMap<String, u8>, "optional_field", "field", "or_default", ["{\"a\":1}"];
    untagged: Any, "optional_field", "field", "or_default", ["[1,\"a\"]", "{\"x\":1}"];
    free: serde_json::Value, "optional_field", "field", "or_default", ["[1,{\"b\":null}]"];
    objects: One, "optional_object", "object", "object_or_default", ["{\"a\":1}"];
    objects_in_a_box: Box<Two>, "optional_object", "object", "object_or_default", ["{\"b\":\"x\"}"];
    objects_by_a_name: Clear, "optional_field", "field", "or_default", ["{\"a\":0.5}"];
    ranges: std::ops::Range<u8>, "optional_object", "object", "object_or_default", ["{\"start\":1,\"end\":2}"];
    tagged: Turn, "optional_object", "object", "object_or_default", ["{\"turn\":\"half\"}", "{\"id\":1,\"turn\":\"full\"}"];
    beside_their_name: Bullet, "optional_object", "object", "object_or_default", ["{\"type\":\"may\"}", "{\"value\":1.5,\"type\":\"percent\"}"];
}

/// Literal answers, so that both sides cannot be wrong in the same way.
#[test]
fn what_the_words_mean() {
    #[derive(Debug, PartialEq, WriteJson, ReadJson)]
    struct Words {
        #[json(or_missing)]
        option: Option<One>,
        #[json(or_missing, default = "nine")]
        nine: u8,
        #[json(or_missing, default = "some_nine")]
        some: Option<u8>,
        #[json(or_missing, keep_null)]
        both: Option<Option<One>>,
        #[json(keep_null)]
        null: Option<Option<u8>>,
        #[json(keep_null)]
        free: Option<Value>,
    }
    fn nine() -> u8 {
        9
    }
    fn some_nine() -> Option<u8> {
        Some(9)
    }
    let words = |option, nine, some, both, null, free| Words {
        option,
        nine,
        some,
        both,
        null,
        free,
    };
    for (text, value) in [
        ("{}", words(None, 9, Some(9), None, None, None)),
        (
            r#"{"option":{"a":1},"nine":1,"some":1,"both":{"a":1},"null":1,"free":1}"#,
            words(
                Some(one()),
                1,
                Some(1),
                Some(Some(one())),
                Some(Some(1)),
                Some(Value::Int(1)),
            ),
        ),
        (
            r#"{"option":[1],"nine":"x","some":"x","both":[1]}"#,
            words(None, 9, Some(9), None, None, None),
        ),
        (
            r#"{"option":null,"nine":null,"some":null,"both":null,"null":null,"free":null}"#,
            words(None, 9, None, Some(None), Some(None), Some(Value::Null)),
        ),
    ] {
        assert_eq!(from_str::<Words>(text).unwrap(), value, "{text}");
        // what is written reads as the same again: only what is not there is left out
        assert_eq!(
            from_str::<Words>(&to_string(&value)).unwrap(),
            value,
            "{text}"
        );
    }
    let nothing = to_string(&words(None, 9, None, None, None, None));
    assert_eq!(nothing, r#"{"option":null,"nine":9,"some":null}"#);
    let null = to_string(&words(
        None,
        9,
        None,
        Some(None),
        Some(None),
        Some(Value::Null),
    ));
    let text = r#"{"option":null,"nine":9,"some":null,"both":null,"null":null,"free":null}"#;
    assert_eq!(null, text);
    for (text, code, words) in [
        (
            r#"{"option":[1e400]}"#,
            ErrorCode::Range,
            "$.option[0]: the number is too large at line 1 column 12",
        ),
        (
            r#"{"option":{"a":!}}"#,
            ErrorCode::Syntax,
            "$.option.a: expected a value at line 1 column 16",
        ),
        (
            r#"{"option":"x","option":{"a":1}}"#,
            ErrorCode::Duplicate,
            "$.option: the field is there twice at line 1 column 24",
        ),
        (
            r#"{"null":"x"}"#,
            ErrorCode::Type,
            r#"$.null: expected u8, found "x" at line 1 column 9"#,
        ),
    ] {
        let error = from_str::<Words>(text).unwrap_err();
        assert_eq!((error.code(), error.message()), (code, words), "{text}");
    }
    let deep = format!(r#"{{"option":{}{}}}"#, "[".repeat(127), "]".repeat(127));
    assert_eq!(
        from_str::<Words>(&deep).unwrap_err().code(),
        ErrorCode::Depth
    );
}

fn one() -> One {
    from_str(r#"{"a":1}"#).unwrap()
}

/// What a type takes without a word fits, and nothing else does.
#[test]
fn a_word_reads_what_the_type_reads() {
    fn reads<T: ReadJson + PartialEq + std::fmt::Debug>(value: &str, fits: bool) {
        #[derive(Debug, PartialEq, ReadJson)]
        struct Word<T> {
            #[json(or_missing)]
            x: Option<T>,
        }
        let plain = from_str::<T>(value).ok();
        assert_eq!(plain.is_some(), fits, "{value}");
        let word = from_str::<Word<T>>(&format!("{{\"x\":{value}}}")).unwrap();
        assert_eq!(word.x, plain, "{value}");
    }
    reads::<BTreeMap<u8, u8>>(r#"{"1":2}"#, true);
    reads::<f32>("1e39", false);
    reads::<f32>("4.000000238418579", true);
    reads::<f32>("1.0000000596046448", true);
    reads::<Turn>(r#"{"turn":1}"#, false);
    reads::<Turn>(r#"{"turn":"half"}"#, true);
    reads::<One>(r#"{"a":1,"more":[1e400,"\ud800"]}"#, true);
}

/// The type of a field may be a parameter.
#[test]
fn words_on_a_parameter() {
    #[derive(Debug, PartialEq, WriteJson, ReadJson)]
    struct Of<T> {
        #[json(or_missing, keep_null)]
        x: Option<Option<T>>,
        #[json(or_missing, default)]
        y: T,
        #[json(required)]
        z: Option<T>,
    }
    let read = from_str::<Of<One>>(r#"{"x":null,"y":[3],"z":{"a":1}}"#).unwrap();
    assert_eq!(
        (read.x, read.y, read.z),
        (Some(None), One::default(), Some(one()))
    );
    let read = from_str::<Of<Vec<u8>>>(r#"{"x":{},"y":[3],"z":null}"#).unwrap();
    assert_eq!((read.x, read.y, read.z), (None, vec![3], None));
}

#[test]
fn words_inside_of_enums() {
    #[derive(Debug, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
    #[serde(tag = "t")]
    enum Inside {
        R {
            #[serde(default, deserialize_with = "optional_object")]
            #[json(or_missing)]
            x: Option<One>,
            #[serde(
                default,
                deserialize_with = "present",
                skip_serializing_if = "Option::is_none"
            )]
            #[json(keep_null)]
            y: Option<Option<u8>>,
            #[serde(deserialize_with = "required_option")]
            #[json(required)]
            z: Option<u8>,
        },
    }
    judge::<Inside>(&[
        r#"{"t":"R","x":{"a":1},"y":null,"z":null}"#,
        r#"{"x":[1],"z":1,"t":"R"}"#,
        r#"["R",null,null,null]"#,
    ]);
    // in a list a field that has to be there is missing by its place
    assert!(!both::<Inside>(r#"["R",null,null]"#));
}
