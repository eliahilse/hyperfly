//! Walkers that go through a value as the encoder does and write nothing: for hashing, for
//! comparing, and for anything else that needs what a type puts on the wire.

use super::table::{INDEX, NULLABLE};
use super::view::{Ref, Struct};
use super::Typed;

/// One step of [`walk`], in wire order.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Event<'a> {
    /// A null.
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
pub fn walk<T: Typed>(value: &T, visit: &mut dyn FnMut(Event<'_>)) {
    step(value.view(), visit);
}

fn walk_struct(value: &dyn Struct, visit: &mut dyn FnMut(Event<'_>)) {
    visit(Event::Struct);
    for (number, field) in fields(value).enumerate() {
        if !matches!(field, Ref::Absent) {
            visit(Event::Field(number));
            step(field, visit);
        }
    }
    visit(Event::Close);
}

/// The fields of a struct in wire order. A null that the encoder leaves out counts as absent.
fn fields(value: &dyn Struct) -> impl Iterator<Item = Ref<'_>> {
    let entries = value.table().entries.iter();
    entries.map(|entry| match value.at(usize::from(entry & INDEX)) {
        Ref::Null if entry & NULLABLE == 0 => Ref::Absent,
        field => field,
    })
}

fn step(value: Ref<'_>, visit: &mut dyn FnMut(Event<'_>)) {
    match value {
        Ref::Absent | Ref::Null | Ref::Unfit => visit(Event::Null),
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
        #[cfg(feature = "serde_json")]
        Ref::Json(value) => walk_json(value, visit),
    }
}

