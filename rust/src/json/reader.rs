//! Goes through JSON text from its begin to its end.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt;
use std::mem::take;

use super::refusal::{found, Failure, Refused};
use crate::{Error, ErrorCode};

/// At how many levels below each other [`TextReader::check`] notes what it has seen.
pub(super) const NOTE_EVERY: usize = 16;

/// Where `serde_json` has a value from. Once it holds it apart from the text, a few odd spellings of
/// it mean something else.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Source {
    Text,
    /// What was held for one reader alone.
    Held,
    /// What others may read again.
    Shared,
}

/// What a JSON value is. [`TextReader::kind`] gives it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// `null`.
    Null,
    /// `true` or `false`.
    Bool,
    /// A number, whole or not.
    Number,
    /// A text in quotes.
    Text,
    /// A list in `[` and `]`.
    List,
    /// Names and values in `{` and `}`.
    Object,
}

/// Reads JSON text, value by value. A function that an attribute names gets one.
///
/// **Not settled:** the names and the methods of this type may still change until the release that
/// takes this line away.
///
/// A function reads one value and leaves the reader behind it. One that reads none or two gives an
/// error, and so does one that passes over a [`Refused`]: only [`attempt`](Self::attempt) takes a
/// refusal back. [`ReadJson::read_json`](super::ReadJson) of a
/// type reads that type, and the methods here read what has no type:
///
#[cfg_attr(feature = "derive", doc = "```")]
#[cfg_attr(not(feature = "derive"), doc = "```ignore")]
/// use hyperfly_core::json::{from_str, Kind, ReadJson, Refused, TextReader};
///
/// /// A page number, or the word "last".
/// fn page(r: &mut TextReader<'_>) -> Result<Option<u32>, Refused> {
///     match r.kind()? {
///         Kind::Number => u32::read_json(r).map(Some),
///         _ if r.text()? == "last" => Ok(None),
///         _ => Err(r.refuse("neither a number nor the word `last`")),
///     }
/// }
///
/// /// What does not read is none.
/// fn if_it_fits<T: ReadJson>(r: &mut TextReader<'_>) -> Result<Option<T>, Refused> {
///     match r.attempt(T::read_json) {
///         Some(value) => Ok(Some(value)),
///         None => r.skip().map(|()| None),
///     }
/// }
///
/// #[derive(ReadJson, Debug, PartialEq)]
/// struct Link {
///     #[json(deserialize_with = "page")]
///     page: Option<u32>,
///     #[json(default, deserialize_with = "if_it_fits")]
///     color: Option<[u8; 3]>,
/// }
///
/// let link: Link = from_str(r#"{"page": "last", "color": [1, 2]}"#)?;
/// assert_eq!(link, Link { page: None, color: None });
///
/// let error = from_str::<Link>(r#"{"page": "first"}"#).unwrap_err();
/// let words = "$.page: neither a number nor the word `last` at line 1 column 10";
/// assert_eq!(error.message(), words);
/// # Ok::<(), hyperfly_core::Error>(())
/// ```
pub struct TextReader<'a> {
    pub(super) text: &'a str,
    pub(super) at: usize,
    /// How many more lists and objects may open, and one.
    room: usize,
    /// Whether nobody will see why something is refused.
    silent: bool,
    /// Whether something was refused. Whoever passes over that gets no value in the end, unless it
    /// was an attempt.
    refused: bool,
    pub(super) source: Source,
    /// Values that were looked at once, by where they begin.
    notes: BTreeMap<usize, Note>,
    failure: Option<Failure>,
}

enum Note {
    /// Ends there.
    Right(usize),
    Wrong(Box<Failure>),
}

/// A place to go back to.
#[derive(Clone, Copy)]
pub(super) struct Mark {
    pub at: usize,
    room: usize,
    silent: bool,
    source: Source,
}

impl<'a> TextReader<'a> {
    /// Reads `text`, in which lists and objects nest up to `depth` levels.
    pub(super) fn new(text: &'a str, depth: u32) -> Self {
        Self {
            text,
            at: 0,
            room: (depth as usize).saturating_add(1),
            silent: false,
            refused: false,
            source: Source::Text,
            notes: BTreeMap::new(),
            failure: None,
        }
    }

