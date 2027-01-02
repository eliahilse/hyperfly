//! What the derived readers of objects and enums stand on.
#![allow(missing_docs)] // what the derives call is hidden

use std::borrow::Cow;
use std::cell::Cell;
use std::fmt;
use std::marker::PhantomData;
use std::mem::{replace, take};

use super::reader::{Source, TextReader};
use super::refusal::{found, Refused};
use super::types::Name;
use super::writer::Record;
use super::ReadJson;
use crate::ErrorCode;

/// A type whose fields can stand in the object of another one.
#[diagnostic::on_unimplemented(
    message = "`{Self}` has no fields to put into the object of another type",
    label = "only structs with named fields, enums with a tag and maps can be flattened or tagged"
)]
pub trait WriteFields {
    /// Whether there may be none of them, as a struct that is flattened may leave them out.
    const OPTIONAL: bool = false;

    fn write_fields(&self, record: &mut Record<'_>);
}

/// Stops the build where serde refuses to write: a tagged variant with an `Option` in it.
pub const fn must_be_there<T: WriteFields + ?Sized>() {
    assert!(!T::OPTIONAL, "a tagged variant cannot hold an option");
}

/// What an object looks like.
pub struct Shape {
    /// What a refusal calls it.
    pub what: &'static str,
    /// The names of the fields that are read, in the order of the type, as they stand in written
    /// text: behind a comma, in quotes and with the colon.
    pub names: &'static [&'static str],
    /// Where a field reads under several names: the field of each name, and its own name.
    pub aliases: Option<(&'static [usize], &'static [&'static str])>,
    /// Refuses other names.
    pub closed: bool,
    /// Holds the fields of other types too, so it never stands in a list.
    pub flattens: bool,
}

fn bare(name: &'static str) -> &'static str {
    &name[2..name.len() - 2]
}

impl Shape {
    pub const UNKNOWN: Self = Self {
        what: "",
        names: &[],
        aliases: None,
        closed: false,
        flattens: true,
    };

    pub const MAP: Self = Self {
        what: "an object",
        ..Self::UNKNOWN
    };

    /// Runs while the crate compiles.
    pub const fn must_have_fields(&self) {
        assert!(
            !self.what.is_empty(),
            "a type without fields cannot be flattened or tagged"
        );
    }

    fn own_names(&self) -> &'static [&'static str] {
        self.aliases.map_or(self.names, |(_, own)| own)
    }

    fn find(&self, name: &str) -> Option<usize> {
        self.names.iter().position(|known| bare(known) == name)
    }

    /// The name that `text` begins with, of those in front of `end`: what comes in the order of its
    /// names goes back in the order of the type. Apart, as it would slow down what does not.
    #[inline(never)]
    fn name_before(
        &self,
        end: usize,
        text: &[u8],
        comma: usize,
    ) -> Option<(usize, &'static &'static str)> {
        let second = text.get(3 - comma)?;
        let mut names = self.names.iter().enumerate().take(end);
        names.find(|(_, name)| {
            name.as_bytes()[3] == *second && text.starts_with(&name.as_bytes()[comma..])
        })
    }

    fn field(&self, at: usize) -> usize {
        self.aliases.map_or(at, |(owners, _)| owners[at])
    }
}

/// What `T` reads as where the text does not have it, if `T` is a [`ReadJson`] at all: its own method
/// goes before the one of [`NoReader`].
pub struct Absent<T>(PhantomData<T>);

impl<T> Absent<T> {
    pub const NEW: Self = Self(PhantomData);
}

impl<T: ReadJson> Absent<T> {
    pub fn value(&self) -> Option<T> {
        T::absent()
    }
}

pub trait NoReader<T> {
    fn value(&self) -> Option<T> {
        None
    }
}

impl<T> NoReader<T> for Absent<T> {}

/// Reads one variant in a function of its own, so that an enum that holds itself does not keep the
/// room of all variants for each level.
pub fn apart<'a, T>(
    fields: &mut Fields<'_, 'a>,
    read: impl FnOnce(&mut Fields<'_, 'a>) -> Result<T, Refused>,
) -> Result<T, Refused> {
    read(fields)
}

/// The variants of an enum.
pub struct Choice {
    /// Their names, in the order of the type.
    pub names: &'static [&'static str],
    /// Where a variant reads under several names: the variant of each name.
    pub owners: &'static [usize],
    /// The variant that stands for every other name.
    pub other: Option<usize>,
}

