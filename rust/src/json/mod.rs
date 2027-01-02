//! JSON text straight from Rust types and back, as `serde_json` writes and reads them.

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::ops::Range;
use std::rc::Rc;

mod held;
mod macros;
mod record;
#[cfg(feature = "serde_json")]
mod serde_values;
mod value;
pub use crate::__json as json;
pub use held::{Name, WriteName};
#[cfg(feature = "derive")]
pub use hyperfly_derive::{ReadJson, WriteJson};
use record::elements;
pub use record::{
    apart, missing, must_be_there, needs_value, read_record, write_record, Adjacent, Choice,
    Fields, Rest, Shape, WriteFields,
};
pub use value::{pointer_child, Map, Place, Value};

#[cfg(all(test, feature = "derive", feature = "indexmap", feature = "serde_json"))]
mod tests;

/// Lists and records that lie this deep in each other are refused, unless the caller says otherwise.
const MAX_DEPTH: usize = 128;

/// At how many levels below each other [`TextReader::check`] notes what it has seen.
const NOTE_EVERY: usize = 16;

/// How much text [`WriteJson::feed`] gathers before it hands it on.
const PART_BYTES: usize = 4096;

/// A value that is written as JSON.
pub trait WriteJson {
    fn write_text(&self, out: &mut String);

    /// Hands the text to `take` until it wants no more. A long list goes in parts, so it never lies
    /// in memory as a whole.
    fn feed(&self, take: &mut dyn FnMut(&str) -> bool) {
        take(&to_text(self));
    }
}

/// A value that is read from JSON.
pub trait ReadJson: Sized {
    /// The fields, where the type is a record.
    const SHAPE: &'static Shape = &Shape::UNKNOWN;

    fn read(r: &mut TextReader<'_>) -> Result<Self, String>;

    /// The value of a field that the text does not have.
    fn missing(name: &str) -> Result<Self, String> {
        Self::absent().ok_or_else(|| missing(name))
    }

    /// Reads the type from the fields of a record around it.
    fn read_fields(_: &mut Fields<'_, '_>) -> Result<Self, String> {
        Err("can only flatten structs and maps".to_owned())
    }

    /// What a field reads as when the text does not have it.
    fn absent() -> Option<Self> {
        None
    }
}

pub fn to_text<T: WriteJson + ?Sized>(value: &T) -> String {
    let mut out = String::new();
    value.write_text(&mut out);
    out
}

pub fn utf16_len<T: WriteJson + ?Sized>(value: &T) -> usize {
    let mut len = 0;
    value.feed(&mut |part| {
        len += part.encode_utf16().count();
        true
    });
    len
}

pub fn from_text<T: ReadJson>(text: &str) -> Result<T, String> {
    read_whole(text, T::read)
}

/// As [`from_text`], for text that nests up to `depth` levels. The caller has a stack that holds
/// them.
pub fn from_deep_text<T: ReadJson>(text: &str, depth: usize) -> Result<T, String> {
    let mut r = TextReader::new(text);
    r.room = depth.saturating_add(1);
    whole_value(r, T::read)
}

/// As [`from_text`], where a refusal does not say at which place: for text that nobody wrote.
pub fn from_placeless_text<T: ReadJson>(text: &str) -> Result<T, String> {
    let mut r = TextReader::new(text);
    r.say = Say::Words;
    whole_value(r, T::read)
}

/// The type that a free value stands for. What it refuses, and how, is what `serde_json::from_value`
/// does.
pub fn from_value<T: ReadJson>(value: &Value) -> Result<T, String> {
    let text = to_text(value);
    let mut r = TextReader::new(&text);
    (r.say, r.source, r.room) = (Say::Words, Source::Tree, usize::MAX);
    whole_value(r, T::read)
}

/// What `read` makes of `text`, which holds nothing behind it.
pub fn read_whole<T>(
    text: &str,
    read: impl FnOnce(&mut TextReader<'_>) -> Result<T, String>,
) -> Result<T, String> {
    whole_value(TextReader::new(text), read)
}

fn whole_value<T>(
    mut r: TextReader<'_>,
    read: impl FnOnce(&mut TextReader<'_>) -> Result<T, String>,
) -> Result<T, String> {
    let value = read(&mut r)?;
    r.end()?;
    Ok(value)
}

/// Writes the fields of one record.
pub struct Record<'a> {
    out: &'a mut String,
    empty: bool,
}

impl<'a> Record<'a> {
    pub fn new(out: &'a mut String) -> Self {
        out.push('{');
        Self { out, empty: true }
    }

    pub fn field<T: WriteJson + ?Sized>(&mut self, name: &str, value: &T) {
        value.write_text(self.named(name));
    }

    pub fn field_unless<T: WriteJson + ?Sized>(
        &mut self,
        name: &str,
        value: &T,
        omit: impl FnOnce(&T) -> bool,
    ) {
        if !omit(value) {
            self.field(name, value);
        }
    }

    pub fn field_unless_default<T: WriteJson + Default + PartialEq>(
        &mut self,
        name: &str,
        value: &T,
    ) {
        if *value != T::default() {
            self.field(name, value);
        }
    }

    /// The text, just after `name`.
    pub fn named(&mut self, name: &str) -> &mut String {
        if !std::mem::take(&mut self.empty) {
            self.out.push(',');
        }
        write_str(name, self.out);
        self.out.push(':');
        self.out
    }

    /// The text, just after `name`: a comma, the name in quotes and a colon.
    #[inline(never)]
    pub fn literal(&mut self, name: &'static str) -> &mut String {
        let comma = usize::from(std::mem::take(&mut self.empty));
        self.out.push_str(&name[comma..]);
        self.out
    }

    pub fn end(self) {
        self.out.push('}');
    }
}

fn write_entries<E>(
    [open, close]: [char; 2],
    entries: impl IntoIterator<Item = E>,
    write: impl Fn(E, &mut String),
    out: &mut String,
) {
    out.push(open);
    for (index, entry) in entries.into_iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        write(entry, out);
    }
    out.push(close);
}

fn feed_entries<E>(
    [open, close]: [char; 2],
    entries: impl IntoIterator<Item = E>,
    write: impl Fn(E, &mut String),
    take: &mut dyn FnMut(&str) -> bool,
) {
    let mut part = String::from(open);
    for (index, entry) in entries.into_iter().enumerate() {
        if index > 0 {
            part.push(',');
        }
        write(entry, &mut part);
        if part.len() >= PART_BYTES {
            if !take(&part) {
                return;
            }
            part.clear();
        }
    }
    part.push(close);
    take(&part);
}

pub fn write_list<T: WriteJson>(values: impl IntoIterator<Item = T>, out: &mut String) {
    write_entries(['[', ']'], values, |value, out| value.write_text(out), out);
}

fn write_str(text: &str, out: &mut String) {
    out.push('"');
    let mut rest = text;
    loop {
        let plain = plain_bytes(rest.as_bytes());
        out.push_str(&rest[..plain]);
        let Some(byte) = rest.as_bytes().get(plain) else {
            break;
        };
        match byte {
            b'"' => out.push_str("\\\""),
            b'\\' => out.push_str("\\\\"),
            0x8 => out.push_str("\\b"),
            0xc => out.push_str("\\f"),
            b'\n' => out.push_str("\\n"),
            b'\r' => out.push_str("\\r"),
            b'\t' => out.push_str("\\t"),
            _ => write!(out, "\\u{byte:04x}").expect("text"),
        }
        rest = &rest[plain + 1..];
    }
    out.push('"');
}

/// What a refusal says.
#[derive(Clone, Copy, PartialEq)]
enum Say {
    /// What is wrong and where.
    Place,
    /// What is wrong; whoever reads around it knows where.
    Words,
    /// Nothing, because nobody will see it.
    Nothing,
}

/// What `serde_json` reads a value from. Once it holds it apart from the text, a few odd spellings of
/// it mean something else.
#[derive(Clone, Copy, PartialEq)]
enum Source {
    Text,
    /// What was held for one reader alone.
    Held,
    /// What others may read again.
    Shared,
    /// A free value.
    Tree,
}

/// Reads JSON, in any order of the fields and with space between its parts. What a derived reader
/// refuses and the words for it are those of serde_json.
#[derive(Clone)]
pub struct TextReader<'a> {
    text: &'a str,
    at: usize,
    /// How many more lists and records may open, and one.
    room: usize,
    say: Say,
    source: Source,
    seen: Option<Rc<RefCell<Seen>>>,
}

