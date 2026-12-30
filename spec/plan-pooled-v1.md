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

- every distinct string of a body is written once, in one block at its start
  (§2), so a decoder converts text once and shares the results;
- it adds the node kinds `union`, `oneOf`, `map`, `json`, `defs` and `ref`
  (§4). They are valid only under this plan: an IR that holds one of them
  under `row` or `columnar` is invalid (`ir`).

Profiles do not apply. An artifact or compile request that combines this plan
with a profile is invalid (`ir`).

## 2. Body

```
body    pool value
pool    uvarint n         number of strings
        uvarint b         bytes in the block
        n × uvarint       length of each string, in UTF-16 code units
        b bytes           the strings one after the other, strict UTF-8
value   the root node (§3, §4)
```

Lengths count UTF-16 code units: a scalar value above U+FFFF counts as two,
any other as one. JavaScript slices the converted block by them, and an
implementation whose strings are UTF-8 needs no scan when the block holds
only ASCII, which is the case when the lengths sum to `b`.

### 2.1 String references

A string value is one `uvarint` `r`:

- `r = 0` introduces the next string of the pool, in pool order;
- `r > 0` repeats string `r − 1` (counting from zero), which MUST have been
  introduced earlier in the body.

The pool therefore lists the strings in the order the value first uses them.
An encoder MUST write `0` for a string it has not written in this body, and
the reference to the introduced entry for one that is equal, code unit by
code unit, to an earlier one. The pool of an encoder thus holds no string
twice. That is an obligation of the encoder: a decoder MUST NOT reject a pool
because two entries are equal.

### 2.2 Decoding the pool

In this order:

1. Read `n`. A count above the bytes that remain is rejected with `limit`:
   each string costs at least its length.
2. Read `b`.
3. Read the `n` lengths. A length above `maxByteLength` is rejected with
   `limit` when it is read.
4. Take `b` bytes (`truncated` when fewer remain) and convert them as strict
   UTF-8 (`utf8`).
5. The lengths MUST divide the block exactly, and no string may begin or end
   between the two code units of one scalar value. Anything else is `range`.

After the value, a string that was never introduced is rejected with
`trailing`, as are bytes that remain (wire-v0 §2).

## 3. Kinds of wire-v0

`bool`, `int`, `float64`, `bytes`, `literal`, `enum`, `nullable`, `array` and
`struct` are encoded as in wire-v0 §4. A `string` is a reference (§2.1).
No array is encoded column-wise.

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
- On encode the value MUST be a struct value (wire-v0 §4.10), else `type`. A
  missing tag is `required`; a tag that is not a string or names no variant is
  `type`. Then the variant's struct is encoded from the same value.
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
`literal` null have no class and MUST NOT be variants. No two variants may
share a class, and there MUST be at least two. An encoder takes the variant
whose class the value has; a value without one is `type`. An index at or
above the number of variants is rejected with `range`.

### 4.3 `map { value }`

String keys, one type of value: `{"kind":"map","value":{"kind":"float64"}}`.

Wire: `uvarint` number of entries, then for each entry the key as a string
reference and the value. The order of entries carries no meaning; an encoder
writes them in the order its host yields them. A key MAY be any string, the
empty string and `__proto__` included, and a decoder MUST return it as an
ordinary entry.

A repeated key is rejected with `duplicate`, on decode once the key is read
and charged and before its value, and on encode by hosts whose maps can
repeat a key. A value that is not a string-keyed record of the host is
`type`.

### 4.4 `json`

Any JSON value: `{"kind":"json"}`. One byte says what follows:

| byte | value |
|---|---|
| `0x00` | null |
| `0x01` | false |
| `0x02` | true |
| `0x03` | integer: `svarint` |
| `0x04` | other number: `float64` |
| `0x05` | string: reference |
| `0x06` | array: `uvarint` count, then values of this table |
| `0x07` | object: entries as in §4.3, with values of this table |

