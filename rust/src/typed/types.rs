//! [`Encode`] and [`Typed`] for the types of the standard library.

use super::derive::{entries, flags, Blank, Missing, Part, DONE};
use super::schema::Of;
use super::shape::{always, ForSchema, ForValue, Record, CLOSED, LISTED};
use super::view::Via;
use super::{
    hash, Class, Encode, Entries, Fields, Get, Items, ReadFields, Reader, Ref, Shape, Struct,
    Table, Typed, Use,
};
use crate::wire::ErrorCode;
#[cfg(feature = "indexmap")]
use indexmap::{map as index_map, IndexMap};
use std::borrow::Cow;
use std::collections::{btree_map, hash_map, BTreeMap, BTreeSet, HashMap, HashSet};
use std::hash::{BuildHasher, Hash};
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

impl Encode for bool {
    const CLASS: Class = Class::Boolean;
    type Identity = Self;

    fn hyperfly_shape<U: Use>() -> &'static Shape {
        &Shape::Bool
    }
    fn view(&self) -> Ref<'_> {
        Ref::Bool(*self)
    }
}

impl Typed for bool {
    fn blank() -> Self {
        false
    }
    #[inline]
    fn read(&mut self, reader: &mut Reader<'_>) {
        *self = reader.bool();
    }
}

macro_rules! integers {
    ($($type:ty: $read:ident($($bound:expr),*) -> $view:ident as $wide:ty, $shape:expr;)*) => { $(
        impl Encode for $type {
            const CLASS: Class = Class::Number;
            type Identity = Self;

            fn hyperfly_shape<U: Use>() -> &'static Shape {
                &$shape
            }
            fn view(&self) -> Ref<'_> {
                Ref::$view(*self as $wide)
            }
        }

        impl Typed for $type {
            fn blank() -> Self {
                0
            }
            #[inline]
            fn read(&mut self, reader: &mut Reader<'_>) {
                *self = reader.$read($($bound),*) as $type;
            }
        }
    )* };
}

// The width of `usize` must not change the schema, which has no maximum for it.
integers! {
    u8: unsigned(u8::MAX as u64) -> Unsigned as u64, Shape::Unsigned(u8::BITS, true);
    u16: unsigned(u16::MAX as u64) -> Unsigned as u64, Shape::Unsigned(u16::BITS, true);
    u32: unsigned(u32::MAX as u64) -> Unsigned as u64, Shape::Unsigned(u32::BITS, true);
    u64: unsigned(u64::MAX) -> Unsigned as u64, Shape::Unsigned(u64::BITS, false);
    usize: unsigned(usize::MAX as u64) -> Unsigned as u64, Shape::Unsigned(usize::BITS, false);
    i8: signed(i8::MIN as i64, i8::MAX as i64) -> Signed as i64, Shape::Signed(i8::BITS);
    i16: signed(i16::MIN as i64, i16::MAX as i64) -> Signed as i64, Shape::Signed(i16::BITS);
    i32: signed(i32::MIN as i64, i32::MAX as i64) -> Signed as i64, Shape::Signed(i32::BITS);
    i64: signed(i64::MIN, i64::MAX) -> Signed as i64, Shape::Signed(i64::BITS);
    isize: signed(isize::MIN as i64, isize::MAX as i64) -> Signed as i64, Shape::Signed(isize::BITS);
}

impl Encode for f64 {
    const CLASS: Class = Class::Number;
    type Identity = Self;

    fn hyperfly_shape<U: Use>() -> &'static Shape {
        &Shape::Float
    }
    fn view(&self) -> Ref<'_> {
        Ref::Float(*self)
    }
    #[inline]
    fn write_list(list: &[Self], out: &mut Vec<u8>) -> bool {
        write_floats(list, |value| *value, out)
    }
}

impl Typed for f64 {
    fn blank() -> Self {
        0.0
    }
    #[inline]
    fn read(&mut self, reader: &mut Reader<'_>) {
        *self = reader.float();
    }
    #[inline]
    fn read_array(array: &mut [Self], reader: &mut Reader<'_>) -> bool {
        reader.float_array(array, |value| value)
    }
    #[inline]
    fn read_list(list: &mut Vec<Self>, count: usize, reader: &mut Reader<'_>) {
        if !reader.float_list(list, count, |value| value) {
            read_each(list, count, reader);
        }
    }
}

