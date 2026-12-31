import { describe, expect, test } from "bun:test";
import { runInNewContext } from "node:vm";
import vectors from "../../../spec/vectors/pooled.json" with { type: "json" };
import { encodeFor, negotiate } from "../src/http.js";
import { CodecRegistry, compileIR, HyperflyError, type IRField, type IRNode, type Limits } from "../src/index.js";
import { pooledReader, pooledWriter, type PooledReaderOptions } from "../src/pooled.js";
import { mulberry32, randomIR, randomValue } from "./pooled-random.js";
import { loadableIR } from "./pooled-support.js";
import { fromHex } from "./vector-values.js";

/** Lists of numbers as typed arrays: always the bytes, values and errors of the plain array of the same numbers. */

const F: IRNode = { kind: "float64" };
const I: IRNode = { kind: "int" };
const S: IRNode = { kind: "string" };
const list = (element: IRNode, length?: number): Extract<IRNode, { kind: "array" }> => (length === undefined ? { kind: "array", element } : { kind: "array", element, length });
const struct = (...fields: IRField[]): IRNode => ({ kind: "struct", fields });
const ints = (min?: number, max?: number): IRNode => list({ kind: "int", ...(min === undefined ? {} : { min }), ...(max === undefined ? {} : { max }) });
const typedLists: PooledReaderOptions = { float64Arrays: true };

const CLASSES = [Float64Array, Float32Array, Int8Array, Int16Array, Int32Array, Uint8Array, Uint8ClampedArray, Uint16Array, Uint32Array] as const;
type Numbers = InstanceType<(typeof CLASSES)[number]>;

const hex = (bytes: Uint8Array): string => Buffer.from(bytes).toString("hex");
const schemaOf = (ir: IRNode) => loadableIR(compileIR(ir, { plan: "pooled" }));
const failure = (code: string, message = "") => expect.objectContaining({ code, message: expect.stringContaining(message) as string });

/** What a call gives: its bytes or value, or the code and message it fails with. */
function outcome(run: () => unknown): unknown {
  try {
    const result = run();
    return result instanceof Uint8Array ? hex(result) : result;
  } catch (error) {
    if (!(error instanceof HyperflyError)) throw error;
    return `${error.code} ${error.message}`;
  }
}

/** Both ways to write, which must agree. */
function write(ir: IRNode, value: unknown, limits?: Partial<Limits>): unknown {
  const codec = compileIR(ir, { plan: "pooled", limits });
  const written = outcome(() => pooledWriter(codec, { limits }).write(value));
  expect(outcome(() => codec.encode(value))).toEqual(written);
  return written;
}

/** The same value with every Float64Array turned into an array. */
function plain(value: unknown): unknown {
  if (value instanceof Float64Array) return Array.from(value);
  if (Array.isArray(value)) return value.map(plain);
  if (typeof value !== "object" || value === null || value instanceof Uint8Array) return value;
  return Object.fromEntries(Object.entries(value).map(([key, item]) => [key, plain(item)]));
}

function detached<T extends Numbers>(array: T): T {
  structuredClone(array.buffer, { transfer: [array.buffer] });
  return array;
}

