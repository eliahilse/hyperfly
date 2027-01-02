# hyperfly-core

Rust codec for the [hyperfly](https://hyperfly.dev) wire format.

The crate compiles a canonical IR into a `Codec` that encodes and decodes
row, columnar or pooled bodies. Columnar codecs can use a trained profile.
The Rust, TypeScript and Python implementations share golden vectors to
verify byte-for-byte agreement.

For 1.0 the crate is codec-only. HTTP negotiation, schema adapters and profile
training live in the TypeScript and Python packages; a Rust peer builds the IR
and profile itself and can check them against a peer's served artifact by
comparing fingerprints.

```toml
[dependencies]
hyperfly-core = "1"
```

## Quick start

```rust
use hyperfly_core::{Codec, CompileOptions, Field, Node, Value};

fn main() -> Result<(), hyperfly_core::Error> {
    let ir = Node::Struct(vec![Field {
        name: "id".into(),
        ty: Node::Str,
        optional: false,
        nullable: false,
    }]);
    let codec = Codec::compile(ir, CompileOptions::default())?;

    let value = Value::Object(vec![("id".into(), Value::Str("abc".into()))]);
    let bytes = codec.encode(&value)?;
    assert_eq!(codec.decode(&bytes)?, value);
    Ok(())
}
```

`codec.fingerprint()` is the hex fingerprint peers negotiate on.

## Pooled plan

`Plan::Pooled` writes each distinct string once per body, including map keys.
It supports `Node::Union` for structs with a string tag, `Node::OneOf` for
alternatives distinguished by value type, `Node::Map`, `Node::Json` and
recursive schemas with `Node::Defs` and `Node::Ref`. A pooled schema cannot
use a profile. Its array elements must have a payload, so an array of literals
is invalid.

```rust
use hyperfly_core::{Codec, CompileOptions, Node, Plan, Value};

let codec = Codec::compile(
    Node::Map(Box::new(Node::Json)),
    CompileOptions::new().with_plan(Plan::Pooled),
)?;
let page = Value::Object(vec![
    ("title".into(), Value::Str("Notes".into())),
    ("labels".into(), Value::Array(vec![Value::Str("Notes".into())])),
]);
assert_eq!(codec.decode(&codec.encode(&page)?)?, page);
# Ok::<(), hyperfly_core::Error>(())
```

Maps and JSON objects use `Value::Object` in entry order. Repeated keys
return `ErrorCode::Duplicate`. Under `Node::Json`, safe integer values decode
as `Value::Int`, even when encoded from `Value::Float`. Other finite floats
decode as `Value::Float`. The string pool borrows the body during decoding.
The returned `Value` owns its strings, including repeated text and schema
constants.

For a small WebAssembly build, select `Plan::Pooled` directly at the call
to `Codec::compile` so the optimizer can discard columnar code. Use
`hyperfly-core = { version = "1", default-features = false }` to omit the
default `deflate` feature. Such builds never pack string columns and return
`ErrorCode::Unsupported` for packed input after checking declared lengths
and the byte budget, even with `with_pack(true)`. A program with types of its
own gets smaller still with [typed structs](#typed-structs).

## Typed structs

With the `derive` feature a Rust type reads and writes pooled bodies itself,
without a `Value` in between. `#[derive(Typed)]` takes the names, tags,
defaults and predicates from the serde attributes the type already has, so the
schema cannot drift from its JSON. The type does not have to derive the serde
traits.

```toml
[dependencies]
hyperfly-core = { version = "1", features = ["derive"] }
```

```rust,ignore
use hyperfly_core::typed::{Typed, TypedCodec};
use hyperfly_core::Limits;

#[derive(Typed, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "camelCase")]
enum Block {
    Paragraph(Paragraph),
    PageBreak,
}

#[derive(Typed, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
struct Paragraph {
    plain_text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    children: Vec<Block>,
    #[serde(flatten)]
    place: Place,
    /// Not in the schema: a paragraph that is read has the default here.
    #[hyperfly(skip)]
    cached_width: f64,
}

#[derive(Typed, Debug, PartialEq)]
struct Place {
    page: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    column: Option<u32>,
}

fn main() -> Result<(), hyperfly_core::Error> {
    let codec = TypedCodec::<Vec<Block>>::new(Limits::default())?;
    let blocks = vec![
        Block::Paragraph(Paragraph {
            plain_text: "Notes".into(),
            children: vec![Block::PageBreak],
            place: Place { page: 3, column: None },
            cached_width: 0.0,
        }),
        Block::PageBreak,
    ];
    assert_eq!(codec.decode(&codec.encode(&blocks)?)?, blocks);

    // The schema for a peer in another language, here a union that contains itself.
    println!("{:?}", TypedCodec::<Vec<Block>>::schema());
    Ok(())
}
```

A struct is a `struct`, an enum of plain variants an `enum`, one with
`tag = "…"` a `union`, with or without `content`, and one with `untagged` a
`oneOf`. Sets and tuples of one type are arrays, and `Box`, `Rc`, `Arc` and
`Cow<'static, …>` are what they hold. A map has strings or integers as keys, or
a type of your own that implements `typed::Key`. A field with
`skip_serializing_if` is optional, an `Option` without it optional and
nullable, a field with `default` alone optional but always written, and every
other field required. As with serde, a field that a predicate leaves out needs a
default to be read without, unless it is an `Option`. A type that is used more
than once becomes a definition. The documentation of the derive lists all
attributes and where it differs from serde.

Attributes the schema cannot express, such as `with`, are compile errors that
name the field, until `#[hyperfly(via = "Type")]` converts it or
`#[hyperfly(ignore_serde)]` says that the attribute does not matter. Two uses
of `deserialize_with` have a form of their own:

```rust,ignore
/// Always there, and null for `None`.
#[serde(deserialize_with = "required_option")]
#[hyperfly(required)]
parent: Option<u32>,
/// Left out for `None`, null for `Some(None)`.
#[serde(default, deserialize_with = "some_option", skip_serializing_if = "Option::is_none")]
#[hyperfly(keep_null)]
theme: Option<Option<String>>,
```

serde writes an enum with data as `{"text": …}` unless it has a tag, and the
schema has no such form. When that JSON has to stay, because it is stored for
example, give the enum a tag for hyperfly alone:

```rust,ignore
#[derive(Typed, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[hyperfly(tag = "type", content = "value")]
enum Run {
    Text(String),
    Field(String),
}
```

The schema and the bytes are the ones `#[serde(tag = "type", content = "value")]`
would give, so a peer in TypeScript reads `{type: "text", value: "Total"}`, while
serde still reads and writes `{"text": "Total"}`. `content` can be left out when
every variant is a struct or empty.

`#[hyperfly(skip)]` and `#[hyperfly(only(a, b))]` keep fields out of the
message.

A type that is only written derives `Encode` instead of `Typed`. It has the same
schema and may borrow what it holds, such as `&'a str`, `&'a [Line]` or
`Option<&'a Page>`:

```rust,ignore
#[derive(Encode)]
struct Page<'a> {
    title: &'a str,
    lines: &'a [Line],
}
TypedCodec::<Page>::new(Limits::default())?.encode(&Page { title, lines })?;
```

A definition is called what its type is called in Rust, and its name is part of
the fingerprint. When a borrowed type stands for an owned one, or when a Rust
type is renamed, `#[hyperfly(name = "Page")]` says the name instead.

A type also goes to and from values without a type, such as JSON, with the same
attributes and neither serde nor the schema:

```rust,ignore
use hyperfly_core::typed::{from_value, to_value, Typed};
use hyperfly_core::Value;

#[derive(Typed, Debug, PartialEq)]
struct Size {
    width: f64,
}

let value = Value::Object(vec![("width".into(), Value::Float(1.5))]);
let size: Size = from_value(&value)?;
assert_eq!(size, Size { width: 1.5 });
assert_eq!(to_value::<Value>(&size)?, value);
```

With the `serde_json` feature they take and give a `serde_json::Value` too.
`from_value` gives what `serde_json::from_value` gives, or an error with its
place, such as `$.blocks[3].width`. Its documentation lists the differences.

A field of the type `hyperfly_core::Value` is free JSON, the `json` of a schema.
It holds everything but bytes, and an object with a name twice is refused.

The `serde_json` feature adds `serde_json::Number` as a `float64`, its `Value`
as a `json` too and `Map<String, Value>` as a map of them. An integral `Number` reads
back as an integer, as it does from JSON text. The `indexmap` feature adds
`IndexMap` as a map that keeps its order.

`typed::hash`, `typed::same` and `typed::walk` go through what a value would
write, without writing it.

### Small binaries

One reader and one writer serve all types, and a program links only the half it
uses. Names are needed for the schema alone: with a constant fingerprint
neither they nor SHA-256 reach the binary. Compare the constant with the type
in a test:

```rust
use hyperfly_core::{typed::TypedCodec, Limits};

fn words() -> TypedCodec<Vec<String>> {
    const FINGERPRINT: [u8; 16] = [
        0x67, 0x28, 0xba, 0xe9, 0x17, 0x50, 0xa6, 0xc3, 0x1b, 0xfb, 0x4a, 0x1a, 0x07, 0xa5, 0x40, 0x68,
    ];
    TypedCodec::with_fingerprint(FINGERPRINT, Limits::default())
}

// in a test:
words().check().unwrap();
```

In WebAssembly, `-C target-feature=+simd128` in `RUSTFLAGS` lets messages with
much text that is not ASCII be read in about two thirds of the time, for 2 KB.
Everything works without it as well.

## JSON text without serde

The feature `json` reads and writes JSON text straight from Rust types. The
derives `ReadJson` and `WriteJson` take the serde attributes of a type, and the
text is the one of `serde_json`: what it writes, what it takes and what it
refuses. They may stand beside `Typed` on one type.

```toml
[dependencies]
hyperfly-core = { version = "1", features = ["derive", "json"] }
```

```rust,ignore
use hyperfly_core::json::{from_str, to_string, ReadJson, WriteJson};

#[derive(ReadJson, WriteJson, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "camelCase")]
enum Shape {
    Circle { radius: f32 },
    Group { shapes: Vec<Shape> },
}

let shape: Shape = from_str(r#"{"kind":"group","shapes":[{"kind":"circle","radius":0.1}]}"#)?;
assert_eq!(to_string(&shape), r#"{"kind":"group","shapes":[{"kind":"circle","radius":0.1}]}"#);

let error = from_str::<Shape>(r#"{"kind":"circle","radius":"wide"}"#).unwrap_err();
assert_eq!(
    error.message(),
    r#"$.radius: expected a number, found "wide" at line 1 column 27"#
);
```

An attribute that the derives do not know does not compile. Functions named by
`with` or `deserialize_with` are others than those for serde: they read from a
`TextReader`, whose methods may still change. The documentation of
`hyperfly_core::json` lists the attributes and the limits.

## Columnar plan and profiles

`Plan::Columnar` lays arrays of structs out column by column. A `Profile`
adds decode-critical knowledge for string columns: dictionaries, grammars and
derived columns. Each `ProfileColumn` names its column by leaf ordinal. Ordinals
come from a depth-first walk of the schema in declared order that continues
through struct fields, nullable inner nodes and the elements of ineligible
arrays. Each eligible array contributes all of its flattened leaves, of every
kind, as consecutive ordinals and is not descended into further. The
fingerprint covers the profile, so peers only agree when they compiled the
same one.

```rust
use hyperfly_core::{Codec, CompileOptions, Field, Node, Plan, Profile, ProfileColumn, Value};

fn main() -> Result<(), hyperfly_core::Error> {
    let ir = Node::Array {
        element: Box::new(Node::Struct(vec![Field {
            name: "status".into(),
            ty: Node::Str,
            optional: false,
            nullable: false,
        }])),
        length: None,
    };
    let profile = Profile::new(
        1,
        vec![ProfileColumn::new(0).with_dict(vec!["active".into(), "paused".into()])],
    );
    let codec = Codec::compile(
        ir,
        CompileOptions::new()
            .with_plan(Plan::Columnar)
            .with_profile(profile),
    )?;

    let value = Value::Array(vec![
        Value::Object(vec![("status".into(), Value::Str("active".into()))]),
        Value::Object(vec![("status".into(), Value::Str("paused".into()))]),
    ]);
    assert_eq!(codec.decode(&codec.encode(&value)?)?, value);
    Ok(())
}
```

## Decoding untrusted input

Decoding is bounded by `Limits`: nesting depth, item counts and byte lengths are
capped, a declared count must be payable by the bytes still on the wire, and
every failure is a typed `Error` with an `ErrorCode`, never a panic or a partial
value. Start from the defaults and tighten individual fields:

```rust
use hyperfly_core::{Codec, CompileOptions, Limits, Node};

fn main() -> Result<(), hyperfly_core::Error> {
    let mut limits = Limits::default();
    limits.max_depth = 16;
    limits.max_total_bytes = 1 << 20;
    let codec = Codec::compile(Node::Str, CompileOptions::new().with_limits(limits))?;
    assert_eq!(codec.limits().max_depth, 16);
    Ok(())
}
```

- `max_depth` bounds nesting of structs, arrays and nullable values.
- `max_items` bounds the element count of each array, and `max_total_items`
  the sum of all array counts in one body.
- `max_byte_length` bounds each string or bytes value, packed blob and
  inflated column. Literal and enum values are schema constants and are exempt,
  though they still count toward the byte budget.
- `max_total_bytes` bounds the decoded string and bytes total in one body,
  including reconstructed values: literals, enum members and dictionary,
  grammar and derived strings.
- `max_amplification` and `max_byte_amplification` scale item and byte budgets
  with the body length, so a short body cannot declare a large result.

Under the pooled plan, maps and JSON containers count toward depth and
item limits. Each count must fit in the remaining value bytes, one byte per
entry. The item budget is `max_total_items` and `max_amplification` has no
effect. Each occurrence of pooled text, including keys and repeats, counts
toward the byte budget. Literals, enum members and tags are exempt.

Schemas have their own bound, independent of `max_depth`: `Codec::compile`
returns `ErrorCode::Ir` for a schema or profile whose canonical artifact would
nest JSON containers deeper than 512.

Compiling any schema within that bound, and encoding or decoding at default
limits, fit a 2 MiB thread stack in debug and release builds. Encoding and
decoding need proportionally more stack when raising `max_depth` far
above the default. Row and columnar code use roughly 9 KiB per level in a
debug build. Pooled traversal handles definitions, references and variant
selection in a loop, so only depth-counting nodes add recursion.

## Errors

Every failure carries an `ErrorCode` and a message. The codes are the same
codec error codes the TypeScript and Python packages report. A fingerprint
mismatch from `decode` also reports both fingerprints through
`err.fingerprint_mismatch()`.

```rust
use hyperfly_core::{Codec, CompileOptions, ErrorCode, Limits, Node};

fn main() -> Result<(), hyperfly_core::Error> {
    let mut limits = Limits::default();
    limits.max_items = 2;
    let ir = Node::Array {
        element: Box::new(Node::Bool),
        length: None,
    };
    let codec = Codec::compile(ir, CompileOptions::new().with_limits(limits))?;

    let err = codec.decode_body(&[3, 0b111]).unwrap_err();
    match err.code() {
        ErrorCode::Limit => assert_eq!(err.code().as_str(), "limit"),
        other => panic!("unexpected {other}: {}", err.message()),
    }
    Ok(())
}
```

## Stability

The public API of hyperfly-core follows semantic versioning from 1.0. The format
of messages may change in a minor release, and a message of another version is
refused, never misread. The minimum supported Rust version is covered by
its own policy below. Enums and option structs marked
`#[non_exhaustive]` may gain variants or fields in minor releases, so match
them with a wildcard arm and build options from `Default` or `new()`. The only
`unsafe` code of the crate is in one small module, which checks with vector
instructions that the text of a message is UTF-8; the compiler refuses it
everywhere else.

## Minimum supported Rust version

Rust 1.82 for the library. The MSRV is not part of the API stability
guarantee: it may be raised in a minor release, noted in the changelog, and
never in a patch release.

## Specification

The normative documents are
[wire v0](https://github.com/eliahilse/hyperfly/blob/main/spec/wire-v0.md),
[plan pooled v1](https://github.com/eliahilse/hyperfly/blob/main/spec/plan-pooled-v1.md),
[plan columnar v5](https://github.com/eliahilse/hyperfly/blob/main/spec/plan-columnar-v5.md)
and [negotiation v1](https://github.com/eliahilse/hyperfly/blob/main/spec/negotiation-v1.md),
with golden vectors in
[`spec/vectors`](https://github.com/eliahilse/hyperfly/tree/main/spec/vectors).
The vector tests run from a checkout of the repository:

```bash
cargo test --manifest-path rust/Cargo.toml
```

## License

[Apache License 2.0](https://github.com/eliahilse/hyperfly/blob/main/LICENSE)
