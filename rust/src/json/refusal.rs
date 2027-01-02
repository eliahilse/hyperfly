//! Why a text was refused, and where.

use std::borrow::Cow;
use std::ops::Range;

use crate::{Error, ErrorCode};

/// Says that a value was refused. The [`TextReader`](super::TextReader) keeps the reason, so this
/// takes no room in the results of the functions that read.
///
/// [`TextReader::refuse`](super::TextReader::refuse) makes one. A function that gets one from a reader
/// hands it on, with `?`. Outside of such functions there is no use for it: [`from_str`](super::from_str)
/// gives an [`Error`].
#[derive(Debug)]
pub struct Refused(pub(super) ());

/// Why a value was refused.
#[derive(Clone)]
pub(super) struct Failure {
    pub code: ErrorCode,
    pub why: Cow<'static, str>,
    /// The byte where the wrong thing begins.
    pub at: usize,
    /// Whether it is instead what ends in front of `at`, if nothing was begun behind it.
    pub ended: bool,
    /// The field below `at` that is missing.
    pub field: Option<&'static str>,
}

impl Failure {
    /// The error, which says the path of the value and its place in `text`.
    #[cold]
    pub fn into_error(self, text: &str) -> Error {
        let (mut message, start) = find(text, self.at, self.ended);
        if let Some(field) = self.field {
            step(&mut message, field);
        }
        let before = &text.as_bytes()[..start];
        let line = 1 + before.iter().filter(|byte| **byte == b'\n').count();
        let begin = before.iter().rposition(|byte| *byte == b'\n');
        // bytes that go on with a character do not count
        let letters = before[begin.map_or(0, |end| end + 1)..].iter();
        let column = 1 + letters.filter(|byte| **byte & 0xc0 != 0x80).count();
        message.push_str(": ");
        message.push_str(&self.why);
        message.push_str(" at line ");
        message.push_str(itoa::Buffer::new().format(line));
        message.push_str(" column ");
        message.push_str(itoa::Buffer::new().format(column));
        Error::new(self.code, message)
    }
}

/// A list or object that is open.
struct Open {
    start: usize,
    /// Which entry of a list it is at, and nothing for an object.
    index: Option<usize>,
    /// The name it is at, in quotes, and empty where there is none yet.
    name: Range<usize>,
}

/// The path to what stands at `at`, and where that begins. Everything in front of it was read, so it
/// is JSON.
fn find(text: &str, at: usize, ended: bool) -> (String, usize) {
    let bytes = text.as_bytes();
    let end = at.min(bytes.len());
    let (mut all, mut at) = (Vec::<Open>::new(), 0);
    // where the value or name begins that has ended last
    let mut last = None;
    while at < end {
        let start = at;
        at += 1;
        match bytes[start] {
            b' ' | b'\n' | b'\r' | b'\t' => {}
            b':' => last = None,
            b',' => {
                last = None;
                if let Some(open) = all.last_mut() {
                    open.index = open.index.map(|index| index + 1);
                    open.name = 0..0;
                }
            }
            byte @ (b'[' | b'{') => {
                last = None;
                all.push(Open {
                    start,
                    index: (byte == b'[').then_some(0),
                    name: 0..0,
                });
            }
            b']' | b'}' => last = all.pop().map(|open| open.start),
            b'"' => {
                while at < end && bytes[at] != b'"' {
                    at += if bytes[at] == b'\\' { 2 } else { 1 };
                }
                if at >= end {
                    break;
                }
                at += 1;
                last = Some(start);
                match all.last_mut() {
                    Some(open) if open.index.is_none() && open.name.is_empty() => {
                        open.name = start..at;
                    }
                    _ => {}
                }
            }
            _ => {
                let ends = |byte: &u8| b" \n\r\t,:[]{}\"".contains(byte);
                while at < end && !ends(&bytes[at]) {
                    at += 1;
                }
                last = Some(start);
            }
        }
    }
    let mut path = String::from("$");
    for open in &all {
        match open.index {
            Some(index) => {
                path.push('[');
                path.push_str(itoa::Buffer::new().format(index));
                path.push(']');
            }
            None if open.name.is_empty() => {}
            None => step(&mut path, &text[open.name.start + 1..open.name.end - 1]),
        }
    }
    let space = |byte: &&u8| matches!(byte, b' ' | b'\n' | b'\r' | b'\t');
    let next = end + bytes[end..].iter().take_while(space).count();
    (path, last.filter(|_| ended).unwrap_or(next))
}

/// Adds the field `name`, as it stands between its quotes.
fn step(path: &mut String, name: &str) {
    let plain = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_';
    let digit = name.as_bytes().first().is_none_or(u8::is_ascii_digit);
    if !digit && name.bytes().all(plain) {
        path.push('.');
        path.push_str(name);
    } else {
        path.push_str("[\"");
        path.push_str(name);
        path.push_str("\"]");
    }
}

/// What begins in front of `text`, as a refusal says it: the text itself, cut where it is long.
pub(super) fn found(text: &str) -> Cow<'_, str> {
    const LONG: usize = 60;
    let bytes = text.as_bytes();
    let end = match bytes.first() {
        Some(b'[') => return Cow::Borrowed("a list"),
        Some(b'{') => return Cow::Borrowed("an object"),
        Some(b'"') => {
            let mut at = 1;
            while at < bytes.len().min(LONG) && bytes[at] != b'"' {
                at += if bytes[at] == b'\\' { 2 } else { 1 };
            }
            at + 1
        }
        _ => {
            let part = |byte: &&u8| byte.is_ascii_alphanumeric() || b"+-.".contains(byte);
            bytes.iter().take(LONG + 1).take_while(part).count()
        }
    };
    if end <= LONG {
        return Cow::Borrowed(text.get(..end).unwrap_or(text));
    }
    let cut = (0..=LONG).rev().find(|at| text.is_char_boundary(*at));
    Cow::Owned([&text[..cut.unwrap_or(0)], "…"].concat())
}
