//! [`Typed`] for the values of `serde_json` (feature `serde_json`).

use super::{Class, Entries, Reader, Ref, Shapes, Typed};
use crate::ir::Node;
use crate::wire::{ErrorCode, INT_MAX, INT_MIN};
use serde_json::{map::Entry, Map, Number, Value};

/// The integer a number is, by its value; an integer outside the wire's domain is `type`.
pub(super) fn integer(number: &Number) -> Result<Option<i64>, ErrorCode> {
    if let Some(value) = number.as_i64() {
        return Ok(Some(value));
    }
    if number.is_u64() {
        return Err(ErrorCode::Type);
    }
    Ok(number.as_f64().and_then(whole))
}

/// The integer a float is, inside the wire's domain.
fn whole(value: f64) -> Option<i64> {
    let whole = value as i64;
    (whole as f64 == value && (INT_MIN..=INT_MAX).contains(&whole)).then_some(whole)
}

/// The number JSON text would have given: an integer when the value is one.
fn number(value: f64) -> Number {
    match whole(value) {
        Some(value) => value.into(),
        None => Number::from_f64(value).unwrap_or_else(|| 0.into()),
    }
}

/// Reads as a `float64`.
impl Typed for Number {
    const CLASS: Class = Class::Number;

    fn node(_: &mut Shapes) -> Node {
        Node::Float64
    }
    fn blank() -> Self {
        0.into()
    }
    #[inline(never)]
    fn read(&mut self, reader: &mut Reader<'_>) {
        *self = number(reader.float());
    }
    fn view(&self) -> Ref<'_> {
        // An integer that binary64 does not hold exactly is refused, not rounded.
        match self.as_i64() {
            Some(value) if !(INT_MIN..=INT_MAX).contains(&value) => Ref::Signed(value),
            None if self.is_u64() => Ref::Unsigned(u64::MAX),
            _ => Ref::Float(self.as_f64().unwrap_or(f64::NAN)),
        }
    }
}

/// Reads as a `json`.
impl Typed for Value {
    const CLASS: Class = Class::None;
    const OWN_NULL: bool = true;

    fn blank() -> Self {
        Value::Null
    }
    fn node(_: &mut Shapes) -> Node {
        Node::Json
    }
    #[inline(never)]
    fn read(&mut self, reader: &mut Reader<'_>) {
        *self = read(reader);
    }
    fn view(&self) -> Ref<'_> {
        Ref::Json(self)
    }
    fn is_null(&self) -> bool {
        Value::is_null(self)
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
            if whole(value).is_some() {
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
    const CLASS: Class = Class::Object;

    fn blank() -> Self {
        Map::new()
    }
    fn node(_: &mut Shapes) -> Node {
        Node::Map(Box::new(Node::Json))
    }
    fn read(&mut self, reader: &mut Reader<'_>) {
        *self = read_object(reader);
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
        self.get(key).map(Ref::Json)
    }
}