impl Encode for f32 {
    const CLASS: Class = Class::Number;
    type Identity = Self;

    fn hyperfly_shape<U: Use>() -> &'static Shape {
        &Shape::Single
    }
    fn view(&self) -> Ref<'_> {
        Ref::Float(f64::from(*self))
    }
    #[inline]
    fn write_list(list: &[Self], out: &mut Vec<u8>) -> bool {
        write_floats(list, |value| f64::from(*value), out)
    }
}

impl Typed for f32 {
    fn blank() -> Self {
        0.0
    }
    fn read(&mut self, reader: &mut Reader<'_>) {
        *self = reader.float() as f32;
        // Rounding to the nearest value is what a cast is for; leaving its range is not.
        if self.is_infinite() {
            reader.fail(ErrorCode::Range);
        }
    }
    #[inline]
    fn read_array(array: &mut [Self], reader: &mut Reader<'_>) -> bool {
        reader.float_array(array, |value| value as f32)
    }
    #[inline]
    fn read_list(list: &mut Vec<Self>, count: usize, reader: &mut Reader<'_>) {
        if !reader.float_list(list, count, |value| value as f32) {
            read_each(list, count, reader);
        }
    }
}

/// Appends the numbers of a list, unless one of them is not finite. There is nothing in the loop
/// that depends on a number, so that the compiler can take several at a time.
#[inline]
fn write_floats<T>(list: &[T], wide: impl Fn(&T) -> f64, out: &mut Vec<u8>) -> bool {
    let start = out.len();
    let mut finite = true;
    out.extend(list.iter().flat_map(|value| {
        let value = wide(value);
        finite &= value.is_finite();
        // Adding zero turns negative zero into zero and leaves every other number alone.
        (value + 0.0).to_le_bytes()
    }));
    if !finite {
        out.truncate(start);
    }
    finite
}

/// Text, wherever it is held.
macro_rules! texts {
    ($([$($life:lifetime)?] $type:ty;)*) => { $(
        impl$(<$life>)? Encode for $type {
            const CLASS: Class = Class::String;
            type Identity = String;

            fn hyperfly_shape<U: Use>() -> &'static Shape {
                &Shape::Str
            }
            fn view(&self) -> Ref<'_> {
                Ref::Str(self)
            }
        }
    )* };
}

texts! {
    [] String;
    [] Box<str>;
    [] Arc<str>;
    [] Rc<str>;
    ['a] Cow<'a, str>;
    ['a] &'a str;
}

impl Typed for String {
    fn blank() -> Self {
        String::new()
    }
    #[inline(never)]
    fn read(&mut self, reader: &mut Reader<'_>) {
        *self = reader.str().to_owned();
    }
    #[inline]
    fn take(reader: &mut Reader<'_>) -> Self {
        reader.str().to_owned()
    }
}

macro_rules! read_texts {
    ($($type:ty)*) => { $(
        impl Typed for $type {
            fn blank() -> Self {
                String::new().into()
            }
            #[inline(never)]
            fn read(&mut self, reader: &mut Reader<'_>) {
                *self = reader.str().to_owned().into();
            }
        }
    )* };
}

read_texts! { Box<str> Arc<str> Rc<str> Cow<'static, str> }

/// What points to a value is that value.
macro_rules! pointers {
    ($([$($life:lifetime)?] $type:ty $(: $clone:ident)?;)*) => { $(
        impl<$($life,)? T: Encode $(+ $clone)?> Encode for $type {
            const CLASS: Class = T::CLASS;
            const MAY_MISS: bool = T::MAY_MISS;
            const NULLABLE: bool = T::NULLABLE;
            const OWN_NULL: bool = T::OWN_NULL;
            const HYPERFLY_ASKED: bool = T::HYPERFLY_ASKED;
            const HYPERFLY_OPTION: bool = T::HYPERFLY_OPTION;
            type Identity = T::Identity;

            fn hyperfly_shape<U: Use>() -> &'static Shape {
                T::hyperfly_shape::<U>()
            }
            fn view(&self) -> Ref<'_> {
                T::view(self)
            }
            fn view_field(&self) -> Ref<'_> {
                T::view_field(self)
            }
            fn null() -> Ref<'static> {
                T::null()
            }
        }

        impl<$($life,)? T: Fields $(+ $clone)?> Fields for $type {
            const NAMES: &'static [&'static str] = T::NAMES;
            const TABLE: &'static Table = T::TABLE;
            const TYPES: [&'static [Get]; 2] = T::TYPES;

            fn as_struct(&self) -> &dyn Struct {
                T::as_struct(self)
            }
        }
    )* };
}

