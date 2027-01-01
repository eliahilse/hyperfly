//! The writing side of a type: a value shows itself as a [`Ref`], and the encoder and the
//! walkers of [`super::walk`] go through those.

use super::table::Table;

/// One value, as the wire sees it.
#[non_exhaustive]
#[derive(Clone, Copy)]
pub enum Ref<'a> {
    /// An optional field that is not there.
    Absent,
    /// A null: of a nullable field, or of a nullable node.
    Null,
    /// A `bool`.
    Bool(bool),
    /// An `int` with a `min` of 0.
    Unsigned(u64),
    /// An `int` without a `min`.
    Signed(i64),
    /// A `float64`.
    Float(f64),
    /// A `string`.
    Str(&'a str),
    /// A `bytes`.
    Bytes(&'a [u8]),
    /// The index of an `enum` member.
    Member(u32),
    /// The value inside a nullable node, as the only item.
    Some(&'a dyn Items),
    /// An `array` without a declared length.
    List(&'a dyn Items),
    /// An `array` with a declared length.
    Fixed(&'a dyn Items),
    /// A `struct`.
    Struct(&'a dyn Struct),
    /// A `union`: the index of the variant and its struct.
    Union(u32, &'a dyn Struct),
    /// A `oneOf`: the index of the variant and its value, as the only item.
    OneOf(u32, &'a dyn Items),
    /// A `map`.
    Map(&'a dyn Entries),
    /// A value that travels as another type, with the number to ask for it.
    Via(&'a dyn Via, usize),
    /// A value of a type that has no place in its schema, such as a variant serde skips.
    Unfit,
    /// The value of a map entry whose key has been there before.
    Twice,
    /// A null of a field that has no place for it in a message.
    Lost,
    /// A `json`, as the only item: `Null`, `Bool`, `Signed` for an integer, `Float` for any other
    /// number, `Str`, `List` or `Map`, whose own items are `Json` again. The encoder refuses
    /// everything else, `Unsigned` and `Unfit` included, which stand for integers outside `i64`.
    Json(&'a dyn Items),
}

/// The fields of a struct.
pub trait Struct {
    /// Which fields travel.
    #[doc(hidden)]
    fn table(&self) -> &'static Table;
    /// The field with this index of the table.
    fn at(&self, index: usize) -> Ref<'_>;
}

/// The elements of an array, or one value.
pub trait Items {
    /// The number of elements.
    fn count(&self) -> usize;
    /// The element at `index`, which is below [`Self::count`].
    fn item(&self, index: usize) -> Ref<'_>;
    /// Appends all elements at once, or nothing: then they are written one by one.
    #[doc(hidden)]
    fn write_list(&self, _: &mut Vec<u8>) -> bool {
        false
    }
}

/// The entries of a map.
pub trait Entries {
    /// The number of entries.
    fn count(&self) -> usize;
    /// Calls `visit` with every entry, in the order of the map, until it returns false.
    fn each(&self, visit: &mut dyn FnMut(&str, Ref<'_>) -> bool);
    /// The value under `key`.
    fn find(&self, key: &str) -> Option<Ref<'_>>;
}

/// The owner of values that travel as another type, made for the time of a call.
pub trait Via {
    /// Calls `visit` with the value of this number as the other type shows it.
    fn with(&self, number: usize, visit: &mut dyn FnMut(Ref<'_>));
}
