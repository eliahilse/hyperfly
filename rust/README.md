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
and the byte budget, even with `with_pack(true)`.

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

hyperfly-core follows semantic versioning from 1.0. Within 1.x the wire format
and the public API are stable; the minimum supported Rust version is covered by
its own policy below. Enums and option structs marked
`#[non_exhaustive]` may gain variants or fields in minor releases, so match
them with a wildcard arm and build options from `Default` or `new()`. The crate
has no `unsafe` code.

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