pointers! {
    [] Box<T>;
    [] Arc<T>;
    [] Rc<T>;
    ['a] Cow<'a, T>: Clone;
    ['a] &'a T;
}

impl<T: Typed> Typed for Box<T> {
    const NEEDS_BLANK: bool = T::NEEDS_BLANK;
    const BLANK_DEPTH: usize = 1 + T::BLANK_DEPTH;

    fn blank() -> Self {
        Box::new(T::blank())
    }
    fn set_null(&mut self) {
        T::set_null(self);
    }
    fn read(&mut self, reader: &mut Reader<'_>) {
        T::read(self, reader);
    }
    fn take(reader: &mut Reader<'_>) -> Self {
        if !T::NEEDS_BLANK {
            return Box::new(T::take(reader));
        }
        let mut value = Self::blank();
        T::read(&mut value, reader);
        value
    }
    fn read_field(&mut self, reader: &mut Reader<'_>) {
        T::read_field(self, reader);
    }
}

impl<T: ReadFields> ReadFields for Box<T> {
    fn read_at(&mut self, index: usize, reader: &mut Reader<'_>) {
        T::read_at(self, index, reader);
    }
}

/// What may be shared is always read as a new value. It cannot be read one field at a time, which
/// flattening takes.
macro_rules! read_shared {
    ($($type:ty $(: $clone:ident)? = $new:expr;)*) => { $(
        impl<T: Typed $(+ $clone)?> Typed for $type {
            const BLANK_DEPTH: usize = 1 + T::BLANK_DEPTH;

            fn blank() -> Self {
                $new(T::blank())
            }
            fn set_null(&mut self) {
                let mut value = T::blank();
                value.set_null();
                *self = $new(value);
            }
            fn read(&mut self, reader: &mut Reader<'_>) {
                *self = Self::take(reader);
            }
            fn take(reader: &mut Reader<'_>) -> Self {
                $new(T::take(reader))
            }
            fn read_field(&mut self, reader: &mut Reader<'_>) {
                let mut value = T::blank();
                value.read_field(reader);
                *self = $new(value);
            }
        }
    )* };
}

read_shared! {
    Arc<T> = Arc::new;
    Rc<T> = Rc::new;
    Cow<'static, T>: Clone = Cow::Owned;
}

/// A null of the wire is `None`, also where the inner type has a null of its own: that is what
/// serde makes of it.
impl<T: Encode> Encode for Option<T> {
    const CLASS: Class = Class::None;
    const MAY_MISS: bool = {
        assert!(
            !T::MAY_MISS,
            "an option of an option has two nulls, which are one in JSON; a field can tell null from missing with `#[hyperfly(keep_null)]`"
        );
        true
    };
    const NULLABLE: bool = !T::OWN_NULL;
    const OWN_NULL: bool = T::OWN_NULL;
    const HYPERFLY_OPTION: bool = true;
    type Identity = Of<Option<()>, T::Identity>;

    fn hyperfly_shape<U: Use>() -> &'static Shape {
        const { assert!(Self::MAY_MISS) };
        const { &Shape::Option(T::hyperfly_shape::<U>, T::OWN_NULL) }
    }
    fn view(&self) -> Ref<'_> {
        const { assert!(Self::MAY_MISS) };
        match self {
            Some(_) if !T::OWN_NULL => Ref::Some(self),
            _ => self.view_field(),
        }
    }
    fn view_field(&self) -> Ref<'_> {
        match self {
            Some(value) => value.view(),
            None => T::null(),
        }
    }
}

