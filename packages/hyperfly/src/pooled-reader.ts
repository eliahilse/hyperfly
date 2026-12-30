import { DecodeError } from "./errors.js";
import type { IRNode } from "./ir.js";
import type { Limits } from "./limits.js";
import { defsOf, fail, Fault, utf8Size, within } from "./pooled-schema.js";

/** Reads one value at a depth. A union hands its variant's struct the object that already holds the tag. */
type Read = (depth: number, out?: Record<string, unknown>) => unknown;

const utf8 = /* @__PURE__ */ new TextDecoder("utf-8", { fatal: true, ignoreBOM: true });

/**
 * Compiles a decoder of bodies of plan-pooled-v1. The IR must be valid; nothing of it is checked here.
 * `body` must be a plain Uint8Array.
 */
export function pooledDecoder(ir: IRNode, limits: Limits): (body: Uint8Array) => unknown {
  const { maxDepth } = limits;
  const defs = defsOf(ir);
  const refs = new Map<string, Read>();
  // the bytes of the value alone, so that a read past them gives undefined
  let b: Uint8Array;
  let view: DataView;
  let p = 0;
  let end = 0;
  // the converted block, how much of it is introduced, and whether units and bytes differ
  let text = "";
  let used = 0;
  let wide = false;
  let strings: string[] = [];
  let sizes: number[] = [];
  let items = 0;
  let budget = 0;

  /** The value of the groups after a first byte that continues: below 2^49, so exact. */
  const rest = (): number => {
    let x = 0;
    for (let scale = 1, i = 1; i < 8; i++, scale *= 128) {
      const c = b[p++];
      if (c === undefined) fail("truncated", "unexpected end of input");
      x += (c & 127) * scale;
      if (c < 128) return c === 0 ? fail("varint", "overlong uvarint") : x;
    }
    return fail("varint", "uvarint longer than 8 bytes");
  };
  /** Counts, lengths and indexes. Above 2^53 the result is rounded, which no comparison with a limit can notice. */
  const uvarint = (): number => {
    const c = b[p++]!;
    return c < 128 ? c : rest() * 128 + (c & 127);
  };
  const svarint = (): number => {
    const c = b[p++]!;
    // half the zigzag value, so that every integer of the domain stays exact
    const half = ((c & 127) >> 1) + (c < 128 ? 0 : rest() * 64);
    const x = c & 1 ? -half - 1 : half;
    return Number.isSafeInteger(x) ? x : fail("range", "integer outside the domain");
  };
  const float64 = (): number => {
    if (p + 8 > end) fail("truncated", "unexpected end of input");
    const x = view.getFloat64(p, true);
    p += 8;
    return x - x !== 0 || Object.is(x, -0) ? fail("float", "not a canonical finite float64") : x;
  };
  /** A byte that must be zero or one. */
  const flag = (): boolean => {
    const c = b[p++];
    return c === 1 || (c !== 0 && fail(p > end ? "truncated" : "marker", "expected a byte 0 or 1"));
  };
  const charge = (size: number): void => {
    if (size > budget) fail("limit", "byte budget exceeded");
    budget -= size;
  };
  const string = (): string => {
    const r = uvarint();
    if (r & 1) {
      const i = (r - 1) / 2;
      if (i >= strings.length) fail("range", "repeats a string that was not introduced");
      charge(sizes[i]!);
      return strings[i]!;
    }
    const start = used;
    used += r / 2;
    if (used > text.length || (wide && (text.charCodeAt(used) & 0xfc00) === 0xdc00)) fail("range", "string leaves the text block");
    const s = text.slice(start, used);
    const size = wide ? utf8Size(s) : r / 2;
    if (size > limits.maxByteLength) fail("limit", "maxByteLength exceeded");
    charge(size);
    strings.push(s);
    sizes.push(size);
    return s;
  };
  /** A count of elements or entries, each at least one byte. */
  const enter = (count: number): number => {
    if (count > limits.maxItems || count > end - p || (items += count) > limits.maxTotalItems) fail("limit", `${count} items`);
    return count;
  };
  const deeper = (depth: number): number => (depth < maxDepth ? depth + 1 : fail("depth", `deeper than ${maxDepth}`));
  const index = (count: number): number => {
    const i = uvarint();
    return i < count ? i : fail("range", "index out of range");
  };

  const list = (read: Read, depth: number, count: number): unknown[] => {
    const out = new Array<unknown>(enter(count));
    let i = 0;
    try {
      for (; i < count; i++) out[i] = read(deeper(depth));
    } catch (e) {
      within(e, `[${i}]`);
    }
    return out;
  };
  const record = (read: Read, depth: number): Record<string, unknown> => {
    const out: Record<string, unknown> = {};
    for (let left = enter(uvarint()); left > 0; left--) {
      const key = string();
      try {
        if (Object.hasOwn(out, key)) fail("duplicate", "repeated key");
        const value = read(deeper(depth));
        // assigning to __proto__ would set the prototype instead of an entry
        if (key === "__proto__") Object.defineProperty(out, key, { value, configurable: true, enumerable: true, writable: true });
        else out[key] = value;
      } catch (e) {
        within(e, `.${key}`);
      }
    }
    return out;
  };
  const json: Read = (depth) => {
    switch (b[p++]) {
      case 0: return null;
      case 1: return false;
      case 2: return true;
      case 3: return svarint();
      case 4: {
        const x = float64();
        return Number.isSafeInteger(x) ? fail("float", "integer written as float64") : x;
      }
      case 5: return string();
      case 6: return list(json, depth, uvarint());
      case 7: return record(json, depth);
      default: return fail(p > end ? "truncated" : "marker", "unknown JSON type");
    }
  };

  const compile = (node: IRNode): Read => {
    switch (node.kind) {
      case "bool": return flag;
      case "float64": return float64;
      case "string": return string;
      case "json": return json;
      case "defs": return compile(node.root);
      case "literal": {
        const { value } = node;
        return () => value;
      }
      case "int": {
        const { min, max = Infinity } = node;
        const check = (x: number): number => (Number.isSafeInteger(x) && x <= max ? x : fail("range", `${x} out of range`));
        if (min === undefined) return () => check(svarint());
        return () => {
          const c = b[p++]!;
          // the sum of the first two terms is exact whenever the result is in the domain
          return check(c < 128 ? min + c : rest() * 128 + min + (c & 127));
        };
      }
      case "bytes": return () => {
        const size = uvarint();
        if (size > limits.maxByteLength) fail("limit", "maxByteLength exceeded");
        charge(size);
        p += size;
        return p > end ? fail("truncated", "unexpected end of input") : b.slice(p - size, p);
      };
      case "enum": {
        const { members } = node;
        return () => members[index(members.length)];
      }
      case "nullable": {
        const inner = compile(node.inner);
        return (depth) => (flag() ? inner(deeper(depth)) : null);
      }
      case "array": {
        const element = compile(node.element);
        const { length } = node;
        return (depth) => list(element, depth, length ?? uvarint());
      }
      case "map": {
        const value = compile(node.value);
        return (depth) => record(value, depth);
      }
      case "oneOf": {
        const variants = node.variants.map(compile);
        return (depth) => variants[index(variants.length)]!(depth);
      }
      case "union": {
        const { tag } = node;
        const names = node.variants.map((v) => v.name);
        const variants = node.variants.map((v) => compile(v.type));
        return (depth) => {
          const i = index(names.length);
          const out: Record<string, unknown> = {};
          out[tag] = names[i];
          return variants[i]!(depth, out);
        };
      }
      case "ref": {
        const { name } = node;
        let read = refs.get(name);
        if (!read) {
          // uses inside the definition itself go through the finished decoder
          refs.set(name, (depth, out) => read!(depth, out));
          read = compile(defs.get(name)!);
          refs.set(name, read);
        }
        return read;
      }
      case "struct": {
        const names = node.fields.map((f) => f.name);
        const reads = node.fields.map((f) => compile(f.type));
        // the bit of each field in the bitmap of its flag, or -1
        let optional = 0;
        let nullable = 0;
        const presentBit = node.fields.map((f) => (f.optional ? optional++ : -1));
        const nullBit = node.fields.map((f) => (f.nullable ? nullable++ : -1));
        const bitmap = (bits: number): number => {
          const at = p;
          p += (bits + 7) >> 3;
          if (p > end) fail("truncated", "unexpected end of input");
          if (bits & 7 && b[p - 1]! >> (bits & 7)) fail("bitmap", "nonzero bitmap padding");
          return at;
        };
        return (depth, out = {}) => {
          const present = bitmap(optional);
          const nulls = bitmap(nullable);
          let i = 0;
          try {
            for (; i < names.length; i++) {
              const at = presentBit[i]!;
              const nullAt = nullBit[i]!;
              const isNull = nullAt >= 0 && (b[nulls + (nullAt >> 3)]! >> (nullAt & 7)) & 1;
              if (at < 0 || (b[present + (at >> 3)]! >> (at & 7)) & 1) out[names[i]!] = isNull ? null : reads[i]!(deeper(depth));
              else if (isNull) fail("bitmap", "null bit of an absent field");
            }
          } catch (e) {
            within(e, `.${names[i]}`);
          }
          return out;
        };
      }
    }
  };
  const root = compile(ir);

  return (body) => {
    try {
      const size = body.length - 4;
      view = new DataView(body.buffer, body.byteOffset, body.length);
      end = size < 0 ? -1 : size - view.getUint32(size, true);
      if (end < 0) fail("truncated", "shorter than its text block");
      try {
        text = utf8.decode(body.subarray(end, size));
      } catch {
        fail("utf8", "invalid UTF-8");
      }
      b = body.subarray(0, end);
      wide = text.length !== size - end;
      p = used = items = 0;
      budget = Math.min(limits.maxTotalBytes, limits.maxByteAmplification * (body.length + 1));
      const value = root(0);
      if (p < end || used < text.length) fail("trailing", "bytes or text left after the value");
      return value;
    } catch (e) {
      if (e instanceof Fault) throw new DecodeError(e.code, `$${e.path}: ${e.message}`);
      throw e;
    } finally {
      // a decoder outlives its messages: it must not keep the last one alive
      text = "";
      strings = [];
      sizes = [];
      b = view = undefined!;
    }
  };
}
