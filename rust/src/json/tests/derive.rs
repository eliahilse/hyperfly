//! serde's derives and ours stand on the same types. Every text goes through both, and what they
//! write, take and refuse has to be the same to the byte.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::fmt::{Debug, Write as _};
use std::num::NonZero;
use std::ops::Range;

use indexmap::IndexMap;
use serde::{de::DeserializeOwned, Deserialize, Serialize};

use super::{both_refuse, from_str, to_string, ReadJson, Refused, TextReader, WriteJson};

pub trait Judged: Serialize + DeserializeOwned + WriteJson + ReadJson + PartialEq + Debug {}
impl<T: Serialize + DeserializeOwned + WriteJson + ReadJson + PartialEq + Debug> Judged for T {}

/// Whether both read `text`, and write it the same.
pub fn beside<T: Judged>(text: &str) -> bool {
    match (serde_json::from_str::<T>(text), from_str::<T>(text)) {
        (Ok(old), Ok(new)) => {
            assert_eq!(new, old, "{text}");
            assert_eq!(
                to_string(&new),
                serde_json::to_string(&old).unwrap(),
                "{text}"
            );
            true
        }
        (Err(old), Err(new)) => {
            both_refuse(&old, &new, text);
            false
        }
        (old, new) => panic!("{text}\n ours  {new:?}\n serde {old:?}"),
    }
}

/// JSON that may say a name twice, and may be none at all.
#[derive(Clone)]
enum Json {
    Raw(String),
    List(Vec<Json>),
    Record(Vec<(String, Json)>),
}

impl Json {
    fn read(text: &str) -> Self {
        fn of(value: serde_json::Value) -> Json {
            match value {
                serde_json::Value::Array(items) => Json::List(items.into_iter().map(of).collect()),
                serde_json::Value::Object(fields) => Json::Record(
                    fields
                        .into_iter()
                        .map(|(name, value)| (name, of(value)))
                        .collect(),
                ),
                other => Json::Raw(other.to_string()),
            }
        }
        of(serde_json::from_str(text).unwrap())
    }

    fn write(&self, dice: &mut Dice, out: &mut String) {
        let space = |dice: &mut Dice, out: &mut String| {
            if dice.one_in(24) {
                out.push_str(dice.pick(&[" ", "\n", "\t \r\n"]));
            }
        };
        space(dice, out);
        match self {
            Self::Raw(text) => out.push_str(text),
            Self::List(items) => {
                out.push('[');
                for (at, item) in items.iter().enumerate() {
                    out.push_str(if at == 0 { "" } else { "," });
                    item.write(dice, out);
                    space(dice, out);
                }
                out.push(']');
            }
            Self::Record(fields) => {
                out.push('{');
                for (at, (name, value)) in fields.iter().enumerate() {
                    out.push_str(if at == 0 { "" } else { "," });
                    space(dice, out);
                    write_name(name, dice, out);
                    space(dice, out);
                    out.push(':');
                    value.write(dice, out);
                    space(dice, out);
                }
                out.push('}');
            }
        }
        space(dice, out);
    }

    fn size(&self) -> usize {
        1 + match self {
            Self::Raw(_) => 0,
            Self::List(items) => items.iter().map(Self::size).sum(),
            Self::Record(fields) => fields.iter().map(|(_, value)| value.size()).sum(),
        }
    }

    fn at(&mut self, place: &mut usize) -> Option<&mut Self> {
        if *place == 0 {
            return Some(self);
        }
        *place -= 1;
        match self {
            Self::Raw(_) => None,
            Self::List(items) => items.iter_mut().find_map(|item| item.at(place)),
            Self::Record(fields) => fields.iter_mut().find_map(|(_, value)| value.at(place)),
        }
    }