impl<T: Typed> Typed for Option<T> {
    fn blank() -> Self {
        None
    }
    fn set_null(&mut self) {
        *self = None;
    }
    fn read(&mut self, reader: &mut Reader<'_>) {
        const { assert!(<Self as Encode>::MAY_MISS) };
        if T::OWN_NULL {
            return self.read_field(reader);
        }
        *self = if reader.some() {
            let value = T::take(reader);
            reader.leave();
            Some(value)
        } else {
            None
        };
    }
    #[inline(never)]
    fn read_field(&mut self, reader: &mut Reader<'_>) {
        if T::OWN_NULL && reader.null() {
            *self = None;
        } else if T::NEEDS_BLANK {
            // A struct is read where it stays, which saves moving it.
            self.insert(T::blank()).read(reader);
        } else {
            *self = Some(T::take(reader));
        }
    }
}

impl<T: Encode> Items for Option<T> {
    fn count(&self) -> usize {
        usize::from(self.is_some())
    }
    fn item(&self, _: usize) -> Ref<'_> {
        self.view_field()
    }
}

/// A list, wherever it is held.
macro_rules! lists {
    ($([$($life:lifetime)?] $type:ty $(: $clone:ident)?;)*) => { $(
        impl<$($life,)? T: Encode $(+ $clone)?> Encode for $type {
            const CLASS: Class = Class::Array;
            type Identity = Of<Vec<()>, T::Identity>;

            fn hyperfly_shape<U: Use>() -> &'static Shape {
                const { &Shape::List(T::hyperfly_shape::<U>) }
            }
            fn view(&self) -> Ref<'_> {
                Ref::List(self)
            }
        }

        impl<$($life,)? T: Encode $(+ $clone)?> Items for $type {
            fn count(&self) -> usize {
                self.len()
            }
            fn item(&self, index: usize) -> Ref<'_> {
                self.get(index).map_or(Ref::Null, T::view)
            }
            fn write_list(&self, out: &mut Vec<u8>) -> bool {
                T::write_list(self, out)
            }
        }
    )* };
}

lists! {
    [] Vec<T>;
    [] Box<[T]>;
    [] Arc<[T]>;
    [] Rc<[T]>;
    ['a] Cow<'a, [T]>: Clone;
    ['a] &'a [T];
}

/// Reads the elements of a list one after the other.
#[inline]
pub(super) fn read_each<T: Typed>(list: &mut Vec<T>, count: usize, reader: &mut Reader<'_>) {
    for _ in 0..count {
        if !reader.child() {
            break;
        }
        T::push(list, reader);
    }
}

impl<T: Typed> Typed for Vec<T> {
    fn blank() -> Self {
        Vec::new()
    }
    #[inline(never)]
    fn read(&mut self, reader: &mut Reader<'_>) {
        self.clear();
        let count = reader.items();
        let room = reader.room(count, size_of::<T>());
        if self.try_reserve_exact(room).is_err() {
            reader.fail(ErrorCode::Limit);
        }
        T::read_list(self, count, reader);
        reader.leave();
    }
}

macro_rules! read_lists {
    ($($type:ty $(: $clone:ident)?;)*) => { $(
        impl<T: Typed $(+ $clone)?> Typed for $type {
            fn blank() -> Self {
                Vec::new().into()
            }
            fn read(&mut self, reader: &mut Reader<'_>) {
                *self = Vec::take(reader).into();
            }
        }
    )* };
}

read_lists! {
    Box<[T]>;
    Arc<[T]>;
    Rc<[T]>;
    Cow<'static, [T]>: Clone;
}

/// Reads the elements of a set. As in serde, one that is there already changes nothing.
fn read_set<T: Typed>(reader: &mut Reader<'_>, mut put: impl FnMut(T)) {
    for _ in 0..reader.items() {
        if !reader.child() {
            break;
        }
        put(T::take(reader));
    }
    reader.leave();
}

/// The elements of a set have no numbers to ask for them by, so it makes a list of them.
impl<T: Encode> Encode for BTreeSet<T> {
    const CLASS: Class = Class::Array;
    type Identity = Of<Vec<()>, T::Identity>;

    fn hyperfly_shape<U: Use>() -> &'static Shape {
        Vec::<T>::hyperfly_shape::<U>()
    }
    fn view(&self) -> Ref<'_> {
        Ref::Via(self, 0)
    }
}

