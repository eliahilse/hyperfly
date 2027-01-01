import { EncodeError } from "./errors.js";
import type { IRNode } from "./ir.js";
import type { Limits } from "./limits.js";
import { admitsNull, compile, fail, Fault, isStackOverflow, layoutOf, resolver, utf8Size, within, type Field } from "./pooled-schema.js";
import { isUint8Array, numbersLengthOf } from "./typed-array.js";

/** What an encoder does with values that `JSON.stringify` would let pass. */
export interface PooledWriteOptions {
  /** Writes NaN and the infinities as null where the schema has a nullable `float64` (plan-pooled-v1 §8). Default: false. */
  nonFiniteAsNull?: boolean;
  /** Treats null as absent in an optional field that does not admit null; the null is lost (plan-pooled-v1 §8). Default: false. */
  nullAsAbsent?: boolean;
  /** What to do with a struct field the schema does not name: leave it out, or fail with `type`. Default: `ignore`. */
  unknownFields?: "ignore" | "error";
}

type Struct = Record<string, unknown>;
/** Writes one value at a depth. A union tells its variant which field is the tag. */
type Write = (value: unknown, depth: number, tag?: string) => void;

/** Free bytes every child finds: more than is ever written between two checks. */
const SLACK = 64;
/** The largest buffer that stays for the next message. A larger one is let go, so that one large message does not hold its memory for good. */
const KEPT = 4e6;

const OBJECT = "[object Object]";
const ARRAY = "array";
const BYTES = "bytes";
/** The types a `oneOf` tells apart: `BYTES`, or what `typeOf` gives (plan-pooled-v1 §4.2). Every other kind is an object. */
const TYPES: Partial<Record<IRNode["kind"], string>> = {
  bool: "boolean",
  int: "number",
  float64: "number",
  string: "string",
  enum: "string",
  bytes: BYTES,
  array: ARRAY,
};

/**
 * `typeof`, and for objects `ARRAY`, nothing for a view, or their tag. Any object can choose its tag, so an array and a
 * view are told by what they are, and no tag equals `ARRAY`. For the others the tag tells: Map, Date and boxed
 * primitives are no struct values. A proxy that is revoked or throws instead of answering has no type, so no node
 * accepts it.
 */
const typeOf = (x: unknown): string => {
  if (typeof x !== "object") return typeof x;
  try {
    return Array.isArray(x) ? ARRAY : ArrayBuffer.isView(x) ? "" : Object.prototype.toString.call(x);
  } catch {
    return "";
  }
};

/** Whether x is a number other than the finite ones. */
const isNonFinite = (x: unknown): boolean => typeof x === "number" && x - x !== 0;

/**
 * Compiles an encoder of bodies of plan-pooled-v1. The IR must be valid; nothing of it is checked here.
 * `use` gets `head` and the body in one view, which is only valid until it returns.
 */
