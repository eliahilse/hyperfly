//! Values without a type, read as a type: one walker over the [`Shape`] of the type writes the body
//! of a message, which never leaves the program, and the reader of messages makes the value.

use super::read::Reader;
use super::shape::{
    ForValue, Form, Get, Kind, Record, Shape, Union, Variant, Wrapper, CLOSED, LISTED,
};
use super::table::{NEEDED, NULLABLE, OPTIONAL};
use super::untyped::{whole, Look, Tree, Untyped};
use super::write::Writer;
use super::Typed;
use crate::wire::{Error, ErrorCode, Limits, Result, INT_MAX, INT_MIN};

/// How deep lists and objects may nest where the caller does not say: as deep as `serde_json` reads
/// them from text.
pub(super) const DEPTH: u32 = 128;

/// The value is in memory already, so the message made of it needs no bounds.
static UNBOUNDED: Limits = Limits {
    max_depth: u32::MAX,
    max_items: u64::MAX,
    max_byte_length: u64::MAX,
    max_amplification: u64::MAX,
    max_total_items: u64::MAX,
    max_total_bytes: u64::MAX,
    max_byte_amplification: u64::MAX,
};

/// Reads a value without a type, a [`hyperfly_core::Value`](crate::Value) or a `serde_json::Value`,
/// as a `T`.
///
/// It gives what `serde_json::from_value` gives for the same type, or an error, from the same
/// attributes. It needs neither serde nor the schema, and is one function for all types, so a program
/// with many of them stays small.
///
#[cfg_attr(feature = "derive", doc = "```")]
#[cfg_attr(not(feature = "derive"), doc = "```ignore")]
/// use hyperfly_core::typed::{from_value, to_value, Typed};
/// use hyperfly_core::{ErrorCode, Value};
///
/// #[derive(Typed, Debug, PartialEq)]
/// struct Page {
///     title: String,
///     #[serde(default)]
///     widths: Vec<f64>,
/// }
///
/// let object = |widths| {
///     let title = Value::Str("Notes".into());
///     Value::Object(vec![("title".into(), title), ("widths".into(), widths)])
/// };
/// let value = object(Value::Array(vec![Value::Float(1.0), Value::Float(2.5)]));
/// let page: Page = from_value(&value)?;
/// assert_eq!(page, Page { title: "Notes".into(), widths: vec![1.0, 2.5] });
/// assert_eq!(to_value::<Value>(&page)?, value);
///
/// // An error names the place.
/// let error = from_value::<Page>(&object(Value::Array(vec![Value::Null]))).unwrap_err();
/// assert_eq!(error.code(), ErrorCode::Type);
/// assert!(error.message().starts_with("$.widths[0]: "));
/// # Ok::<(), hyperfly_core::Error>(())
/// ```
///
/// Lists and objects may nest 128 levels deep, which is what `serde_json` reads from text, and is
/// the error [`ErrorCode::Depth`] beyond that. [`from_value_with_depth`] takes another number.
///
/// The name of a variant that the enum does not have, and with `deny_unknown_fields` a field that the
/// struct does not have, is the error [`ErrorCode::Unknown`], so that a caller can tell a newer sender
/// from a wrong value. Its message lists the names there are.
///
/// What is an error here and not with serde:
///
/// - An integer beyond 2^53 - 1, also in free JSON, and a number that an `f32` would make infinite.
/// - A missing `Option` with `#[hyperfly(required)]`.
/// - The number of a variant in place of its name, which serde takes inside of an enum with a tag or a
///   flattened struct. Inside of an untagged enum it is read.
/// - Null in a field with `#[serde(default, skip_serializing_if = "…")]` whose type can be null, is not
///   written as `Option<…>` and has a `Default` other than null, which a message refuses too.
/// - In an untagged enum, a struct that is a list, `[1, 2]` for `{"x": 1, "y": 2}`, when it has fields
///   that do not travel: whether serde would take it or the next variant is not known. Any other such
///   list is read.
///
/// What is read differently, always because an attribute says so:
///
/// - `#[hyperfly(ignore_serde)]` and `#[hyperfly(via = "Type")]` are taken at their word. Code that
///   only serde can run is not run: the value is the one of the field's type or of `Type`. Where
///   the code accepts another form or checks the value, this does not. A second name by `alias` is a
///   field like any unknown one.
/// - With `#[hyperfly(keep_null)]` null is `Some(None)`, and with `#[hyperfly(null_if_not_finite)]`
///   it is NaN, whether or not serde has code for it.
/// - A field that does not travel, by `skip` or `only`, is not looked at and has the value it has after
///   decoding. serde puts it in or misses it.
///
/// And more is read in two places: integers as the keys of a map inside an enum with a tag, an
/// untagged enum or a flattened struct, where serde refuses them, and `deny_unknown_fields`
/// together with `flatten`, which serde does not support: here the fields of all flattened structs
/// are known, except for those of them that do not travel.
///
/// A [`hyperfly_core::Value`](crate::Value) can hold an object with the same name twice. That is the
/// error [`ErrorCode::Duplicate`], unless the type has no such field. A type with a hand-written
/// `Deserialize` is read as its attributes say, which nothing can compare with the code.
///
/// An untagged enum is tried one variant after the other, as in serde. When such enums contain
/// themselves, a value made for it can take a time that doubles with every level, so for values from
/// outside keep to enums with a tag or to a small depth.
pub fn from_value<T: Typed>(value: &impl Untyped) -> Result<T> {
    from_value_with_depth(value, DEPTH)
}