impl<T: Encode> Via for BTreeSet<T> {
    fn with(&self, _: usize, visit: &mut dyn FnMut(Ref<'_>)) {
        visit(Ref::List(&self.iter().collect::<Vec<_>>()));
    }
}

impl<T: Typed + Ord> Typed for BTreeSet<T> {
    fn blank() -> Self {
        BTreeSet::new()
    }
    fn read(&mut self, reader: &mut Reader<'_>) {
        self.clear();
        read_set(reader, |item| {
            self.insert(item);
        });
    }
}

/// The elements are sorted by what they put on the wire. The order of the set itself changes from
/// run to run, and two equal sets would neither be [`same`](super::same) nor give the same bytes.
impl<T: Encode, S> Encode for HashSet<T, S> {
    const CLASS: Class = Class::Array;
    type Identity = Of<Vec<()>, T::Identity>;

    fn hyperfly_shape<U: Use>() -> &'static Shape {
        Vec::<T>::hyperfly_shape::<U>()
    }
    fn view(&self) -> Ref<'_> {
        Ref::Via(self, 0)
    }
}

impl<T: Encode, S> Via for HashSet<T, S> {
    fn with(&self, _: usize, visit: &mut dyn FnMut(Ref<'_>)) {
        let mut items: Vec<_> = self.iter().map(|item| (hash(item), item)).collect();
        items.sort_unstable_by_key(|(hash, _)| *hash);
        let items: Vec<_> = items.into_iter().map(|(_, item)| item).collect();
        visit(Ref::List(&items));
    }
}

impl<T, S> Typed for HashSet<T, S>
where
    T: Typed + Eq + Hash,
    S: BuildHasher + Default + 'static,
{
    fn blank() -> Self {
        HashSet::default()
    }
    fn read(&mut self, reader: &mut Reader<'_>) {
        self.clear();
        read_set(reader, |item| {
            self.insert(item);
        });
    }
}

/// `T`, for every number of an element.
macro_rules! element {
    ($at:tt $type:ident) => {
        $type
    };
}

/// A tuple whose elements are all of one type: an array with a length.
macro_rules! tuple {
    ($($at:tt)*) => {
        impl<T: Encode> Encode for ($(element!($at T),)*) {
            const CLASS: Class = Class::Array;
            type Identity = Of<[(); [$($at),*].len()], T::Identity>;

            fn hyperfly_shape<U: Use>() -> &'static Shape {
                <[T; [$($at),*].len()]>::hyperfly_shape::<U>()
            }
            fn view(&self) -> Ref<'_> {
                Ref::Fixed(self)
            }
        }

        impl<T: Typed> Typed for ($(element!($at T),)*) {
            const NEEDS_BLANK: bool = T::NEEDS_BLANK;
            const BLANK_DEPTH: usize = 1 + T::BLANK_DEPTH;

            fn blank() -> Self {
                ($(<element!($at T)>::blank(),)*)
            }
            fn read(&mut self, reader: &mut Reader<'_>) {
                read_all(reader, &mut [$(&mut self.$at),*]);
            }
        }

        impl<T: Encode> Items for ($(element!($at T),)*) {
            fn count(&self) -> usize {
                [$($at),*].len()
            }
            fn item(&self, index: usize) -> Ref<'_> {
                match index {
                    $($at => self.$at.view(),)*
                    _ => Ref::Null,
                }
            }
        }
    };
}

/// Tuples of every length up to the number of elements that are given.
macro_rules! tuples {
    ([$($at:tt)*]) => {};
    ([$($at:tt)*] $next:tt $($rest:tt)*) => {
        tuple! { $($at)* $next }
        tuples! { [$($at)* $next] $($rest)* }
    };
}