/// Values that were looked at once, by where they begin.
#[derive(Default)]
struct Seen {
    notes: BTreeMap<usize, Note>,
    /// What was refused last, and at which byte.
    wrong: (Rc<str>, usize),
}

#[derive(Clone)]
enum Note {
    /// Ends there.
    Right(usize),
    Wrong(Rc<str>, usize),
}

impl Seen {
    fn put(&mut self, start: usize, note: Note) {
        self.notes.insert(start, note);
        #[cfg(test)]
        tests::NOTES.with(|notes| notes.set(notes.get().max(self.notes.len())));
    }

    fn forget(&mut self, value: Range<usize>) {
        while let Some((&start, _)) = self.notes.range(value.clone()).next() {
            self.notes.remove(&start);
        }
    }
}

impl<'a> TextReader<'a> {
    pub fn new(text: &'a str) -> Self {
        Self {
            text,
            at: 0,
            room: MAX_DEPTH,
            say: Say::Place,
            source: Source::Text,
            seen: None,
        }
    }

    /// Goes back to `begin`, and keeps what was noted since.
    fn back_to(&mut self, begin: &Self) {
        let seen = self.seen.take();
        *self = begin.clone();
        self.seen = seen;
    }

    /// Refuses whatever follows the value.
    pub fn end(&mut self) -> Result<(), String> {
        match self.peek() {
            None => Ok(()),
            Some(_) => Err(self.wrong_next("trailing characters")),
        }
    }

    #[cold]
    fn wrong(&self, what: &str) -> String {
        self.wrong_at(what, self.at)
    }

    /// The byte that stands next is the wrong one.
    #[cold]
    fn wrong_next(&self, what: &str) -> String {
        self.wrong_at(what, self.at + 1)
    }

    #[cold]
    fn wrong_at(&self, what: &str, at: usize) -> String {
        if let Some(seen) = &self.seen {
            seen.borrow_mut().wrong = (what.into(), at);
        }
        match self.say {
            Say::Nothing => return String::new(),
            Say::Words => return what.to_owned(),
            Say::Place => {}
        }
        let before = &self.text.as_bytes()[..at.min(self.text.len())];
        #[cfg(test)]
        tests::PLACES.with(|places| places.set(places.get() + 1));
        let line = 1 + before.iter().filter(|byte| **byte == b'\n').count();
        let ends = before.iter().rposition(|byte| *byte == b'\n');
        let column = before.len() - ends.map_or(0, |end| end + 1);
        format!("{what} at line {line} column {column}")
    }

    /// Something else than `expected` stands here.
    #[cold]
    pub fn unexpected(&mut self, expected: &str) -> String {
        match self.found() {
            Ok(found) => self.wrong(&format!("invalid type: {found}, expected {expected}")),
            Err(wrong) => wrong,
        }
    }

