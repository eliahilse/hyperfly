//! A type as a value without one: the writing side of the type shows the value, and its [`Shape`]
//! has the names.

use super::from_value::{at_field, at_index, at_key, error, DEPTH};
use super::shape::{ForValue, Form, Get, Record, Shape, Union, Variant};
use super::table::INDEX;
use super::untyped::{whole, Tree, Untyped};
use super::view::{Ref, Struct};
use super::Encode;
use crate::wire::{ErrorCode, Result};

/// Makes a value without a type, a [`hyperfly_core::Value`](crate::Value) or a `serde_json::Value`,
/// of `value`.
///
/// It gives what `serde_json::to_value` gives for the same type, from the same attributes: a float
/// field is always a float, and one that is not finite is null. What [`from_value`](super::from_value())
/// says about attributes holds here as well: code that only serde can run is not run, `None` in a
/// field with `#[hyperfly(keep_null)]` is left out, and so are fields that do not travel. The
/// elements of a `HashSet` come in an order that depends on them alone. When a struct has a field of
/// the same name as one that is flattened into it, only its own is there.
///
#[cfg_attr(feature = "derive", doc = "```")]
#[cfg_attr(not(feature = "derive"), doc = "```ignore")]
/// use hyperfly_core::typed::{to_value, Encode};
/// use hyperfly_core::Value;
///
/// #[derive(Encode)]
/// #[serde(tag = "kind", rename_all = "camelCase")]
/// enum Block<'a> {
///     Text { text: &'a str },
///     PageBreak,
/// }
///
/// let Value::Array(blocks) = to_value(&vec![Block::Text { text: "a" }, Block::PageBreak])? else {
///     panic!("a list is an array")
/// };
/// assert_eq!(blocks[0].get("text"), Some(&Value::Str("a".into())));
/// assert_eq!(blocks[1].get("kind"), Some(&Value::Str("pageBreak".into())));
/// # Ok::<(), hyperfly_core::Error>(())
/// ```
///
/// Lists and objects may nest 128 levels deep; [`to_value_with_depth`] takes another number. A
/// variant that serde skips has no value and is the error [`ErrorCode::Type`], and an integer that
/// [`Value::Int`](crate::Value::Int) has no place for is [`ErrorCode::Range`].
pub fn to_value<V: Untyped>(value: &impl Encode) -> Result<V> {
    to_value_with_depth(value, DEPTH)
}

/// [`to_value`] for lists and objects that nest up to `depth` levels. What
/// [`from_value_with_depth`](super::from_value_with_depth) says about the stack holds here as well.
pub fn to_value_with_depth<V: Untyped>(value: &impl Encode, depth: u32) -> Result<V> {
    fn make<V: Tree>(shape: &'static Shape, value: Ref<'_>, depth: u32) -> Result<V> {
        let mut maker = Maker {
            left: depth,
            code: ErrorCode::Type,
            path: String::new(),
        };
        maker.value(shape, value).ok_or_else(|| {
            let why = match maker.code {
                ErrorCode::Depth => "lists and objects nest too deep",
                ErrorCode::Range => "the integer has no place in the value",
                ErrorCode::Duplicate => "the key is there twice",
                _ => "the value cannot be written",
            };
            error(maker.code, &maker.path, why)
        })
    }
    make(shape_of(value), value.view(), depth)
}

fn shape_of<T: Encode>(_: &T) -> &'static Shape {
    T::hyperfly_shape::<ForValue>()
}

struct Maker {
    /// How many levels of lists and objects may still open.
    left: u32,
    code: ErrorCode,
    /// The place of the failure below the value that is being made.
    path: String,
}

/// The type of free JSON, which the elements of a list may be as well.
fn json() -> &'static Shape {
    &Shape::Json
}