impl Choice {
    fn owner(&self, at: usize) -> usize {
        self.owners.get(at).copied().unwrap_or(at)
    }

    fn find(&self, name: &str) -> Option<usize> {
        let at = self.names.iter().position(|known| *known == name);
        at.map(|at| self.owner(at)).or(self.other)
    }

    fn count(&self) -> usize {
        self.names
            .len()
            .checked_sub(1)
            .map_or(0, |last| self.owner(last) + 1)
    }
}

/// The fields that an object leaves to the types flattened into it.
#[derive(Default)]
pub struct Rest<'a>(Vec<Kept<'a>>);

struct Kept<'a> {
    name: Cow<'a, str>,
    /// Where the value stands in the text.
    at: usize,
    taken: Cell<bool>,
}

#[derive(Clone, Copy)]
enum Place<'r, 'a> {
    Record,
    /// The values alone, in the order of the type.
    List,
    /// What an object around it has left over, and how many of them were looked at.
    Kept(&'r [Kept<'a>], usize),
}

/// The fields of one object, wherever they stand.
pub struct Fields<'r, 'a> {
    r: &'r mut TextReader<'a>,
    place: Place<'r, 'a>,
    shape: &'static Shape,
    /// Where the object or list begins.
    begin: usize,
    first: bool,
    /// The name after the last one that was found.
    next: usize,
    found: usize,
    /// Whether the colon behind the name is taken already.
    colon: bool,
    tagged: Option<Box<Tagged>>,
}

/// A tag that was read already.
#[derive(Clone)]
struct Tagged {
    tag: &'static str,
    /// Whether it has come by since.
    seen: bool,
    /// One that was read before it, from the same object.
    before: Option<Box<Tagged>>,
}

impl Tagged {
    fn find<'t>(mut all: Option<&'t mut Box<Self>>, name: &str) -> Option<&'t mut Self> {
        while let Some(one) = all {
            if one.tag == name {
                return Some(one);
            }
            all = one.before.as_mut();
        }
        None
    }
}

impl<'r, 'a> Fields<'r, 'a> {
    fn new(
        r: &'r mut TextReader<'a>,
        place: Place<'r, 'a>,
        shape: &'static Shape,
        begin: usize,
    ) -> Self {
        Self {
            r,
            place,
            shape,
            begin,
            first: true,
            next: 0,
            found: 0,
            colon: false,
            tagged: None,
        }
    }

    pub(super) fn in_list(&self) -> bool {
        matches!(self.place, Place::List)
    }

    /// Whether these are the fields that an object around the type has left over.
    fn flattened(&self) -> bool {
        matches!(self.place, Place::Kept(..)) && self.tagged.is_none()
    }

    /// Refuses the object as a whole.
    #[cold]
    pub fn refuse(&mut self, why: impl fmt::Display) -> Refused {
        self.r.refuse_at(why, self.begin, false)
    }