describe("writing typed arrays as lists of numbers", () => {
  test("every class gives the bytes of the plain array", () => {
    const named: IRNode = { kind: "defs", defs: [{ name: "x", type: F }], root: struct({ name: "a", type: list({ kind: "ref", name: "x" }) }) };
    for (const Class of CLASSES) {
      for (const numbers of [[], [7], [0, 1, 2, 100, 127], [-1, 0.1, 1e9, 200, 70_000], Array.from({ length: 3000 }, (_, i) => i / 8)]) {
        const typed = Class.from(numbers);
        const same = Array.from(typed);
        for (const ir of [list(F), list(F, same.length), list(I), ints(-(2 ** 31), 2 ** 32), ints(0)]) expect(write(ir, typed)).toEqual(write(ir, same));
        expect(write(named, { a: typed })).toEqual(write(named, { a: same }));
      }
    }
  });

  test("a Float16Array counts where the engine has one", () => {
    const { Float16Array } = globalThis as unknown as { Float16Array?: Float64ArrayConstructor };
    if (Float16Array) for (const ir of [list(F), list(I)]) expect(write(ir, Float16Array.of(1, -0, 1024))).toBe(write(ir, [1, 0, 1024]));
  });

  test("negative zero is written as zero", () => {
    for (const ir of [list(F), list(I)]) {
      for (const Class of [Float64Array, Float32Array]) expect(write(ir, Class.of(1, -0, -0))).toBe(write(ir, [1, 0, 0]));
    }
  });

  test("a number that does not fit fails like the same one in a plain array", () => {
    const cases: [IRNode, Numbers, string][] = [
      [list(F), Float64Array.of(1, NaN), "float $[1]: float"],
      [list(F), Float32Array.of(1, 2, -Infinity, NaN), "float $[2]: float"],
      [list(I), Float64Array.of(1, 2.5), "type $[1]: type"],
      [list(I), Float64Array.of(NaN), "type $[0]: type"],
      [list(I), Float64Array.of(2 ** 53), "type $[0]: type"],
      [ints(0, 9), Uint8Array.of(9, 10), "range $[1]: range"],
      [ints(0, 9), Int8Array.of(-1), "range $[0]: range"],
      [list(F, 2), Float64Array.of(1), "type $: type"],
      [list(I, 2), Uint8Array.of(1, 2, 3), "type $: type"],
    ];
    for (const [ir, typed, error] of cases) {
      expect(write(ir, typed)).toBe(error);
      expect(write(ir, Array.from(typed))).toBe(error);
    }
    // a wrong number far behind, once the buffer has grown under way
    for (const length of [100, 1000, 5000]) {
      const typed = new Float64Array(length);
      typed[length - 1] = NaN;
      expect(write(list(F), typed)).toBe(`float $[${length - 1}]: float`);
      expect(write(list(F), Array.from(typed))).toBe(`float $[${length - 1}]: float`);
    }
  });

  test("limits hold in the same order", () => {
    for (const limits of [{ maxDepth: 0 }, { maxItems: 2 }, { maxTotalItems: 2 }, { maxTotalBytes: 0 }, { maxDepth: 0, maxItems: 2 }]) {
      for (const ir of [list(F), list(F, 2), list(I)]) {
        for (const numbers of [[], [1, 2, 3], [NaN, 2, 3]]) expect(write(ir, Float64Array.from(numbers), limits)).toEqual(write(ir, numbers, limits));
      }
    }
    expect(write(list(F), new Float64Array(3), { maxDepth: 0 })).toBe("depth $[0]: depth");
    // no element, no depth
    expect(write(list(F), new Float64Array(0), { maxDepth: 0 })).toBe(write(list(F), []));
    expect(write(list(F), new Float64Array(3), { maxItems: 2 })).toBe("limit $: limit");
  });

  test("a detached or out of bounds array is type, an empty one is not", () => {
    const resizable = new ArrayBuffer(32, { maxByteLength: 32 });
    const outside = new Float64Array(resizable, 16, 2);
    const following = new Float64Array(resizable, 8);
    resizable.resize(24);
    for (const ir of [list(F), list(I)]) {
      for (const Class of CLASSES) {
        expect(write(ir, detached(new Class(4)))).toBe("type $: type");
        expect(write(ir, new Class(0))).toBe(write(ir, []));
      }
      expect(write(ir, outside)).toBe("type $: type");
      expect(write(ir, following)).toBe(write(ir, [0, 0]));
    }
  });

  test("the numbers are the real ones of another realm or a subclass", () => {
    for (const Class of CLASSES) {
      const foreign = runInNewContext(`${Class.name}.of(1, 2, 3)`) as Numbers;
      expect(foreign).not.toBeInstanceOf(Class);
      for (const ir of [list(F), list(I)]) expect(write(ir, foreign)).toBe(write(ir, [1, 2, 3]));
    }
    class Lying extends Float64Array {
      override get length() { return 1; }
      override get [Symbol.toStringTag]() { return "Array" as never; }
      override [Symbol.iterator](): never { throw new Error("must not run"); }
    }
    for (const ir of [list(F), list(I), { kind: "oneOf", variants: [S, list(F)] } as const]) expect(write(ir, new Lying([1, 2, 3]))).toBe(write(ir, [1, 2, 3]));
  });

  test("only lists of numbers take them, and only typed arrays of numbers count", () => {
    const typed = Float64Array.of(1);
    const elsewhere: IRNode[] = [
      list(S), list({ kind: "bool" }), list({ kind: "json" }), list({ kind: "nullable", inner: F }), list(list(F)), list({ kind: "oneOf", variants: [F, S] }),
      F, I, S, { kind: "json" }, { kind: "bytes" }, { kind: "map", value: F }, struct(),
    ];
    for (const ir of elsewhere) {
      expect(write(ir, typed)).toBe("type $: type");
      expect(write(ir, new Float64Array(0))).toBe("type $: type");
    }
    const others = [new DataView(new ArrayBuffer(8)), new ArrayBuffer(8), { length: 1, 0: 1 }, { [Symbol.toStringTag]: "Float64Array", length: 0 }, new Proxy(typed, {})];
    for (const ir of [list(F), list(I)]) for (const value of others) expect(write(ir, value)).toBe("type $: type");
  });

  test("an array of bigints is type itself, before any limit and whatever its length", () => {
    const foreign = runInNewContext("BigInt64Array.of(1n, 2n)") as BigInt64Array;
    const either = (element: IRNode): IRNode => ({ kind: "oneOf", variants: [list(element), S] });
    for (const value of [new BigInt64Array(2), new BigUint64Array(2), new BigInt64Array(0), new BigUint64Array(0), foreign]) {
      for (const ir of [list(F), list(I), list(F, 1), either(F), either(I)]) {
        for (const limits of [undefined, { maxItems: 1 }, { maxTotalItems: 1 }, { maxDepth: 0 }]) expect(write(ir, value, limits)).toBe("type $: type");
      }
    }
    // a limit would send the value out as JSON instead
    const codec = compileIR(list(F), { plan: "pooled", limits: { maxItems: 1 } });
    const fallbacks: string[] = [];
    const send = () => encodeFor(negotiate(codec.fingerprint, new CodecRegistry([codec])), new BigInt64Array(2), { onFallback: (error) => fallbacks.push(error.code) });
    expect(send).toThrow(failure("type"));
    expect(fallbacks).toEqual([]);
  });

  test("an element is read once in a pass, wherever it stands and whatever it is", () => {
    for (const ir of [list(F), list(I)]) {
      for (const at of [0, 1, 2]) {
        for (const [wrong, code] of [[NaN, ir.element === F ? "float" : "type"], ["1", "type"]] as const) {
          let reads = 0;
          // the message is written twice when the first try fails, so a third read would see a number that fits
          const value = Object.defineProperty([0, 1, 2], at, { get: () => (reads++ < 2 ? wrong : 1) });
          expect(outcome(() => pooledWriter(schemaOf(ir)).write(value))).toBe(`${code} $[${at}]: ${code}`);
          expect(reads).toBe(2);
        }
        let reads = 0;
        const value = Object.defineProperty([0, 1, 2], at, { get: () => (reads++, 1) });
        expect(outcome(() => pooledWriter(schemaOf(ir)).write(value))).toBe(outcome(() => pooledWriter(schemaOf(ir)).write([0, 1, 2].map((y, i) => (i === at ? 1 : y)))));
        expect(reads).toBe(1);
      }
    }
  });

  test("a oneOf takes a Uint8Array as bytes alone and every other class as an array", () => {
    const bytes: IRNode = { kind: "bytes" };
    for (const element of [F, I]) {
      const either: IRNode = { kind: "oneOf", variants: [list(element), bytes] };
      const without: IRNode = { kind: "oneOf", variants: [S, list(element)] };
      for (const Class of CLASSES) {
        const typed = Class.of(1, 2);
        if (Class === Uint8Array) {
          expect(compileIR(either, { plan: "pooled" }).decode(fromHex(write(either, typed) as string))).toEqual(Uint8Array.of(1, 2));
          // its class is bytes also where no variant has that class
          expect(write(without, typed)).toBe("type $: type");
        } else for (const ir of [either, without]) expect(write(ir, typed)).toBe(write(ir, [1, 2]));
      }
      expect(write(either, detached(new Float64Array(1)))).toBe("type $: type");
      expect(write(without, new BigInt64Array(0))).toBe("type $: type");
      expect(write(without, new DataView(new ArrayBuffer(8)))).toBe("type $: type");
    }
    // the array variant answers for the value, whatever its elements are
    expect(write({ kind: "oneOf", variants: [list(S), F] }, Float64Array.of(1))).toBe("type $: type");
    expect(write({ kind: "oneOf", variants: [struct(), F] }, Float64Array.of(1))).toBe("type $: type");
  });

  test("lists larger than the buffer grow it wherever they start", () => {
    const ir = struct({ name: "head", type: S }, { name: "a", type: list(F) }, { name: "b", type: list(F) }, { name: "tail", type: S });
    const writer = pooledWriter(schemaOf(ir));
    const read = pooledReader(schemaOf(ir));
    for (let pad = 0; pad < 9; pad++) {
      for (const length of [100, 118, 119, 120, 121, 122, 123, 500, 4000]) {
        const numbers = Array.from({ length }, (_, i) => i + 0.5);
        const value = { head: "é".repeat(pad), a: numbers, b: numbers.slice(pad), tail: "end" };
        // a writer of its own starts with a small buffer
        const bytes = pooledWriter(schemaOf(ir)).write({ ...value, a: Float64Array.from(value.a), b: Float64Array.from(value.b) });
        expect(hex(bytes)).toBe(hex(writer.write(value)));
        expect(read(bytes)).toEqual(value);
      }
    }
  });
});