    /// Takes what stands here and says what it is. Lists and records stay.
    fn found(&mut self) -> Result<String, String> {
        Ok(match self.peek() {
            Some(b'[') => "sequence".to_owned(),
            Some(b'{') => "map".to_owned(),
            Some(b'n') => {
                self.letters("null")?;
                "null".to_owned()
            }
            Some(b't') => {
                self.letters("true")?;
                "boolean `true`".to_owned()
            }
            Some(b'f') => {
                self.letters("false")?;
                "boolean `false`".to_owned()
            }
            Some(b'"') => format!("string {:?}", self.text()?),
            Some(b'-' | b'0'..=b'9') => {
                let number = self.digits()?;
                match whole(number) {
                    true => format!("integer `{number}`"),
                    false => format!("floating point `{}`", to_text(&self.float(number)?)),
                }
            }
            Some(_) => return Err(self.wrong_next("expected value")),
            None => return Err(self.wrong_next(UNFINISHED)),
        })
    }

    fn peek(&mut self) -> Option<u8> {
        let bytes = self.text.as_bytes();
        while let Some(byte) = bytes.get(self.at) {
            if !matches!(byte, b' ' | b'\n' | b'\r' | b'\t') {
                return Some(*byte);
            }
            self.at += 1;
        }
        None
    }

    fn take(&mut self, byte: u8) -> bool {
        let found = self.peek() == Some(byte);
        self.at += usize::from(found);
        found
    }

    fn colon(&mut self) -> Result<(), String> {
        if self.take(b':') {
            return Ok(());
        }
        let next = self.peek();
        Err(self.wrong_next(match next {
            Some(_) => "expected `:`",
            None => "EOF while parsing an object",
        }))
    }

    /// Takes `word`, of which the first letter stands here.
    fn letters(&mut self, word: &str) -> Result<(), String> {
        for expected in word.bytes() {
            let Some(letter) = self.text.as_bytes().get(self.at) else {
                return Err(self.wrong(UNFINISHED));
            };
            self.at += 1;
            if *letter != expected {
                return Err(self.wrong("expected ident"));
            }
        }
        Ok(())
    }

    fn open(&mut self, byte: u8, expected: &str) -> Result<(), String> {
        if self.peek() != Some(byte) {
            return Err(self.unexpected(expected));
        }
        self.room -= 1;
        if self.room == 0 {
            return Err(self.wrong_next("recursion limit exceeded"));
        }
        self.at += 1;
        Ok(())
    }

    /// Whether another entry follows before `end`, which stays.
    fn more(&mut self, first: &mut bool, end: u8) -> Result<bool, String> {
        let list = end == b']';
        let first = std::mem::take(first);
        match self.peek() {
            Some(byte) if byte == end => return Ok(false),
            Some(b',') if !first => {
                self.at += 1;
                match self.peek() {
                    Some(byte) if byte == end => return Err(self.wrong_next("trailing comma")),
                    None => return Err(self.wrong_next(UNFINISHED)),
                    _ => {}
                }
            }
            Some(_) if first => {}
            Some(_) => {
                return Err(self.wrong_next(match list {
                    true => "expected `,` or `]`",
                    false => "expected `,` or `}`",
                }));
            }
            None => return Err(self.wrong_next(unfinished(end))),
        }
        if !list && self.peek() != Some(b'"') {
            return Err(self.wrong_next("key must be a string"));
        }
        Ok(true)
    }

    /// Takes `end` behind the last of `count` entries, and gives a refusal from inside its place.
    fn close<T>(&mut self, value: Result<T, String>, end: u8, count: usize) -> Result<T, String> {
        let value = value.map_err(|wrong| self.settle(wrong, end))?;
        self.room += 1;
        if self.take(end) {
            return Ok(value);
        }
        if self.source != Source::Text {
            return Err(self.too_long(count));
        }
        Err(match self.peek() {
            Some(b',') if end == b'}' => self.wrong_next("trailing comma"),
            Some(b',') => {
                self.at += 1;
                match self.peek() {
                    Some(b']') => self.wrong_next("trailing comma"),
                    _ => self.wrong_next("trailing characters"),
                }
            }
            Some(_) => self.wrong_next("trailing characters"),
            None => self.wrong_next(unfinished(end)),
        })
    }

    /// More entries follow than the `count` that were read.
    #[cold]
    fn too_long(&mut self, count: usize) -> String {
        let (mut all, mut first) = (count, self.peek() != Some(b','));
        while self.more(&mut first, b']') == Ok(true) && self.check().is_ok() {
            all += 1;
        }
        let expected = match self.source {
            Source::Tree => "fewer elements in array".to_owned(),
            _ => elements(count) + " in sequence",
        };
        format!("invalid length {all}, expected {expected}")
    }

    #[cold]
    fn settle(&mut self, wrong: String, end: u8) -> String {
        if self.say != Say::Place || placed(&wrong) {
            return wrong;
        }
        if !self.take(end) && end == b']' && self.take(b',') {
            self.peek();
        }
        self.wrong(&wrong)
    }

    pub fn is_text(&mut self) -> bool {
        self.peek() == Some(b'"')
    }

    /// Takes the word that stands for nothing.
    pub fn null(&mut self) -> bool {
        self.peek();
        let found = self.text.as_bytes()[self.at..].starts_with(b"null");
        self.at += if found { 4 } else { 0 };
        found
    }

    /// Takes the word that stands for nothing, or refuses what is there.
    pub fn nothing(&mut self, expected: &str) -> Result<(), String> {
        match self.peek() {
            Some(b'n') => self.letters("null"),
            _ => Err(self.unexpected(expected)),
        }
    }

