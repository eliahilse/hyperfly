//! [`Typed`] for the types of the standard library.

use super::derive::{entries, flags, Missing, Part, DONE};
use super::{Class, Entries, Fields, Items, Reader, Ref, Shapes, Struct, Table, Typed};
use crate::ir::{Field, Node};
use crate::wire::ErrorCode;
use std::collections::{btree_map, hash_map, BTreeMap, HashMap};
use std::hash::{BuildHasher, Hash};
use std::ops::Range;

impl Typed for bool {
    const CLASS: Class = Class::Boolean;

    fn node(_: &mut Shapes) -> Node {
        Node::Bool
    }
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
    ($($type:ty: $read:ident($($bound:expr),*) -> $view:ident as $wide:ty, $node:expr;)*) => { $(
        impl Typed for $type {
            const CLASS: Class = Class::Number;

            fn node(_: &mut Shapes) -> Node {
                $node
            }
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

/// An `int`. A signed type declares no bounds: a `min` would make every small number long on the
/// wire, and the reader checks the range of the type anyway. The same goes for the width of
/// `usize`, which must not change the schema.
fn int(min: Option<i64>, max: Option<i64>) -> Node {
    Node::Int { min, max }
}

integers! {
    u8: unsigned(u8::MAX as u64) -> Unsigned as u64, int(Some(0), Some(i64::from(u8::MAX)));
    u16: unsigned(u16::MAX as u64) -> Unsigned as u64, int(Some(0), Some(i64::from(u16::MAX)));
    u32: unsigned(u32::MAX as u64) -> Unsigned as u64, int(Some(0), Some(i64::from(u32::MAX)));
    u64: unsigned(u64::MAX) -> Unsigned as u64, int(Some(0), None);
    usize: unsigned(usize::MAX as u64) -> Unsigned as u64, int(Some(0), None);
    i8: signed(i8::MIN as i64, i8::MAX as i64) -> Signed as i64, int(None, None);
    i16: signed(i16::MIN as i64, i16::MAX as i64) -> Signed as i64, int(None, None);
    i32: signed(i32::MIN as i64, i32::MAX as i64) -> Signed as i64, int(None, None);
    i64: signed(i64::MIN, i64::MAX) -> Signed as i64, int(None, None);
    isize: signed(isize::MIN as i64, isize::MAX as i64) -> Signed as i64, int(None, None);
}

impl Typed for f64 {
    const CLASS: Class = Class::Number;

    fn node(_: &mut Shapes) -> Node {
        Node::Float64
    }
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
    const CLASS: Class = Class::Number;

    fn node(_: &mut Shapes) -> Node {
        Node::Float64
    }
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
    const CLASS: Class = Class::String;

    fn node(_: &mut Shapes) -> Node {
        Node::Str
    }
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
    const CLASS: Class = Class::String;

    fn node(_: &mut Shapes) -> Node {
        Node::Str
    }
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
    const CLASS: Class = T::CLASS;
    const MAY_MISS: bool = T::MAY_MISS;
    const NULLABLE: bool = T::NULLABLE;
    const NEEDS_BLANK: bool = T::NEEDS_BLANK;
    const BLANK_DEPTH: usize = 1 + T::BLANK_DEPTH;
    const OWN_NULL: bool = T::OWN_NULL;

    fn blank() -> Self {
        Box::new(T::blank())
    }
    fn node(shapes: &mut Shapes) -> Node {
        T::node(shapes)
    }
    fn field_node(shapes: &mut Shapes) -> Node {
        T::field_node(shapes)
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

impl<T: Fields> Fields for Box<T> {
    const NAMES: &'static [&'static str] = T::NAMES;
    const TABLE: &'static Table = T::TABLE;

    fn fields(shapes: &mut Shapes) -> Vec<Field> {
        T::fields(shapes)
    }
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

    fn blank() -> Self {
        None
    }
    fn node(shapes: &mut Shapes) -> Node {
        const { assert!(Self::MAY_MISS) };
        match T::OWN_NULL {
            true => T::node(shapes),
            false => Node::Nullable(Box::new(T::node(shapes))),
        }
    }
    fn field_node(shapes: &mut Shapes) -> Node {
        T::node(shapes)
    }
    fn set_null(&mut self) {
        *self = None;
    }
    fn read(&mut self, reader: &mut Reader<'_>) {
        const { assert!(Self::MAY_MISS) };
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

impl<T: Typed> Items for Option<T> {
    fn count(&self) -> usize {
        usize::from(self.is_some())
    }
    fn item(&self, _: usize) -> Ref<'_> {
        self.view_field()
    }
}

impl<T: Typed> Typed for Vec<T> {
    const CLASS: Class = Class::Array;

    fn node(shapes: &mut Shapes) -> Node {
        Node::Array {
            element: Box::new(T::node(shapes)),
            length: None,
        }
    }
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
    const CLASS: Class = Class::Array;
    const NEEDS_BLANK: bool = T::NEEDS_BLANK;
    const BLANK_DEPTH: usize = 1 + T::BLANK_DEPTH;

    fn blank() -> Self {
        std::array::from_fn(|_| T::blank())
    }
    fn node(shapes: &mut Shapes) -> Node {
        Node::Array {
            element: Box::new(T::node(shapes)),
            length: Some(N as u64),
        }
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
        fn find(&self, key: &str) -> Option<Ref<'_>> {
            self.get(&K::parse(key)?).map(V::view)
        }
    };
}

impl<K: Key + Ord, V: Typed> Typed for BTreeMap<K, V> {
    const CLASS: Class = Class::Object;

    fn node(shapes: &mut Shapes) -> Node {
        Node::Map(Box::new(V::node(shapes)))
    }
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
    const CLASS: Class = Class::Object;

    fn node(shapes: &mut Shapes) -> Node {
        Node::Map(Box::new(V::node(shapes)))
    }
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
    const CLASS: Class = Class::Bytes;

    fn blank() -> Self {
        Bytes(Vec::new())
    }
    fn node(_: &mut Shapes) -> Node {
        Node::Bytes
    }
    fn read(&mut self, reader: &mut Reader<'_>) {
        self.0 = reader.bytes().to_owned();
    }
    fn view(&self) -> Ref<'_> {
        Ref::Bytes(&self.0)
    }
}

/// The parts of a range, as serde names them.
const fn range_parts<T: Typed>() -> [Part; 2] {
    let flags = flags::<T>(Missing::Never, true, false);
    [Part::Field("start", flags), Part::Field("end", flags)]
}

/// A struct of `start` and `end`.
impl<T: Typed> Typed for Range<T> {
    const CLASS: Class = Class::Object;
    const NEEDS_BLANK: bool = true;
    const BLANK_DEPTH: usize = 1 + T::BLANK_DEPTH;

    fn blank() -> Self {
        T::blank()..T::blank()
    }
    fn node(shapes: &mut Shapes) -> Node {
        Node::Struct(Self::fields(shapes))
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
    fn view(&self) -> Ref<'_> {
        Ref::Struct(self)
    }
}

impl<T: Typed> Fields for Range<T> {
    const NAMES: &'static [&'static str] = &["start", "end"];
    const TABLE: &'static Table =
        &Table::new(&entries::<2>(&range_parts::<T>()), &range_parts::<T>());

    fn fields(shapes: &mut Shapes) -> Vec<Field> {
        let mut fields = Vec::new();
        for at in 0..2 {
            shapes.field::<T>(&mut fields, &range_parts::<T>(), at);
        }
        fields
    }
    fn read_at(&mut self, index: usize, reader: &mut Reader<'_>) {
        match index {
            0 => self.start.read_field(reader),
            _ => self.end.read_field(reader),
        }
    }
    fn as_struct(&self) -> &dyn Struct {
        self
    }
}

impl<T: Typed> Struct for Range<T> {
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
