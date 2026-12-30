import { DecodeError } from "./errors.js";
import type { IRNode } from "./ir.js";
import type { Limits } from "./limits.js";
import { compile, fail, Fault, layoutOf, resolver, utf8Size, within } from "./pooled-schema.js";

type Struct = Record<string, unknown>;
/** Reads one value at a depth. A union tells its variant the tag and its value, the first field of the object. */
type Read = (depth: number, tag?: string, name?: string) => unknown;

/**
 * Compiles a decoder of bodies of plan-pooled-v1. The IR must be valid; nothing of it is checked here.
 * A body must be a plain Uint8Array.
 */
export function pooledDecoder(ir: IRNode, limits: Limits): (body: Uint8Array) => unknown {
  const utf8 = new TextDecoder("utf-8", { fatal: true, ignoreBOM: true });
  // the bytes of the value alone, so that a read past them gives undefined
  let b: Uint8Array;
  let view: DataView;
  let p = 0;
  let end = 0;
  // the converted text block, how much of it is introduced, and whether its units and bytes differ
  let text = "";
  let used = 0;
  let wide = false;
  let strings: string[];
  let sizes: number[];
  let items = 0;
  let budget = 0;

  /** For a byte that is not what it must be: undefined past the end, else an invalid marker. */
  const badByte = (): never => fail(p > end ? "truncated" : "marker");
  const skip = (size: number): number => {
    p += size;
    return p > end ? fail("truncated") : p - size;
  };
  /** The groups after a first byte that continues, as a number below 2^49. */
  const rest = (): number => {
    let x = 0;
    for (let scale = 1, i = 1; i < 8; i++, scale *= 128) {
      const c = b[skip(1)]!;
      x += (c & 127) * scale;
      if (c < 128) return c ? x : fail("varint");
    }
    return fail("varint");
  };
  /**
   * A uvarint plus an offset. The sum is exact when it is a safe integer. A count, length or index above 2^53 is
   * rounded, which no comparison with a limit can notice.
   */
  const uvarint = (offset = 0): number => {
    const c = b[p++]!;
    return c < 128 ? offset + c : rest() * 128 + offset + (c & 127);
  };
  const integer = (x: number, max = Infinity): number => (Number.isSafeInteger(x) && x <= max ? x : fail("range"));
  const svarint = (): number => {
    const c = b[p++]!;
    // half of the zigzag value, which itself would not be exact over the whole domain
    const half = ((c & 127) >> 1) + (c < 128 ? 0 : rest() * 64);
    return integer(c & 1 ? -half - 1 : half);
  };
  const float64 = (): number => {
    const x = view.getFloat64(skip(8), true);
    return x - x !== 0 || Object.is(x, -0) ? fail("float") : x;
  };
  const flag = (): boolean => {
    const c = b[p++];
    return c === 1 || (c !== 0 && badByte());
  };
  const charge = (size: number): void => {
    if (size > limits.maxByteLength || size > budget) fail("limit");
    budget -= size;
  };
  const string = (): string => {
    const r = uvarint();
    let i = (r - 1) / 2;
    if (r % 2) {
      if (i >= strings.length) fail("range");
      charge(sizes[i]!);
    } else {
      const start = used;
      used += r / 2;
      if (used > text.length || (wide && text.charCodeAt(used) >> 10 === 55)) fail("range");
      const s = text.slice(start, used);
      const size = wide ? utf8Size(s) : r / 2;
      charge(size);
      i = strings.push(s) - 1;
      sizes.push(size);
    }
    return strings[i]!;
  };
  /** The entry of a table at the index that comes next. */
  const pick = <T>(table: readonly T[]): T => {
    const i = uvarint();
    return i < table.length ? table[i]! : fail("range");
  };
  /** Checks a count of elements or entries, each at least one byte. */
  const enter = (count: number): number =>
    count > limits.maxItems || count > end - p || (items += count) > limits.maxTotalItems ? fail("limit") : count;
  const deeper = (depth: number): number => (depth < limits.maxDepth ? depth + 1 : fail("depth"));

  const list = (read: Read, length?: number): Read => (depth) => {
    const out = new Array<unknown>(enter(length ?? uvarint()));
    let i = 0;
    try {
      for (; i < out.length; i++) out[i] = read(deeper(depth));
    } catch (e) {
      within(e, `[${i}]`);
    }
    return out;
  };
  const record = (read: Read): Read => (depth) => {
    const out: Struct = {};
    for (let left = enter(uvarint()); left > 0; left--) {
      const key = string();
      if (Object.hasOwn(out, key)) fail("duplicate", key);
      // an assignment to __proto__ would set the prototype, one to an own property never does
      if (key === "__proto__") Object.defineProperty(out, key, { configurable: true, enumerable: true, writable: true });
      try {
        out[key] = read(deeper(depth));
      } catch (e) {
        within(e, `.${key}`);
      }
    }
    return out;
  };
  const jsonFloat = (): number => {
    const x = float64();
    return Number.isSafeInteger(x) ? fail("float") : x;
  };
  const json: Read = (depth) => (jsonReads[b[p++]!] ?? badByte)(depth);
  const jsonReads: Read[] = [() => null, () => false, () => true, svarint, jsonFloat, string, list(json), record(json)];

  const root = compile<Read>(ir, resolver(ir), (read) => ({
    bool: () => flag,
    int: ({ min, max }) => () => (min === undefined ? integer(svarint(), max) : integer(uvarint(min), max)),
    float64: () => float64,
    string: () => string,
    bytes: () => () => {
      const size = uvarint();
      charge(size);
      return b.slice(skip(size), p);
    },
    literal: ({ value }) => () => value,
    enum: ({ members }) => () => pick(members),
    nullable: ({ inner }) => {
      const value = read(inner);
      return (depth) => (flag() ? value(deeper(depth)) : null);
    },
    array: ({ element, length }) => list(read(element), length),
    map: ({ value }) => record(read(value)),
    json: () => json,
    oneOf: ({ variants }) => {
      const reads = variants.map(read);
      return (depth) => pick(reads)(depth);
    },
    union: ({ tag, variants }) => {
      const reads = variants.map(({ name, type }): Read => {
        const fields = read(type);
        return (depth) => fields(depth, tag, name);
      });
      return (depth) => pick(reads)(depth);
    },
    struct: (node) => {
      const { visit, present, nulls, last } = layoutOf(node.fields, read);
      // Makes plain objects, which inherit from Object.prototype like a literal. V8 leaves room for more properties in
      // a constructed object, so adding fields one by one takes half the time.
      const Plain = function () {} as unknown as new () => Struct;
      Plain.prototype = Object.prototype;
      const bitmap = (bits: number): number => {
        const at = skip((bits + 7) >> 3);
        return bits & 7 && b[p - 1]! >> (bits & 7) ? fail("bitmap") : at;
      };
      return (depth, tag, variant) => {
        const presentAt = bitmap(present);
        const nullAt = bitmap(nulls);
        const out = new Plain();
        if (tag) out[tag] = variant;
        let name = "";
        try {
          for (let i = 0; i <= last; i++) {
            const bits = present ? b[presentAt + i]! : 0;
            for (const f of visit(i, bits)) {
              name = f.name;
              if (f.null < 0) out[name] = f.run(deeper(depth));
              else {
                const isNull = (b[nullAt + (f.null >> 3)]! >> (f.null & 7)) & 1;
                if (f.present < 0 || (bits >> (f.present & 7)) & 1) out[name] = isNull ? null : f.run(deeper(depth));
                else if (isNull) fail("bitmap");
              }
            }
          }
        } catch (e) {
          within(e, `.${name}`);
        }
        return out;
      };
    },
  }));

  return (body) => {
    try {
      const size = body.length - 4;
      view = new DataView(body.buffer, body.byteOffset, body.length);
      end = size < 0 ? size : size - view.getUint32(size, true);
      if (end < 0) fail("truncated");
      try {
        text = utf8.decode(body.subarray(end, size));
      } catch {
        fail("utf8");
      }
      b = body.subarray(0, end);
      wide = text.length < size - end;
      strings = [];
      sizes = [];
      p = used = items = 0;
      budget = Math.min(limits.maxTotalBytes, limits.maxByteAmplification * (body.length + 1));
      const value = root(0);
      return p < end || used < text.length ? fail("trailing") : value;
    } catch (e) {
      throw e instanceof Fault ? new DecodeError(e.code, `$${e.path}: ${e.code}`) : e;
    } finally {
      // a decoder outlives its messages and must not keep the last one alive
      b = view = strings = text = undefined!;
    }
  };
}
