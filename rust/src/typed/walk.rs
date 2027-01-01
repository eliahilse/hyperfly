//! Walkers that go through a value as the encoder does and write nothing: for hashing, for
//! comparing, and for anything else that needs what a type puts on the wire.

use super::table::{INDEX, NULLABLE};
use super::view::{Ref, Struct};
use super::Encode;

/// One step of [`walk`], in wire order.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Event<'a> {
    /// A null, or something that cannot be sent, such as a skipped variant.
    Null,
    /// A boolean.
    Bool(bool),
    /// An integer of an unsigned type.
    Unsigned(u64),
    /// An integer of a signed type.
    Signed(i64),
    /// A number of a float type.
    Float(f64),
    /// A string.
    Str(&'a str),
    /// A bytes value.
    Bytes(&'a [u8]),
    /// The index of an enum member, or of the variant whose value follows.
    Variant(u32),
    /// The start of an array or map with this number of entries.
    Open(usize),
    /// The key of a map entry; its value follows.
    Key(&'a str),
    /// The start of a struct.
    Struct,
    /// The number of a struct field, in wire order; its value follows. Absent fields are left out.
    Field(usize),
    /// The end of a struct, array or map.
    Close,
}

/// Calls `visit` with everything `value` would write, without writing it. Fields that do not
/// travel are not seen. The entries of a `HashMap` come in its own order; [`hash`] and [`same`]
/// do not depend on it.
///
/// ```
/// use hyperfly_core::typed::{walk, Event};
///
/// let mut text = 0;
/// walk(&vec!["ab".to_owned(), "c".to_owned()], &mut |event| {
///     if let Event::Str(value) = event {
///         text += value.len();
///     }
/// });
/// assert_eq!(text, 3);
/// ```
pub fn walk<T: Encode>(value: &T, visit: &mut dyn FnMut(Event<'_>)) {
    step(value.view(), visit);
}

fn walk_struct(value: &dyn Struct, visit: &mut dyn FnMut(Event<'_>)) {
    visit(Event::Struct);
    for (number, &entry) in value.table().entries.iter().enumerate() {
        written(entry, field(value, entry), &mut |field| {
            if !matches!(field, Ref::Absent) {
                visit(Event::Field(number));
                step(field, visit);
            }
        });
    }
    visit(Event::Close);
}

/// The field of a table entry.
fn field(value: &dyn Struct, entry: u16) -> Ref<'_> {
    value.at(usize::from(entry & INDEX))
}

/// Calls `visit` with a field as the encoder writes it: a converted one as the type it travels as,
/// and a null that the schema has no place for as absent.
fn written(entry: u16, field: Ref<'_>, visit: &mut dyn FnMut(Ref<'_>)) {
    match field {
        Ref::Via(owner, number) => owner.with(number, &mut |field| written(entry, field, visit)),
        Ref::Null if entry & NULLABLE == 0 => visit(Ref::Absent),
        field => visit(field),
    }
}

fn step(value: Ref<'_>, visit: &mut dyn FnMut(Event<'_>)) {
    match value {
        Ref::Absent | Ref::Null | Ref::Unfit | Ref::Twice | Ref::Lost => visit(Event::Null),
        Ref::Bool(value) => visit(Event::Bool(value)),
        Ref::Unsigned(value) => visit(Event::Unsigned(value)),
        Ref::Signed(value) => visit(Event::Signed(value)),
        Ref::Float(value) => visit(Event::Float(value + 0.0)),
        Ref::Str(value) => visit(Event::Str(value)),
        Ref::Bytes(value) => visit(Event::Bytes(value)),
        Ref::Member(index) => visit(Event::Variant(index)),
        Ref::Some(value) => step(value.item(0), visit),
        Ref::List(items) | Ref::Fixed(items) => {
            visit(Event::Open(items.count()));
            for index in 0..items.count() {
                step(items.item(index), visit);
            }
            visit(Event::Close);
        }
        Ref::Struct(value) => walk_struct(value, visit),
        Ref::Union(index, value) => {
            visit(Event::Variant(index));
            walk_struct(value, visit);
        }
        Ref::OneOf(index, value) => {
            visit(Event::Variant(index));
            step(value.item(0), visit);
        }
        Ref::Map(entries) => {
            visit(Event::Open(entries.count()));
            entries.each(&mut |key, value| {
                visit(Event::Key(key));
                step(value, visit);
                true
            });
            visit(Event::Close);
        }
        Ref::Via(owner, number) => owner.with(number, &mut |value| step(value, visit)),
        Ref::Json(value) => step(value.item(0), visit),
    }
}

/// A 64-bit hash of what `value` puts on the wire: equal for two values that are the [`same`],
/// whatever the order of their maps, on every platform and in every run. It is no defence against
/// somebody who looks for collisions.
///
/// ```
/// use hyperfly_core::typed::hash;
///
/// assert_eq!(hash(&vec![1u32, 2]), hash(&vec![1u32, 2]));
/// assert_ne!(hash(&vec![1u32, 2]), hash(&vec![2u32, 1]));
/// ```
pub fn hash<T: Encode>(value: &T) -> u64 {
    let mut hasher = Hasher {
        state: SEED,
        open: Vec::new(),
        entries: Vec::new(),
    };
    walk(value, &mut |event| hasher.event(event));
    hasher.state
}

/// Where every hash starts. Zero would stay zero for a value of zeros.
const SEED: u64 = 0xcbf2_9ce4_8422_2325;

/// Hashes events. The entries of a map are hashed one by one and added up, so that their order
/// does not count.
struct Hasher {
    state: u64,
    /// For every open container: the state before it and, inside a map, the sum of the entries
    /// that are complete.
    open: Vec<(u64, u64)>,
    /// For every map entry that is being hashed: how many containers were open when it began.
    entries: Vec<usize>,
}

impl Hasher {
    /// Mixes in a number. `kind` keeps values of different kinds apart, such as null and 1.
    fn mix(&mut self, kind: u64, value: u64) {
        let state = self.state.wrapping_add(kind).rotate_left(23) ^ value;
        self.state = state.wrapping_mul(0x9e37_79b9_7f4a_7c15);
        self.state ^= self.state >> 29;
    }

    fn bytes(&mut self, kind: u64, bytes: &[u8]) {
        self.mix(kind, bytes.len() as u64);
        for chunk in bytes.chunks(8) {
            let word = chunk.iter().rev();
            self.mix(0, word.fold(0, |word, byte| word << 8 | u64::from(*byte)));
        }
    }

    /// Adds the map entry that has just ended, if one has, to the sum of its map.
    fn end_entry(&mut self) -> bool {
        let ended = self.entries.last() == Some(&self.open.len());
        if ended {
            self.entries.pop();
            if let Some((_, sum)) = self.open.last_mut() {
                *sum = sum.wrapping_add(self.state);
            }
        }
        ended
    }

    fn event(&mut self, event: Event<'_>) {
        match event {
            Event::Null => self.mix(1, 0),
            Event::Bool(value) => self.mix(2, value.into()),
            Event::Unsigned(value) => self.mix(3, value),
            // Not the kind of an unsigned number: -1 and the largest of those have the same bits.
            Event::Signed(value) => self.mix(11, value as u64),
            Event::Float(value) => self.mix(4, value.to_bits()),
            Event::Str(value) => self.bytes(5, value.as_bytes()),
            Event::Bytes(value) => self.bytes(6, value),
            Event::Variant(index) => self.mix(7, index.into()),
            Event::Field(number) => self.mix(8, number as u64),
            Event::Open(count) => {
                self.mix(9, count as u64);
                self.open.push((self.state, 0));
            }
            Event::Struct => self.open.push((self.state, 0)),
            Event::Key(key) => {
                self.end_entry();
                self.entries.push(self.open.len());
                self.state = SEED;
                self.bytes(5, key.as_bytes());
            }
            Event::Close => {
                let map = self.end_entry();
                if let Some((before, sum)) = self.open.pop() {
                    if map {
                        self.state = before;
                        self.mix(0, sum);
                    }
                }
                self.mix(10, 0);
            }
        }
    }
}

/// Whether two values would put the same on the wire, apart from the order of maps. Fields that
/// do not travel are not compared. A value that cannot be sent, such as a skipped variant, is the
/// same as nothing, not even itself.
///
/// ```
/// use hyperfly_core::typed::same;
///
/// assert!(same(&0.0, &-0.0));
/// assert!(!same(&Some(1u8), &None));
/// ```
pub fn same<T: Encode>(left: &T, right: &T) -> bool {
    same_ref(left.view(), right.view())
}

fn same_struct(left: &dyn Struct, right: &dyn Struct) -> bool {
    left.table().entries.iter().all(|&entry| {
        let mut equal = false;
        written(entry, field(left, entry), &mut |left| {
            written(entry, field(right, entry), &mut |right| {
                equal = same_ref(left, right);
            });
        });
        equal
    })
}

fn same_ref(left: Ref<'_>, right: Ref<'_>) -> bool {
    match (left, right) {
        (Ref::Via(left, number), right) => {
            let mut equal = false;
            left.with(number, &mut |left| equal = same_ref(left, right));
            equal
        }
        (left, right @ Ref::Via(..)) => same_ref(right, left),
        (Ref::Absent, Ref::Absent) | (Ref::Null, Ref::Null) => true,
        (Ref::Bool(left), Ref::Bool(right)) => left == right,
        (Ref::Unsigned(left), Ref::Unsigned(right)) => left == right,
        (Ref::Signed(left), Ref::Signed(right)) => left == right,
        (Ref::Float(left), Ref::Float(right)) => (left + 0.0).to_bits() == (right + 0.0).to_bits(),
        (Ref::Str(left), Ref::Str(right)) => left == right,
        (Ref::Bytes(left), Ref::Bytes(right)) => left == right,
        (Ref::Member(left), Ref::Member(right)) => left == right,
        (Ref::Some(left), Ref::Some(right)) | (Ref::Json(left), Ref::Json(right)) => {
            same_ref(left.item(0), right.item(0))
        }
        (Ref::List(left), Ref::List(right)) | (Ref::Fixed(left), Ref::Fixed(right)) => {
            left.count() == right.count()
                && (0..left.count()).all(|index| same_ref(left.item(index), right.item(index)))
        }
        (Ref::Struct(left), Ref::Struct(right)) => same_struct(left, right),
        (Ref::Union(l, left), Ref::Union(r, right)) => l == r && same_struct(left, right),
        (Ref::OneOf(l, left), Ref::OneOf(r, right)) => {
            l == r && same_ref(left.item(0), right.item(0))
        }
        (Ref::Map(left), Ref::Map(right)) => {
            let mut equal = left.count() == right.count();
            if equal {
                left.each(&mut |key, left| {
                    equal = right.find(key).is_some_and(|right| same_ref(left, right));
                    equal
                });
            }
            equal
        }
        _ => false,
    }
}
