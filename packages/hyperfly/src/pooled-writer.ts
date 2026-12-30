import { EncodeError } from "./errors.js";
import type { IRField, IRNode } from "./ir.js";
import type { Limits } from "./limits.js";
import { admitsNull, defsOf, fail, Fault, resolveRef, utf8Size, valueClass, within } from "./pooled-schema.js";
import { isStructValue } from "./struct-value.js";
import { byteLengthOf, checkEmptyBytes, copyBytes, isUint8Array } from "./typed-array.js";

/** What an encoder does with values that `JSON.stringify` would let pass. */
export interface PooledWriteOptions {
  /** Writes NaN and the infinities as null where the schema has a nullable `float64` (plan-pooled-v1 §8). Default: false. */
  nonFiniteAsNull?: boolean;
  /** Treats null as absent in an optional field that does not admit null; the null is lost (plan-pooled-v1 §8). Default: false. */
  nullAsAbsent?: boolean;
  /** What to do with a struct field the schema does not name: leave it out, or fail with `type`. Default: `ignore`. */
  unknownFields?: "ignore" | "error";
}

/** Writes one value at a depth. A union tells its variant's struct which field is the tag. */
type Write = (value: unknown, depth: number, tag?: string) => void;

/** Free bytes every child finds: more than anything written between two checks. */
const SLACK = 64;

/** Thrown when an object's keys are not in schema order; its struct takes the exact path from then on. */
const RESTART = {};

const isNonFinite = (x: unknown): boolean => typeof x === "number" && x - x !== 0;

/**
 * Compiles an encoder of bodies of plan-pooled-v1. The IR must be valid; nothing of it is checked here.
 * `use` gets `head` and the body in one view, which is only valid until it returns.
 *
 * An object is streamed while its keys come in schema order, so that absent fields cost nothing. That does not show
 * errors in the order of the specification, so a value that fails is written once more on the exact path, which does.
 */