    /// Why the last thing was refused.
    #[cold]
    pub(super) fn into_error(self) -> Error {
        let failure = self.failure.unwrap_or(Failure {
            code: ErrorCode::Type,
            why: Cow::Borrowed("the type refuses the value"),
            at: self.at,
            ended: true,
            field: None,
        });
        failure.into_error(self.text)
    }

    /// What stands here, by how it begins. It stays.
    pub fn kind(&mut self) -> Result<Kind, Refused> {
        Ok(match self.peek() {
            Some(b'n') => Kind::Null,
            Some(b't' | b'f') => Kind::Bool,
            Some(b'-' | b'0'..=b'9') => Kind::Number,
            Some(b'"') => Kind::Text,
            Some(b'[') => Kind::List,
            Some(b'{') => Kind::Object,
            _ => return Err(self.no_value()),
        })
    }

    /// Takes a text, borrowed where nothing in it is escaped.
    pub fn text(&mut self) -> Result<Cow<'a, str>, Refused> {
        match self.peek() {
            Some(b'"') => self.quoted(),
            _ => Err(self.expected("a string")),
        }
    }

    /// Takes a number and gives its digits as they are written. A number with one of `.`, `e` and `E`
    /// is not whole.
    pub fn number(&mut self) -> Result<&'a str, Refused> {
        self.number_for("a number")
    }

    /// Takes a list. `read` takes each of its elements.
    pub fn list(
        &mut self,
        mut read: impl FnMut(&mut Self) -> Result<(), Refused>,
    ) -> Result<(), Refused> {
        self.open(b'[', "a list")?;
        let mut first = true;
        while self.more(&mut first, b']')? {
            let begin = self.at;
            read(self)?;
            self.has_read(begin)?;
        }
        self.shut();
        Ok(())
    }

    /// Takes an object. `read` gets each name in it and takes its value.
    pub fn object(
        &mut self,
        mut read: impl FnMut(&mut Self, &str) -> Result<(), Refused>,
    ) -> Result<(), Refused> {
        self.open(b'{', "an object")?;
        let mut first = true;
        while self.more(&mut first, b'}')? {
            let name = self.quoted()?;
            self.colon()?;
            self.peek();
            let begin = self.at;
            read(self, &name)?;
            self.has_read(begin)?;
        }
        self.shut();
        Ok(())
    }

    /// Lets `read` try what stands here. If it refuses, the reader is where it was, and whatever stands
    /// there can be read as something else.
    pub fn attempt<T>(
        &mut self,
        read: impl FnOnce(&mut TextReader<'a>) -> Result<T, Refused>,
    ) -> Option<T> {
        self.attempt_from(self.source, read)
    }

    /// As [`Self::attempt`], for a variant of an enum without a tag.
    #[doc(hidden)]
    pub fn attempt_variant<T>(
        &mut self,
        read: impl FnOnce(&mut TextReader<'a>) -> Result<T, Refused>,
    ) -> Option<T> {
        self.attempt_from(Source::Shared, read)
    }

    fn attempt_from<T>(
        &mut self,
        source: Source,
        read: impl FnOnce(&mut TextReader<'a>) -> Result<T, Refused>,
    ) -> Option<T> {
        if self.refused {
            return None;
        }
        let mark = self.mark();
        (self.silent, self.source) = (true, source);
        let value = read(self).ok().filter(|_| !self.refused);
        let end = self.at;
        self.back(mark);
        self.refused = false;
        if value.is_some() {
            self.at = end;
            self.forget(mark.at);
        }
        value
    }

    /// Goes past a value of any kind, which has to be JSON throughout and may nest as deep as one that
    /// is read.
    pub fn skip(&mut self) -> Result<(), Refused> {
        let start = self.at;
        self.check()?;
        self.forget(start);
        Ok(())
    }

    /// Refuses the value that was read last, or the one that stands here if it was only looked at.
    /// The error says `why` behind the path of the value.
    #[cold]
    pub fn refuse(&mut self, why: impl fmt::Display) -> Refused {
        self.refuse_at(why, self.at, true)
    }

    #[cold]
    pub(super) fn refuse_at(&mut self, why: impl fmt::Display, at: usize, ended: bool) -> Refused {
        if self.silent {
            return self.silently();
        }
        self.fail_at(ErrorCode::Range, why.to_string(), at, ended, None)
    }

    /// Refuses whatever follows the value, and anything if something was refused already.
    pub(super) fn end(&mut self) -> Result<(), Refused> {
        match self.peek() {
            _ if self.refused => Err(Refused(())),
            None => Ok(()),
            Some(_) => Err(self.broken("the text goes on behind the value")),
        }
    }

    pub(super) fn mark(&self) -> Mark {
        Mark {
            at: self.at,
            room: self.room,
            silent: self.silent,
            source: self.source,
        }
    }

    /// Goes back to `mark`, and keeps what was noted since.
    pub(super) fn back(&mut self, mark: Mark) {
        (self.at, self.room) = (mark.at, mark.room);
        (self.silent, self.source) = (mark.silent, mark.source);
    }

    /// What `read` gives, and nothing where it refuses. The reader has to go back to a mark then.
    pub(super) fn or_nothing<T>(
        &mut self,
        read: impl FnOnce(&mut Self) -> Result<T, Refused>,
    ) -> Option<T> {
        if self.refused {
            return None;
        }
        self.silent = true;
        let value = read(self).ok().filter(|_| !self.refused);
        self.refused = false;
        value
    }

    /// Refuses where nobody will see why.
    fn silently(&mut self) -> Refused {
        self.refused = true;
        Refused(())
    }

    /// The first refusal counts: what comes behind one that was passed over may only follow from it.
    #[cold]
    fn fail_at(
        &mut self,
        code: ErrorCode,
        why: impl Into<Cow<'static, str>>,
        at: usize,
        ended: bool,
        field: Option<&'static str>,
    ) -> Refused {
        if !self.refused {
            self.failure = Some(Failure {
                code,
                why: why.into(),
                at,
                ended,
                field,
            });
        }
        self.silently()
    }

    #[cold]
    pub(super) fn fail(
        &mut self,
        code: ErrorCode,
        why: impl Into<Cow<'static, str>>,
        at: usize,
    ) -> Refused {
        self.fail_at(code, why, at, false, None)
    }

    /// As [`Self::fail`], about the value or name that ends in front of where the reader is.
    #[cold]
    pub(super) fn fail_behind(&mut self, code: ErrorCode, why: &'static str) -> Refused {
        self.fail_at(code, why, self.at, true, None)
    }

    /// The object that begins at `begin` lacks a field.
    #[doc(hidden)]
    #[cold]
    pub fn missing(&mut self, begin: usize, field: &'static str) -> Refused {
        let why = "the field is missing";
        self.fail_at(ErrorCode::Required, why, begin, false, Some(field))
    }

    /// The name or variant that was read last is none of `known`.
    #[cold]
    pub(super) fn unknown<'n>(
        &mut self,
        what: &str,
        known: impl Iterator<Item = &'n str>,
    ) -> Refused {
        if self.silent {
            return self.silently();
        }
        let mut why = String::from(what);
        let mut before = ", only `";
        for name in known {
            why.push_str(before);
            why.push_str(name);
            before = "`, `";
        }
        if before == "`, `" {
            why.push('`');
        }
        self.fail_at(ErrorCode::Unknown, why, self.at, true, None)
    }

    /// The text is no JSON from here on.
    #[cold]
    pub(super) fn broken(&mut self, why: &'static str) -> Refused {
        self.fail(ErrorCode::Syntax, why, self.at)
    }

    #[cold]
    fn broken_at(&mut self, why: &'static str, at: usize) -> Refused {
        self.fail(ErrorCode::Syntax, why, at)
    }

    #[cold]
    fn no_value(&mut self) -> Refused {
        match self.peek() {
            Some(_) => self.broken("expected a value"),
            None => self.broken(UNFINISHED),
        }
    }

    /// Something else than `what` stands here.
    #[cold]
    pub(super) fn expected(&mut self, what: &str) -> Refused {
        if self.silent {
            return self.silently();
        }
        let (next, mark) = (self.peek(), self.mark());
        if !matches!(next, Some(b'[' | b'{')) {
            if let Err(broken) = self.check_all() {
                return broken;
            }
        }
        self.back(mark);
        self.unfit(ErrorCode::Type, what, mark.at)
    }

    /// What stands at `at` is a value, but not `what`.
    #[cold]
    pub(super) fn unfit(&mut self, code: ErrorCode, what: &str, at: usize) -> Refused {
        if self.silent {
            return self.silently();
        }
        let found = found(&self.text[at..]);
        self.fail(code, ["expected ", what, ", found ", &found].concat(), at)
    }

    /// `number`, which was just read, is no `what`.
    #[cold]
    pub(super) fn misfit(&mut self, number: &str, what: &str) -> Refused {
        let code = match number != "-0" && !number.contains(['.', 'e', 'E']) {
            true => ErrorCode::Range,
            false => ErrorCode::Type,
        };
        self.unfit(code, what, self.at - number.len())
    }

    pub(super) fn peek(&mut self) -> Option<u8> {
        let bytes = self.text.as_bytes();
        while let Some(byte) = bytes.get(self.at) {
            if !matches!(byte, b' ' | b'\n' | b'\r' | b'\t') {
                return Some(*byte);
            }
            self.at += 1;
        }
        None
    }

    pub(super) fn take(&mut self, byte: u8) -> bool {
        let found = self.peek() == Some(byte);
        self.at += usize::from(found);
        found
    }

    pub(super) fn colon(&mut self) -> Result<(), Refused> {
        if self.take(b':') {
            return Ok(());
        }
        let next = self.peek();
        Err(self.broken(match next {
            Some(_) => "expected `:`",
            None => UNFINISHED,
        }))
    }

    /// Refuses to begin a value behind another one. There is a comma or a colon between two of them, or
    /// what encloses them begins, and only what reads those goes past them. So a function that reads two
    /// values in the place of one takes nothing that is no JSON.
    #[inline(always)]
    fn begin(&mut self) -> Result<(), Refused> {
        match self.text.as_bytes()[..self.at].last() {
            None | Some(b',' | b':' | b'[' | b'{') => Ok(()),
            _ if self.may_begin() => Ok(()),
            _ => Err(self.broken("a value stands behind another one")),
        }
    }

    #[inline(never)]
    fn may_begin(&self) -> bool {
        let before = self.text[..self.at].trim_end_matches([' ', '\n', '\r', '\t']);
        before.is_empty() || before.ends_with([',', ':', '[', '{'])
    }

    /// Takes `word`, of which the first letter stands here.
    pub(super) fn letters(&mut self, word: &str) -> Result<(), Refused> {
        self.begin()?;
        let rest = &self.text.as_bytes()[self.at..];
        if rest.starts_with(word.as_bytes()) {
            self.at += word.len();
            return Ok(());
        }
        Err(match word.as_bytes().starts_with(rest) {
            true => self.broken_at(UNFINISHED, self.text.len()),
            false => self.broken("expected a value"),
        })
    }

    pub(super) fn open(&mut self, byte: u8, what: &str) -> Result<(), Refused> {
        if self.peek() != Some(byte) {
            return Err(self.expected(what));
        }
        if self.room <= 1 {
            let why = "lists and objects nest too deep";
            return Err(self.fail(ErrorCode::Depth, why, self.at));
        }
        self.begin()?;
        self.room -= 1;
        self.at += 1;
        Ok(())
    }

    /// Whether another entry follows before `end`, which stays.
    pub(super) fn more(&mut self, first: &mut bool, end: u8) -> Result<bool, Refused> {
        let list = end == b']';
        let first = take(first);
        match self.peek() {
            Some(byte) if byte == end => return Ok(false),
            Some(b',') if !first => {
                let comma = self.at;
                self.at += 1;
                match self.peek() {
                    Some(byte) if byte == end => {
                        return Err(self.broken_at("nothing follows the comma", comma))
                    }
                    None => return Err(self.broken(UNFINISHED)),
                    _ => {}
                }
            }
            Some(_) if first => {}
            next => return Err(self.goes_on(next, end)),
        }
        if !list && self.peek() != Some(b'"') {
            return Err(self.broken("expected a name in quotes"));
        }
        Ok(true)
    }

    /// Neither a comma nor `end` stands here.
    #[cold]
    fn goes_on(&mut self, next: Option<u8>, end: u8) -> Refused {
        if next.is_some() && self.may_begin() {
            // a function has left its value where it was
            return self.fail(ErrorCode::Type, "the value was not read", self.at);
        }
        self.broken(match (next, end) {
            (None, _) => UNFINISHED,
            (_, b']') => "expected `,` or `]`",
            _ => "expected `,` or `}`",
        })
    }

    /// Goes past the end that [`Self::more`] has seen.
    fn shut(&mut self) {
        self.at += 1;
        self.room += 1;
    }

    /// Takes `end` behind the last entry of the list or object that begins at `begin`.
    pub(super) fn close(&mut self, end: u8, begin: usize) -> Result<(), Refused> {
        match self.peek() {
            Some(byte) if byte == end => {
                self.shut();
                Ok(())
            }
            next => Err(self.not_closed(next, end, begin)),
        }
    }

    #[cold]
    fn not_closed(&mut self, next: Option<u8>, end: u8, begin: usize) -> Refused {
        let between = self.text[begin + 1..self.at].trim_start();
        if end != b']' || next != Some(b',') && !between.is_empty() {
            return self.goes_on(next, end);
        }
        if between.is_empty() {
            if let Err(broken) = self.check() {
                return broken;
            }
        }
        let why = "the list has too many elements";
        self.fail(ErrorCode::Type, why, begin)
    }

    /// Refuses the work of a function that has left its value where it was, or has passed over a
    /// refusal.
    fn has_read(&mut self, begin: usize) -> Result<(), Refused> {
        if self.at == begin {
            return Err(self.fail(ErrorCode::Type, "the value was not read", begin));
        }
        match self.refused {
            true => Err(Refused(())),
            false => Ok(()),
        }
    }

    /// Takes null, or refuses what is there.
    pub(super) fn nothing(&mut self, expected: &str) -> Result<(), Refused> {
        match self.peek() {
            Some(b'n') => self.letters("null"),
            _ => Err(self.expected(expected)),
        }
    }

    /// Goes past a value that has to be one throughout: its numbers have a place in an `f64`, its text
    /// has no half characters, and it nests no deeper than a value that is read.
    pub(super) fn check(&mut self) -> Result<(), Refused> {
        #[cfg(test)]
        super::counters::CHECKS.with(|checks| checks.set(checks.get() + 1));
        match self.peek() {
            _ if self.refused => Err(Refused(())),
            Some(b'{' | b'[') if self.room % NOTE_EVERY == 0 => self.check_once(),
            _ => self.check_all(),
        }
    }

    /// An enum with its tag behind what it holds is looked at before it is read, and what it holds may
    /// be such an enum again: nothing is looked at once for every level around it, whether it is right
    /// or wrong.
    fn check_once(&mut self) -> Result<(), Refused> {
        let start = self.at;
        match self.notes.get(&start) {
            Some(Note::Right(end)) => {
                self.at = *end;
                return Ok(());
            }
            Some(Note::Wrong(failure)) => {
                self.failure = Some((**failure).clone());
                return Err(self.silently());
            }
            None => {}
        }
        let checked = self.check_all();
        let note = match (&checked, &self.failure) {
            (Err(_), Some(failure)) => Note::Wrong(Box::new(failure.clone())),
            _ => Note::Right(self.at),
        };
        self.notes.insert(start, note);
        #[cfg(test)]
        super::counters::NOTES.with(|notes| notes.set(notes.get().max(self.notes.len())));
        checked
    }

    /// The value from `start` to here was read, and is not read again unless it is held for somebody or
    /// this is an attempt.
    pub(super) fn forget(&mut self, start: usize) {
        if self.source != Source::Text || self.silent {
            return;
        }
        while let Some((&noted, _)) = self.notes.range(start..self.at).next() {
            self.notes.remove(&noted);
        }
    }

    fn check_all(&mut self) -> Result<(), Refused> {
        match self.peek() {
            Some(open @ (b'{' | b'[')) => {
                self.open(open, "")?;
                let (mut first, end) = (true, if open == b'{' { b'}' } else { b']' });
                while self.more(&mut first, end)? {
                    if end == b'}' {
                        self.quoted()?;
                        self.colon()?;
                    }
                    self.check()?;
                }
                self.shut();
                Ok(())
            }
            Some(b'"') => self.quoted().map(drop),
            Some(b'-' | b'0'..=b'9') => {
                let number = self.digits()?;
                self.float(number).map(drop)
            }
            Some(b't') => self.letters("true"),
            Some(b'f') => self.letters("false"),
            Some(b'n') => self.letters("null"),
            _ => Err(self.no_value()),
        }
    }

    /// Goes past the value of a name that the type does not know, as `serde_json` does: numbers may be
    /// too large, text may have half characters, and it may nest as deep as it likes.
    pub(super) fn skip_field(&mut self) -> Result<(), Refused> {
        if self.source != Source::Text {
            return self.check();
        }
        self.peek();
        self.begin()?;
        let (start, mut ends) = (self.at, Vec::new());
        loop {
            match self.peek() {
                Some(open @ (b'{' | b'[')) => {
                    self.at += 1;
                    let end = if open == b'{' { b'}' } else { b']' };
                    if !self.take(end) {
                        ends.push(end);
                        if end == b'}' {
                            self.skip_name()?;
                        }
                        continue;
                    }
                }
                Some(b'"') => self.skip_string()?,
                Some(b'-' | b'0'..=b'9') => drop(self.digits()?),
                _ => self.check_all()?,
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
                    return Err(self.goes_on(next, end));
                }
            }
        }
    }

    fn skip_name(&mut self) -> Result<(), Refused> {
        match self.peek() {
            Some(b'"') => self.skip_string()?,
            Some(_) => return Err(self.broken("expected a name in quotes")),
            None => return Err(self.broken(UNFINISHED)),
        }
        self.colon()
    }

    fn skip_string(&mut self) -> Result<(), Refused> {
        let bytes = self.text.as_bytes();
        let mut at = self.at + 1;
        loop {
            at += plain_bytes(&bytes[at..]);
            match bytes.get(at..) {
                Some([b'"', ..]) => {
                    self.at = at + 1;
                    return Ok(());
                }
                Some([b'\\', b'u', digits @ ..]) if hex(digits).is_some() => at += 6,
                Some([b'\\', b'"' | b'\\' | b'/' | b'b' | b'f' | b'n' | b'r' | b't', ..]) => {
                    at += 2
                }
                _ => return Err(self.broken_string(at)),
            }
        }
    }

    /// The string is no longer one at `at`.
    #[cold]
    fn broken_string(&mut self, at: usize) -> Refused {
        let rest = &self.text.as_bytes()[at..];
        let why = match rest {
            [b'\\', b'u', digits @ ..] if digits.len() >= 4 => match hex(digits) {
                Some(_) => "half of a surrogate pair",
                None => "expected four hex digits behind `\\u`",
            },
            [b'\\', other, ..] if *other != b'u' => "no such escape",
            [0..=0x1f, ..] => "a control character in a string is not escaped",
            _ => return self.broken_at(UNFINISHED, self.text.len()),
        };
        self.broken_at(why, at)
    }

    /// The text of which the first quote stands here.
    pub(super) fn quoted(&mut self) -> Result<Cow<'a, str>, Refused> {
        self.begin()?;
        let text: &'a str = self.text;
        let (mut out, mut at) = (Cow::Borrowed(""), self.at + 1);
        loop {
            let rest = &text[at..];
            let plain = plain_bytes(rest.as_bytes());
            if out.is_empty() {
                out = Cow::Borrowed(&rest[..plain]);
            } else {
                out.to_mut().push_str(&rest[..plain]);
            }
            at += plain;
            match rest.as_bytes()[plain..] {
                [b'"', ..] => {
                    self.at = at + 1;
                    return Ok(out);
                }
                [b'\\', ref escape @ ..] => match escaped(escape) {
                    Some((character, len)) => {
                        out.to_mut().push(character);
                        at += 1 + len;
                    }
                    None => return Err(self.broken_string(at)),
                },
                _ => return Err(self.broken_string(at)),
            }
        }
    }

    /// The number that stands here, in the spelling JSON allows.
    pub(super) fn number_for(&mut self, what: &str) -> Result<&'a str, Refused> {
        match self.peek() {
            Some(b'-' | b'0'..=b'9') => self.digits(),
            _ => Err(self.expected(what)),
        }
    }

    /// The number of which the sign or first digit stands here.
    pub(super) fn digits(&mut self) -> Result<&'a str, Refused> {
        self.begin()?;
        let text: &'a str = self.text;
        let bytes = text.as_bytes();
        let run = |mut at: usize| {
            while bytes.get(at).is_some_and(u8::is_ascii_digit) {
                at += 1;
            }
            at
        };
        let start = self.at + usize::from(bytes[self.at] == b'-');
        let mut end = run(start);
        if end == start {
            return Err(self.no_digit(end));
        }
        if bytes[start] == b'0' && end > start + 1 {
            return Err(self.broken_at("a number does not begin with 0", start));
        }
        if bytes.get(end) == Some(&b'.') {
            let places = run(end + 1);
            if places == end + 1 {
                return Err(self.no_digit(places));
            }
            end = places;
        }
        if matches!(bytes.get(end), Some(b'e' | b'E')) {
            let sign = matches!(bytes.get(end + 1), Some(b'+' | b'-'));
            let begin = end + 1 + usize::from(sign);
            end = run(begin);
            if end == begin {
                return Err(self.no_digit(end));
            }
        }
        let number = &text[self.at..end];
        self.at = end;
        Ok(number)
    }

    #[cold]
    fn no_digit(&mut self, at: usize) -> Refused {
        match at < self.text.len() {
            true => self.broken_at("expected a digit", at),
            false => self.broken_at(UNFINISHED, at),
        }
    }

    /// Takes a number of at most 18 digits without a fraction, if one stands here.
    pub(super) fn small(&mut self) -> Option<i64> {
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
        if self.begin().is_err() {
            return None;
        }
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
    pub(super) fn quotient(&mut self) -> Option<f64> {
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

    /// The value of `number`, which was just read.
    pub(super) fn float(&mut self, number: &str) -> Result<f64, Refused> {
        let value = number.parse::<f64>().ok();
        let value = value.filter(|number| number.is_finite());
        value.ok_or_else(|| self.too_large(number))
    }

    #[cold]
    pub(super) fn too_large(&mut self, number: &str) -> Refused {
        let why = "the number is too large";
        self.fail(ErrorCode::Range, why, self.at - number.len())
    }
}

const TENS: [f64; 19] = [
    1e0, 1e1, 1e2, 1e3, 1e4, 1e5, 1e6, 1e7, 1e8, 1e9, 1e10, 1e11, 1e12, 1e13, 1e14, 1e15, 1e16,
    1e17, 1e18,
];

const UNFINISHED: &str = "the text ends too early";

/// Whether `serde_json` reads `number` as an integer. It reads "-0" as a number with a fraction.
pub(super) fn whole(number: &str) -> bool {
    number.parse::<u64>().is_ok() || number.parse::<i64>().is_ok_and(|number| number < 0)
}

/// How many bytes stand before the next quote, backslash or control character.
pub(super) fn plain_bytes(bytes: &[u8]) -> usize {
    const ONES: u64 = u64::MAX / 255;
    let mut at = 0;
    while let Some(eight) = bytes.get(at..).and_then(|rest| rest.first_chunk()) {
        let eight = u64::from_le_bytes(*eight);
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

/// The number that the first four bytes say in hex.
fn hex(digits: &[u8]) -> Option<u32> {
    digits
        .first_chunk::<4>()?
        .iter()
        .try_fold(0, |value, digit| {
            let digit = char::from(*digit).to_digit(16)?;
            Some(value * 16 + digit)
        })
}

/// The character that stands behind a backslash, and how many bytes spell it.
fn escaped(text: &[u8]) -> Option<(char, usize)> {
    Some(match *text.first()? {
        byte @ (b'"' | b'\\' | b'/') => (char::from(byte), 1),
        b'b' => ('\u{8}', 1),
        b'f' => ('\u{c}', 1),
        b'n' => ('\n', 1),
        b'r' => ('\r', 1),
        b't' => ('\t', 1),
        b'u' => match hex(&text[1..])? {
            first @ 0xd800..=0xdbff => {
                let second = hex(text[5..].strip_prefix(b"\\u")?)?;
                let low = second.checked_sub(0xdc00).filter(|low| *low < 0x400)?;
                let both = 0x10000 + ((first - 0xd800) << 10) + low;
                (char::from_u32(both)?, 11)
            }
            // the other half alone is no character
            alone => (char::from_u32(alone)?, 5),
        },
        _ => return None,
    })
}

/// What a function reads that is no type.
#[cfg(test)]
#[allow(dead_code)] // the tests need the derives as well
pub(super) fn read_whole<T>(
    text: &str,
    read: impl FnOnce(&mut TextReader<'_>) -> Result<T, Refused>,
) -> crate::Result<T> {
    let mut r = TextReader::new(text, super::DEPTH);
    let value = read(&mut r).and_then(|value| r.end().map(|()| value));
    value.map_err(|_| r.into_error())
}