describe("reading lists of float64 as typed arrays", () => {
  test("float64Arrays is off by default and acts on lists of float64 only", () => {
    const named: IRNode = { kind: "ref", name: "x" };
    const root = struct(
      { name: "f", type: list(F) }, { name: "fixed", type: list(F, 2) }, { name: "named", type: list(named) }, { name: "none", type: list(F) },
      { name: "u", type: ints(0, 9) }, { name: "s", type: list(S) }, { name: "j", type: { kind: "json" } }, { name: "n", type: list({ kind: "nullable", inner: F }) },
    );
    const schema = schemaOf({ kind: "defs", defs: [{ name: "x", type: F }], root });
    const value = { f: [1.5, 0, -2], fixed: [1, 2], named: [3], none: [], u: [3, 9], s: ["a"], j: [1, 2.5], n: [1, null] };
    const bytes = pooledWriter(schema).write(value);
    const floats = { f: Float64Array.of(1.5, 0, -2), fixed: Float64Array.of(1, 2), named: Float64Array.of(3), none: new Float64Array(0) };
    expect(pooledReader(schema)(bytes)).toStrictEqual(value);
    expect(pooledReader(schema, { float64Arrays: false })(bytes)).toStrictEqual(value);
    expect(pooledReader(schema, typedLists)(bytes)).toStrictEqual({ ...value, ...floats });
  });

  test("a result owns a buffer of its size and shares nothing with the input, at any offset", () => {
    const schema = schemaOf(struct({ name: "s", type: S }, { name: "a", type: list(F) }, { name: "b", type: list(F, 1) }));
    for (const Buffer of [ArrayBuffer, SharedArrayBuffer]) {
      for (let offset = 0; offset < 8; offset++) {
        const message = pooledWriter(schema).write({ s: "text", a: [0.25, 3], b: [1] });
        const input = new Uint8Array(new Buffer(message.length + 16), offset, message.length);
        input.set(message);
        const { a, b } = pooledReader<{ a: Float64Array; b: Float64Array }>(schema, typedLists)(input);
        input.fill(255);
        expect(a).toStrictEqual(Float64Array.of(0.25, 3));
        expect(b).toStrictEqual(Float64Array.of(1));
        for (const array of [a, b]) {
          expect(array.buffer).toBeInstanceOf(ArrayBuffer);
          expect(array.buffer.byteLength).toBe(array.byteLength);
        }
      }
    }
  });

  test("a wrong or missing number fails like in a plain array", () => {
    const float = (x: number): number[] => [...new Uint8Array(new Float64Array([x]).buffer)];
    const cases: [IRNode, number[], Partial<Limits>, string][] = [
      [list(F), [2, ...float(1), ...float(NaN)], {}, "float $[1]: float"],
      [list(F), [2, ...float(-Infinity), ...float(1)], {}, "float $[0]: float"],
      [list(F), [2, ...float(1), ...float(-0)], {}, "float $[1]: float"],
      [list(F), [2, ...float(1), ...float(1).slice(1)], {}, "truncated $[1]: truncated"],
      // the first failure counts: a wrong number before the end of the bytes
      [list(F), [3, ...float(NaN), ...float(1)], {}, "float $[0]: float"],
      [list(F, 2), float(1), {}, "truncated $[1]: truncated"],
      [list(F), [9, ...float(1)], {}, "limit $: limit"],
      [list(F), [1, ...float(1), 0], {}, "trailing $: trailing"],
      [list(F), [1, ...float(1)], { maxDepth: 0 }, "depth $[0]: depth"],
      [list(F), [2, ...float(1), ...float(1)], { maxItems: 1 }, "limit $: limit"],
      [list(F), [2, ...float(1), ...float(1)], { maxTotalItems: 1 }, "limit $: limit"],
      [ints(5, 9), [2, 0, 5], {}, "range $[1]: range"],
      [ints(5, 9), [2, 0, 128], {}, "truncated $[1]: truncated"],
      [ints(0, 9), [2, 0, 128, 0], {}, "varint $[1]: varint"],
      [ints(0, 9), [1, 0], { maxDepth: 0 }, "depth $[0]: depth"],
    ];
    for (const [ir, body, limits, error] of cases) {
      const schema = schemaOf(ir);
      const message = new Uint8Array([...fromHex(`686601${schema.fingerprint}`), ...body, 0, 0, 0, 0]);
      for (const options of [{}, typedLists]) expect(outcome(() => pooledReader(schema, { ...options, limits })(message))).toBe(error);
    }
    const empty = schemaOf(list(F));
    expect(pooledReader(empty, { ...typedLists, limits: { maxDepth: 0 } })(pooledWriter(empty).write([]))).toStrictEqual(new Float64Array(0));
  });

  test("the vectors decode to the same numbers and the same errors", () => {
    for (const row of [...vectors.valid, ...vectors.invalidDecode] as { ir: unknown; hex: string; limits?: Partial<Limits> }[]) {
      const schema = schemaOf(row.ir as IRNode);
      const message = fromHex(`686601${schema.fingerprint}${row.hex}`);
      const expected = outcome(() => pooledReader(schema, { limits: row.limits })(message));
      expect(Bun.deepEquals(outcome(() => plain(pooledReader(schema, { ...typedLists, limits: row.limits })(message))), expected, true)).toBe(true);
    }
  });

  test("random values and damaged messages read the same, and what is read writes the same bytes", () => {
    let typed = 0;
    let accepted = 0;
    for (let seed = 0; seed < 600; seed++) {
      const rng = mulberry32(seed);
      // a list that is there whatever the rest is
      const rest = randomIR(rng);
      const fields = [{ name: "floats", type: list(F) }, { name: "rest", type: rest.kind === "defs" ? rest.root : rest }];
      const ir: IRNode = rest.kind === "defs" ? { ...rest, root: struct(...fields) } : struct(...fields);
      const schema = schemaOf(ir);
      const read = pooledReader(schema);
      const readTyped = pooledReader(schema, typedLists);
      const writer = pooledWriter(schema);
      const value = randomValue(ir, rng);
      const message = writer.write(value);
      const result = readTyped(message) as { floats: unknown };
      expect(result.floats).toBeInstanceOf(Float64Array);
      expect(Bun.deepEquals(plain(result), value, true), `seed ${seed}`).toBe(true);
      expect(hex(writer.write(result)), `seed ${seed}`).toBe(hex(message));
      typed++;
      for (let i = 0; i < 20; i++) {
        const damaged = message.slice(0, rng() < 0.2 ? 19 + Math.floor(rng() * (message.length - 19)) : undefined);
        if (damaged.length > 19) damaged[19 + Math.floor(rng() * (damaged.length - 19))]! ^= 1 << Math.floor(rng() * 8);
        const expected = outcome(() => read(damaged));
        const got = outcome(() => plain(readTyped(damaged)));
        if (!Bun.deepEquals(got, expected, true)) throw new Error(`seed ${seed} message ${hex(damaged)}: ${String(got)} instead of ${String(expected)}`);
        if (typeof expected === "object") accepted++;
      }
    }
    expect(typed).toBe(600);
    expect(accepted).toBeGreaterThan(100);
  });
});

test("options that are not for this side do not type check", () => {
  const schema = schemaOf(list(F));
  // @ts-expect-error a writer returns no lists
  expect(pooledWriter(schema, { float64Arrays: true }).write([1])).toEqual(pooledWriter(schema).write([1]));
  expect(() => pooledReader(schema, { ...typedLists, limits: { maxItems: -1 } })).toThrow(failure("options"));
});