export function pooledEncoder(
  ir: IRNode,
  limits: Limits,
  options: PooledWriteOptions,
  head: Uint8Array,
): <R>(value: unknown, use: (message: Uint8Array) => R) => R {
  const { maxDepth, maxByteLength } = limits;
  const { nonFiniteAsNull, nullAsAbsent } = options;
  const strict = options.unknownFields === "error";
  const defs = defsOf(ir);
  const refs = new Map<string, Write>();
  let b = new Uint8Array(1024);
  let view = new DataView(b.buffer);
  let n = 0;
  let strings = new Map<unknown, number>();
  let sizes: number[] = [];
  let text = "";
  let textSize = 0;
  let items = 0;
  let bytes = 0;
  let exact = false;
  let busy = false;
  /** No enumerable property on Object.prototype, so for-in over a plain object yields own properties only. */
  let clean = true;

  /** Makes room for `size` bytes and the slack behind them. */
  const room = (size: number): void => {
    if (n + size + SLACK <= b.length) return;
    const grown = new Uint8Array(Math.max(b.length * 2, n + size + SLACK));
    grown.set(b);
    b = grown;
    view = new DataView(b.buffer);
  };
  const uvarint = (x: number): void => {
    for (; x > 127; x = x > 0x7fffffff ? Math.floor(x / 128) : x >> 7) b[n++] = (x & 127) | 128;
    b[n++] = x;
  };
  const svarint = (x: number): void => {
    const sign = x < 0 ? 1 : 0;
    // half the zigzag value: twice of it would not be exact over the whole domain
    const half = sign ? -x - 1 : x;
    if (half < 64) b[n++] = (half << 1) | sign;
    else {
      b[n++] = ((half & 63) << 1) | sign | 128;
      uvarint(Math.floor(half / 64));
    }
  };
  const float64: Write = (x) => {
    if (typeof x !== "number") fail("type", "expected number");
    if (isNonFinite(x)) fail("float", "float64 must be finite");
    // adding zero turns -0 into 0
    view.setFloat64(n, x + 0, true);
    n += 8;
  };
  const charge = (size: number): void => {
    if ((bytes += size) > limits.maxTotalBytes) fail("limit", "maxTotalBytes exceeded");
  };
  const string: Write = (x) => {
    const known = strings.get(x);
    if (known !== undefined) {
      charge(sizes[known]!);
      uvarint(known * 2 + 1);
      return;
    }
    if (typeof x !== "string") fail("type", "expected string");
    const size = utf8Size(x);
    if (size < 0) fail("utf8", "lone surrogate");
    if (size > maxByteLength) fail("limit", "maxByteLength exceeded");
    charge(size);
    strings.set(x, sizes.length);
    sizes.push(size);
    text += x;
    textSize += size;
    uvarint(x.length * 2);
  };
  const deeper = (depth: number): number => (depth < maxDepth ? depth + 1 : fail("depth", `deeper than ${maxDepth}`));
  const checkItems = (count: number): void => {
    if (count > limits.maxItems) fail("limit", `${count} items exceed maxItems`);
  };
  const chargeItems = (count: number): void => {
    if ((items += count) > limits.maxTotalItems) fail("limit", "maxTotalItems exceeded");
  };
  const isPlain = (x: unknown): x is Record<string, unknown> => {
    if (typeof x !== "object" || x === null) return false;
    const prototype: unknown = Object.getPrototypeOf(x);
    return prototype === null || (prototype === Object.prototype && clean);
  };

  const list = (x: unknown, depth: number, write: Write, length?: number): void => {
    if (!Array.isArray(x)) fail("type", "expected array");
    const count = x.length;
    checkItems(count);
    if (length !== undefined && count !== length) fail("type", `expected ${length} elements, got ${count}`);
    chargeItems(count);
    if (length === undefined) uvarint(count);
    let i = 0;
    try {
      for (; i < count; i++) {
        room(0);
        write(x[i], deeper(depth));
      }
    } catch (e) {
      within(e, `[${i}]`);
    }
  };
  /** The entries of a map or a JSON object. An undefined value is absent, as in a struct and in JSON. */
  const record = (x: unknown, depth: number, write: Write): void => {
    if (!isStructValue(x)) fail("type", "expected an object with string keys");
    const entries = Object.entries(x).filter((entry) => entry[1] !== undefined);
    checkItems(entries.length);
    chargeItems(entries.length);
    uvarint(entries.length);
    for (const [key, value] of entries) {
      room(0);
      try {
        string(key, 0);
        write(value, deeper(depth));
      } catch (e) {
        within(e, `.${key}`);
      }
    }
  };
  const json: Write = (x, depth) => {
    if (x === null) b[n++] = 0;
    else if (typeof x === "boolean") b[n++] = x ? 2 : 1;
    else if (Number.isSafeInteger(x)) {
      b[n++] = 3;
      svarint(x as number);
    } else if (typeof x === "number") {
      b[n++] = 4;
      float64(x, 0);
    } else if (typeof x === "string") {
      b[n++] = 5;
      string(x, 0);
    } else if (Array.isArray(x)) {
      b[n++] = 6;
      list(x, depth, json);
    } else {
      b[n++] = 7;
      record(x, depth, json);
    }
  };

  const struct = (fields: readonly IRField[]): Write => {
    const names = fields.map((f) => f.name);
    const writes = fields.map((f) => compile(f.type));
    const indexes = new Map(names.map((name, i) => [name, i]));
    const nulls = fields.map((f) => admitsNull(f.type, defs));
    const floats = fields.map((f) => f.nullable && resolveRef(f.type, defs).kind === "float64");
    // the bits of both bitmaps, counted from the start of the first one; -1 for a field without the flag
    let bits = 0;
    const flags = (flag: "optional" | "nullable"): [number[], number[]] => {
      bits = (bits + 7) & ~7;
      const at = fields.map((f) => (f[flag] ? bits++ : -1));
      return [at.map((bit) => bit >> 3), at.map((bit) => (bit < 0 ? 0 : 1 << (bit & 7)))];
    };
    const [presentAt, presentMask] = flags("optional");
    const [nullAt, nullMask] = flags("nullable");
    const size = (bits + 7) >> 3;
    const required = fields.filter((f) => !f.optional).length;
    // the key seen last behind each field, and its index: objects of one kind have their keys in one order
    const nextKey = [...names, ""];
    const nextIndex = names.map((_, i) => i);
    let unordered = false;

    /** What a field holds once the conveniences and its null rule apply: undefined when absent, null for its null bit. */
    const settle = (i: number, y: unknown): unknown => {
      if (y !== null) return nonFiniteAsNull && floats[i] && isNonFinite(y) ? null : y;
      if (nullMask[i] || nulls[i]) return y;
      return nullAsAbsent && presentMask[i] ? undefined : fail("type", "null for a field without null", `.${names[i]}`);
    };
    const unknown = (x: Record<string, unknown>, key: string, tag: string | undefined): void => {
      if (key !== tag && x[key] !== undefined) fail("type", "field is not in the schema", `.${key}`);
    };

    return (x, depth, tag) => {
      const plain = isPlain(x);
      if (!isStructValue(x)) fail("type", "expected object");
      if (exact || unordered) {
        const values = new Array<unknown>(names.length);
        for (const key in x) {
          if (!plain && !Object.hasOwn(x, key)) continue;
          const i = indexes.get(key);
          if (i !== undefined) values[i] = x[key];
          else if (strict) unknown(x, key, tag);
        }
        room(size);
        const at = n;
        n += size;
        b.fill(0, at, n);
        for (let i = 0; i < names.length; i++) {
          const y = (values[i] = settle(i, values[i]));
          if (y !== undefined) b[at + presentAt[i]!]! |= presentMask[i]!;
          else if (!presentMask[i]) fail("required", "required field missing", `.${names[i]}`);
          if (y === null) b[at + nullAt[i]!]! |= nullMask[i]!;
        }
        for (let i = 0; i < names.length; i++) {
          const y = values[i];
          if (y === undefined || (y === null && nullMask[i])) continue;
          room(0);
          try {
            writes[i]!(y, deeper(depth));
          } catch (e) {
            within(e, `.${names[i]}`);
          }
        }
        return;
      }
      room(size);
      const at = n;
      for (let i = 0; i < size; i++) b[n++] = 0;
      let last = -1;
      let missing = required;
      for (const key in x) {
        let i = last + 1;
        if (nextKey[i] === key) i = nextIndex[i]!;
        else {
          const found = indexes.get(key);
          if (found === undefined) {
            if (strict && (plain || Object.hasOwn(x, key))) unknown(x, key, tag);
            continue;
          }
          nextKey[i] = key;
          nextIndex[i] = i = found;
        }
        if (!plain && !Object.hasOwn(x, key)) continue;
        let y = x[key];
        if (y === null || nonFiniteAsNull) y = settle(i, y);
        if (y === undefined) continue;
        if (i < last) {
          unordered = true;
          throw RESTART;
        }
        last = i;
        const mask = presentMask[i]!;
        if (mask) b[at + presentAt[i]!]! |= mask;
        else missing--;
        if (y === null && nullMask[i]) b[at + nullAt[i]!]! |= nullMask[i]!;
        else {
          room(0);
          writes[i]!(y, deeper(depth));
        }
      }
      if (missing) fail("required", "required field missing");
    };
  };

  const compile = (node: IRNode): Write => {
    switch (node.kind) {
      case "float64": return float64;
      case "string": return string;
      case "json": return json;
      case "defs": return compile(node.root);
      case "struct": return struct(node.fields);
      case "bool": return (x) => {
        if (typeof x !== "boolean") fail("type", "expected boolean");
        b[n++] = x ? 1 : 0;
      };
      case "literal": return (x) => {
        if (x !== node.value) fail("type", `expected ${JSON.stringify(node.value)}`);
      };
      case "int": {
        const { min, max } = node;
        return (x) => {
          if (!Number.isSafeInteger(x)) fail("type", "expected a safe integer");
          const value = x as number;
          if (value < min! || value > max!) fail("range", `${value} out of range`);
          if (min === undefined) svarint(value);
          else if (value - min <= Number.MAX_SAFE_INTEGER) uvarint(value - min);
          else {
            const offset = BigInt(value) - BigInt(min);
            b[n++] = Number(offset & 127n) | 128;
            uvarint(Number(offset >> 7n));
          }
        };
      }
      case "enum": {
        const members = new Map<unknown, number>(node.members.map((m, i) => [m, i]));
        return (x) => uvarint(members.get(x) ?? fail("type", "expected an enum member"));
      }
      case "bytes": return (x) => {
        if (!isUint8Array(x)) fail("type", "expected Uint8Array");
        const size = byteLengthOf(x);
        try {
          if (size === 0) checkEmptyBytes(x);
        } catch {
          fail("type", "bytes buffer is detached or out of bounds");
        }
        if (size > maxByteLength) fail("limit", "maxByteLength exceeded");
        charge(size);
        uvarint(size);
        room(size);
        copyBytes(b, x, n);
        n += size;
      };
      case "nullable": {
        const inner = compile(node.inner);
        const float = nonFiniteAsNull && resolveRef(node.inner, defs).kind === "float64";
        return (x, depth) => {
          if (x === null || (float && isNonFinite(x))) b[n++] = 0;
          else {
            b[n++] = 1;
            inner(x, deeper(depth));
          }
        };
      }
      case "array": {
        const element = compile(node.element);
        return (x, depth) => list(x, depth, element, node.length);
      }
      case "map": {
        const value = compile(node.value);
        return (x, depth) => record(x, depth, value);
      }
      case "oneOf": {
        const variants = node.variants.map(compile);
        const classes = node.variants.map((v) => valueClass(v, defs));
        return (x, depth) => {
          const type = typeof x !== "object" ? typeof x : Array.isArray(x) ? "array" : isUint8Array(x) ? "bytes" : x && "object";
          const i = classes.indexOf(type as string);
          if (i < 0) fail("type", "no variant for this type of value");
          uvarint(i);
          variants[i]!(x, depth);
        };
      }
      case "union": {
        const { tag } = node;
        const indexes = new Map<unknown, number>(node.variants.map((v, i) => [v.name, i]));
        const variants = node.variants.map((v) => compile(v.type));
        return (x, depth) => {
          if (!isStructValue(x)) fail("type", "expected object");
          const name = Object.hasOwn(x, tag) ? x[tag] : undefined;
          if (name === undefined) fail("required", "missing tag", `.${tag}`);
          const i = indexes.get(name) ?? fail("type", "names no variant", `.${tag}`);
          uvarint(i);
          variants[i]!(x, depth, tag);
        };
      }
      case "ref": {
        const { name } = node;
        let write = refs.get(name);
        if (!write) {
          // uses inside the definition itself go through the finished encoder
          refs.set(name, (x, depth, tag) => write!(x, depth, tag));
          write = compile(defs.get(name)!);
          refs.set(name, write);
        }
        return write;
      }
    }
  };
  const root = compile(ir);

  /** Starts a message over, and lets go of the strings of the last one. */
  const reset = (): void => {
    n = head.length;
    strings = new Map();
    sizes = [];
    text = "";
    textSize = items = bytes = 0;
  };

  return (value, use) => {
    // a getter or `use` may write another message with this encoder while its buffer is taken
    if (busy) return pooledEncoder(ir, limits, options, head)(value, use);
    busy = true;
    exact = false;
    clean = Object.keys(Object.prototype).length === 0;
    b.set(head);
    try {
      for (;;) {
        try {
          reset();
          room(0);
          root(value, 0);
          break;
        } catch (e) {
          if (e !== RESTART && (exact || !(e instanceof Fault))) throw e;
          exact = e !== RESTART;
        }
      }
      room(textSize);
      n += new TextEncoder().encodeInto(text, b.subarray(n)).written;
      if (textSize > 0xffffffff || bytes > limits.maxByteAmplification * (n - head.length + 5)) fail("limit", "byte budget exceeded");
      view.setUint32(n, textSize, true);
      return use(b.subarray(0, n + 4));
    } catch (e) {
      if (e instanceof Fault) throw new EncodeError(e.code, `$${e.path}: ${e.message}`);
      throw e;
    } finally {
      reset();
      busy = false;
    }
  };
}
