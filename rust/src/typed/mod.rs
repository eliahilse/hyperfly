//! Rust types that read and write [`Plan::Pooled`](crate::Plan::Pooled) bodies directly, without
//! a [`Value`](crate::Value) in between.
//!
//! `#[derive(Typed)]` (feature `derive`) reads the serde attributes a type already has, so its
//! schema carries the names and optional fields of its JSON. One shared reader and one shared
//! writer do the work; a type adds only the code that reaches its fields. That keeps a program
//! with many types small, which matters most in WebAssembly.
//!
#![cfg_attr(feature = "derive", doc = "```")]
#![cfg_attr(not(feature = "derive"), doc = "```ignore")]
//! use hyperfly_core::typed::{Typed, TypedCodec};
//! use hyperfly_core::Limits;
//!
//! #[derive(Typed, Debug, PartialEq)]
//! #[serde(tag = "kind", rename_all = "camelCase")]
//! enum Block {
//!     Paragraph(Paragraph),
//!     PageBreak,
//! }
//!
//! #[derive(Typed, Debug, PartialEq)]
//! #[serde(rename_all = "camelCase")]
//! struct Paragraph {
//!     plain_text: String,
//!     #[serde(default, skip_serializing_if = "Vec::is_empty")]
//!     children: Vec<Block>,
//!     #[serde(flatten)]
//!     place: Place,
//!     /// Not in the schema: a paragraph that is read has the default here.
//!     #[hyperfly(skip)]
//!     cached_width: f64,
//! }
//!
//! #[derive(Typed, Debug, PartialEq)]
//! struct Place {
//!     page: u32,
//!     #[serde(skip_serializing_if = "Option::is_none")]
//!     column: Option<u32>,
//! }
//!
//! fn main() -> Result<(), hyperfly_core::Error> {
//!     let codec = TypedCodec::<Vec<Block>>::new(Limits::default())?;
//!     let blocks = vec![
//!         Block::Paragraph(Paragraph {
//!             plain_text: "Notes".into(),
//!             children: vec![Block::PageBreak],
//!             place: Place { page: 3, column: None },
//!             cached_width: 0.0,
//!         }),
//!         Block::PageBreak,
//!     ];
//!     assert_eq!(codec.decode(&codec.encode(&blocks)?)?, blocks);
//!
//!     // The schema for a peer in another language, here a union that contains itself.
//!     println!("{:?}", TypedCodec::<Vec<Block>>::schema());
//!     Ok(())
//! }
//! ```

mod codec;
#[doc(hidden)]
pub mod derive;
mod free;
mod from_value;
#[cfg(feature = "serde_json")]
mod json;
mod read;
mod schema;
mod shape;
mod strings;
mod table;
mod to_value;
mod types;
mod untyped;
mod view;
mod walk;
mod write;

pub use codec::TypedCodec;
pub use from_value::{from_value, from_value_with_depth};
pub use to_value::{to_value, to_value_with_depth};
pub use types::{Bytes, Key};
pub use untyped::Untyped;
pub use walk::{hash, same, walk, Event};

#[cfg(feature = "derive")]
pub use hyperfly_derive::{Encode, Typed};

use read::Reader;
use shape::{Get, Shape, Use};
use table::Table;
use view::{Entries, Items, Ref, Struct};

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

