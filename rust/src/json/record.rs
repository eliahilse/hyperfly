//! What the derived readers and writers of records stand on.

use std::borrow::Cow;
use std::cell::Cell;
use std::mem::{replace, take};

use super::{too_short, unknown_full, Name, ReadJson, Record, Say, Source, TextReader};

/// A type whose fields can stand in the record of another one.
#[diagnostic::on_unimplemented(
    message = "`{Self}` has no fields to put into the record of another type",
    label = "only records, tagged choices and maps can be flattened or tagged"
)]
pub trait WriteFields {
    /// Whether there may be none of them, as a record that is flattened may leave them out.
    const OPTIONAL: bool = false;

    fn write_fields(&self, record: &mut Record<'_>);
}

/// Stops the build where serde refuses to write: a tagged variant with an `Option` in it.
pub const fn must_be_there<T: WriteFields + ?Sized>() {
    assert!(!T::OPTIONAL, "a tagged variant cannot hold an option");
}

/// What a record looks like.
#[derive(Clone, Copy)]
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
        what: "a map",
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

    fn field(&self, at: usize) -> usize {
        self.aliases.map_or(at, |(owners, _)| owners[at])
    }

    #[cold]
    fn unknown(&self, name: &str) -> String {
        let known: Vec<_> = self.names.iter().map(|name| bare(name)).collect();
        expected("field", name, &known)
    }
}

/// Reads one variant in a function of its own, so that a choice that holds itself does not keep the
/// room of all variants for each level.
pub fn apart<'a, T>(
    fields: &mut Fields<'_, 'a>,
    read: impl FnOnce(&mut Fields<'_, 'a>) -> Result<T, String>,
) -> Result<T, String> {
    read(fields)
}

/// The variants of a choice.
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

/// The fields that a record leaves to the types flattened into it.
#[derive(Default)]
pub struct Rest<'a>(Vec<Kept<'a>>);

struct Kept<'a> {
    name: Cow<'a, str>,
    /// Where the value stands in the text.
    at: usize,
    taken: Cell<bool>,
}

impl Rest<'_> {
    /// Refuses what no flattened type has taken.
    pub fn end(&self) -> Result<(), String> {
        match self.0.iter().find(|kept| !kept.taken.get()) {
            Some(kept) => Err(unknown_full("field", &kept.name)),
            None => Ok(()),
        }
    }
}

#[derive(Clone, Copy)]
enum Place<'r, 'a> {
    Record,
    /// The values alone, in the order of the type.
    List,
    /// What a record around it has left over, and how many of them were looked at.
    Kept(&'r [Kept<'a>], usize),
}

/// The fields of one record, wherever they stand.
pub struct Fields<'r, 'a> {
    r: &'r mut TextReader<'a>,
    place: Place<'r, 'a>,
    shape: &'static Shape,
    first: bool,
    /// The name after the last one that was found.
    next: usize,
    found: usize,
    /// Whether the colon behind the name is taken already.
    colon: bool,
    tagged: Option<Box<Tagged<'a>>>,
}

/// A tag that was read already.
#[derive(Clone)]
struct Tagged<'a> {
    tag: &'static str,
    /// Whether it has come by since.
    seen: bool,
    /// Where its record begins.
    begin: TextReader<'a>,
    /// One that was read before it, from the same record.
    before: Option<Box<Tagged<'a>>>,
}

