//! [`Encode`] and [`Typed`] for the values of `serde_json` (feature `serde_json`).

use super::untyped::{whole, Look, Tree, Untyped};
use super::view::Via;
use super::{Class, Encode, Entries, Items, Reader, Ref, Shape, Typed, Use};
use crate::wire::{ErrorCode, INT_MAX, INT_MIN};
use serde_json::{map::Entry, Map, Number, Value};

/// Reads as a `float64`. Outside of messages it is free JSON, which keeps integers apart.
impl Typed for Number {
    fn blank() -> Self {
        0.into()
    }
    #[inline(never)]
    fn read(&mut self, reader: &mut Reader<'_>) {
        let mut value = reader.float();
        // No message has a negative zero; outside of one it says that a float follows.
        let float = value.to_bits() == (-0.0f64).to_bits();
        if float {
            value = reader.float();
        }
        // The number JSON text would have given: an integer when the value is one.
        *self = match whole(value) {
            Some(value) if !float => value.into(),
            _ => Number::from_f64(value).unwrap_or_else(|| 0.into()),
        };
    }
}

impl Encode for Number {
    const CLASS: Class = Class::Number;
    type Identity = Self;

    fn hyperfly_shape<U: Use>() -> &'static Shape {
        &Shape::Number
    }
    fn view(&self) -> Ref<'_> {
        match view(self) {
            // An integer that binary64 may not hold is refused, not rounded.
            Ref::Signed(value) if (INT_MIN..=INT_MAX).contains(&value) => match self.is_f64() {
                false => Ref::Float(value as f64),
                true => Ref::Via(self, 0),
            },
            other => other,
        }
    }
}

/// A float that is a whole number shows itself as such, which tells [`to_value`](super::to_value())
/// that it is no integer.
impl Via for Number {
    fn with(&self, _: usize, visit: &mut dyn FnMut(Ref<'_>)) {
        visit(exact(self));
    }
}

/// A number by its value: an integer in whatever form it is held, else a float. An integer outside
/// the wire's domain stays one, which the encoder refuses. With `arbitrary_precision`, which any
/// crate of a program can switch on, that includes those outside `i64` and `u64`.
fn view(number: &Number) -> Ref<'static> {
    match exact(number) {
        Ref::Float(value) => whole(value).map_or(Ref::Float(value), Ref::Signed),
        other => other,
    }
}

/// A number in the form it is held in.
fn exact(number: &Number) -> Ref<'static> {
    if let Some(value) = number.as_i64() {
        return Ref::Signed(value);
    }
    if let Some(value) = number.as_u64() {
        return Ref::Unsigned(value);
    }
    if !number.is_f64() {
        return Ref::Unfit;
    }
    Ref::Float(number.as_f64().unwrap_or(f64::NAN))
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

fn read(reader: &mut Reader<'_>) -> Value {
    match reader.byte() {
        0 => Value::Null,
        1 => Value::Bool(false),
        2 => Value::Bool(true),
        3 => Value::Number(reader.signed(INT_MIN, INT_MAX).into()),
        4 => {
            let value = reader.float();
            if whole(value).is_some() && !reader.exact {
                reader.fail(ErrorCode::Float);
            }
            Value::Number(Number::from_f64(value).unwrap_or_else(|| 0.into()))
        }
        5 => Value::String(reader.str().to_owned()),
        6 => {
            let count = reader.items();
            let mut items = Vec::with_capacity(reader.room(count, size_of::<Value>()));
            for _ in 0..count {
                if !reader.child() {
                    break;
                }
                items.push(read(reader));
            }
            reader.leave();
            Value::Array(items)
        }
        7 => Value::Object(read_object(reader)),
        _ => {
            reader.fail(ErrorCode::Marker);
            Value::Null
        }
    }
}

fn read_object(reader: &mut Reader<'_>) -> Map<String, Value> {
    let mut entries = Map::new();
    for _ in 0..reader.items() {
        let key = reader.str();
        if reader.failed() {
            break;
        }
        match entries.entry(key) {
            Entry::Occupied(_) => reader.fail(ErrorCode::Duplicate),
            Entry::Vacant(entry) => {
                if reader.child() {
                    entry.insert(read(reader));
                }
            }
        }
    }
    reader.leave();
    entries
}

/// Reads as a `map` of `json`.
impl Typed for Map<String, Value> {
    fn blank() -> Self {
        Map::new()
    }
    fn read(&mut self, reader: &mut Reader<'_>) {
        *self = read_object(reader);
    }
}

impl Encode for Map<String, Value> {
    const CLASS: Class = Class::Object;
    type Identity = Self;

    fn hyperfly_shape<U: Use>() -> &'static Shape {
        const { &Shape::Map(Value::hyperfly_shape::<U>) }
    }
    fn view(&self) -> Ref<'_> {
        Ref::Map(self)
    }
}

impl Entries for Map<String, Value> {
    fn count(&self) -> usize {
        self.len()
    }
    fn each(&self, visit: &mut dyn FnMut(&str, Ref<'_>) -> bool) {
        for (key, value) in self {
            if !visit(key, Ref::Json(value)) {
                break;
            }
        }
    }
    fn find(&self, key: &str) -> Option<Ref<'_>> {
        self.get(key).map(|value| Ref::Json(value))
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
            Value::Number(number) if index == 0 => view(number),
            Value::Number(number) => exact(number),
            Value::String(text) => Ref::Str(text),
            Value::Array(items) => Ref::List(items),
            Value::Object(entries) => Ref::Map(entries),
        }
    }
}

impl Untyped for Value {}

impl Tree for Value {
    type Entries = Map<String, Value>;

    fn look(&self) -> Look<'_, Self> {
        match self {
            Value::Null => Look::Null,
            Value::Bool(value) => Look::Bool(*value),
            Value::Number(number) => match exact(number) {
                Ref::Signed(value) => Look::Signed(value),
                Ref::Unsigned(value) => Look::Unsigned(value),
                Ref::Float(value) => Look::Float(value),
                _ => Look::Unfit,
            },
            Value::String(text) => Look::Str(text),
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
        (object.get(name), false)
    }

    fn null() -> Self {
        Value::Null
    }
    fn bool(value: bool) -> Self {
        Value::Bool(value)
    }
    fn signed(value: i64) -> Self {
        Value::Number(value.into())
    }
    fn unsigned(value: u64) -> Option<Self> {
        Some(Value::Number(value.into()))
    }
    fn float(value: f64) -> Self {
        value.into()
    }
    fn single(value: f32) -> Self {
        value.into()
    }
    fn str(value: &str) -> Self {
        Value::String(value.to_owned())
    }
    fn bytes(value: &[u8]) -> Self {
        Value::Array(value.iter().map(|byte| (*byte).into()).collect())
    }
    fn list(items: Vec<Self>) -> Self {
        Value::Array(items)
    }
    fn empty() -> Self::Entries {
        Map::new()
    }
    fn insert(object: &mut Self::Entries, name: &str, value: Self) {
        object.insert(name.to_owned(), value);
    }
    fn object(object: Self::Entries) -> Self {
        Value::Object(object)
    }
}
