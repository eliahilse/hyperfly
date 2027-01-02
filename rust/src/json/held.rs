//! Lists, sets, maps and pointers.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::fmt::Write as _;
use std::hash::{BuildHasher, Hash};
use std::num::NonZero;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

#[cfg(feature = "indexmap")]
use indexmap::IndexMap;

use super::{
    feed_entries, read_record, too_short, write_entries, write_list, write_str, Fields, ReadJson,
    Record, Say, Shape, Source, TextReader, WriteFields, WriteJson,
};

/// What can name an entry of a map that is written.
pub trait WriteName {
    fn write_name(&self, out: &mut String);
}

/// What can name an entry of a map.
pub trait Name: Sized {
    /// Reads the name of which the first quote stands here.
    fn read_name(r: &mut TextReader<'_>) -> Result<Self, String>;

    /// A name that was read as text, because nobody knew yet what it stands for.
    fn from_name(name: Cow<'_, str>) -> Result<Self, String>;
}

macro_rules! written_names {
    ($([$($life:tt)*] $ty:ty),+) => {$(
        impl<$($life)*> WriteName for $ty {
            fn write_name(&self, out: &mut String) {
                write_str(self, out);
            }
        }

        impl<$($life)*> Name for $ty {
            fn read_name(r: &mut TextReader<'_>) -> Result<Self, String> {
                r.text().map(|name| name.into_owned().into())
            }

            fn from_name(name: Cow<'_, str>) -> Result<Self, String> {
                Ok(name.into_owned().into())
            }
        }
    )+};
}

written_names!([] String, [] Box<str>, [] Rc<str>, [] Arc<str>, ['n] Cow<'n, str>);

/// Borrowed names are written only.
impl WriteName for &str {
    fn write_name(&self, out: &mut String) {
        write_str(self, out);
    }
}

macro_rules! numbers {
    ($($ty:ident),+) => {$(
        /// Numbers stand as text where they name an entry.
        impl WriteName for $ty {
            fn write_name(&self, out: &mut String) {
                write!(out, "\"{self}\"").expect("text");
            }
        }

        impl Name for $ty {
            /// serde_json refuses it, as it is text.
            fn from_name(name: Cow<'_, str>) -> Result<Self, String> {
                let expected = stringify!($ty);
                Err(format!("invalid type: string {name:?}, expected {expected}"))
            }

            fn read_name(r: &mut TextReader<'_>) -> Result<Self, String> {
                match r.source {
                    Source::Text => {}
                    Source::Tree => return number_alone(&r.text()?),
                    _ => return Self::from_name(r.text()?),
                }
                r.at += 1;
                if !matches!(r.text.as_bytes().get(r.at), Some(b'-' | b'0'..=b'9')) {
                    return Err(r.wrong(NO_NUMBER));
                }
                let number = Self::read(r)?;
                if r.text.as_bytes().get(r.at) != Some(&b'"') {
                    return Err(r.wrong_next("expected `\"`"));
                }
                r.at += 1;
                Ok(number)
            }
        }
    )+};
}

numbers!(u8, u16, u32, u64, usize, i8, i16, i32, i64, isize);

/// The name of an entry of a free value, which is read by itself.
fn number_alone<T: ReadJson>(name: &str) -> Result<T, String> {
    let mut r = TextReader::new(name);
    let digits = name.starts_with(|first: char| first == '-' || first.is_ascii_digit());
    let number = digits.then(|| T::read(&mut r)).transpose()?;
    let number = number.filter(|_| r.at == name.len());
    number.ok_or_else(|| NO_NUMBER.to_owned())
}

const NO_NUMBER: &str = "invalid value: expected key to be a number in quotes";

fn write_named<K: WriteName, V: WriteJson>((name, value): (&K, &V), out: &mut String) {
    name.write_name(out);
    out.push(':');
    value.write_text(out);
}

fn read_map<K: Name, V: ReadJson>(
    r: &mut TextReader<'_>,
    mut put: impl FnMut(K, V),
) -> Result<(), String> {
    r.open(b'{', "a map")?;
    let (mut first, mut entries) = (true, Ok(()));
    while entries.is_ok() {
        entries = match r.more(&mut first, b'}') {
            Ok(true) => K::read_name(r).and_then(|name| {
                r.colon()?;
                put(name, V::read(r)?);
                Ok(())
            }),
            Ok(false) => break,
            Err(wrong) => Err(wrong),
        };
    }
    r.close(entries, b'}', 0)
}

macro_rules! maps {
    ($([$($more:tt)*] $ty:ty),+ $(,)?) => {$(
        impl<K: WriteName, V: WriteJson, $($more)*> WriteJson for $ty {
            fn write_text(&self, out: &mut String) {
                write_entries(['{', '}'], self, write_named, out);
            }

            fn feed(&self, take: &mut dyn FnMut(&str) -> bool) {
                feed_entries(['{', '}'], self, write_named, take);
            }
        }

        impl<K: AsRef<str>, V: WriteJson, $($more)*> WriteFields for $ty {
            fn write_fields(&self, record: &mut Record<'_>) {
                for (name, value) in self {
                    record.field(name.as_ref(), value);
                }
            }
        }
    )+};
}

maps!([] BTreeMap<K, V>, [S] HashMap<K, V, S>);
#[cfg(feature = "indexmap")]
maps!([S] IndexMap<K, V, S>);

impl<K: Name + Ord, V: ReadJson> ReadJson for BTreeMap<K, V> {
    fn read(r: &mut TextReader<'_>) -> Result<Self, String> {
        let mut map = Self::new();
        read_map(r, |name, value| drop(map.insert(name, value)))?;
        Ok(map)
    }

    const SHAPE: &'static Shape = &Shape::MAP;

    fn read_fields(fields: &mut Fields<'_, '_>) -> Result<Self, String> {
        let mut map = Self::default();
        while let Some((name, value)) = fields.entry()? {
            map.insert(name, value);
        }
        Ok(map)
    }
}

impl<K: Name + Eq + Hash, V: ReadJson, S: BuildHasher + Default> ReadJson for HashMap<K, V, S> {
    fn read(r: &mut TextReader<'_>) -> Result<Self, String> {
        let mut map = Self::default();
        read_map(r, |name, value| drop(map.insert(name, value)))?;
        Ok(map)
    }

    const SHAPE: &'static Shape = &Shape::MAP;

    fn read_fields(fields: &mut Fields<'_, '_>) -> Result<Self, String> {
        let mut map = Self::default();
        while let Some((name, value)) = fields.entry()? {
            map.insert(name, value);
        }
        Ok(map)
    }
}

#[cfg(feature = "indexmap")]
impl<K: Name + Eq + Hash, V: ReadJson, S: BuildHasher + Default> ReadJson for IndexMap<K, V, S> {
    fn read(r: &mut TextReader<'_>) -> Result<Self, String> {
        let mut map = Self::default();
        read_map(r, |name, value| drop(map.insert(name, value)))?;
        Ok(map)
    }

    const SHAPE: &'static Shape = &Shape::MAP;

    fn read_fields(fields: &mut Fields<'_, '_>) -> Result<Self, String> {
        let mut map = Self::default();
        while let Some((name, value)) = fields.entry()? {
            map.insert(name, value);
        }
        Ok(map)
    }
}

macro_rules! lists {
    ($([$($bounds:tt)*] [$($more:tt)*] $ty:ty: $put:ident),+ $(,)?) => {$(
        impl<T: WriteJson, $($more)*> WriteJson for $ty {
            fn write_text(&self, out: &mut String) {
                write_list(self, out);
            }

            fn feed(&self, take: &mut dyn FnMut(&str) -> bool) {
                feed_entries(['[', ']'], self, |value, out| value.write_text(out), take);
            }
        }

        impl<T: ReadJson + $($bounds)*> ReadJson for $ty {
            fn read(r: &mut TextReader<'_>) -> Result<Self, String> {
                let mut values = Self::default();
                r.list(|r| {
                    values.$put(T::read(r)?);
                    Ok(())
                })?;
                Ok(values)
            }
        }
    )+};
}

lists!([Ord] [] BTreeSet<T>: insert, [Eq + Hash] [] HashSet<T>: insert, [] [] VecDeque<T>: push_back);

macro_rules! pointers {
    ($($ty:ident),+) => {$(
        impl<T: WriteJson + ?Sized> WriteJson for $ty<T> {
            fn write_text(&self, out: &mut String) {
                (**self).write_text(out);
            }

            fn feed(&self, take: &mut dyn FnMut(&str) -> bool) {
                (**self).feed(take);
            }
        }

        impl<T: ReadJson> ReadJson for $ty<T> {
            fn read(r: &mut TextReader<'_>) -> Result<Self, String> {
                T::read(r).map(Self::new)
            }

            fn absent() -> Option<Self> {
                T::absent().map(Self::new)
            }

            fn missing(name: &str) -> Result<Self, String> {
                T::missing(name).map(Self::new)
            }

            const SHAPE: &'static Shape = T::SHAPE;

            fn read_fields(fields: &mut Fields<'_, '_>) -> Result<Self, String> {
                T::read_fields(fields).map(Self::new)
            }
        }

        impl<T: WriteFields + ?Sized> WriteFields for $ty<T> {
            const OPTIONAL: bool = T::OPTIONAL;

            fn write_fields(&self, record: &mut Record<'_>) {
                (**self).write_fields(record);
            }
        }

        impl ReadJson for $ty<str> {
            fn read(r: &mut TextReader<'_>) -> Result<Self, String> {
                r.str().map(Self::from)
            }
        }

        impl<T: ReadJson> ReadJson for $ty<[T]> {
            fn read(r: &mut TextReader<'_>) -> Result<Self, String> {
                Vec::read(r).map(Self::from)
            }
        }
    )+};
}

pointers!(Box, Rc, Arc);

impl<T: WriteJson + ToOwned + ?Sized> WriteJson for Cow<'_, T> {
    fn write_text(&self, out: &mut String) {
        (**self).write_text(out);
    }
}

impl<T: ToOwned<Owned: ReadJson> + ?Sized> ReadJson for Cow<'_, T> {
    fn read(r: &mut TextReader<'_>) -> Result<Self, String> {
        T::Owned::read(r).map(Cow::Owned)
    }

    fn absent() -> Option<Self> {
        T::Owned::absent().map(Cow::Owned)
    }

    fn missing(name: &str) -> Result<Self, String> {
        T::Owned::missing(name).map(Cow::Owned)
    }

    const SHAPE: &'static Shape = T::Owned::SHAPE;

    fn read_fields(fields: &mut Fields<'_, '_>) -> Result<Self, String> {
        T::Owned::read_fields(fields).map(Cow::Owned)
    }
}

impl<T: WriteFields + ToOwned + ?Sized> WriteFields for Cow<'_, T> {
    const OPTIONAL: bool = T::OPTIONAL;