export function pooledEncoder(
  ir: IRNode,
  limits: Limits,
  options: PooledWriteOptions,
  head: Uint8Array,
): <R>(value: unknown, use: (message: Uint8Array) => R) => R {
  const { nonFiniteAsNull = false, nullAsAbsent, unknownFields } = options;
  const resolve = resolver(ir);
  const utf8 = new TextEncoder();
  // starts with `head`, which stays there
  let b: Uint8Array;
  let view: DataView;
  let n = 0;
  // `reset` gives these their first values
  let strings: Map<unknown, number>;
  let sizes: number[];
  let text: string;
  let textSize: number;
  let items: number;
  let bytes: number;
  /** Whether every struct collects its fields before it writes one, as the order of checks in the specification asks. */
  let exact = false;
  let busy = false;
  /** No enumerable property on Object.prototype, so for-in over a plain object yields its own properties only. */
  let clean = true;

  /** Goes on in a buffer of `size` bytes that starts with `bytes`. */
  const move = (size: number, bytes: Uint8Array): void => {
    b = new Uint8Array(size);
    b.set(bytes);
    view = new DataView(b.buffer);
  };
  /** Makes room for `size` bytes and the slack behind them. */
  const room = (size: number): void => {
    if (n + size + SLACK > b.length) move((n + size + SLACK) * 2, b);
  };
  const uvarint = (x: number): void => {
    for (; x > 127; x = Math.floor(x / 128)) b[n++] = (x & 127) | 128;
    b[n++] = x;
  };
  /** A uvarint in two parts, `high * 128 + low`, for sums that a number does not hold exactly. */
  const uvarintOf = (high: number, low: number): void => {
    b[n++] = high ? low | 128 : low;
    if (high) uvarint(high);
  };
  const svarint = (x: number): void => {
    const sign = x < 0 ? 1 : 0;
    const half = sign ? -x - 1 : x;
    uvarintOf(Math.floor(half / 64), ((half & 63) << 1) | sign);
  };
  const float64: Write = (x) => {
    if (typeof x !== "number") fail("type");
    if (isNonFinite(x)) fail("float");
    // adding zero turns -0 into 0
    view.setFloat64(n, x + 0, true);
    n += 8;
  };
  const charge = (size: number): void => {
    if (size > limits.maxByteLength || (bytes += size) > limits.maxTotalBytes) fail("limit");
  };
  const string: Write = (x) => {
    const known = strings.get(x);
    if (known !== undefined) {
      charge(sizes[known]!);
      uvarint(known * 2 + 1);
    } else {
      if (typeof x !== "string") fail("type");
      const size = utf8Size(x);
      if (size < 0) fail("utf8");
      charge(size);
      strings.set(x, sizes.length);
      sizes.push(size);
      text += x;
      textSize += size;
      uvarint(x.length * 2);
    }
  };
  /** Charges a count of elements or entries, which must be `length` when that is given, and else is written. */
  const enter = (count: number, length?: number): void => {
    if (count > limits.maxItems) fail("limit");
    if (count !== (length ?? count)) fail("type");
    if ((items += count) > limits.maxTotalItems) fail("limit");
    if (length === undefined) uvarint(count);
  };
  /** The depth of a child, or zero where there may be none: that is an error once a child is reached, and not before. */
  const below = (depth: number): number => (depth < limits.maxDepth ? depth + 1 : 0);

  /** Whether for-in over an object yields its own properties only. */
  const isPlain = (x: Struct): boolean => {
    try {
      const prototype: unknown = Object.getPrototypeOf(x);
      return prototype === null || (clean && prototype === Object.prototype);
    } catch {
      return fail("type");
    }
  };

  /** A list of numbers is `numeric`: a typed array is one too, and is written like the plain array of its numbers. */
  const list = (write: Write, length?: number, numeric?: boolean): Write => (value, depth) => {
    const x = value as unknown[];
    const count = (numeric && ArrayBuffer.isView(x) ? numbersLengthOf(x) : typeOf(x) === ARRAY ? x.length : -1) as number;
    // a proxy can report anything
    if (count !== count >>> 0) fail("type");
    const child = below(depth);
    enter(count, length);
    let i = 0;
    try {
      while (write === float64 && child && i < count) {
        // Finite numbers are written here without a call for each, which takes half the time, as far as there is room.
        // The one behind them, the last one at the latest, is written like any other element, which makes room.
        const stop = Math.min(count - 1, i + (b.length - SLACK - n) / 8);
        for (; i < stop; n += 8, i++) {
          const y = x[i] as number;
          // fails with the value that was read: a getter may give another one next time
          if (!Number.isFinite(y)) float64(y, child);
          view.setFloat64(n, y + 0, true);
        }
        room(0);
        float64(x[i], child);
        i++;
      }
      for (; i < count; i++) {
        room(0);
        write(x[i], child || fail("depth"));
      }
    } catch (e) {
      within(e, `[${i}]`);
    }
  };
  /** The entries of a map or a JSON object. An undefined value is an absent one, as in a struct and in JSON. */
  const record = (write: Write): Write => (x, depth) => {
    if (typeOf(x) !== OBJECT) fail("type");
    const entries = Object.entries(x as Struct).filter((entry) => entry[1] !== undefined);
    const child = below(depth);
    enter(entries.length);
    for (const [key, value] of entries) {
      room(0);
      try {
        string(key, 0);
        write(value, child || fail("depth"));
      } catch (e) {
        within(e, `.${key}`);
      }
    }
  };
  const json: Write = (x, depth) => {
    const type = typeof x;
    if (x === null) b[n++] = 0;
    else if (type === "boolean") b[n++] = x ? 2 : 1;
    else {
      const i = type === "number" ? (Number.isSafeInteger(x) ? 3 : 4) : type === "string" ? 5 : typeOf(x) === ARRAY ? 6 : 7;
      b[n++] = i;
      jsonWrites[i - 3]!(x, depth);
    }
  };
  const jsonWrites: Write[] = [svarint as Write, float64, string, list(json), record(json)];

  const write = compile<Write>(ir, resolve, (write) => ({
    bool: () => (x) => {
      if (typeof x !== "boolean") fail("type");
      b[n++] = x ? 1 : 0;
    },
    int: ({ min, max }) => (x) => {
      if (!Number.isSafeInteger(x)) fail("type");
      const value = x as number;
      if (value < min! || value > max!) fail("range");
      if (min === undefined) svarint(value);
      else if (value - min < 2 ** 53) uvarint(value - min);
      else {
        const low = ((value % 128) - (min % 128) + 256) % 128;
        // the difference is off by at most one here, which the division makes less than half
        uvarintOf(Math.round((value - min - low) / 128), low);
      }
    },
    float64: () => float64,
    string: () => string,
    bytes: () => (x) => {
      if (!isUint8Array(x)) fail("type");
      let copy: Uint8Array;
      try {
        // reads the real bytes whatever a subclass overrides, and throws for a detached buffer
        copy = new Uint8Array(x);
      } catch {
        fail("type");
      }
      charge(copy.length);
      uvarint(copy.length);
      room(copy.length);
      b.set(copy, n);
      n += copy.length;
    },
    literal: ({ value }) => (x) => {
      if (x !== value) fail("type");
    },
    enum: ({ members }) => {
      const indexes = new Map<unknown, number>(members.map((m, i) => [m, i]));
      return (x) => uvarint(indexes.get(x) ?? fail("type"));
    },
    nullable: ({ inner }) => {
      const value = write(inner);
      const lossy = nonFiniteAsNull && resolve(inner).kind === "float64";
      return (x, depth) => {
        const present = x !== null && !(lossy && isNonFinite(x));
        b[n++] = present ? 1 : 0;
        if (present) value(x, below(depth) || fail("depth"));
      };
    },
    array: ({ element, length }) => list(write(element), length, TYPES[resolve(element).kind] === "number"),
    map: ({ value }) => record(write(value)),
    json: () => json,
    oneOf: ({ variants }) => {
      const writes = variants.map(write);
      const types = variants.map((v) => {
        const node = resolve(v);
        return node.kind === "literal" ? typeof node.value : (TYPES[node.kind] ?? OBJECT);
      });
      return (x, depth) => {
        // A Uint8Array is bytes whatever the variants are, since the class of a value is its own (plan-pooled-v1 §4.2).
        // Every other view counts as an array, and an array node that does not take it fails with the same code.
        const i = types.indexOf(isUint8Array(x) ? BYTES : ArrayBuffer.isView(x) ? ARRAY : typeOf(x));
        if (i < 0) fail("type");
        uvarint(i);
        writes[i]!(x, depth);
      };
    },
    union: ({ tag, variants }) => {
      const writes = variants.map((v) => write(v.type));
      const indexes = new Map<unknown, number>(variants.map((v, i) => [v.name, i]));
      return (x, depth) => {
        if (typeOf(x) !== OBJECT) fail("type");
        // a field like any other: own, enumerable and read once
        const name = Object.prototype.propertyIsEnumerable.call(x, tag) ? (x as Struct)[tag] : undefined;
        const i = indexes.get(name) ?? fail(name === undefined ? "required" : "type", tag);
        uvarint(i);
        writes[i]!(x, depth, tag);
      };
    },
    struct: (node) => {
      const { fields, visit, present, nulls, last } = layoutOf(node.fields, write);
      const nullAt = (present + 7) >> 3;
      const size = nullAt + ((nulls + 7) >> 3);
      const byName = new Map(fields.map((f) => [f.name, f]));
      const admits = fields.map((f) => f.null >= 0 || admitsNull(f.type, resolve));
      const lossy = fields.map((f) => nonFiniteAsNull && f.null >= 0 && resolve(f.type).kind === "float64");
      // the field seen last behind each one, the first one at -1 + 1: objects of one kind have their keys in one order
      const next: (Field<Write> | undefined)[] = [...fields, undefined];
      /** Until an object of this struct has its keys in another order than the schema. */
      let ordered = true;
      const mark = (at: number, bit: number): void => {
        if (bit >= 0) b[at + (bit >> 3)]! |= 1 << (bit & 7);
      };

      return (value, depth, tag) => {
        if (typeOf(value) !== OBJECT) fail("type");
        const x = value as Struct;
        const child = below(depth);
        const plain = isPlain(x);
        room(size);
        const at = n;
        for (let i = 0; i < size; i++) b[n++] = 0;
        // Fields are written as they are met while keys come in schema order: a wide struct with few of its fields costs
        // half as much this way. Whatever does not fit fails here, and the message is written again in the exact way.
        const values = ordered && !exact ? undefined : new Array<unknown>(fields.length);
        let regular = true;
        let missing = fields.length - present;
        let behind = 0;
        let written = 0;
        // an object may hold many more keys than the schema names, and few of the optional fields
        for (const key in x) {
          let f = next[behind];
          if (f?.name !== key) {
            f = byName.get(key);
            if (!f) {
              if (unknownFields === "error" && key !== tag && (plain || Object.hasOwn(x, key)) && x[key] !== undefined) fail("type", key);
              continue;
            }
            next[behind] = f;
          }
          if (!plain && !Object.hasOwn(x, key)) continue;
          let y = x[key];
          behind = f.index + 1;
          if (lossy[f.index] && isNonFinite(y)) y = null;
          if (y === null && !admits[f.index]) {
            if (nullAsAbsent && f.present >= 0) continue;
            regular = false;
          }
          if (y === undefined) continue;
          if (f.index < written) ordered = false;
          written = f.index;
          if (f.present < 0) missing--;
          else mark(at, f.present);
          if (y === null) mark(at + nullAt, f.null);
          if (values) values[f.index] = y;
          else if (y !== null || f.null < 0) {
            room(0);
            f.run(y, child || fail("depth"));
          }
        }
        if (!values) return missing || !regular || !ordered ? fail("type") : undefined;
        if (missing || !regular) {
          for (const f of fields) {
            if (values[f.index] === undefined && f.present < 0) fail("required", f.name);
            if (values[f.index] === null && !admits[f.index]) fail("type", f.name);
          }
        }
        let name = "";
        try {
          for (let i = 0; i <= last; i++) {
            for (const f of visit(i, present ? b[at + i]! : 0)) {
              const y = values[f.index];
              if (y === undefined || (y === null && f.null >= 0)) continue;
              name = f.name;
              room(0);
              f.run(y, child || fail("depth"));
            }
          }
        } catch (e) {
          within(e, `.${name}`);
        }
      };
    },
  }));

  /** Writes the value alone. A value can need more of the call stack than a raised maxDepth finds there. */
  const root = (value: unknown): void => {
    try {
      write(value, 0);
    } catch (e) {
      throw isStackOverflow(e) ? new Fault("depth", "") : e;
    }
  };
  /** Forgets a message: an encoder outlives its messages and must not keep the last one alive. */
  const reset = (): void => {
    // there is no buffer yet when nothing stands in front
    if (!n || b.length > KEPT) move(1024, head);
    n = head.length;
    items = bytes = textSize = 0;
    strings = new Map();
    sizes = [];
    text = "";
  };
  reset();

  return (value, use) => {
    // a getter or `use` may write another message with this encoder while its buffer is taken
    if (busy) return pooledEncoder(ir, limits, options, head)(value, use);
    busy = true;
    exact = false;
    clean = !Object.keys(Object.prototype).length;
    try {
      try {
        root(value);
      } catch (e) {
        if (!(e instanceof Fault)) throw e;
        reset();
        exact = true;
        root(value);
      }
      if (textSize) {
        room(textSize);
        utf8.encodeInto(text, b.subarray(n));
        n += textSize;
      }
      if (textSize >= 2 ** 32 || bytes > limits.maxByteAmplification * (n + 5 - head.length)) fail("limit");
      view.setUint32(n, textSize, true);
      return use(b.subarray(0, n + 4));
    } catch (e) {
      throw e instanceof Fault ? new EncodeError(e.code, `$${e.path}: ${e.code}`) : e;
    } finally {
      reset();
      busy = false;
    }
  };
}
