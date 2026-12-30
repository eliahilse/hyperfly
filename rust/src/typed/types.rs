//! [`Typed`] for the types of the standard library.

use super::{Entries, Fields, Items, Reader, Ref, Struct, Table, Typed};
use crate::wire::ErrorCode;
use std::collections::{btree_map, hash_map, BTreeMap, HashMap};
use std::hash::{BuildHasher, Hash};

impl Typed for bool {
    fn blank() -> Self {
        false
    }
    #[inline]
    fn read(&mut self, reader: &mut Reader<'_>) {
        *self = reader.bool();
    }
    fn view(&self) -> Ref<'_> {
        Ref::Bool(*self)
    }
}

macro_rules! integers {
    ($($type:ty: $read:ident($($bound:expr),*) -> $view:ident as $wide:ty;)*) => { $(
        impl Typed for $type {
            fn blank() -> Self {
                0
            }
            #[inline]
            fn read(&mut self, reader: &mut Reader<'_>) {
                *self = reader.$read($($bound),*) as $type;
            }
            fn view(&self) -> Ref<'_> {
                Ref::$view(*self as $wide)
            }
        }
    )* };
}

integers! {
    u8: unsigned(u8::MAX as u64) -> Unsigned as u64;
    u16: unsigned(u16::MAX as u64) -> Unsigned as u64;
    u32: unsigned(u32::MAX as u64) -> Unsigned as u64;
    u64: unsigned(u64::MAX) -> Unsigned as u64;
    usize: unsigned(usize::MAX as u64) -> Unsigned as u64;
    i8: signed(i8::MIN as i64, i8::MAX as i64) -> Signed as i64;
    i16: signed(i16::MIN as i64, i16::MAX as i64) -> Signed as i64;
    i32: signed(i32::MIN as i64, i32::MAX as i64) -> Signed as i64;
    i64: signed(i64::MIN, i64::MAX) -> Signed as i64;
    isize: signed(isize::MIN as i64, isize::MAX as i64) -> Signed as i64;
}

impl Typed for f64 {
    fn blank() -> Self {
        0.0
    }
    #[inline]
    fn read(&mut self, reader: &mut Reader<'_>) {
        *self = reader.float();
    }
    fn view(&self) -> Ref<'_> {
        Ref::Float(*self)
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
    fn view(&self) -> Ref<'_> {
        Ref::Float(f64::from(*self))
    }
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
    fn view(&self) -> Ref<'_> {
        Ref::Str(self)
    }
}

impl Typed for Box<str> {
    fn blank() -> Self {
        Box::default()
    }
    #[inline(never)]
    fn read(&mut self, reader: &mut Reader<'_>) {
        *self = reader.str().into();
    }
    fn view(&self) -> Ref<'_> {
        Ref::Str(self)
    }
}

impl<T: Typed> Typed for Box<T> {
    const NULLABLE: bool = T::NULLABLE;
    const NEEDS_BLANK: bool = T::NEEDS_BLANK;
    const BLANK_DEPTH: usize = 1 + T::BLANK_DEPTH;
    const OWN_NULL: bool = T::OWN_NULL;

    fn blank() -> Self {
        Box::new(T::blank())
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
    fn view(&self) -> Ref<'_> {
        T::view(self)
    }
    fn view_field(&self) -> Ref<'_> {
        T::view_field(self)
    }
    fn is_null(&self) -> bool {
        T::is_null(self)
    }
    fn null() -> Ref<'static> {
        T::null()
    }
}

impl<T: Fields> Fields for Box<T> {
    const NAMES: &'static [&'static str] = T::NAMES;
    const TABLE: &'static Table = T::TABLE;

    fn read_at(&mut self, index: usize, reader: &mut Reader<'_>) {
        T::read_at(self, index, reader);
    }
    fn as_struct(&self) -> &dyn Struct {
        T::as_struct(self)
    }
}

/// A null of the wire is `None`, also where the inner type has a null of its own: that is what
/// serde makes of it.
impl<T: Typed> Typed for Option<T> {
    const NULLABLE: bool = !T::OWN_NULL;
    const OWN_NULL: bool = T::OWN_NULL;

