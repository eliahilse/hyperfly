//! Writes what is not one value.
#![allow(missing_docs)] // what the derives call is hidden

use super::reader::plain_bytes;
use super::types::WriteName;
use super::WriteJson;

/// Writes the fields of one object.
pub struct Record<'a> {
    out: &'a mut String,
    empty: bool,
}

impl<'a> Record<'a> {
    pub fn new(out: &'a mut String) -> Self {
        out.push('{');
        Self { out, empty: true }
    }

    pub(super) fn entry<K: WriteName, V: WriteJson>(&mut self, name: &K, value: &V) {
        if !std::mem::take(&mut self.empty) {
            self.out.push(',');
        }
        name.write_name(self.out);
        self.out.push(':');
        value.write_json(self.out);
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

pub(super) fn write_entries<E>(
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

pub(super) fn write_list<T: WriteJson>(values: impl IntoIterator<Item = T>, out: &mut String) {
    write_entries(['[', ']'], values, |value, out| value.write_json(out), out);
}

pub(super) fn write_str(text: &str, out: &mut String) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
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
            _ => {
                out.push_str("\\u00");
                out.push(char::from(HEX[usize::from(byte >> 4)]));
                out.push(char::from(HEX[usize::from(byte & 15)]));
            }
        }
        rest = &rest[plain + 1..];
    }
    out.push('"');
}
