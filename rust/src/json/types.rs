//! How the types of the standard library and of `indexmap` stand in JSON.
#![allow(missing_docs)] // what the derives call is hidden

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::hash::{BuildHasher, Hash};
use std::num::NonZero;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

#[cfg(feature = "indexmap")]
use indexmap::IndexMap;

use super::derive::{read_record, Fields, Shape, WriteFields};
use super::reader::{whole, Source, TextReader};
use super::record::TOO_FEW;
use super::refusal::Refused;
use super::writer::{write_entries, write_list, write_str, Record};
use super::{ReadJson, WriteJson};
use crate::ErrorCode;

impl<T: WriteJson + ?Sized> WriteJson for &T {
    fn write_json(&self, out: &mut String) {
        (**self).write_json(out);
    }
}

impl WriteJson for str {
    fn write_json(&self, out: &mut String) {
        write_str(self, out);
    }
}

impl WriteJson for String {
    fn write_json(&self, out: &mut String) {
        write_str(self, out);
    }
}

impl ReadJson for String {
    fn read_json(r: &mut TextReader<'_>) -> Result<Self, Refused> {
        r.text().map(Cow::into_owned)
    }
}

impl WriteJson for bool {
    fn write_json(&self, out: &mut String) {
        out.push_str(if *self { "true" } else { "false" });
    }
}

impl ReadJson for bool {
    fn read_json(r: &mut TextReader<'_>) -> Result<Self, Refused> {
        match r.peek() {
            Some(b't') => r.letters("true").map(|()| true),
            Some(b'f') => r.letters("false").map(|()| false),
            _ => Err(r.expected("a boolean")),
        }
    }
}

impl WriteJson for char {
    fn write_json(&self, out: &mut String) {
        write_str(self.encode_utf8(&mut [0; 4]), out);
    }
}

impl ReadJson for char {
    fn read_json(r: &mut TextReader<'_>) -> Result<Self, Refused> {
        const WHAT: &str = "a string of one character";
        if r.peek() != Some(b'"') {
            return Err(r.expected(WHAT));
        }
        let begin = r.at;
        let text = r.quoted()?;
        let mut letters = text.chars();
        match (letters.next(), letters.next()) {
            (Some(letter), None) => Ok(letter),
            _ => Err(r.unfit(ErrorCode::Type, WHAT, begin)),
        }
    }
}

impl WriteJson for () {
    fn write_json(&self, out: &mut String) {
        out.push_str("null");
    }
}

impl ReadJson for () {
    fn read_json(r: &mut TextReader<'_>) -> Result<Self, Refused> {
        r.unit(false)
    }
}

macro_rules! whole_numbers {
    ($($ty:ident),+) => {$(
        impl WriteJson for $ty {
            fn write_json(&self, out: &mut String) {
                out.push_str(itoa::Buffer::new().format(*self));
            }
        }

        impl ReadJson for $ty {
            fn read_json(r: &mut TextReader<'_>) -> Result<Self, Refused> {
                let start = r.at;
                if let Some(Ok(number)) = r.small().map(Self::try_from) {
                    return Ok(number);
                }
                r.at = start;
                let number = r.number_for(stringify!($ty))?;
                match number.parse() {
                    Ok(value) if number != "-0" => Ok(value),
                    _ => Err(r.misfit(number, stringify!($ty))),
                }
            }
        }

        /// Numbers stand as text where they name an entry.
        impl WriteName for $ty {
            fn write_name(&self, out: &mut String) {
                out.push('"');
                self.write_json(out);
                out.push('"');
            }
        }

        impl Name for $ty {
            /// serde refuses it, as it is text.
            fn from_name(r: &mut TextReader<'_>, _: Cow<'_, str>) -> Result<Self, Refused> {
                Err(r.fail_behind(ErrorCode::Type, TEXT_NAME))
            }

            fn read_name(r: &mut TextReader<'_>) -> Result<Self, Refused> {
                let begin = r.at;
                let name = r.quoted()?;
                if r.source != Source::Text {
                    return Self::from_name(r, name);
                }
                // the one spelling of each number, without escapes
                let digits = if let Cow::Borrowed(name) = name { name } else { "" };
                let number = digits.parse::<Self>().ok();
                let number = number.filter(|it| itoa::Buffer::new().format(*it) == digits);
                let what = concat!("a name that is ", stringify!($ty));
                number.ok_or_else(|| r.unfit(ErrorCode::Type, what, begin))
            }
        }

        impl WriteJson for NonZero<$ty> {
            fn write_json(&self, out: &mut String) {
                self.get().write_json(out);
            }
        }

        impl ReadJson for NonZero<$ty> {
            fn read_json(r: &mut TextReader<'_>) -> Result<Self, Refused> {
                let number = $ty::read_json(r)?;
                let what = concat!(stringify!($ty), " other than 0");
                // there is one spelling of an integer that is 0
                Self::new(number).ok_or_else(|| r.misfit("0", what))
            }
        }
    )+};
}

