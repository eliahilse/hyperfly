//! The writing half of the interpreter: one function that writes any [`Ref`].

use super::table::{INDEX, NULLABLE, OPTIONAL};
use super::view::{Ref, Struct};
use crate::wire::{ErrorCode, Limits, INT_MAX, INT_MIN};

type Step = std::result::Result<(), ErrorCode>;

/// What a struct field turned out to be.
enum State {
    Absent,
    Null,
    Value,
}

/// The strings of a body: their text, one after the other, and where each one stands in it.
#[derive(Default)]
struct Block {
    text: Vec<u8>,
    strings: Vec<(usize, usize)>,
    /// An open-addressed table of string numbers plus one, a power of two in size.
    slots: Vec<u32>,
}

impl Block {
    fn hash(text: &[u8]) -> usize {
        let mut hash = 0xcbf2_9ce4_8422_2325u64;
        for chunk in text.chunks(8) {
            let mut word = [0; 8];
            for (to, from) in word.iter_mut().zip(chunk) {
                *to = *from;
            }
            hash = (hash ^ u64::from_le_bytes(word)).wrapping_mul(0x9e37_79b9_7f4a_7c15);
            hash ^= hash >> 32;
        }
        hash as usize
    }

    fn string(&self, number: usize) -> &[u8] {
        self.strings
            .get(number)
            .and_then(|&(start, end)| self.text.get(start..end))
            .unwrap_or_default()
    }

    /// The slot that holds `text`, or the free one where it belongs.
    fn slot(&self, text: &[u8]) -> usize {
        let mask = self.slots.len() - 1;
        let mut at = Block::hash(text) & mask;
        loop {
            match self.slots.get(at) {
                Some(&number) if number != 0 && self.string(number as usize - 1) != text => {
                    at = (at + 1) & mask;
                }
                _ => return at,
            }
        }
    }

    /// The number of `text` among the strings, or `None` after adding it to the table.
    fn known(&mut self, text: &[u8]) -> Option<usize> {
        let count = self.strings.len();
        // A small message is done before a table would pay for itself.
        if count < 8 {
            return (0..count).find(|&number| self.string(number) == text);
        }
        if count * 2 >= self.slots.len() {
            self.slots = vec![0; (self.slots.len() * 2).max(64)];
            for number in 0..count {
                let at = self.slot(self.string(number));
                self.slots[at] = number as u32 + 1;
            }
        }
        let at = self.slot(text);
        if self.slots[at] != 0 {
            return Some(self.slots[at] as usize - 1);
        }
        self.slots[at] = count as u32 + 1;
        None
    }

    /// The reference to `text`, which joins the block when it is new.
    fn reference(&mut self, text: &str) -> u64 {
        if let Some(number) = self.known(text.as_bytes()) {
            return number as u64 * 2 + 1;
        }
        let start = self.text.len();
        self.text.extend_from_slice(text.as_bytes());
        self.strings.push((start, self.text.len()));
        // One unit per scalar value, two above U+FFFF, counted at the bytes that begin one.
        let units = text
            .bytes()
            .map(|byte| u64::from(byte & 0xc0 != 0x80) + u64::from(byte >= 0xf0))
            .sum::<u64>();
        units * 2
    }
}

struct Writer<'l> {
    out: Vec<u8>,
    block: Block,
    depth: u32,
    items: u64,
    bytes: u64,
    limits: &'l Limits,
}

