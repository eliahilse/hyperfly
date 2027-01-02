import { DecodeError } from "./errors.js";
import type { IRNode } from "./ir.js";
import type { Limits } from "./limits.js";
import { compile, fail, Fault, isStackOverflow, layoutOf, resolver, utf8Size, within } from "./pooled-schema.js";

type Struct = Record<string, unknown>;
/** Reads one value at a depth. A union tells its variant the tag and its value, the first field of the object. */
type Read = (depth: number, tag?: string, name?: string) => unknown;

/** What a decoder returns for lists of numbers. */
export interface PooledReadOptions {
  /** Returns every `array` of `float64` as a Float64Array with a buffer of its own. Default: false. */
  float64Arrays?: boolean;
}

/** Text blocks below this many bytes are converted here: a call into the platform costs as much as about 12 characters. */
const SHORT = 12;
/**
 * Longer blocks are converted in pieces of about this many bytes. A string that is cut out of a text keeps all of it in
 * memory, in every engine: so one that is kept holds its piece and not the text of the whole message.
 */
const PIECE = 32768;

/**
 * Compiles a decoder of bodies of plan-pooled-v1, which start at `start` and fill the rest of the bytes.
 * The IR must be valid; nothing of it is checked here.
 *
 * Bodies may be tiny and frequent, so a call pays only for what its body holds: no view, array or conversion of text
 * before something needs it.
 */