    fn write_fields(&self, record: &mut Record<'_>) {
        (**self).write_fields(record);
    }
}

impl WriteJson for char {
    fn write_text(&self, out: &mut String) {
        write_str(self.encode_utf8(&mut [0; 4]), out);
    }
}

impl ReadJson for char {
    fn read(r: &mut TextReader<'_>) -> Result<Self, String> {
        if r.peek() != Some(b'"') {
            return Err(r.unexpected("a character"));
        }
        let text = r.text()?;
        let mut letters = text.chars();
        match (letters.next(), letters.next()) {
            (Some(letter), None) => Ok(letter),
            _ => Err(r.wrong(&format!(
                "invalid value: string {text:?}, expected a character"
            ))),
        }
    }
}

impl WriteJson for () {
    fn write_text(&self, out: &mut String) {
        out.push_str("null");
    }
}

impl ReadJson for () {
    fn read(r: &mut TextReader<'_>) -> Result<Self, String> {
        r.unit("unit", false)
    }
}

impl<T: WriteFields + ?Sized> WriteFields for &T {
    const OPTIONAL: bool = T::OPTIONAL;

    fn write_fields(&self, record: &mut Record<'_>) {
        (**self).write_fields(record);
    }
}

impl<T: WriteFields> WriteFields for Option<T> {
    const OPTIONAL: bool = true;