whole_numbers!(u8, u16, u32, u64, usize, i8, i16, i32, i64, isize);

const TEXT_NAME: &str =
    "a map in an enum with a tag, an untagged enum or a flattened field has no numbers as names";

macro_rules! floats {
    ($($ty:ty),+) => {$(
        impl WriteJson for $ty {
            fn write_json(&self, out: &mut String) {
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
    fn read_json(r: &mut TextReader<'_>) -> Result<Self, Refused> {
        if let Some(number) = r.quotient() {
            return Ok(number);
        }
        let number = r.number_for("a number")?;
        r.float(number)
    }
}

impl ReadJson for f32 {
    fn read_json(r: &mut TextReader<'_>) -> Result<Self, Refused> {
        let start = r.at;
        if let Some(number) = r.quotient() {
            // between two neighbours the last bit of the division could decide
            let between = (number.to_bits() & 0x1fff_ffff).abs_diff(0x1000_0000) <= 1;
            if !between {
                return Ok(number as f32);
            }
            r.at = start;
        }
        let number = r.number_for("a number")?;
        let digits = number.strip_prefix('-').unwrap_or(number);
        let asked = digits.parse::<u64>().is_ok();
        if !whole(number) && (r.source != Source::Text || asked) {
            // serde_json holds such a number as `f64` until it knows the type around it
            return r.float(number).map(|number| number as f32);
        }
        let value = number.parse::<f32>().ok();
        let value = value.filter(|number| number.is_finite());
        value.ok_or_else(|| r.too_large(number))
    }
}

impl<T: WriteJson> WriteJson for Option<T> {
    fn write_json(&self, out: &mut String) {
        match self {
            Some(value) => value.write_json(out),
            None => out.push_str("null"),
        }
    }
}

impl<T: ReadJson> ReadJson for Option<T> {
    fn read_json(r: &mut TextReader<'_>) -> Result<Self, Refused> {
        if r.peek() == Some(b'n') {
            return r.letters("null").map(|()| None);
        }
        T::read_json(r).map(Some)
    }

    fn absent() -> Option<Self> {
        Some(None)
    }

    const SHAPE: &'static Shape = T::SHAPE;
    const BY_POSITION: bool = T::BY_POSITION;

    fn read_fields(fields: &mut Fields<'_, '_>) -> Result<Self, Refused> {
        fields.option()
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

impl<T: WriteFields + ?Sized> WriteFields for &T {
    const OPTIONAL: bool = T::OPTIONAL;

    fn write_fields(&self, record: &mut Record<'_>) {
        (**self).write_fields(record);
    }
}

impl<T: WriteJson> WriteJson for [T] {
    fn write_json(&self, out: &mut String) {
        write_list(self, out);
    }
}

impl<T: WriteJson, const N: usize> WriteJson for [T; N] {
    fn write_json(&self, out: &mut String) {
        self.as_slice().write_json(out);
    }
}

impl<T: ReadJson, const N: usize> ReadJson for [T; N] {
    fn read_json(r: &mut TextReader<'_>) -> Result<Self, Refused> {
        r.open(b'[', "a list")?;
        let (begin, mut first, mut read) = (r.at - 1, true, Ok(()));
        let mut next = || {
            if !r.more(&mut first, b']')? {
                return Err(r.fail(ErrorCode::Required, TOO_FEW, begin));
            }
            T::read_json(r)
        };
        let values: [Option<T>; N] = std::array::from_fn(|_| match read {
            Ok(()) => next().map_err(|refused| read = Err(refused)).ok(),
            Err(_) => None,
        });
        read?;
        r.close(b']', begin)?;
        Ok(values.map(|value| value.expect("every one was read")))
    }
}

macro_rules! tuples {
    ($(($($part:ident $local:ident $at:tt),+))+) => {$(
        impl<$($part: WriteJson),+> WriteJson for ($($part,)+) {
            fn write_json(&self, out: &mut String) {
                $(
                    out.push(if $at == 0 { '[' } else { ',' });
                    self.$at.write_json(out);
                )+
                out.push(']');
            }
        }

        impl<$($part: ReadJson),+> ReadJson for ($($part,)+) {
            fn read_json(r: &mut TextReader<'_>) -> Result<Self, Refused> {
                r.open(b'[', "a list")?;
                let (begin, mut first) = (r.at - 1, true);
                $(let $local = match r.more(&mut first, b']')? {
                    true => $part::read_json(r)?,
                    false => return Err(r.fail(ErrorCode::Required, TOO_FEW, begin)),
                };)+
                r.close(b']', begin)?;
                Ok(($($local,)+))
            }
        }
    )+};
}

tuples! {
    (A a 0)
    (A a 0, B b 1)
    (A a 0, B b 1, C c 2)
    (A a 0, B b 1, C c 2, D d 3)
    (A a 0, B b 1, C c 2, D d 3, E e 4)
    (A a 0, B b 1, C c 2, D d 3, E e 4, F f 5)
    (A a 0, B b 1, C c 2, D d 3, E e 4, F f 5, G g 6)
    (A a 0, B b 1, C c 2, D d 3, E e 4, F f 5, G g 6, H h 7)
    (A a 0, B b 1, C c 2, D d 3, E e 4, F f 5, G g 6, H h 7, I i 8)
    (A a 0, B b 1, C c 2, D d 3, E e 4, F f 5, G g 6, H h 7, I i 8, J j 9)
    (A a 0, B b 1, C c 2, D d 3, E e 4, F f 5, G g 6, H h 7, I i 8, J j 9, K k 10)
    (A a 0, B b 1, C c 2, D d 3, E e 4, F f 5, G g 6, H h 7, I i 8, J j 9, K k 10, L l 11)
}

/// What can name an entry of a map that is written.
pub trait WriteName {
    fn write_name(&self, out: &mut String);
}

/// What can name an entry of a map.
pub trait Name: Sized {
    /// Reads the name of which the first quote stands here.
    fn read_name(r: &mut TextReader<'_>) -> Result<Self, Refused>;

    /// A name that `r` has just read as text, because nobody knew yet what it stands for.
    fn from_name(r: &mut TextReader<'_>, name: Cow<'_, str>) -> Result<Self, Refused>;
}

macro_rules! text_names {
    ($([$($life:tt)*] $ty:ty),+) => {$(
        impl<$($life)*> WriteName for $ty {
            fn write_name(&self, out: &mut String) {
                write_str(self, out);
            }
        }

        impl<$($life)*> Name for $ty {
            fn read_name(r: &mut TextReader<'_>) -> Result<Self, Refused> {
                r.quoted().map(|name| name.into_owned().into())
            }

            fn from_name(_: &mut TextReader<'_>, name: Cow<'_, str>) -> Result<Self, Refused> {
                Ok(name.into_owned().into())
            }
        }
    )+};
}

text_names!([] String, [] Box<str>, [] Rc<str>, [] Arc<str>, ['n] Cow<'n, str>);

/// Borrowed names are written only.
impl WriteName for &str {
    fn write_name(&self, out: &mut String) {
        write_str(self, out);
    }
}

fn write_named<K: WriteName, V: WriteJson>((name, value): (&K, &V), out: &mut String) {
    name.write_name(out);
    out.push(':');
    value.write_json(out);
}

fn read_map<K: Name, V: ReadJson>(
    r: &mut TextReader<'_>,
    mut put: impl FnMut(K, V),
) -> Result<(), Refused> {
    r.open(b'{', "an object")?;
    let (begin, mut first) = (r.at - 1, true);
    while r.more(&mut first, b'}')? {
        let name = K::read_name(r)?;
        r.colon()?;
        put(name, V::read_json(r)?);
    }
    r.close(b'}', begin)
}

macro_rules! maps {
    ($([$($bounds:tt)*] [$($more:tt)*] $ty:ty),+ $(,)?) => {$(
        impl<K: WriteName, V: WriteJson, $($more)*> WriteJson for $ty {
            fn write_json(&self, out: &mut String) {
                write_entries(['{', '}'], self, write_named, out);
            }
        }

        impl<K: WriteName, V: WriteJson, $($more)*> WriteFields for $ty {
            fn write_fields(&self, record: &mut Record<'_>) {
                for (name, value) in self {
                    record.entry(name, value);
                }
            }
        }

        impl<K: Name + $($bounds)*, V: ReadJson, $($more: BuildHasher + Default)*> ReadJson for $ty {
            fn read_json(r: &mut TextReader<'_>) -> Result<Self, Refused> {
                let mut map = Self::default();
                read_map(r, |name, value| drop(map.insert(name, value)))?;
                Ok(map)
            }

            const SHAPE: &'static Shape = &Shape::MAP;

            fn read_fields(fields: &mut Fields<'_, '_>) -> Result<Self, Refused> {
                let mut map = Self::default();
                while let Some((name, value)) = fields.entry()? {
                    map.insert(name, value);
                }
                Ok(map)
            }
        }
    )+};
}

maps!([Ord] [] BTreeMap<K, V>, [Eq + Hash] [S] HashMap<K, V, S>);
#[cfg(feature = "indexmap")]
maps!([Eq + Hash] [S] IndexMap<K, V, S>);

macro_rules! lists {
    ($([$($bounds:tt)*] [$($more:tt)*] $ty:ty: $put:ident),+ $(,)?) => {$(
        impl<T: WriteJson, $($more)*> WriteJson for $ty {
            fn write_json(&self, out: &mut String) {
                write_list(self, out);
            }
        }

        impl<T: ReadJson + $($bounds)*, $($more: BuildHasher + Default)*> ReadJson for $ty {
            fn read_json(r: &mut TextReader<'_>) -> Result<Self, Refused> {
                let mut values = Self::default();
                r.open(b'[', "a list")?;
                let (begin, mut first) = (r.at - 1, true);
                while r.more(&mut first, b']')? {
                    values.$put(T::read_json(r)?);
                }
                r.close(b']', begin)?;
                Ok(values)
            }
        }
    )+};
}

lists!(
    [] [] Vec<T>: push,
    [] [] VecDeque<T>: push_back,
    [Ord] [] BTreeSet<T>: insert,
    [Eq + Hash] [S] HashSet<T, S>: insert,
);

macro_rules! pointers {
    ($($ty:ident),+) => {$(
        impl<T: WriteJson + ?Sized> WriteJson for $ty<T> {
            fn write_json(&self, out: &mut String) {
                (**self).write_json(out);
            }
        }

        impl<T: ReadJson> ReadJson for $ty<T> {
            fn read_json(r: &mut TextReader<'_>) -> Result<Self, Refused> {
                T::read_json(r).map(Self::new)
            }

            fn absent() -> Option<Self> {
                T::absent().map(Self::new)
            }

            const SHAPE: &'static Shape = T::SHAPE;
            const BY_POSITION: bool = T::BY_POSITION;

            fn read_fields(fields: &mut Fields<'_, '_>) -> Result<Self, Refused> {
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
            fn read_json(r: &mut TextReader<'_>) -> Result<Self, Refused> {
                r.text().map(Self::from)
            }
        }

        impl<T: ReadJson> ReadJson for $ty<[T]> {
            fn read_json(r: &mut TextReader<'_>) -> Result<Self, Refused> {
                Vec::read_json(r).map(Self::from)
            }
        }
    )+};
}

pointers!(Box, Rc, Arc);

impl<T: WriteJson + ToOwned + ?Sized> WriteJson for Cow<'_, T> {
    fn write_json(&self, out: &mut String) {
        (**self).write_json(out);
    }
}

impl<T: ToOwned<Owned: ReadJson> + ?Sized> ReadJson for Cow<'_, T> {
    fn read_json(r: &mut TextReader<'_>) -> Result<Self, Refused> {
        T::Owned::read_json(r).map(Cow::Owned)
    }

    fn absent() -> Option<Self> {
        T::Owned::absent().map(Cow::Owned)
    }

    const SHAPE: &'static Shape = T::Owned::SHAPE;
    const BY_POSITION: bool = T::Owned::BY_POSITION;

    fn read_fields(fields: &mut Fields<'_, '_>) -> Result<Self, Refused> {
        T::Owned::read_fields(fields).map(Cow::Owned)
    }
}

impl<T: WriteFields + ToOwned + ?Sized> WriteFields for Cow<'_, T> {
    const OPTIONAL: bool = T::OPTIONAL;

    fn write_fields(&self, record: &mut Record<'_>) {
        (**self).write_fields(record);
    }
}

impl<T: WriteJson> WriteJson for Range<T> {
    fn write_json(&self, out: &mut String) {
        out.push_str("{\"start\":");
        self.start.write_json(out);
        out.push_str(",\"end\":");
        self.end.write_json(out);
        out.push('}');
    }
}

impl<T: ReadJson> ReadJson for Range<T> {
    const SHAPE: &'static Shape = &Shape {
        what: "a range",
        names: &[",\"start\":", ",\"end\":"],
        aliases: None,
        closed: true,
        flattens: false,
    };
    const BY_POSITION: bool = true;

    fn read_json(r: &mut TextReader<'_>) -> Result<Self, Refused> {
        read_record(r)
    }

    fn read_fields(fields: &mut Fields<'_, '_>) -> Result<Self, Refused> {
        let (mut start, mut end) = (None, None);
        while let Some(at) = fields.next(Self::SHAPE)? {
            fields.take(if at == 0 { &mut start } else { &mut end })?;
        }
        Ok(fields.need_written(start, 0)?..fields.need_written(end, 1)?)
    }
}
