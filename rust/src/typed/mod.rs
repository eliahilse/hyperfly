//! Rust types that read and write [`Plan::Pooled`](crate::Plan::Pooled) bodies directly, without
//! a [`Value`](crate::Value) in between.
//!
//! `#[derive(Typed)]` (feature `derive`) reads the serde attributes a type already has, so its
//! schema carries the names and optional fields of its JSON. One shared reader and one shared
//! writer do the work; a type adds only the code that reaches its fields. That keeps a program
//! with many types small, which matters most in WebAssembly.

mod codec;
#[doc(hidden)]
pub mod derive;
#[cfg(feature = "serde_json")]
mod json;
mod read;
mod schema;
mod table;
mod types;
mod view;
mod walk;
mod write;

pub use codec::TypedCodec;
pub use read::Reader;
pub use schema::Shapes;
pub use types::{Bytes, Key};
pub use view::{Entries, Items, Ref, Struct, Via};
pub use walk::{hash, same, walk, Event};

#[cfg(feature = "derive")]
pub use hyperfly_derive::Typed;

use crate::ir::{Field, Node};
use table::Table;

/// What tells the variants of a `oneOf` apart: the kind of value a type is in JSON.
#[doc(hidden)]
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Class {
    /// A type that no `oneOf` can hold.
    None,
    Boolean,
    Number,
    String,
    Bytes,
    Array,
    Object,
}

/// A type with a schema that reads and writes itself.
///
/// Derive it. The methods are the plumbing between the derive and the shared code; a type of
/// another crate travels through `#[hyperfly(via = "Type")]` instead of an implementation by hand.
#[diagnostic::on_unimplemented(
    message = "`{Self}` has no hyperfly schema",
    label = "`Typed` is not implemented for `{Self}`",
    note = "derive `hyperfly_core::typed::Typed` for it, or on the field use `#[hyperfly(skip)]` or `#[hyperfly(via = \"Type\")]`"
)]
pub trait Typed: Sized + 'static {
    /// The class of the type as a variant of a `oneOf`.
    #[doc(hidden)]
    const CLASS: Class;
    /// Whether a struct field of this type may be missing without a serde default: an `Option`.
    #[doc(hidden)]
    const MAY_MISS: bool = false;
    /// Whether a null of a struct field of this type needs the field's nullable flag.
    #[doc(hidden)]
    const NULLABLE: bool = false;
    /// Whether the schema of this type admits null by itself, so that no nullable may hold it.
    #[doc(hidden)]
    const OWN_NULL: bool = false;
    /// Whether [`Self::read`] relies on a blank value. Every other type replaces what is there.
    #[doc(hidden)]
    const NEEDS_BLANK: bool = false;
    /// One more than the blank values nested in a blank value of this type. A type whose blank
    /// value would contain itself has no such number, which stops the build instead of the stack.
    #[doc(hidden)]
    const BLANK_DEPTH: usize = 1;

    /// A value to read into: empty, zero or one of the variants. It reaches the caller of a codec
    /// only in fields that do not travel.
    fn blank() -> Self;

    /// The schema of the type.
    fn node(shapes: &mut Shapes) -> Node;

    /// The schema of a struct field of this type, whose flags say what an `Option` would.
    #[doc(hidden)]
    fn field_node(shapes: &mut Shapes) -> Node {
        Self::node(shapes)
    }

    /// Reads a value over `self`.
    fn read(&mut self, reader: &mut Reader<'_>);

    /// Reads a value.
    #[doc(hidden)]
    #[inline]
    fn take(reader: &mut Reader<'_>) -> Self {
        let mut value = Self::blank();
        value.read(reader);
        value
    }

    /// Reads the value of a struct field that is there and not null.
    #[doc(hidden)]
    #[inline]
    fn read_field(&mut self, reader: &mut Reader<'_>) {
        self.read(reader);
    }

    /// Makes a struct field null.
    #[doc(hidden)]
    #[inline]
    fn set_null(&mut self) {}

    /// The value, to write it.
    fn view(&self) -> Ref<'_>;

    /// The value as a struct field.
    #[doc(hidden)]
    #[inline]
    fn view_field(&self) -> Ref<'_> {
        self.view()
    }

    /// Whether the value is the null of a type with [`Self::OWN_NULL`].
    #[doc(hidden)]
    #[inline]
    fn is_null(&self) -> bool {
        false
    }

    /// How the `None` of an option of this type is written.
    #[doc(hidden)]
    #[inline]
    fn null() -> Ref<'static> {
        Ref::Null
    }
}

/// A [`Typed`] struct with named fields, which can be flattened into another and be a variant of
/// a tagged enum.
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not a struct with a hyperfly schema",
    label = "only a struct with named fields that derives `Typed` can be flattened or be a variant of a tagged enum"
)]
pub trait Fields: Typed {
    /// The names of the travelling fields, in wire order.
    #[doc(hidden)]
    const NAMES: &'static [&'static str];
    /// The travelling fields.
    #[doc(hidden)]
    const TABLE: &'static Table;
    /// The schema of the travelling fields.
    #[doc(hidden)]
    fn fields(shapes: &mut Shapes) -> Vec<Field>;
    /// Reads the field with this index of the table.
    #[doc(hidden)]
    fn read_at(&mut self, index: usize, reader: &mut Reader<'_>);
    /// The value as a struct.
    #[doc(hidden)]
    fn as_struct(&self) -> &dyn Struct;
}
