# @hyperfly/rust

## 1.3.0-alpha.0

### Minor Changes

- aa4a5b8: The feature `json` reads and writes JSON text straight from Rust types, without serde. `#[derive(ReadJson, WriteJson)]` takes the `#[serde(...)]` attributes a type has, `json::from_str` and `json::to_string` give what `serde_json` gives for it, and an error names the path, the line and the column.

## 1.2.3

### Patch Changes

- 34b4c8f: The format of messages may now change in a minor release, and a message of another format is refused with `fingerprint`. `STABILITY.md` lists which releases understand each other.

## 1.2.2

### Patch Changes

- 4fe6d42: Writing with `TypedCodec` and reading with `typed::from_value` now take time in proportion to the value, whatever strings it holds and however many untagged enums try a second variant. Some values took minutes before.
- 4fe6d42: Reading and writing with `TypedCodec` is faster, and several times as fast for long lists of numbers and for text that is not ASCII. WebAssembly builds that turn `simd128` on gain most with such text.

## 1.2.1

### Patch Changes

- f9a2d3e: Fix `typed::from_value` never returning for some values, when an untagged enum tries one variant after another in a document with nine or more strings. Messages are not affected.

## 1.2.0

### Minor Changes

- faea404: `typed::from_value`, `typed::to_value`, their `_with_depth` forms and `ErrorCode::Unknown` are stable: they keep their names and meaning in every 1.x release.
- 45888e7: Tell a newer sender from a wrong value: `typed::from_value` gives `ErrorCode::Unknown` for a field or a variant name that the type does not have, and lists the names it has.
- 973f346: Use `hyperfly_core::Value` in the fields of `Typed` and `Encode` types for free JSON, without the `serde_json` feature. Messages and schemas are the same as with `serde_json::Value`.
- 973f346: Turn a `hyperfly_core::Value` or a `serde_json::Value` into your own types with `typed::from_value`, and back with `typed::to_value`, using the serde attributes they already have. Errors name the place, such as `$.blocks[3].width`, and neither serde nor the schema is needed.

### Patch Changes

- 973f346: Fix null values that arrived as the default in `Typed` fields with `#[serde(default)]` when a type of your own is called `Option`. One called `PhantomData` in a transparent struct is now a build error, no longer left out.

## 1.2.0-alpha.1

### Minor Changes

- 45888e7: Tell a newer sender from a wrong value: `typed::from_value` gives `ErrorCode::Unknown` for a field or a variant name that the type does not have, and lists the names it has.

## 1.2.0-alpha.0

### Minor Changes

- 973f346: Use `hyperfly_core::Value` in the fields of `Typed` and `Encode` types for free JSON, without the `serde_json` feature. Messages and schemas are the same as with `serde_json::Value`.
- 973f346: Turn a `hyperfly_core::Value` or a `serde_json::Value` into your own types with `typed::from_value`, and back with `typed::to_value`, using the serde attributes they already have. Errors name the place, such as `$.blocks[3].width`, and neither serde nor the schema is needed.

### Patch Changes

- 973f346: Fix null values that arrived as the default in `Typed` fields with `#[serde(default)]` when a type of your own is called `Option`. One called `PhantomData` in a transparent struct is now a build error, no longer left out.

## 1.1.1

### Patch Changes

- 057c682: Fix null values that arrived as the default in `Typed` fields with `#[serde(default)]` whose type wraps an `Option` and has another `Default`. Where `skip_serializing_if` leaves the schema no null, encoding one is now an error.
- 8a4e15a: Programs that build the schemas of many `Typed` types get smaller: 54 types of a document engine take 32 KB instead of 89 KB in WebAssembly. Schemas and fingerprints stay the same.

## 1.1.0

### Minor Changes

- 6cc56cc: The `pooled` plan is stable. Its schemas, bytes and fingerprints stay the same in every 1.x release.
- 371e0f1: Derive `Typed` for enums with `tag` and `content`, and use sets, tuples of one type, `Arc`, `Rc`, `Cow<'static, _>` and boxed slices in fields.
- 3b8282d: Use `IndexMap` in typed structs with `indexmap`, a feature of its own, and implement the documented `Key` trait for map keys of your own types. `#[hyperfly(name = "...")]` keeps a fingerprint when a Rust type is renamed or has a borrowed twin.
- 1b927b3: Say with `#[hyperfly(required)]` that an `Option` is always sent and may be null, and with `#[hyperfly(keep_null)]` that an `Option<Option<T>>` tells null from a missing field.
- 178eda9: Use `Plan::Pooled` to share repeated strings and encode recursive data, tagged unions, maps and JSON. Disable the default `deflate` feature to build without packed column support.
- c28373a: Send an enum whose serde JSON has to stay `{"text": ...}` with `#[hyperfly(tag = "type", content = "value")]`. Peers read a tagged union, and stored JSON does not change.
- 3b8282d: Derive `Encode` for types that are only written. They may borrow what they hold, such as `&str` and slices, and add no code that reads.
- 3bdbe82: Derive `Typed` to read and write your own structs and enums with `TypedCodec`, using the serde attributes they already have. Needs the new `derive` feature; `serde_json` adds support for JSON values and numbers.

