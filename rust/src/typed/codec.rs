use super::{schema, write, Encode, Reader, Typed};
#[cfg(doc)]
use crate::codec::Codec;
use crate::codec::{HEADER_SIZE, MAGIC, WIRE_VERSION};
use crate::ir::{
    check_artifact_nesting, dismantle, fingerprint_of, serialize_artifact, validate_pooled, Node,
    Plan,
};
use crate::wire::{Error, ErrorCode, Limits, Result};
use std::fmt;
use std::marker::PhantomData;

/// Reads and writes values of one [`Typed`] type, or only writes those of an [`Encode`] type.
///
/// [`Self::new`] derives the fingerprint from the type. A program that must stay small passes a
/// constant to [`Self::with_fingerprint`] instead, which leaves the schema, its names and SHA-256
/// out of the binary, and compares the two in a test with [`Self::check`].
///
/// ```
/// use hyperfly_core::{typed::TypedCodec, Limits};
///
/// const WORDS: [u8; 16] = [
///     0x67, 0x28, 0xba, 0xe9, 0x17, 0x50, 0xa6, 0xc3, 0x1b, 0xfb, 0x4a, 0x1a, 0x07, 0xa5, 0x40, 0x68,
/// ];
/// let codec = TypedCodec::<Vec<String>>::with_fingerprint(WORDS, Limits::default());
/// let words = vec!["one".to_owned(), "two".to_owned()];
/// assert_eq!(codec.decode(&codec.encode(&words)?)?, words);
///
/// // in a test:
/// codec.check()?;
/// # Ok::<(), hyperfly_core::Error>(())
/// ```
pub struct TypedCodec<T> {
    fingerprint: [u8; 16],
    limits: Limits,
    value: PhantomData<fn() -> T>,
}

impl<T> Clone for TypedCodec<T> {
    fn clone(&self) -> Self {
        TypedCodec {
            fingerprint: self.fingerprint,
            limits: self.limits.clone(),
            value: PhantomData,
        }
    }
}

impl<T> fmt::Debug for TypedCodec<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TypedCodec")
            .field("fingerprint", &hex(&self.fingerprint))
            .field("limits", &self.limits)
            .finish_non_exhaustive()
    }
}

/// The room for a message that is being written. Most messages that are sent often fit, and need
/// no second allocation.
const SMALL: usize = 128;

/// An error that names the byte a value failed at. The text is put together by hand, because the
/// formatting machinery of the standard library is larger than the whole reader.
fn failure(code: ErrorCode, at: usize) -> Error {
    let mut digits = Vec::new();
    let mut left = at;
    loop {
        digits.push(b'0' + (left % 10) as u8);
        left /= 10;
        if left == 0 {
            break;
        }
    }
    let mut message = String::from("body byte ");
    message.extend(digits.iter().rev().map(|digit| char::from(*digit)));
    if code == ErrorCode::Required {
        message.push_str(": a field is missing; `#[serde(default)]` lets it be read without");
    }
    Error::new(code, message)
}

fn hex(bytes: &[u8]) -> String {
    let digit = |value: u8| char::from(value + if value < 10 { b'0' } else { b'a' - 10 });
    bytes
        .iter()
        .flat_map(|byte| [digit(byte >> 4), digit(byte & 15)])
        .collect()
}

fn mismatch(expected: &[u8], actual: &[u8]) -> Error {
    let (expected, actual) = (hex(expected), hex(actual));
    Error {
        code: ErrorCode::Fingerprint,
        message: ["codec fingerprint ", &expected, " does not match ", &actual].concat(),
        mismatch: Some(Box::new((expected, actual))),
    }
}

impl<T: Encode> TypedCodec<T> {
    /// A codec with the fingerprint of the type. Returns [`ErrorCode::Ir`] when its schema is not
    /// valid, for example because an array holds constants only.
    pub fn new(limits: Limits) -> Result<TypedCodec<T>> {
        let fingerprint = Self::derive_fingerprint()?;
        Ok(Self::with_fingerprint(fingerprint, limits))
    }