/// A type with a schema that writes itself.
///
/// Everything that is [`Typed`] is `Encode` as well. `#[derive(Encode)]` is for a type that is only
/// written: it may borrow what it holds, and it has no code that reads.
///
#[cfg_attr(feature = "derive", doc = "```")]
#[cfg_attr(not(feature = "derive"), doc = "```ignore")]
/// use hyperfly_core::typed::{Encode, Typed, TypedCodec};
/// use hyperfly_core::Limits;
///
/// #[derive(Encode)]
/// struct Page<'a> {
///     title: &'a str,
///     lines: &'a [Line],
/// }
///
/// #[derive(Typed, Debug, PartialEq)]
/// struct Line {
///     width: f64,
/// }
///
/// /// The same schema, for the side that reads.
/// #[derive(Typed)]
/// struct OwnedPage {
///     title: String,
///     lines: Vec<Line>,
/// }
///
/// let lines = [Line { width: 1.5 }];
/// let page = Page { title: "Notes", lines: &lines };
/// let bytes = TypedCodec::<Page>::new(Limits::default())?.encode(&page)?;
/// let read = TypedCodec::<OwnedPage>::new(Limits::default())?.decode(&bytes)?;
/// assert_eq!((read.title.as_str(), &read.lines[..]), ("Notes", &lines[..]));
/// # Ok::<(), hyperfly_core::Error>(())
/// ```
///
/// Like [`Typed`] it is there to be derived and to be named in bounds, not to be implemented by
/// hand.
#[diagnostic::on_unimplemented(
    message = "`{Self}` has no hyperfly schema",
    label = "`Encode` is not implemented for `{Self}`",
    note = "derive `hyperfly_core::typed::Typed` for it, or `Encode` when it is only written; on the field use `#[hyperfly(skip)]` or `#[hyperfly(via = \"Type\")]`",
    note = "a tuple has a schema when its elements are all of one type; use a struct for any other"
)]
pub trait Encode: Sized {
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
    /// Whether serde asks for a struct field of this type although [`Self::MAY_MISS`] says that it
    /// may be missing: a struct of one unnamed `Option`.
    #[doc(hidden)]
    const HYPERFLY_ASKED: bool = false;
    /// Whether the type is an `Option`, so that its `Default` is null for certain. The derive cannot
    /// tell: a type may have that name and be another one, or be one under another name.
    #[doc(hidden)]
    const HYPERFLY_OPTION: bool = false;
    /// The type without its lifetimes, which tells types of one name apart. Two types may share it
    /// when they have the same schema.
    #[doc(hidden)]
    type Identity: 'static;

    /// What the type is, as data.
    #[doc(hidden)]
    fn hyperfly_shape<U: Use>() -> &'static Shape;

    /// The value, to write it.
    #[doc(hidden)]
    fn view(&self) -> Ref<'_>;

    /// The value as a struct field.
    #[doc(hidden)]
    #[inline]
    fn view_field(&self) -> Ref<'_> {
        self.view()
    }

    /// Appends all values of a list at once, or nothing: then they are written one by one.
    #[doc(hidden)]
    #[inline]
    fn write_list(_: &[Self], _: &mut Vec<u8>) -> bool {
        false
    }

    /// How the `None` of an option of this type is written.
    #[doc(hidden)]
    #[inline]
    fn null() -> Ref<'static> {
        Ref::Null
    }
}

