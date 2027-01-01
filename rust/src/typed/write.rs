//! The writing half of the interpreter: one function that writes any [`Ref`].

use super::strings::Strings;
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

pub(super) struct Writer<'l> {
    pub(super) out: &'l mut Vec<u8>,
    strings: Strings,
    depth: u32,
    items: u64,
    bytes: u64,
    limits: &'l Limits,
}

impl<'l> Writer<'l> {
    /// Appends a body to `out`.
    pub(super) fn new(limits: &'l Limits, out: &'l mut Vec<u8>) -> Writer<'l> {
        Writer {
            out,
            strings: Strings::new(),
            depth: 0,
            items: limits.max_total_items,
            bytes: 0,
            limits,
        }
    }

    /// Ends the body with the block.
    pub(super) fn finish(&mut self) -> Step {
        let size = u32::try_from(self.strings.text.len()).map_err(|_| ErrorCode::Limit)?;
        self.out.extend_from_slice(&self.strings.text);
        self.out.extend_from_slice(&size.to_le_bytes());
        Ok(())
    }

    /// Where the body stands now, for [`Self::undo`].
    pub(super) fn mark(&self) -> [usize; 3] {
        let [count, text] = self.strings.mark();
        [self.out.len(), count, text]
    }

    /// Takes back what was written since [`Self::mark`].
    pub(super) fn undo(&mut self, [out, count, text]: [usize; 3]) {
        self.out.truncate(out);
        self.strings.undo([count, text]);
    }

    pub(super) fn uvarint(&mut self, mut value: u64) {
        while value > 0x7f {
            self.out.push(value as u8 | 0x80);
            value >>= 7;
        }
        self.out.push(value as u8);
    }

    pub(super) fn signed(&mut self, value: i64) -> Step {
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

    pub(super) fn str(&mut self, text: &str) -> Step {
        self.charge(text.len())?;
        let reference = self.strings.reference(text);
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
    #[inline(always)]
    fn child(&mut self, value: Ref<'_>) -> Step {
        self.depth += 1;
        if self.depth > self.limits.max_depth {
            return Err(ErrorCode::Depth);
        }
        self.value(value)?;
        self.depth -= 1;
        Ok(())
    }

    /// Appends zeros up to this size. They are few, and filling in a length only known here is a
    /// call out of WebAssembly, which takes longer than writing eight bytes that are cut off again.
    fn zeros(&mut self, size: usize) {
        while self.out.len() < size {
            self.out.extend_from_slice(&[0; 8]);
        }
        self.out.truncate(size);
    }

    fn fields(&mut self, value: &dyn Struct) -> Step {
        let table = value.table();
        let present = self.out.len();
        let null = present + table.optional.div_ceil(8);
        self.zeros(null + table.nullable.div_ceil(8));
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
    #[inline(always)]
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
                if self.depth >= self.limits.max_depth {
                    return Err(ErrorCode::Depth);
                }
                // Most fields hold one of these, and need no call to be written.
                match field {
                    Ref::Unsigned(value) if value <= INT_MAX as u64 => self.uvarint(value),
                    Ref::Signed(value) => self.signed(value)?,
                    Ref::Float(value) => self.float(value)?,
                    Ref::Str(text) => self.str(text)?,
                    field => self.child(field)?,
                }
                Ok(State::Value)
            }
        }
    }

    #[inline(always)]
    pub(super) fn flag(&mut self, set: bool, bitmap: usize, bit: usize) {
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
                // Numbers go out as one block where nothing stands against it.
                if self.depth < self.limits.max_depth && items.write_list(self.out) {
                    return Ok(());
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
            Ref::Unfit | Ref::Lost => return Err(ErrorCode::Type),
            Ref::Twice => return Err(ErrorCode::Duplicate),
            Ref::Via(owner, number) => {
                let mut step = Ok(());
                owner.with(number, &mut |value| step = self.value(value));
                step?;
            }
            Ref::Json(value) => self.json(value.item(0))?,
        }
        Ok(())
    }

    /// Writes a value of plan-pooled-v1 §4.4: the byte that says what it is, then the value as a
    /// node of that kind.
    fn json(&mut self, value: Ref<'_>) -> Step {
        let kind = match value {
            Ref::Null => return self.value(value),
            Ref::Bool(value) => {
                self.out.push(1 + u8::from(value));
                return Ok(());
            }
            Ref::Signed(_) => 3,
            Ref::Float(_) => 4,
            Ref::Str(_) => 5,
            Ref::List(_) => 6,
            Ref::Map(_) => 7,
            Ref::Json(value) => return self.json(value.item(0)),
            _ => return Err(ErrorCode::Type),
        };
        self.out.push(kind);
        self.value(value)
    }
}

/// Appends the body of `value` to `out`.
pub(crate) fn write(value: Ref<'_>, limits: &Limits, out: &mut Vec<u8>) -> Step {
    let header = out.len();
    let mut writer = Writer::new(limits, out);
    writer.value(value)?;
    writer.finish()?;
    // `bytes > maxByteAmplification * (body length + 1)`, without a product that could overflow.
    let body = (writer.out.len() - header) as u64;
    if writer.bytes > 0 && (writer.bytes - 1) / (body + 1) >= limits.max_byte_amplification {
        return Err(ErrorCode::Limit);
    }
    Ok(())
}