    /// Another value, entry, name or order at one place.
    fn bend(&mut self, dice: &mut Dice, names: &[String]) {
        let mut place = dice.below(self.size());
        let Some(node) = self.at(&mut place) else {
            return;
        };
        match node {
            Self::List(items) if !items.is_empty() && !dice.one_in(3) => {
                let at = dice.below(items.len());
                match dice.below(3) {
                    0 => drop(items.remove(at)),
                    1 => items.insert(at, items[at].clone()),
                    _ => items.truncate(at),
                }
            }
            Self::Record(fields) if !fields.is_empty() && !dice.one_in(6) => {
                let at = dice.below(fields.len());
                let other = dice.below(fields.len());
                match dice.below(7) {
                    0 => drop(fields.remove(at)),
                    1 => fields.insert(other, fields[at].clone()),
                    2 => fields.swap(at, other),
                    3 => fields[at].0 = names[dice.below(names.len())].clone(),
                    4 => fields.insert(other, (fields[at].0.clone(), any(dice))),
                    5 => fields.insert(at, (names[dice.below(names.len())].clone(), any(dice))),
                    _ => {
                        let values = fields.drain(..).map(|(_, value)| value).collect();
                        *node = Self::List(values);
                    }
                }
            }
            _ => *node = any(dice),
        }
    }
}

/// Some names are spelled with an escape, those of numbers too.
fn write_name(name: &str, dice: &mut Dice, out: &mut String) {
    let text = serde_json::to_string(name).unwrap();
    match name.chars().next().filter(char::is_ascii_alphanumeric) {
        Some(first) if dice.one_in(16) => {
            write!(out, "\"\\u{:04x}{}", u32::from(first), &text[2..]).unwrap();
        }
        _ => out.push_str(&text),
    }
}

fn any(dice: &mut Dice) -> Json {
    Json::Raw(
        dice.pick(&[
            "null",
            "true",
            "false",
            "0",
            "-0",
            "1",
            "-1",
            "2",
            "255",
            "256",
            "65536",
            "-129",
            "4294967296",
            "9007199254740993",
            "18446744073709551615",
            "18446744073709551616",
            "-9223372036854775808",
            "-9223372036854775809",
            "0.0",
            "-0.0",
            "0.1",
            "1.5",
            "15.066667",
            "1e21",
            "1e39",
            "1e400",
            "-1e-400",
            "1.0000000596046448",
            "4.000000238418579",
            "16777217",
            "\"\"",
            "\"x\"",
            "\"center\"",
            "\"א🦀\\u0000\\\"\"",
            "\"\\ud83d\"",
            "\"\\udbff\\udfff\"",
            "\"\\ud800\\udbff\"",
            "\"\\ud800\\n\"",
            "\"\\udc00\"",
            "\"a\\x\"",
            "\"\\u12g4\"",
            "[]",
            "{}",
            "[[]]",
            "{\"a\":{\"b\":[1e400]}}",
            "[1,2]",
            "[1,2,3]",
            "{\"x\":1}",
            "{\"center\":null}",
            "{\"center\":{}}",
            "{\"a\":1,\"b\":2}",
            "nul",
            "tru",
            "01",
            "1.",
            "-",
            ".5",
            "+1",
            "'x'",
            "",
            "[1,]",
            "{\"x\":1,}",
            "{x:1}",
            "\"\n\"",
        ])
        .to_owned(),
    )
}

/// The same numbers in every run.
struct Dice(u64);

impl Dice {
    fn below(&mut self, end: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % end as u64) as usize
    }

    fn one_in(&mut self, chances: usize) -> bool {
        self.below(chances) == 0
    }

    fn pick<'a>(&mut self, all: &[&'a str]) -> &'a str {
        all[self.below(all.len())]
    }
}

fn names(node: &Json, all: &mut Vec<String>) {
    match node {
        Json::Raw(_) => {}
        Json::List(items) => items.iter().for_each(|item| names(item, all)),
        Json::Record(fields) => {
            for (name, value) in fields {
                all.push(name.clone());
                names(value, all);
            }
        }
    }
}

/// Runs `texts` through both, then bent ones.
pub fn judge<T: Judged>(texts: &[&str]) {
    judge_for::<T>(texts, 4_000);
}

/// Runs `texts` and bent ones through both; all of `texts` have to be taken.
pub fn judge_for<T: Judged>(texts: &[&str], rounds: usize) {
    for text in texts {
        assert!(beside::<T>(text), "a text to begin with is taken: {text}");
    }
    let (taken, rounds) = bend_and_judge::<T>(texts, rounds);
    let refused = rounds - taken;
    assert!(
        taken * 50 > rounds && refused * 50 > rounds,
        "{taken} taken, {refused} refused"
    );
}