/// [`from_value`] for lists and objects that nest up to `depth` levels.
///
/// Every level takes stack, and how much depends on the types and the compiler. As an example, a tree
/// of a few small types took about 0.5 KB a level here in a release build and 3 KB in a debug build,
/// and twice as much in [`to_value`](super::to_value()). A thread that the standard library starts has
/// 2 MB, and WebAssembly has 1 MB unless it is linked with more. Before you raise the number, try your
/// deepest value on your smallest stack.
pub fn from_value_with_depth<T: Typed>(value: &impl Untyped, depth: u32) -> Result<T> {
    let shape = T::hyperfly_shape::<ForValue>();
    let body = write(value, shape, depth, None)?;
    let mut reader = Reader::new(&body, &UNBOUNDED);
    reader.exact = true;
    let read = T::take(&mut reader);
    match reader.failure() {
        None => Ok(read),
        Some(failure) => Err(refused(value, shape, depth, failure)),
    }
}

/// The body of `value`. With `stop` it ends where the reader has failed with this code at this byte.
fn write<V: Tree>(
    value: &V,
    shape: &'static Shape,
    depth: u32,
    stop: Option<(ErrorCode, usize)>,
) -> Result<Vec<u8>> {
    let mut body = Vec::new();
    let mut walker = Walker {
        out: Writer::new(&UNBOUNDED, &mut body),
        left: depth,
        reach: 0,
        buffered: false,
        stop,
        failure: Failure {
            code: ErrorCode::Limit,
            why: "the value is too large",
            known: &[],
            sure: false,
        },
        path: String::new(),
        steps: 0,
    };
    let done = walker.value(shape, value);
    if walker.out.out.len() < walker.reach {
        walker.out.out.resize(walker.reach, 0);
    }
    if done.is_ok() && walker.out.finish().is_ok() {
        return Ok(body);
    }
    let failure = walker.failure;
    let mut error = error(failure.code, &walker.path, failure.why);
    let mut before = ", only `";
    for name in failure.known {
        error.message.push_str(before);
        error.message.push_str(name);
        before = "`, `";
    }
    if !failure.known.is_empty() {
        error.message.push('`');
    }
    Err(error)
}

/// The error of a value that only its type has refused, with the place.
#[cold]
fn refused<V: Tree>(
    value: &V,
    shape: &'static Shape,
    depth: u32,
    failure: (ErrorCode, usize),
) -> Error {
    match write(value, shape, depth, Some(failure)) {
        Err(error) => error,
        Ok(_) => error(failure.0, "", "the type refuses the value"),
    }
}

/// An error at `path` below the whole value.
#[cold]
pub(super) fn error(code: ErrorCode, path: &str, why: &str) -> Error {
    Error::new(code, ["$", path, ": ", why].concat())
}

/// Puts the name of a field before the `path` below it.
#[cold]
pub(super) fn at_field(path: &mut String, name: &str) {
    path.insert_str(0, name);
    path.insert(0, '.');
}

/// Puts a key of a map before the `path` below it.
#[cold]
pub(super) fn at_key(path: &mut String, key: &str) {
    path.insert_str(0, "\"]");
    for letter in key.chars().rev() {
        path.insert(0, letter);
        if letter == '"' || letter == '\\' {
            path.insert(0, '\\');
        }
    }
    path.insert_str(0, "[\"");
}

