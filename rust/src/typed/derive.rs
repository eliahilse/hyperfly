//! What the code of `#[derive(Typed)]` and `#[derive(Encode)]` calls. Not part of the public API.

pub use super::read::Reader;
pub use super::read::{FieldWalk, DONE};
pub use super::schema::Said;
pub use super::shape::{
    asked, converted, converted_option, identity, types, ForSchema, ForValue, Form, Get, Kind,
    Name, Record, Shape, Union, Use, Variant, Wrapper, CLOSED, LISTED, NONE,
};
pub use super::table::{
    count, entries, holds, names, Part, Table, INDEX, NEEDED, NULLABLE, ON_NULL, OPTIONAL,
};
pub use super::view::{Entries, Items, Ref, Struct, Via};
pub use super::{Class, Encode, Fields, ReadFields, Typed};
use crate::wire::ErrorCode;
use std::marker::PhantomData;

/// How a field is written when its type says nothing about it.
#[derive(Clone, Copy)]
pub enum Missing {
    /// It has neither a serde default nor a predicate.
    Never,
    /// It has a default and is always written.
    Default,
    /// It has a predicate that leaves it out, and a default.
    Skipped,
    /// It has a predicate that leaves it out and nothing that says what it reads as then. serde
    /// refuses to read it, unless it is an `Option`.
    Lost,
    /// It is an `Option` that is always there: `None` is null and a missing field is refused.
    Refused,
}

/// What a field that is left out reads as, when its type can be null.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Blank {
    /// Null.
    Null,
    /// The `Default` of the type. That is null for an `Option` and for most other types, and a type
    /// can have another one. The schema takes it for null.
    Default,
    /// Another value, as far as anybody knows.
    Other,
}

/// Whether the `Default` of a type that can be null may be something else.
pub const fn unsure<T: Encode>() -> bool {
    T::NULLABLE && !T::HYPERFLY_OPTION
}

/// The flags of a field of type `T`. `finite` says that a non-finite number is written as null.
pub const fn flags<T: Encode>(missing: Missing, blank: Blank, finite: bool) -> u16 {
    let optional = match missing {
        Missing::Never => T::MAY_MISS,
        Missing::Refused => {
            assert!(
                T::MAY_MISS,
                "`required` is for an `Option`; any other field without a default is required already"
            );
            false
        }
        Missing::Default | Missing::Skipped | Missing::Lost => true,
    };
    // Where a missing field reads as `None`, a `None` its predicate keeps can stay out as well.
    let skipped = matches!(missing, Missing::Skipped | Missing::Lost);
    let null = T::NULLABLE && !(skipped && !matches!(blank, Blank::Other));
    let mut flags = 0;
    if optional {
        flags |= OPTIONAL;
    }
    if matches!(missing, Missing::Lost) && !T::MAY_MISS {
        flags |= NEEDED;
    }
    if null || finite {
        flags |= NULLABLE;
    }
    let certain = match blank {
        Blank::Null => true,
        Blank::Default => !unsure::<T>(),
        Blank::Other => false,
    };
    if (null && !certain) || (finite && !T::NULLABLE) {
        flags |= ON_NULL;
    }
    flags
}

/// The largest of `depths`, plus one.
pub const fn deeper(depths: &[usize]) -> usize {
    let (mut most, mut i) = (0, 0);
    while i < depths.len() {
        if depths[i] > most {
            most = depths[i];
        }
        i += 1;
    }
    most + 1
}

/// Whether an encoder can tell the variants of a `oneOf` apart (plan-pooled-v1 §4.2).
pub const fn distinct(classes: &[Class]) -> bool {
    let mut i = 0;
    while i < classes.len() {
        if matches!(classes[i], Class::None) {
            return false;
        }
        let mut k = 0;
        while k < i {
            let same = classes[k] as u8 == classes[i] as u8;
            let text = matches!(
                (classes[k], classes[i]),
                (Class::String, Class::Bytes) | (Class::Bytes, Class::String)
            );
            if same || text {
                return false;
            }
            k += 1;
        }
        i += 1;
    }
    true
}

/// Reads a field whose value may be a default instead of a blank value.
#[inline]
pub fn refill<T: Typed>(field: &mut T, reader: &mut Reader<'_>) {
    if T::NEEDS_BLANK {
        *field = T::blank();
    }
    field.read_field(reader);
}

