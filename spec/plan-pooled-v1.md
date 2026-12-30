# Hyperfly plan `pooled` — v1

Status: prerelease. The bytes may change until the first stable release that
ships them; from then on [Stability](#9-stability) applies. Extends
`spec/wire-v0.md`; everything there (envelope, varints, bitmaps, scalar
encodings, canonical serialization, limits, errors) applies unless this
document says otherwise. The artifact is
`{"wire":1,"plan":{"layout":"pooled","version":1},"ir":…}`.

## 1. Scope

The plan is for nested application data: documents, trees, messages between
two parts of one program. It differs from `row` in two ways:

- every distinct string of a body is written once, in one block at its end
  (§2), so a decoder converts text once and shares the results;
- it adds the node kinds `union`, `oneOf`, `map`, `json`, `defs` and `ref`
  (§4). They are valid only under this plan: an IR that holds one of them
  under `row` or `columnar` is invalid (`ir`).

Profiles do not apply. An artifact or compile request that combines this plan
with a profile is invalid (`ir`).

## 2. Body

```
body    value             the root node (§3, §4)
        block             the text of the strings, strict UTF-8
        u32le b           bytes in the block
```

The block follows the value, so an encoder writes one buffer from front to
back. A block of 2^32 bytes or more is refused with `limit` on encode, once the
whole value is written and before the byte budget is checked.

### 2.1 Strings

A string value is one `uvarint` `r`:

- `r = 2n` introduces a string: the next `n` UTF-16 code units of the block.
  A scalar value above U+FFFF counts as two units, any other as one.
- `r = 2i + 1` repeats the string that was introduced as number `i`, counting
  from zero.

The block is thus the introduced strings one after the other, in the order the
value first uses them. Lengths are in UTF-16 code units because JavaScript
slices the converted block by them. In a block of ASCII bytes only, and only
there, they are byte lengths too.

An encoder MUST introduce a string the body has not used yet and MUST repeat
one that is equal, code unit by code unit, to an introduced one. That is an
obligation of the encoder: a decoder MUST NOT reject a body because two
introduced strings are equal.

A decoder rejects with `range` an introduction that runs past the end of the
block or ends between the two units of one scalar value, and a repetition of a
number that has not been introduced.

### 2.2 Decoding

In this order:

1. Read `b` from the last four bytes. A body shorter than four bytes, or than
   `b + 4`, is `truncated`.
2. Convert the block as strict UTF-8 (`utf8`). It is not charged against the
   byte budget; its strings are, when they are used (§7).
3. Decode the value from the bytes before the block. They are the remaining
   bytes of every check: a value that needs more of them is `truncated`.
4. Bytes left between the value and the block, and text of the block that no
   string introduced, are `trailing`.

Counts, lengths and indexes take the full unsigned 56-bit domain of wire-v0
§3.1; the safe-integer domain of §3.3 does not apply to them. They are compared
exactly, before any conversion to a narrower host integer, so a count of 2^53
is `limit` and not `range`.

## 3. Kinds of wire-v0

`bool`, `int`, `float64`, `bytes`, `literal`, `enum`, `nullable`, `array` and
`struct` are encoded as in wire-v0 §4. A `string` is encoded as in §2.1. No
array is encoded column-wise.

A node **admits null** when it is a `nullable`, a `json` or a `literal` null,
or a `ref` to a definition that does. That is the test for a null in a struct
field without a true `nullable` flag; the flag alone gives a field its bit in
the null bitmap.

## 4. Added kinds

### 4.1 `union { tag, variants }`

One of several structs, told apart by a string field:

```
{"kind":"union","tag":"kind","variants":[
  {"name":"text","type":{"kind":"struct","fields":[…]}},
  {"name":"pageBreak","type":{"kind":"struct","fields":[]}}]}
```

Wire: `uvarint` index of the variant in declared order, then the variant's
struct. The tag is not repeated: a decoded value holds the field `tag` with
the variant's `name`, before the struct's fields.

- An index at or above the number of variants is rejected with `range`.
- On encode the value MUST be a struct value (wire-v0 §4.10), else `type`. The
  tag is read once, by the rules for a struct's fields: when it is absent the
  error is `required`, when it is not a string or names no variant `type`.
  Then the variant's struct is encoded from the same value.
- A variant without data is an empty struct and costs its index.

### 4.2 `oneOf { variants }`

One of several types told apart by the host type of the value alone, for
example an id that is a number or a string:

```
{"kind":"oneOf","variants":[{"kind":"float64"},{"kind":"string"}]}
```

Wire: `uvarint` index, then the value. Every variant has a class:

| class | kinds |
|---|---|
| boolean | `bool`, `literal` true or false |
| number | `int`, `float64`, integer `literal` |
| string | `string`, `enum`, string `literal` |
| bytes | `bytes` |
| array | `array` |
| object | `struct`, `union`, `map` |

A `ref` has the class of its definition. `nullable`, `oneOf`, `json` and
`literal` null have no class and MUST NOT be variants, directly or through a
`ref`. No two variants may share a class, a string and a bytes variant MUST
NOT appear together (in a JSON body both are strings, negotiation-v1 §2), and
there MUST be at least two variants.

The classes of host values are disjoint: a value the host's `bytes` node
accepts is bytes, one its `array` node accepts is an array, and an object is
what a struct accepts. An encoder takes the one variant whose class the value
has and reports that variant's errors; it never tries another. A value without
a variant is `type`. An index at or above the number of variants is rejected
with `range`.

### 4.3 `map { value }`

String keys, one type of value: `{"kind":"map","value":{"kind":"float64"}}`.

Wire: `uvarint` number of entries, then for each entry the key, encoded as a
string, and the value. The order of entries carries no meaning. An encoder
writes them in the order its host yields them, so the bytes of one map can
differ between hosts. A key MAY be any string, the
empty string and `__proto__` included, and a decoder MUST return it as an
ordinary entry.

A key that equals an earlier one of the same map is rejected with
`duplicate`, on decode and, by hosts whose maps can repeat a key, on encode. A
value that is not a record of the host is `type`, and so is a key that is not
a string, when it is reached.

### 4.4 `json`

Any JSON value: `{"kind":"json"}`. One byte says what follows:

| byte | value |
|---|---|
| `0x00` | null |
| `0x01` | false |
| `0x02` | true |
| `0x03` | integer: `svarint` |
| `0x04` | other number: `float64` |
| `0x05` | string (§2.1) |
| `0x06` | array: `uvarint` count, then values of this table |
| `0x07` | object: entries as in §4.3, with values of this table |

Any other byte is `marker`. A number whose value is an integer in the domain
of wire-v0 §3.3 MUST be written as `0x03`; a decoder rejects a `0x04` that
holds such a number, a non-finite one or negative zero with `float`, and a
`0x03` outside the domain with `range`. On encode a non-finite number is
`float`. A value of a host integer type outside the domain (a Python `int` or
a Rust `i64` of 2^60) and any value that is not in the table are `type`; a
floating-point number of that size is written as `0x04`. A decoder returns
`0x04` as a floating-point number. In a JSON body (negotiation-v1 §2) a number
in a `json` value is read as binary64.

### 4.5 `defs { defs, root }` and `ref { name }`

Named nodes, for types that contain themselves:

```
{"kind":"defs","defs":[{"name":"block","type":{…}}],"root":{"kind":"ref","name":"block"}}
```

Neither kind has bytes: `defs` is encoded as its `root`, a `ref` as the
definition it names.

- `defs` MUST be the root of the IR and nowhere else, with at least one
  definition.
- A definition's name is a non-empty, well-formed string, unique in the list.
  Its type MUST NOT be a `ref`.
- A `ref` MUST name a definition of the list.
- Every definition MUST be reachable from `root`: following every node-valued
  member, whatever lengths and flags stand beside it, and every `ref`.
- Every definition MUST be **finite**: it has a value of its own that ends,
  leaving limits aside. This is the least set of nodes such that
  - `bool`, `int`, `float64`, `string`, `bytes`, `literal`, `enum`,
    `nullable`, `map`, `json` and arrays without a `length` are finite;
  - an array with a `length` is finite when the length is 0 or its element is;
  - a struct is finite when the type of every field without a true
    `optional` or `nullable` flag is;
  - a `union` or `oneOf` is finite when at least one variant is;
  - a `ref` is finite when its definition is.

  An IR with a definition outside that set is invalid.

## 5. IR rules

The rules of wire-v0 §4 hold for the added kinds: closed objects, required
members, declared types of members, well-formed strings, artifact nesting.
In addition:

- `variants` and `defs` are arrays. An entry of a `union`'s `variants` or of
  `defs` holds exactly `name` and `type`, both required.
- Artifact nesting (wire-v0 §4.10) is measured on the text, so a `ref` is not
  followed. A child node nests deeper than its parent by 1 in a `map` and as
  `root` of `defs`, by 2 as a variant of a `oneOf`, and by 3 as the type of a
  `union` variant or a definition.
- The element of an `array` MUST have a payload: some value of it, at least
  one byte. Without one are a `literal`; a struct whose fields all have
  neither flag true and a type without payload; an `array` of `length` 0; and a
  `ref` to a definition without one. An array of constants says nothing but
  its length and is invalid here.
- `tag` MUST be a portable field name (wire-v0 §4.10).
- `variants` of a `union` MUST hold at least one entry. Their names MUST be
  non-empty, well-formed and unique. A variant's `type` MUST be a `struct` or
  a `ref` to a definition that is one, and that struct MUST NOT have a field
  whose name is the union's `tag`.
- `nullable` MUST NOT hold a node that admits null (§3), and a field whose
  type admits null MUST NOT have a true `nullable` flag: null would have two
  encodings.

## 6. Canonical serialization

Key orders, with the rules of wire-v0 §5:

```
union     {"kind":"union","tag":S,"variants":[{"name":S,"type":<node>},…]}
oneOf     {"kind":"oneOf","variants":[<node>,…]}
map       {"kind":"map","value":<node>}
json      {"kind":"json"}
defs      {"kind":"defs","defs":[{"name":S,"type":<node>},…],"root":<node>}
ref       {"kind":"ref","name":S}
```

Declared order of variants and definitions is canonical.

## 7. Limits

`maxDepth`, `maxItems`, `maxByteLength`, `maxTotalItems`, `maxTotalBytes` and
`maxByteAmplification` apply with the defaults of wire-v0 §6 and these
definitions. `maxAmplification` has no use under this plan.

- **Depth.** `map` nodes, and arrays and objects inside a `json` value, count
  as enclosing nodes like structs, arrays and nullables. `union`, `oneOf`,
  `defs` and `ref` do not: they are at the depth of the node they stand for.
  A map key has no depth of its own; the entry's value is one deeper than the
  map.
- **Items.** A map, and an array or object inside a `json` value, count as
  arrays with their number of entries. Every element and entry costs at least
  one byte (§5), so the **one-byte floor** replaces both bounds of wire-v0 §6
  on a single count: a count above the remaining bytes is rejected with
  `limit`. The item budget is `maxTotalItems`. An encoder meets the floor by
  itself, so it has no completion check for an array.
- **Bytes.** Strings and `bytes` values are measured and charged in bytes,
  strings in UTF-8, as in wire-v0. Every use of a string is charged, a
  repeated one and a map key included. The budget is
  `min(maxTotalBytes, maxByteAmplification × (body length + 1))`.
- Literals, enum members and tags are **not** charged under this plan: they
  are constants both peers chose with the schema, and each occurrence hangs on
  at least one byte of its array. A decoder SHOULD share them instead of
  copying.

Peers that trust each other, such as two parts of one program, will usually
raise `maxDepth` for deep trees and `maxByteAmplification` for values that
repeat long strings.

The order of checks is that of wire-v0 §6, with these additions.

On decode:

- a string: `r`, the checks of §2.1, then for an introduced one
  `maxByteLength`, then the charge;
- an array, a map, and an array or object of a `json` value: depth, the count
  when there is one, `maxItems`, the one-byte floor, the item budget;
- a map entry: the key as a string, `duplicate`, the value;
- a `json` value: depth, the leading byte, then what it selects;
- `union` and `oneOf`: depth, the index, the variant.

On encode:

- a string: host type, lone surrogates (`utf8`), `maxByteLength`, the charge;
- a map and a `json` object: depth, host type, `maxItems`, the charge against
  `maxTotalItems`, then entry by entry the key as a string, `duplicate`, the
  value;
- a `union`: depth, host type, the tag, then the variant's fields as for a
  struct;
- after the whole value, the byte budget against the final body length.

Transparent nodes may follow one another without a limit check between them;
an implementation that recurses MUST allow for that in the stack it documents.

## 8. Conveniences for JSON-minded hosts

Programs that move here from `JSON.stringify` often rely on two of its
habits. An encoder MAY offer them, each off by default. Neither shows on the
wire.

- A non-finite number is written as null where the node is a `nullable` whose
  inner node, looking through a `ref`, is a `float64`, or a field of such a
  type with a true `nullable` flag. The number's own node or field decides:
  a `oneOf` variant or a number in a `json` value does not qualify, a field
  inside a variant's struct does by itself.
- A null is treated as absent in a field with a true `optional` flag that
  neither admits null (§3) nor has a true `nullable` flag. This loses the null.
  It applies to nulls of the host value, not to numbers the first rule turned
  into null.

Both take effect before the presence and null checks of the struct.

## 9. Stability

Once a stable release ships pooled@1, it is frozen for hyperfly 1.x under
wire-v0 [Stability](wire-v0.md#stability), including the set of valid IR
documents of §4 and §5: a further node kind or member is a new version of this
plan. Vectors: `spec/vectors/pooled.json`.
