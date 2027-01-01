//! What a type is, as constant data: one [`Shape`] for each type, which leads to those of the types
//! inside it. The derive writes it, and the functions that go through it exist once, whatever the
//! number of types.
//!
//! The data of a type is reached through a function, so that the type can contain itself, and a
//! program that never calls one carries neither the data nor the names.

use super::schema::Said;
use super::table::{taken, Part, Table};
use super::Encode;
use std::any::TypeId;

/// What a program needs the data for. It carries only what that takes.
pub trait Use: 'static {
    /// The place of this use in [`Fields::TYPES`](super::Fields::TYPES).
    const AT: usize;
    /// Whether it needs the names of types and what tells them apart.
    const NAMES: bool;
}

/// Building the schema.
pub enum ForSchema {}

impl Use for ForSchema {
    const AT: usize = 0;
    const NAMES: bool = true;
}

/// The function that gives the data of a type.
pub type Get = fn() -> &'static Shape;

/// A type on the wire.
pub enum Shape {
    /// A `bool`.
    Bool,
    /// A `float64`.
    Float,
    /// A `string`.
    Str,
    /// A `bytes`.
    Bytes,
    /// A `json`.
    Json,
    /// An `int` of an unsigned type of this many bits. The schema has its maximum only when the
    /// second says so.
    Unsigned(u32, bool),
    /// An `int` of a signed type of this many bits.
    Signed(u32),
    /// An `Option`. The second says that null is a value of the type inside, so that no nullable
    /// holds it.
    Option(Get, bool),
    /// An `array` of any length.
    List(Get),
    /// An `array` of this length.
    Fixed(Get, usize),
    /// A `map`.
    Map(Get),
    /// A type that is another one on the wire.
    Wrapper(Option<&'static Name>, &'static Wrapper),
    /// A `struct`.
    Struct(Option<&'static Name>, &'static Record),
    /// An `enum` of these members.
    Members(Option<&'static Name>, &'static [&'static str]),
    /// A `union`.
    Union(Option<&'static Name>, &'static Union),
    /// A `oneOf`.
    OneOf(Option<&'static Name>, &'static [Variant]),
}

impl Shape {
    /// Whether the type is an `Option`, and then whether null is a value of the type inside.
    pub(super) fn null(&self) -> Option<bool> {
        match self {
            Shape::Option(_, own) => Some(*own),
            Shape::Wrapper(_, wrapper) if wrapper.field => (wrapper.inner)().null(),
            _ => None,
        }
    }
}

/// What a type is called and what tells it from others of that name.
pub struct Name {
    /// The name as a definition.
    pub text: &'static str,
    /// The [`Encode::Identity`] of the type.
    pub id: fn() -> TypeId,
    /// There when the type says its name itself.
    pub said: Option<&'static Said>,
}

/// The identity of a type, for [`Name::id`].
pub fn identity<T: Encode>() -> TypeId {
    TypeId::of::<T::Identity>()
}

/// A type that is another one on the wire.
pub struct Wrapper {
    /// The other one.
    pub inner: Get,
    /// Whether it is the only field of the type. A struct that has such a type in a field has the
    /// other one there.
    pub field: bool,
}

/// The travelling fields of a struct, in wire order.
pub struct Record {
    /// Their names.
    pub names: &'static [&'static str],
    /// Their types.
    pub types: &'static [Get],
    /// Their flags.
    pub table: &'static Table,
}

/// An enum with a tag.
pub struct Union {
    /// The field that names the variant.
    pub tag: &'static str,
    /// The field that holds the variant, or nothing when its fields stand beside the tag.
    pub content: &'static str,
    /// The names of the variants.
    pub names: &'static [&'static str],
    /// The variants.
    pub variants: &'static [Variant],
}

/// What a variant holds.
pub enum Variant {
    /// Nothing.
    Unit,
    /// A value of this type.
    One(Get),
    /// Fields of its own.
    Record(&'static Record),
}

/// The types of the travelling fields, in wire order, from those of each part: one for a field, none
/// for a hidden one and all of a flattened struct. Keep in step with
/// [`names`](super::table::names).
pub const fn types<const N: usize>(parts: &[Part], given: &[&'static [Get]]) -> [Get; N] {
    fn none() -> &'static Shape {
        &Shape::Bool
    }
    let mut out = [none as Get; N];
    let (mut n, mut i) = (0, 0);
    while i < parts.len() {
        match &parts[i] {
            Part::Field(..) => {
                out[n] = given[i][0];
                n += 1;
            }
            Part::Hidden(_) => {}
            Part::Flat(names, _) => {
                let mut k = 0;
                while k < names.len() {
                    if !taken(parts, names[k]) {
                        out[n] = given[i][k];
                        n += 1;
                    }
                    k += 1;
                }
            }
        }
        i += 1;
    }
    out
}