/// Puts the number of an element before the `path` below it.
#[cold]
pub(super) fn at_index(path: &mut String, mut index: usize) {
    path.insert(0, ']');
    loop {
        path.insert(0, char::from(b'0' + (index % 10) as u8));
        index /= 10;
        if index == 0 {
            break;
        }
    }
    path.insert(0, '[');
}

// Why a value is refused, where several places say it.
const MISSING: &str = "the field is missing";
const TWICE: &str = "the field is there twice";
const NO_VARIANT: &str = "no variant has this name";
const UNFIT: &str = "the integer does not fit the type";

/// [`Walker::failure`] says why, and [`Walker::path`] where.
struct Failed;

type Step = std::result::Result<(), Failed>;

#[derive(Clone, Copy)]
struct Failure {
    code: ErrorCode,
    why: &'static str,
    /// The names that would have done, when a name is what is wrong.
    known: &'static [&'static str],
    /// Whether serde refuses the value as well. Otherwise nobody may take it for another variant.
    sure: bool,
}

struct Walker<'l> {
    out: Writer<'l>,
    /// How many levels of lists and objects may still open.
    left: u32,
    /// How long the body must be before the text. The reader takes no list with more elements than
    /// bytes are left, and a struct without fields has none.
    reach: usize,
    /// Whether the value is inside an untagged enum, which serde reads from a buffer. There it takes
    /// some values that it refuses elsewhere.
    buffered: bool,
    stop: Option<(ErrorCode, usize)>,
    failure: Failure,
    /// The place of the failure below the value that is being written.
    path: String,
    /// How many steps lead there.
    steps: usize,
}

/// Where the fields of a struct come from.
enum Source<'v, V: Tree> {
    /// An object, which may have the tag of an enum as well.
    Object(&'v V::Entries, Option<&'static str>),
    List(&'v [V]),
}

impl<V: Tree> Clone for Source<'_, V> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<V: Tree> Copy for Source<'_, V> {}