/// A type with a schema that reads and writes itself.
///
/// It is there to be derived and to be named in bounds. What an implementation consists of belongs
/// to the derive and changes with it, so it cannot be written by hand; a type of another crate
/// travels through `#[hyperfly(via = "Type")]`.
#[diagnostic::on_unimplemented(
    message = "`{Self}` cannot be read from a hyperfly message",
    label = "`Typed` is not implemented for `{Self}`",
    note = "derive `hyperfly_core::typed::Typed` for it, or on the field use `#[hyperfly(skip)]` or `#[hyperfly(via = \"Type\")]`",
    note = "a type that borrows can only be written; derive `Encode` for whatever holds it"
)]
pub trait Typed: Encode + 'static {
    /// Whether [`Self::read`] relies on a blank value. Every other type replaces what is there.
    #[doc(hidden)]
    const NEEDS_BLANK: bool = false;
    /// One more than the blank values nested in a blank value of this type. A type whose blank
    /// value would contain itself has no such number, which stops the build instead of the stack.
    #[doc(hidden)]
    const BLANK_DEPTH: usize = 1;

    /// A value to read into: empty, zero or one of the variants. It reaches the caller of a codec
    /// only in fields that do not travel.
    #[doc(hidden)]
    fn blank() -> Self;

    /// Reads a value over `self`.
    #[doc(hidden)]
    fn read(&mut self, reader: &mut Reader<'_>);

    /// Reads a value.
    #[doc(hidden)]
    #[inline]
    fn take(reader: &mut Reader<'_>) -> Self {
        let mut value = Self::blank();
        value.read(reader);
        value
    }

    /// Reads a value onto the end of a list: a large one where it stays, which saves moving it.
    #[doc(hidden)]
    #[inline]
    fn push(list: &mut Vec<Self>, reader: &mut Reader<'_>) {
        if Self::NEEDS_BLANK {
            list.push(Self::blank());
            if let Some(value) = list.last_mut() {
                value.read(reader);
            }
        } else {
            list.push(Self::take(reader));
        }
    }

    /// Reads the elements of a list.
    #[doc(hidden)]
    #[inline]
    fn read_list(list: &mut Vec<Self>, count: usize, reader: &mut Reader<'_>) {
        types::read_each(list, count, reader);
    }

    /// Reads all values of an array at once. If it cannot, it has read nothing, and they are read
    /// one by one.
    #[doc(hidden)]
    #[inline]
    fn read_array(_: &mut [Self], _: &mut Reader<'_>) -> bool {
        false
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
}

/// An [`Encode`] struct with named fields, which can be flattened into another and be a variant of
/// a tagged enum.
#[doc(hidden)]
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not a struct with a hyperfly schema",
    label = "only a struct with named fields that derives `Typed` or `Encode` can be flattened or be a variant of a tagged enum"
)]
pub trait Fields: Encode {
    /// The names of the travelling fields, in wire order.
    #[doc(hidden)]
    const NAMES: &'static [&'static str];
    /// The travelling fields.
    #[doc(hidden)]
    const TABLE: &'static Table;
    /// The types of the travelling fields, in wire order, for each [`Use`].
    #[doc(hidden)]
    const TYPES: [&'static [Get]; 2];
    /// The value as a struct.
    #[doc(hidden)]
    fn as_struct(&self) -> &dyn Struct;
}

