//! The writing half of the interpreter: one function that writes any [`Ref`].

use super::table::{INDEX, NULLABLE, OPTIONAL};
use super::view::{Ref, Struct};
use crate::text::utf16_len;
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
    /// The hashes of the strings in `ends`, so that a table that grows does not go through the text
    /// again.
    hashes: Vec<u32>,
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
    fn hash(mut text: &[u8]) -> u32 {
        const ODD: u64 = 0x9e37_79b9_7f4a_7c15;
        let mix = |hash: u64, word: u64| {
            let hash = (hash ^ word).wrapping_mul(ODD);
            hash ^ hash >> 32
        };
        let mut hash = 0xcbf2_9ce4_8422_2325;
        while let Some((word, rest)) = word(text) {
            hash = mix(hash, word);
            text = rest;
        }
        // A product carries a difference upwards only, so the slot comes from its upper half.
        (mix(hash, tail(text)).wrapping_mul(ODD) >> 32) as u32
    }

    /// The text of the string `number` of those that end at `ends`.
    fn string(&self, ends: &[usize], number: usize) -> &[u8] {
        let start = number.checked_sub(1).and_then(|before| ends.get(before));
        ends.get(number)
            .and_then(|end| self.text.get(*start.unwrap_or(&0)..*end))
            .unwrap_or_default()
    }

    /// The first slot for a hash that is free or holds the number of the string asked for.
    #[inline(always)]
    fn slot(&self, hash: u32, is: impl Fn(usize) -> bool) -> usize {
        let mask = self.slots.len() - 1;
        let mut at = hash as usize & mask;
        for step in 0.. {
            debug_assert!(step <= mask, "no slot of the table is free");
            match self.slots.get(at) {
                Some(&number) if number != 0 && !is(number as usize - 1) => at = (at + 1) & mask,
                _ => break,
            }
        }
        at
    }

    /// Makes a table with room for as many strings again as there are.
    #[cold]
    #[inline(never)]
    fn grow(&mut self) {
        if self.ends.len() < FEW {
            self.ends = self.few.to_vec();
            let hashes = (0..FEW).map(|number| Block::hash(self.string(&self.ends, number)));
            self.hashes = hashes.collect();
        }
        // The count is any number after an undo, and a mask takes a power of two.
        self.slots = vec![0; (self.count * 4).next_power_of_two()];
        for number in 0..self.hashes.len() {
            // No two of them are equal.
            let at = self.slot(self.hashes[number], |_| false);
            self.slots[at] = number as u32 + 1;
        }
    }

    /// The number of `text` among the strings, or `None` after adding it to them.
    fn known(&mut self, text: &[u8]) -> Option<usize> {
        let count = self.count;
        let end = self.text.len() + text.len();
        if count < FEW {
            let known = (0..count).find(|&number| same(self.string(&self.few, number), text));
            if known.is_some() {
                return known;
            }
            self.few[count] = end;
        } else {
            if count * 2 >= self.slots.len() {
                self.grow();
            }
            let hash = Block::hash(text);
            let at = self.slot(hash, |number| {
                self.hashes.get(number) == Some(&hash)
                    && same(self.string(&self.ends, number), text)
            });
            if self.slots[at] != 0 {
                return Some(self.slots[at] as usize - 1);
            }
            self.slots[at] = count as u32 + 1;
            self.ends.push(end);
            self.hashes.push(hash);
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
        utf16_len(text) as u64 * 2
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
                hashes: Vec::new(),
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
        self.block.hashes.truncate(count);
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

#[cfg(test)]
mod tests {
    use super::{same, Block, Writer};
    use crate::wire::Limits;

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

    /// How many slots past its own all strings of a message together have to look.
    fn detours(texts: impl Iterator<Item = Vec<u8>>) -> (usize, usize) {
        let (limits, mut out) = (Limits::default(), Vec::new());
        let mut block = Writer::new(&limits, &mut out).block;
        let count = texts.filter(|text| block.known(text).is_none()).count();
        let mask = block.slots.len() - 1;
        let detours = block
            .slots
            .iter()
            .enumerate()
            .filter(|(_, number)| **number != 0);
        let detours = detours.map(|(at, number)| {
            let text = block.string(&block.ends, *number as usize - 1);
            at.wrapping_sub(Block::hash(text) as usize) & mask
        });
        (count, detours.sum())
    }

    #[test]
    fn strings_that_are_alike_do_not_share_a_slot() {
        let check = |name: &str, texts: &mut dyn Iterator<Item = Vec<u8>>| {
            let (count, detours) = detours(texts);
            assert!(detours <= count * 2, "{name}: {detours} detours of {count}");
        };
        type Make = fn(u32) -> String;
        let alike: &[(&str, Make)] = &[
            ("short names", |i| format!("w{i}")),
            ("padded", |i| format!("{i:08}")),
            ("colours", |i| format!("#{:06x}", i * 167)),
            ("colours with alpha", |i| format!("{:06x}ff", i * 167)),
            ("blocks", |i| format!("block-{i}")),
            ("equal beginnings", |i| {
                format!("word/document.xml#paragraph-{i}")
            }),
            ("equal endings", |i| {
                format!("{i}-paragraph-of-the-document")
            }),
            ("GUIDs", |i| {
                let x = u128::from(i + 1).wrapping_mul(0x2545_f491_4f6c_dd1d_8a5c_d789_635d_2dff);
                format!(
                    "{{{:08X}-{:04X}-4{:03X}-8{:03X}-{:012X}}}",
                    x as u32,
                    x >> 32 & 0xffff,
                    x >> 48 & 0xfff,
                    x >> 60 & 0xfff,
                    x >> 80
                )
            }),
            ("GUIDs in order", |i| {
                format!("{{{i:08X}-0000-4000-8000-000000000000}}")
            }),
        ];
        for (name, make) in alike {
            check(name, &mut (0..50_000).map(|i| make(i).into_bytes()));
        }
        // Texts that differ in one byte, or in one bit of two bytes, wherever those are.
        for size in 1..=26 {
            for at in 0..size {
                let one = |byte| {
                    let mut text = vec![b'a'; size];
                    text[at] = byte;
                    text
                };
                check("one byte", &mut (0..=255).map(one));
                let two = |bytes: u16| {
                    let mut text = vec![b'a'; size];
                    text[at] = bytes as u8;
                    text[(at + 7) % size] ^= (bytes >> 8) as u8;
                    text
                };
                check("two bytes", &mut (0..1 << 12).map(two));
            }
        }
    }

    /// Strings that are numbers, and what the block must say about them.
    #[derive(Clone, Default)]
    struct Model(Vec<usize>);

    impl Model {
        fn put(&mut self, writer: &mut Writer<'_>, number: usize) {
            let known = self.0.iter().position(|one| *one == number);
            let text = format!("string {number}");
            assert_eq!(writer.block.known(text.as_bytes()), known, "{number}");
            if known.is_none() {
                self.0.push(number);
            }
            let size = writer.block.slots.len();
            assert!(size == 0 || (size.is_power_of_two() && self.0.len() < size));
        }

        /// Puts these strings and takes them back, with other ones put and taken back on the way.
        fn tried(&self, writer: &mut Writer<'_>, numbers: std::ops::Range<usize>, deep: usize) {
            let (mark, mut inside) = (writer.mark(), self.clone());
            for number in numbers.clone() {
                inside.put(writer, number);
                if deep > 0 && number % 3 == 0 {
                    inside.tried(writer, number + 1..numbers.end + 2, deep - 1);
                }
            }
            writer.undo(mark);
        }
    }

    #[test]
    fn strings_are_found_after_any_undo() {
        let limits = Limits::default();
        for count in 0..=130 {
            // All strings at once behind and before undos that take back none, some or many.
            for more in [0, 1, 2, 7, 8, 9, count, 2 * count + 1] {
                let mut out = Vec::new();
                let mut writer = Writer::new(&limits, &mut out);
                let mut model = Model::default();
                model.tried(&mut writer, 0..more, 0);
                (0..count).for_each(|number| model.put(&mut writer, number));
                for _ in 0..3 {
                    model.tried(&mut writer, count / 2..count + more, 0);
                }
                (0..count + more).for_each(|number| model.put(&mut writer, number));
            }
        }
        for count in 0..=40 {
            let mut out = Vec::new();
            let mut writer = Writer::new(&limits, &mut out);
            let mut model = Model::default();
            for number in 0..count {
                // An undo after every string, with undos inside.
                model.put(&mut writer, number);
                model.tried(&mut writer, number..number + 9, 2);
            }
            // Back to nothing.
            writer.undo([0; 3]);
            let mut model = Model::default();
            (0..count)
                .rev()
                .for_each(|number| model.put(&mut writer, number));
        }
    }
}