    fn derive_fingerprint() -> Result<[u8; 16]> {
        let (schema, names) = schema::schema::<T>();
        // What `Codec::compile` does up to here. A whole codec would bring its own reader and
        // writer into the program.
        let valid = names
            .and_then(|()| check_artifact_nesting(&schema, None))
            .and_then(|()| validate_pooled(&schema).map(drop));
        let fingerprint =
            valid.map(|()| fingerprint_of(&serialize_artifact(&schema, Plan::Pooled, None)));
        dismantle(schema);
        fingerprint
    }

    /// The schema of the type, for a peer in another language.
    ///
    /// ```
    /// use hyperfly_core::{typed::TypedCodec, Node};
    ///
    /// assert_eq!(TypedCodec::<bool>::schema(), Node::Bool);
    /// ```
    ///
    /// It is one that [`Codec::compile`] refuses when two types say the same name with
    /// `#[hyperfly(name = "…")]` and have different schemas; [`Self::new`] says which.
    pub fn schema() -> Node {
        schema::schema::<T>().0
    }

    /// Compares the fingerprint with the one of the type; meant for a test beside a constant
    /// fingerprint. Returns [`ErrorCode::Fingerprint`] with both when they differ.
    pub fn check(&self) -> Result<()> {
        let expected = Self::derive_fingerprint()?;
        if expected != self.fingerprint {
            return Err(mismatch(&expected, &self.fingerprint));
        }
        Ok(())
    }

    /// A codec with a fingerprint known when the program is built, such as the `fingerprint` of a
    /// codec compiled from [`Self::schema`].
    pub const fn with_fingerprint(fingerprint: [u8; 16], limits: Limits) -> TypedCodec<T> {
        TypedCodec {
            fingerprint,
            limits,
            value: PhantomData,
        }
    }

    /// The first 16 bytes of the SHA-256 of the artifact, which every message starts with. These
    /// are the bytes themselves; [`Codec::fingerprint`] spells them in hex.
    pub fn fingerprint(&self) -> &[u8; 16] {
        &self.fingerprint
    }

    /// The encoding and decoding bounds.
    pub fn limits(&self) -> &Limits {
        &self.limits
    }

    /// Encodes `value` as a body without an envelope header.
    pub fn encode_body(&self, value: &T) -> Result<Vec<u8>> {
        self.write(value, Vec::with_capacity(SMALL))
    }

    /// Encodes `value` with the envelope header.
    pub fn encode(&self, value: &T) -> Result<Vec<u8>> {
        let mut out = Vec::with_capacity(SMALL);
        out.extend_from_slice(&MAGIC);
        out.push(WIRE_VERSION);
        out.extend_from_slice(&self.fingerprint);
        self.write(value, out)
    }

    fn write(&self, value: &T, mut out: Vec<u8>) -> Result<Vec<u8>> {
        match write::write(value.view(), &self.limits, &mut out) {
            Ok(()) => Ok(out),
            Err(code) => Err(Error::new(code, "value cannot be encoded")),
        }
    }
}

impl<T: Typed> TypedCodec<T> {
    /// Decodes a body without an envelope header.
    pub fn decode_body(&self, data: &[u8]) -> Result<T> {
        let mut reader = Reader::new(data, &self.limits);
        let value = T::take(&mut reader);
        match reader.finish() {
            None => Ok(value),
            Some((code, at)) => Err(failure(code, at)),
        }
    }

    /// Verifies the envelope header and decodes the body.
    pub fn decode(&self, data: &[u8]) -> Result<T> {
        let Some((header, body)) = data.split_first_chunk::<HEADER_SIZE>() else {
            return Err(Error::new(
                ErrorCode::Header,
                "shorter than envelope header",
            ));
        };
        let [magic0, magic1, version, fingerprint @ ..] = header;
        if [*magic0, *magic1] != MAGIC {
            return Err(Error::new(ErrorCode::Header, "bad magic"));
        }
        if *version != WIRE_VERSION {
            return Err(Error::new(ErrorCode::Header, "unsupported wire major"));
        }
        if *fingerprint != self.fingerprint {
            return Err(mismatch(&self.fingerprint, fingerprint));
        }
        self.decode_body(body)
    }
}
