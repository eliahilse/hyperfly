//! The reading half of the interpreter: everything the generated accessors share.
//!
//! The first failure sticks. It empties the input, so every later read returns at once with a
//! blank value and every loop ends; the codec looks at the failure once, after the value. The
//! generated code therefore holds no error handling at all.

use super::table::{Table, INDEX, NEEDED, NULLABLE, ON_NULL, OPTIONAL};
use crate::wire::{ErrorCode, Limits, INT_MAX, INT_MIN};

/// How many bytes of memory lists reserve ahead for each byte of a message. Values are larger in
/// memory than on the wire; a page of BetterOffice takes about 20 times its message.
const ROOM: usize = 32;

/// The input of [`Typed::read`](super::Typed::read).
pub struct Reader<'a> {
    /// The bytes of the value that are left.
    rest: &'a [u8],
    /// The text of the block that no string has introduced yet.
    text: &'a str,
    /// Whether the block is ASCII: then UTF-16 lengths are byte lengths.
    ascii: bool,
    /// The introduced strings.
    strings: Vec<&'a str>,
    /// Structs, arrays, nullables and maps around the node being read.
    depth: u32,
    items: u64,
    bytes: u64,
    /// The bytes that lists may still reserve before they have elements to fill them.
    room: usize,
    limits: &'a Limits,
    /// Whether the body comes from [`from_value`](super::from_value()) and not from a message: it
    /// keeps negative zero, and tells a whole float from an integer in free JSON.
    pub(super) exact: bool,
    size: usize,
    failure: Option<(ErrorCode, usize)>,
}

/// The walk over the fields of one struct, made by [`Reader::fields`].
pub struct FieldWalk<'a> {
    entries: std::slice::Iter<'static, u16>,
    /// The next presence flags, lowest first, and a one behind the last of them.
    present: u64,
    /// The bytes of the bitmap after those.
    more: &'a [u8],
    null: &'a [u8],
    nullable: usize,
}

/// How many bytes of a bitmap [`FieldWalk::present`] holds, beside the one that ends them.
const HELD: usize = 7;
/// No flags.
const END: u64 = 1 << (HELD * 8);

impl FieldWalk<'_> {
    /// Takes the next flags off the bitmap.
    #[cold]
    #[inline(never)]
    fn refill(&mut self) {
        let (flags, more) = self.more.split_at(self.more.len().min(HELD));
        let flags = flags.iter().rev();
        self.present = flags.fold(1, |word, byte| word << 8 | u64::from(*byte));
        self.more = more;
    }
}

fn bit(bitmap: &[u8], at: usize) -> bool {
    bitmap
        .get(at >> 3)
        .is_some_and(|byte| byte >> (at & 7) & 1 != 0)
}

/// The number in these eight bytes, and whether no message may hold it or its type has no place
/// for it.
#[inline]
fn float<T: Into<f64> + Copy>(bytes: &[u8], narrow: impl Fn(f64) -> T) -> (T, bool) {
    let bits = u64::from_le_bytes(bytes.try_into().unwrap_or_default());
    let value = narrow(f64::from_bits(bits));
    (value, !value.into().is_finite() | (bits == 1 << 63))
}

