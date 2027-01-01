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

/// How many strings are compared one by one before a table pays for itself.
const FEW: usize = 8;

/// The strings of a body: their text, one after the other, and where each one ends in it. A
/// message with few strings needs one allocation here, for the text.
struct Block {
    text: Vec<u8>,
    count: usize,
    /// The ends of the first strings; all ends are in `ends` once there are more.
    few: [usize; FEW],
    ends: Vec<usize>,
    /// An open-addressed table of string numbers plus one, a power of two in size.
    slots: Vec<u32>,
}

/// The eight bytes at the front of a text, as a number, and the text behind them.
#[inline(always)]
fn word(text: &[u8]) -> Option<(u64, &[u8])> {
    let (word, rest) = text.split_first_chunk()?;
    Some((u64::from_le_bytes(*word), rest))
}

/// The bytes of a text of less than eight, as a number that no other text of its length has.
#[inline(always)]
fn tail(text: &[u8]) -> u64 {
    match (text.first_chunk(), text.last_chunk()) {
        (Some(first), Some(last)) => {
            u64::from(u32::from_le_bytes(*first)) << 32 | u64::from(u32::from_le_bytes(*last))
        }
        _ => text
            .iter()
            .fold(0, |word, byte| word << 8 | u64::from(*byte)),
    }
}

/// Whether two texts are equal. Most strings are a few words long, for which comparing those costs
/// less than a call: the `memcmp` of WebAssembly goes byte by byte.
#[inline(always)]
fn same(mut a: &[u8], mut b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    while let (Some((left, a_rest)), Some((right, b_rest))) = (word(a), word(b)) {
        if left != right {
            return false;
        }
        (a, b) = (a_rest, b_rest);
    }
    tail(a) == tail(b)
}

impl Block {
    fn hash(mut text: &[u8]) -> usize {
        let mix = |hash: u64, word: u64| {
            let hash = (hash ^ word).wrapping_mul(0x9e37_79b9_7f4a_7c15);
            hash ^ hash >> 32
        };
        let mut hash = 0xcbf2_9ce4_8422_2325;
        while let Some((word, rest)) = word(text) {
            hash = mix(hash, word);
            text = rest;
        }
        mix(hash, tail(text)) as usize
    }

    /// The text of the string `number` of those that end at `ends`.
    fn string(&self, ends: &[usize], number: usize) -> &[u8] {
        let start = number.checked_sub(1).and_then(|before| ends.get(before));
        ends.get(number)
            .and_then(|end| self.text.get(*start.unwrap_or(&0)..*end))
            .unwrap_or_default()
    }

    /// The slot that holds `text`, or the free one where it belongs.
    fn slot(&self, text: &[u8]) -> usize {
        let mask = self.slots.len() - 1;
        let mut at = Block::hash(text) & mask;
        loop {
            match self.slots.get(at) {
                Some(&number)
                    if number != 0 && !same(self.string(&self.ends, number as usize - 1), text) =>
                {
                    at = (at + 1) & mask;
                }
                _ => return at,
            }
        }
    }

    /// The number of `text` among the strings, or `None` after adding it to them.
    fn known(&mut self, text: &[u8]) -> Option<usize> {
        let count = self.count;
        if count < FEW {
            let known = (0..count).find(|&number| same(self.string(&self.few, number), text));
            if known.is_some() {
                return known;
            }
            self.few[count] = self.text.len() + text.len();
        } else {
            if count == FEW {
                self.ends = self.few.to_vec();
            }
            if count * 2 >= self.slots.len() {
                self.slots = vec![0; count * 4];
                for number in 0..count {
                    let at = self.slot(self.string(&self.ends, number));
                    self.slots[at] = number as u32 + 1;
                }
            }
            let at = self.slot(text);
            if self.slots[at] != 0 {
                return Some(self.slots[at] as usize - 1);
            }
            self.slots[at] = count as u32 + 1;
            self.ends.push(self.text.len() + text.len());
        }
        self.count += 1;
        self.text.extend_from_slice(text);
        None
    }

    /// The reference to `text`, which joins the block when it is new.
    fn reference(&mut self, text: &str) -> u64 {
        if let Some(number) = self.known(text.as_bytes()) {
            return number as u64 * 2 + 1;
        }
        // One unit per scalar value, two above U+FFFF, counted at the bytes that begin one.
        let units = text
            .bytes()
            .map(|byte| u64::from(byte & 0xc0 != 0x80) + u64::from(byte >= 0xf0))
            .sum::<u64>();
        units * 2
    }
}

pub(super) struct Writer<'l> {
    pub(super) out: &'l mut Vec<u8>,
    block: Block,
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
            block: Block {
                text: Vec::new(),
                count: 0,
                few: [0; FEW],
                ends: Vec::new(),
                slots: Vec::new(),
            },
            depth: 0,
            items: limits.max_total_items,
            bytes: 0,
            limits,
        }
    }

    /// Ends the body with the block.
    pub(super) fn finish(&mut self) -> Step {
        let size = u32::try_from(self.block.text.len()).map_err(|_| ErrorCode::Limit)?;
        self.out.extend_from_slice(&self.block.text);
        self.out.extend_from_slice(&size.to_le_bytes());
        Ok(())
    }

    /// Where the body stands now, for [`Self::undo`].
    pub(super) fn mark(&self) -> [usize; 3] {
        [self.out.len(), self.block.count, self.block.text.len()]
    }

    /// Takes back what was written since [`Self::mark`].
    pub(super) fn undo(&mut self, [out, count, text]: [usize; 3]) {
        self.out.truncate(out);
        self.block.count = count;
        self.block.text.truncate(text);
        self.block.ends.truncate(count);
        // The next string that looks for its slot fills the table again.
        self.block.slots.clear();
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

#[cfg(test)]
mod tests {
    use super::{same, Block};

    #[test]
    fn texts_are_compared_to_the_last_byte() {
        let text: Vec<u8> = (0..40).collect();
        for size in 0..=32 {
            for start in 0..8 {
                let one = &text[start..start + size];
                let mut two = one.to_vec();
                assert!(same(one, &two));
                assert_eq!(Block::hash(one), Block::hash(&two));
                assert!(!same(one, &text[start..=start + size]));
                for at in 0..size {
                    two[at] ^= 0x80;
                    assert!(!same(one, &two), "{at} of {size}");
                    two[at] ^= 0x80;
                }
            }
        }
    }
}
