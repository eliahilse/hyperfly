use super::{write, Reader, Typed};
use crate::codec::{HEADER_SIZE, MAGIC, WIRE_VERSION};
use crate::wire::{Error, ErrorCode, Limits, Result};
use std::marker::PhantomData;

/// Reads and writes values of one [`Typed`] type.
pub struct TypedCodec<T> {
    fingerprint: [u8; 16],
    limits: Limits,
    value: PhantomData<fn() -> T>,
}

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
    Error::new(code, message)
}

fn hex(bytes: &[u8]) -> String {
    let digit = |value: u8| char::from(value + if value < 10 { b'0' } else { b'a' - 10 });
    bytes
        .iter()
        .flat_map(|byte| [digit(byte >> 4), digit(byte & 15)])
        .collect()
}

impl<T: Typed> TypedCodec<T> {
    /// A codec with a fingerprint known when the program is built.
    pub const fn with_fingerprint(fingerprint: [u8; 16], limits: Limits) -> TypedCodec<T> {
        TypedCodec {
            fingerprint,
            limits,
            value: PhantomData,
        }
    }

    /// The first 16 bytes of the SHA-256 of the artifact, which every message starts with.
    pub fn fingerprint(&self) -> &[u8; 16] {
        &self.fingerprint
    }

    /// The encoding and decoding bounds.
    pub fn limits(&self) -> &Limits {
        &self.limits
    }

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
            return Err(Error {
                code: ErrorCode::Fingerprint,
                message: "codec fingerprint does not match payload".into(),
                mismatch: Some(Box::new((hex(&self.fingerprint), hex(fingerprint)))),
            });
        }
        self.decode_body(body)
    }

    /// Encodes `value` as a body without an envelope header.
    pub fn encode_body(&self, value: &T) -> Result<Vec<u8>> {
        self.write(value, Vec::new())
    }

    /// Encodes `value` with the envelope header.
    pub fn encode(&self, value: &T) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        out.extend_from_slice(&MAGIC);
        out.push(WIRE_VERSION);
        out.extend_from_slice(&self.fingerprint);
        self.write(value, out)
    }

    fn write(&self, value: &T, out: Vec<u8>) -> Result<Vec<u8>> {
        write::write(value.view(), &self.limits, out)
            .map_err(|code| Error::new(code, "value cannot be encoded"))
    }
}
