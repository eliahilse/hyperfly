//! What a user of the feature `json` can do with what is public, without serde.
#![cfg(all(feature = "json", feature = "derive"))]

use std::collections::BTreeMap;

use hyperfly_core::json::{
    from_str, from_str_with_depth, to_string, Kind, ReadJson, Refused, TextReader, WriteJson,
};
use hyperfly_core::typed::{from_value, Typed, TypedCodec};
use hyperfly_core::{ErrorCode, Limits, Value};

/// A value without a type that holds every integer serde_json holds and sorts its names.
#[derive(Clone, Debug, PartialEq)]
enum Free {
    Null,
    Bool(bool),
    Unsigned(u64),
    Negative(i64),
    Float(f64),
    Text(String),
    List(Vec<Free>),
    Object(BTreeMap<String, Free>),
}

impl ReadJson for Free {
    fn read_json(r: &mut TextReader<'_>) -> Result<Self, Refused> {
        Ok(match r.kind()? {
            Kind::Null => r.skip().map(|()| Free::Null)?,
            Kind::Bool => Free::Bool(bool::read_json(r)?),
            Kind::Text => Free::Text(r.text()?.into_owned()),
            Kind::Number => {
                let digits = r.number()?;
                if let Ok(number) = digits.parse() {
                    Free::Unsigned(number)
                } else if let Some(number) = digits.parse().ok().filter(|number| *number < 0) {
                    Free::Negative(number)
                } else {
                    let number = digits
                        .parse()
                        .ok()
                        .filter(|number: &f64| number.is_finite());
                    Free::Float(number.ok_or_else(|| r.refuse("too large for a number"))?)
                }
            }
            Kind::List => {
                let mut all = Vec::new();
                r.list(|r| Free::read_json(r).map(|one| all.push(one)))?;
                Free::List(all)
            }
            Kind::Object => {
                let mut all = BTreeMap::new();
                r.object(|r, name| {
                    all.insert(name.to_owned(), Free::read_json(r)?);
                    Ok(())
                })?;
                Free::Object(all)
            }
        })
    }
}

impl WriteJson for Free {
    fn write_json(&self, out: &mut String) {
        match self {
            Free::Null => out.push_str("null"),
            Free::Bool(value) => value.write_json(out),
            Free::Unsigned(value) => value.write_json(out),
            Free::Negative(value) => value.write_json(out),
            Free::Float(value) => value.write_json(out),
            Free::Text(value) => value.write_json(out),
            Free::List(value) => value.write_json(out),
            Free::Object(value) => value.write_json(out),
        }
    }
}

#[test]
fn a_free_value_can_be_written_outside() {
    for text in [
        "null",
        "-0",
        "-1",
        "18446744073709551615",
        "18446744073709551616",
        "1.0",
        "1e400",
        r#"[true,"\ud83d\ude00",{"b":[],"a":{},"b":1}]"#,
        r#"{"a":"\ud83d"}"#,
        "[1,]",
        "[",
        "nul",
        "",
    ] {
        let old = serde_json::from_str::<serde_json::Value>(text).ok();
        let new = from_str::<Free>(text).ok();
        assert_eq!(new.is_some(), old.is_some(), "{text}");
        if let (Some(mut old), Some(new)) = (old, new) {
            old.sort_all_objects();
            assert_eq!(to_string(&new), old.to_string(), "{text}");
        }
    }
    let deep = |depth| "[".repeat(depth) + &"]".repeat(depth);
    assert!(from_str::<Free>(&deep(127)).is_ok());
    let error = from_str::<Free>(&deep(128)).unwrap_err();
    assert_eq!(error.code(), ErrorCode::Depth);
    assert!(from_str_with_depth::<Free>(&deep(128), 128).is_ok());
    let error = from_str::<BTreeMap<String, Free>>(r#"{"a b": [1, 1e400]}"#).unwrap_err();
    let words = r#"$["a b"][1]: too large for a number at line 1 column 13"#;
    assert_eq!(error.message(), words);
}

mod base {
    pub mod again {
        pub use hyperfly_core as core;
    }
}

mod doubled {
    use super::*;

    pub fn write_json(value: &f64, out: &mut String) {
        (value * 2.0).write_json(out);
    }

    pub fn read_json(r: &mut TextReader<'_>) -> Result<f64, Refused> {
        f64::read_json(r).map(|value| value / 2.0)
    }
}

/// One line of derives for messages and for JSON text.
#[derive(Typed, WriteJson, ReadJson, Debug, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[hyperfly(crate = "crate::base::again::core")]
#[json(crate = "crate::base::again::core")]
struct Page {
    page_title: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    parts: Vec<Part>,
    #[json(with = "doubled")]
    width: f64,
}

#[derive(Typed, WriteJson, ReadJson, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "camelCase")]
enum Part {
    Line { from: f64, to: Option<f64> },
    Break,
}

#[test]
fn a_type_has_messages_and_json_at_once() {
    let text = r#"{"pageTitle":"A","parts":[{"kind":"line","from":0.5,"to":null},{"kind":"break"}],"width":3.0}"#;
    let page = from_str::<Page>(text).unwrap();
    assert_eq!(page.width, 1.5);
    assert_eq!(to_string(&page), text);
    let codec = TypedCodec::<Page>::new(Limits::default()).unwrap();
    assert_eq!(codec.decode(&codec.encode(&page).unwrap()).unwrap(), page);
    let value = from_str::<Value>(text).unwrap();
    assert_eq!(to_string(&value), text);
    let same = from_value::<Page>(&value).unwrap();
    assert_eq!((same.width, same.parts), (3.0, page.parts));
}

/// What is refused reads the same from both, so that a program treats both alike.
#[test]
fn errors_have_the_codes_of_from_value() {
    for (text, code, path) in [
        (
            r#"{"pageTitle":1,"width":1}"#,
            ErrorCode::Type,
            "$.pageTitle: ",
        ),
        (r#"{"pageTitle":""}"#, ErrorCode::Required, "$.width: "),
        (
            r#"{"pageTitle":"","width":1,"wide":1}"#,
            ErrorCode::Unknown,
            "$.wide: ",
        ),
        (
            r#"{"pageTitle":"","width":1,"parts":[{"kind":"curve"}]}"#,
            ErrorCode::Unknown,
            "$.parts[0].kind: ",
        ),
    ] {
        let from_text = from_str::<Page>(text).unwrap_err();
        let value = from_str::<Value>(text).unwrap();
        for error in [from_text, from_value::<Page>(&value).unwrap_err()] {
            assert_eq!(error.code(), code, "{error}");
            assert!(error.message().starts_with(path), "{error}");
        }
    }
    let error = from_str::<Page>(r#"{"wide":1}"#).unwrap_err();
    let words =
        "$.wide: no field has this name, only `pageTitle`, `parts`, `width` at line 1 column 2";
    assert_eq!(error.message(), words);
}