/// Reads the struct of a union variant.
#[inline]
pub fn variant<T: Fields + Typed>(reader: &mut Reader<'_>) -> T {
    T::take(reader)
}

/// The index past the fields of a flattened `T`, or `None` for one of its own.
#[inline]
pub fn beyond<T: Fields>(index: usize) -> Option<usize> {
    let span = T::TABLE.span;
    (index & usize::from(INDEX) >= span).then(|| index - span)
}

/// Refuses an option as the type another one travels as: which of the two is null would be lost.
pub const fn assert_via<W: Encode>() {
    assert!(
        !W::MAY_MISS,
        "a type cannot travel as an `Option`; put `via` on an optional field instead"
    );
}

/// Refuses `blank` on a field that reads as `None` when it is missing or null: it would read as the
/// blank value instead.
pub const fn assert_blank<T: Encode>() {
    assert!(
        !T::MAY_MISS,
        "an `Option` is read over `None`, so it has no use for `blank`"
    );
}

/// Reads a value that travels as a `W`. A `W` that is no `T` is a value outside its range.
pub fn read_via<T: TryFrom<W>, W: Typed>(field: &mut T, reader: &mut Reader<'_>) {
    const { assert_via::<W>() };
    let value = W::take(reader);
    if reader.failed() {
        return;
    }
    match T::try_from(value) {
        Ok(value) => *field = value,
        Err(_) => reader.fail(ErrorCode::Range),
    }
}

/// Reads an optional value that travels as a `W`.
pub fn read_via_option<T: TryFrom<W>, W: Typed>(field: &mut Option<T>, reader: &mut Reader<'_>) {
    const { assert_via::<W>() };
    let mut value = None::<W>;
    value.read_field(reader);
    let Some(value) = value else {
        *field = None;
        return;
    };
    if reader.failed() {
        return;
    }
    match T::try_from(value) {
        Ok(value) => *field = Some(value),
        Err(_) => reader.fail(ErrorCode::Range),
    }
}

/// A field with `null_if_not_finite`.
#[diagnostic::on_unimplemented(
    message = "`null_if_not_finite` is for `f32`, `f64` and options of them",
    label = "this field is a `{Self}`"
)]
pub trait Finite: Encode {
    /// The field, or null in place of a number the wire has no place for.
    fn finite(&self) -> Ref<'_> {
        match self.view_field() {
            Ref::Float(value) if !value.is_finite() => Ref::Null,
            field => field,
        }
    }
    /// What null reads as.
    fn not_finite(&mut self);
}

macro_rules! finite {
    ($($type:ident)*) => { $(
        impl Finite for $type {
            fn not_finite(&mut self) {
                *self = $type::NAN;
            }
        }
        impl Finite for Option<$type> {
            fn not_finite(&mut self) {
                *self = None;
            }
        }
    )* };
}

finite! { f32 f64 }

/// The flags of a field with `keep_null` that is an `Option<T>`. The blank value is the outer
/// `None`, so the field must be told about a null, unless the null is one of the type itself.
pub const fn kept<T: Encode>() -> u16 {
    assert!(
        T::MAY_MISS || T::OWN_NULL,
        "`keep_null` is for an `Option` of something that can be null itself, such as an `Option<Option<T>>`; an `Option` with one `None` does without"
    );
    match T::NULLABLE {
        true => OPTIONAL | NULLABLE | ON_NULL,
        false => OPTIONAL,
    }
}

/// A field with `keep_null`: `None` is a missing field, and the type inside has a null of its own.
#[diagnostic::on_unimplemented(
    message = "`keep_null` needs a field that is an `Option` itself, whose `None` is the missing field",
    label = "this field is a `{Self}`"
)]
pub trait KeepNull {
    /// The type inside, which is what travels.
    type Value: Encode;
    /// The field, to write it.
    fn kept(&self) -> Ref<'_>;
}

impl<T: Encode> KeepNull for Option<T> {
    type Value = T;

    fn kept(&self) -> Ref<'_> {
        self.as_ref().map_or(Ref::Absent, T::view_field)
    }
}