// As many as serde has.
tuples! { [] 0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 }

/// Reads the elements of a tuple.
fn read_all<T: Typed>(reader: &mut Reader<'_>, items: &mut [&mut T]) {
    let count = reader.fixed(items.len() as u64);
    for value in items.iter_mut().take(count) {
        if !reader.child() {
            break;
        }
        value.read(reader);
    }
    reader.leave();
}

impl<T: Encode, const N: usize> Encode for [T; N] {
    const CLASS: Class = Class::Array;
    type Identity = Of<[(); N], T::Identity>;

    fn hyperfly_shape<U: Use>() -> &'static Shape {
        const { &Shape::Fixed(T::hyperfly_shape::<U>, N) }
    }
    fn view(&self) -> Ref<'_> {
        Ref::Fixed(self)
    }
}

impl<T: Typed, const N: usize> Typed for [T; N] {
    const NEEDS_BLANK: bool = T::NEEDS_BLANK;
    const BLANK_DEPTH: usize = 1 + T::BLANK_DEPTH;

    fn blank() -> Self {
        std::array::from_fn(|_| T::blank())
    }
    fn read(&mut self, reader: &mut Reader<'_>) {
        let count = reader.fixed(N as u64);
        if count == N && T::read_array(self, reader) {
            return reader.leave();
        }
        for value in self.iter_mut().take(count) {
            if !reader.child() {
                break;
            }
            value.read(reader);
        }
        reader.leave();
    }
}

impl<T: Encode, const N: usize> Items for [T; N] {
    fn count(&self) -> usize {
        N
    }
    fn item(&self, index: usize) -> Ref<'_> {
        self.get(index).map_or(Ref::Null, T::view)
    }
    fn write_list(&self, out: &mut Vec<u8>) -> bool {
        T::write_list(self, out)
    }
}

/// A key of a map: text, or an integer in decimal digits, as in JSON.
///
/// Implement it to use a type of your own as a key. The two functions must undo each other, and
/// two keys that are not equal need two texts. For the JSON of the type to stay the same, the
/// text must be the one serde writes.
///
/// ```
/// use hyperfly_core::typed::{Key, TypedCodec};
/// use hyperfly_core::Limits;
/// use std::borrow::Cow;
/// use std::collections::BTreeMap;
///
/// #[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
/// struct StyleId(String);
///
/// impl Key for StyleId {
///     fn parse(text: &str) -> Option<Self> {
///         // `None` for text that is no key, which is the error `range`.
///         (!text.is_empty()).then(|| StyleId(text.to_owned()))
///     }
///     fn text(&self) -> Cow<'_, str> {
///         Cow::Borrowed(&self.0)
///     }
/// }
///
/// let codec = TypedCodec::<BTreeMap<StyleId, u32>>::new(Limits::default())?;
/// let sizes = BTreeMap::from([(StyleId("Heading1".into()), 16)]);
/// assert_eq!(codec.decode(&codec.encode(&sizes)?)?, sizes);
/// # Ok::<(), hyperfly_core::Error>(())
/// ```
#[diagnostic::on_unimplemented(
    message = "`{Self}` cannot be the key of a map",
    label = "`Key` is not implemented for `{Self}`",
    note = "keys are text in JSON: implement `hyperfly_core::typed::Key` for the type, or use a string or an integer"
)]
pub trait Key: Sized + 'static {
    /// The key that `text` stands for, or `None` when it is no key of this type.
    fn parse(text: &str) -> Option<Self>;
    /// The text of the key.
    fn text(&self) -> Cow<'_, str>;
}

macro_rules! text_keys {
    ($($type:ty)*) => { $(
        impl Key for $type {
            fn parse(text: &str) -> Option<Self> {
                Some(text.into())
            }
            #[inline]
            fn text(&self) -> Cow<'_, str> {
                Cow::Borrowed(self)
            }
        }
    )* };
}

text_keys! { String Box<str> Arc<str> Rc<str> }