## 1.1.0-alpha.2

### Minor Changes

- c28373a: Send an enum whose serde JSON has to stay `{"text": ...}` with `#[hyperfly(tag = "type", content = "value")]`. Peers read a tagged union, and stored JSON does not change.

## 1.1.0-alpha.1

### Minor Changes

- 371e0f1: Derive `Typed` for enums with `tag` and `content`, and use sets, tuples of one type, `Arc`, `Rc`, `Cow<'static, _>` and boxed slices in fields.
- 3b8282d: Use `IndexMap` in typed structs with `indexmap`, a feature of its own, and implement the documented `Key` trait for map keys of your own types. `#[hyperfly(name = "...")]` keeps a fingerprint when a Rust type is renamed or has a borrowed twin.
- 1b927b3: Say with `#[hyperfly(required)]` that an `Option` is always sent and may be null, and with `#[hyperfly(keep_null)]` that an `Option<Option<T>>` tells null from a missing field.
- 3b8282d: Derive `Encode` for types that are only written. They may borrow what they hold, such as `&str` and slices, and add no code that reads.

## 1.1.0-alpha.0

### Minor Changes

- 178eda9: Use `Plan::Pooled` to share repeated strings and encode recursive data, tagged unions, maps and JSON. Disable the default `deflate` feature to build without packed column support.
- 3bdbe82: Derive `Typed` to read and write your own structs and enums with `TypedCodec`, using the serde attributes they already have. Needs the new `derive` feature; `serde_json` adds support for JSON values and numbers.

## 1.0.0

### Major Changes

- f2e9f68: `Codec::compile` takes a `CompileOptions` value, errors are read through `Error::code()` and `Error::message()`, and option structs and enums are `#[non_exhaustive]` so 1.x can extend them without breaking callers.
- 6880138: First stable release of `hyperfly-core`, the Rust codec for row and columnar encoding with optional trained profiles. The public API and wire format stay compatible throughout 1.x per [STABILITY.md](https://github.com/eliahilse/hyperfly/blob/main/STABILITY.md).

### Minor Changes

- e4c7200: Integer fields and integer literals accept an integral `Value::Float` such as `1.0`, matching the TypeScript package.

### Patch Changes

- e2d0e87: When a columnar array has several invalid values, encoding now reports the first one in value order, matching the TypeScript and Python packages.
- 609a58a: Decoding grammar-coded string columns allocates less per value and runs faster.
- 9737c8f: Compiling an IR whose artifact nests deeper than 512 levels fails with `ir` instead of risking a stack overflow, as the wire format requires.

## 0.1.1-alpha.0

### Patch Changes

- 7e38b7c: Decoding a packed string column no longer allocates its declared size up front, so a few hostile bytes cannot force a 256 MiB allocation.
- ac04361: A per-body byte budget bounds the decoded bytes of strings and bytes values, including reconstructed values. The new limits are `max_total_bytes` and `max_byte_amplification`.
- ec9ba10: Decoding a columnar body keeps each string and enum column in one buffer until every column has decoded, so a body that fails partway through needs about half the memory it did. The encoder now refuses arrays its decoder would reject under the one-bit floor.
- c1a2b90: The `hyperfly-core` crate now ships crates.io metadata, a README with a runnable example as its crate docs, and declares Rust 1.82 as its minimum supported version.
- fbcfb1c: Decoding now charges every array against a per-body item budget, so a small hostile body is rejected in bounded time. The new `max_total_items` limit caps that budget, and the default `max_amplification` is now 32.
- 50b1b09: A literal `0` now accepts a float `0.0` or `-0.0` value on encode, matching the TypeScript and Python packages.
- 134d23f: Everything needed to build, compile and run a codec is imported from the crate root and documented there. A compiled codec's identity is read through `Codec::artifact()` and `Codec::fingerprint()`.