    /// The name of the next field, tags aside.
    fn name(&mut self) -> Result<Option<Cow<'a, str>>, Refused> {
        loop {
            let name = match &mut self.place {
                Place::Kept(all, at) => {
                    let Some(kept) = all.get(*at) else {
                        return Ok(None);
                    };
                    *at += 1;
                    if kept.taken.get() {
                        continue;
                    }
                    self.r.at = kept.at;
                    kept.name.clone()
                }
                _ if self.r.more(&mut self.first, b'}')? => {
                    #[cfg(test)]
                    super::counters::NAMES.with(|names| names.set(names.get() + 1));
                    self.r.quoted()?
                }
                _ => return Ok(None),
            };
            let Some(one) = Tagged::find(self.tagged.as_mut(), &name) else {
                return Ok(Some(name));
            };
            if replace(&mut one.seen, true) {
                return Err(self.twice());
            }
            self.skip(true)?;
        }
    }

    /// Goes to the value behind the name.
    fn value(&mut self) -> Result<&mut TextReader<'a>, Refused> {
        if matches!(self.place, Place::Record) && !take(&mut self.colon) {
            self.r.colon()?;
        }
        Ok(&mut *self.r)
    }

    fn skip(&mut self, strict: bool) -> Result<(), Refused> {
        if let Place::Kept(..) = self.place {
            return Ok(());
        }
        let value = self.value()?;
        if strict {
            value.check()
        } else {
            value.skip_field()
        }
    }

    /// The next field that `shape` knows, by its place in the type.
    pub fn next(&mut self, shape: &'static Shape) -> Result<Option<usize>, Refused> {
        self.shape = shape;
        if self.in_list() {
            if self.next == shape.own_names().len() || !self.r.more(&mut self.first, b']')? {
                return Ok(None);
            }
            self.found = self.next;
            self.next += 1;
            return Ok(Some(self.found));
        }
        if let Some(at) = self.expected_name(shape) {
            return Ok(Some(at));
        }
        // a flattened struct picks its own fields and leaves the others
        let picks = self.flattened();
        while let Some(name) = self.name()? {
            if let Some(at) = shape.find(&name) {
                if let (true, Place::Kept(all, next)) = (picks, self.place) {
                    all[next - 1].taken.set(true);
                    self.r.source = Source::Held;
                }
                return Ok(Some(self.find(shape, at)));
            }
            if picks {
                continue;
            }
            if shape.closed {
                let known = shape.names.iter().map(|name| bare(name));
                return Err(self.r.unknown(NO_FIELD, known));
            }
            self.skip(false)?;
        }
        Ok(None)
    }

    fn find(&mut self, shape: &'static Shape, at: usize) -> usize {
        self.next = at + 1;
        self.found = shape.field(at);
        self.found
    }

    /// Fields mostly stand in the order of the type or of their names, and without space between
    /// them.
    fn expected_name(&mut self, shape: &'static Shape) -> Option<usize> {
        if !matches!(self.place, Place::Record) {
            return None;
        }
        let comma = usize::from(self.first);
        let rest = &self.r.text.as_bytes()[self.r.at..];
        let second = rest.get(3 - comma)?;
        let mut names = shape.names.iter().enumerate().skip(self.next);
        let (at, name) = match names.find(|(_, name)| {
            let name = &name.as_bytes()[comma..];
            name[3 - comma] == *second && rest.starts_with(name)
        }) {
            Some(found) => found,
            None if rest[0] == b'}' => return None,
            None => shape.name_before(self.next, rest, comma)?,
        };
        if self.tagged.is_some() && Tagged::find(self.tagged.as_mut(), bare(name)).is_some() {
            return None;
        }
        self.r.at += name.len() - comma;
        (self.first, self.colon) = (false, true);
        Some(self.find(shape, at))
    }

    /// As [`Fields::next`], but leaves the fields that `shape` does not know in `rest`.
    pub fn next_or_keep(
        &mut self,
        shape: &'static Shape,
        rest: &mut Rest<'a>,
    ) -> Result<Option<usize>, Refused> {
        self.shape = shape;
        if self.in_list() {
            return Err(self.no_list());
        }
        if let Some(at) = self.expected_name(shape) {
            return Ok(Some(at));
        }
        while let Some(name) = self.name()? {
            if let Some(at) = shape.find(&name) {
                return Ok(Some(self.find(shape, at)));
            }
            let at = match self.place {
                Place::Kept(..) => self.r.at,
                _ => {
                    let value = self.value()?;
                    let at = value.at;
                    value.check()?;
                    at
                }
            };
            rest.0.push(Kept {
                name,
                at,
                taken: Cell::new(false),
            });
        }
        Ok(None)
    }

    /// Reads a flattened type from what is left.
    pub fn kept<T: ReadJson>(&mut self, rest: &Rest<'a>) -> Result<T, Refused> {
        let mark = self.r.mark();
        self.r.source = Source::Shared;
        let place = Place::Kept(&rest.0, 0);
        let value = T::read_fields(&mut Fields::new(self.r, place, self.shape, self.begin));
        self.r.back(mark);
        value
    }

    /// Flattened fields that do not make the type mean that it is not there.
    pub(super) fn option<T: ReadJson>(&mut self) -> Result<Option<T>, Refused> {
        if !self.flattened() {
            return T::read_fields(self).map(Some);
        }
        let Self { r, place, .. } = self;
        let (place, shape, begin) = (*place, self.shape, self.begin);
        Ok(r.or_nothing(|r| T::read_fields(&mut Fields::new(r, place, shape, begin))))
    }

    /// Refuses what no flattened type has taken.
    pub fn end(&mut self, rest: &Rest<'a>) -> Result<(), Refused> {
        match rest.0.iter().find(|kept| !kept.taken.get()) {
            Some(kept) => Err(self.r.fail(ErrorCode::Unknown, NO_FIELD, kept.at)),
            None => Ok(()),
        }
    }

    /// Goes past the fields of a variant that has none.
    pub fn finish(&mut self) -> Result<(), Refused> {
        while !self.in_list() && self.name()?.is_some() {
            self.skip(false)?;
        }
        Ok(())
    }

    /// The values that are left of a list.
    #[cfg(feature = "serde_json")]
    pub(super) fn others<T: ReadJson>(&mut self) -> Result<Vec<T>, Refused> {
        let mut all = Vec::new();
        while self.r.more(&mut self.first, b']')? {
            all.push(T::read_json(self.r)?);
        }
        Ok(all)
    }

    /// The next entry of a map.
    pub(super) fn entry<K: Name, V: ReadJson>(&mut self) -> Result<Option<(K, V)>, Refused> {
        if self.in_list() {
            return Err(self.no_list());
        }
        let Some(name) = self.name()? else {
            return Ok(None);
        };
        let name = K::from_name(self.r, name)?;
        let value = V::read_json(self.value()?)?;
        Ok(Some((name, value)))
    }

    /// Which variant the tag names. The fields that are read after it do not have the tag.
    pub fn tag(&mut self, tag: &'static str, choice: &Choice) -> Result<usize, Refused> {
        let mark = self.r.mark();
        let (place, first, tagged) = (self.place, self.first, self.tagged.clone());
        let mut early = true;
        let at = if self.in_list() {
            if !self.r.more(&mut self.first, b']')? {
                return Err(self.r.missing(self.begin, tag));
            }
            self.r.word(choice)?
        } else {
            loop {
                let Some(name) = self.name()? else {
                    return Err(self.r.missing(self.begin, tag));
                };
                if name == tag {
                    break self.value()?.word(choice)?;
                }
                early = false;
                self.skip(true)?;
            }
        };
        if !early {
            self.r.back(mark);
            (self.place, self.first, self.tagged) = (place, first, tagged);
        }
        self.tagged = Some(Box::new(Tagged {
            tag,
            seen: early,
            before: self.tagged.take(),
        }));
        self.r.source = Source::Held;
        Ok(at)
    }

    /// Reads the field that was found last. Stands once for each type and not in every struct.
    #[inline(never)]
    pub fn take<T: ReadJson>(&mut self, slot: &mut Option<T>) -> Result<(), Refused> {
        self.take_with(slot, T::read_json)
    }

    pub fn take_with<T>(
        &mut self,
        slot: &mut Option<T>,
        read: impl FnOnce(&mut TextReader<'a>) -> Result<T, Refused>,
    ) -> Result<(), Refused> {
        if slot.is_some() {
            return Err(self.twice());
        }
        *slot = Some(read(self.value()?)?);
        Ok(())
    }

    /// As [`Fields::take_with`], for a field that counts as not there where its value does not fit:
    /// `slot` then says only that there was one. `by_position` is for a type that is an object and
    /// would take a list.
    #[doc(hidden)]
    pub fn take_fitting<T>(
        &mut self,
        slot: &mut Option<Option<T>>,
        by_position: bool,
        read: impl FnOnce(&mut TextReader<'a>) -> Result<T, Refused>,
    ) -> Result<(), Refused> {
        self.take_with(slot, |r| {
            if !by_position || r.peek() != Some(b'[') {
                if let Some(value) = r.attempt(read) {
                    return Ok(Some(value));
                }
            }
            r.skip().map(|()| None)
        })
    }

    #[cold]
    fn twice(&mut self) -> Refused {
        self.r.fail_behind(ErrorCode::Duplicate, TWICE)
    }

    /// The value of a field without a default.
    #[inline(always)]
    pub fn need<T: ReadJson>(&mut self, slot: Option<T>, at: usize) -> Result<T, Refused> {
        let absent = || T::absent().filter(|_| !self.in_list());
        match slot.or_else(absent) {
            Some(value) => Ok(value),
            None => Err(self.lacks(at)),
        }
    }

    /// The value of a field that has to be written down even if it may be null.
    pub fn need_written<T>(&mut self, slot: Option<T>, at: usize) -> Result<T, Refused> {
        slot.ok_or_else(|| self.lacks(at))
    }

    #[cold]
    #[inline(never)]
    fn lacks(&mut self, at: usize) -> Refused {
        if self.in_list() {
            return self.r.fail(ErrorCode::Required, TOO_FEW, self.begin);
        }
        let name = bare(self.shape.own_names()[at]);
        self.r.missing(self.begin, name)
    }

    #[cold]
    fn no_list(&mut self) -> Refused {
        let why = "expected an object, found a list";
        self.r.fail(ErrorCode::Type, why, self.begin)
    }
}

pub(super) const TOO_FEW: &str = "the list has too few elements";
const TWICE: &str = "the field is there twice";
const NO_FIELD: &str = "no field has this name";
const ONE_FIELD: &str = "the object needs one field, the name of a variant";

pub fn write_record<T: WriteFields + ?Sized>(value: &T, out: &mut String) {
    let mut record = Record::new(out);
    value.write_fields(&mut record);
    record.end();
}

pub fn read_record<T: ReadJson>(r: &mut TextReader<'_>) -> Result<T, Refused> {
    r.fields_of(T::SHAPE, T::read_fields)
}

/// An enum that stands in an object of its own, the value beside the name.
pub struct Adjacent {
    pub what: &'static str,
    pub tag: &'static str,
    pub content: &'static str,
    pub choice: Choice,
    /// Refuses other names.
    pub closed: bool,
}

impl<'a> TextReader<'a> {
    /// Hands the fields of the object or list that stands here to `read`.
    #[doc(hidden)]
    pub fn fields_of<T>(
        &mut self,
        shape: &'static Shape,
        read: impl FnOnce(&mut Fields<'_, 'a>) -> Result<T, Refused>,
    ) -> Result<T, Refused> {
        let list = !shape.flattens && self.peek() == Some(b'[');
        self.within(shape, list, read)
    }

    /// As [`TextReader::fields_of`], where a list is refused.
    #[doc(hidden)]
    pub fn record_of<T>(
        &mut self,
        shape: &'static Shape,
        read: impl FnOnce(&mut Fields<'_, 'a>) -> Result<T, Refused>,
    ) -> Result<T, Refused> {
        self.within(shape, false, read)
    }

    /// Hands the elements of the list that stands here to `read`.
    #[doc(hidden)]
    pub fn tuple<T>(
        &mut self,
        shape: &'static Shape,
        read: impl FnOnce(&mut Fields<'_, 'a>) -> Result<T, Refused>,
    ) -> Result<T, Refused> {
        self.within(shape, true, read)
    }

    fn within<T>(
        &mut self,
        shape: &'static Shape,
        list: bool,
        read: impl FnOnce(&mut Fields<'_, 'a>) -> Result<T, Refused>,
    ) -> Result<T, Refused> {
        let (start, end, place) = match list {
            true => (b'[', b']', Place::List),
            false => (b'{', b'}', Place::Record),
        };
        self.open(start, shape.what)?;
        let (begin, source) = (self.at - 1, self.source);
        let value = read(&mut Fields::new(self, place, shape, begin))?;
        self.leave(end, begin, source)?;
        Ok(value)
    }

    /// What follows on reading an object or a list, the same for every type.
    #[inline(never)]
    fn leave(&mut self, end: u8, begin: usize, source: Source) -> Result<(), Refused> {
        self.close(end, begin)?;
        self.source = source;
        self.forget(begin);
        Ok(())
    }

    /// The name of a variant.
    #[doc(hidden)]
    pub fn word(&mut self, choice: &Choice) -> Result<usize, Refused> {
        match self.peek() {
            Some(b'"') => {
                let begin = self.at;
                let name = self.quoted()?;
                let found = choice.find(&name);
                found.ok_or_else(|| self.no_variant(begin, choice))
            }
            // inside another enum with a tag serde_json takes its number too
            Some(b'0'..=b'9') if self.source != Source::Text => {
                let number = self.digits()?;
                let Ok(at) = number.parse::<u64>() else {
                    return Err(self.misfit(number, "the name of a variant"));
                };
                let at = usize::try_from(at).ok().filter(|at| *at < choice.count());
                at.or(choice.other)
                    .ok_or_else(|| self.no_variant(self.at - number.len(), choice))
            }
            _ => Err(self.expected("the name of a variant")),
        }
    }

    #[cold]
    fn no_variant(&mut self, begin: usize, choice: &Choice) -> Refused {
        let name = found(&self.text[begin..]);
        let why = ["no variant is ", &name].concat();
        self.unknown(&why, choice.names.iter().copied())
    }

    /// Takes the name of a variant: which one it is, and where the object of its name and value begins
    /// if there is one.
    #[doc(hidden)]
    pub fn variant(&mut self, choice: &Choice) -> Result<(usize, Option<usize>), Refused> {
        let keyed = match self.peek() {
            Some(b'"') => None,
            Some(b'{') => {
                let begin = self.at;
                self.open(b'{', "")?;
                if self.peek() == Some(b'}') {
                    return Err(self.fail(ErrorCode::Type, ONE_FIELD, begin));
                }
                self.more(&mut true, b'}')?;
                Some(begin)
            }
            _ => return Err(self.expected("the name of a variant or an object")),
        };
        let at = self.word(choice)?;
        if keyed.is_some() {
            self.colon()?;
        }
        Ok((at, keyed))
    }

    /// Takes null for a variant that is not named here.
    #[doc(hidden)]
    pub fn bare_variant(&mut self) -> Result<(), Refused> {
        self.nothing("null")
    }

    /// Takes null. Inside an enum with a tag serde_json takes an empty object for it too, and for a
    /// unit struct also an empty list.
    #[doc(hidden)]
    pub fn unit(&mut self, list: bool) -> Result<(), Refused> {
        if self.source == Source::Held {
            for (start, end, fits) in [(b'{', b'}', true), (b'[', b']', list)] {
                if !fits || self.peek() != Some(start) {
                    continue;
                }
                let mark = self.mark();
                self.open(start, "")?;
                if self.peek() == Some(end) {
                    return self.close(end, mark.at);
                }
                self.back(mark);
            }
        }
        self.nothing("null")
    }

    /// The value of a variant that has none.
    #[doc(hidden)]
    pub fn unit_variant(&mut self, keyed: Option<usize>) -> Result<(), Refused> {
        match keyed {
            Some(_) => self.unit(false),
            None => Ok(()),
        }
    }

    /// The value of a variant with several ones.
    #[doc(hidden)]
    pub fn variant_fields<T>(
        &mut self,
        keyed: Option<usize>,
        tuple: bool,
        shape: &'static Shape,
        read: impl FnOnce(&mut Fields<'_, 'a>) -> Result<T, Refused>,
    ) -> Result<T, Refused> {
        self.needs_value(keyed)?;
        if tuple {
            self.tuple(shape, read)
        } else {
            self.fields_of(shape, read)
        }
    }

    /// Refuses a variant that stands alone although it has a value.
    #[doc(hidden)]
    pub fn needs_value(&mut self, keyed: Option<usize>) -> Result<(), Refused> {
        match keyed {
            Some(_) => Ok(()),
            None => Err(self.fail_behind(ErrorCode::Type, "the variant needs a value")),
        }
    }

    /// Takes the end of what [`TextReader::variant`] has begun.
    #[doc(hidden)]
    pub fn end_variant(&mut self, keyed: Option<usize>) -> Result<(), Refused> {
        let Some(begin) = keyed else {
            return Ok(());
        };
        if self.peek() == Some(b',') {
            return Err(self.fail(ErrorCode::Type, ONE_FIELD, begin));
        }
        self.close(b'}', begin)?;
        self.forget(begin);
        Ok(())
    }

    /// Goes past a value that was none of the variants of an enum without a tag.
    #[doc(hidden)]
    #[cold]
    pub fn no_match(&mut self) -> Refused {
        match self.check() {
            Ok(()) => self.fail_behind(ErrorCode::Type, "the value fits no variant"),
            Err(refused) => refused,
        }
    }

    /// Hands the variant to `read`, which takes its content. Where there is none, `read` gets the
    /// place where the object begins.
    #[doc(hidden)]
    pub fn adjacent<T>(
        &mut self,
        of: &'static Adjacent,
        read: impl FnOnce(&mut TextReader<'a>, usize, Option<usize>) -> Result<T, Refused>,
    ) -> Result<T, Refused> {
        let list = self.peek() == Some(b'[');
        self.open(if list { b'[' } else { b'{' }, of.what)?;
        let begin = self.at - 1;
        let value = match list {
            true => self.adjacent_list(of, begin, read),
            false => self.adjacent_record(of, begin, read),
        }?;
        self.close(if list { b']' } else { b'}' }, begin)?;
        self.forget(begin);
        Ok(value)
    }

    fn adjacent_list<T>(
        &mut self,
        of: &'static Adjacent,
        begin: usize,
        read: impl FnOnce(&mut TextReader<'a>, usize, Option<usize>) -> Result<T, Refused>,
    ) -> Result<T, Refused> {
        let mut first = true;
        if !self.more(&mut first, b']')? {
            return Err(self.fail(ErrorCode::Required, TOO_FEW, begin));
        }
        let at = self.word(&of.choice)?;
        if !self.more(&mut first, b']')? {
            return Err(self.fail(ErrorCode::Required, TOO_FEW, begin));
        }
        read(self, at, None)
    }

    fn adjacent_record<T>(
        &mut self,
        of: &'static Adjacent,
        begin: usize,
        read: impl FnOnce(&mut TextReader<'a>, usize, Option<usize>) -> Result<T, Refused>,
    ) -> Result<T, Refused> {
        let mut first = true;
        let value = match self.tag_or_content(of, &mut first)? {
            None => return Err(self.missing(begin, of.tag)),
            Some(true) => {
                let at = self.adjacent_tag(of)?;
                match self.tag_or_content(of, &mut first)? {
                    Some(true) => return Err(self.fail_behind(ErrorCode::Duplicate, TWICE)),
                    Some(false) => {
                        self.colon()?;
                        read(self, at, None)?
                    }
                    None => return read(self, at, Some(begin)),
                }
            }
            Some(false) => {
                self.colon()?;
                let content = self.mark();
                self.check()?;
                match self.tag_or_content(of, &mut first)? {
                    Some(true) => {}
                    Some(false) => return Err(self.fail_behind(ErrorCode::Duplicate, TWICE)),
                    None => return Err(self.missing(begin, of.tag)),
                }
                let at = self.adjacent_tag(of)?;
                let behind = self.mark();
                self.back(content);
                self.source = Source::Held;
                let value = read(self, at, None)?;
                self.back(behind);
                value
            }
        };
        match self.tag_or_content(of, &mut first)? {
            Some(_) => Err(self.fail_behind(ErrorCode::Duplicate, TWICE)),
            None => Ok(value),
        }
    }

    fn adjacent_tag(&mut self, of: &'static Adjacent) -> Result<usize, Refused> {
        self.colon()?;
        let (at, keyed) = self.variant(&of.choice)?;
        self.unit_variant(keyed)?;
        self.end_variant(keyed)?;
        Ok(at)
    }

    /// Whether the next name is the tag or the content.
    fn tag_or_content(
        &mut self,
        of: &'static Adjacent,
        first: &mut bool,
    ) -> Result<Option<bool>, Refused> {
        while self.more(first, b'}')? {
            let name = self.quoted()?;
            if name == of.tag || name == of.content {
                return Ok(Some(name == of.tag));
            }
            if of.closed {
                return Err(self.unknown(NO_FIELD, [of.tag, of.content].into_iter()));
            }
            self.colon()?;
            self.skip_field()?;
        }
        Ok(None)
    }
}