/// Whether these are the digits a JSON encoder writes: `+1`, `01` and `-0` name no integer, so
/// two different keys never become one.
fn plain_integer(text: &str) -> bool {
    let digits = text.strip_prefix('-').unwrap_or(text);
    match digits.as_bytes() {
        [b'0'] => digits.len() == text.len(),
        [b'1'..=b'9', ..] => true,
        _ => false,
    }
}

macro_rules! integer_keys {
    ($($type:ty)*) => { $(
        impl Key for $type {
            fn parse(text: &str) -> Option<Self> {
                plain_integer(text).then(|| text.parse().ok()).flatten()
            }
            fn text(&self) -> Cow<'_, str> {
                Cow::Owned(self.to_string())
            }
        }
    )* };
}

integer_keys! { u8 u16 u32 u64 usize i8 i16 i32 i64 isize }

/// Reads the entries of a map. `put` makes the entry of a key and reads its value, or says that
/// the key is taken.
fn read_map<K: Key>(reader: &mut Reader<'_>, mut put: impl FnMut(K, &mut Reader<'_>) -> bool) {
    for _ in 0..reader.items() {
        let text = reader.str();
        if reader.failed() {
            break;
        }
        match K::parse(text) {
            None => reader.fail(ErrorCode::Range),
            Some(key) => {
                if !put(key, reader) {
                    reader.fail(ErrorCode::Duplicate);
                }
            }
        }
    }
    reader.leave();
}

fn read_value<T: Typed>(reader: &mut Reader<'_>) -> T {
    if reader.child() {
        T::take(reader)
    } else {
        T::blank()
    }
}

macro_rules! view_map {
    () => {
        fn count(&self) -> usize {
            self.len()
        }
        fn each(&self, visit: &mut dyn FnMut(&str, Ref<'_>) -> bool) {
            for (key, value) in self {
                if !visit(&key.text(), value.view()) {
                    break;
                }
            }
        }
        fn find(&self, key: &str) -> Option<Ref<'_>> {
            self.get(&K::parse(key)?).map(V::view)
        }
    };
}

impl<K: Key + Ord, V: Encode> Encode for BTreeMap<K, V> {
    const CLASS: Class = Class::Object;
    type Identity = Of<BTreeMap<(), ()>, V::Identity>;

    fn hyperfly_shape<U: Use>() -> &'static Shape {
        const { &Shape::Map(V::hyperfly_shape::<U>) }
    }
    fn view(&self) -> Ref<'_> {
        Ref::Map(self)
    }
}

impl<K: Key + Ord, V: Typed> Typed for BTreeMap<K, V> {
    fn blank() -> Self {
        BTreeMap::new()
    }
    fn read(&mut self, reader: &mut Reader<'_>) {
        self.clear();
        read_map(reader, |key, reader| match self.entry(key) {
            btree_map::Entry::Occupied(_) => false,
            btree_map::Entry::Vacant(entry) => {
                entry.insert(read_value(reader));
                true
            }
        });
    }
}

impl<K: Key + Ord, V: Encode> Entries for BTreeMap<K, V> {
    view_map!();
}

/// Maps that find their keys by hash.
macro_rules! hash_maps {
    ($map:ident in $module:ident) => {
        impl<K, V, S> Encode for $map<K, V, S>
        where
            K: Key + Eq + Hash,
            V: Encode,
            S: BuildHasher,
        {
            const CLASS: Class = Class::Object;
            type Identity = Of<BTreeMap<(), ()>, V::Identity>;

            fn hyperfly_shape<U: Use>() -> &'static Shape {
                const { &Shape::Map(V::hyperfly_shape::<U>) }
            }
            fn view(&self) -> Ref<'_> {
                Ref::Map(self)
            }
        }

        impl<K, V, S> Typed for $map<K, V, S>
        where
            K: Key + Eq + Hash,
            V: Typed,
            S: BuildHasher + Default + 'static,
        {
            fn blank() -> Self {
                $map::default()
            }
            fn read(&mut self, reader: &mut Reader<'_>) {
                self.clear();
                read_map(reader, |key, reader| match self.entry(key) {
                    $module::Entry::Occupied(_) => false,
                    $module::Entry::Vacant(entry) => {
                        entry.insert(read_value(reader));
                        true
                    }
                });
            }
        }

        impl<K, V, S> Entries for $map<K, V, S>
        where
            K: Key + Eq + Hash,
            V: Encode,
            S: BuildHasher,
        {
            view_map!();
        }
    };
}