    fn blank() -> Self {
        None
    }
    fn read(&mut self, reader: &mut Reader<'_>) {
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
        if T::NEEDS_BLANK {
            // A struct is read where it stays, which saves moving it.
            self.insert(T::blank()).read(reader);
        } else {
            *self = Some(T::take(reader)).filter(|value| !value.is_null());
        }
    }
    fn view(&self) -> Ref<'_> {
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

impl<T: Typed> Items for Option<T> {
    fn count(&self) -> usize {
        usize::from(self.is_some())
    }
    fn item(&self, _: usize) -> Ref<'_> {
        self.view_field()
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
        if self.try_reserve_exact(reader.room(count, size_of::<T>())).is_err() {
            reader.fail(ErrorCode::Limit);
        }
        for _ in 0..count {
            if !reader.child() {
                break;
            }
            if T::NEEDS_BLANK {
                self.push(T::blank());
                if let Some(value) = self.last_mut() {
                    value.read(reader);
                }
            } else {
                self.push(T::take(reader));
            }
        }
        reader.leave();
    }
    fn view(&self) -> Ref<'_> {
        Ref::List(self)
    }
}

impl<T: Typed> Items for Vec<T> {
    fn count(&self) -> usize {
        self.len()
    }
    fn item(&self, index: usize) -> Ref<'_> {
        self.get(index).map_or(Ref::Null, T::view)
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
        for value in self.iter_mut().take(count) {
            if !reader.child() {
                break;
            }
            value.read(reader);
        }
        reader.leave();
    }
    fn view(&self) -> Ref<'_> {
        Ref::Fixed(self)
    }
}

impl<T: Typed, const N: usize> Items for [T; N] {
    fn count(&self) -> usize {
        N
    }
    fn item(&self, index: usize) -> Ref<'_> {
        self.get(index).map_or(Ref::Null, T::view)
    }
}

/// A key of a map: a string, or an integer in decimal digits, as in JSON.
pub trait Key: Sized + 'static {
    /// The key a string stands for.
    #[doc(hidden)]
    fn parse(text: &str) -> Option<Self>;
    /// Calls `with` with the string of the key.
    #[doc(hidden)]
    fn text(&self, with: &mut dyn FnMut(&str));
}

impl Key for String {
    fn parse(text: &str) -> Option<Self> {
        Some(text.to_owned())
    }
    fn text(&self, with: &mut dyn FnMut(&str)) {
        with(self);
    }
}

impl Key for Box<str> {
    fn parse(text: &str) -> Option<Self> {
        Some(text.into())
    }
    fn text(&self, with: &mut dyn FnMut(&str)) {
        with(self);
    }
}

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
            fn text(&self, with: &mut dyn FnMut(&str)) {
                with(&self.to_string());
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
                let mut more = true;
                key.text(&mut |key| more = visit(key, value.view()));
                if !more {
                    break;
                }
            }
        }
    };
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
    fn view(&self) -> Ref<'_> {
        Ref::Map(self)
    }
}

impl<K: Key + Ord, V: Typed> Entries for BTreeMap<K, V> {
    view_map!();
}

impl<K, V, S> Typed for HashMap<K, V, S>
where
    K: Key + Eq + Hash,
    V: Typed,
    S: BuildHasher + Default + 'static,
{
    fn blank() -> Self {
        HashMap::default()
    }
    fn read(&mut self, reader: &mut Reader<'_>) {
        self.clear();
        read_map(reader, |key, reader| match self.entry(key) {
            hash_map::Entry::Occupied(_) => false,
            hash_map::Entry::Vacant(entry) => {
                entry.insert(read_value(reader));
                true
            }
        });
    }
    fn view(&self) -> Ref<'_> {
        Ref::Map(self)
    }
}

impl<K, V, S> Entries for HashMap<K, V, S>
where
    K: Key + Eq + Hash,
    V: Typed,
    S: BuildHasher + Default + 'static,
{
    view_map!();
}