    /// Hands every entry of a list to `read`.
    pub fn list(
        &mut self,
        mut read: impl FnMut(&mut Self) -> Result<(), String>,
    ) -> Result<(), String> {
        self.open(b'[', "a sequence")?;
        let (mut first, mut entries) = (true, Ok(()));
        while entries.is_ok() {
            entries = match self.more(&mut first, b']') {
                Ok(true) => read(self),
                Ok(false) => break,
                Err(wrong) => Err(wrong),
            };
        }
        self.close(entries, b']', 0)
    }

    /// Hands every field of a record to `read`, which takes its value.
    pub fn record(
        &mut self,
        mut read: impl FnMut(&mut Self, &str) -> Result<(), String>,
    ) -> Result<(), String> {
        self.open(b'{', "a map")?;
        let (mut first, mut entries) = (true, Ok(()));
        while entries.is_ok() {
            entries = match self.more(&mut first, b'}') {
                Ok(true) => self.text().and_then(|name| {
                    self.colon()?;
                    read(self, &name)
                }),
                Ok(false) => break,
                Err(wrong) => Err(wrong),
            };
        }
        self.close(entries, b'}', 0)
    }

    /// Positional input must reach the last field without a default.
    pub fn fields(
        &mut self,
        names: &[&str],
        required_len: usize,
        mut read: impl FnMut(&mut Self, &str) -> Result<(), String>,
    ) -> Result<(), String> {
        if self.peek() != Some(b'[') {
            return self.record(read);
        }
        let mut index = 0;
        self.list(|r| {
            let name = names.get(index).ok_or_else(|| r.wrong("too many fields"))?;
            index += 1;
            read(r, name)
        })?;
        if index < required_len {
            return Err(self.wrong("too few fields"));
        }
        Ok(())
    }

    pub fn field<T: ReadJson>(&mut self, name: &str, slot: &mut Option<T>) -> Result<(), String> {
        if slot.is_some() {
            return Err(format!("duplicate field `{name}`"));
        }
        *slot = Some(T::read(self)?);
        Ok(())
    }

    /// Leaves the reader in place on failure.
    pub fn try_read<T: ReadJson>(&mut self) -> Result<T, String> {
        let mut candidate = self.clone();
        if candidate.say != Say::Nothing {
            // the place is looked up when a refusal leaves, not for every attempt
            candidate.say = Say::Words;
        }
        let value = T::read(&mut candidate);
        if value.is_ok() {
            self.at = candidate.at;
        }
        value
    }

    pub fn kind(&self) -> Result<String, String> {
        self.tag("kind")
    }

    pub fn tag(&self, key: &str) -> Result<String, String> {
        let mut tag = None;
        self.clone().record(|r, name| {
            if name != key {
                return r.skip();
            }
            if tag.replace(r.str()?).is_some() {
                return Err(format!("duplicate field `{key}`"));
            }
            Ok(())
        })?;
        tag.ok_or_else(|| format!("missing field `{key}`"))
    }

    pub fn skip(&mut self) -> Result<(), String> {
        if self.source != Source::Text {
            return self.check();
        }
        let start = self.at;
        match self.peek() {
            Some(b'{') => self.record(|r, _| r.skip()),
            Some(b'[') => self.list(Self::skip),
            Some(b'-' | b'0'..=b'9') => self.digits().map(drop),
            _ => self.check(),
        }?;
        self.forget(start);
        Ok(())
    }

    /// Skips a value that has to be one throughout: its numbers have a place in an `f64`, its text
    /// has no half characters, and it nests no deeper than a value that is read.
    fn check(&mut self) -> Result<(), String> {
        #[cfg(test)]
        tests::CHECKS.with(|checks| checks.set(checks.get() + 1));
        match self.peek() {
            Some(b'{' | b'[') if self.room % NOTE_EVERY == 0 => self.check_once(),
            _ => self.check_all(),
        }
    }

    /// A choice with its tag behind what it holds is looked at before it is read, and what it holds
    /// may be such a choice again: nothing is looked at once for every level around it, whether it
    /// is right or wrong.
    fn check_once(&mut self) -> Result<(), String> {
        let start = self.at;
        let seen = Rc::clone(self.seen.get_or_insert_with(Rc::default));
        let note = seen.borrow().notes.get(&start).cloned();
        match note {
            Some(Note::Right(end)) => {
                self.at = end;
                return Ok(());
            }
            Some(Note::Wrong(words, at)) => return Err(self.wrong_at(&words, at)),
            None => {}
        }
        let checked = self.check_all();
        let mut seen = seen.borrow_mut();
        let note = match &checked {
            Ok(()) => Note::Right(self.at),
            Err(_) => Note::Wrong(seen.wrong.0.clone(), seen.wrong.1),
        };
        seen.put(start, note);
        checked
    }

    /// The value from `start` to here was read, and is not read again unless it is held for somebody
    /// or a tagged record around it turns out wrong.
    fn forget(&self, start: usize) {
        if matches!(self.source, Source::Held | Source::Shared) {
            return;
        }
        if let Some(seen) = &self.seen {
            seen.borrow_mut().forget(start..self.at);
        }
    }

    fn check_all(&mut self) -> Result<(), String> {
        match self.peek() {
            Some(b'{') => self.record(|r, _| r.check()),
            Some(b'[') => self.list(Self::check),
            Some(b'"') => self.text().map(drop),
            Some(b'-' | b'0'..=b'9') => {
                let number = self.digits()?;
                self.float(number).map(drop)
            }
            _ => self.found().map(drop),
        }
    }