Any other byte is `marker`. A number whose value is an integer in the domain
of wire-v0 §3.3 MUST be written as `0x03`; a decoder rejects a `0x04` that
holds such a number, a non-finite one or negative zero with `float`, and a
`0x03` outside the domain with `range`. On encode a non-finite number is
`float`. A value of a host integer type outside the domain (a Python `int` or
a Rust `i64` of 2^60) and any value that is not in the table are `type`; a
floating-point number of that size is written as `0x04`.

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
- Every definition MUST be reachable from `root`.
- Every definition MUST be **finite**: some value of it has an end. This is
  the least set of nodes such that
  - `bool`, `int`, `float64`, `string`, `bytes`, `literal`, `enum`,
    `nullable`, `map`, `json` and arrays without a `length` are finite;
  - an array with a `length` is finite when the length is 0 or its element is;
  - a struct is finite when the type of every field that is neither
    `optional` nor `nullable` is;
  - a `union` or `oneOf` is finite when at least one variant is;
  - a `ref` is finite when its definition is.

  An IR with a definition outside that set is invalid: no body could end.

## 5. IR rules

The rules of wire-v0 §4 hold for the added kinds: closed objects, required
members, declared types of members, well-formed strings, artifact nesting.
In addition:

- `tag` MUST be a portable field name (wire-v0 §4.10).
- `variants` of a `union` MUST hold at least one entry. Their names MUST be
  non-empty, well-formed and unique. A variant's `type` MUST be a `struct` or
  a `ref` to a definition that is one, and that struct MUST NOT have a field
  whose name is the union's `tag`.
- `nullable` MUST NOT hold a `json` node, directly or through a `ref`, and a
  field MUST NOT carry the `nullable` flag over one: null would have two
  encodings. The rules of wire-v0 against `nullable(nullable)` and a nullable
  null literal look through a `ref` in the same way.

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

The limits of wire-v0 §6 apply with their defaults, with these definitions.

- **Depth.** `map` nodes, and arrays and objects inside a `json` value, count
  as enclosing nodes like structs, arrays and nullables. `union`, `oneOf`,
  `defs` and `ref` do not: they are at the depth of the node they stand for.
- **Items.** A map and an array or object inside a `json` value are arrays for
  `maxItems`, the one-bit floor and the item budget, with their number of
  entries. A `ref` has a payload when its definition has; `union`, `oneOf`,
  `map` and `json` always have.
- **Bytes.** The byte budget and `maxByteLength` measure a string by its
  length in UTF-16 code units, the unit of the wire; a unit stands for at most
  three bytes of UTF-8. Every use of a string is charged, a repeated one and a
  map key included, when its reference is resolved and before the string is
  copied. `bytes` values are charged as in wire-v0.
- Literals, enum members and tags are **not** charged under this plan. Both
  peers hold them in the schema, and the item limits bound their number.

Peers that trust each other, such as two parts of one program, will usually
raise `maxDepth` for deep trees and `maxByteAmplification` for values that
repeat long strings.

The order of checks is that of wire-v0 §6. For the added kinds, on decode:

- `map`: depth, count, then the checks of a variable-length array; then per
  entry the key (reference, charge, `duplicate`) and the value.
- `json`: depth, the leading byte, then as for the kind it selects.
- `union`, `oneOf`: depth, index, then the variant.

On encode, a `union` checks depth, the host type, the tag, and then the
variant's fields as a struct does; a `map` checks depth, the host type,
`maxItems` and the `maxTotalItems` charge, then its entries in order, then
the one-bit floor as a completion check. A string is checked for its type,
then for lone surrogates (`utf8`), then against `maxByteLength`, then charged.

## 8. Conveniences for JSON-minded hosts

Programs that move here from `JSON.stringify` often rely on two of its
habits. An encoder MAY offer them, each off by default. Neither shows on the
wire.

- A non-finite number is written as null where the schema admits null for a
  `float64`.
- A null is treated as absent for an `optional` field whose schema does not
  admit null.

## 9. Stability

Once a stable release ships pooled@1, it is frozen for hyperfly 1.x under
wire-v0 [Stability](wire-v0.md#stability), including the set of valid IR
documents of §4 and §5. Vectors: `spec/vectors/pooled.json`.