export function pooledDecoder(
  ir: IRNode,
  limits: Limits,
  { float64Arrays }: PooledReadOptions = {},
): (bytes: Uint8Array, start: number) => unknown {
  const utf8 = new TextDecoder("utf-8", { fatal: true, ignoreBOM: true });
  let b: Uint8Array;
  let view: DataView | undefined;
  // where the value is read, and where the text block after it starts
  let p = 0;
  let end = 0;
  // the piece of the converted text block that is being introduced and how much of it is, the pieces behind it, last one
  // first, and whether the units and bytes of the block differ
  let text = "";
  let later: string[] = [];
  let used = 0;
  let wide = false;
  let strings: string[] = [];
  let sizes: number[] = [];
  let items = 0;
  let budget = 0;

  const skip = (size: number): number => {
    p += size;
    return p > end ? fail("truncated") : p - size;
  };
  const byte = (): number => (p < end ? b[p++]! : fail("truncated"));
  /** The groups after a first byte that continues, as a number below 2^49. */
  const rest = (): number => {
    let x = 0;
    for (let scale = 1, i = 1; i < 8; i++, scale *= 128) {
      const c = byte();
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
    const c = byte();
    return c < 128 ? offset + c : rest() * 128 + offset + (c & 127);
  };
  const integer = (x: number, max = Infinity): number => (Number.isSafeInteger(x) && x <= max ? x : fail("range"));
  const svarint = (): number => {
    const c = byte();
    // half of the zigzag value, which itself would not be exact over the whole domain
    const half = ((c & 127) >> 1) + (c < 128 ? 0 : rest() * 64);
    return integer(c & 1 ? -half - 1 : half);
  };
  const data = (): DataView => (view ??= new DataView(b.buffer, b.byteOffset));
  const float64 = (): number => {
    const x = data().getFloat64(skip(8), true);
    return x - x !== 0 || Object.is(x, -0) ? fail("float") : x;
  };
  const flag = (): boolean => {
    const c = byte();
    return c > 1 ? fail("marker") : c > 0;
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
      // a string that goes on in the next piece takes what is left along
      while (used + r / 2 > text.length && later.length) {
        text = text.slice(used) + later.pop()!;
        used = 0;
      }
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
  /** The depth of a child, or zero where there may be none: that is an error once a child is reached, and not before. */
  const below = (depth: number): number => (depth < limits.maxDepth ? depth + 1 : 0);

  const list = (read: Read, length?: number): Read => (depth) => {
    const child = below(depth);
    const count = enter(length ?? uvarint());
    const out = new (float64Arrays && read === float64 ? Float64Array : Array)(count) as unknown[];
    let i = 0;
    try {
      if (count && !child) fail("depth");
      if (read === float64) {
        // Numbers are read here without a call for each, which takes half the time. One that is cut off is left to the
        // loop below, which fails there.
        const numbers = data();
        for (; i < count && p + 8 <= end; p += 8) {
          const x = numbers.getFloat64(p, true);
          if (x - x !== 0 || Object.is(x, -0)) fail("float");
          out[i++] = x;
        }
      }
      for (; i < count; i++) out[i] = read(child);
    } catch (e) {
      within(e, `[${i}]`);
    }
    return out;
  };
  const record = (read: Read): Read => (depth) => {
    const child = below(depth);
    const out: Struct = {};
    for (let left = enter(uvarint()); left > 0; left--) {
      const key = string();
      if (Object.hasOwn(out, key)) fail("duplicate", key);
      // an assignment to __proto__ would set the prototype, one to an own property never does
      if (key === "__proto__") Object.defineProperty(out, key, { configurable: true, enumerable: true, writable: true });
      try {
        out[key] = read(child || fail("depth"));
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
  const json: Read = (depth) => (jsonReads[byte()] ?? fail("marker"))(depth);
  const jsonReads: Read[] = [() => null, () => false, () => true, svarint, jsonFloat, string, list(json), record(json)];

  const root = compile<Read>(ir, resolver(ir), (read) => ({
    bool: () => flag,
    int: ({ min, max }) => () => (min === undefined ? integer(svarint(), max) : integer(uvarint(min), max)),
    float64: () => float64,
    string: () => string,
    bytes: () => () => {
      const size = uvarint();
      charge(size);
      // a copy that shares nothing with the input, and a plain one of a Buffer too
      return new Uint8Array(b.subarray(skip(size), p));
    },
    literal: ({ value }) => () => value,
    enum: ({ members }) => () => pick(members),
    nullable: ({ inner }) => {
      const value = read(inner);
      return (depth) => (flag() ? value(below(depth) || fail("depth")) : null);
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
        const child = below(depth);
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
              if (f.null < 0) out[name] = f.run(child || fail("depth"));
              else {
                const isNull = (b[nullAt + (f.null >> 3)]! >> (f.null & 7)) & 1;
                if (f.present < 0 || (bits >> (f.present & 7)) & 1) out[name] = isNull ? null : f.run(child || fail("depth"));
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

  return (bytes, start) => {
    try {
      const last = bytes.length - 4;
      if (last < start) fail("truncated");
      end = last - (bytes[last]! + bytes[last + 1]! * 2 ** 8 + bytes[last + 2]! * 2 ** 16 + bytes[last + 3]! * 2 ** 24);
      if (end < start) fail("truncated");
      const size = last - end;
      if (size < SHORT) for (let i = end; i < last && bytes[i]! < 128; i++) text += String.fromCharCode(bytes[i]!);
      if (text.length < size) {
        let units = 0;
        try {
          for (let to = last, from = last; to > end; to = from) {
            from -= PIECE;
            // not inside of a character; text that never begins one fails as a whole
            while (from > end && bytes[from]! >> 6 === 2) from--;
            // a copy, because browsers do not convert text straight from memory that threads share
            const piece = utf8.decode(bytes.slice((from = Math.max(from, end)), to));
            units += piece.length;
            later.push(piece);
          }
        } catch {
          fail("utf8");
        }
        text = later.pop()!;
        wide = units < size;
      }
      b = bytes;
      p = start;
      budget = Math.min(limits.maxTotalBytes, limits.maxByteAmplification * (bytes.length - start + 1));
      const value = root(0);
      return p < end || used < text.length || later.length ? fail("trailing") : value;
    } catch (e) {
      if (e instanceof Fault) throw new DecodeError(e.code, `$${e.path}: ${e.code}`);
      // any body can ask for more of the call stack than a raised maxDepth finds there
      throw isStackOverflow(e) ? new DecodeError("depth", "$: depth") : e;
    } finally {
      // a decoder outlives its messages and must not keep the last one alive
      b = view = undefined!;
      wide = false;
      used = items = 0;
      text = "";
      later = [];
      if (sizes.length) {
        strings = [];
        sizes = [];
      }
    }
  };
}