impl Writer<'_> {
    fn uvarint(&mut self, mut value: u64) {
        while value > 0x7f {
            self.out.push(value as u8 | 0x80);
            value >>= 7;
        }
        self.out.push(value as u8);
    }

    fn signed(&mut self, value: i64) -> Step {
        if !(INT_MIN..=INT_MAX).contains(&value) {
            return Err(ErrorCode::Type);
        }
        self.uvarint((value << 1 ^ value >> 63) as u64);
        Ok(())
    }

    fn float(&mut self, value: f64) -> Step {
        if !value.is_finite() {
            return Err(ErrorCode::Float);
        }
        // Adding zero turns negative zero into zero and leaves every other number alone.
        self.out.extend_from_slice(&(value + 0.0).to_le_bytes());
        Ok(())
    }

    fn charge(&mut self, size: usize) -> Step {
        let size = size as u64;
        if size > self.limits.max_byte_length || size > self.limits.max_total_bytes - self.bytes {
            return Err(ErrorCode::Limit);
        }
        self.bytes += size;
        Ok(())
    }

    fn str(&mut self, text: &str) -> Step {
        self.charge(text.len())?;
        let reference = self.block.reference(text);
        self.uvarint(reference);
        Ok(())
    }

    /// Checks and charges the count of an array or map.
    fn count(&mut self, count: usize) -> Step {
        let count = count as u64;
        if count > self.limits.max_items || count > self.items {
            return Err(ErrorCode::Limit);
        }
        self.items -= count;
        Ok(())
    }

    /// Writes a node that stands inside another.
    fn child(&mut self, value: Ref<'_>) -> Step {
        self.depth += 1;
        if self.depth > self.limits.max_depth {
            return Err(ErrorCode::Depth);
        }
        self.value(value)?;
        self.depth -= 1;
        Ok(())
    }

    fn fields(&mut self, value: &dyn Struct) -> Step {
        let table = value.table();
        let present = self.out.len();
        let null = present + table.optional.div_ceil(8);
        self.out.resize(null + table.nullable.div_ceil(8), 0);
        let (mut optional, mut nullable) = (0, 0);
        for &entry in table.entries {
            let field = value.at(usize::from(entry & INDEX));
            match self.field(entry, field)? {
                State::Value => self.flag(entry & OPTIONAL != 0, present, optional),
                State::Null => {
                    self.flag(entry & OPTIONAL != 0, present, optional);
                    self.flag(true, null, nullable);
                }
                State::Absent => {}
            }
            optional += usize::from(entry & OPTIONAL != 0);
            nullable += usize::from(entry & NULLABLE != 0);
        }
        Ok(())
    }

    /// Writes the value of a field, if it has one.
    fn field(&mut self, entry: u16, field: Ref<'_>) -> Result<State, ErrorCode> {
        match field {
            Ref::Absent => Ok(State::Absent),
            Ref::Null if entry & NULLABLE != 0 => Ok(State::Null),
            // Where a field that is left out reads as null, the schema has no null for it.
            Ref::Null if entry & OPTIONAL != 0 => Ok(State::Absent),
            Ref::Null => Err(ErrorCode::Type),
            Ref::Via(owner, number) => {
                let mut state = Ok(State::Absent);
                owner.with(number, &mut |field| state = self.field(entry, field));
                state
            }
            field => {
                self.child(field)?;
                Ok(State::Value)
            }
        }
    }

    fn flag(&mut self, set: bool, bitmap: usize, bit: usize) {
        if let Some(byte) = self.out.get_mut(bitmap + (bit >> 3)) {
            *byte |= u8::from(set) << (bit & 7);
        }
    }

    fn value(&mut self, value: Ref<'_>) -> Step {
        match value {
            // Only a struct has absent fields, and it writes them itself.
            Ref::Absent => return Err(ErrorCode::Required),
            Ref::Null => self.out.push(0),
            Ref::Bool(value) => self.out.push(value.into()),
            Ref::Unsigned(value) if value > INT_MAX as u64 => return Err(ErrorCode::Type),
            Ref::Unsigned(value) => self.uvarint(value),
            Ref::Signed(value) => self.signed(value)?,
            Ref::Float(value) => self.float(value)?,
            Ref::Str(text) => self.str(text)?,
            Ref::Bytes(bytes) => {
                self.charge(bytes.len())?;
                self.uvarint(bytes.len() as u64);
                self.out.extend_from_slice(bytes);
            }
            Ref::Member(index) => self.uvarint(index.into()),
            Ref::Some(value) => {
                self.out.push(1);
                self.child(value.item(0))?;
            }
            Ref::List(items) | Ref::Fixed(items) => {
                let count = items.count();
                self.count(count)?;
                if let Ref::List(_) = value {
                    self.uvarint(count as u64);
                }
                for index in 0..count {
                    self.child(items.item(index))?;
                }
            }
            Ref::Struct(value) => self.fields(value)?,
            Ref::Union(index, value) => {
                self.uvarint(index.into());
                self.fields(value)?;
            }
            Ref::OneOf(index, value) => {
                self.uvarint(index.into());
                self.value(value.item(0))?;
            }
            Ref::Map(entries) => {
                self.count(entries.count())?;
                self.uvarint(entries.count() as u64);
                let mut step = Ok(());
                entries.each(&mut |key, value| {
                    step = self.str(key).and_then(|()| self.child(value));
                    step.is_ok()
                });
                step?;
            }
            Ref::Unfit => return Err(ErrorCode::Type),
            Ref::Via(owner, number) => {
                let mut step = Ok(());
                owner.with(number, &mut |value| step = self.value(value));
                step?;
            }
            #[cfg(feature = "serde_json")]
            Ref::Json(value) => self.json(value)?,
        }
        Ok(())
    }

    #[cfg(feature = "serde_json")]
    fn json(&mut self, value: &serde_json::Value) -> Step {
        use serde_json::Value;
        match value {
            Value::Null => self.out.push(0),
            Value::Bool(value) => self.out.push(1 + u8::from(*value)),
            Value::Number(number) => match super::json::integer(number)? {
                Some(value) => {
                    self.out.push(3);
                    self.signed(value)?;
                }
                None => {
                    self.out.push(4);
                    self.float(number.as_f64().ok_or(ErrorCode::Type)?)?;
                }
            },
            Value::String(text) => {
                self.out.push(5);
                self.str(text)?;
            }
            Value::Array(items) => {
                self.out.push(6);
                self.count(items.len())?;
                self.uvarint(items.len() as u64);
                for item in items {
                    self.child(Ref::Json(item))?;
                }
            }
            Value::Object(entries) => {
                self.out.push(7);
                self.count(entries.len())?;
                self.uvarint(entries.len() as u64);
                for (key, value) in entries {
                    self.str(key)?;
                    self.child(Ref::Json(value))?;
                }
            }
        }
        Ok(())
    }
}

/// Appends the body of `value` to `out`.
pub(crate) fn write(value: Ref<'_>, limits: &Limits, mut out: Vec<u8>) -> Result<Vec<u8>, ErrorCode> {
    let header = out.len();
    // Most answers of a program are small; one allocation holds them.
    out.reserve(128);
    let mut writer = Writer {
        out,
        block: Block::default(),
        depth: 0,
        items: limits.max_total_items,
        bytes: 0,
        limits,
    };
    writer.value(value)?;
    let Writer {
        mut out,
        block,
        bytes,
        ..
    } = writer;
    let size = u32::try_from(block.text.len()).map_err(|_| ErrorCode::Limit)?;
    out.extend_from_slice(&block.text);
    out.extend_from_slice(&size.to_le_bytes());
    if bytes > limits.byte_budget(out.len() - header) {
        return Err(ErrorCode::Limit);
    }
    Ok(out)
}
