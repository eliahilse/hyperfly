//! Every kind of value in every place where a type can hold one: a pair that nobody thought of is
//! found here.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::derive::*;
use super::{both, to_string, ReadJson, WriteFields, WriteJson};

#[derive(Debug, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
struct Record<T> {
    x: T,
    #[serde(default = "Option::default", skip_serializing_if = "Option::is_none")]
    more: Option<T>,
}

#[derive(Debug, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
#[serde(deny_unknown_fields)]
struct Strict<T> {
    x: T,
    #[serde(default = "Vec::new")]
    list: Vec<T>,
}

#[derive(Debug, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
struct Tuple<T>(T, u8, #[serde(default = "Option::default")] Option<T>);

#[derive(Debug, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
struct Single<T>(T);

#[derive(Debug, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
#[serde(transparent)]
struct Clear<T> {
    only: T,
}

#[derive(Debug, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
enum Outside<T> {
    V(T),
    R { x: T },
    P(T, T),
    N(Box<Outside<T>>),
}

#[derive(Debug, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
#[serde(tag = "t")]
enum Inside<T> {
    R { x: T },
    S(Box<Record<T>>),
    N { next: Box<Inside<T>> },
    M { named: BTreeMap<String, T> },
}

#[derive(Debug, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
#[serde(tag = "t", deny_unknown_fields)]
enum StrictInside<T> {
    R {
        x: T,
        #[serde(default = "Option::default")]
        y: Option<T>,
    },
    U,
}

#[derive(Debug, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
#[serde(tag = "t", content = "c")]
enum Beside<T> {
    V(T),
    R { x: T },
    P(T, u8),
    N(Box<Beside<T>>),
}

#[derive(Debug, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
#[serde(untagged)]
enum Nowhere<T> {
    R { x: T },
    P(T, T),
    V(T),
    N(Vec<Nowhere<T>>),
}

#[derive(Debug, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
struct Flat<T> {
    a: Option<u8>,
    #[serde(flatten)]
    inner: Record<T>,
}

#[derive(Debug, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
struct FlatInside<T> {
    a: Option<T>,
    #[serde(flatten)]
    inner: Inside<T>,
}

#[derive(Debug, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
struct FlatMap<T> {
    a: T,
    #[serde(flatten)]
    others: BTreeMap<String, T>,
}

#[derive(Debug, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
struct FlatTwice<T> {
    #[serde(flatten)]
    inner: Flat<T>,
    #[serde(flatten)]
    strict: Option<Strict<T>>,
}

#[derive(Debug, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
enum FlatOutside {
    V {
        a: u8,
        #[serde(flatten)]
        base: Base,
    },
}

#[test]
fn flattened_fields_of_a_named_variant() {
    judge_for::<FlatOutside>(
        &[
            r#"{"V":{"a":1,"id":1}}"#,
            r#"{"V":{"id":1,"lineWidth":0.5,"a":1}}"#,
        ],
        9_000,
    );
    judge_for::<Inside<FlatOutside>>(&[r#"{"t":"R","x":{"V":{"a":1,"id":1}}}"#], 9_000);
    for value in [r#""V""#, r#"{"V":[1,2]}"#, r#"{"V":1}"#, r#"{"V":null}"#] {
        beside::<FlatOutside>(value);
        beside::<Inside<FlatOutside>>(&format!(r#"{{"t":"R","x":{value}}}"#));
    }
}

#[test]
fn what_is_absent_for_the_readers_by_hand() {
    // they ask for the value alone and say themselves which field it is
    assert_eq!(
        Perhaps::absent(),
        Some(serde_json::from_str("null").unwrap())
    );
    assert!(super::derive::Clear::absent().is_some());
    assert!(Box::<Option<u8>>::absent().is_some());
    assert!(std::borrow::Cow::<'static, Option<u8>>::absent().is_some());
    assert!(One::absent().is_none() && Tried::absent().is_none());
}

/// Types whose fields stand in the record of another one.
#[derive(Debug, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
#[serde(tag = "t")]
enum Holds<T> {
    V(T),
    B(Box<T>),
}

/// The tag around it takes the name, so its own field is never there.
#[derive(Debug, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
struct NamedLikeTheTag {
    a: u8,
    #[serde(skip_serializing)]
    t: Option<String>,
}

/// Read only: serde refuses to write an option there.
#[derive(Debug, PartialEq, Deserialize, ReadJson)]
#[serde(tag = "t")]
enum MayBeIn<T> {
    O(Option<T>),
}

#[derive(Debug, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
struct MayHold<T> {
    z: u8,
    #[serde(flatten)]
    may_be: Option<T>,
}

#[derive(Debug, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
struct FlatHolds<T> {
    z: u8,
    #[serde(flatten)]
    held: Holds<T>,
}

/// `$` stands for the value in the text of each place.
fn in_place<T: Judged>(places: &[&str], values: &[&str]) {
    for place in places {
        let texts: Vec<_> = values
            .iter()
            .map(|value| place.replace('$', value))
            .collect();
        let texts: Vec<_> = texts.iter().map(String::as_str).collect();
        // some pairs are refused by serde too, so nothing says how many go
        let taken = texts.iter().filter(|text| beside::<T>(text)).count();
        if taken == 0 {
            NEVER_TAKEN
                .with_borrow_mut(|all| all.push(format!("{} {place}", std::any::type_name::<T>())));
        }
        bend_and_judge::<T>(&texts, 150 * values.len());
    }
}

thread_local! {
    /// Places that no value of a kind can stand in.
    static NEVER_TAKEN: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

fn cross<T: Judged>(values: &[&str]) {
    in_place::<Record<T>>(
        &[
            r#"{"x":$}"#,
            r#"{"more":$,"x":$}"#,
            "[$,$]",
            r#"{"y":$,"x":$}"#,
        ],
        values,
    );
    in_place::<Strict<T>>(&[r#"{"x":$,"list":[$]}"#], values);
    in_place::<Tuple<T>>(&["[$,1]", "[$,1,$]"], values);
    in_place::<Single<T>>(&["$"], values);
    in_place::<Clear<T>>(&["$"], values);
    in_place::<Outside<T>>(
        &[
            r#"{"V":$}"#,
            r#"{"R":{"x":$}}"#,
            r#"{"P":[$,$]}"#,
            r#"{"N":{"V":$}}"#,
        ],
        values,
    );
    in_place::<Inside<T>>(
        &[
            r#"{"t":"R","x":$}"#,
            r#"{"x":$,"t":"R"}"#,
            r#"{"t":"S","x":$,"more":$}"#,
            r#"{"t":"N","next":{"x":$,"t":"R"}}"#,
            r#"{"t":"M","named":{"a":$}}"#,
            r#"["R",$]"#,
        ],
        values,
    );
    in_place::<StrictInside<T>>(
        &[r#"{"t":"R","x":$,"y":$}"#, r#"{"y":$,"x":$,"t":"R"}"#],
        values,
    );
    in_place::<Beside<T>>(
        &[
            r#"{"t":"V","c":$}"#,
            r#"{"c":$,"t":"V"}"#,
            r#"{"c":{"x":$},"t":"R"}"#,
            r#"{"t":"P","c":[$,1]}"#,
            r#"{"t":"N","c":{"c":$,"t":"V"}}"#,
            r#"["V",$]"#,
        ],
        values,
    );
    in_place::<Flat<T>>(&[r#"{"x":$,"a":1}"#, r#"{"more":$,"x":$}"#], values);
    in_place::<FlatInside<T>>(
        &[
            r#"{"x":$,"t":"R","a":$}"#,
            r#"{"t":"N","next":{"t":"R","x":$}}"#,
        ],
        values,
    );
    in_place::<FlatMap<T>>(&[r#"{"b":$,"a":$}"#], values);
    in_place::<FlatTwice<T>>(&[r#"{"x":$}"#, r#"{"x":$,"a":1,"list":[$]}"#], values);
}

/// An untagged choice takes the first variant that fits, so the value may read as another one.
fn cross_untagged<T: Judged>(values: &[&str]) {
    in_place::<Nowhere<T>>(&["$", r#"{"x":$}"#, "[$,$]", "[[$],$]"], values);
}

fn cross_fields<T: Judged + WriteFields>(values: &[&str]) {
    let inner: Vec<_> = values
        .iter()
        .map(|value| &value[1..value.len() - 1])
        .collect();
    let comma = |text: &str| if text.is_empty() { "" } else { "," };
    for (before, after) in [("{\"t\":\"V\"", "}"), ("{\"t\":\"B\"", "}")] {
        let texts: Vec<_> = inner
            .iter()
            .map(|i| format!("{before}{}{i}{after}", comma(i)))
            .collect();
        let late: Vec<_> = inner
            .iter()
            .map(|i| format!("{{{i}{}{}}}", comma(i), &before[1..]))
            .collect();
        for texts in [texts, late] {
            let texts: Vec<_> = texts.iter().map(String::as_str).collect();
            judge_for::<Holds<T>>(&texts, 1_500);
            let flat: Vec<_> = texts
                .iter()
                .map(|text| format!("{{\"z\":1,{}", &text[1..]))
                .collect();
            let flat: Vec<_> = flat.iter().map(String::as_str).collect();
            judge_for::<FlatHolds<T>>(&flat, 1_500);
        }
    }
    let texts: Vec<_> = inner
        .iter()
        .map(|i| format!("{{\"z\":1{}{i}}}", comma(i)))
        .collect();
    let texts: Vec<_> = texts.iter().map(String::as_str).collect();
    judge_for::<MayHold<T>>(&texts, 1_500);
}

macro_rules! crossed {
    ($($name:ident: $ty:ty = $values:expr;)+) => {$(
        #[test]
        fn $name() {
            cross::<$ty>(&$values);
            cross_untagged::<$ty>(&$values);
            NEVER_TAKEN.with_borrow(|all| assert!(all.is_empty(), "{all:#?}"));
        }
    )+};
}

crossed! {
    small_numbers: u8 = ["0", "255"];
    signed_numbers: i64 = ["-1", "9223372036854775807"];
    large_numbers: u64 = ["18446744073709551615"];
    short_floats: f32 = ["0.1", "18446745173221179393", "1e39", "-0", "4.000000238418579", "-9223372586610589697"];
    floats: f64 = ["0.1", "1e300", "18446744073709551616", "3"];
    flags: bool = ["true"];
    letters: char = ["\"א\""];
    texts: String = ["\"\"", "\"a\\n🦀\""];
    nothing: () = ["null"];
    options: Option<u8> = ["null", "1"];
    optional_records: Option<One> = ["null", r#"{"a":1}"#];
    lists: Vec<f32> = ["[]", "[1,0.5]"];
    pairs: (u8, String) = ["[1,\"a\"]"];
    arrays: [i8; 2] = ["[1,-2]"];
    maps: BTreeMap<String, u8> = ["{}", r#"{"a":1,"b":2}"#];
    numbered_maps: BTreeMap<u8, Option<u8>> = ["{}", r#"{"1":1}"#];
    records: One = [r#"{"a":1}"#, "[1]"];
    closed_records: Two = ["{}", r#"{"a":{"a":1},"b":"x"}"#];
    unit_structs: Mark = ["null"];
    words: Shade = ["\"center\"", r#"{"LIGHT":null}"#];
    named_outside: Step = ["\"nothing\"", r#"{"moveBy":1.5}"#, r#"{"setText":{"atRow":1}}"#, r#"{"between":[1]}"#];
    named_inside: Turn = [r#"{"turn":"half"}"#, r#"{"by":1,"turn":"quarter-left","kind_of":"center"}"#];
    named_beside: Bullet = [r#"{"type":"inherit"}"#, r#"{"value":1.5,"type":"percent"}"#, r#"{"type":"may"}"#];
    named_nowhere: Any = ["null", "1e39", r#"{"x":1}"#, "[300,\"a\"]"];
    through_others: Number = ["\"-5\""];
    through_an_option: Perhaps = ["null", "false"];
    tried_option: Tried = ["null", "1"];
    transparent: super::derive::Clear = ["null", r#"{"a":0.5}"#];
    records_within: Group = [r#"{"id":1,"children":[{"kind":"empty"}]}"#];
    free: serde_json::Value = ["null", "[1,-0.5,\"x\",{\"b\":true,\"a\":{}}]", "1e39", "18446744073709551616", "-3"];
    free_numbers: serde_json::Number = ["1", "-5", "0.1", "18446744073709551615"];
    free_maps: serde_json::Map<String, serde_json::Value> = ["{}", r#"{"b":1,"a":[null]}"#];
    ranges: std::ops::Range<u8> = [r#"{"start":1,"end":2}"#, "[1,2]"];
    open_ranges: std::ops::Range<Option<u8>> = [r#"{"start":null,"end":2}"#, "[1,null]"];
    readers_by_hand: super::held::ByHand = [r#"{"id":"a","x":1,"more":["b",{"c":-2.5}]}"#, r#"{"more":[],"id":"a"}"#];
}

#[test]
fn fields_of_others() {
    cross_fields::<One>(&[r#"{"a":1}"#]);
    cross_fields::<NamedLikeTheTag>(&[r#"{"a":1}"#]);
    cross_fields::<Two>(&["{}", r#"{"a":{"a":1},"b":"x"}"#]);
    cross_fields::<Base>(&[r#"{"id":1}"#, r#"{"lineWidth":1e39,"id":1}"#]);
    cross_fields::<Group>(&[r#"{"id":1,"children":[]}"#]);
    cross_fields::<Turn>(&[r#"{"turn":"half"}"#, r#"{"turn":"full","id":1}"#]);
    cross_fields::<BTreeMap<String, u8>>(&["{}", r#"{"b":1}"#]);
    cross_fields::<serde_json::Map<String, serde_json::Value>>(&["{}", r#"{"b":1e39}"#]);
    cross_fields::<BTreeMap<String, f32>>(&["{}", r#"{"b":1e39}"#]);
    cross_fields::<Record<Option<Shade>>>(&[r#"{"x":null}"#, r#"{"x":"center","more":"center"}"#]);
}

#[test]
fn depth_in_every_place() {
    fn nested<T: Judged>(around: &str, inner: &[&str]) {
        let (before, after) = around.split_once('$').unwrap();
        for depth in 40..130 {
            for inner in inner {
                beside::<T>(&format!(
                    "{}{inner}{}",
                    before.repeat(depth),
                    after.repeat(depth)
                ));
            }
        }
    }
    let empty = ["{}", "[]", "null", "[[]]", r#"{"a":[]}"#];
    for end in [
        "{\"t\":\"R\",\"x\":#}",
        "{\"x\":#,\"t\":\"R\"}",
        "{\"y\":#,\"t\":\"R\",\"x\":null}",
    ] {
        let inner: Vec<_> = empty.iter().map(|empty| end.replace('#', empty)).collect();
        let inner: Vec<_> = inner.iter().map(String::as_str).collect();
        for around in [r#"{"t":"N","next":$}"#, r#"{"next":$,"t":"N"}"#] {
            nested::<Inside<()>>(around, &inner);
            nested::<Inside<Mark>>(around, &inner);
            nested::<Inside<Vec<()>>>(around, &inner);
            nested::<Inside<Option<Two>>>(around, &inner);
        }
    }
    nested::<Nowhere<u8>>("[$]", &["1", "[]", "{}", r#"{"x":1}"#]);
    nested::<Outside<()>>(
        r#"{"N":$}"#,
        &[
            r#"{"V":null}"#,
            r#"{"V":{}}"#,
            r#"{"R":{"x":null}}"#,
            r#"{"P":[]}"#,
        ],
    );
    for around in [r#"{"t":"N","c":$}"#, r#"{"c":$,"t":"N"}"#] {
        nested::<Beside<()>>(
            around,
            &[
                r#"{"t":"V","c":{}}"#,
                r#"{"c":{},"t":"V"}"#,
                r#"{"c":null,"t":"V"}"#,
            ],
        );
    }
}

/// A function of its own in every place that takes one.
#[derive(Debug, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
enum WithOutside {
    V(#[serde(with = "doubled")] u32),
    P(#[serde(with = "doubled")] u32, u8),
    R {
        #[serde(with = "doubled")]
        x: u32,
    },
}

#[derive(Debug, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
#[serde(tag = "t")]
enum WithInside {
    R {
        #[serde(with = "doubled")]
        x: u32,
        #[serde(default, deserialize_with = "given")]
        #[json(deserialize_with = "read_given")]
        y: Option<u8>,
    },
}

#[derive(Debug, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
#[serde(tag = "t", content = "c")]
enum WithBeside {
    V(#[serde(with = "doubled")] u32),
    G(
        #[serde(deserialize_with = "given")]
        #[json(deserialize_with = "read_given")]
        Option<u8>,
    ),
    P(u8, #[serde(with = "doubled")] u32),
    S(#[serde(skip)] u8),
}

#[derive(Debug, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
#[serde(untagged)]
enum WithNowhere {
    V(#[serde(with = "doubled")] u32),
    R {
        #[serde(with = "doubled")]
        x: u32,
    },
    S(#[serde(skip)] u8),
}

#[derive(Debug, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
struct WithTuple(u8, #[serde(with = "doubled")] u32);

#[derive(Debug, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
struct WithSingle(#[serde(with = "doubled")] u32);

#[test]
fn functions_in_every_place() {
    judge_for::<WithOutside>(&[r#"{"V":4}"#, r#"{"P":[2,1]}"#, r#"{"R":{"x":0}}"#], 9_000);
    judge_for::<WithInside>(&[r#"{"t":"R","x":4,"y":1}"#, r#"{"x":4,"t":"R"}"#], 9_000);
    judge_for::<WithBeside>(
        &[
            r#"{"t":"V","c":4}"#,
            r#"{"t":"G"}"#,
            r#"{"c":1,"t":"G"}"#,
            r#"{"t":"P","c":[1,2]}"#,
            r#"{"t":"S","c":null}"#,
        ],
        9_000,
    );
    judge_for::<WithNowhere>(&["4", r#"{"x":2}"#, "null"], 9_000);
    judge_for::<WithTuple>(&["[1,2]"], 9_000);
    judge_for::<WithSingle>(&["2"], 9_000);
}

#[test]
fn options_in_a_tagged_variant_hide_nothing() {
    fn both<T: serde::de::DeserializeOwned + ReadJson + PartialEq + std::fmt::Debug>(text: &str) {
        super::both::<MayBeIn<T>>(text);
    }
    for text in [
        r#"{"t":"O"}"#,
        r#"{"t":"O","a":1}"#,
        r#"{"a":1,"t":"O"}"#,
        r#"{"t":"O","a":}"#,
        r#"{"t":"O","a":false}"#,
        r#"{"a":1,"a":2,"t":"O"}"#,
        r#"["O"]"#,
        r#"["O",1]"#,
        r#"["O",1,2]"#,
    ] {
        both::<One>(text);
        both::<Two>(text);
        both::<BTreeMap<String, u8>>(text);
        both::<Box<Option<One>>>(text);
    }
    // the name of an entry is read before its value
    for text in [
        r#"{"t":"O","1":null}"#,
        r#"{"t":"O","1":1}"#,
        r#"{"t":"O","x":null}"#,
        r#"{"t":"O"}"#,
    ] {
        both::<BTreeMap<u8, u8>>(text);
    }
}

#[derive(Debug, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
#[serde(rename_all = "camelCase")]
struct Needs {
    first_one: u8,
    second: String,
    #[serde(default)]
    may_lack: bool,
    third: Vec<u8>,
    fourth: Option<u8>,
    #[serde(rename = "a")]
    last: f32,
}

#[derive(Debug, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
struct NeedsFlat {
    own: u8,
    #[serde(flatten)]
    inner: Needs,
    after: u8,
    #[serde(flatten)]
    held: Holds<One>,
}

/// Whoever asks which fields a request lacks, one after the other, learns the order of the type.
#[test]
fn missing_fields_are_named_in_the_order_of_the_type() {
    fn subsets<T: Judged>(fields: &[&str], before: &str, after: &str) {
        let mut orders = vec![fields.to_vec()];
        orders.push(fields.iter().rev().copied().collect());
        for turn in 1..fields.len() {
            orders.push([&fields[turn..], &fields[..turn]].concat());
        }
        for order in orders {
            for chosen in 0..1_u32 << order.len() {
                let some = order
                    .iter()
                    .enumerate()
                    .filter(|(at, _)| chosen >> at & 1 == 1);
                let some: Vec<_> = some.map(|(_, field)| *field).collect();
                beside::<T>(&format!("{before}{}{after}", some.join(",")));
            }
        }
    }
    let needs = [
        r#""firstOne":1"#,
        r#""second":"x""#,
        r#""third":[]"#,
        r#""fourth":1"#,
        r#""a":0.5"#,
    ];
    subsets::<Needs>(&needs, "{", "}");
    subsets::<Outside<Needs>>(&needs, r#"{"V":{"#, "}}");
    subsets::<Nowhere<Needs>>(&needs, "{", "}");
    let tagged = [&needs[..], &[r#""t":"V""#]].concat();
    subsets::<Holds<Needs>>(&tagged, "{", "}");
    subsets::<Beside<Needs>>(&needs, r#"{"t":"V","c":{"#, "}}");
    subsets::<Beside<Needs>>(&needs, r#"{"c":{"#, r#"},"t":"V"}"#);
    subsets::<Beside<u8>>(&[r#""t":"V""#, r#""c":1"#], "{", "}");
    let flat = [
        &needs[..3],
        &[r#""own":1"#, r#""after":2"#, r#""t":"V""#, r#""a":1"#],
    ]
    .concat();
    subsets::<NeedsFlat>(&flat, "{", "}");
    for list in [
        "[]",
        "[1]",
        "[1,\"\"]",
        "[1,\"\",true]",
        "[1,\"\",true,[]]",
        "[1,\"\",true,[],null]",
    ] {
        beside::<Needs>(list);
        beside::<Holds<Needs>>(&list.replacen('[', "[\"V\",", 1).replace(",]", "]"));
        beside::<Beside<Needs>>(&format!(r#"{{"t":"V","c":{list}}}"#));
    }
}

/// Every token of the type belongs to whoever calls the macro, and none to the macro.
macro_rules! made_by_tokens {
    ($($all:tt)*) => {
        #[derive(Debug, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
        #[serde(tag = "op", rename_all = "camelCase", rename_all_fields = "camelCase")]
        enum ByTokens { $($all)* }

        #[allow(dead_code)]
        #[derive(Debug, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
        #[serde(rename_all = "camelCase", rename_all_fields = "camelCase", deny_unknown_fields)]
        enum ByTokensOutside { $($all)* }
    };
}

made_by_tokens! {
    SetCells {
        at_row: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        some_text: Option<String>,
        #[serde(deserialize_with = "given")]
        #[json(deserialize_with = "read_given")]
        flat: Option<u8>,
    },
    #[serde(rename(serialize = "setCells"), skip_deserializing)]
    SetCopied {
        at_row: u32,
    },
    #[serde(rename(serialize = "written", deserialize = "read"))]
    TwoNames,
    Whole(Box<One>),
}

#[test]
fn types_made_by_macros() {
    judge_read::<ByTokens>(&[
        r#"{"op":"setCells","atRow":1,"someText":"a","flat":1}"#,
        r#"{"flat":1,"op":"setCells","atRow":1}"#,
        r#"{"op":"read"}"#,
        r#"{"op":"whole","a":1}"#,
    ]);
    judge_read::<ByTokensOutside>(&[
        r#"{"setCells":{"atRow":1,"someText":"a","flat":1}}"#,
        r#""read""#,
        r#"{"whole":{"a":1}}"#,
    ]);
    let copied = ByTokens::SetCopied { at_row: 3 };
    assert_eq!(to_string(&copied), r#"{"op":"setCells","atRow":3}"#);
    assert_eq!(to_string(&copied), serde_json::to_string(&copied).unwrap());
}

fn judge_read<T: Judged>(texts: &[&str]) {
    for text in texts {
        assert!(beside::<T>(text), "{text}");
    }
    bend_and_judge::<T>(texts, 9_000);
}

#[derive(Debug, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
#[serde(untagged, deny_unknown_fields)]
enum StrictNowhere {
    Ref { range: String },
    Text { value: String, r#type: Option<u8> },
}

macro_rules! cased {
    ($($name:ident = $case:literal;)+) => {$(
        #[derive(Debug, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
        #[serde(rename_all = $case, rename_all_fields = $case)]
        enum $name {
            DarkBlueHTML,
            X2 { first_field: u8, a1_b: u8, r#type: u8, long_field_name_2: u8 },
        }
    )+};
}

cased! {
    Lower = "lowercase";
    Upper = "UPPERCASE";
    Pascal = "PascalCase";
    Camel = "camelCase";
    Snake = "snake_case";
    ScreamingSnake = "SCREAMING_SNAKE_CASE";
    Kebab = "kebab-case";
    ScreamingKebab = "SCREAMING-KEBAB-CASE";
}

#[test]
fn names_in_every_case() {
    fn same<T: Judged>(values: [T; 2]) {
        let text = serde_json::to_string(&values).unwrap();
        assert!(beside::<Vec<T>>(&text), "{text}");
    }
    macro_rules! all {
        ($($name:ident)+) => {$(
            same([$name::DarkBlueHTML, $name::X2 { first_field: 1, a1_b: 2, r#type: 3, long_field_name_2: 4 }]);
        )+};
    }
    all!(Lower Upper Pascal Camel Snake ScreamingSnake Kebab ScreamingKebab);
    judge_read::<StrictNowhere>(&[
        r#"{"range":"A1"}"#,
        r#"{"value":"x","type":1}"#,
        r#"{"value":"x"}"#,
    ]);
}

#[derive(Debug, PartialEq, Deserialize, ReadJson)]
#[serde(tag = "t", content = "c")]
enum ReadBeside<T> {
    V(T),
}

/// Read only, and only the name.
#[derive(Debug, PartialEq, Deserialize, ReadJson)]
#[serde(variant_identifier, rename_all = "camelCase")]
enum Name {
    #[serde(skip_deserializing)]
    Skipped,
    SetCell,
    #[serde(rename = "x")]
    Other,
}

#[test]
fn names_alone() {
    for text in [
        r#""setCell""#,
        r#""x""#,
        r#""Other""#,
        r#""skipped""#,
        "1",
        "null",
        r#"{"x":null}"#,
        "[]",
        "",
    ] {
        for around in [r#"{"t":"V","c":$}"#, r#"{"c":$,"t":"V"}"#] {
            both::<ReadBeside<Name>>(&around.replace('$', text));
        }
        both::<Vec<Name>>(&format!("[{text}]"));
    }
}

/// Read only: whatever stands there is passed over.
#[derive(Debug, PartialEq, Deserialize, ReadJson)]
struct PassesOver {
    x: serde::de::IgnoredAny,
}

#[derive(Debug, PartialEq, Deserialize, ReadJson)]
#[serde(tag = "t")]
enum PassesOverInside {
    R { x: serde::de::IgnoredAny },
}

#[test]
fn values_that_are_passed_over() {
    let deep = format!("{}1{}", "[".repeat(200), "]".repeat(200));
    for value in [
        "1",
        "1e400",
        "-",
        "1.",
        r#""\ud800""#,
        "[1,{\"a\":2}]",
        "nul",
        "",
        &deep,
    ] {
        both::<PassesOver>(&format!(r#"{{"x":{value}}}"#));
        both::<PassesOverInside>(&format!(r#"{{"t":"R","x":{value}}}"#));
        both::<PassesOverInside>(&format!(r#"{{"x":{value},"t":"R"}}"#));
    }
    both::<PassesOver>("{}");
    both::<PassesOver>("[1]");
}

/// serde writes names that are numbers into the object around a map, and does not read them back.
#[test]
fn maps_with_numbers_as_names_are_flattened() {
    #[derive(Debug, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
    struct Numbered {
        a: u8,
        #[serde(flatten)]
        rest: BTreeMap<i32, u8>,
    }
    let value = Numbered {
        a: 1,
        rest: BTreeMap::from([(-3, 2), (4, 5)]),
    };
    let text = r#"{"a":1,"-3":2,"4":5}"#;
    assert_eq!(to_string(&value), text);
    assert_eq!(serde_json::to_string(&value).unwrap(), text);
    assert!(!both::<Numbered>(text));
    assert!(both::<Numbered>(r#"{"a":1}"#));
}

/// Somebody else's, which has neither serde's traits nor ours.
#[derive(Debug, PartialEq)]
pub struct Foreign(u8);

fn write_foreign(value: &Foreign, out: &mut String) {
    value.0.write_json(out);
}

fn read_foreign(r: &mut super::TextReader<'_>) -> std::result::Result<Foreign, super::Refused> {
    u8::read_json(r).map(Foreign)
}

#[derive(Debug, PartialEq, WriteJson, ReadJson)]
#[serde(tag = "t", content = "c")]
enum HoldsForeign<T> {
    One(#[json(serialize_with = "write_foreign", deserialize_with = "read_foreign")] Foreign),
    Two(
        #[json(serialize_with = "write_foreign", deserialize_with = "read_foreign")] Foreign,
        u8,
    ),
    Record {
        #[json(serialize_with = "write_foreign", deserialize_with = "read_foreign")]
        x: Foreign,
    },
    Or(T),
}

#[test]
fn a_function_reads_what_is_no_type_of_ours() {
    let of = super::from_str::<HoldsForeign<u8>>;
    for text in [
        r#"{"t":"One","c":1}"#,
        r#"{"t":"Two","c":[1,2]}"#,
        r#"{"t":"Record","c":{"x":1}}"#,
    ] {
        assert_eq!(to_string(&of(text).unwrap()), text);
    }
    for name in ["One", "Two", "Record", "Or"] {
        let error = of(&format!(r#"{{"t":"{name}"}}"#)).unwrap_err();
        let words = "$.c: the field is missing at line 1 column 1";
        assert_eq!(error.message(), words);
    }
}

/// Items of the type with the names that the derives use.
#[test]
fn a_type_may_have_items_of_its_own() {
    #[derive(Debug, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
    #[serde(default, deny_unknown_fields)]
    struct Mine {
        read: u8,
        #[serde(flatten)]
        one: One,
    }
    #[derive(Debug, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
    #[serde(tag = "t")]
    enum Ours {
        Shape { absent: u8 },
        Read(Mine),
    }
    #[allow(
        dead_code,
        clippy::should_implement_trait,
        clippy::self_named_constructors
    )]
    impl Mine {
        const SHAPE: &'static str = "mine";
        const OPTIONAL: u8 = 1;
        fn read_json(_: u8) {}
        fn write_json(_: u8) {}
        fn read_fields() {}
        fn write_fields() {}
        fn absent() {}
        fn default() -> u8 {
            1
        }
        fn clone() {}
    }
    #[allow(dead_code)]
    impl Ours {
        const SHAPE: u8 = 1;
        fn read_fields() {}
        fn absent() {}
    }
    impl Default for Mine {
        fn default() -> Self {
            Self {
                read: 7,
                one: One::default(),
            }
        }
    }
    beside::<Mine>(r#"{"read":1,"a":2}"#);
    beside::<Mine>(r#"{"a":2,"b":1}"#);
    beside::<Ours>(r#"{"t":"Shape","absent":2}"#);
    beside::<Ours>(r#"{"t":"Read","read":1,"a":2}"#);
    beside::<Vec<Ours>>(r#"[["Shape",2]]"#);
}
