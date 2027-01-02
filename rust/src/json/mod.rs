//! JSON text straight from Rust types and back, without serde (feature `json`).
//!
//! `#[derive(WriteJson)]` and `#[derive(ReadJson)]`, of the feature `derive`, take the
//! `#[serde(...)]` attributes of a type and give what `serde_json` gives for it: [`to_string`] writes
//! the same text to the byte, and [`from_str`] reads the same texts as the same values and refuses
//! the same ones. Neither goes through a value without a type, and neither needs serde.
//!
#![cfg_attr(feature = "derive", doc = "```")]
#![cfg_attr(not(feature = "derive"), doc = "```ignore")]
//! use hyperfly_core::json::{from_str, to_string, ReadJson, WriteJson};
//! use hyperfly_core::ErrorCode;
//!
//! #[derive(WriteJson, ReadJson)]
//! #[serde(rename_all = "camelCase")]
//! struct Page {
//!     title: String,
//!     #[serde(default, skip_serializing_if = "Vec::is_empty")]
//!     line_widths: Vec<f32>,
//! }
//!
//! let page: Page = from_str(r#"{"title": "Notes", "lineWidths": [0.1, 2]}"#)?;
//! assert_eq!(to_string(&page), r#"{"title":"Notes","lineWidths":[0.1,2.0]}"#);
//!
//! // An error names the path, what is wrong, and the line and column.
//! let error = from_str::<Page>(r#"{"title": "Notes", "lineWidths": [null]}"#).err().unwrap();
//! assert_eq!(error.code(), ErrorCode::Type);
//! let words = "$.lineWidths[0]: expected a number, found null at line 1 column 35";
//! assert_eq!(error.message(), words);
//! # Ok::<(), hyperfly_core::Error>(())
//! ```
//!
//! A type may derive these beside [`Typed`](crate::typed::Typed) and beside the derives of serde.
//! An attribute that the derives do not know stops the build, so no attribute is passed over.
//!
//! # Attributes
//!
//! Known are `rename`, `rename_all`, `rename_all_fields`, `alias`, `default`, `skip`,
//! `skip_serializing`, `skip_deserializing`, `skip_serializing_if`, `deny_unknown_fields`, `flatten`,
//! `tag`, `content`, `untagged`, `other`, `transparent`, `from`, `try_from`, `into`, `remote`,
//! `variant_identifier`, `with`, `serialize_with` and `deserialize_with`.
//!
//! `#[json(...)]` takes the same words and counts for more than `#[serde(...)]`. It is there for
//! functions, which are others than those for serde:
//!
//! - `#[json(serialize_with = "path")]` names a `fn(&T, &mut String)` that writes the value.
//! - `#[json(deserialize_with = "path")]` names a
//!   `fn(&mut TextReader<'_>) -> Result<T, Refused>`. See [`TextReader`].
//! - `#[json(with = "module")]` names a module that has both, as `write_json` and `read_json`.
//! - `#[json(crate = "path")]` on a type says where `hyperfly_core` is.
//!
//! And it has three words of its own, for fields with a name. They take the place of a function that
//! serde needs for the same, so `#[serde(deserialize_with = "...")]` may stay beside them:
//!
//! - `#[json(or_missing)]`: **a value that does not fit counts as not there.** An `Option` is `None`
//!   then, and a field with a `default` has its default. Without either the word does not compile. Null
//!   fits an `Option`, and a list does not fit a struct or another type that is an object. What does
//!   not fit still has to be JSON, and a field that is there twice is an error.
//! - `#[json(keep_null)]` on an `Option<Option<T>>`, as in `#[hyperfly(keep_null)]`: `None` is a field
//!   that is not there, and `Some(None)` is null, in both directions. So `None` is not written. In an
//!   `Option<serde_json::Value>` null is `Value::Null`, and where the type inside has no null, null is
//!   an error.
//! - `#[json(required)]` on an `Option`, as in `#[hyperfly(required)]`: the field has to be there, and
//!   may be null.
//!
//! `#[json(or_missing, keep_null)]` tells null from a value that does not fit and from a field that is
//! not there, which are both `None`.
//!
//! These stop the build, although serde knows them or compiles them:
//!
//! - `bound`, `borrow`, `expecting`, `getter`, and a `tag` on a struct. A type parameter needs
//!   `ReadJson` or `WriteJson` where a field is of its type; any other bound stands in the declaration
//!   of the type.
//! - Two fields or variants that read under the same name, a field or the content with the name of the
//!   tag, and an `Option` or a list as the value of a variant behind a `tag`.
//! - `skip_serializing` on a variant, which serde refuses while it writes.
//! - A function on a flattened field, or on the value of a variant behind a `tag`.
//! - A type of the standard library that has no reader or writer here, such as `PathBuf`, `i128` and
//!   `u128`, and keys of a map that are neither strings nor integers.
//!
//! # Errors
//!
//! An error is the [`Error`](crate::Error) of this crate. [`code`](crate::Error::code) is
//! [`Syntax`](crate::ErrorCode::Syntax) where the text is no JSON, and otherwise says what is wrong
//! with the value: [`Type`](crate::ErrorCode::Type), [`Range`](crate::ErrorCode::Range),
//! [`Required`](crate::ErrorCode::Required), [`Unknown`](crate::ErrorCode::Unknown),
//! [`Duplicate`](crate::ErrorCode::Duplicate) or [`Depth`](crate::ErrorCode::Depth). A text may be wrong
//! in several ways, and the error says the one that was met first: `[` read as a `String` is a list,
//! and only as a list a text that ends too early.
//! [`message`](crate::Error::message) has the form
//! `$.path[0]: what is wrong at line 1 column 1`. The place is where the wrong value begins, or the
//! object that lacks a field, and columns are counted in characters. The words are not those of
//! `serde_json` and may change.
//!
//! # Text from others
//!
//! Any text gives a value or an error. Lists and objects may nest 127 levels deep, as in
//! `serde_json`, and [`from_str_with_depth`] takes another number. Reading takes time in proportion to
//! the text, except for untagged enums that contain themselves: each variant that fits only up to
//! something further in is read again, so the time can double with every level, as it does in serde.
//! And as in serde, an untagged enum with a variant that holds the enum and nothing else, `V(Box<Self>)`,
//! never ends and overflows the stack.