    /// For records that may hold more than we know.
    pub fn skip_field(&mut self, _: &str) -> Result<(), String> {
        if self.source != Source::Text {
            return self.check();
        }
        let (start, mut ends) = (self.at, Vec::new());
        loop {
            match self.peek() {
                Some(open @ (b'{' | b'[')) => {
                    self.at += 1;
                    let end = if open == b'{' { b'}' } else { b']' };
                    match self.peek() {
                        Some(byte) if byte == end => self.at += 1,
                        Some(_) => {
                            ends.push(end);
                            if end == b'}' {
                                self.skip_name()?;
                            }
                            continue;
                        }
                        None => return Err(self.wrong_next(unfinished(end))),
                    }
                }
                Some(b'"') => self.skip_string()?,
                Some(b'-' | b'0'..=b'9') => {
                    // serde_json looks at a number that it skips with other words
                    let digits = self.digits();
                    digits.map_err(|wrong| wrong.replacen(UNFINISHED, "invalid number", 1))?;
                }
                _ => {
                    self.found()?;
                }
            }
            loop {
                let Some(&end) = ends.last() else {
                    self.forget(start);
                    return Ok(());
                };
                if self.take(end) {
                    ends.pop();
                } else if self.take(b',') {
                    if end == b'}' {
                        self.skip_name()?;
                    }
                    break;
                } else {
                    let next = self.peek();
                    return Err(self.wrong_next(match (next, end) {
                        (None, _) => unfinished(end),
                        (_, b']') => "expected `,` or `]`",
                        _ => "expected `,` or `}`",
                    }));
                }
            }
        }
    }

    fn skip_name(&mut self) -> Result<(), String> {
        match self.peek() {
            Some(b'"') => self.skip_string()?,
            Some(_) => return Err(self.wrong_next("key must be a string")),
            None => return Err(self.wrong_next("EOF while parsing an object")),
        }
        self.colon()
    }

    fn skip_string(&mut self) -> Result<(), String> {
        self.at += 1;
        loop {
            match self.text.as_bytes().get(self.at).copied() {
                Some(b'"') => {
                    self.at += 1;
                    return Ok(());
                }
                Some(b'\\') => {
                    self.at += 1;
                    if self.text.as_bytes().get(self.at) == Some(&b'u') {
                        self.at += 1;
                        self.hex()?;
                    } else {
                        self.escaped()?;
                    }
                }
                None => return Err(self.wrong("EOF while parsing a string")),
                Some(0..=0x1f) => return Err(self.wrong(CONTROL)),
                _ => self.at += 1,
            }
        }
    }

    /// For records that may not.
    pub fn refuse_field(&mut self, name: &str) -> Result<(), String> {
        Err(unknown("field", name))
    }

    pub fn str(&mut self) -> Result<String, String> {
        self.cow().map(Cow::into_owned)
    }