hash_maps! { HashMap in hash_map }
#[cfg(feature = "indexmap")]
hash_maps! { IndexMap in index_map }

/// Bytes that travel as a `bytes` node. A plain `Vec<u8>` is an array of numbers, as in JSON.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct Bytes(pub Vec<u8>);

impl From<Vec<u8>> for Bytes {
    fn from(bytes: Vec<u8>) -> Bytes {
        Bytes(bytes)
    }
}

impl From<Bytes> for Vec<u8> {
    fn from(bytes: Bytes) -> Vec<u8> {
        bytes.0
    }
}

impl Typed for Bytes {
    fn blank() -> Self {
        Bytes(Vec::new())
    }
    fn read(&mut self, reader: &mut Reader<'_>) {
        self.0 = reader.bytes().to_owned();
    }
}

impl Encode for Bytes {
    const CLASS: Class = Class::Bytes;
    type Identity = Self;

    fn hyperfly_shape<U: Use>() -> &'static Shape {
        &Shape::Bytes
    }
    fn view(&self) -> Ref<'_> {
        Ref::Bytes(&self.0)
    }
}

/// The parts of a range, as serde names them.
const fn range_parts<T: Encode>() -> [Part; 2] {
    let flags = flags::<T>(Missing::Never, Blank::Null, false);
    [Part::Field("start", flags), Part::Field("end", flags)]
}

/// A struct of `start` and `end`.
impl<T: Encode> Encode for Range<T> {
    const CLASS: Class = Class::Object;
    type Identity = Of<Range<()>, T::Identity>;

    fn hyperfly_shape<U: Use>() -> &'static Shape {
        const {
            &Shape::Struct(
                None,
                const {
                    &Record {
                        names: Self::NAMES,
                        types: Self::TYPES[U::AT],
                        table: Self::TABLE,
                        hidden: &[],
                        rules: CLOSED | LISTED,
                        least: 2,
                    }
                },
            )
        }
    }
    fn view(&self) -> Ref<'_> {
        Ref::Struct(self)
    }
}

impl<T: Typed> Typed for Range<T> {
    const NEEDS_BLANK: bool = true;
    const BLANK_DEPTH: usize = 1 + T::BLANK_DEPTH;

    fn blank() -> Self {
        T::blank()..T::blank()
    }
    fn read(&mut self, reader: &mut Reader<'_>) {
        let mut walk = reader.fields(Self::TABLE);
        loop {
            match reader.next(&mut walk) {
                DONE => break,
                index => self.read_at(index, reader),
            }
        }
    }
}

impl<T: Encode> Fields for Range<T> {
    const NAMES: &'static [&'static str] = &["start", "end"];
    const TABLE: &'static Table =
        &Table::new(&entries::<2>(&range_parts::<T>()), &range_parts::<T>());
    const TYPES: [&'static [Get]; 2] = [
        &[
            T::hyperfly_shape::<ForSchema>,
            T::hyperfly_shape::<ForSchema>,
        ],
        // serde asks for both, whatever their type is.
        &[always::<T, ForValue>, always::<T, ForValue>],
    ];

    fn as_struct(&self) -> &dyn Struct {
        self
    }
}

impl<T: Typed> ReadFields for Range<T> {
    fn read_at(&mut self, index: usize, reader: &mut Reader<'_>) {
        match index {
            0 => self.start.read_field(reader),
            _ => self.end.read_field(reader),
        }
    }
}

impl<T: Encode> Struct for Range<T> {
    fn table(&self) -> &'static Table {
        Self::TABLE
    }
    fn at(&self, index: usize) -> Ref<'_> {
        match index {
            0 => self.start.view_field(),
            _ => self.end.view_field(),
        }
    }
}