impl<'a> Tagged<'a> {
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
    fn new(r: &'r mut TextReader<'a>, place: Place<'r, 'a>, shape: &'static Shape) -> Self {
        Self {
            r,
            place,
            shape,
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

    /// Whether these are the fields that a record around the type has left over.
    pub(super) fn flattened(&self) -> bool {
        matches!(self.place, Place::Kept(..)) && self.tagged.is_none()
    }

    /// The name of the next field, tags aside.
    fn name(&mut self) -> Result<Option<Cow<'a, str>>, String> {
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
                _ if self.r.more(&mut self.first, b'}')? => self.r.text()?,
                _ => return Ok(None),
            };
            let Some(one) = Tagged::find(self.tagged.as_mut(), &name) else {
                return Ok(Some(name));
            };
            if replace(&mut one.seen, true) {
                return Err(format!("duplicate field `{}`", one.tag));
            }
            self.skip(true)?;
        }
    }

    /// Goes to the value behind the name.
    fn value(&mut self) -> Result<&mut TextReader<'a>, String> {
        if matches!(self.place, Place::Record) && !take(&mut self.colon) {
            self.r.colon()?;
        }
        Ok(&mut *self.r)
    }

    fn skip(&mut self, strict: bool) -> Result<(), String> {
        if let Place::Kept(..) = self.place {
            return Ok(());
        }
        let value = self.value()?;
        if strict {
            value.check()
        } else {
            value.skip_field("")
        }
    }

    /// The next field that `shape` knows, by its place in the type.
    pub fn next(&mut self, shape: &'static Shape) -> Result<Option<usize>, String> {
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
        // a flattened record picks its own fields and leaves the others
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
                return Err(shape.unknown(&name));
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

    /// Fields mostly stand in the order of the type and without space between them.
    fn expected_name(&mut self, shape: &'static Shape) -> Option<usize> {
        if !matches!(self.place, Place::Record) {
            return None;
        }
        let comma = usize::from(self.first);
        let rest = &self.r.text.as_bytes()[self.r.at..];
        let second = rest.get(3 - comma)?;
        let mut names = shape.names.iter().enumerate().skip(self.next);
        let (at, name) = names.find(|(_, name)| {
            let name = &name.as_bytes()[comma..];
            name[3 - comma] == *second && rest.starts_with(name)
        })?;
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
    ) -> Result<Option<usize>, String> {
        self.shape = shape;
        if self.in_list() {
            return Err(no_list(shape.what));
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
    pub fn kept<T: ReadJson>(&self, rest: &Rest<'a>) -> Result<T, String> {
        self.kept_with(rest, T::read_fields)
    }

    pub fn kept_with<T>(
        &self,
        rest: &Rest<'a>,
        read: impl FnOnce(&mut Fields<'_, 'a>) -> Result<T, String>,
    ) -> Result<T, String> {
        let mut r = self.r.clone();
        r.hold(Source::Shared);
        read(&mut Fields::new(
            &mut r,
            Place::Kept(&rest.0, 0),
            self.shape,
        ))
    }

    /// Goes past the fields of a variant that has none.
    pub fn finish(&mut self) -> Result<(), String> {
        while !self.in_list() && self.name()?.is_some() {
            self.skip(false)?;
        }
        Ok(())
    }

    /// The values that are left of a list.
    pub(super) fn others<T: ReadJson>(&mut self) -> Result<Vec<T>, String> {
        let mut all = Vec::new();
        while self.r.more(&mut self.first, b']')? {
            all.push(T::read(self.r)?);
        }
        Ok(all)
    }

    /// The next entry of a map.
    pub fn entry<K: Name, V: ReadJson>(&mut self) -> Result<Option<(K, V)>, String> {
        if self.in_list() {
            return Err(no_list("a map"));
        }
        let Some(name) = self.name()? else {
            return Ok(None);
        };
        let name = K::from_name(name)?;
        let value = V::read(self.value()?)?;
        Ok(Some((name, value)))
    }

    /// Which variant the tag names. The fields that are read after it do not have the tag.
    pub fn tag(&mut self, tag: &'static str, choice: &Choice) -> Result<usize, String> {
        let begin = self.r.clone();
        let (place, first, tagged) = (self.place, self.first, self.tagged.clone());
        let mut early = true;
        let at = if self.in_list() {
            if !self.r.more(&mut self.first, b']')? {
                return Err(missing(tag));
            }
            self.r.word(choice)?
        } else {
            loop {
                let Some(name) = self.name()? else {
                    return Err(missing(tag));
                };
                if name == tag {
                    break self.value()?.word(choice)?;
                }
                early = false;
                self.skip(true)?;
            }
        };
        if !early {
            self.r.back_to(&begin);
            (self.place, self.first, self.tagged) = (place, first, tagged);
        }
        if let Place::Kept(all, _) = self.place {
            let same = |kept: &&Kept<'_>| !kept.taken.get() && kept.name == tag;
            if all.iter().filter(same).count() > 1 {
                return Err(format!("duplicate field `{tag}`"));
            }
        }
        self.tagged = Some(Box::new(Tagged {
            tag,
            seen: early,
            begin,
            before: self.tagged.take(),
        }));
        self.r.hold(Source::Held);
        Ok(at)
    }

    /// Reads the field that was found last. Stands once for each type and not in every record.
    #[inline(never)]
    pub fn take<T: ReadJson>(&mut self, slot: &mut Option<T>) -> Result<(), String> {
        self.take_with(slot, T::read)
    }

    pub fn take_with<T>(
        &mut self,
        slot: &mut Option<T>,
        read: impl FnOnce(&mut TextReader<'a>) -> Result<T, String>,
    ) -> Result<(), String> {
        if slot.is_some() {
            return Err(self.twice());
        }
        *slot = Some(read(self.value()?)?);
        Ok(())
    }

    #[cold]
    fn twice(&mut self) -> String {
        // serde_json says so in front of the colon
        self.r.at -= usize::from(take(&mut self.colon));
        let name = bare(self.shape.own_names()[self.found]);
        format!("duplicate field `{name}`")
    }

    /// The value of a field without a default.
    #[inline(always)]
    pub fn need<T: ReadJson>(&self, slot: Option<T>, at: usize) -> Result<T, String> {
        let absent = || T::absent().filter(|_| !self.in_list());
        match slot.or_else(absent) {
            Some(value) => Ok(value),
            None => self.gone(at),
        }
    }

    #[cold]
    #[inline(never)]
    fn gone<T: ReadJson>(&self, at: usize) -> Result<T, String> {
        match self.in_list() {
            true => Err(self.lacks(at)),
            false => T::missing(bare(self.shape.own_names()[at])),
        }
    }

    /// The value of a field that has to be written down even if it may be null.
    pub fn need_written<T>(&self, slot: Option<T>, at: usize) -> Result<T, String> {
        slot.ok_or_else(|| self.lacks(at))
    }

    #[cold]
    fn lacks(&self, at: usize) -> String {
        let names = self.shape.own_names();
        if !self.in_list() {
            return missing(bare(names[at]));
        }
        too_short(
            at,
            &format!("{} with {}", self.shape.what, elements(names.len())),
        )
    }
}

pub(super) fn elements(count: usize) -> String {
    format!("{count} element{}", if count == 1 { "" } else { "s" })
}

#[cold]
fn no_list(expected: &str) -> String {
    format!("invalid type: sequence, expected {expected}")
}

#[cold]
fn expected(what: &str, name: &str, known: &[&str]) -> String {
    let mut text = unknown_full(what, name);
    match known {
        [] => text.push_str(&format!(", there are no {what}s")),
        [one] => text.push_str(&format!(", expected `{one}`")),
        [one, other] => text.push_str(&format!(", expected `{one}` or `{other}`")),
        _ => text.push_str(&format!(", expected one of `{}`", known.join("`, `"))),
    }
    text
}

pub fn write_record<T: WriteFields + ?Sized>(value: &T, out: &mut String) {
    let mut record = Record::new(out);
    value.write_fields(&mut record);
    record.end();
}

pub fn read_record<T: ReadJson>(r: &mut TextReader<'_>) -> Result<T, String> {
    r.fields_of(T::SHAPE, T::read_fields)
}

impl<'a> TextReader<'a> {
    /// From here on serde_json reads from what it holds, which knows no places.
    fn hold(&mut self, source: Source) {
        self.source = source;
        if self.say != Say::Nothing {
            self.say = Say::Words;
        }
    }

    /// Hands the fields of the record or list that stands here to `read`.
    pub fn fields_of<T>(
        &mut self,
        shape: &'static Shape,
        read: impl FnOnce(&mut Fields<'_, 'a>) -> Result<T, String>,
    ) -> Result<T, String> {
        let list = !shape.flattens && self.peek() == Some(b'[');
        self.within(shape, list, read)
    }

    /// As [`TextReader::fields_of`], where a list is refused.
    pub fn record_of<T>(
        &mut self,
        shape: &'static Shape,
        read: impl FnOnce(&mut Fields<'_, 'a>) -> Result<T, String>,
    ) -> Result<T, String> {
        if self.peek() == Some(b'[') {
            return Err(self.refuse_open(shape.what));
        }
        self.within(shape, false, read)
    }

    /// Hands the entries of the list that stands here to `read`.
    pub fn tuple<T>(
        &mut self,
        shape: &'static Shape,
        read: impl FnOnce(&mut Fields<'_, 'a>) -> Result<T, String>,
    ) -> Result<T, String> {
        self.within(shape, true, read)
    }

    fn within<T>(
        &mut self,
        shape: &'static Shape,
        list: bool,
        read: impl FnOnce(&mut Fields<'_, 'a>) -> Result<T, String>,
    ) -> Result<T, String> {
        let (start, place) = match list {
            true => (b'[', Place::List),
            false => (b'{', Place::Record),
        };
        let begin = self.at;
        self.open(start, shape.what)?;
        let before = (self.say, self.source);
        let mut fields = Fields::new(self, place, shape);
        let mut value = read(&mut fields);
        let tagged = fields.tagged.take();
        let count = fields.next;
        let wrong = value.as_mut().err().map(take);
        self.leave(wrong, list.then_some(count), begin, before, tagged)?;
        value
    }

    /// What follows on reading a record or a list of `count` values, the same for every type.
    #[inline(never)]
    fn leave(
        &mut self,
        wrong: Option<String>,
        count: Option<usize>,
        begin: usize,
        (say, source): (Say, Source),
        tagged: Option<Box<Tagged<'a>>>,
    ) -> Result<(), String> {
        let end = if count.is_some() { b']' } else { b'}' };
        let done = self.close(wrong.map_or(Ok(()), Err), end, count.unwrap_or_default());
        (self.say, self.source) = (say, source);
        match (done, tagged) {
            (Err(wrong), Some(tagged)) if say != Say::Nothing => {
                let wrong = self.wrong_text(*tagged, end, wrong);
                self.say = say;
                Err(wrong)
            }
            (Ok(()), _) => {
                self.forget(begin);
                Ok(())
            }
            (wrong, _) => wrong,
        }
    }

    /// What is wrong with the text of a tagged record counts for more than what is wrong with its
    /// values. Leaves the reader behind the record.
    #[cold]
    fn wrong_text(&mut self, mut tagged: Tagged<'a>, end: u8, wrong: String) -> String {
        let mut tags = vec![tagged.tag];
        while let Some(before) = tagged.before.take() {
            tags.insert(0, before.tag);
            tagged = *before;
        }
        self.back_to(&tagged.begin);
        let (mut first, mut seen, mut twice) = (true, vec![false; tags.len()], tags.len());
        let mut entry = || {
            if !self.more(&mut first, end)? {
                return Ok(false);
            }
            if end == b'}' {
                let name = self.text()?;
                let tag = tags.iter().position(|tag| *tag == name);
                if let Some(at) = tag.filter(|at| replace(&mut seen[*at], true)) {
                    twice = twice.min(at);
                    if at == 0 {
                        return Err(format!("duplicate field `{name}`"));
                    }
                }
                self.colon()?;
            }
            self.check().map(|()| true)
        };
        let entries = loop {
            match entry() {
                Ok(true) => {}
                Ok(false) => break Ok(()),
                Err(wrong) => break Err(wrong),
            }
        };
        match (self.close(entries, end, 0), tags.get(twice)) {
            (Err(wrong), _) => wrong,
            (Ok(()), Some(tag)) => format!("duplicate field `{tag}`"),
            (Ok(()), None) => wrong,
        }
    }

    /// The name of a variant.
    pub fn word(&mut self, choice: &Choice) -> Result<usize, String> {
        match self.peek() {
            Some(b'"') => {
                let name = self.text()?;
                let at = choice.find(&name);
                at.ok_or_else(|| self.wrong(&expected("variant", &name, choice.names)))
            }
            // inside another tagged record serde_json takes its number too
            Some(b'0'..=b'9') if matches!(self.source, Source::Held | Source::Shared) => {
                let number = self.digits()?;
                let count = choice.count();
                let Ok(at) = number.parse::<u64>() else {
                    return Err(self.misfit(number, "variant identifier"));
                };
                let at = usize::try_from(at).ok().filter(|at| *at < count);
                at.or(choice.other)
                    .ok_or_else(|| self.misfit(number, &format!("variant index 0 <= i < {count}")))
            }
            _ => Err(self.unexpected("variant identifier")),
        }
    }

    /// Takes the name of a variant: which one it is, and where the record of its name and value
    /// begins if there is one.
    pub fn variant(&mut self, choice: &Choice) -> Result<(usize, Option<usize>), String> {
        let placed = self.source == Source::Text;
        let keyed = match self.peek() {
            Some(b'"') => None,
            Some(b'{') if !placed && self.say != Say::Nothing && self.has_more() => {
                return Err(SINGLE.to_owned());
            }
            Some(b'{') => {
                let begin = self.at;
                self.open(b'{', "")?;
                match self.peek() {
                    Some(b'"') => Some(begin),
                    Some(b'}') if !placed => return Err(SINGLE.to_owned()),
                    Some(b'}') => return Err(self.wrong_next("expected value")),
                    Some(_) => return Err(self.wrong_next("key must be a string")),
                    None => return Err(self.wrong_next("EOF while parsing an object")),
                }
            }
            Some(_) if !placed => return Err(self.unexpected("string or map")),
            Some(_) => return Err(self.wrong_next("expected value")),
            None => return Err(self.wrong_next("EOF while parsing a value")),
        };
        let at = self.word(choice)?;
        if keyed.is_some() {
            self.colon()?;
        }
        Ok((at, keyed))
    }

    /// Takes null for a variant that is not named here.
    pub fn bare_variant(&mut self, expected: &str) -> Result<(), String> {
        match self.peek() {
            Some(b'[' | b'{') => Err(self.refuse_open(expected)),
            _ => self.nothing(expected),
        }
    }

    /// Refuses a list or record as serde_json does where it sees only inside that it does not fit.
    #[cold]
    pub(super) fn refuse_open(&mut self, expected: &str) -> String {
        let (start, end, found) = match self.peek() {
            Some(b'[') => (b'[', b']', "sequence"),
            _ => (b'{', b'}', "map"),
        };
        let wrong = format!("invalid type: {found}, expected {expected}");
        match self.open(start, expected) {
            Ok(()) => self.settle(wrong, end),
            Err(wrong) => wrong,
        }
    }

    /// Whether the record that stands here has another entry than the first.
    fn has_more(&mut self) -> bool {
        let (mut ahead, mut count) = (self.clone(), 0);
        let end = ahead.record(|r, _| {
            count += 1;
            r.check()
        });
        self.seen = ahead.seen.take();
        end.is_ok() && count > 1
    }

    /// Takes null. Inside a tagged record serde_json takes an empty one for it too, and for a unit
    /// struct also an empty list.
    pub fn unit(&mut self, expected: &str, list: bool) -> Result<(), String> {
        if self.source == Source::Held {
            for (start, end, fits) in [(b'{', b'}', true), (b'[', b']', list)] {
                if !fits || self.peek() != Some(start) {
                    continue;
                }
                let mut candidate = self.clone();
                candidate.open(start, expected)?;
                if candidate.take(end) {
                    self.at = candidate.at;
                    return Ok(());
                }
            }
        }
        self.nothing(expected)
    }

    /// The value of a variant that has none.
    pub fn unit_variant(&mut self, keyed: Option<usize>) -> Result<(), String> {
        if keyed.is_some() {
            self.unit("unit", false)
        } else {
            Ok(())
        }
    }

    /// The value of a variant with several ones.
    pub fn variant_fields<T>(
        &mut self,
        keyed: Option<usize>,
        tuple: bool,
        shape: &'static Shape,
        read: impl FnOnce(&mut Fields<'_, 'a>) -> Result<T, String>,
    ) -> Result<T, String> {
        let what = match (tuple, shape.flattens) {
            (true, _) => "tuple variant",
            (false, false) => "struct variant",
            (false, true) => "newtype variant",
        };
        needs_value(keyed, what)?;
        let next = self.peek();
        let fits = match next {
            Some(b'[') => tuple || self.source != Source::Tree,
            _ => next == Some(b'{') && !tuple,
        };
        if !fits && self.source != Source::Text && !shape.flattens {
            return Err(self.unexpected(what));
        }
        if tuple && self.source == Source::Tree && self.clone().take_empty_list() {
            return Err(format!("invalid type: null, expected {}", shape.what));
        }
        if tuple {
            self.tuple(shape, read)
        } else {
            self.fields_of(shape, read)
        }
    }

    fn take_empty_list(&mut self) -> bool {
        self.take(b'[') && self.take(b']')
    }

    /// Takes the end of what [`TextReader::variant`] has begun.
    pub fn end_variant(&mut self, keyed: Option<usize>) -> Result<(), String> {
        let Some(begin) = keyed else {
            return Ok(());
        };
        self.room += 1;
        if self.take(b'}') {
            self.forget(begin);
            return Ok(());
        }
        Err(match self.peek() {
            Some(_) if self.source != Source::Text => SINGLE.to_owned(),
            Some(_) => self.wrong("expected value"),
            None => self.wrong("EOF while parsing an object"),
        })
    }

    /// Lets `read` try the value, and stays in place if it cannot.
    pub fn attempt<T>(
        &mut self,
        read: impl FnOnce(&mut TextReader<'a>) -> Result<T, String>,
    ) -> Option<T> {
        let mut candidate = self.clone();
        (candidate.say, candidate.source) = (Say::Nothing, Source::Shared);
        let value = read(&mut candidate).ok();
        self.seen = candidate.seen.take();
        let value = value?;
        let start = replace(&mut self.at, candidate.at);
        self.forget(start);
        Some(value)
    }

    /// Goes past a value that was none of the variants of `choice`.
    #[cold]
    pub fn no_match(&mut self, choice: &str) -> String {
        match self.check() {
            Ok(()) => format!("data did not match any variant of untagged enum {choice}"),
            Err(wrong) => wrong,
        }
    }
}

const SINGLE: &str = "invalid value: map, expected map with a single key";

#[cold]
pub fn missing(name: &str) -> String {
    format!("missing field `{name}`")
}

/// Refuses a variant that stands alone although it has a value.
pub fn needs_value(keyed: Option<usize>, expected: &str) -> Result<(), String> {
    if keyed.is_some() {
        return Ok(());
    }
    Err(format!("invalid type: unit variant, expected {expected}"))
}

/// A choice that stands in a record of its own, beside its name.
pub struct Adjacent {
    pub what: &'static str,
    pub tag: &'static str,
    pub content: &'static str,
    pub choice: Choice,
    /// Refuses other names.
    pub closed: bool,
}

impl<'a> TextReader<'a> {
    /// Hands the variant and its content, if there is one, to `read`.
    pub fn adjacent<T>(
        &mut self,
        of: &'static Adjacent,
        read: impl FnOnce(usize, Option<&mut TextReader<'a>>) -> Result<T, String>,
    ) -> Result<T, String> {
        let list = self.peek() == Some(b'[');
        let (begin, say) = (self.at, self.say);
        self.open(if list { b'[' } else { b'{' }, of.what)?;
        let value = match list {
            true => self.adjacent_list(of, read),
            false => self.adjacent_record(of, read),
        };
        let value = self.close(value, if list { b']' } else { b'}' }, 2);
        self.say = say;
        if value.is_ok() {
            self.forget(begin);
        }
        value
    }

    fn adjacent_list<T>(
        &mut self,
        of: &'static Adjacent,
        read: impl FnOnce(usize, Option<&mut TextReader<'a>>) -> Result<T, String>,
    ) -> Result<T, String> {
        let mut first = true;
        if !self.more(&mut first, b']')? {
            return Err(too_short(0, of.what));
        }
        let at = self.word(&of.choice)?;
        if !self.more(&mut first, b']')? {
            return Err(too_short(1, of.what));
        }
        read(at, Some(self))
    }

    fn adjacent_record<T>(
        &mut self,
        of: &'static Adjacent,
        read: impl FnOnce(usize, Option<&mut TextReader<'a>>) -> Result<T, String>,
    ) -> Result<T, String> {
        let mut first = true;
        let value = match self.tag_or_content(of, &mut first)? {
            None => return Err(missing(of.tag)),
            Some(true) => {
                let at = self.adjacent_tag(of)?;
                match self.tag_or_content(of, &mut first)? {
                    Some(true) => return Err(format!("duplicate field `{}`", of.tag)),
                    Some(false) => {
                        self.colon()?;
                        read(at, Some(self))?
                    }
                    None => return read(at, None),
                }
            }
            Some(false) => {
                self.colon()?;
                let at = self.at;
                self.check()?;
                let mut content = self.clone();
                content.at = at;
                content.hold(Source::Held);
                match self.tag_or_content(of, &mut first)? {
                    Some(true) => read(self.adjacent_tag(of)?, Some(&mut content))?,
                    Some(false) => return Err(format!("duplicate field `{}`", of.content)),
                    None => return Err(missing(of.tag)),
                }
            }
        };
        match self.tag_or_content(of, &mut first)? {
            Some(true) => Err(format!("duplicate field `{}`", of.tag)),
            Some(false) => Err(format!("duplicate field `{}`", of.content)),
            None => Ok(value),
        }
    }

    fn adjacent_tag(&mut self, of: &'static Adjacent) -> Result<usize, String> {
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
    ) -> Result<Option<bool>, String> {
        while self.more(first, b'}')? {
            let name = self.text()?;
            if name == of.tag || name == of.content {
                return Ok(Some(name == of.tag));
            }
            if of.closed {
                return Err(format!(
                    "invalid value: string {name:?}, expected {:?} or {:?}",
                    of.tag, of.content
                ));
            }
            self.colon()?;
            self.skip_field("")?;
        }
        Ok(None)
    }
}