    /// A text, borrowed where nothing in it is escaped.
    pub fn cow(&mut self) -> Result<Cow<'a, str>, String> {
        match self.peek() {
            Some(b'"') => self.text(),
            _ => Err(self.unexpected("a string")),
        }
    }

    /// The text of which the first quote stands here.
    fn text(&mut self) -> Result<Cow<'a, str>, String> {
        self.at += 1;
        let text: &'a str = self.text;
        let mut out = Cow::Borrowed("");
        loop {
            let rest = &text[self.at..];
            let plain = plain_bytes(rest.as_bytes());
            if out.is_empty() {
                out = Cow::Borrowed(&rest[..plain]);
            } else {
                out.to_mut().push_str(&rest[..plain]);
            }
            self.at += plain;
            let next = rest.as_bytes().get(plain);
            self.at += usize::from(next.is_some());
            match next {
                Some(b'"') => return Ok(out),
                Some(b'\\') => {
                    let character = self.escaped()?;
                    out.to_mut().push(character);
                }
                Some(_) => return Err(self.wrong(CONTROL)),
                None => return Err(self.wrong("EOF while parsing a string")),
            }
        }
    }

    /// The next byte of a text that has to go on.
    fn byte(&mut self) -> Result<u8, String> {
        let byte = self.text.as_bytes().get(self.at).copied();
        self.at += usize::from(byte.is_some());
        byte.ok_or_else(|| self.wrong("EOF while parsing a string"))
    }

    fn escaped(&mut self) -> Result<char, String> {
        Ok(match self.byte()? {
            byte @ (b'"' | b'\\' | b'/') => byte as char,
            b'b' => '\u{8}',
            b'f' => '\u{c}',
            b'n' => '\n',
            b'r' => '\r',
            b't' => '\t',
            b'u' => {
                let first = self.hex()?;
                let both = if (0xd800..0xdc00).contains(&first) {
                    for byte in *b"\\u" {
                        if self.byte()? != byte {
                            return Err(self.wrong("unexpected end of hex escape"));
                        }
                    }
                    let second = self.hex()?;
                    if !(0xdc00..0xe000).contains(&second) {
                        return Err(self.wrong(HALF));
                    }
                    0x10000 + ((first - 0xd800) << 10) + (second - 0xdc00)
                } else {
                    first
                };
                char::from_u32(both).ok_or_else(|| self.wrong(HALF))?
            }
            _ => return Err(self.wrong("invalid escape")),
        })
    }

    fn hex(&mut self) -> Result<u32, String> {
        let Some(digits) = self.text.as_bytes().get(self.at..self.at + 4) else {
            self.at = self.text.len();
            return Err(self.wrong("EOF while parsing a string"));
        };
        self.at += 4;
        let value = digits.iter().try_fold(0, |value, digit| {
            (*digit as char)
                .to_digit(16)
                .map(|digit| value * 16 + digit)
        });
        value.ok_or_else(|| self.wrong("invalid escape"))
    }

    /// The number that stands here, in the spelling JSON allows.
    fn number(&mut self, expected: &str) -> Result<&'a str, String> {
        match self.peek() {
            Some(b'-' | b'0'..=b'9') => self.digits(),
            _ => Err(self.unexpected(expected)),
        }
    }

    /// The number of which the sign or first digit stands here.
    fn digits(&mut self) -> Result<&'a str, String> {
        let text: &'a str = self.text;
        let bytes = text.as_bytes();
        let run = |mut at: usize| {
            while bytes.get(at).is_some_and(u8::is_ascii_digit) {
                at += 1;
            }
            at
        };
        let start = self.at;
        self.at += usize::from(bytes[start] == b'-');
        let whole = run(self.at);
        match bytes.get(self.at) {
            Some(b'0') if whole > self.at + 1 => {
                self.at += 1;
                return Err(self.wrong_next("invalid number"));
            }
            Some(b'0'..=b'9') => self.at = whole,
            other => return Err(self.no_digit(other.is_some())),
        }
        if bytes.get(self.at) == Some(&b'.') {
            let places = run(self.at + 1);
            if places == self.at + 1 {
                self.at = places;
                return Err(self.wrong_next(match bytes.get(places) {
                    Some(_) => "invalid number",
                    None => UNFINISHED,
                }));
            }
            self.at = places;
        }
        if matches!(bytes.get(self.at), Some(b'e' | b'E')) {
            self.at += 1;
            self.at += usize::from(matches!(bytes.get(self.at), Some(b'+' | b'-')));
            let power = run(self.at);
            if power == self.at {
                return Err(self.no_digit(bytes.get(power).is_some()));
            }
            self.at = power;
        }
        Ok(&text[start..self.at])
    }

    #[cold]
    fn no_digit(&mut self, other: bool) -> String {
        self.at += usize::from(other);
        self.wrong(match other {
            true => "invalid number",
            false => UNFINISHED,
        })
    }

    /// Takes a number of at most 18 digits without a fraction, if one stands here.
    fn small(&mut self) -> Option<i64> {
        let (digits, 0, minus) = self.decimal()? else {
            return None;
        };
        let digits = i64::try_from(digits).ok()?;
        (!minus || digits > 0).then_some(if minus { -digits } else { digits })
    }

    /// Takes a number of at most 18 digits without an exponent, if one stands here: its digits, how
    /// many of them are places, and whether it is below zero.
    fn decimal(&mut self) -> Option<(u64, usize, bool)> {
        self.peek();
        let bytes = &self.text.as_bytes()[self.at..];
        let minus = bytes.first() == Some(&b'-');
        let start = usize::from(minus);
        let (mut at, mut number) = (start, 0_u64);
        while let Some(digit @ b'0'..=b'9') = bytes.get(at) {
            number = number
                .wrapping_mul(10)
                .wrapping_add(u64::from(digit - b'0'));
            at += 1;
        }
        let whole = at - start;
        if whole == 0 || (whole > 1 && bytes[start] == b'0') {
            return None;
        }
        let mut places = 0;
        if bytes.get(at) == Some(&b'.') {
            at += 1;
            while let Some(digit @ b'0'..=b'9') = bytes.get(at) {
                number = number
                    .wrapping_mul(10)
                    .wrapping_add(u64::from(digit - b'0'));
                at += 1;
                places += 1;
            }
            if places == 0 {
                return None;
            }
        }
        if whole + places > 18 || matches!(bytes.get(at), Some(b'e' | b'E')) {
            return None;
        }
        self.at += at;
        Some((number, places, minus))
    }

    /// Takes a number that one division gives to the last bit, if one stands here.
    fn quotient(&mut self) -> Option<f64> {
        let start = self.at;
        match self.decimal() {
            Some((digits, places, minus)) if digits < 1 << 53 => {
                let number = digits as f64 / TENS[places];
                Some(if minus { -number } else { number })
            }
            _ => {
                self.at = start;
                None
            }
        }
    }

    fn float(&self, number: &str) -> Result<f64, String> {
        number
            .parse::<f64>()
            .ok()
            .filter(|number| number.is_finite())
            .ok_or_else(|| self.out_of_range(number))
    }

    #[cold]
    fn out_of_range(&self, number: &str) -> String {
        // A positive exponent can overflow the reader's i32 before the last digit.
        let power = number.split_once(['e', 'E']);
        if let Some((_, digits)) = power.filter(|(_, digits)| !digits.starts_with('-')) {
            let digits = digits.trim_start_matches('+');
            let mut exponent = 0_i64;
            for (index, digit) in digits.bytes().enumerate() {
                exponent = exponent * 10 + i64::from(digit - b'0');
                if exponent > i64::from(i32::MAX) {
                    let at = self.at - digits.len() + index + 1;
                    return self.wrong_at("number out of range", at);
                }
            }
        }
        self.wrong("number out of range")
    }

    /// Says why `number`, which was just read, is no `expected`.
    #[cold]
    fn misfit(&self, number: &str, expected: &str) -> String {
        if whole(number) {
            return self.wrong(&format!(
                "invalid value: integer `{number}`, expected {expected}"
            ));
        }
        match self.float(number) {
            Ok(float) => {
                let float = to_text(&float);
                self.wrong(&format!(
                    "invalid type: floating point `{float}`, expected {expected}"
                ))
            }
            Err(wrong) => wrong,
        }
    }
}

