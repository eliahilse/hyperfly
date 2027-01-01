//! What [`from_value`](super::from_value) reads and [`to_value`](super::to_value) makes: values that
//! say themselves what they are. The two functions go through this view, so that a program carries
//! them once for each kind of value it uses, and nothing for the others.

use crate::value::Value;
use crate::wire::{INT_MAX, INT_MIN};

/// The integer a float is, inside the wire's domain.
pub(super) fn whole(value: f64) -> Option<i64> {
    let whole = value as i64;
    (whole as f64 == value && (INT_MIN..=INT_MAX).contains(&whole)).then_some(whole)
}

/// A value that says itself what it is: [`hyperfly_core::Value`](crate::Value), or
/// `serde_json::Value` with the feature `serde_json`.
///
/// It is there to be named in bounds, and only this crate implements it.
pub trait Untyped: Tree {}

/// One value, as [`Tree::look`] shows it.
pub enum Look<'a, V: Tree> {
    Null,
    Bool(bool),
    /// An integer that `i64` holds.
    Signed(i64),
    /// An integer above those.
    Unsigned(u64),
    Float(f64),
    Str(&'a str),
    Bytes(&'a [u8]),
    List(&'a [V]),
    Object(&'a V::Entries),
    /// A number that none of these hold.
    Unfit,
}

/// What the two functions need of a value.
pub trait Tree: Sized + 'static {
    /// The entries of an object.
    type Entries;

    /// What the value is.
    fn look(&self) -> Look<'_, Self>;
    /// The number of entries.
    fn count(object: &Self::Entries) -> usize;
    /// Calls `visit` with every entry, in their order, until it returns false.
    fn each<'a>(object: &'a Self::Entries, visit: &mut dyn FnMut(&'a str, &'a Self) -> bool);
    /// The value under `name`, and whether there is another one.
    fn find<'a>(object: &'a Self::Entries, name: &str) -> (Option<&'a Self>, bool);

    /// Null.
    fn null() -> Self;
    /// A boolean.
    fn bool(value: bool) -> Self;
    /// An integer.
    fn signed(value: i64) -> Self;
    /// An integer, or `None` when it has no place.
    fn unsigned(value: u64) -> Option<Self>;
    /// A float, or null in place of one that is not finite.
    fn float(value: f64) -> Self;
    /// The same.
    fn single(value: f32) -> Self;
    /// A string.
    fn str(value: &str) -> Self;
    /// Bytes.
    fn bytes(value: &[u8]) -> Self;
    /// A list.
    fn list(items: Vec<Self>) -> Self;
    /// An object without entries.
    fn empty() -> Self::Entries;
    /// Adds an entry, whose name is new to the object.
    fn insert(object: &mut Self::Entries, name: &str, value: Self);
    /// The object.
    fn object(object: Self::Entries) -> Self;
}

impl Untyped for Value {}

impl Tree for Value {
    type Entries = Vec<(String, Value)>;

    fn look(&self) -> Look<'_, Self> {
        match self {
            Value::Null => Look::Null,
            Value::Bool(value) => Look::Bool(*value),
            Value::Int(value) => Look::Signed(*value),
            Value::Float(value) => Look::Float(*value),
            Value::Str(value) => Look::Str(value),
            Value::Bytes(value) => Look::Bytes(value),
            Value::Array(items) => Look::List(items),
            Value::Object(entries) => Look::Object(entries),
        }
    }
    fn count(object: &Self::Entries) -> usize {
        object.len()
    }
    fn each<'a>(object: &'a Self::Entries, visit: &mut dyn FnMut(&'a str, &'a Self) -> bool) {
        for (name, value) in object {
            if !visit(name, value) {
                break;
            }
        }
    }
    fn find<'a>(object: &'a Self::Entries, name: &str) -> (Option<&'a Self>, bool) {
        let mut found = object.iter().filter(|(key, _)| key == name);
        (found.next().map(|(_, value)| value), found.next().is_some())
    }

    fn null() -> Self {
        Value::Null
    }
    fn bool(value: bool) -> Self {
        Value::Bool(value)
    }
    fn signed(value: i64) -> Self {
        Value::Int(value)
    }
    fn unsigned(value: u64) -> Option<Self> {
        i64::try_from(value).ok().map(Value::Int)
    }
    fn float(value: f64) -> Self {
        match value.is_finite() {
            true => Value::Float(value),
            false => Value::Null,
        }
    }
    fn single(value: f32) -> Self {
        Self::float(value.into())
    }
    fn str(value: &str) -> Self {
        Value::Str(value.to_owned())
    }
    fn bytes(value: &[u8]) -> Self {
        Value::Bytes(value.to_owned())
    }
    fn list(items: Vec<Self>) -> Self {
        Value::Array(items)
    }
    fn empty() -> Self::Entries {
        Vec::new()
    }
    fn insert(object: &mut Self::Entries, name: &str, value: Self) {
        object.push((name.to_owned(), value));
    }
    fn object(object: Self::Entries) -> Self {
        Value::Object(object)
    }
}