/// What a type is on the wire, whatever it is called.
fn bare(mut shape: &'static Shape) -> &'static Shape {
    while let Shape::Wrapper(_, wrapper) = shape {
        shape = (wrapper.inner)();
    }
    shape
}

impl Maker {
    #[cold]
    fn fail<V>(&mut self, code: ErrorCode) -> Option<V> {
        self.code = code;
        None
    }

    fn enter(&mut self) -> Option<()> {
        match self.left.checked_sub(1) {
            Some(left) => self.left = left,
            None => return self.fail(ErrorCode::Depth),
        }
        Some(())
    }

    fn value<V: Tree>(&mut self, shape: &'static Shape, value: Ref<'_>) -> Option<V> {
        let shape = match bare(shape) {
            Shape::Option(inner, _) => bare(inner()),
            shape => shape,
        };
        Some(match value {
            Ref::Null | Ref::Lost => V::null(),
            Ref::Bool(value) => V::bool(value),
            Ref::Signed(value) => V::signed(value),
            Ref::Unsigned(value) => match V::unsigned(value) {
                Some(value) => value,
                None => return self.fail(ErrorCode::Range),
            },
            Ref::Float(value) => match (shape, whole(value)) {
                (Shape::Single, _) => V::single(value as f32),
                (Shape::Number, Some(value)) => V::signed(value),
                _ => V::float(value),
            },
            Ref::Str(value) => V::str(value),
            Ref::Bytes(value) => V::bytes(value),
            Ref::Some(value) => return self.value(shape, value.item(0)),
            Ref::Json(value) => return self.value(shape, value.item(1)),
            Ref::Via(owner, number) => {
                let mut made = None;
                owner.with(number, &mut |value| {
                    made = match (shape, value) {
                        // The number says that it is a float.
                        (Shape::Number, Ref::Float(value)) => Some(V::float(value)),
                        _ => self.value(shape, value),
                    }
                });
                return made;
            }
            Ref::List(items) | Ref::Fixed(items) => {
                let element = match shape {
                    Shape::List(element) | Shape::Fixed(element, _) => *element,
                    _ => json,
                };
                self.enter()?;
                let mut list = Vec::with_capacity(items.count());
                for index in 0..items.count() {
                    let item = self.value(element(), items.item(index));
                    if item.is_none() {
                        at_index(&mut self.path, index);
                    }
                    list.push(item?);
                }
                self.left += 1;
                V::list(list)
            }
            Ref::Map(entries) => {
                let ty = match shape {
                    Shape::Map(ty) => *ty,
                    _ => json,
                };
                self.enter()?;
                let (mut object, mut done) = (V::empty(), true);
                entries.each(&mut |key, value| {
                    match self.value(ty(), value) {
                        Some(value) => V::insert(&mut object, key, value),
                        None => {
                            at_key(&mut self.path, key);
                            done = false;
                        }
                    }
                    done
                });
                if !done {
                    return None;
                }
                self.left += 1;
                V::object(object)
            }
            Ref::Member(index) => match shape {
                Shape::Members(_, names, _) => V::str(names.get(index as usize)?),
                _ => return None,
            },
            Ref::Struct(value) => match shape {
                Shape::Struct(_, record) => self.structure(record, value)?,
                _ => return None,
            },
            Ref::Union(index, value) => match shape {
                Shape::Union(_, union) => self.union(union, index as usize, value)?,
                _ => return None,
            },
            Ref::OneOf(index, value) => match shape {
                Shape::OneOf(_, variants) => match variants.get(index as usize)? {
                    Variant::One(ty) => return self.value(ty(), value.item(0)),
                    Variant::Record(record) => match value.item(0) {
                        Ref::Struct(value) => self.structure(record, value)?,
                        _ => return None,
                    },
                    Variant::Unit => return None,
                },
                _ => return None,
            },
            Ref::Absent | Ref::Unfit => return self.fail(ErrorCode::Type),
            Ref::Twice => return self.fail(ErrorCode::Duplicate),
        })
    }

    fn structure<V: Tree>(&mut self, record: &'static Record, value: &dyn Struct) -> Option<V> {
        self.enter()?;
        let mut object = V::empty();
        self.fields::<V>(record, value, &mut object)?;
        self.left += 1;
        Some(V::object(object))
    }

    fn fields<V: Tree>(
        &mut self,
        record: &'static Record,
        value: &dyn Struct,
        object: &mut V::Entries,
    ) -> Option<()> {
        let fields = record.names.iter().zip(record.types);
        for ((name, ty), entry) in fields.zip(record.table.entries) {
            self.field::<V>(name, *ty, value.at(usize::from(entry & INDEX)), object)?;
        }
        Some(())
    }

    /// Adds a field to `object` if it is there.
    fn field<V: Tree>(
        &mut self,
        name: &str,
        ty: Get,
        value: Ref<'_>,
        object: &mut V::Entries,
    ) -> Option<()> {
        match value {
            Ref::Absent => Some(()),
            value => match self.value(ty(), value) {
                Some(value) => {
                    V::insert(object, name, value);
                    Some(())
                }
                None => {
                    at_field(&mut self.path, name);
                    None
                }
            },
        }
    }

    /// The variant number `index` of an enum with a tag, whose struct on the wire is `value`.
    fn union<V: Tree>(
        &mut self,
        union: &'static Union,
        index: usize,
        value: &dyn Struct,
    ) -> Option<V> {
        let (name, variant) = (union.names.get(index)?, union.variants.get(index)?);
        let unit = matches!(variant, Variant::Unit);
        if union.form == Form::External && unit {
            return Some(V::str(name));
        }
        self.enter()?;
        let mut object = V::empty();
        if union.form != Form::External {
            V::insert(&mut object, union.tag, V::str(name));
        }
        // Where the variant stands in the JSON, if it is not beside the tag.
        let place = match union.form {
            Form::Internal => "",
            Form::Adjacent => union.content,
            Form::External => name,
        };
        match variant {
            Variant::Unit => {}
            _ if place.is_empty() => {
                self.fields::<V>(inner(variant)?, value, &mut object)?;
            }
            // On the wire the fields stand beside the tag.
            _ if union.content.is_empty() => {
                let made = self.structure(inner(variant)?, value);
                if made.is_none() {
                    at_field(&mut self.path, place);
                }
                V::insert(&mut object, place, made?);
            }
            Variant::One(ty) => self.field::<V>(place, *ty, value.at(0), &mut object)?,
            Variant::Record(record) => {
                let mut made = None;
                match value.at(0) {
                    Ref::Via(owner, number) => owner.with(number, &mut |value| {
                        if let Ref::Struct(value) = value {
                            made = self.structure(record, value);
                        }
                    }),
                    _ => return None,
                }
                if made.is_none() {
                    at_field(&mut self.path, place);
                }
                V::insert(&mut object, place, made?);
            }
        }
        self.left += 1;
        Some(V::object(object))
    }
}

/// The fields of a variant that holds a struct.
fn inner(variant: &'static Variant) -> Option<&'static Record> {
    match variant {
        Variant::Record(record) => Some(record),
        Variant::One(ty) => match bare(ty()) {
            Shape::Struct(_, record) => Some(record),
            _ => None,
        },
        Variant::Unit => None,
    }
}
