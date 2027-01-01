//! Free JSON: what its types share, and [`Encode`] and [`Typed`] for [`Value`].

use super::untyped::{whole, Tree};
use super::{Class, Encode, Entries, Items, Reader, Ref, Shape, Typed, Use};
use crate::value::Value;
use crate::wire::{ErrorCode, INT_MAX, INT_MIN};
use std::collections::BTreeSet;

/// A type of free JSON that messages can hold.
pub(super) trait Free: Tree {
    /// Reads the entries of an object, whose names must differ.
    fn read_entries(reader: &mut Reader<'_>) -> Self::Entries;
}

/// Reads a value of plan-pooled-v1 §4.4.
pub(super) fn read<V: Free>(reader: &mut Reader<'_>) -> V {
    match reader.byte() {
        0 => V::null(),
        1 => V::bool(false),
        2 => V::bool(true),
        3 => V::signed(reader.signed(INT_MIN, INT_MAX)),
        4 => {
            let value = reader.float();
            if whole(value).is_some() && !reader.exact {
                reader.fail(ErrorCode::Float);
            }
            V::float(value)
        }
        5 => V::str(reader.str()),
        6 => {
            let count = reader.items();
            let mut items = Vec::with_capacity(reader.room(count, size_of::<V>()));
            for _ in 0..count {
                if !reader.child() {
                    break;
                }
                items.push(read(reader));
            }
            reader.leave();
            V::list(items)
        }
        7 => V::object(V::read_entries(reader)),
        _ => {
            reader.fail(ErrorCode::Marker);
            V::null()
        }
    }
}

/// How many names are compared one by one before a set pays for itself.
const FEW: usize = 16;

/// The names of an object that have been there.
#[derive(Default)]
struct Names<'a> {
    few: Vec<&'a str>,
    /// All of them, once there are more than a few.
    many: BTreeSet<&'a str>,
}

impl<'a> Names<'a> {
    /// Adds a name, unless it has been there.
    fn add(&mut self, name: &'a str) -> bool {
        if !self.many.is_empty() {
            return self.many.insert(name);
        }
        if self.few.contains(&name) {
            return false;
        }
        self.few.push(name);
        if self.few.len() > FEW {
            self.many = self.few.drain(..).collect();
        }
        true
    }
}

/// Reads as a `json`.
impl Typed for Value {
    fn blank() -> Self {
        Value::Null
    }
    #[inline(never)]
    fn read(&mut self, reader: &mut Reader<'_>) {
        *self = read(reader);
    }
}

impl Free for Value {
    fn read_entries(reader: &mut Reader<'_>) -> Self::Entries {
        let count = reader.items();
        let mut entries = Vec::with_capacity(reader.room(count, size_of::<(String, Value)>()));
        let mut names = Names::default();
        for _ in 0..count {
            let name = reader.str();
            if reader.failed() {
                break;
            }
            if !names.add(name) {
                reader.fail(ErrorCode::Duplicate);
            }
            if !reader.child() {
                break;
            }
            entries.push((name.to_owned(), read(reader)));
        }
        reader.leave();
        entries
    }
}

/// Free JSON. [`Value::Bytes`] is none and cannot be written.
impl Encode for Value {
    const CLASS: Class = Class::None;
    const OWN_NULL: bool = true;
    type Identity = Self;

    fn hyperfly_shape<U: Use>() -> &'static Shape {
        &Shape::Json
    }
    fn view(&self) -> Ref<'_> {
        Ref::Json(self)
    }
    fn null() -> Ref<'static> {
        Ref::Json(&Value::Null)
    }
}

/// The item number 0 is the value as a message holds it, where a whole float is an integer. Number 1
/// is the value as it is.
impl Items for Value {
    fn count(&self) -> usize {
        1
    }
    fn item(&self, index: usize) -> Ref<'_> {
        match self {
            Value::Null => Ref::Null,
            Value::Bool(value) => Ref::Bool(*value),
            Value::Int(value) => Ref::Signed(*value),
            Value::Float(value) => match whole(*value) {
                Some(value) if index == 0 => Ref::Signed(value),
                _ => Ref::Float(*value),
            },
            Value::Str(text) => Ref::Str(text),
            Value::Bytes(_) => Ref::Unfit,
            Value::Array(items) => Ref::List(items),
            Value::Object(entries) => Ref::Map(entries),
        }
    }
}

impl Entries for Vec<(String, Value)> {
    fn count(&self) -> usize {
        self.len()
    }
    fn each(&self, visit: &mut dyn FnMut(&str, Ref<'_>) -> bool) {
        let mut names = Names::default();
        for (name, value) in self {
            let value = match names.add(name) {
                true => Ref::Json(value),
                false => Ref::Twice,
            };
            if !visit(name, value) {
                break;
            }
        }
    }
    fn find(&self, key: &str) -> Option<Ref<'_>> {
        let mut entries = self.iter();
        entries
            .find(|(name, _)| name == key)
            .map(|(_, value)| Ref::Json(value))
    }
}