const TENS: [f64; 19] = [
    1e0, 1e1, 1e2, 1e3, 1e4, 1e5, 1e6, 1e7, 1e8, 1e9, 1e10, 1e11, 1e12, 1e13, 1e14, 1e15, 1e16,
    1e17, 1e18,
];

const CONTROL: &str = "control character (\\u0000-\\u001F) found while parsing a string";
const UNFINISHED: &str = "EOF while parsing a value";
const HALF: &str = "lone leading surrogate in hex escape";

/// How many bytes stand before the next quote, backslash or control character.
fn plain_bytes(bytes: &[u8]) -> usize {
    const ONES: u64 = u64::MAX / 255;
    let mut at = 0;
    while let Some(eight) = bytes.get(at..at + 8) {
        let eight = u64::from_le_bytes(eight.try_into().expect("eight bytes"));
        // the lowest bit that is set stands for the first such byte
        let is = |byte: u8| {
            let same = eight ^ (ONES * u64::from(byte));
            same.wrapping_sub(ONES) & !same
        };
        let control = eight.wrapping_sub(ONES * 0x20) & !eight;
        let found = (control | is(b'"') | is(b'\\')) & (ONES << 7);
        if found != 0 {
            return at + found.trailing_zeros() as usize / 8;
        }
        at += 8;
    }
    let plain = |byte: &&u8| !matches!(byte, b'"' | b'\\' | 0..=0x1f);
    at + bytes[at..].iter().take_while(plain).count()
}

/// Whether `serde_json` reads `number` as an integer. It reads "-0" as a number with a fraction.
fn whole(number: &str) -> bool {
    number.parse::<u64>().is_ok() || number.parse::<i64>().is_ok_and(|number| number < 0)
}

fn unfinished(end: u8) -> &'static str {
    match end {
        b']' => "EOF while parsing a list",
        _ => "EOF while parsing an object",
    }
}

/// Whether a refusal ends with its place already.
fn placed(wrong: &str) -> bool {
    let number = |text: &str| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    wrong
        .rsplit_once(" at line ")
        .and_then(|(_, place)| place.split_once(" column "))
        .is_some_and(|(line, column)| number(line) && number(column))
}

impl<T: WriteJson + ?Sized> WriteJson for &T {
    fn write_text(&self, out: &mut String) {
        (**self).write_text(out);
    }
}

impl WriteJson for str {
    fn write_text(&self, out: &mut String) {
        write_str(self, out);
    }
}

impl WriteJson for String {
    fn write_text(&self, out: &mut String) {
        write_str(self, out);
    }
}

impl ReadJson for String {
    fn read(r: &mut TextReader<'_>) -> Result<Self, String> {
        r.str()
    }
}

impl WriteJson for bool {
    fn write_text(&self, out: &mut String) {
        out.push_str(if *self { "true" } else { "false" });
    }
}

impl ReadJson for bool {
    fn read(r: &mut TextReader<'_>) -> Result<Self, String> {
        match r.peek() {
            Some(b't') => r.letters("true").map(|()| true),
            Some(b'f') => r.letters("false").map(|()| false),
            _ => Err(r.unexpected("a boolean")),
        }
    }
}

/// Names what somebody else's text says, cut short where it is long.
pub fn unknown(what: &str, name: &str) -> String {
    match name.char_indices().nth(60) {
        Some((end, _)) => format!("unknown {what} `{}…`", &name[..end]),
        None => unknown_full(what, name),
    }
}

pub fn unknown_full(what: &str, name: &str) -> String {
    format!("unknown {what} `{name}`")
}

macro_rules! whole_numbers {
    ($($ty:ty),+) => {$(
        impl WriteJson for $ty {
            fn write_text(&self, out: &mut String) {
                out.push_str(itoa::Buffer::new().format(*self));
            }
        }

        impl ReadJson for $ty {
            fn read(r: &mut TextReader<'_>) -> Result<Self, String> {
                let start = r.at;
                if let Some(Ok(number)) = r.small().map(Self::try_from) {
                    return Ok(number);
                }
                r.at = start;
                let number = r.number(stringify!($ty))?;
                match number.parse() {
                    Ok(value) if number != "-0" => Ok(value),
                    _ => Err(r.misfit(number, stringify!($ty))),
                }
            }
        }
    )+};
}

whole_numbers!(u8, u16, u32, u64, usize, i8, i16, i32, i64, isize);

macro_rules! floats {
    ($($ty:ty),+) => {$(
        impl WriteJson for $ty {
            fn write_text(&self, out: &mut String) {
                if self.is_finite() {
                    out.push_str(zmij::Buffer::new().format_finite(*self));
                } else {
                    out.push_str("null");
                }
            }
        }
    )+};
}

floats!(f32, f64);

impl ReadJson for f64 {
    fn read(r: &mut TextReader<'_>) -> Result<Self, String> {
        if let Some(number) = r.quotient() {
            return Ok(number);
        }
        let number = r.number("f64")?;
        r.float(number)
    }
}

impl ReadJson for f32 {
    fn read(r: &mut TextReader<'_>) -> Result<Self, String> {
        let start = r.at;
        if let Some(number) = r.quotient() {
            // between two neighbours the last bit of the division could decide
            let between = (number.to_bits() & 0x1fff_ffff).abs_diff(0x1000_0000) <= 1;
            if !between {
                return Ok(number as f32);
            }
            r.at = start;
        }
        let number = r.number("f32")?;
        let digits = number.strip_prefix('-').unwrap_or(number);
        let asked = digits.parse::<u64>().is_ok();
        if !whole(number) && (r.source != Source::Text || asked) {
            // serde_json holds such a number as `f64` until it knows the type around it
            return r.float(number).map(|number| number as f32);
        }
        number
            .parse::<f32>()
            .ok()
            .filter(|number| number.is_finite())
            .ok_or_else(|| r.out_of_range(number))
    }
}

