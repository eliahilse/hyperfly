#![doc = include_str!("../README.md")]
#![deny(unsafe_code)]
#![warn(missing_docs)]

mod codec;
mod ir;
#[allow(unsafe_code)]
mod simd;
mod text;
pub mod typed;
mod value;
mod wire;

pub use codec::{Codec, CompileOptions, HEADER_SIZE, MAGIC, WIRE_VERSION};
pub use ir::{
    fingerprint_of, serialize_artifact, serialize_node, Derivation, Field, GrammarCase, GrammarNum,
    GrammarToken, Literal, Named, Node, Plan, Profile, ProfileColumn, MAX_DICT_ENTRIES,
};
pub use value::Value;
pub use wire::{Error, ErrorCode, Limits, Result, INT_MAX, INT_MIN};