#[cfg(feature = "serde_json")]
fn walk_json(value: &serde_json::Value, visit: &mut dyn FnMut(Event<'_>)) {
    use serde_json::Value;
    match value {
        Value::Null => visit(Event::Null),
        Value::Bool(value) => visit(Event::Bool(*value)),
        Value::Number(number) => visit(match super::json::integer(number) {
            Ok(Some(value)) => Event::Signed(value),
            _ => Event::Float(number.as_f64().unwrap_or(f64::NAN)),
        }),
        Value::String(text) => visit(Event::Str(text)),
        Value::Array(items) => {
            visit(Event::Open(items.len()));
            for item in items {
                walk_json(item, visit);
            }
            visit(Event::Close);
        }
        Value::Object(entries) => {
            visit(Event::Open(entries.len()));
            for (key, value) in entries {
                visit(Event::Key(key));
                walk_json(value, visit);
            }
            visit(Event::Close);
        }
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
pub fn hash<T: Typed>(value: &T) -> u64 {
    let mut hasher = Hasher::default();
    walk(value, &mut |event| hasher.event(event));
    hasher.state
}

/// Hashes events. The entries of a map are hashed one by one and added up, so that their order
/// does not count.
#[derive(Default)]
struct Hasher {
    state: u64,
    /// For every open container: the state before it and, inside a map, the sum of the entries
    /// that are complete.
    open: Vec<(u64, u64)>,
    /// How many containers are open since the last map entry began, for each open map.
    keys: Vec<usize>,
}

impl Hasher {
    fn word(&mut self, word: u64) {
        self.state = (self.state.rotate_left(23) ^ word).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        self.state ^= self.state >> 29;
    }

    fn bytes(&mut self, bytes: &[u8]) {
        self.word(bytes.len() as u64);
        for chunk in bytes.chunks(8) {
            let word = chunk.iter().rev();
            self.word(word.fold(0, |word, byte| word << 8 | u64::from(*byte)));
        }
    }

    /// Adds the entry that has just ended to the sum of its map.
    fn end_entry(&mut self) {
        if self.keys.last() == Some(&self.open.len()) {
            self.keys.pop();
            let entry = std::mem::take(&mut self.state);
            if let Some((_, sum)) = self.open.last_mut() {
                *sum = sum.wrapping_add(entry | 1);
            }
        }
    }

    fn event(&mut self, event: Event<'_>) {
        match event {
            Event::Null => self.word(1),
            Event::Bool(value) => self.word(2 + u64::from(value)),
            Event::Unsigned(value) => self.word(value),
            Event::Signed(value) => self.word(value as u64),
            Event::Float(value) => self.word(value.to_bits()),
            Event::Str(value) => self.bytes(value.as_bytes()),
            Event::Bytes(value) => self.bytes(value),
            Event::Variant(index) => self.word(u64::from(index)),
            Event::Field(number) => self.word(number as u64),
            Event::Open(count) => {
                self.word(count as u64);
                self.open.push((self.state, 0));
            }
            Event::Struct => self.open.push((self.state, 0)),
            Event::Key(key) => {
                self.end_entry();
                self.state = 0;
                self.keys.push(self.open.len());
                self.bytes(key.as_bytes());
            }
            Event::Close => {
                let entries = self.keys.last() == Some(&self.open.len());
                self.end_entry();
                if let Some((before, sum)) = self.open.pop() {
                    if entries {
                        self.state = before;
                        self.word(sum);
                    }
                }
                self.word(3);
            }
        }
    }
}

/// Whether two values would put the same on the wire, apart from the order of maps. Fields that
/// do not travel are not compared.
///
/// ```
/// use hyperfly_core::typed::same;
///
/// assert!(same(&0.0, &-0.0));
/// assert!(!same(&Some(1u8), &None));
/// ```
pub fn same<T: Typed>(left: &T, right: &T) -> bool {
    same_ref(left.view(), right.view())
}

fn same_struct(left: &dyn Struct, right: &dyn Struct) -> bool {
    fields(left)
        .zip(fields(right))
        .all(|(left, right)| same_ref(left, right))
}

fn same_ref(left: Ref<'_>, right: Ref<'_>) -> bool {
    match (left, right) {
        (Ref::Via(left, number), right) => {
            let mut equal = false;
            left.with(number, &mut |left| equal = same_ref(left, right));
            equal
        }
        (left, right @ Ref::Via(..)) => same_ref(right, left),
        (Ref::Absent, Ref::Absent) | (Ref::Null, Ref::Null) | (Ref::Unfit, Ref::Unfit) => true,
        (Ref::Bool(left), Ref::Bool(right)) => left == right,
        (Ref::Unsigned(left), Ref::Unsigned(right)) => left == right,
        (Ref::Signed(left), Ref::Signed(right)) => left == right,
        (Ref::Float(left), Ref::Float(right)) => (left + 0.0).to_bits() == (right + 0.0).to_bits(),
        (Ref::Str(left), Ref::Str(right)) => left == right,
        (Ref::Bytes(left), Ref::Bytes(right)) => left == right,
        (Ref::Member(left), Ref::Member(right)) => left == right,
        (Ref::Some(left), Ref::Some(right)) => same_ref(left.item(0), right.item(0)),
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
        #[cfg(feature = "serde_json")]
        (Ref::Json(left), Ref::Json(right)) => same_json(left, right),
        _ => false,
    }
}

#[cfg(feature = "serde_json")]
fn same_json(left: &serde_json::Value, right: &serde_json::Value) -> bool {
    use serde_json::Value;
    match (left, right) {
        // `1.0` and `1` are one number on the wire.
        (Value::Number(left), Value::Number(right)) => {
            left == right || left.as_f64() == right.as_f64()
        }
        (Value::Array(left), Value::Array(right)) => {
            left.len() == right.len()
                && left
                    .iter()
                    .zip(right)
                    .all(|(left, right)| same_json(left, right))
        }
        (Value::Object(left), Value::Object(right)) => {
            left.len() == right.len()
                && left
                    .iter()
                    .all(|(key, left)| right.get(key).is_some_and(|right| same_json(left, right)))
        }
        (left, right) => left == right,
    }
}