impl<T: WriteJson> WriteJson for Option<T> {
    fn write_text(&self, out: &mut String) {
        match self {
            Some(value) => value.write_text(out),
            None => out.push_str("null"),
        }
    }
}

impl<T: ReadJson> ReadJson for Option<T> {
    fn read(r: &mut TextReader<'_>) -> Result<Self, String> {
        if r.peek() == Some(b'n') {
            return r.letters("null").map(|()| None);
        }
        T::read(r).map(Some)
    }

    fn absent() -> Option<Self> {
        Some(None)
    }

    const SHAPE: &'static Shape = T::SHAPE;

    /// Flattened fields that do not make the type mean that it is not there.
    fn read_fields(fields: &mut Fields<'_, '_>) -> Result<Self, String> {
        let flattened = fields.flattened();
        match T::read_fields(fields) {
            Err(_) if flattened => Ok(None),
            value => value.map(Some),
        }
    }
}

impl<T: WriteJson> WriteJson for [T] {
    fn write_text(&self, out: &mut String) {
        write_list(self, out);
    }

    fn feed(&self, take: &mut dyn FnMut(&str) -> bool) {
        feed_entries(['[', ']'], self, |value, out| value.write_text(out), take);
    }
}

impl<T: WriteJson> WriteJson for Vec<T> {
    fn write_text(&self, out: &mut String) {
        self.as_slice().write_text(out);
    }

    fn feed(&self, take: &mut dyn FnMut(&str) -> bool) {
        self.as_slice().feed(take);
    }
}

impl<T: ReadJson> ReadJson for Vec<T> {
    fn read(r: &mut TextReader<'_>) -> Result<Self, String> {
        let mut values = Vec::new();
        r.list(|r| {
            values.push(T::read(r)?);
            Ok(())
        })?;
        Ok(values)
    }
}

impl<T: WriteJson, const N: usize> WriteJson for [T; N] {
    fn write_text(&self, out: &mut String) {
        self.as_slice().write_text(out);
    }
}

impl<T: ReadJson, const N: usize> ReadJson for [T; N] {
    fn read(r: &mut TextReader<'_>) -> Result<Self, String> {
        let what = || match N {
            0 => "an empty array".to_owned(),
            _ => format!("an array of length {N}"),
        };
        if r.peek() != Some(b'[') {
            return Err(r.unexpected(&what()));
        }
        r.open(b'[', "")?;
        let (mut first, mut values) = (true, Vec::with_capacity(N));
        let values = loop {
            if values.len() == N {
                break Ok(values);
            }
            match r.more(&mut first, b']') {
                Ok(true) => match T::read(r) {
                    Ok(value) => values.push(value),
                    Err(wrong) => break Err(wrong),
                },
                Ok(false) => break Err(too_short(values.len(), &what())),
                Err(wrong) => break Err(wrong),
            }
        };
        let values = r.close(values, b']', N)?;
        values.try_into().map_err(|_| r.unexpected(&what()))
    }
}

#[cold]
fn too_short(len: usize, expected: &str) -> String {
    format!("invalid length {len}, expected {expected}")
}

macro_rules! tuples {
    ($(($($part:ident $local:ident $at:tt),+; $what:literal))+) => {$(
        impl<$($part: WriteJson),+> WriteJson for ($($part,)+) {
            fn write_text(&self, out: &mut String) {
                $(
                    out.push(if $at == 0 { '[' } else { ',' });
                    self.$at.write_text(out);
                )+
                out.push(']');
            }
        }

        impl<$($part: ReadJson),+> ReadJson for ($($part,)+) {
            fn read(r: &mut TextReader<'_>) -> Result<Self, String> {
                r.open(b'[', $what)?;
                let mut first = true;
                let mut read = || {
                    $(let $local = match r.more(&mut first, b']')? {
                        true => $part::read(r)?,
                        false => return Err(too_short($at, $what)),
                    };)+
                    Ok(($($local,)+))
                };
                let value = read();
                r.close(value, b']', [$($at),+].len())
            }
        }
    )+};
}

tuples! {
    (A a 0; "a tuple of size 1")
    (A a 0, B b 1; "a tuple of size 2")
    (A a 0, B b 1, C c 2; "a tuple of size 3")
    (A a 0, B b 1, C c 2, D d 3; "a tuple of size 4")
    (A a 0, B b 1, C c 2, D d 3, E e 4; "a tuple of size 5")
    (A a 0, B b 1, C c 2, D d 3, E e 4, F f 5; "a tuple of size 6")
    (A a 0, B b 1, C c 2, D d 3, E e 4, F f 5, G g 6; "a tuple of size 7")
    (A a 0, B b 1, C c 2, D d 3, E e 4, F f 5, G g 6, H h 7; "a tuple of size 8")
    (A a 0, B b 1, C c 2, D d 3, E e 4, F f 5, G g 6, H h 7, I i 8; "a tuple of size 9")
    (A a 0, B b 1, C c 2, D d 3, E e 4, F f 5, G g 6, H h 7, I i 8, J j 9; "a tuple of size 10")
    (A a 0, B b 1, C c 2, D d 3, E e 4, F f 5, G g 6, H h 7, I i 8, J j 9, K k 10; "a tuple of size 11")
    (A a 0, B b 1, C c 2, D d 3, E e 4, F f 5, G g 6, H h 7, I i 8, J j 9, K k 10, L l 11; "a tuple of size 12")
}