#[cfg(test)]
mod counters;
mod reader;
mod record;
mod refusal;
#[cfg(feature = "serde_json")]
mod serde_values;
mod types;
mod value;
mod writer;

#[cfg(all(test, feature = "derive", feature = "indexmap", feature = "serde_json"))]
mod tests;

#[cfg(feature = "derive")]
pub use hyperfly_derive::{ReadJson, WriteJson};
pub use reader::{Kind, TextReader};
pub use refusal::Refused;

use crate::Result;
use record::{Fields, Shape};

/// What the code of `#[derive(WriteJson)]` and `#[derive(ReadJson)]` calls.
#[doc(hidden)]
pub mod derive {
    pub use super::reader::TextReader;
    pub use super::record::{
        apart, must_be_there, read_record, write_record, Absent, Adjacent, Choice, Fields,
        NoReader, Rest, Shape, WriteFields,
    };
    pub use super::refusal::Refused;
    pub use super::writer::Record;
    pub use super::{ReadJson, WriteJson};
}

/// How deep lists and objects may nest where the caller does not say, as in `serde_json`.
const DEPTH: u32 = 127;

/// A value that is written as JSON. `#[derive(WriteJson)]` implements it from the `#[serde(...)]`
/// attributes of a type.
pub trait WriteJson {
    /// Writes the value behind what is in `out`.
    fn write_json(&self, out: &mut String);
}

/// A value that is read from JSON. `#[derive(ReadJson)]` implements it from the `#[serde(...)]`
/// attributes of a type.
///
/// Written by hand it is [`read`](Self::read_json) alone. Such a type stands everywhere but in a flattened
/// field and as the value of a variant behind a `tag`.
pub trait ReadJson: Sized {
    /// Reads the value that stands next, and leaves the reader behind it.
    fn read_json(r: &mut TextReader<'_>) -> std::result::Result<Self, Refused>;

    /// The fields, where the type is an object.
    #[doc(hidden)]
    const SHAPE: &'static Shape = &Shape::UNKNOWN;

    /// Whether the type is an object and reads from a list as well, by the position of its fields.
    #[doc(hidden)]
    const BY_POSITION: bool = false;

    /// Reads the type from the fields of an object around it.
    #[doc(hidden)]
    fn read_fields(fields: &mut Fields<'_, '_>) -> std::result::Result<Self, Refused> {
        Err(fields.refuse("the type has no fields"))
    }

    /// What a field reads as when the text does not have it.
    #[doc(hidden)]
    fn absent() -> Option<Self> {
        None
    }
}

/// The JSON text of a value. [`WriteJson::write_json`] adds it to a `String` that is there.
pub fn to_string<T: WriteJson + ?Sized>(value: &T) -> String {
    let mut out = String::new();
    value.write_json(&mut out);
    out
}

/// Reads a value from JSON text that holds nothing else. Lists and objects may nest 127 levels deep.
pub fn from_str<T: ReadJson>(text: &str) -> Result<T> {
    from_str_with_depth(text, DEPTH)
}

/// [`from_str`] for lists and objects that nest up to `depth` levels.
///
/// Every level takes stack, and how much depends on the types and the compiler. A thread that the
/// standard library starts has 2 MB, and WebAssembly has 1 MB unless it is linked with more. Before
/// you raise the number, try your deepest text on your smallest stack.
pub fn from_str_with_depth<T: ReadJson>(text: &str, depth: u32) -> Result<T> {
    let mut r = TextReader::new(text, depth);
    let value = T::read_json(&mut r).and_then(|value| r.end().map(|()| value));
    value.map_err(|_| r.into_error())
}