/// Puts a value so deep that what was looked at is kept in mind.
#[derive(Debug, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
#[serde(tag = "t")]
pub enum Under<T> {
    N { next: Box<Under<T>> },
    V { value: T },
}

/// `text` under levels that mostly name themselves behind it. About four of five have a second
/// mistake at one of the levels.
fn under(dice: &mut Dice, text: &str) -> String {
    let (mut before, mut after) = (String::new(), String::new());
    for _ in 0..15 + dice.below(20) {
        let (name, end) = match dice.below(60) {
            0..10 => (r#""t":"N","#, ""),
            10 => ("", r#","t":"N","t":"N""#),
            11 => ("", r#","t":"X""#),
            12 => ("", r#","next":1,"t":"N""#),
            13 => ("", r#","t":"N" 1"#),
            14..20 => ("\n", ",\n\"t\":\"N\""),
            _ => ("", r#","t":"N""#),
        };
        before.push_str(&format!(r#"{{{name}"next":"#));
        after.insert_str(0, &format!("{end}}}"));
    }
    format!(r#"{before}{{"value":{text},"t":"V"}}{after}"#)
}

/// How many of the bent texts were taken, and how many there were.
pub fn bend_and_judge<T: Judged>(texts: &[&str], rounds: usize) -> (usize, usize) {
    bend_and_judge_but::<T>(texts, rounds, |_, _| false)
}

/// As [`bend_and_judge`], without the texts that are `other` by intent, by themselves or behind a tag.
pub fn bend_and_judge_but<T: Judged>(
    texts: &[&str],
    rounds: usize,
    other: fn(&str, bool) -> bool,
) -> (usize, usize) {
    let rounds = rounds * times();
    let seed = std::env::var("JSON_SEED").map_or(0, |seed| seed.parse::<u64>().unwrap());
    let mut dice = Dice(0x9e37_79b9_7f4a_7c15 ^ seed);
    let mut taken = 0;
    let mut known = [
        "nobody", "center", "", "1", "-1", "+1", "01", "1x", "300", "a b",
    ]
    .map(str::to_owned)
    .to_vec();
    let nodes: Vec<_> = texts.iter().map(|text| Json::read(text)).collect();
    nodes.iter().for_each(|node| names(node, &mut known));
    for text in texts {
        beside::<T>(text);
        for end in 0..text.len() {
            if text.is_char_boundary(end) {
                beside::<T>(&text[..end]);
                beside::<T>(&format!("{}\n{}", &text[..end], &text[end..]));
                beside::<T>(&format!("{}!{}", &text[..end], &text[end..]));
            }
        }
    }
    for round in 0..rounds {
        let mut node = nodes[round % nodes.len()].clone();
        for _ in 0..dice.below(4) {
            node.bend(&mut dice, &known);
        }
        let mut text = String::new();
        node.write(&mut dice, &mut text);
        if other(&text, false) {
            continue;
        }
        taken += usize::from(beside::<T>(&text));
        if dice.one_in(8) && !other(&text, true) {
            beside::<Under<T>>(&under(&mut dice, &text));
        }
    }
    println!("judged {rounds}, taken {taken}");
    (taken, rounds)
}

/// How often the usual number of rounds.
fn times() -> usize {
    std::env::var("JSON_TIMES").map_or(1, |times| times.parse().unwrap())
}

fn is_false(value: &bool) -> bool {
    !value
}

fn seven() -> u32 {
    7
}

fn is_seven(value: &u32) -> bool {
    *value == 7
}

#[derive(Debug, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
#[serde(rename_all = "camelCase")]
struct Plain {
    first_field: u32,
    #[serde(rename = "type")]
    kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    may_be: Option<f32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    lists: Vec<Vec<i16>>,
    #[serde(default)]
    flag: bool,
    #[serde(default = "seven")]
    seven: u32,
    #[serde(default = "seven", skip_serializing_if = "is_seven")]
    also_seven: u32,
    #[serde(default, rename = "WITH-rename", skip_serializing_if = "is_false")]
    with_rename: bool,
    #[serde(default = "seven", rename = "all", skip_serializing_if = "is_seven")]
    all_three: u32,
    #[serde(skip)]
    hidden: Option<u8>,
    #[serde(skip, default = "seven")]
    _hidden_seven: u32,
    #[serde(default, skip_serializing)]
    only_read: i64,
    #[serde(rename = "value", skip_serializing_if = "Option::is_none")]
    some: Option<Option<u8>>,
    r#true: f64,
}

#[test]
fn plain_records() {
    judge::<Plain>(&[
        r#"{"firstField":1,"type":"a","mayBe":15.066667,"lists":[[1,-2],[]],"flag":true,"seven":8,"alsoSeven":9,"WITH-rename":true,"all":1,"onlyRead":-5,"value":3,"true":0.1}"#,
        r#"{"firstField":0,"type":"","true":-0.0}"#,
        r#"[1,"a",null,[],false,7,7,true,0,0,null,1]"#,
    ]);
}

#[derive(Debug, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
struct Closed {
    #[serde(alias = "wider", alias = "WIDE")]
    wide_name: Shade,
    inner: Option<Box<Closed>>,
    pair: (u8, String),
    three: [f32; 3],
    named: BTreeMap<String, Side>,
}

#[derive(Debug, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
#[serde(rename_all = "camelCase")]
pub enum Shade {
    DarkBlue,
    #[serde(rename = "center")]
    Middle,
    #[serde(rename = "LIGHT", alias = "Light")]
    Light,
}

#[derive(Debug, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
enum Side {
    TopLeft,
    Bottom,
}

#[test]
fn closed_records() {
    judge::<Closed>(&[
        r#"{"wide-name":"darkBlue","inner":{"wide-name":"center","inner":null,"pair":[255,"x"],"three":[0.1,1e38,-0.0],"named":{}},"pair":[0,""],"three":[1,2,3],"named":{"א":"TOP_LEFT","b":"BOTTOM"}}"#,
        r#"{"wider":"center","inner":{"WIDE":"center","pair":[1,""],"three":[0,0,0],"named":{}},"pair":[0,""],"three":[1,2,3],"named":{}}"#,
        r#"["Light",null,[1,"1"],[0,0,0],{"z":{"BOTTOM":null},"a":"TOP_LEFT"}]"#,
    ]);
    judge::<Vec<Shade>>(&[r#"["darkBlue","center",{"LIGHT":null},"Light"]"#]);
}

#[derive(Debug, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
struct Own {
    width: f64,
    line_name: String,
    #[serde(default)]
    none: u8,
    #[serde(default = "seven")]
    seven: u32,
    #[serde(skip)]
    cached: u8,
}

impl Default for Own {
    fn default() -> Self {
        Self {
            width: 2.5,
            line_name: "thin".to_owned(),
            none: 9,
            seven: 9,
            cached: 9,
        }
    }
}

#[test]
fn defaults_of_the_record() {
    judge::<Own>(&[
        "{}",
        "[]",
        "[1]",
        r#"{"lineName":"a","none":1,"width":1e300,"seven":1}"#,
    ]);
    assert_eq!(from_str::<Own>("{}").unwrap().cached, 9);
    assert_eq!(serde_json::from_str::<Own>("{}").unwrap().cached, 9);
}

#[derive(Debug, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
pub struct One {
    a: u8,
}

impl Default for One {
    fn default() -> Self {
        Self { a: 7 }
    }
}

#[derive(Debug, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
#[serde(deny_unknown_fields)]
pub struct Two {
    a: Option<One>,
    b: Option<String>,
}

#[derive(Debug, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
#[serde(deny_unknown_fields)]
struct Nothing {}

#[derive(Debug, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
pub struct Mark;

#[derive(Debug, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
struct Wrapped(Option<Vec<u32>>);

#[derive(Debug, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
struct Place(
    u32,
    #[serde(default)] String,
    #[serde(default = "seven")] u32,
);

#[derive(Debug, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
struct Hollow(#[serde(skip)] u8, #[serde(skip)] String);

#[derive(Debug, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
struct Holed(u8, #[serde(skip, default = "seven")] u32, bool);

#[derive(Debug, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
struct Small {
    two: Two,
    none: Nothing,
    mark: Mark,
    wrapped: Wrapped,
    place: Place,
    cow: Cow<'static, str>,
}

#[test]
fn small_shapes() {
    judge::<One>(&[r#"{"a":1}"#, "[2]"]);
    judge::<Two>(&["{}", r#"{"a":{"a":1},"b":"x"}"#, "[null,null]"]);
    judge::<Nothing>(&["{}", "[]"]);
    judge::<Wrapped>(&["null", "[1,2]"]);
    judge::<Place>(&["[1]", r#"[1,"x",3]"#]);
    judge::<Hollow>(&["[]"]);
    judge::<Holed>(&["[1,true]"]);
    judge::<Small>(&[
        r#"{"two":{},"none":{},"mark":null,"wrapped":[1],"place":[0,"a"],"cow":"\n"}"#,
        r#"[[null,"b"],[],null,null,[3],"c"]"#,
    ]);
}

#[derive(Debug, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Step {
    Nothing,
    MoveBy(f32),
    Within(Option<u8>),
    Between(u8, #[serde(default)] i8),
    SetText {
        at_row: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        new_text: Option<String>,
    },
    #[serde(rename_all = "UPPERCASE")]
    Loud {
        word: bool,
    },
    Hidden(#[serde(skip, default = "seven")] u32),
    Empty {},
}

#[test]
fn variants_with_values() {
    judge::<Vec<Step>>(&[
        r#"["nothing",{"moveBy":0.1},{"within":null},{"between":[1,-1]},{"setText":{"atRow":1,"newText":"a"}},{"loud":{"WORD":true}},"hidden",{"hidden":null},{"empty":{}}]"#,
        r#"[{"nothing":null},{"between":[1]},{"setText":[2]},{"loud":[false]},{"empty":[]}]"#,
    ]);
    judge::<Step>(&[r#"{"setText":{"atRow":1}}"#, r#""nothing""#]);
}

type Steady = std::hash::BuildHasherDefault<std::collections::hash_map::DefaultHasher>;

#[derive(Debug, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
#[serde(rename_all = "camelCase")]
struct Held {
    by_number: BTreeMap<u32, Box<[u8]>>,
    by_sign: BTreeMap<i8, Option<char>>,
    hashed: HashMap<String, (u8, i16, bool), Steady>,
    in_order: IndexMap<String, f32>,
    once: BTreeSet<i64>,
    queue: VecDeque<Box<str>>,
    nothing: (),
    letter: char,
    nonzero: Option<NonZero<u8>>,
    range: Range<i8>,
}

#[test]
fn lists_maps_and_pointers() {
    judge::<Held>(&[
        r#"{"byNumber":{"1":[1,2],"0":[]},"bySign":{"-3":"x","3":null},"hashed":{"a":[1,-2,true],"b":[0,0,false]},"inOrder":{"z":0.5,"a":1},"once":[3,1,3],"queue":["a","b"],"nothing":null,"letter":"א","nonzero":1,"range":{"start":-1,"end":5}}"#,
    ]);
    judge::<BTreeMap<u32, u8>>(&[r#"{"1":1,"22":2,"4294967295":3}"#]);
    judge::<BTreeMap<i8, u8>>(&[r#"{"-1":1,"22":2}"#]);
}

#[derive(Debug, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
#[serde(rename_all = "camelCase")]
pub struct Base {
    id: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    line_width: Option<f32>,
    #[serde(skip)]
    cached: bool,
}

#[derive(Debug, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
enum Node {
    Shape {
        #[serde(flatten)]
        base: Base,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        parts: Vec<Node>,
    },
    Group(Box<Group>),
    #[serde(rename = "line")]
    Straight {
        from_x: f32,
        to_x: Option<f64>,
    },
    Empty,
    Named(BTreeMap<String, i32>),
    Turned(Turn),
    Hidden(#[serde(skip)] u8),
    #[serde(other, rename = "unsupported")]
    Unknown,
}

#[derive(Debug, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
pub struct Group {
    #[serde(flatten)]
    base: Base,
    children: Vec<Node>,
}

/// Tagged inside another tagged one.
#[derive(Debug, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
#[serde(tag = "turn", rename_all = "kebab-case", deny_unknown_fields)]
pub enum Turn {
    QuarterLeft { by: f32, kind_of: Shade },
    Half,
    Full(Base),
}

#[test]
fn tagged_choices() {
    judge::<Node>(&[
        r#"{"kind":"shape","id":1,"lineWidth":0.1,"parts":[{"kind":"empty"},{"kind":"shape","id":2},{"kind":"line","fromX":15.066667,"toX":null}]}"#,
        r#"{"kind":"group","id":3,"children":[{"kind":"named","a":1,"b":-1},{"kind":"unsupported"}]}"#,
        r#"{"id":3,"children":[{"fromX":1e39,"kind":"line"}],"kind":"group"}"#,
        r#"{"kind":"turned","turn":"quarter-left","by":1.5,"kind_of":"center"}"#,
        r#"{"kind":"turned","turn":"half"}"#,
        r#"{"kind":"hidden"}"#,
        r#"{"turn":"full","id":7,"kind":"turned"}"#,
        r#"["turned","half"]"#,
        r#"["line",1,2]"#,
    ]);
    judge::<Vec<Turn>>(&[
        r#"[{"turn":"half"},{"by":1,"turn":"quarter-left","kind_of":{"center":null}},["full",1,2],{"turn":"full","id":1}]"#,
    ]);
}

#[derive(Debug, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
#[serde(deny_unknown_fields)]
struct Single {
    alone: Option<u8>,
}

#[derive(Debug, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
#[serde(deny_unknown_fields)]
struct Tight {
    before: u8,
    #[serde(flatten)]
    base: Base,
    #[serde(flatten)]
    closed: Single,
    #[serde(flatten, default)]
    one: One,
}

#[derive(Debug, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
struct Flat {
    before: u8,
    #[serde(flatten)]
    base: Base,
    #[serde(flatten)]
    turn: Turn,
    #[serde(default)]
    after: Option<String>,
}

#[derive(Debug, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
struct Loose {
    #[serde(flatten)]
    group: Group,
    #[serde(flatten)]
    may_be: Option<One>,
    #[serde(flatten)]
    rest: BTreeMap<String, Any>,
}

#[derive(Debug, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
#[serde(untagged)]
pub enum Any {
    Nothing,
    Flag(bool),
    Small(u8),
    Number(f32),
    Text(String),
    Pair(i8, String),
    Record {
        x: f32,
        #[serde(default)]
        y: Option<Box<Any>>,
    },
    Turned(Turn),
    Many(Vec<Any>),
}

#[test]
fn flattened_records() {
    judge::<Flat>(&[
        r#"{"before":1,"id":2,"lineWidth":0.1,"turn":"half","after":"x"}"#,
        r#"{"turn":"half","id":2,"before":1}"#,
    ]);
    judge::<Tight>(&[r#"{"before":1,"a":1,"id":2,"lineWidth":0.1}"#]);
    beside::<Flat>(r#"{"before":1,"id":2,"turn":"quarter-left","by":"x","turn":"half"}"#);
    judge::<Loose>(&[
        r#"{"id":1,"children":[{"kind":"empty","x":1}],"a":1,"b":{"x":1.5},"c":null}"#,
        r#"{"id":1,"lineWidth":1e39,"children":[],"more":[1,"x"]}"#,
    ]);
}

#[test]
fn untagged_choices() {
    judge::<Any>(&[
        r#"[null,true,1,0.1,"x",[1,"a"],{"x":1,"y":{"x":1e39}},{"turn":"half"},[[]],300]"#,
        r#"{"x":1,"y":null}"#,
    ]);
    judge::<Vec<Any>>(&[r#"[null,[1,2,3],{"turn":"full","id":1}]"#]);
}

#[derive(Debug, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
#[serde(tag = "type", content = "value", rename_all = "camelCase")]
pub enum Bullet {
    Inherit,
    Percent(f32),
    May(Option<u8>),
    Pair(u8, i8),
    Record { at: f32 },
}

#[derive(Debug, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
#[serde(tag = "t", content = "c", deny_unknown_fields)]
enum Strict {
    One(One),
    Two,
}

#[test]
fn choices_beside_their_name() {
    judge::<Vec<Bullet>>(&[
        r#"[{"type":"inherit"},{"type":"percent","value":0.1},{"value":1e39,"type":"percent"},{"type":"may"},{"type":"pair","value":[1,-1]},{"type":"record","value":{"at":1}},{"type":"inherit","value":null}]"#,
        r#"[["percent",1.5],["inherit",null]]"#,
    ]);
    judge::<Bullet>(&[r#"{"value":{"at":1e39},"type":"record"}"#]);
    judge::<Strict>(&[
        r#"{"t":"One","c":{"a":1}}"#,
        r#"{"c":{"a":1},"t":"One"}"#,
        r#"{"t":"Two"}"#,
    ]);
}

pub mod doubled {
    use super::*;

    pub fn serialize<S: serde::Serializer>(value: &u32, to: S) -> Result<S::Ok, S::Error> {
        to.serialize_u32(value * 2)
    }

    pub fn deserialize<'de, D: serde::Deserializer<'de>>(from: D) -> Result<u32, D::Error> {
        let value = u32::deserialize(from)?;
        let odd = || serde::de::Error::custom("an odd number");
        (value % 2 == 0).then_some(value / 2).ok_or_else(odd)
    }

    pub fn write_json(value: &u32, out: &mut String) {
        (value * 2).write_json(out);
    }

    pub fn read_json(r: &mut TextReader<'_>) -> Result<u32, Refused> {
        let value = u32::read_json(r)?;
        let half = (value % 2 == 0).then_some(value / 2);
        half.ok_or_else(|| r.refuse("an odd number"))
    }
}

pub fn given<'de, T: Deserialize<'de>, D: serde::Deserializer<'de>>(
    from: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(from).map(Some)
}

pub fn read_given<T: ReadJson>(r: &mut TextReader<'_>) -> Result<Option<T>, Refused> {
    T::read_json(r).map(Some)
}

#[derive(Debug, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct With {
    #[serde(with = "doubled")]
    twice: u32,
    #[serde(
        default,
        deserialize_with = "given",
        skip_serializing_if = "Option::is_none"
    )]
    #[json(deserialize_with = "read_given")]
    not_null: Option<u8>,
    #[serde(deserialize_with = "given")]
    #[json(deserialize_with = "read_given")]
    asked: Option<Shade>,
    #[serde(default = "seven", with = "doubled", rename = "W")]
    also: u32,
    number: Number,
    wrapped: Option<Clear>,
    perhaps: Perhaps,
}

#[derive(Debug, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
#[serde(transparent)]
pub struct Clear {
    only: Option<BTreeMap<String, f32>>,
    #[serde(skip)]
    _not: u8,
}

#[derive(Debug, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
#[serde(from = "Option<bool>")]
pub struct Perhaps(bool);

impl From<Option<bool>> for Perhaps {
    fn from(value: Option<bool>) -> Self {
        Self(value.unwrap_or(true))
    }
}

#[derive(Debug, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
#[serde(try_from = "Option<u8>")]
pub struct Tried(u8);

impl TryFrom<Option<u8>> for Tried {
    type Error = &'static str;

    fn try_from(value: Option<u8>) -> Result<Self, &'static str> {
        match value {
            Some(7) => Err("seven does not go"),
            value => Ok(Self(value.ok_or("nothing does not go")?)),
        }
    }
}

/// Kept as text, but a number for whoever reads it.
#[derive(Debug, PartialEq, Clone, Serialize, Deserialize, WriteJson, ReadJson)]
#[serde(try_from = "String", into = "String")]
pub struct Number(i32);

impl TryFrom<String> for Number {
    type Error = String;

    fn try_from(text: String) -> Result<Self, String> {
        text.parse()
            .map(Self)
            .map_err(|_| format!("no number: {text}"))
    }
}

impl From<Number> for String {
    fn from(number: Number) -> Self {
        number.0.to_string()
    }
}

#[derive(Debug, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
struct Both<A, B> {
    #[serde(flatten)]
    a: A,
    #[serde(flatten)]
    b: B,
}

#[derive(Debug, PartialEq, Clone, Serialize, Deserialize, WriteJson, ReadJson)]
#[serde(from = "Both<One, Second>", into = "OneAndTwo")]
struct Joined(u8, Option<String>);

#[derive(Debug, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
struct Second {
    b: Option<String>,
}

#[derive(Serialize, WriteJson)]
struct OneAndTwo {
    a: u8,
    b: Option<String>,
}

impl From<Both<One, Second>> for Joined {
    fn from(both: Both<One, Second>) -> Self {
        Self(both.a.a, both.b.b)
    }
}

impl From<Joined> for OneAndTwo {
    fn from(Joined(a, b): Joined) -> Self {
        Self { a, b }
    }
}

#[derive(Debug, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
struct Given<T> {
    value: Vec<T>,
    may_be: Option<T>,
}

#[test]
fn values_that_read_through_others() {
    judge::<With>(&[
        r#"{"twice":4,"notNull":1,"asked":"center","W":2,"number":"-5","wrapped":{"a":0.1}}"#,
        r#"{"twice":4,"asked":"center","number":"12"}"#,
        r#"[2,1,"center",4,"1",null,false]"#,
    ]);
    judge::<Joined>(&[r#"{"a":1,"b":"x"}"#, r#"{"a":1}"#]);
    judge::<Given<Joined>>(&[r#"{"value":[{"a":1,"b":"x"}],"may_be":{"b":null,"a":2}}"#]);
    judge::<Given<Bullet>>(&[r#"{"value":[{"type":"may"}]}"#]);
}

/// Lent to both of them, as if it were somebody else's.
#[derive(Debug, PartialEq)]
struct Far {
    x: f32,
    words: Vec<String>,
}

#[derive(Debug, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
#[serde(remote = "Far", deny_unknown_fields)]
struct FarDef {
    x: f32,
    #[serde(default)]
    words: Vec<String>,
}

#[derive(Debug, PartialEq)]
enum There {
    One { at: u8 },
    Other,
}

#[derive(Debug, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
#[serde(remote = "There", tag = "op", rename_all = "camelCase")]
enum ThereDef {
    One { at: u8 },
    Other,
}

#[derive(Debug, PartialEq, Serialize, Deserialize, WriteJson, ReadJson)]
struct Lent {
    #[serde(with = "FarDef")]
    far: Far,
    #[serde(with = "ThereDef")]
    there: There,
}

#[test]
fn types_of_others() {
    judge::<Lent>(&[
        r#"{"far":{"x":0.1,"words":["a"]},"there":{"op":"one","at":1}}"#,
        r#"{"far":[1],"there":{"op":"other"}}"#,
    ]);
}

/// Written only, out of what it borrows.
#[derive(Serialize, WriteJson)]
#[serde(rename_all = "camelCase")]
struct Borrowed<'a, T> {
    some_text: &'a str,
    list: &'a [One],
    #[serde(flatten)]
    base: &'a Base,
    #[serde(flatten)]
    other: T,
    #[serde(flatten)]
    may_be: Option<&'a BTreeMap<String, f32>>,
    three: [&'a u8; 3],
    lent: Cow<'a, [u8]>,
}

#[derive(Serialize, WriteJson)]
#[serde(tag = "kind", rename_all = "camelCase")]
enum Tagged<'a, T> {
    Table(&'a T),
    Row { cells: &'a [T] },
}

fn same<T: Serialize + WriteJson>(value: &T) {
    assert_eq!(to_string(value), serde_json::to_string(value).unwrap());
}

#[test]
fn borrowed_values() {
    let base = Base {
        id: 3,
        line_width: Some(0.1),
        cached: true,
    };
    let more = BTreeMap::from([("a \"b\"".to_owned(), 15.066_667_f32)]);
    for more in [None, Some(&more)] {
        same(&Borrowed {
            some_text: "מ\n",
            list: &[One { a: 1 }, One { a: 2 }],
            base: &base,
            other: Turn::Half,
            may_be: more,
            three: [&1, &2, &3],
            lent: Cow::Borrowed(&[7, 8]),
        });
    }
    same(&[Tagged::Table(&base), Tagged::Row { cells: &[] }]);
    same(&Tagged::Row {
        cells: std::slice::from_ref(&base),
    });
}

/// A record in a record in a record, far deeper than one that is read.
#[derive(Serialize, WriteJson, Default)]
struct Deep {
    children: Vec<Deep>,
}

#[test]
fn writing_has_no_depth_of_its_own() {
    let mut deep = Deep::default();
    for _ in 0..400 {
        deep = Deep {
            children: vec![deep],
        };
    }
    same(&deep);
}