impl<'a> Reader<'a> {
    /// Finds the block and converts it; the value follows.
    pub(crate) fn new(body: &'a [u8], limits: &'a Limits) -> Reader<'a> {
        let mut reader = Reader {
            rest: &[],
            text: "",
            ascii: true,
            strings: Vec::new(),
            depth: 0,
            items: limits.max_total_items,
            bytes: limits.byte_budget(body.len()),
            room: body.len().saturating_mul(ROOM),
            limits,
            exact: false,
            size: 0,
            failure: None,
        };
        let parts = body.split_last_chunk::<4>().and_then(|(front, size)| {
            let size = usize::try_from(u32::from_le_bytes(*size)).ok()?;
            front.split_at_checked(front.len().checked_sub(size)?)
        });
        match parts {
            None => reader.fail(ErrorCode::Truncated),
            Some((value, block)) => match std::str::from_utf8(block) {
                Err(_) => reader.fail(ErrorCode::Utf8),
                Ok(text) => {
                    reader.rest = value;
                    reader.size = value.len();
                    reader.text = text;
                    reader.ascii = text.is_ascii();
                }
            },
        }
        reader
    }

    /// The first failure and the byte it was found at, or what is left over.
    pub(crate) fn finish(mut self) -> Option<(ErrorCode, usize)> {
        if !self.rest.is_empty() || !self.text.is_empty() {
            self.fail(ErrorCode::Trailing);
        }
        self.failure
    }

    /// The first failure and the byte it was found at, whatever is left over.
    pub(crate) fn failure(self) -> Option<(ErrorCode, usize)> {
        self.failure
    }

    /// Records a failure, unless there is one, and ends the input.
    #[cold]
    #[inline(never)]
    pub fn fail(&mut self, code: ErrorCode) {
        if self.failure.is_none() {
            self.failure = Some((code, self.size - self.rest.len()));
            self.rest = &[];
            self.text = "";
        }
    }

    /// Whether the input has failed.
    #[inline]
    pub fn failed(&self) -> bool {
        self.failure.is_some()
    }

    /// Whether a node inside the innermost open one may be read: it is not too deep and nothing
    /// has failed.
    #[inline]
    pub fn child(&mut self) -> bool {
        if self.depth > self.limits.max_depth {
            self.fail(ErrorCode::Depth);
        }
        !self.failed()
    }

    fn take(&mut self, size: usize) -> &'a [u8] {
        match self.rest.split_at_checked(size) {
            Some((taken, rest)) => {
                self.rest = rest;
                taken
            }
            None => {
                self.fail(ErrorCode::Truncated);
                &[]
            }
        }
    }

    /// One byte.
    #[inline]
    pub(crate) fn byte(&mut self) -> u8 {
        match self.rest.split_first() {
            Some((byte, rest)) => {
                self.rest = rest;
                *byte
            }
            None => {
                self.fail(ErrorCode::Truncated);
                0
            }
        }
    }

    /// A `uvarint`.
    #[inline(never)]
    pub(crate) fn uvarint(&mut self) -> u64 {
        let mut byte = self.byte();
        let mut value = u64::from(byte & 0x7f);
        let mut shift = 7;
        while byte & 0x80 != 0 {
            byte = self.byte();
            // Eight bytes carry 56 bits; the eighth must end the number.
            if byte == 0 || (shift == 49 && byte & 0x80 != 0) {
                self.fail(ErrorCode::Varint);
                return 0;
            }
            value |= u64::from(byte & 0x7f) << shift;
            shift += 7;
        }
        value
    }

    /// A boolean.
    #[inline(never)]
    pub fn bool(&mut self) -> bool {
        let byte = self.byte();
        if byte > 1 {
            self.fail(ErrorCode::Marker);
        }
        byte == 1
    }

    /// An `int` with a `min` of 0 and this maximum.
    #[inline(never)]
    pub fn unsigned(&mut self, max: u64) -> u64 {
        let value = self.uvarint();
        if value > max.min(INT_MAX as u64) {
            self.fail(ErrorCode::Range);
            return 0;
        }
        value
    }

    /// An `int` without bounds, held to those of its Rust type.
    #[inline(never)]
    pub fn signed(&mut self, min: i64, max: i64) -> i64 {
        let raw = self.uvarint();
        let value = (raw >> 1) as i64 ^ -((raw & 1) as i64);
        if value < min.max(INT_MIN) || value > max.min(INT_MAX) {
            self.fail(ErrorCode::Range);
            return 0;
        }
        value
    }

    /// A `float64`.
    #[inline(never)]
    pub fn float(&mut self) -> f64 {
        let Some((bytes, rest)) = self.rest.split_first_chunk::<8>() else {
            self.fail(ErrorCode::Truncated);
            return 0.0;
        };
        self.rest = rest;
        let value = f64::from_le_bytes(*bytes);
        if !value.is_finite() || (value == 0.0 && value.is_sign_negative() && !self.exact) {
            self.fail(ErrorCode::Float);
            return 0.0;
        }
        value
    }

    /// The bytes of `count` numbers in a list that is not too deep, if they are there, and what
    /// follows them.
    #[inline]
    fn floats(&self, count: usize) -> Option<(&'a [u8], &'a [u8])> {
        let parts = self.rest.split_at_checked(count.saturating_mul(8));
        parts.filter(|_| self.depth <= self.limits.max_depth)
    }

    /// Reads `count` numbers onto the end of a list and says whether all of them are there and
    /// allowed. If not, it reads nothing: one by one the first bad one is found.
    #[inline]
    pub(super) fn float_list<T: Into<f64> + Copy>(
        &mut self,
        list: &mut Vec<T>,
        count: usize,
        narrow: impl Fn(f64) -> T,
    ) -> bool {
        let Some((bytes, rest)) = self.floats(count) else {
            return false;
        };
        let (start, mut wrong) = (list.len(), false);
        // Nothing in the loop depends on a number, so that the compiler can take several at a time.
        list.extend(bytes.chunks_exact(8).map(|bytes| {
            let (value, bad) = float(bytes, &narrow);
            wrong |= bad;
            value
        }));
        if wrong {
            list.truncate(start);
        } else {
            self.rest = rest;
        }
        !wrong
    }

    /// The same for an array, which then may hold some of the numbers.
    #[inline]
    pub(super) fn float_array<T: Into<f64> + Copy>(
        &mut self,
        array: &mut [T],
        narrow: impl Fn(f64) -> T,
    ) -> bool {
        let Some((bytes, rest)) = self.floats(array.len()) else {
            return false;
        };
        let mut wrong = false;
        for (bytes, place) in bytes.chunks_exact(8).zip(array) {
            let (value, bad) = float(bytes, &narrow);
            wrong |= bad;
            *place = value;
        }
        if !wrong {
            self.rest = rest;
        }
        !wrong
    }

    /// The text of a string, charged.
    #[inline(never)]
    pub fn str(&mut self) -> &'a str {
        let reference = self.uvarint();
        let text = if reference & 1 != 0 {
            usize::try_from(reference >> 1)
                .ok()
                .and_then(|index| self.strings.get(index))
                .copied()
        } else {
            self.introduce(reference >> 1)
        };
        let Some(text) = text else {
            self.fail(ErrorCode::Range);
            return "";
        };
        self.charge(text.len() as u64, reference & 1 == 0);
        text
    }

    /// Cuts the next `units` UTF-16 code units off the block.
    fn introduce(&mut self, units: u64) -> Option<&'a str> {
        let mut left = usize::try_from(units).ok()?;
        let end = if self.ascii {
            left
        } else {
            let bytes = self.text.as_bytes();
            let mut end = 0;
            while left > 0 {
                let (size, wide) = match *bytes.get(end)? {
                    0..=0x7f => (1, 1),
                    0x80..=0xdf => (2, 1),
                    0xe0..=0xef => (3, 1),
                    _ => (4, 2),
                };
                end += size;
                left = left.checked_sub(wide)?;
            }
            end
        };
        let (text, rest) = self.text.split_at_checked(end)?;
        self.text = rest;
        self.strings.push(text);
        Some(text)
    }

    /// Charges the bytes of a value; one that is new to the body is held to `maxByteLength`.
    fn charge(&mut self, size: u64, new: bool) {
        if (new && size > self.limits.max_byte_length) || size > self.bytes {
            self.fail(ErrorCode::Limit);
        } else {
            self.bytes -= size;
        }
    }

    /// A `bytes` value.
    pub fn bytes(&mut self) -> &'a [u8] {
        let size = self.uvarint();
        self.charge(size, true);
        if self.failed() {
            return &[];
        }
        // What a 32-bit host cannot address is not there either.
        self.take(usize::try_from(size).unwrap_or(usize::MAX))
    }

    /// The index of an enum member or a variant, below `count`.
    #[inline(never)]
    pub fn variant(&mut self, count: u32) -> u32 {
        let index = self.uvarint();
        if index >= u64::from(count) {
            self.fail(ErrorCode::Range);
            return 0;
        }
        index as u32
    }

    /// Whether the next node, a `json`, is null; the null is then read.
    #[inline(never)]
    pub fn null(&mut self) -> bool {
        match self.rest {
            [0, rest @ ..] => {
                self.rest = rest;
                true
            }
            _ => false,
        }
    }

    /// The marker of a nullable: whether a value follows. Then [`Self::leave`] ends it.
    #[inline(never)]
    pub fn some(&mut self) -> bool {
        self.bool() && {
            self.depth += 1;
            self.child()
        }
    }

    /// Opens a counted array or map and returns its count; [`Self::leave`] ends it.
    #[inline(never)]
    pub fn items(&mut self) -> usize {
        let count = self.uvarint();
        self.fixed(count)
    }

    /// Opens an array of a declared length; [`Self::leave`] ends it.
    #[inline(never)]
    pub fn fixed(&mut self, count: u64) -> usize {
        self.depth += 1;
        if count > self.limits.max_items || count > self.rest.len() as u64 || count > self.items {
            self.fail(ErrorCode::Limit);
            return 0;
        }
        self.items -= count;
        count as usize
    }

    /// Ends an array, map or nullable.
    #[inline]
    pub fn leave(&mut self) {
        self.depth -= 1;
    }

    /// How many of the `count` elements a list has announced to make room for, at `size` bytes
    /// each: as many as the message can pay for. A count is only known to be payable at one byte
    /// each, while an element can be large, and the lists around this one have made their room
    /// already. So all of them share [`ROOM`] bytes for each one of the message, and grow as they
    /// fill after that: WebAssembly never gives memory back.
    #[inline(never)]
    pub fn room(&mut self, count: usize, size: usize) -> usize {
        let count = count.min(self.room / size.max(1));
        self.room -= count * size;
        count
    }

    fn bitmap(&mut self, flags: usize) -> &'a [u8] {
        let bitmap = self.take(flags.div_ceil(8));
        if flags % 8 != 0 && bitmap.last().is_some_and(|byte| byte >> (flags % 8) != 0) {
            self.fail(ErrorCode::Bitmap);
        }
        bitmap
    }

    /// Opens a struct: reads its bitmaps.
    #[inline(never)]
    pub fn fields(&mut self, table: &'static Table) -> FieldWalk<'a> {
        let size = table.optional.div_ceil(8);
        let (mut present, mut more) = (END, &[][..]);
        match (self.rest.first_chunk(), self.rest.get(size..)) {
            // Nearly every bitmap fits in a word, and nearly every message goes on that far.
            (Some(word), Some(rest)) if size <= HELD => {
                let flags = u64::from_le_bytes(*word) & ((1 << (size * 8)) - 1);
                self.rest = rest;
                if flags >> table.optional != 0 {
                    self.fail(ErrorCode::Bitmap);
                }
                present |= flags;
            }
            _ => {
                more = self.bitmap(table.optional);
                present = 1;
            }
        }
        // Most structs have no field that can be null, and calls add up here.
        let null = match table.nullable {
            0 => &[],
            count => self.bitmap(count),
        };
        self.depth += 1;
        FieldWalk {
            entries: table.entries.iter(),
            present,
            more,
            null,
            nullable: 0,
        }
    }

    /// The index of the next field that has a value, or [`DONE`], which also ends the struct.
    /// A field whose table entry asks for it is reported when it is null, with [`ON_NULL`] added.
    #[inline(never)]
    pub fn next(&mut self, walk: &mut FieldWalk<'a>) -> usize {
        if !self.failed() {
            while let Some(&entry) = walk.entries.next() {
                let mut absent = false;
                if entry & OPTIONAL != 0 {
                    if walk.present == 1 {
                        walk.refill();
                    }
                    absent = walk.present & 1 == 0;
                    walk.present >>= 1;
                    // Most fields of a large struct are absent and ask for nothing else.
                    if absent && entry & (NULLABLE | NEEDED) == 0 {
                        continue;
                    }
                }
                if entry & NULLABLE != 0 {
                    let null = bit(walk.null, walk.nullable);
                    walk.nullable += 1;
                    if null && absent {
                        self.fail(ErrorCode::Bitmap);
                        break;
                    }
                    if null {
                        if entry & ON_NULL != 0 {
                            return usize::from(entry & (INDEX | ON_NULL));
                        }
                        continue;
                    }
                }
                if absent {
                    if entry & NEEDED == 0 {
                        continue;
                    }
                    self.fail(ErrorCode::Required);
                } else if self.child() {
                    return usize::from(entry & INDEX);
                }
                break;
            }
        }
        self.depth -= 1;
        DONE
    }
}

/// What [`Reader::next`] returns after the last field.
pub const DONE: usize = usize::MAX;
