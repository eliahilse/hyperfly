//! What serde_json holds apart from the text before it knows its type: readers by hand in such a
//! place, types with parameters, free values, and how often a value is looked at.

use std::collections::BTreeMap;
use std::fmt;
use std::marker::PhantomData;

use serde::de::{DeserializeOwned, IgnoredAny, MapAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};

use super::derive::*;
use super::{
    from_deep_text, from_placeless_text, from_text, from_value, missing, to_text, ReadJson,
    TextReader, WriteJson, CHECKS, NOTES, PLACES,
};

/// Both sides read it by hand: the last value of a name counts, and other names are passed over.
#[derive(Debug, PartialEq, Serialize, WriteJson)]
pub struct ByHand {
    id: String,
    more: Option<Vec<String>>,
}

impl ReadJson for ByHand {
    fn read(r: &mut TextReader<'_>) -> Result<Self, String> {
        let (mut id, mut more) = (None, None);
        r.record(|r, name| {
            match name {
                "id" => id = Some(String::read(r)?),
                "more" => more = Some(Vec::read(r)?),
                _ => r.skip_field(name)?,
            }
            Ok(())
        })?;
        let id = id.ok_or_else(|| missing("id"))?;
        Ok(Self { id, more })
    }
}

impl<'de> Deserialize<'de> for ByHand {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        struct Fields;
        impl<'de> Visitor<'de> for Fields {
            type Value = (Option<String>, Option<Vec<String>>);

            fn expecting(&self, to: &mut fmt::Formatter<'_>) -> fmt::Result {
                to.write_str("a map")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let (mut id, mut more) = (None, None);
                while let Some(name) = map.next_key::<String>()? {
                    match name.as_str() {
                        "id" => id = Some(map.next_value()?),
                        "more" => more = Some(map.next_value()?),
                        _ => drop(map.next_value::<IgnoredAny>()?),
                    }
                }
                Ok((id, more))
            }
        }
        let (id, more) = from.deserialize_map(Fields)?;
        let id = id.ok_or_else(|| serde::de::Error::missing_field("id"))?;
        Ok(Self { id, more })
    }
}

/// As [`ByHand`], with the door that says nothing of what it passes over.
#[derive(Debug, PartialEq)]
struct PassesBy;

impl ReadJson for PassesBy {
    fn read(r: &mut TextReader<'_>) -> Result<Self, String> {
        r.record(|r, _| r.skip())?;
        Ok(Self)
    }
}

impl<'de> Deserialize<'de> for PassesBy {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        BTreeMap::<String, IgnoredAny>::deserialize(from).map(|_| Self)
    }
}

#[derive(Debug, PartialEq, Deserialize, ReadJson)]
#[serde(tag = "t")]
enum Inside<T> {
    R { x: T },
    N { next: Box<Inside<T>> },
}

#[derive(Debug, PartialEq, Deserialize, ReadJson)]
#[serde(tag = "t", content = "c")]
enum Beside<T> {
    V(T),
    N(Box<Beside<T>>),
}

#[derive(Debug, PartialEq, Deserialize, ReadJson)]
#[serde(untagged)]
enum Nowhere<T> {
    R { x: T },
    N { next: Box<Nowhere<T>> },
}

#[derive(Debug, PartialEq, Deserialize, ReadJson)]
struct Flat<T> {
    a: Option<u8>,
    #[serde(flatten)]
    others: BTreeMap<String, T>,
}

#[derive(Debug, PartialEq, Deserialize, ReadJson)]
struct Free {
    #[serde(flatten)]
    all: serde_json::Value,
}

#[derive(Debug, PartialEq, Deserialize, ReadJson)]
#[serde(tag = "t")]
enum OneValue<T> {
    V(T),
}

fn both<T: DeserializeOwned + ReadJson + PartialEq + fmt::Debug>(text: &str) {
    let old = serde_json::from_str::<T>(text).map_err(|wrong| wrong.to_string());
    assert_eq!(from_text::<T>(text), old, "{text}");
}

