//! What a type is, as constant data: one [`Shape`] for each type, which leads to those of the types
//! inside it. The derive writes it, and the functions that go through it exist once, whatever the
//! number of types.
//!
//! The data of a type is reached through a function, so that the type can contain itself, and a
//! program that never calls one carries neither the data nor the names.

use super::schema::Said;
use super::table::{taken, Part, Table, NEEDED, OPTIONAL};
use super::Encode;
use std::any::TypeId;

/// What a program needs the data for. It carries only what that takes.
pub trait Use: 'static {
    /// The place of this use in [`Fields::TYPES`](super::Fields::TYPES).
    const AT: usize;
    /// Whether it is the schema, which takes the names of types and what tells them apart. Any other
    /// use takes what serde says about the JSON.
    const SCHEMA: bool;
}

/// Building the schema.
pub enum ForSchema {}

impl Use for ForSchema {
    const AT: usize = 0;
    const SCHEMA: bool = true;
}

/// Going to and from values that have no type.
pub enum ForValue {}

impl Use for ForValue {
    const AT: usize = 1;
    const SCHEMA: bool = false;
}

/// The function that gives the data of a type.
pub type Get = fn() -> &'static Shape;

/// A type on the wire.
pub enum Shape {
    /// A `bool`.
    Bool,
    /// A `float64`.
    Float,
    /// A `float64` that is an `f32` in Rust.
    Single,
    /// A `float64` that is an integer or a float in Rust.
    Number,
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
    /// An `enum` of these members. The last is the number of the one with serde's `other`, or
    /// [`NONE`].
    Members(Option<&'static Name>, &'static [&'static str], usize),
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
            Shape::Wrapper(
                _,
                Wrapper {
                    kind: Kind::Via, ..
                },
            ) => None,
            Shape::Wrapper(_, wrapper) => (wrapper.inner)().null(),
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
    /// What it is to the type.
    pub kind: Kind,
}

/// What the other type is to a [`Wrapper`].
#[derive(Clone, Copy)]
pub enum Kind {
    /// What the type is converted to and from.
    Via,
    /// The only field of the type. A struct that has such a type in a field has the other one there.
    Field,
    /// The same, for a struct field that serde asks for although it can be an `Option`.
    Asked,
    /// The type itself, in a field that has no null in a schema because its default is taken for one.
    /// The function says whether it is.
    Default(fn() -> bool),
}

/// The number of something that is not there.
pub const NONE: usize = usize::MAX;
/// Of a [`Record`]: an object with a field of any other name is refused.
pub const CLOSED: u8 = 1;
/// Of a [`Record`]: serde also reads it from a list, where its place allows that.
pub const LISTED: u8 = 2;

/// The travelling fields of a struct, in wire order.
pub struct Record {
    /// Their names.
    pub names: &'static [&'static str],
    /// Their types.
    pub types: &'static [Get],
    /// Their flags.
    pub table: &'static Table,
    /// The fields that serde knows and that do not travel: their names, and how many travelling ones
    /// stand before each.
    pub hidden: &'static [(&'static str, u16)],
    /// How serde reads it: [`CLOSED`] and [`LISTED`].
    pub rules: u8,
    /// How many elements serde needs in a list. Every later field has a default.
    pub least: u16,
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
    /// What it is in JSON.
    pub form: Form,
    /// The number of the variant with serde's `other`, or [`NONE`].
    pub other: usize,
    /// Whether an object with anything beside the tag and the content is refused.
    pub closed: bool,
}

/// What an enum with data is in JSON.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Form {
    /// The fields of the variant, and the tag as one more.
    Internal,
    /// The tag and the content.
    Adjacent,
    /// The name of the variant, or an object with that name and what the variant holds.
    External,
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

/// The data of a type that stands in a struct field without a serde default. serde takes a missing
/// field for `None` only when its type is an `Option` itself, and not a struct of one.
pub const fn asked<T: Encode, U: Use>() -> Get {
    match T::HYPERFLY_ASKED && !U::SCHEMA {
        true => always::<T, U>,
        false => T::hyperfly_shape::<U>,
    }
}

/// The data of a type whose field serde asks for in any case.
pub fn always<T: Encode, U: Use>() -> &'static Shape {
    const {
        &Shape::Wrapper(
            None,
            const {
                &Wrapper {
                    inner: T::hyperfly_shape::<U>,
                    kind: Kind::Asked,
                }
            },
        )
    }
}

/// The data of a struct field that travels as a `W`, which the type of the field may refuse. A schema
/// has the `W` alone.
pub const fn converted<W: Encode, U: Use>() -> Get {
    match U::SCHEMA {
        true => W::hyperfly_shape::<U>,
        false => refusing::<W, U>,
    }
}

/// The data of an optional field that travels as a `W`.
pub const fn converted_option<W: Encode, U: Use>() -> Get {
    fn option<W: Encode, U: Use>() -> &'static Shape {
        const { &Shape::Option(refusing::<W, U>, W::OWN_NULL) }
    }
    match U::SCHEMA {
        true => Option::<W>::hyperfly_shape::<U>,
        false => option::<W, U>,
    }
}

fn refusing<W: Encode, U: Use>() -> &'static Shape {
    const {
        &Shape::Wrapper(
            None,
            const {
                &Wrapper {
                    inner: W::hyperfly_shape::<U>,
                    kind: Kind::Via,
                }
            },
        )
    }
}

/// The types of the travelling fields, in wire order, from those of each part: one for a field, none
/// for a hidden one and all of a flattened struct. Keep in step with
/// [`names`](super::table::names).
///
/// serde never fills a field of a flattened struct whose name `T` has as well. When it is a
/// required one, `T` has no JSON, and a program that asks for it does not compile.
pub const fn types<T, U: Use, const N: usize>(
    parts: &[Part],
    given: &[&'static [Get]],
) -> [Get; N] {
    fn none() -> &'static Shape {
        &Shape::Bool
    }
    #[allow(clippy::extra_unused_type_parameters)] // The message of the compiler names `T`.
    fn refused<T, U: Use>() -> &'static Shape {
        const {
            assert!(
                U::SCHEMA,
                "a field has the name of a required one of a flattened struct, so there is no JSON that serde reads as this type"
            )
        };
        &Shape::Bool
    }
    let mut out = [none as Get; N];
    let (mut n, mut i, mut hidden) = (0, 0, false);
    while i < parts.len() {
        match &parts[i] {
            Part::Field(..) => {
                out[n] = given[i][0];
                n += 1;
            }
            Part::Hidden(_) => {}
            Part::Flat(names, table) => {
                let mut k = 0;
                while k < names.len() {
                    if !taken(parts, names[k]) {
                        out[n] = given[i][k];
                        n += 1;
                    } else if table.entries[k] & (OPTIONAL | NEEDED) != OPTIONAL {
                        hidden = true;
                    }
                    k += 1;
                }
            }
        }
        i += 1;
    }
    if hidden && !U::SCHEMA && N > 0 {
        out[0] = refused::<T, U>;
    }
    out
}