impl Walker<'_> {
    fn at_field(&mut self, name: &str) {
        self.steps += 1;
        at_field(&mut self.path, name);
    }

    fn at_key(&mut self, key: &str) {
        self.steps += 1;
        at_key(&mut self.path, key);
    }

    fn at_index(&mut self, index: usize) {
        self.steps += 1;
        at_index(&mut self.path, index);
    }

    /// Fails as serde does.
    #[cold]
    fn fail(&mut self, code: ErrorCode, why: &'static str) -> Failed {
        self.failure = Failure {
            code,
            why,
            known: &[],
            sure: true,
        };
        self.path.clear();
        self.steps = 0;
        Failed
    }

    /// Fails at a name that is none of `known`.
    #[cold]
    fn unknown(&mut self, why: &'static str, known: &'static [&'static str]) -> Failed {
        self.fail(ErrorCode::Unknown, why);
        self.failure.known = known;
        Failed
    }

    /// Fails where serde may read the value.
    #[cold]
    fn refuse(&mut self, code: ErrorCode, why: &'static str) -> Failed {
        self.fail(code, why);
        self.failure.sure = false;
        Failed
    }

    #[cold]
    fn mismatch(&mut self) -> Failed {
        self.fail(ErrorCode::Type, "the value does not fit the type")
    }

    #[cold]
    fn beyond(&mut self) -> Failed {
        self.refuse(ErrorCode::Range, "the integer is beyond 2^53 - 1")
    }

    /// Ends the walk when the reader has failed after what was written last.
    fn check(&mut self) -> Step {
        match self.stop {
            Some((code, at)) if at == self.out.out.len() => {
                let why = match code {
                    ErrorCode::Duplicate => "the key is there twice",
                    _ => "the type refuses the value",
                };
                Err(self.refuse(code, why))
            }
            _ => Ok(()),
        }
    }

    fn str(&mut self, text: &str) -> Step {
        match self.out.str(text) {
            Ok(()) => Ok(()),
            Err(code) => Err(self.refuse(code, "the text is too long")),
        }
    }

    fn float(&mut self, value: f64) -> Step {
        if !value.is_finite() {
            return Err(self.refuse(ErrorCode::Float, "the number is not finite"));
        }
        self.out.out.extend_from_slice(&value.to_le_bytes());
        Ok(())
    }

    /// An integer as a message holds it.
    fn signed(&mut self, value: i64) -> Step {
        if !(INT_MIN..=INT_MAX).contains(&value) {
            return Err(self.beyond());
        }
        match self.out.signed(value) {
            Ok(()) => Ok(()),
            Err(_) => Err(self.beyond()),
        }
    }

    /// Opens a list or object, which [`Self::leave`] ends.
    fn enter(&mut self) -> Step {
        match self.left.checked_sub(1) {
            Some(left) => self.left = left,
            None => return Err(self.refuse(ErrorCode::Depth, "lists and objects nest too deep")),
        }
        Ok(())
    }

    fn leave(&mut self) -> Step {
        self.left += 1;
        Ok(())
    }

    /// A number or anything else of free JSON, after the byte that says what it is.
    fn json<V: Tree>(&mut self, value: &V) -> Step {
        let kind = match value.look() {
            Look::Null => 0,
            Look::Bool(value) => 1 + u8::from(value),
            Look::Signed(_) => 3,
            Look::Float(_) => 4,
            Look::Str(_) => 5,
            Look::List(_) => 6,
            Look::Object(_) => 7,
            Look::Unsigned(_) => return Err(self.beyond()),
            Look::Bytes(_) | Look::Unfit => return Err(self.mismatch()),
        };
        self.out.out.push(kind);
        match value.look() {
            Look::Signed(value) => self.signed(value),
            Look::Float(value) => self.float(value),
            Look::Str(value) => self.str(value),
            Look::List(items) => self.items(items, None),
            Look::Object(object) => self.map::<V>(object, None),
            _ => Ok(()),
        }
    }

    /// A list and its length. The elements are free JSON when they have no type.
    fn items<V: Tree>(&mut self, items: &[V], ty: Option<Get>) -> Step {
        self.out.uvarint(items.len() as u64);
        self.elements(items, ty)
    }

    fn elements<V: Tree>(&mut self, items: &[V], ty: Option<Get>) -> Step {
        self.enter()?;
        self.reach = self.reach.max(self.out.out.len() + items.len());
        for (index, item) in items.iter().enumerate() {
            let step = match ty {
                Some(ty) => self.value(ty(), item),
                None => self.json(item),
            };
            if step.is_err() {
                self.at_index(index);
                return step;
            }
        }
        self.leave()
    }

    /// A map, or an object of free JSON.
    fn map<V: Tree>(&mut self, object: &V::Entries, ty: Option<Get>) -> Step {
        self.enter()?;
        self.out.uvarint(V::count(object) as u64);
        let mut done = Ok(());
        V::each(object, &mut |key, value| {
            done = self.str(key).and_then(|()| self.check());
            if done.is_ok() {
                done = match ty {
                    Some(ty) => self.value(ty(), value),
                    None => self.json(value),
                };
            }
            if done.is_err() {
                self.at_key(key);
            }
            done.is_ok()
        });
        done?;
        self.leave()
    }

    fn value<V: Tree>(&mut self, shape: &'static Shape, value: &V) -> Step {
        match (shape, value.look()) {
            (Shape::Wrapper(_, wrapper), _) => {
                self.value((wrapper.inner)(), value)?;
                match wrapper.kind {
                    Kind::Via => self.check(),
                    _ => Ok(()),
                }
            }
            (Shape::Option(inner, true), _) => self.value(inner(), value),
            (Shape::Option(..), Look::Null) => {
                self.out.out.push(0);
                Ok(())
            }
            (Shape::Option(inner, false), _) => {
                self.out.out.push(1);
                self.value(inner(), value)
            }
            (Shape::Json, _) => self.json(value),
            (Shape::Number, Look::Signed(value)) => match value {
                INT_MIN..=INT_MAX => self.float(value as f64),
                _ => Err(self.beyond()),
            },
            (Shape::Number, Look::Unsigned(_)) => Err(self.beyond()),
            (Shape::Number, Look::Float(value)) => {
                // The reader takes a whole number for an integer, unless this comes first.
                if whole(value).is_some() {
                    self.float(-0.0)?;
                }
                self.float(value)
            }
            (Shape::Bool, Look::Bool(value)) => {
                self.out.out.push(value.into());
                Ok(())
            }
            (Shape::Float, Look::Signed(value)) => self.float(value as f64),
            (Shape::Float, Look::Unsigned(value)) => self.float(value as f64),
            (Shape::Float, Look::Float(value)) => self.float(value),
            (Shape::Single, Look::Signed(value)) => self.single(value as f32),
            (Shape::Single, Look::Unsigned(value)) => self.single(value as f32),
            (Shape::Single, Look::Float(value)) => self.single(value as f32),
            (Shape::Str, Look::Str(value)) => self.str(value),
            (Shape::Bytes, Look::Bytes(bytes)) => {
                self.out.uvarint(bytes.len() as u64);
                self.out.out.extend_from_slice(bytes);
                Ok(())
            }
            // What serde_json makes of bytes.
            (Shape::Bytes, Look::List(items)) => {
                self.out.uvarint(items.len() as u64);
                for (index, item) in items.iter().enumerate() {
                    match item.look() {
                        Look::Signed(byte @ 0..=255) => self.out.out.push(byte as u8),
                        _ => {
                            let step = Err(self.mismatch());
                            self.at_index(index);
                            return step;
                        }
                    }
                }
                Ok(())
            }
            (Shape::Unsigned(bits, _), Look::Signed(value)) => {
                if value < 0 || value.checked_shr(*bits).is_some_and(|rest| rest > 0) {
                    return Err(self.fail(ErrorCode::Range, UNFIT));
                }
                if value > INT_MAX {
                    return Err(self.beyond());
                }
                self.out.uvarint(value as u64);
                Ok(())
            }
            (Shape::Signed(bits), Look::Signed(value)) => {
                let spare = 64 - bits;
                if value << spare >> spare != value {
                    return Err(self.fail(ErrorCode::Range, UNFIT));
                }
                self.signed(value)
            }
            (Shape::Unsigned(64, _), Look::Unsigned(_)) => Err(self.beyond()),
            (Shape::Unsigned(..) | Shape::Signed(_), Look::Unsigned(_)) => {
                Err(self.fail(ErrorCode::Range, UNFIT))
            }
            (Shape::List(ty), Look::List(items)) => self.items(items, Some(*ty)),
            (Shape::Fixed(ty, length), Look::List(items)) => {
                if items.len() != *length {
                    return Err(self.fail(ErrorCode::Type, "the list has another length"));
                }
                self.elements(items, Some(*ty))
            }
            (Shape::Map(ty), Look::Object(object)) => self.map::<V>(object, Some(*ty)),
            (Shape::Struct(_, record), look) => self.structure(record, look),
            (Shape::Members(_, names, other), look) => {
                let Some(name) = unit_name(look) else {
                    // A newer sender may have given the variant data, or send one that always had some.
                    return Err(match value.look() {
                        Look::Object(object)
                            if *other >= names.len()
                                && single::<V>(object)
                                    .is_some_and(|(name, _)| !names.contains(&name)) =>
                        {
                            self.unknown(NO_VARIANT, names)
                        }
                        _ => self.mismatch(),
                    });
                };
                self.pick(names, *other, named(names, name)).map(drop)
            }
            (Shape::Union(_, union), look) => match union.form {
                Form::External => self.external(union, look),
                _ => self.tagged(union, look),
            },
            (Shape::OneOf(_, variants), _) => self.one_of(variants, value),
            _ => Err(self.mismatch()),
        }
    }

    fn single(&mut self, value: f32) -> Step {
        if value.is_infinite() {
            return Err(self.refuse(ErrorCode::Range, "the number does not fit the type"));
        }
        self.float(value.into())
    }

    /// Writes the number of a variant and returns it: `at`, if it is one of `names`, or `other`.
    fn pick(
        &mut self,
        names: &'static [&'static str],
        other: usize,
        at: usize,
    ) -> std::result::Result<usize, Failed> {
        let at = if at < names.len() { at } else { other };
        if at >= names.len() {
            return Err(self.unknown(NO_VARIANT, names));
        }
        self.out.uvarint(at as u64);
        Ok(at)
    }

    /// A struct that stands by itself.
    fn structure<V: Tree>(&mut self, record: &'static Record, look: Look<'_, V>) -> Step {
        let source = match look {
            Look::Object(object) => Source::Object(object, None),
            Look::List(items) => Source::List(items),
            _ => return Err(self.mismatch()),
        };
        self.enter()?;
        self.fields(record, source)?;
        self.leave()
    }

    /// The fields of a struct.
    fn fields<V: Tree>(&mut self, record: &'static Record, source: Source<'_, V>) -> Step {
        if let Source::List(items) = source {
            let all = record.names.len() + record.hidden.len();
            if record.rules & LISTED == 0 || items.len() > all {
                return Err(self.mismatch());
            }
            if items.len() < record.least.into() {
                return Err(self.fail(ErrorCode::Required, "the list has too few elements"));
            }
        }
        let bitmaps = self.bitmaps(record.table.optional, record.table.nullable);
        let mut bits = [0; 2];
        let fields = record.names.iter().zip(record.types);
        for (index, ((name, ty), &flags)) in fields.zip(record.table.entries).enumerate() {
            let step = match source {
                Source::Object(object, _) => match V::find(object, name) {
                    (_, true) => Err(self.fail(ErrorCode::Duplicate, TWICE)),
                    (value, _) => self.field(*ty, flags, value, bitmaps, &mut bits),
                },
                Source::List(items) => {
                    let before = |(_, at): &&(&str, u16)| usize::from(*at) <= index;
                    let at = index + record.hidden.iter().filter(before).count();
                    self.field(*ty, flags, items.get(at), bitmaps, &mut bits)
                }
            };
            if step.is_err() {
                self.at_field(name);
                return step;
            }
        }
        match source {
            Source::Object(object, tag) if record.rules & CLOSED != 0 => {
                let hidden = |name: &str| record.hidden.iter().any(|(hidden, _)| *hidden == name);
                self.closed::<V>(object, record.names, &|name| {
                    tag == Some(name) || record.names.contains(&name) || hidden(name)
                })
            }
            // Whether serde takes the elements of the fields that do not travel, and no other
            // variant, is not known.
            Source::List(_) if self.buffered && !record.hidden.is_empty() => {
                Err(self.refuse(ErrorCode::Type, "the struct is not read from a list"))
            }
            _ => Ok(()),
        }
    }

    /// Refuses an object with a name that is not `known`, and says the `names` that are.
    fn closed<V: Tree>(
        &mut self,
        object: &V::Entries,
        names: &'static [&'static str],
        known: &dyn Fn(&str) -> bool,
    ) -> Step {
        let mut done = Ok(());
        V::each(object, &mut |name, _| {
            if !known(name) {
                done = Err(self.unknown("there is no such field", names));
                self.at_field(name);
            }
            done.is_ok()
        });
        done
    }

    /// Makes room for the bitmaps of a struct and returns where they start.
    fn bitmaps(&mut self, optional: usize, nullable: usize) -> [usize; 2] {
        let present = self.out.out.len();
        let null = present + optional.div_ceil(8);
        self.out.out.resize(null + nullable.div_ceil(8), 0);
        [present, null]
    }

    /// One field of a struct. `bits` counts those before it that have a bit in each bitmap.
    fn field<V: Tree>(
        &mut self,
        ty: Get,
        flags: u16,
        value: Option<&V>,
        [present, null]: [usize; 2],
        bits: &mut [usize; 2],
    ) -> Step {
        let [at, null_at] = *bits;
        bits[0] += usize::from(flags & OPTIONAL != 0);
        bits[1] += usize::from(flags & NULLABLE != 0);
        let mut shape = ty();
        let Some(value) = value else {
            let asked =
                matches!(shape, Shape::Wrapper(_, wrapper) if matches!(wrapper.kind, Kind::Asked));
            return match flags & (OPTIONAL | NEEDED) == OPTIONAL {
                true if !asked => Ok(()),
                // serde reads an `Option` that is `required` here as `None`.
                false if shape.null().is_some() => Err(self.refuse(ErrorCode::Required, MISSING)),
                _ => Err(self.fail(ErrorCode::Required, MISSING)),
            };
        };
        if matches!(value.look(), Look::Null) {
            if flags & NULLABLE != 0 {
                self.out.flag(flags & OPTIONAL != 0, present, at);
                self.out.flag(true, null, null_at);
                return Ok(());
            }
            // The schema has no null where a field that is left out reads as one.
            if flags & OPTIONAL != 0 && shape.null() == Some(false) {
                return match shape {
                    Shape::Wrapper(
                        _,
                        Wrapper {
                            kind: Kind::Default(is_null),
                            ..
                        },
                    ) if !is_null() => Err(self.refuse(
                        ErrorCode::Type,
                        "null would be read as the default of the type",
                    )),
                    _ => Ok(()),
                };
            }
        }
        self.out.flag(flags & OPTIONAL != 0, present, at);
        // The flags say what an `Option` would.
        loop {
            match shape {
                Shape::Option(inner, _) => return self.value(inner(), value),
                Shape::Wrapper(
                    _,
                    Wrapper {
                        kind: Kind::Via, ..
                    },
                ) => {
                    return self.value(shape, value);
                }
                Shape::Wrapper(_, wrapper) => shape = (wrapper.inner)(),
                _ => return self.value(shape, value),
            }
        }
    }

    /// An enum with a tag in its JSON.
    fn tagged<V: Tree>(&mut self, union: &'static Union, look: Look<'_, V>) -> Step {
        let adjacent = union.form == Form::Adjacent;
        self.enter()?;
        let (tag, twice, source) = match look {
            Look::Object(object) => {
                let (tag, twice) = V::find(object, union.tag);
                (tag, twice, Source::Object(object, Some(union.tag)))
            }
            Look::List([tag, rest @ ..]) if !adjacent || rest.len() == 1 => {
                (Some(tag), false, Source::List(rest))
            }
            _ => return Err(self.mismatch()),
        };
        // From its buffer, serde takes the number of a variant for its name, and beside a content it
        // takes the tag for an enum without data.
        let beside = adjacent && matches!(source, Source::Object(..));
        let numbers = self.buffered && !beside;
        let count = union.names.len();
        let at = match tag.map(V::look) {
            _ if twice => Err(self.fail(ErrorCode::Duplicate, TWICE)),
            None => Err(self.fail(ErrorCode::Required, MISSING)),
            Some(Look::Str(name)) => Ok(named(union.names, name)),
            Some(Look::Signed(number @ 0..)) if numbers && (number as u64) < count as u64 => {
                Ok(number as usize)
            }
            // Any other number is the variant for the rest, if there is one.
            Some(Look::Signed(0..) | Look::Unsigned(_)) if numbers && union.other < count => {
                Ok(usize::MAX)
            }
            Some(look) if beside => unit_name(look)
                .map(|name| named(union.names, name))
                .ok_or_else(|| self.mismatch()),
            Some(_) => Err(self.mismatch()),
        };
        let step = at.and_then(|at| self.pick(union.names, union.other, at));
        let at = match step {
            Ok(at) => at,
            Err(failed) => {
                match source {
                    Source::Object(..) => self.at_field(union.tag),
                    Source::List(_) => self.at_index(0),
                }
                return Err(failed);
            }
        };
        let variant = &union.variants[at];
        if !adjacent {
            self.beside(variant, source)?;
            return self.leave();
        }
        let content = match source {
            Source::Object(object, _) => match V::find(object, union.content) {
                (_, true) => {
                    let step = Err(self.fail(ErrorCode::Duplicate, TWICE));
                    self.at_field(union.content);
                    return step;
                }
                (content, _) => content,
            },
            Source::List(items) => items.first(),
        };
        let step = match (variant, content) {
            (Variant::Unit, None) => Ok(()),
            // serde reads this struct from an object only.
            (Variant::Record(_), Some(content)) if matches!(content.look(), Look::List(_)) => {
                Err(self.mismatch())
            }
            _ => self.held(variant, content),
        };
        if step.is_err() {
            match source {
                Source::Object(..) => self.at_field(union.content),
                Source::List(_) => self.at_index(1),
            }
            return step;
        }
        if let (Source::Object(object, _), true) = (source, union.closed) {
            self.closed::<V>(object, &[], &|name| {
                name == union.tag || name == union.content
            })?;
        }
        self.leave()
    }

    /// A variant whose fields stand in the struct of the enum.
    fn beside<V: Tree>(&mut self, variant: &'static Variant, source: Source<'_, V>) -> Step {
        match variant {
            Variant::Unit => match source {
                Source::List([_, ..]) => Err(self.mismatch()),
                _ => Ok(()),
            },
            Variant::Record(record) => self.fields(record, source),
            Variant::One(ty) => {
                let mut shape = ty();
                while let Shape::Wrapper(_, wrapper) = shape {
                    shape = (wrapper.inner)();
                }
                match shape {
                    Shape::Struct(_, record) => self.fields(record, source),
                    _ => Err(self.mismatch()),
                }
            }
        }
    }

    /// A variant that is the only field of the struct of the enum.
    fn held<V: Tree>(&mut self, variant: &'static Variant, content: Option<&V>) -> Step {
        match (variant, content.map(V::look)) {
            (Variant::Unit, Some(Look::Null)) => Ok(()),
            (Variant::Unit, _) => Err(self.mismatch()),
            (Variant::One(ty), _) => {
                let flags = match ty().null() {
                    None => 0,
                    Some(true) => OPTIONAL,
                    Some(false) => OPTIONAL | NULLABLE,
                };
                let bit = |flag| usize::from(flags & flag != 0);
                let bitmaps = self.bitmaps(bit(OPTIONAL), bit(NULLABLE));
                self.field(*ty, flags, content, bitmaps, &mut [0; 2])
            }
            (Variant::Record(_), None) => Err(self.fail(ErrorCode::Required, MISSING)),
            (Variant::Record(record), Some(look)) => self.structure(record, look),
        }
    }

    /// An enum that serde writes as a name, or as an object of the name and what the variant holds.
    fn external<V: Tree>(&mut self, union: &'static Union, look: Look<'_, V>) -> Step {
        let (name, content) = match look {
            Look::Str(name) => (name, None),
            Look::Object(object) => match single::<V>(object) {
                Some((name, content)) => (name, Some(content)),
                None => return Err(self.fail(ErrorCode::Type, "the object needs one field")),
            },
            _ => return Err(self.mismatch()),
        };
        let at = self.pick(union.names, union.other, named(union.names, name))?;
        let variant = &union.variants[at];
        let Some(content) = content else {
            return match variant {
                Variant::Unit => Ok(()),
                _ => Err(self.fail(ErrorCode::Type, "the variant needs a value")),
            };
        };
        self.enter()?;
        let step = match (variant, content.look()) {
            (Variant::Unit, _) => self.held(variant, Some(content)),
            // serde reads this struct from a list only out of its buffer.
            (Variant::Record(_), Look::List(_)) if !self.buffered => Err(self.mismatch()),
            _ if !union.content.is_empty() => self.held(variant, Some(content)),
            (_, look) => {
                let source = match look {
                    Look::Object(object) => Some(Source::Object(object, None)),
                    Look::List(items) => Some(Source::List(items)),
                    _ => None,
                };
                match source {
                    Some(source) => self.enter().and_then(|()| {
                        self.beside(variant, source)?;
                        self.leave()
                    }),
                    None => Err(self.mismatch()),
                }
            }
        };
        if step.is_err() {
            self.at_field(name);
            return step;
        }
        self.leave()
    }

    /// An untagged enum: the first variant that takes the value, as in serde. When none does, the
    /// failure is the one that lies deepest.
    fn one_of<V: Tree>(&mut self, variants: &'static [Variant], value: &V) -> Step {
        let (mark, left) = (self.out.mark(), self.left);
        let buffered = std::mem::replace(&mut self.buffered, true);
        let mut deepest: Option<(Failure, String, usize)> = None;
        for (at, variant) in variants.iter().enumerate() {
            self.out.uvarint(at as u64);
            let step = match variant {
                Variant::Record(record) => self.structure(record, value.look()),
                Variant::One(ty) => self.value(ty(), value),
                Variant::Unit => Err(self.mismatch()),
            };
            if step.is_ok() || !self.failure.sure {
                self.buffered = buffered;
                return step;
            }
            self.out.undo(mark);
            self.left = left;
            let path = std::mem::take(&mut self.path);
            if !matches!(&deepest, Some((.., steps)) if *steps >= self.steps) {
                deepest = Some((self.failure, path, self.steps));
            }
        }
        if let Some(deepest) = deepest {
            (self.failure, self.path, self.steps) = deepest;
        }
        Err(Failed)
    }
}

/// The number of a name, or one that no name has.
fn named(names: &[&str], name: &str) -> usize {
    let at = names.iter().position(|it| *it == name);
    at.unwrap_or(usize::MAX)
}

/// The name of a variant without data, which serde also reads from an object: `{"name": null}`.
fn unit_name<V: Tree>(look: Look<'_, V>) -> Option<&str> {
    match look {
        Look::Str(name) => Some(name),
        Look::Object(object) => {
            let (name, value) = single::<V>(object)?;
            matches!(value.look(), Look::Null).then_some(name)
        }
        _ => None,
    }
}

/// The only entry of an object.
fn single<V: Tree>(object: &V::Entries) -> Option<(&str, &V)> {
    let mut first = None;
    V::each(object, &mut |name, value| {
        first = Some((name, value));
        false
    });
    first.filter(|_| V::count(object) == 1)
}