#[test]
fn readers_by_hand_see_what_serde_json_holds() {
    let deep = |depth| format!("{}1{}", "[".repeat(depth), "]".repeat(depth));
    let (deep, deeper) = (deep(120), deep(130));
    for odd in [
        "1",
        "1e400",
        "-1e400",
        r#""\ud800""#,
        r#""\udc00""#,
        r#"{"\ud800":1}"#,
        "[1e400]",
        "[",
        "nul",
        "01",
        "-",
        &deep,
        &deeper,
    ] {
        for value in [
            format!(r#"{{"id":"","x":{odd}}}"#),
            format!(r#"{{"x":{odd},"id":""}}"#),
            format!(r#"{{"x":{odd}}}"#),
        ] {
            both::<ByHand>(&value);
            for around in [
                r#"{"t":"R","x":$}"#,
                r#"{"x":$,"t":"R"}"#,
                r#"{"t":"N","next":{"t":"R","x":$}}"#,
                r#"{"next":{"x":$,"t":"R"},"t":"N"}"#,
            ] {
                both::<Inside<ByHand>>(&around.replace('$', &value));
                both::<Inside<Vec<ByHand>>>(&around.replace('$', &format!("[{value}]")));
            }
            for around in [r#"{"t":"V","c":$}"#, r#"{"c":$,"t":"V"}"#, r#"["V",$]"#] {
                both::<Beside<ByHand>>(&around.replace('$', &value));
            }
            both::<Nowhere<ByHand>>(&format!(r#"{{"x":{value}}}"#));
            both::<Flat<ByHand>>(&format!(r#"{{"b":{value},"a":1}}"#));
        }
        for around in [r#"{"t":"R","x":{"a":$}}"#, r#"{"x":{"a":$},"t":"R"}"#] {
            both::<Inside<PassesBy>>(&around.replace('$', odd));
        }
    }
}

#[derive(Debug, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
struct ByDefault<T> {
    a: u8,
    #[serde(default)]
    x: T,
    #[serde(default)]
    list: Vec<T>,
}

#[derive(Debug, Default, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
#[serde(default)]
struct AllByDefault<T> {
    x: T,
    y: Option<T>,
}

#[derive(Debug, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
#[serde(tag = "t", rename_all = "camelCase")]
enum InsideByDefault<T> {
    #[serde(rename_all(serialize = "UPPERCASE", deserialize = "kebab-case"))]
    R {
        #[serde(default)]
        some_x: T,
    },
}

/// Nothing is asked of a type that never stands in the text.
#[derive(Debug, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
struct Skips<T, U> {
    x: T,
    #[serde(skip)]
    hidden: U,
    #[serde(skip)]
    _of: PhantomData<U>,
}

#[derive(Debug, Default, PartialEq)]
struct NoText;

/// The inner type asks for the fields of the parameter, and the outer one only holds it.
#[derive(Debug, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
struct Threads<P> {
    total: u8,
    threads: Vec<Thread<P>>,
}

#[derive(Debug, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
struct Thread<P> {
    id: u8,
    #[serde(flatten)]
    place: P,
    answers: Vec<Thread<P>>,
}

#[derive(Debug, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
#[serde(
    rename(serialize = "Out", deserialize = "In"),
    rename_all(serialize = "camelCase", deserialize = "SCREAMING_SNAKE_CASE")
)]
struct TwoCases {
    first_one: u8,
    #[serde(rename = "own")]
    second_one: u8,
}

#[derive(Debug, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
#[serde(
    rename_all(deserialize = "lowercase"),
    rename_all_fields(serialize = "camelCase", deserialize = "kebab-case")
)]
enum TwoCasesOf {
    AnyOne { first_one: u8 },
}

#[test]
fn types_with_parameters() {
    fn all<T: Judged + Default>(value: &str) {
        let of = |text: &str| text.replace('$', value);
        for (text, taken) in [
            (r#"{"a":1,"x":$,"list":[$]}"#, true),
            (r#"{"a":1}"#, true),
            ("[1]", true),
            (r#"{"x":$}"#, false),
        ] {
            assert_eq!(beside::<ByDefault<T>>(&of(text)), taken, "{text}");
        }
        for text in ["{}", r#"{"x":$}"#, r#"{"y":$}"#, "[]", "[$]"] {
            assert!(beside::<AllByDefault<T>>(&of(text)), "{text}");
        }
        for text in [r#"{"t":"r"}"#, r#"{"some-x":$,"t":"r"}"#, r#"["r"]"#] {
            assert!(beside::<InsideByDefault<T>>(&of(text)), "{text}");
        }
        assert!(beside::<Skips<T, NoText>>(&of(r#"{"x":$}"#)));
        bend_and_judge::<ByDefault<T>>(&[&of(r#"{"a":1,"x":$,"list":[$]}"#)], 1_500);
        bend_and_judge::<AllByDefault<T>>(&[&of(r#"{"x":$,"y":$}"#)], 1_500);
    }
    all::<u8>("7");
    all::<f32>("0.1");
    all::<String>("\"a\"");
    all::<Option<One>>(r#"{"a":1}"#);
    all::<Vec<Option<bool>>>("[true,null]");
    all::<BTreeMap<String, u8>>(r#"{"a":1}"#);
    all::<()>("null");
}

#[test]
fn a_parameter_that_is_flattened_further_in() {
    judge_for::<Threads<One>>(
        &[r#"{"total":1,"threads":[{"id":1,"a":2,"answers":[{"id":3,"a":4,"answers":[]}]}]}"#],
        4_000,
    );
    judge_for::<Threads<BTreeMap<String, u8>>>(
        &[r#"{"total":1,"threads":[{"id":1,"b":2,"c":3,"answers":[]}]}"#],
        4_000,
    );
}

#[test]
fn names_that_go_one_way() {
    assert!(beside::<TwoCases>(r#"{"FIRST_ONE":1,"own":2}"#));
    assert!(!beside::<TwoCases>(r#"{"firstOne":1,"own":2}"#));
    assert!(beside::<TwoCasesOf>(r#"{"anyone":{"first-one":1}}"#));
    assert!(!beside::<TwoCasesOf>(r#"{"AnyOne":{"firstOne":1}}"#));
}

#[test]
fn free_values_beside_a_tag() {
    for text in [
        r#"["V"]"#,
        r#"["V",1]"#,
        r#"["V",1,[2,{"a":null}]]"#,
        r#"["V",1e400]"#,
        r#"["V","\ud800"]"#,
        r#"["V",1,]"#,
        r#"["V",1"#,
        "[]",
        r#"{"t":"V"}"#,
        r#"{"t":"V","a":1}"#,
        r#"{"a":[1],"t":"V","b":{}}"#,
        r#"{"t":"V","a":1e400}"#,
    ] {
        both::<OneValue<serde_json::Value>>(text);
        both::<OneValue<serde_json::Map<String, serde_json::Value>>>(text);
        both::<OneValue<BTreeMap<String, serde_json::Value>>>(text);
        both::<OneValue<Box<serde_json::Value>>>(text);
        both::<Free>(text);
        let old = serde_json::from_str::<OneValue<serde_json::Value>>(text);
        let new = from_text::<OneValue<super::Value>>(text);
        let old = old.map_err(|wrong| wrong.to_string());
        let old = old.map(|OneValue::V(value)| value.to_string());
        assert_eq!(new.map(|OneValue::V(value)| super::to_text(&value)), old);
    }
}

#[test]
fn numbers_just_below_what_an_integer_holds() {
    for text in [
        "-9223372586610589697",
        "-9223372036854775808",
        "-9223372036854775809",
        "-9223373136366403583",
        "-9223373136366403584",
        "-9223373136366403585",
        "-18446744073709551615",
        "-18446744073709551616",
        "-18446742974197924352",
        "9223372586610589697",
        "-0",
        "-0.0",
    ] {
        for around in ["[$]", "[$,$]"] {
            let text = around.replace('$', text);
            assert!(beside::<Vec<f32>>(&text));
            assert!(beside::<Vec<f64>>(&text));
            beside::<Vec<i64>>(&text);
            beside::<Vec<u64>>(&text);
        }
        both::<Inside<f32>>(&format!(r#"{{"t":"R","x":{text}}}"#));
    }
}

/// How often a value inside `text` is looked at, and what comes of it.
fn checks<T: ReadJson>(text: &str) -> (usize, bool) {
    CHECKS.set(0);
    let taken = from_deep_text::<T>(text, usize::MAX - 1).is_ok();
    (CHECKS.get(), taken)
}

/// Where a choice names itself behind what it holds, text of twice the depth costs twice as much.
#[test]
fn late_tags_are_looked_at_once() {
    fn grows<T: ReadJson>(before: &str, inner: &str, after: &str, taken: bool) {
        let of = |depth| {
            let text = format!("{}{inner}{}", before.repeat(depth), after.repeat(depth));
            // a free value has its names in order, so the tag stands behind what it holds
            let value = from_deep_text::<super::Value>(&text, usize::MAX - 1).unwrap();
            CHECKS.set(0);
            let same = from_value::<T>(&value).is_ok();
            let (by_value, (checks, taken)) = (CHECKS.get(), checks::<T>(&text));
            assert_eq!(same, taken, "{text}");
            (checks.max(by_value), taken)
        };
        let ((small, first), (large, last)) = (of(400), of(1_600));
        assert_eq!((first, last), (taken, taken), "{before}{inner}{after}");
        let each = small / 400;
        assert!(each <= 2 * super::NOTE_EVERY + 4, "{before}: {each}");
        assert!(large <= 5 * small, "{before}: {small} and {large}");
    }
    let all = || {
        let inside = (r#"{"t":"N","next":"#, "}", r#"{"next":"#, r#","t":"N"}"#);
        for (inner, taken) in [
            (r#"{"t":"R","x":1}"#, true),
            (r#"{"x":"a","t":"R"}"#, false),
        ] {
            grows::<Inside<u8>>(inside.0, inner, inside.1, taken);
            grows::<Inside<u8>>(inside.2, inner, inside.3, taken);
        }
        for (inner, taken) in [
            (r#"{"t":"V","c":1}"#, true),
            (r#"{"c":"a","t":"V"}"#, false),
        ] {
            grows::<Beside<u8>>(r#"{"c":"#, inner, r#","t":"N"}"#, taken);
        }
        grows::<Nowhere<u8>>(r#"{"next":"#, r#"{"x":1}"#, "}", true);
        grows::<Nowhere<u8>>(r#"{"next":"#, r#"{"x":"a"}"#, "}", false);
        grows::<Nowhere<Outside>>(r#"{"next":"#, r#"{"x":{"N":"U"}}"#, "}", true);
    };
    let big = std::thread::Builder::new().stack_size(1 << 30);
    big.spawn(all).unwrap().join().unwrap();
}

#[derive(Debug, PartialEq, Deserialize, ReadJson)]
enum Outside {
    N(Box<Outside>),
    U,
}

/// A value with one name is looked at for another one behind it, at every level.
#[test]
fn names_outside_are_looked_at_once() {
    let of = |depth: usize| {
        let (before, after) = (r#"{"N":"#.repeat(depth), "}".repeat(depth));
        let value = format!(r#"{before}"U"{after}"#);
        let late = checks::<Inside<Outside>>(&format!(r#"{{"x":{value},"t":"R"}}"#));
        let early = checks::<Inside<Outside>>(&format!(r#"{{"t":"R","x":{value}}}"#));
        assert!(late.1 && early.1);
        [late.0, early.0]
    };
    let all = move || {
        for (small, large) in of(400).into_iter().zip(of(1_600)) {
            assert!(large <= 5 * small, "{small} and {large}");
        }
    };
    let big = std::thread::Builder::new().stack_size(1 << 30);
    big.spawn(all).unwrap().join().unwrap();
}

/// Deep text through everything that holds it before it is read.
#[test]
fn deep_text_goes_through_what_is_held() {
    #[derive(Debug, PartialEq, Deserialize, ReadJson)]
    struct Around {
        #[serde(flatten)]
        inner: Inside<u8>,
    }
    fn deep<T: DeserializeOwned + ReadJson + PartialEq + fmt::Debug>(text: &str) {
        let mut from = serde_json::Deserializer::from_str(text);
        from.disable_recursion_limit();
        let old = T::deserialize(&mut from).map_err(|wrong| wrong.to_string());
        assert_eq!(from_deep_text::<T>(text, 1_000), old);
        assert!(from_text::<T>(text)
            .unwrap_err()
            .starts_with("recursion limit exceeded"));
        assert!(from_deep_text::<T>(text, 299).is_err());
    }
    let all = || {
        let of = |before: &str, inner: &str, after: &str| {
            format!("{}{inner}{}", before.repeat(300), after.repeat(300))
        };
        let late = of(r#"{"next":"#, r#"{"x":1,"t":"R"}"#, r#","t":"N"}"#);
        deep::<Inside<u8>>(&late);
        deep::<Around>(&late);
        deep::<Vec<Inside<u8>>>(&format!("[{late}]"));
        deep::<Inside<u8>>(&of(r#"{"t":"N","next":"#, r#"{"t":"R","x":"a"}"#, "}"));
        deep::<Beside<u8>>(&of(r#"{"c":"#, r#"{"c":1,"t":"V"}"#, r#","t":"N"}"#));
        deep::<Nowhere<u8>>(&of(r#"{"next":"#, r#"{"x":1}"#, "}"));
        deep::<Inside<Outside>>(&format!(
            r#"{{"x":{},"t":"R"}}"#,
            of(r#"{"N":"#, r#""U""#, "}")
        ));
    };
    let big = std::thread::Builder::new().stack_size(1 << 29);
    big.spawn(all).unwrap().join().unwrap();
}

#[test]
fn refusals_without_a_place() {
    for (text, words) in [
        (r#"{"t":"R"}"#, "missing field `x`"),
        (
            r#"{"x":300,"t":"R"}"#,
            "invalid value: integer `300`, expected u8",
        ),
        (r#"{"t":"R","x":1} 2"#, "trailing characters"),
        (r#"{"t":"R","x":1e400}"#, "number out of range"),
        (r#"{"t":"R","x":"#, "EOF while parsing a value"),
    ] {
        let wrong = from_placeless_text::<Inside<u8>>(text).unwrap_err();
        assert_eq!(wrong, words, "{text}");
        let old = serde_json::from_str::<Inside<u8>>(text)
            .unwrap_err()
            .to_string();
        assert!(old.starts_with(words), "{old}");
    }
}

#[test]
fn exponents_that_are_too_long() {
    for power in [
        "308",
        "309",
        "400",
        "2147483647",
        "2147483648",
        "2147483650",
        "99999999999",
        "21474836470",
        "0000000000000309",
        "00000000002147483650",
    ] {
        for number in [
            "1e$",
            "1E+$",
            "-1.5e$",
            "0.1e$",
            "0e$",
            "0.0e$",
            "1e-$",
            "17976931348623157e$",
        ] {
            let number = number.replace('$', power);
            for around in ["$", "[$]", "[ $ , 1]", "[1,$"] {
                let text = around.replace('$', &number);
                both::<f64>(&text);
                both::<Vec<f64>>(&text);
                both::<Vec<f32>>(&text);
                both::<Vec<u8>>(&text);
                both::<Vec<serde_json::Value>>(&text);
            }
            both::<Inside<f64>>(&format!(r#"{{"x":{number},"t":"R"}}"#));
            both::<Inside<f64>>(&format!(r#"{{"t":"R","x":{number}}}"#));
        }
    }
    // too large by its digits alone, whatever the exponent says
    let nines = "9".repeat(400);
    for power in [
        "",
        "e1",
        "e-1",
        "E-20",
        "e2147483647",
        "e2147483648",
        "e+21474836470",
        "e-2147483648",
    ] {
        for around in ["$", "[$]", "[ $ , 1]", r#"{"x":$,"t":"R"}"#] {
            for number in [format!("{nines}{power}"), format!("-{nines}.5{power}")] {
                let text = around.replace('$', &number);
                both::<f64>(&text);
                both::<Vec<f64>>(&text);
                both::<Vec<f32>>(&text);
                both::<Vec<serde_json::Value>>(&text);
                both::<Inside<f64>>(&text);
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
struct Cell {
    row: u32,
    #[serde(default)]
    col: u32,
}

#[derive(Debug, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
struct Row {
    cells: Vec<Cell>,
    at: Option<Cell>,
}

#[test]
fn records_and_lists_of_their_values() {
    for text in [
        r#"{"cells":[{"row":1,"col":2}]}"#,
        r#"{"cells":[],"at":{"row":1}}"#,
        r#"{"cells":[{"row":1}],"at":[3,4]}"#,
        r#"{"cells":[[3,4],[5]]}"#,
        r#"{"cells":[{}]}"#,
    ] {
        beside::<Row>(text);
    }
    bend_and_judge::<Row>(&[r#"{"cells":[{"row":1,"col":2},[3,4]],"at":[5]}"#], 9_000);
}

/// Where the text itself is wrong under many late or early tags, the innermost look says so for all.
#[test]
fn a_wrong_text_is_looked_at_once() {
    fn grows<T: ReadJson + DeserializeOwned + fmt::Debug>(before: &str, inner: &str, after: &str) {
        let of = |depth| format!("{}{inner}{}", before.repeat(depth), after.repeat(depth));
        let (small, large) = (of(400), of(1_600));
        let counts = [&small, &large].map(|text| checks::<T>(text).0);
        assert!(
            counts[1] <= 5 * counts[0],
            "{before}{}: {counts:?}",
            &inner[..20]
        );
        // not once for every level: the notes stand 16 levels apart
        let values = 1_600 + inner.matches(',').count();
        assert!(counts[1] <= 24 * values, "{before}: {counts:?}");
        let text = of(40);
        let old = serde_json::from_str::<T>(&text).unwrap_err().to_string();
        let words = old.split(" at line ").next().unwrap();
        assert_eq!(from_placeless_text::<T>(&text).unwrap_err(), words);
        for text in [&small, &large, &of(3)] {
            let mut from = serde_json::Deserializer::from_str(text);
            from.disable_recursion_limit();
            let old = T::deserialize(&mut from).unwrap_err().to_string();
            assert_eq!(from_deep_text::<T>(text, usize::MAX - 1).err(), Some(old));
        }
    }
    let all = || {
        let wide = format!(r#"{{"t":"R","x":1,"y":[{}1e400]}}"#, "0,".repeat(20_000));
        for inner in [
            r#"{"t":"R","x":1,"y":1e400}"#,
            r#"{"x":1,"y":"\ud800","t":"R"}"#,
            &wide,
        ] {
            grows::<Inside<u8>>(r#"{"t":"N","next":"#, inner, "}");
            grows::<Inside<u8>>(r#"{"next":"#, inner, r#","t":"N"}"#);
        }
        grows::<Beside<u8>>(r#"{"c":"#, r#"{"c":1e400,"t":"V"}      "#, r#","t":"N"}"#);
        grows::<Nowhere<u8>>(r#"{"next":"#, r#"{"x":1e400}          "#, "}");
    };
    let big = std::thread::Builder::new().stack_size(1 << 30);
    big.spawn(all).unwrap().join().unwrap();
}

/// What was looked at in one entry of a list is no longer kept in mind at the next one.
#[test]
fn notes_go_with_their_record() {
    let most = |text: &str, read: fn(&str) -> bool| {
        NOTES.set(0);
        assert!(read(text), "{}", &text[..80]);
        NOTES.get()
    };
    let deep = format!("{}1{}", "[".repeat(40), "]".repeat(40));
    for (one, read) in [
        (
            format!(r#"{{"t":"R","x":1,"y":{deep}}}"#),
            (|text| from_text::<Vec<Inside<u8>>>(text).is_ok()) as fn(&str) -> bool,
        ),
        (format!(r#"{{"y":{deep},"x":1,"t":"R"}}"#), |text| {
            from_text::<Vec<Inside<u8>>>(text).is_ok()
        }),
        (format!(r#"{{"c":{{"x":1,"y":{deep}}},"t":"V"}}"#), |text| {
            from_text::<Vec<Beside<PassesBy>>>(text).is_ok()
        }),
        (format!(r#"{{"x":1,"y":{deep}}}"#), |text| {
            from_text::<Vec<Nowhere<u8>>>(text).is_ok()
        }),
        (format!(r#"{{"b":{deep}}}"#), |text| {
            from_text::<Vec<Flat<serde_json::Value>>>(text).is_ok()
        }),
        (format!(r#"{{"y":{deep},"x":1,"t":"R"}}"#), |text| {
            from_value::<Vec<Inside<u8>>>(&from_text(text).unwrap()).is_ok()
        }),
        (
            format!("{}\"U\"{}", r#"{"N":"#.repeat(40), "}".repeat(40)),
            |text| from_value::<Vec<Outside>>(&from_text(text).unwrap()).is_ok(),
        ),
    ] {
        let list = |count: usize| format!("[{}{one}]", format!("{one},").repeat(count));
        let (few, many) = (most(&list(3), read), most(&list(300), read));
        assert!(few > 0 && many == few, "{one}: {few} and {many}");
    }
}

/// Out of another type.
#[derive(Clone, Debug, PartialEq, Deserialize, ReadJson)]
#[serde(from = "Cell")]
struct Corner(u32, u32);

impl From<Cell> for Corner {
    fn from(cell: Cell) -> Self {
        Self(cell.row, cell.col)
    }
}

/// As [`Corner`], where the other type may not fit.
#[derive(Clone, Debug, PartialEq, Deserialize, ReadJson)]
#[serde(try_from = "Cell")]
struct Near(Corner);

impl TryFrom<Cell> for Near {
    type Error = &'static str;

    fn try_from(cell: Cell) -> Result<Self, Self::Error> {
        match cell.row {
            0..9 => Ok(Self(cell.into())),
            _ => Err("too far"),
        }
    }
}

/// As [`Cell`], with its kind inside.
#[derive(Clone, Debug, PartialEq, Deserialize, ReadJson)]
#[serde(tag = "kind")]
enum Spot {
    Cell { row: u32, col: u32 },
}

#[derive(Debug, PartialEq, Deserialize, ReadJson)]
struct Clear<T>(T);

#[derive(Debug, PartialEq, Deserialize, ReadJson)]
#[serde(untagged)]
enum Either<T> {
    Number(u8),
    One(T),
}

/// Types that read through another one or have their name inside, wherever they can stand.
#[test]
fn converted_and_tagged_types_inside_others() {
    fn beside<T: DeserializeOwned + ReadJson + PartialEq + fmt::Debug>(around: &str, one: &str) {
        let text = around.replace('$', one);
        both::<T>(&text);
        let read = format!("{:?}", from_text::<T>(&text).unwrap());
        assert!(read.contains('2'), "{read}");
    }
    fn everywhere<T: DeserializeOwned + ReadJson + PartialEq + Clone + fmt::Debug + 'static>() {
        let one = r#"{"kind":"Cell","row":1,"col":2}"#;
        beside::<T>("$", one);
        beside::<Vec<T>>("[$]", one);
        beside::<[T; 1]>("[$]", one);
        beside::<(T, u8)>("[$,1]", one);
        beside::<Option<Box<T>>>("$", one);
        beside::<std::borrow::Cow<'static, T>>("$", one);
        beside::<BTreeMap<String, T>>(r#"{"a":$}"#, one);
        beside::<Clear<T>>("$", one);
        beside::<Either<T>>("$", one);
        beside::<Nowhere<T>>(r#"{"next":{"x":$}}"#, one);
        beside::<Flat<T>>(r#"{"b":$}"#, one);
        beside::<OneValue<BTreeMap<String, T>>>(r#"{"b":$,"t":"V"}"#, one);
        for around in [r#"{"t":"R","x":$}"#, r#"{"x":$,"t":"R"}"#, r#"["R",$]"#] {
            beside::<Inside<T>>(around, one);
        }
        for around in [r#"{"t":"V","c":$}"#, r#"{"c":$,"t":"V"}"#, r#"["V",$]"#] {
            beside::<Beside<T>>(around, one);
        }
    }
    everywhere::<Cell>();
    everywhere::<Corner>();
    everywhere::<Near>();
    everywhere::<Spot>();
}

/// Whoever names `read_fields` himself gets the fields of the type.
#[test]
fn types_that_lend_their_fields() {
    #[derive(Debug, PartialEq, ReadJson)]
    #[serde(tag = "t")]
    enum Around {
        Cell(#[json(deserialize_with = "Cell::read_fields")] Cell),
        Corner(#[json(deserialize_with = "Corner::read_fields")] Corner),
        Near(#[json(deserialize_with = "Near::read_fields")] Near),
    }
    for kind in ["Cell", "Corner", "Near"] {
        let text = format!(r#"["{kind}",3,4]"#);
        assert!(from_text::<Around>(&text).is_ok(), "{text}");
    }
    fn lends<T: ReadJson>() -> bool {
        std::panic::catch_unwind(|| T::SHAPE.must_have_fields()).is_ok()
    }
    assert!(lends::<ByDefault<u8>>() && lends::<Inside<u8>>());
    assert!(lends::<Near>() && lends::<Option<Box<Cell>>>());
    assert!(!lends::<u8>() && !lends::<Clear<Cell>>() && !lends::<Vec<Cell>>());
}

/// Reads a derived type inside of its own record.
#[derive(Debug, PartialEq)]
struct Holds<T>(T);

impl<T: ReadJson> ReadJson for Holds<T> {
    fn read(r: &mut TextReader<'_>) -> Result<Self, String> {
        let mut row = None;
        r.record(|r, name| r.field(name, &mut row))?;
        row.map(Self).ok_or_else(|| missing("row"))
    }
}

#[test]
fn places_of_refusals() {
    fn refused<T: DeserializeOwned + ReadJson + PartialEq + fmt::Debug>(texts: &[&str]) {
        for text in texts {
            both::<T>(text);
            assert!(from_text::<T>(text).is_err(), "{text}");
        }
    }
    refused::<Row>(&[
        "{}",
        "[[]",
        r#"{"cells":1}"#,
        r#"{"cells":[],"cells":[]}"#,
        r#"{"cells":[{"row":1}],"cells":[]}"#,
        r#"{"cells":[{"row":"a"}]}"#,
        "{\"cells\":[\n{\"row\":x}]}",
        r#"{"cells":[{"row":1}"#,
    ]);
    refused::<Inside<Row>>(&[
        r#"{"x":{},"t":"R"}"#,
        r#"{"t":"R","t":"R"}"#,
        r#"{"x":{"cells":[]},"t":"R","t":"R"}"#,
        r#"{"t":"N","next":{"t":"R","x":{}}}"#,
        r#"{"t":"R","x":1e400,"y":!}"#,
        r#"{"t":"X"}"#,
    ]);
    refused::<Beside<Row>>(&[
        "{}",
        r#"{"t":"V","c":{}}"#,
        r#"{"c":{},"t":"V"}"#,
        r#"{"t":"V","t":"V"}"#,
        r#"["V",{},1]"#,
    ]);
    refused::<Inside<Cell>>(&[r#"{"t":"R","x":{},"t":"R"}"#]);
    both::<Vec<Number>>(r#"["\u0000"]"#);
    refused::<Flat<Number>>(&[r#"{"b":"\u0000"}"#]);
    #[derive(Debug, PartialEq, Deserialize, ReadJson)]
    struct Corners {
        #[serde(flatten)]
        row: Option<Row>,
        #[serde(flatten)]
        flat: ByDefault<u8>,
    }
    refused::<Corners>(&[r#"{"cells":[{}]}"#]);
    refused::<Inside<Vec<Nowhere<Row>>>>(&[
        r#"{"t":"R","x":[{"x":{}}]}"#,
        r#"{"t":"R","x":[{"x":!}]}"#,
    ]);
    refused::<Row>(&[
        r#"{"cells":[{}]}"#,
        r#"{"cells":[],"at":{}}"#,
        r#"{"cells":[{"row":1,"row":2}]}"#,
    ]);
    fn held<T: ReadJson + fmt::Debug>(text: &str, words: &str) {
        let wrong = from_text::<Holds<T>>(text).unwrap_err();
        assert_eq!(wrong, words, "{text}");
    }
    held::<Row>("{}", "missing field `row`");
    held::<Row>(r#"{"row":{}}"#, "missing field `cells` at line 1 column 9");
    held::<Row>(r#"{"row":!}"#, "expected value at line 1 column 8");
    // what the record by hand refuses behind a derived one
    let twice = |column| format!("duplicate field `row` at line 1 column {column}");
    held::<Row>(r#"{"row":{"cells":[]},"row":1}"#, &twice(26));
    held::<Cell>(r#"{"row":{"row":1},"row":1}"#, &twice(23));
    held::<Inside<u8>>(r#"{"row":{"x":1,"t":"R"},"row":1}"#, &twice(29));
    held::<Beside<u8>>(r#"{"row":{"c":1,"t":"V"},"row":1}"#, &twice(29));
    held::<Inside<u8>>(
        r#"{"row":{"x":"a","t":"R"}}"#,
        "invalid type: string \"a\", expected u8 at line 1 column 25",
    );
}

/// What is held for later is not looked at anew because of a record that was read before it.
#[test]
fn notes_stay_for_what_is_held() {
    #[derive(Debug, Deserialize, ReadJson)]
    struct Around {
        known: ByDefault<u8>,
        #[serde(flatten)]
        others: BTreeMap<String, Inside<u8>>,
    }
    let deep = format!(
        "{}{{\"t\":\"R\",\"x\":1}}{}",
        r#"{"next":"#.repeat(100),
        r#","t":"N"}"#.repeat(100)
    );
    let known = r#""known":{"a":1,"x":1,"list":[]}"#;
    let counts = [
        format!("{{{known},\"held\":{deep}}}"),
        format!("{{\"held\":{deep},{known}}}"),
    ]
    .map(|text| {
        let read = from_text::<Around>(&text).unwrap();
        assert_eq!((read.known.a, read.others.len()), (1, 1));
        checks::<Around>(&text).0
    });
    assert_eq!(counts[0], counts[1]);
}

/// Goes past a cell that does not read.
#[derive(Debug, PartialEq)]
struct MayBeCell(Option<Cell>);

impl ReadJson for MayBeCell {
    fn read(r: &mut TextReader<'_>) -> Result<Self, String> {
        match r.try_read() {
            Ok(cell) => Ok(Self(Some(cell))),
            Err(_) => r.skip().map(|()| Self(None)),
        }
    }
}

/// What was refused by hand and passed over does not take the place from the next refusal.
#[test]
fn a_refusal_that_is_passed_over_leaves_nothing_behind() {
    #[derive(Debug, PartialEq, ReadJson)]
    struct Around {
        cell: MayBeCell,
        more: u8,
    }
    let wrong = from_text::<Around>(r#"{"cell":{}}"#).unwrap_err();
    assert_eq!(wrong, "missing field `more` at line 1 column 11");
    let read = from_text::<Around>(r#"{"cell":{},"more":1}"#).unwrap();
    assert_eq!((read.cell, read.more), (MayBeCell(None), 1));
}

/// Where a parameter is read by a function alone, the type says what it has to be.
#[test]
fn a_bound_stands_in_the_declaration() {
    fn ours<T: ReadJson>(r: &mut TextReader<'_>) -> Result<Option<T>, String> {
        Option::read(r)
    }
    fn theirs<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
        from: D,
    ) -> Result<Option<T>, D::Error> {
        Option::deserialize(from)
    }
    #[derive(Debug, PartialEq, ReadJson)]
    struct Item<T: ReadJson>(#[json(deserialize_with = "ours")] Option<T>);
    #[derive(Debug, PartialEq, Deserialize)]
    #[serde(bound(deserialize = "T: Deserialize<'de>"))]
    struct Theirs<T>(#[serde(deserialize_with = "theirs")] Option<T>);
    for text in ["[null,1]", "[300]", "[1,", r#"["a"]"#] {
        let old = serde_json::from_str::<Vec<Theirs<u8>>>(text);
        let old = old.map_err(|wrong| wrong.to_string());
        let old = old.map(|all| all.into_iter().map(|one| Item(one.0)).collect());
        assert_eq!(from_text::<Vec<Item<u8>>>(text), old, "{text}");
    }
}

/// Looks at a value before it goes past it, as a reader by hand may.
#[derive(Debug, PartialEq)]
struct TriesFirst<const STRICT: bool>;

impl<const STRICT: bool> ReadJson for TriesFirst<STRICT> {
    fn read(r: &mut TextReader<'_>) -> Result<Self, String> {
        match r.attempt(TextReader::skip) {
            Some(()) => Ok(Self),
            None if STRICT => r.skip().map(|()| Self),
            None => IgnoredAny::read(r).map(|_| Self),
        }
    }
}

/// An attempt that fails costs no more than its value, and is forgotten with it.
#[test]
fn attempts_that_fail_say_no_place() {
    attempts_that_fail::<TriesFirst<true>>();
    attempts_that_fail::<TriesFirst<false>>();
}

fn attempts_that_fail<T: ReadJson>() {
    let counts = [3, 300].map(|count| {
        let one = format!("{}1e400{}", "[".repeat(40), "]".repeat(40));
        let text = format!("[{}{one}]", format!("{one},").repeat(count));
        NOTES.set(0);
        PLACES.set(0);
        CHECKS.set(0);
        let read = from_text::<Vec<T>>(&text).unwrap();
        assert_eq!(read.len(), count + 1);
        assert_eq!(PLACES.get(), 0);
        (NOTES.get(), CHECKS.get() / (count + 1))
    });
    assert!(counts[0].0 > 0 && counts[0] == counts[1], "{counts:?}");
}

#[test]
fn what_is_absent_behind_a_cow() {
    type Lent<T> = std::borrow::Cow<'static, T>;
    #[derive(Debug, PartialEq, Deserialize, ReadJson)]
    struct Lends {
        x: Lent<Option<u8>>,
        y: Lent<str>,
    }
    for text in [
        r#"{"y":"a"}"#,
        r#"{"x":1,"y":"a"}"#,
        r#"{"x":null}"#,
        r#"{"x":1}"#,
        "{}",
    ] {
        both::<Lends>(text);
    }
    both::<OneValue<Lent<BTreeMap<String, u8>>>>(r#"{"t":"V","a":1}"#);
    #[derive(Serialize, WriteJson)]
    #[serde(tag = "t")]
    enum LendsFields {
        V(Lent<BTreeMap<String, u8>>),
        W {
            #[serde(flatten)]
            x: Lent<BTreeMap<String, u8>>,
        },
    }
    let map = BTreeMap::from([("a".to_owned(), 1)]);
    for lends in [
        LendsFields::V(Lent::Borrowed(&*Box::leak(Box::new(map.clone())))),
        LendsFields::W {
            x: Lent::Owned(map),
        },
    ] {
        assert_eq!(to_text(&lends), serde_json::to_string(&lends).unwrap());
    }
    for text in ["null", "[]", "[1]", "{}", "1"] {
        both::<[u8; 0]>(text);
        both::<Vec<[u8; 0]>>(&format!("[{text}]"));
    }
}