    fn write_fields(&self, record: &mut Record<'_>) {
        if let Some(value) = self {
            value.write_fields(record);
        }
    }
}

macro_rules! nonzero {
    ($($ty:ident),+) => {$(
        impl WriteJson for NonZero<$ty> {
            fn write_text(&self, out: &mut String) {
                self.get().write_text(out);
            }
        }

        impl ReadJson for NonZero<$ty> {
            fn read(r: &mut TextReader<'_>) -> Result<Self, String> {
                const EXPECTED: &str = concat!("a nonzero ", stringify!($ty));
                let mut number = r.clone();
                number.say = Say::Nothing;
                match $ty::read(&mut number).map(Self::new) {
                    Ok(Some(value)) => {
                        r.at = number.at;
                        Ok(value)
                    }
                    _ => {
                        let number = r.number(EXPECTED)?;
                        Err(r.misfit(number, EXPECTED))
                    }
                }
            }
        }
    )+};
}

nonzero!(u8, u16, u32, u64, usize);

impl<T: WriteJson> WriteJson for Range<T> {
    fn write_text(&self, out: &mut String) {
        let mut record = Record::new(out);
        record.field("start", &self.start);
        record.field("end", &self.end);
        record.end();
    }
}

impl<T: ReadJson> ReadJson for Range<T> {
    const SHAPE: &'static Shape = &Shape {
        what: "struct Range",
        names: &[",\"start\":", ",\"end\":"],
        aliases: None,
        closed: true,
        flattens: false,
    };

    fn read(r: &mut TextReader<'_>) -> Result<Self, String> {
        read_record(r)
    }

    fn read_fields(fields: &mut Fields<'_, '_>) -> Result<Self, String> {
        let (mut start, mut end) = (None, None);
        while let Some(at) = fields.next(Self::SHAPE)? {
            fields.take(if at == 0 { &mut start } else { &mut end })?;
        }
        let missing = [start.is_none(), end.is_none()];
        match missing.iter().position(|missing| *missing) {
            Some(at) if fields.in_list() => Err(too_short(at, Self::SHAPE.what)),
            _ => Ok(fields.need_written(start, 0)?..fields.need_written(end, 1)?),
        }
    }
}