/// The reading half of [`KeepNull`].
pub trait ReadKept: KeepNull {
    /// Reads the value of a field that is there and not null.
    fn read_kept(&mut self, reader: &mut Reader<'_>);
    /// Makes the field null.
    fn set_kept(&mut self);
}

impl<T: Typed> ReadKept for Option<T> {
    fn read_kept(&mut self, reader: &mut Reader<'_>) {
        self.insert(T::blank()).read_field(reader);
    }
    fn set_kept(&mut self) {
        self.insert(T::blank()).set_null();
    }
}

/// The struct of a variant without fields.
pub struct Unit;

impl Struct for Unit {
    fn table(&self) -> &'static Table {
        Table::EMPTY
    }
    fn at(&self, _: usize) -> Ref<'_> {
        Ref::Absent
    }
}

/// What a variant of an enum with `content` is on the wire when it holds a `T`: a struct with one
/// field, which has no attributes.
pub struct Held<T>(PhantomData<T>);

impl<T: Encode> Held<T> {
    const PARTS: &'static [Part] = &[Part::Field(
        "",
        flags::<T>(Missing::Never, Blank::Null, false),
    )];
    /// The table of the struct.
    pub const TABLE: &'static Table =
        &Table::new(const { &entries::<1>(Self::PARTS) }, Self::PARTS);
}

impl<T: Typed> Held<T> {
    /// Reads the struct.
    #[inline(never)]
    pub fn read(reader: &mut Reader<'_>) -> T {
        let mut value = T::blank();
        let mut walk = reader.fields(Self::TABLE);
        while reader.next(&mut walk) != DONE {
            value.read_field(reader);
        }
        value
    }
}

/// The struct variants of an enum with `content`, whose own struct holds them.
pub trait Below {
    /// Which fields of the variant travel.
    fn table(&self) -> &'static Table;
    /// The field of the variant with this index of the table.
    fn at(&self, index: usize) -> Ref<'_>;
}

/// The fields of a struct variant, as a struct.
pub struct Inside<'a, T>(pub &'a T);

impl<T: Below> Struct for Inside<'_, T> {
    fn table(&self) -> &'static Table {
        self.0.table()
    }
    fn at(&self, index: usize) -> Ref<'_> {
        self.0.at(index)
    }
}

/// The fields of a variant with several unnamed ones, as an array.
pub struct List<'a, const N: usize>(pub [Ref<'a>; N]);

impl<const N: usize> Items for List<'_, N> {
    fn count(&self) -> usize {
        N
    }
    fn item(&self, index: usize) -> Ref<'_> {
        self.0.get(index).copied().unwrap_or(Ref::Null)
    }
}

/// A field of type `T` that its predicate keeps, where the schema has no null because a field that is
/// left out reads as the `Default` of its type. When that is not null, which `default` says, the
/// message would give another value than the null that was sent, so it is refused.
#[inline]
pub fn kept_null<T: Encode>(field: Ref<'_>, default: impl FnOnce() -> bool) -> Ref<'_> {
    match field {
        Ref::Null if unsure::<T>() && !default() => Ref::Lost,
        field => field,
    }
}

/// Whether the `Default` of a type is null. Written as `(&&Pick::<T>::NEW).is_null()`, like
/// [`PickDefault`].
pub trait NullDefault {
    /// The answer.
    fn is_null(&self) -> bool;
}

impl<T: Default + Encode> NullDefault for &Pick<T> {
    fn is_null(&self) -> bool {
        matches!(T::default().view_field(), Ref::Null)
    }
}

/// The second choice of [`NullDefault`]: nobody knows, because a type that is only written may have
/// a parameter without a `Default`.
pub trait UnknownDefault {
    /// The answer, which lets the null pass.
    fn is_null(&self) -> bool;
}

impl<T> UnknownDefault for Pick<T> {
    fn is_null(&self) -> bool {
        true
    }
}

/// The value of a field that does not travel: the `Default` of its type, or a blank value when it
/// has none. Written as `(&&Pick::<T>::NEW).pick()`, which takes the first trait that applies.
pub struct Pick<T>(PhantomData<T>);

impl<T> Pick<T> {
    /// The only value.
    pub const NEW: Self = Pick(PhantomData);
}

/// The first choice of [`Pick`].
pub trait PickDefault<T> {
    /// The value.
    fn pick(&self) -> T;
}

impl<T: Default> PickDefault<T> for &Pick<T> {
    fn pick(&self) -> T {
        T::default()
    }
}

/// The second choice of [`Pick`].
pub trait PickBlank<T> {
    /// The value.
    fn pick(&self) -> T;
}

impl<T: Typed> PickBlank<T> for Pick<T> {
    fn pick(&self) -> T {
        T::blank()
    }
}