/// A struct that is read one field at a time, which is what flattening it takes.
#[doc(hidden)]
#[diagnostic::on_unimplemented(
    message = "`{Self}` cannot be read field by field",
    label = "only a struct with named fields that derives `Typed`, or a `Box` of one, can be flattened"
)]
pub trait ReadFields: Fields + Typed {
    /// Reads the field with this index of the table.
    #[doc(hidden)]
    fn read_at(&mut self, index: usize, reader: &mut Reader<'_>);
}

/// What the derive leaves to the compiler, because it depends on other types. Each example is
/// followed by the same code with the mistake corrected, so that it fails for that mistake alone.
///
/// A variant with a field that has the name of the tag:
/// ```compile_fail
/// use hyperfly_core::typed::Typed;
/// #[derive(Typed)]
/// struct Text { kind: String }
/// #[derive(Typed)]
/// #[serde(tag = "kind")]
/// enum Node { Text(Text) }
/// Node::blank();
/// ```
/// ```
/// use hyperfly_core::typed::Typed;
/// #[derive(Typed)]
/// struct Text { text: String }
/// #[derive(Typed)]
/// #[serde(tag = "kind")]
/// enum Node { Text(Text) }
/// Node::blank();
/// ```
/// Untagged variants that JSON cannot tell apart:
/// ```compile_fail
/// use hyperfly_core::typed::Typed;
/// #[derive(Typed)]
/// #[serde(untagged)]
/// enum Id { Whole(i64), Float(f64) }
/// Id::blank();
/// ```
/// ```compile_fail
/// use hyperfly_core::typed::{Bytes, Typed};
/// #[derive(Typed)]
/// #[serde(untagged)]
/// enum Id { Whole(Bytes), Float(String) }
/// Id::blank();
/// ```
/// ```compile_fail
/// use hyperfly_core::typed::Typed;
/// #[derive(Typed)]
/// #[serde(untagged)]
/// enum Id { Whole(Option<String>), Float(f64) }
/// Id::blank();
/// ```
/// ```
/// use hyperfly_core::typed::Typed;
/// #[derive(Typed)]
/// #[serde(untagged)]
/// enum Id { Whole(String), Float(f64) }
/// Id::blank();
/// ```
/// Two flattened structs with a field of the same name:
/// ```compile_fail
/// use hyperfly_core::typed::Typed;
/// #[derive(Typed)]
/// struct A { id: u8 }
/// #[derive(Typed)]
/// struct B { id: u8 }
/// #[derive(Typed)]
/// struct Both { #[serde(flatten)] a: A, #[serde(flatten)] b: B }
/// Both::blank();
/// ```
/// ```
/// use hyperfly_core::typed::Typed;
/// #[derive(Typed)]
/// struct A { id: u8 }
/// #[derive(Typed)]
/// struct B { name: u8 }
/// #[derive(Typed)]
/// struct Both { #[serde(flatten)] a: A, #[serde(flatten)] b: B }
/// Both::blank();
/// ```
/// Flattening a map, whose names no schema can list:
/// ```compile_fail
/// use hyperfly_core::typed::Typed;
/// use std::collections::BTreeMap;
/// #[derive(Typed)]
/// struct Open { #[serde(flatten)] rest: BTreeMap<String, u8> }
/// ```
/// ```
/// use hyperfly_core::typed::Typed;
/// use std::collections::BTreeMap;
/// #[derive(Typed)]
/// struct Open { rest: BTreeMap<String, u8> }
/// ```
/// A blank value that would contain itself:
/// ```compile_fail
/// use hyperfly_core::typed::Typed;
/// #[derive(Typed)]
/// #[serde(tag = "op")]
/// enum Tree { Not { of: Box<Other> }, Leaf { size: Size } }
/// #[derive(Typed)]
/// struct Other { tree: Tree }
/// #[derive(Typed)]
/// struct Size { width: f64 }
/// Tree::blank();
/// ```
/// ```
/// use hyperfly_core::typed::Typed;
/// #[derive(Typed)]
/// #[serde(tag = "op")]
/// enum Tree { Not { of: Box<Other> }, #[hyperfly(blank)] Leaf { size: Size } }
/// #[derive(Typed)]
/// struct Other { tree: Tree }
/// #[derive(Typed)]
/// struct Size { width: f64 }
/// Tree::blank();
/// ```
/// An option of an option, whose two nulls are one in JSON:
/// ```compile_fail
/// use hyperfly_core::typed::Typed;
/// #[derive(Typed)]
/// struct Twice { value: Vec<Option<Option<u8>>> }
/// hyperfly_core::typed::TypedCodec::<Twice>::schema();
/// ```
/// ```
/// use hyperfly_core::typed::Typed;
/// #[derive(Typed)]
/// struct Twice { value: Vec<Option<u8>> }
/// hyperfly_core::typed::TypedCodec::<Twice>::schema();
/// ```
/// The same as a field, however the field is left out:
/// ```compile_fail
/// use hyperfly_core::typed::{Typed, TypedCodec};
/// #[derive(Typed)]
/// struct Twice { value: Option<Option<u8>> }
/// TypedCodec::<Twice>::with_fingerprint([0; 16], hyperfly_core::Limits::default()).decode(&[]);
/// ```
/// ```compile_fail
/// use hyperfly_core::typed::{Typed, TypedCodec};
/// #[derive(Typed)]
/// struct Twice {
///     #[serde(default, skip_serializing_if = "Option::is_none")]
///     value: Option<Option<u8>>,
/// }
/// TypedCodec::<Twice>::with_fingerprint([0; 16], hyperfly_core::Limits::default()).decode(&[]);
/// ```
/// ```compile_fail
/// use hyperfly_core::typed::{Typed, TypedCodec};
/// #[derive(Typed)]
/// struct Maybe(Option<u8>);
/// #[derive(Typed)]
/// struct Twice { value: Option<Maybe> }
/// TypedCodec::<Twice>::with_fingerprint([0; 16], hyperfly_core::Limits::default()).decode(&[]);
/// ```
/// ```
/// use hyperfly_core::typed::{Typed, TypedCodec};
/// #[derive(Typed)]
/// struct Maybe(Option<u8>);
/// #[derive(Typed)]
/// struct Twice {
///     #[serde(default, skip_serializing_if = "Option::is_none")]
///     value: Option<u8>,
///     maybe: Maybe,
/// }
/// TypedCodec::<Twice>::with_fingerprint([0; 16], hyperfly_core::Limits::default()).decode(&[]);
/// ```
/// `keep_null` on an option that has one null:
/// ```compile_fail
/// use hyperfly_core::typed::{Typed, TypedCodec};
/// #[derive(Typed)]
/// struct Change { #[hyperfly(keep_null)] value: Option<u8> }
/// TypedCodec::<Change>::schema();
/// ```
/// ```compile_fail
/// use hyperfly_core::typed::Typed;
/// #[derive(Typed)]
/// struct Change { #[hyperfly(keep_null)] value: Vec<Option<u8>> }
/// ```
/// ```
/// use hyperfly_core::typed::{Typed, TypedCodec};
/// #[derive(Typed)]
/// struct Change { #[hyperfly(keep_null)] value: Option<Option<u8>> }
/// TypedCodec::<Change>::schema();
/// ```
/// `keep_null` below a pointer, where a missing field has no `None`:
/// ```compile_fail
/// use hyperfly_core::typed::{Typed, TypedCodec};
/// #[derive(Typed)]
/// struct Change { #[hyperfly(keep_null)] value: Box<Option<Option<u8>>> }
/// TypedCodec::<Change>::schema();
/// ```
/// ```
/// use hyperfly_core::typed::{Typed, TypedCodec};
/// #[derive(Typed)]
/// struct Change { #[hyperfly(keep_null)] value: Option<Box<Option<u8>>> }
/// TypedCodec::<Change>::schema();
/// ```
/// A tuple of several types:
/// ```compile_fail
/// use hyperfly_core::typed::Typed;
/// #[derive(Typed)]
/// struct Row { cell: (u32, String) }
/// ```
/// ```compile_fail
/// use hyperfly_core::typed::Typed;
/// #[derive(Typed)]
/// #[serde(tag = "kind", content = "value")]
/// enum Row { Cell(u32, String) }
/// ```
/// ```
/// use hyperfly_core::typed::Typed;
/// #[derive(Typed)]
/// struct Row { cell: (u32, u32) }
/// #[derive(Typed)]
/// #[serde(tag = "kind", content = "value")]
/// enum Rows { Cell(u32, u32) }
/// ```
/// A shared struct that is flattened, which would have to be filled one field at a time:
/// ```compile_fail
/// use hyperfly_core::typed::Typed;
/// use std::sync::Arc;
/// #[derive(Typed)]
/// struct Place { page: u32 }
/// #[derive(Typed)]
/// struct Note { #[serde(flatten)] place: Arc<Place> }
/// ```
/// ```
/// use hyperfly_core::typed::Typed;
/// #[derive(Typed)]
/// struct Place { page: u32 }
/// #[derive(Typed)]
/// struct Note { #[serde(flatten)] place: Box<Place> }
/// ```
/// Reading a type that is only written, by itself or in a field:
/// ```compile_fail
/// use hyperfly_core::typed::{Encode, TypedCodec};
/// #[derive(Encode)]
/// struct Note { page: u32 }
/// TypedCodec::<Note>::with_fingerprint([0; 16], hyperfly_core::Limits::default()).decode(&[]);
/// ```
/// ```compile_fail
/// use hyperfly_core::typed::{Encode, Typed};
/// #[derive(Encode)]
/// struct Note { page: u32 }
/// #[derive(Typed)]
/// struct Notes { list: Vec<Note> }
/// ```
/// ```
/// use hyperfly_core::typed::{Encode, Typed, TypedCodec};
/// #[derive(Typed)]
/// struct Note { page: u32 }
/// #[derive(Typed)]
/// struct Notes { list: Vec<Note> }
/// #[derive(Encode)]
/// struct Borrowed<'a> { list: &'a [Note] }
/// TypedCodec::<Note>::with_fingerprint([0; 16], hyperfly_core::Limits::default()).decode(&[]);
/// ```
/// What only the compiler can check holds for a type that is only written as well:
/// ```compile_fail
/// use hyperfly_core::typed::{Encode, TypedCodec};
/// #[derive(Encode)]
/// #[serde(untagged)]
/// enum Id<'a> { Whole(i64), Float(&'a f64) }
/// TypedCodec::<Id>::with_fingerprint([0; 16], hyperfly_core::Limits::default()).encode(&Id::Whole(1));
/// ```
/// ```
/// use hyperfly_core::typed::{Encode, TypedCodec};
/// #[derive(Encode)]
/// #[serde(untagged)]
/// enum Id<'a> { Whole(i64), Text(&'a str) }
/// TypedCodec::<Id>::with_fingerprint([0; 16], hyperfly_core::Limits::default()).encode(&Id::Whole(1));
/// ```
/// `required` on a field that is required anyway:
/// ```compile_fail
/// use hyperfly_core::typed::{Typed, TypedCodec};
/// #[derive(Typed)]
/// struct Change { #[hyperfly(required)] value: u8 }
/// TypedCodec::<Change>::schema();
/// ```
/// ```
/// use hyperfly_core::typed::{Typed, TypedCodec};
/// #[derive(Typed)]
/// struct Change { #[hyperfly(required)] value: Option<u8> }
/// TypedCodec::<Change>::schema();
/// ```
/// `blank` on a field that is `None` when it is missing:
/// ```compile_fail
/// use hyperfly_core::typed::{Typed, TypedCodec};
/// fn nine() -> Option<u8> { Some(9) }
/// #[derive(Typed)]
/// struct Change { #[hyperfly(blank = "nine")] value: Option<u8> }
/// TypedCodec::<Change>::schema();
/// ```
/// ```
/// use hyperfly_core::typed::{Typed, TypedCodec};
/// fn nine() -> u8 { 9 }
/// #[derive(Typed)]
/// struct Change { #[hyperfly(blank = "nine")] value: u8 }
/// TypedCodec::<Change>::schema();
/// ```
/// A converted type with nothing to read over:
/// ```compile_fail
/// #[derive(hyperfly_core::typed::Typed, Clone)]
/// #[hyperfly(via = "u8")]
/// struct Level(u8);
/// impl From<Level> for u8 { fn from(level: Level) -> u8 { level.0 } }
/// impl From<u8> for Level { fn from(level: u8) -> Level { Level(level) } }
/// ```
/// ```
/// #[derive(hyperfly_core::typed::Typed, Clone, Default)]
/// #[hyperfly(via = "u8")]
/// struct Level(u8);
/// impl From<Level> for u8 { fn from(level: Level) -> u8 { level.0 } }
/// impl From<u8> for Level { fn from(level: u8) -> Level { Level(level) } }
/// ```
/// The JSON of a struct with a field that hides a required one of a flattened struct, which serde
/// would miss:
/// ```compile_fail
/// use hyperfly_core::typed::{from_value, Typed};
/// #[derive(Typed)]
/// struct Place { id: u32 }
/// #[derive(Typed)]
/// struct Note { id: u32, #[serde(flatten)] place: Place }
/// from_value::<Note>(&hyperfly_core::Value::Null);
/// ```
/// ```
/// use hyperfly_core::typed::{from_value, Typed};
/// #[derive(Typed)]
/// struct Place { id: Option<u32> }
/// #[derive(Typed)]
/// struct Note { id: u32, #[serde(flatten)] place: Place }
/// from_value::<Note>(&hyperfly_core::Value::Null);
/// ```
/// A type of one's own that is called `PhantomData`, which a transparent struct would leave out:
/// ```compile_fail
/// use hyperfly_core::typed::Typed;
/// #[derive(Default)]
/// struct PhantomData(u8);
/// #[derive(Typed)]
/// #[serde(transparent)]
/// struct Id { value: u8, kind: PhantomData }
/// ```
/// ```
/// use hyperfly_core::typed::Typed;
/// use std::marker::PhantomData;
/// #[derive(Typed)]
/// #[serde(transparent)]
/// struct Id { value: u8, kind: PhantomData<String> }
/// ```
#[cfg(all(doctest, feature = "derive"))]
struct CompileFail;
