import { describe, expect, spyOn, test } from "bun:test";
import { z } from "zod";
import { encodeFor, fetchArtifact, loadArtifact, negotiate } from "../src/http.js";
import { CodecRegistry, compileIR, serializeArtifact, train, validateIR, type IRField, type IRNode, type PlanLayout } from "../src/index.js";
import { DEFAULT_LIMITS } from "../src/limits.js";
import { pooledReader, pooledWriter, type PooledWriterOptions } from "../src/pooled.js";
import { pooledDecoder } from "../src/pooled-reader.js";
import { pooledEncoder } from "../src/pooled-writer.js";
import { compile as compileZod } from "../src/zod.js";
import { loadableIR } from "./pooled-support.js";

const S: IRNode = { kind: "string" };
const F: IRNode = { kind: "float64" };
const I: IRNode = { kind: "int" };
const struct = (...fields: IRField[]): IRNode => ({ kind: "struct", fields });
const field = (name: string, type: IRNode, flags: Partial<IRField> = {}): IRField => ({ name, type, ...flags });
const concat = (...parts: (Uint8Array | number[])[]): Uint8Array => new Uint8Array(parts.flatMap((part) => [...part]));
const optional = { optional: true };
const nullable = { nullable: true };

const schemaOf = (ir: IRNode) => loadableIR(compileIR(ir, { plan: "pooled" }));
const writerOf = (ir: IRNode, options?: PooledWriterOptions) => pooledWriter(schemaOf(ir), options);
const trip = (ir: IRNode, value: unknown, options?: PooledWriterOptions): unknown => pooledReader(schemaOf(ir))(writerOf(ir, options).write(value));
const failure = (code: string, message = "") => expect.objectContaining({ code, message: expect.stringContaining(message) as string });

describe("pooled schemas", () => {
  test("the added kinds are invalid under row and columnar, and a profile is invalid under pooled", () => {
    const kinds: IRNode[] = [
      { kind: "union", tag: "k", variants: [{ name: "a", type: struct() }] },
      { kind: "oneOf", variants: [F, S] },
      { kind: "map", value: F },
      { kind: "json" },
      { kind: "defs", defs: [{ name: "a", type: S }], root: { kind: "ref", name: "a" } },
      { kind: "ref", name: "a" },
    ];
    for (const ir of kinds) {
      for (const plan of ["row", "columnar"] as const) {
        for (const node of [ir, struct(field("x", ir))]) {
          expect(() => compileIR(node, { plan })).toThrow(failure("ir"));
          expect(() => serializeArtifact(node, plan)).toThrow(failure("ir"));
          expect(() => validateIR(node, "$", plan)).toThrow(failure("ir"));
        }
      }
      expect(() => validateIR(ir)).toThrow(failure("ir"));
      expect(() => train(ir, [])).toThrow(failure("ir"));
    }
    const profile = { version: 1 as const, shared: { columns: [{ leaf: 0, dict: ["a"] }] } };
    expect(() => compileIR(struct(field("s", S)), { plan: "pooled", profile })).toThrow(failure("ir"));
    expect(() => serializeArtifact(S, "pooled", profile)).toThrow(failure("ir"));
    expect(() => compileIR(S, { plan: "other" as PlanLayout })).toThrow(failure("options"));
    expect(() => serializeArtifact(S, "toString" as PlanLayout)).toThrow(failure("options"));
  });

  test("an artifact loads by its fingerprint, and one of another version does not", async () => {
    const ir: IRNode = { kind: "defs", defs: [{ name: "n", type: struct(field("next", { kind: "ref", name: "n" }, optional)) }], root: { kind: "ref", name: "n" } };
    const codec = compileIR(ir, { plan: "pooled" });
    const loaded = loadArtifact(codec.artifact, codec.fingerprint);
    expect(loaded.plan).toBe("pooled");
    expect(loaded.decode(codec.encode({ next: { next: {} } }))).toEqual({ next: { next: {} } });
    const fetched = await fetchArtifact("https://example.test", codec.fingerprint, { fetch: (async () => new Response(codec.artifact)) as unknown as typeof fetch });
    expect(fetched?.fingerprint).toBe(codec.fingerprint);
    expect(() => loadArtifact(codec.artifact.replace('"version":1', '"version":2'), codec.fingerprint)).toThrow(failure("ir"));
    expect(() => loadArtifact(codec.artifact.replace("pooled", "row"), codec.fingerprint)).toThrow(failure("ir"));
  });

  test("hostile definitions are checked in linear time and without the stack", () => {
    const count = 20_000;
    const chain = Array.from({ length: count }, (_, i) => ({
      name: `d${i}`,
      // each definition uses the next one twice, so following refs without memory would take 2^20000 steps
      type: struct(...["a", "b"].map((name) => field(name, i + 1 < count ? { kind: "ref", name: `d${i + 1}` } : { kind: "literal", value: 1 }))),
    }));
    const start = performance.now();
    const root: IRNode = struct(field("r", { kind: "ref", name: "d0" }));
    validateIR({ kind: "defs", defs: chain, root }, "$", "pooled");
    expect(() => validateIR({ kind: "defs", defs: chain, root: { kind: "array", element: root } }, "$", "pooled")).toThrow(failure("ir", "payload"));
    const loop = [...chain.slice(0, -1), { name: `d${count - 1}`, type: struct(field("a", { kind: "ref", name: "d0" })) }];
    expect(() => validateIR({ kind: "defs", defs: loop, root }, "$", "pooled")).toThrow(failure("ir", "finite"));
    expect(performance.now() - start).toBeLessThan(2000);
  });

  test("a zod schema compiles to the plan, and its unsupported types stay unsupported", () => {
    const codec = compileZod(z.object({ id: z.string(), tags: z.array(z.string()) }), { plan: "pooled" });
    const value = { id: "a", tags: ["a", "b", "a"] };
    expect(codec.plan).toBe("pooled");
    expect(codec.decode(codec.encode(value))).toEqual(value);
    expect(() => compileZod(z.record(z.string(), z.number()), { plan: "pooled" })).toThrow(failure("unsupported"));
  });
});

describe("pooled numbers", () => {
  test("integers take the bytes of the row plan over the whole domain", () => {
    const max = Number.MAX_SAFE_INTEGER;
    const near = [0, 1, 63, 64, 127, 128, 129, 255, 16383, 16384, 2 ** 31 - 1, 2 ** 31, 2 ** 32, 2 ** 45 + 77, 2 ** 52 - 1, 2 ** 52, 2 ** 52 + 1, max - 129, max - 1, max];
    const values = [...near, ...near.map((x) => -x)];
    for (const min of [undefined, 0, -1, -127, -(2 ** 40) - 3, -max + 1, -max, max]) {
      const ir: IRNode = min === undefined ? I : { kind: "int", min };
      const row = compileIR(ir);
      const pooled = compileIR(ir, { plan: "pooled" });
      for (const value of values) {
        if (value < (min ?? -Infinity)) {
          expect(() => pooled.encodeBody(value)).toThrow(failure("range"));
          continue;
        }
        const body = pooled.encodeBody(value);
        expect([...body]).toEqual([...row.encodeBody(value), 0, 0, 0, 0]);
        expect(pooled.decodeBody(body)).toBe(value === 0 ? 0 : value);
      }
    }
  });

  test("an integer past the domain or its bounds is range, whatever the rounding", () => {
    const uvarint = (x: bigint): number[] => (x > 127n ? [Number(x & 127n) | 128, ...uvarint(x >> 7n)] : [Number(x)]);
    const decode = (ir: IRNode, x: bigint) => compileIR(ir, { plan: "pooled" }).decodeBody(new Uint8Array([...uvarint(x), 0, 0, 0, 0]));
    const max = BigInt(Number.MAX_SAFE_INTEGER);
    for (const past of [1n, 2n, 3n, 127n, 128n, 2n ** 55n]) {
      expect(() => decode({ kind: "int", min: 0 }, max + past)).toThrow(failure("range"));
      expect(() => decode({ kind: "int", min: -Number(max) }, 2n * max + past)).toThrow(failure("range"));
      expect(() => decode(I, 2n * max + past)).toThrow(failure("range"));
    }
    expect(decode({ kind: "int", min: -Number(max) }, 2n * max)).toBe(Number(max));
    expect(() => decode({ kind: "int", min: 5, max: 9 }, 5n)).toThrow(failure("range"));
  });
});

describe("pooled values of a host", () => {
  const point = struct(field("x", F), field("y", F, optional), field("name", S, optional));

  test("own enumerable properties are data, inherited and hidden ones are not", () => {
    class Base { get y() { return 2; } }
    class Point extends Base { x = 1; }
    expect(trip(point, new Point())).toEqual({ x: 1 });
    expect(trip(point, Object.create({ y: 5 }, { x: { value: 1, enumerable: true }, name: { value: "hidden", enumerable: false } }))).toEqual({ x: 1 });
    expect(trip(point, Object.assign(Object.create(null) as object, { x: 1, [Symbol("y")]: 2 }))).toEqual({ x: 1 });
    const inherited = struct(field("constructor", S, optional), field("toString", S, optional), field("valueOf", F));
    expect(trip(inherited, { valueOf: 1 })).toEqual({ valueOf: 1 } as never);
    expect(() => writerOf({ kind: "union", tag: "toString", variants: [{ name: "a", type: struct() }] }).write({})).toThrow(failure("required", "$.toString"));
    // the tag of a union is a field like any other
    const union = writerOf({ kind: "union", tag: "k", variants: [{ name: "a", type: struct() }] });
    for (const value of [Object.create({ k: "a" }), Object.defineProperty({}, "k", { value: "a", enumerable: false })]) {
      expect(() => union.write(value)).toThrow(failure("required", "$.k"));
    }
  });

  test("a polluted Object.prototype adds no fields", () => {
    const prototype = Object.prototype as unknown as Record<string, unknown>;
    try {
      prototype.y = 7;
      expect(Object.keys(trip(point, { x: 1 }) as object)).toEqual(["x"]);
      expect(Object.keys(trip({ kind: "map", value: F }, { a: 1 }) as object)).toEqual(["a"]);
    } finally {
      delete prototype.y;
    }
  });

  test("a getter runs once, so what it returns next cannot tear the message", () => {
    let reads = 0;
    const value = { x: 1, get y() { return reads++ === 0 ? undefined : 9; }, get name() { return `read ${reads++}`; } };
    expect(trip(point, value)).toEqual({ x: 1, name: "read 1" });
    expect(reads).toBe(2);
    const union: IRNode = { kind: "union", tag: "k", variants: [{ name: "a", type: point }, { name: "b", type: struct() }] };
    let tags = 0;
    expect(trip(union, { get k() { return tags++ === 0 ? "a" : "b"; }, x: 3 })).toEqual({ k: "a", x: 3 });
    expect(tags).toBe(1);
  });

  test("other objects are not structs or maps", () => {
    for (const value of [null, undefined, [], new Map([["x", 1]]), new Set(), new Date(), new Uint8Array(1), new Number(1), () => 1, "x", 1n]) {
      expect(() => writerOf(point).write(value)).toThrow(failure("type"));
      expect(() => writerOf({ kind: "map", value: { kind: "json" } }).write(value)).toThrow(failure("type"));
      expect(() => writerOf({ kind: "union", tag: "k", variants: [{ name: "a", type: struct() }] }).write(value)).toThrow(failure("type"));
    }
    for (const value of [undefined, new Map(), new Date(), new Uint8Array(1), 1n, Symbol("s"), () => 1]) {
      expect(() => writerOf({ kind: "json" }).write(value)).toThrow(failure("type"));
      expect(() => writerOf({ kind: "json" }).write([value])).toThrow(failure("type", "$[0]"));
    }
  });

  test("a proxy that is revoked or throws when asked for its type is type at every node", () => {
    const trap = () => { throw new Error("trap"); };
    const revoked = (target: object): unknown => {
      const { proxy, revoke } = Proxy.revocable(target, {});
      revoke();
      return proxy;
    };
    const one = struct(field("x", F, optional));
    const nodes: IRNode[] = [
      one, F, S, { kind: "bytes" }, { kind: "json" }, { kind: "map", value: F }, { kind: "array", element: F }, { kind: "enum", members: ["a"] },
      { kind: "union", tag: "k", variants: [{ name: "a", type: one }] }, { kind: "oneOf", variants: [one, { kind: "array", element: F }] },
    ];
    for (const node of nodes) {
      const writer = writerOf(node);
      const field = writerOf(struct({ name: "f", type: node }));
      for (const make of [() => revoked({}), () => revoked([]), () => new Proxy({ x: 1 }, { get: trap })]) {
        expect(() => writer.write(make())).toThrow(failure("type", "$:"));
        expect(() => field.write({ f: make() })).toThrow(failure("type", "$.f:"));
      }
    }
    expect(() => writerOf(one).write(new Proxy({ x: 1 }, { getPrototypeOf: trap }))).toThrow(failure("type"));
    expect(trip(one, new Proxy({ x: 1 }, {}))).toEqual({ x: 1 });
  });

  test("an array is no struct, whatever tag it claims", () => {
    const array = Object.assign([1], { x: 1, [Symbol.toStringTag]: "Object" });
    expect(() => writerOf(point).write(array)).toThrow(failure("type"));
    expect(trip({ kind: "array", element: F }, array)).toEqual([1]);
  });

  test("a tag makes no list of an object, and nothing but bytes and numbers of a view", () => {
    const claim = (tag: string, value: object): object => Object.defineProperty(value, Symbol.toStringTag, { value: tag, configurable: true });
    const gone = new Float64Array(2);
    structuredClone(gone.buffer, { transfer: [gone.buffer] });
    class Short extends Float64Array { override get length() { return 1; } }
    const array = (element: IRNode): IRNode => ({ kind: "array", element });
    const maybe: IRNode = { kind: "nullable", inner: F };
    const x = struct(field("x", F, optional));
    const lists = [array(S), array(maybe), array(x), { kind: "json" } as const, { kind: "oneOf", variants: [array(maybe), S] } as const];
    const objects: IRNode[] = [
      x, struct(), { kind: "map", value: F }, { kind: "json" }, { kind: "union", tag: "k", variants: [{ name: "a", type: x }] },
      { kind: "oneOf", variants: [x, F] }, { kind: "oneOf", variants: [{ kind: "map", value: F }, F] },
    ];
    const views = (): object[] => [new Float64Array([1]), new Short([1, 2, 3]), gone, new Uint8Array(1), new Uint8Array(0), new BigInt64Array(1), new DataView(new ArrayBuffer(8))]
      .map((view) => (view === gone ? view : Object.assign(view, { x: 1, k: "a" })));
    for (const tag of ["Array", "Object", "Uint8Array", "Float64Array"]) {
      for (const node of [...lists, ...objects]) for (const view of views()) expect(() => writerOf(node).write(claim(tag, view))).toThrow(failure("type", "$: type"));
    }
    for (const make of [() => ({ length: 1, 0: null }), () => ({ length: 0 }), () => new Map(), () => new Date(0)]) {
      for (const node of [...lists, array(F), array(I)]) expect(() => writerOf(node).write(claim("Array", make()))).toThrow(failure("type", "$: type"));
    }
    // an object that claims to be bytes is neither bytes nor an object
    for (const node of [...lists, ...objects, array(F), { kind: "bytes" } as const, { kind: "oneOf", variants: [{ kind: "bytes" }, x] } as const]) {
      expect(() => writerOf(node).write(claim("Uint8Array", { x: 1, k: "a", length: 0 }))).toThrow(failure("type", "$: type"));
    }
    // what a value is counts, so a real array or typed array may claim anything
    for (const tag of ["Object", "Uint8Array", "Map"]) {
      expect(trip(array(maybe), claim(tag, [1, null]))).toEqual([1, null]);
      expect(trip({ kind: "json" }, claim(tag, [1, null]))).toEqual([1, null]);
      expect(trip(array(F), claim(tag, new Short([1, 2, 3])))).toEqual([1, 2, 3]);
      expect(trip({ kind: "oneOf", variants: [array(F), x] }, claim(tag, new Short([1, 2, 3])))).toEqual([1, 2, 3]);
    }
  });

  test("a length no array can have is type, and takes nothing off the item count", () => {
    const lying = (length: unknown): unknown => new Proxy([1, 2], { get: (target, key, receiver) => (key === "length" ? length : Reflect.get(target, key, receiver) as unknown) });
    for (const node of [{ kind: "array", element: F }, { kind: "json" }] as const) {
      expect(trip(node, lying(2))).toEqual([1, 2]);
      for (const length of [1.5, -1, -Infinity, NaN, "2", 2 ** 32]) expect(() => writerOf(node).write(lying(length))).toThrow(failure("type", "$:"));
    }
  });

  test("an undefined entry of a map or JSON object is absent, an undefined element is not", () => {
    expect(Object.keys(trip({ kind: "map", value: F }, { a: undefined, b: 1 }) as object)).toEqual(["b"]);
    expect(Object.keys(trip({ kind: "json" }, { a: undefined, b: 1 }) as object)).toEqual(["b"]);
    expect(() => writerOf({ kind: "array", element: F }).write([1, undefined])).toThrow(failure("type", "$[1]"));
  });

  test("keys in any order give the bytes of schema order", () => {
    const writer = writerOf(point);
    const ordered = writer.write({ x: 1, y: 2, name: "n" });
    const three = struct(field("a", F, optional), field("b", F, optional), field("c", F, optional));
    for (const value of [{ name: "n", y: 2, x: 1 }, { y: 2, x: 1, name: "n" }, { x: 1, name: "n", other: 1, y: 2 }]) {
      expect(writer.write(value)).toEqual(ordered);
      // the first object out of order takes another way through a new writer
      expect(writerOf(point).write(value)).toEqual(ordered);
    }
    // an absent field between two present ones hides no wrong order
    expect(writerOf(three).write({ c: 1, a: undefined, b: 2 })).toEqual(writerOf(three).write({ b: 2, c: 1 }));
    expect(writer.write({ x: 1, y: 2, name: "n" })).toEqual(ordered);
  });

  test("bytes are the real ones of a subclass, and the result is a copy", () => {
    class Lying extends Uint8Array { override get length() { return 1; } }
    const B: IRNode = { kind: "bytes" };
    const bytes = trip(B, new Lying([1, 2, 3])) as Uint8Array;
    expect(bytes).toEqual(new Uint8Array([1, 2, 3]));
    class Tagged extends Uint8Array { override get [Symbol.toStringTag]() { return "Mine" as never; } }
    const either: IRNode = { kind: "oneOf", variants: [B, struct(field("x", F, optional))] };
    for (const node of [B, either]) {
      expect(trip(node, new Tagged([1, 2]))).toEqual(new Uint8Array([1, 2]));
      // an object that only claims to be one would be written as no bytes at all
      expect(() => writerOf(node).write({ [Symbol.toStringTag]: "Uint8Array" })).toThrow(failure("type"));
    }
    const detached = new Uint8Array(4);
    structuredClone(detached.buffer, { transfer: [detached.buffer] });
    for (const value of [detached, new Uint16Array(2), [1], new ArrayBuffer(1)]) expect(() => writerOf(B).write(value)).toThrow(failure("type"));
    const message = Buffer.from(writerOf(B).write(new Uint8Array([1, 2, 3])));
    const decoded = pooledReader(schemaOf(B))(message) as Uint8Array;
    message.fill(0);
    expect(decoded.constructor).toBe(Uint8Array);
    expect([...decoded]).toEqual([1, 2, 3]);
  });

  test("decoded objects are plain", () => {
    const decoded = trip(struct(field("a", point), field("m", { kind: "map", value: F })), { a: { x: 1 }, m: { __proto__: null, k: 1 } }) as Record<string, object>;
    for (const object of [decoded, decoded.a!, decoded.m!]) {
      expect(Object.getPrototypeOf(object)).toBe(Object.prototype);
      expect(object.constructor).toBe(Object);
    }
  });
});

describe("pooled errors", () => {
  test("the first failure in the order of the specification is reported, with its path", () => {
    const inner = struct(field("a", F), field("b", F), field("c", S, nullable));
    const ir = struct(field("list", { kind: "array", element: inner }), field("last", F));
    const cases: [unknown, string, string][] = [
      // what a struct lacks comes before the values it has
      [{ list: [{ a: "wrong", b: 1, c: null }] }, "required", "$.last"],
      [{ last: 1, list: [{ a: "wrong", c: null }] }, "required", "$.list[0].b"],
      [{ last: 1, list: [{ c: 1, b: null, a: "wrong" }] }, "type", "$.list[0].b"],
      [{ last: 1, list: [{ a: 1, b: 2, c: null }, { a: 1, b: "wrong", c: "\ud800" }] }, "type", "$.list[1].b"],
      [{ last: "wrong", list: [{ a: 1, b: NaN, c: null }] }, "float", "$.list[0].b"],
      [{ last: 1, list: [{ a: 1, b: 2, c: "\udc00" }] }, "utf8", "$.list[0].c"],
    ];
    for (const [value, code, path] of cases) expect(() => writerOf(ir).write(value)).toThrow(failure(code, `${path}:`));
    expect(() => writerOf({ kind: "map", value: { kind: "json" } }).write({ k: [{ deep: Infinity }] })).toThrow(failure("float", "$.k[0].deep:"));
  });

  test("a writer and a reader work on after a failure", () => {
    const writer = writerOf(S);
    const read = pooledReader(schemaOf(S));
    const good = writer.write("text");
    expect(() => writer.write(1)).toThrow(failure("type"));
    expect(writer.write("text")).toEqual(good);
    expect(() => read(good.subarray(0, 21))).toThrow(failure("truncated"));
    expect(read(good)).toBe("text");
  });

  test("an error of a getter is not replaced", () => {
    const error = new RangeError("mine");
    const writer = writerOf(struct(field("x", F)));
    let caught: unknown;
    try {
      writer.write({ get x() { throw error; } });
    } catch (e) {
      caught = e;
    }
    expect(caught).toBe(error);
    expect(writer.write({ x: 1 })).toEqual(writerOf(struct(field("x", F))).write({ x: 1 }));
  });

  test("a codec fits as a schema, and one of another plan is options", () => {
    const codec = compileIR(S, { plan: "pooled" });
    expect(pooledReader(codec)(pooledWriter(codec).write("a"))).toBe("a");
    for (const plan of ["row", "columnar"] as const) {
      const other = compileIR(S, { plan });
      expect(() => pooledReader(other)).toThrow(failure("options", plan));
      expect(() => pooledWriter(other)).toThrow(failure("options", plan));
    }
  });

  test("a fingerprint that is not 32 hex characters fails when a reader or writer is built", () => {
    const { ir, fingerprint } = schemaOf(S);
    for (const wrong of ["z".repeat(32), "", fingerprint.slice(1), `${fingerprint}0`, `${fingerprint}\n`, ` ${fingerprint.slice(1)}`, undefined as unknown as string]) {
      expect(() => pooledReader({ ir, fingerprint: wrong })).toThrow(failure("fingerprint"));
      expect(() => pooledWriter({ ir, fingerprint: wrong })).toThrow(failure("fingerprint"));
    }
    // either case, as loadArtifact takes it
    const upper = { ir, fingerprint: fingerprint.toUpperCase() };
    expect(pooledReader(upper)(pooledWriter({ ir, fingerprint }).write("a"))).toBe("a");
  });

  test("limits are checked, and hold in both directions", () => {
    const schema = schemaOf({ kind: "array", element: S });
    for (const limits of [{ maxDeph: 1 }, { maxDepth: -1 }, { maxDepth: NaN }, { maxDepth: 1.5 }, { constructor: 1 }]) {
      expect(() => pooledReader(schema, { limits })).toThrow(failure("options"));
      expect(() => pooledWriter(schema, { limits })).toThrow(failure("options"));
    }
    const bytes = pooledWriter(schema, { limits: { maxItems: undefined } }).write(["ab", "ab", "ab"]);
    for (const limits of [{ maxItems: 2 }, { maxTotalItems: 2 }, { maxTotalBytes: 5 }, { maxByteLength: 1 }, { maxByteAmplification: 0 }]) {
      expect(() => pooledReader(schema, { limits })(bytes)).toThrow(failure("limit"));
      expect(() => pooledWriter(schema, { limits }).write(["ab", "ab", "ab"])).toThrow(failure("limit"));
    }
    expect(() => pooledReader(schema, { limits: { maxDepth: 0 } })(bytes)).toThrow(failure("depth"));
    expect(() => pooledWriter(schema, { limits: { maxDepth: 0 } }).write(["ab"])).toThrow(failure("depth"));
  });

  test("a body deeper than the call stack is depth, however high maxDepth is", () => {
    const depth = 3_000_000;
    const body = new Uint8Array(19 + depth * 2 + 5);
    const schema = schemaOf({ kind: "json" });
    body.set(Uint8Array.from(`686601${schema.fingerprint}`.match(/../g)!, (byte) => parseInt(byte, 16)));
    // arrays of one array, down to a null
    for (let i = 0; i < depth; i++) body.set([6, 1], 19 + i * 2);
    const read = pooledReader(schema, { limits: { maxDepth: Number.MAX_SAFE_INTEGER } });
    expect(() => read(body)).toThrow(failure("depth"));
    expect(read(pooledWriter(schema).write([[null]]))).toEqual([[null]]);
  });
});

describe("pooled values deeper than the call stack", () => {
  const limits = { maxDepth: Number.MAX_SAFE_INTEGER };
  const json: IRNode = { kind: "json" };
  let deep: unknown = null;
  for (let i = 0; i < 40_000; i++) deep = [deep];

  test("writing one is depth, and over HTTP it goes out as JSON", () => {
    const codec = compileIR(json, { plan: "pooled", limits });
    const writer = pooledWriter(codec, { limits });
    expect(() => writer.write(deep)).toThrow(failure("depth"));
    expect(() => codec.encode(deep)).toThrow(failure("depth"));
    expect(() => codec.encodeBody(deep)).toThrow(failure("depth"));
    expect(writer.write([1])).toEqual(codec.encode([1]));
    const reasons: string[] = [];
    const { body, headers } = encodeFor(negotiate(codec.fingerprint, new CodecRegistry([codec])), deep, { onFallback: (error) => reasons.push(error.code) });
    expect(reasons).toEqual(["depth"]);
    expect(headers["Content-Type"]).toBe("application/json");
    expect(body).toBe(`${"[".repeat(40_000)}null${"]".repeat(40_000)}`);
  });

  test("only the traversal is blamed: errors of alloc and of its view stay what they are", () => {
    const writer = pooledWriter(schemaOf(S));
    const full = new RangeError("Maximum call stack size exceeded");
    let caught: unknown;
    try {
      writer.writeInto("text", () => { throw full; });
    } catch (e) {
      caught = e;
    }
    expect(caught).toBe(full);
    expect(() => writer.writeInto("text", () => new Uint8Array(1))).toThrow(RangeError);
  });

  test("the words of every engine are known", () => {
    // Firefox has a class of its own for this
    const firefox = Object.assign(new Error("too much recursion"), { name: "InternalError" });
    expect(() => writerOf(struct(field("x", F))).write({ get x() { throw firefox; } })).toThrow(failure("depth"));
  });
});

describe("pooled writer options", () => {
  test("nonFiniteAsNull writes null where the schema has a nullable float64, and nowhere else", () => {
    const options = { nonFiniteAsNull: true };
    const float: IRNode = { kind: "defs", defs: [{ name: "f", type: F }], root: struct(field("a", { kind: "ref", name: "f" }, nullable), field("b", { kind: "nullable", inner: { kind: "ref", name: "f" } })) };
    expect(trip(float, { a: NaN, b: -Infinity }, options)).toEqual({ a: null, b: null });
    expect(() => writerOf(float).write({ a: NaN, b: 1 })).toThrow(failure("float", "$.a"));
    expect(trip({ kind: "array", element: { kind: "nullable", inner: F } }, [1, NaN, null], options)).toEqual([1, null, null]);
    const inVariant: IRNode = { kind: "oneOf", variants: [struct(field("x", F, nullable)), F] };
    expect(trip(inVariant, { x: NaN }, options)).toEqual({ x: null });
    for (const ir of [F, { kind: "json" } as const, inVariant, { kind: "nullable", inner: inVariant } as const]) {
      expect(() => writerOf(ir, options).write(NaN)).toThrow(failure("float"));
    }
    expect(() => writerOf(struct(field("i", I, nullable)), options).write({ i: NaN })).toThrow(failure("type"));
    expect(() => writerOf(struct(field("f", F, optional)), { ...options, nullAsAbsent: true }).write({ f: NaN })).toThrow(failure("float"));
  });

  test("nullAsAbsent leaves out a null no other rule keeps", () => {
    const ir = struct(field("a", F, optional), field("b", F, { ...optional, ...nullable }), field("c", { kind: "json" }, optional), field("d", F));
    expect(trip(ir, { a: null, b: null, c: null, d: 1 }, { nullAsAbsent: true })).toEqual({ b: null, c: null, d: 1 });
    expect(() => writerOf(ir).write({ a: null, d: 1 })).toThrow(failure("type", "$.a"));
    expect(() => writerOf(ir, { nullAsAbsent: true }).write({ d: null })).toThrow(failure("type", "$.d"));
  });

  test("unknownFields error names the first field that would be lost", () => {
    const strict = { unknownFields: "error" } as const;
    const union: IRNode = { kind: "union", tag: "k", variants: [{ name: "a", type: struct(field("x", F, optional)) }] };
    const ir = struct(field("list", { kind: "array", element: union }));
    expect(trip(ir, { list: [{ k: "a", x: 1 }], gone: undefined }, strict)).toEqual({ list: [{ k: "a", x: 1 }] });
    expect(() => writerOf(ir, strict).write({ list: [{ k: "a", y: 1 }] })).toThrow(failure("type", "$.list[0].y"));
    expect(() => writerOf(ir, strict).write({ list: [], more: null })).toThrow(failure("type", "$.more"));
    class Host { list = []; }
    (Host.prototype as unknown as { inherited: number }).inherited = 1;
    expect(trip(ir, new Host(), strict)).toEqual({ list: [] });
  });
});

describe("pooled buffers", () => {
  test("a long text block is converted in pieces, and strings go on from one to the next", () => {
    const PIECE = 32768;
    const ir: IRNode = { kind: "array", element: S };
    const write = writerOf(ir).write;
    const read = pooledReader(schemaOf(ir));
    const decode = spyOn(TextDecoder.prototype, "decode");
    try {
      for (const letter of ["a", "é", "漢", "🚀"]) {
        const size = Buffer.byteLength(letter);
        // the last piece ends with the block, so the pieces before it begin and end at any byte of a character
        for (const rest of [0, 1, 2, 3]) {
          const filler = letter.repeat(Math.floor(PIECE / size) - 3);
          const value = ["x".repeat(rest), filler, `${letter}y`.repeat(9), "", letter.repeat(PIECE), filler, "end"];
          decode.mockClear();
          expect(read(write(value))).toEqual(value);
          expect(decode.mock.calls.length).toBeGreaterThan(2);
          for (const [bytes] of decode.mock.calls) expect((bytes as Uint8Array).length).toBeLessThan(PIECE + 4);
        }
      }
    } finally {
      decode.mockRestore();
    }
    // wherever the text is broken, a string asks for too much, or too little is asked for
    const message = write(["é".repeat(PIECE), "ü".repeat(PIECE)]);
    const text = message.length - 4 - PIECE * 4;
    for (const at of [0, 1, PIECE - 1, PIECE, PIECE * 2, PIECE * 3 + 1, PIECE * 4 - 1]) {
      const broken = message.slice();
      broken[text + at] = 0xff;
      expect(() => read(broken)).toThrow(failure("utf8"));
    }
    // two new strings of these sizes in place of PIECE and PIECE, as uvarints of twice the size
    const asking = (...sizes: number[][]) => concat(message.subarray(0, 19), [2], ...sizes, message.subarray(text));
    expect(read(asking([128, 128, 4], [128, 128, 4]))).toEqual(["é".repeat(PIECE), "ü".repeat(PIECE)]);
    expect(() => read(asking([130, 128, 4], [128, 128, 4]))).toThrow(failure("range"));
    expect(() => read(asking([128, 128, 4], [254, 255, 3]))).toThrow(failure("trailing"));
  });

  test("a definition is built when its first value comes, and once", () => {
    let built = 0;
    const counted = (type: IRNode): IRNode => new Proxy(type, {
      get: (node, key) => {
        if (key === "fields") built++;
        return Reflect.get(node, key) as unknown;
      },
    });
    const ref = (name: string): IRNode => ({ kind: "ref", name });
    const ir: IRNode = {
      kind: "defs",
      defs: [
        { name: "Used", type: counted(struct(field("next", ref("Used"), optional), field("other", ref("Unused"), optional))) },
        { name: "Unused", type: counted(struct(field("text", S))) },
        { name: "Lists", type: { kind: "array", element: ref("Lists") } },
      ],
      root: struct(field("used", ref("Used"), optional), field("lists", ref("Lists"), optional)),
    };
    const encode = pooledEncoder(ir, DEFAULT_LIMITS, {}, new Uint8Array());
    const decode = pooledDecoder(ir, DEFAULT_LIMITS);
    const again = (value: unknown) => decode(encode(value, (message) => message.slice()), 0);
    expect(built).toBe(0);
    const lists = { lists: [[], [[]]] };
    expect(again(lists)).toEqual(lists);
    expect(built).toBe(0);
    const used = { used: { next: { next: {} } } };
    expect(again(used)).toEqual(used);
    expect(again(used)).toEqual(used);
    // once to write and once to read, and never the one without a value
    expect(built).toBe(2);
  });

  test("a large message does not hold its memory for good", () => {
    const head = new Uint8Array([7, 7]);
    const limits = { ...DEFAULT_LIMITS, maxByteAmplification: 2 ** 20 };
    const encode = pooledEncoder({ kind: "bytes" }, limits, {}, head);
    const buffer = (size: number) => encode(new Uint8Array(size), (message) => {
      expect([...message.subarray(0, 2)]).toEqual([7, 7]);
      return message.buffer;
    });
    const usual = buffer(100_000);
    // the buffer of a message of usual size serves the next one
    expect(buffer(10)).toBe(usual);
    expect(buffer(5_000_000).byteLength).toBeGreaterThan(5_000_000);
    expect(buffer(10).byteLength).toBe(1024);
    // and after an error as well
    const fail = () => encode(new Uint8Array(5_000_000), () => { throw new Error("full"); });
    expect(fail).toThrow("full");
    expect(buffer(10).byteLength).toBe(1024);
  });

  test("writeInto asks once for the exact size and fills any view", () => {
    const writer = writerOf(S);
    const expected = writer.write("in WebAssembly");
    const memory = new Uint8Array(100).fill(255);
    const sizes: number[] = [];
    const written = writer.writeInto("in WebAssembly", (size) => {
      sizes.push(size);
      return memory.subarray(10, 10 + size);
    });
    expect(sizes).toEqual([expected.length]);
    expect(written).toBe(expected.length);
    expect([...memory.subarray(10, 10 + written)]).toEqual([...expected]);
    expect([memory[9], memory[10 + written]]).toEqual([255, 255]);
    expect(() => writer.writeInto(1, () => { throw new Error("not reached"); })).toThrow(failure("type"));
  });

  test("writeInto fills a WebAssembly memory that grows to make room", () => {
    const memory = new WebAssembly.Memory({ initial: 1 });
    const writer = writerOf(S);
    const read = pooledReader(schemaOf(S));
    for (const value of ["first", "x".repeat(100_000), "last"]) {
      const before = memory.buffer;
      let ptr = 0;
      const size = writer.writeInto(value, (size) => {
        // every message gets new pages, so the buffer from before is detached
        ptr = memory.grow(Math.ceil(size / 65_536)) * 65_536;
        return new Uint8Array(memory.buffer, ptr, size);
      });
      expect(before.byteLength).toBe(0);
      expect(read(new Uint8Array(memory.buffer, ptr, size))).toBe(value);
    }
  });

  test("messages pass through memory that threads share", () => {
    const ir = struct(field("text", S), field("bytes", { kind: "bytes" }));
    const memory = new Uint8Array(new SharedArrayBuffer(256));
    const value = { text: "longer than a dozen characters", bytes: new Uint8Array([1, 2]) };
    const size = writerOf(ir).writeInto(value, (n) => memory.subarray(8, 8 + n));
    // browsers refuse to convert text from a shared buffer
    const decode = TextDecoder.prototype.decode;
    TextDecoder.prototype.decode = function (input, options) {
      if ((input as Uint8Array).buffer instanceof SharedArrayBuffer) throw new TypeError("shared");
      return decode.call(this, input, options);
    };
    try {
      const decoded = pooledReader<typeof value>(schemaOf(ir))(memory.subarray(8, 8 + size));
      expect(decoded).toEqual(value);
      expect(decoded.bytes.buffer).toBeInstanceOf(ArrayBuffer);
    } finally {
      TextDecoder.prototype.decode = decode;
    }
  });

  test("a message written while another one is under way does not disturb it", () => {
    const ir = struct(field("a", S), field("b", S), field("c", S));
    const writer = writerOf(ir);
    const plain = { a: "one", b: "two", c: "one" };
    const expected = writer.write(plain);
    expect(writer.write({ a: "one", get b() { writer.write(plain); return "two"; }, c: "one" })).toEqual(expected);
    let target: Uint8Array = new Uint8Array();
    writer.writeInto(plain, (size) => {
      writer.write({ a: "x".repeat(5000), b: "", c: "" });
      return (target = new Uint8Array(size));
    });
    expect(target).toEqual(expected);
  });

  test("messages larger than the buffer grow it wherever they are when it is full", () => {
    const ir: IRNode = { kind: "array", element: { kind: "json" } };
    const writer = writerOf(ir);
    const read = pooledReader(schemaOf(ir));
    const wide = Object.fromEntries(Array.from({ length: 40 }, (_, i) => [`key ${i}`, i % 3 ? i + 0.5 : `text ${i}`]));
    for (const value of [Array.from({ length: 3000 }, (_, i) => i * 1.1), [wide, wide, ["é".repeat(3000)]], [[[["🚀".repeat(700)]]]]]) {
      expect(read(writer.write(value))).toEqual(value);
    }
    const flags = struct(...Array.from({ length: 600 }, (_, i) => field(`f${i}`, { kind: "bool" }, { ...optional, ...nullable })));
    const rows = Array.from({ length: 30 }, (_, i) => ({ [`f${i * 20}`]: true, f599: null }));
    expect(trip({ kind: "array", element: flags }, rows)).toEqual(rows);
    const bytes: IRNode = { kind: "array", element: { kind: "bytes" } };
    const blobs = [900, 1, 5000, 0, 127, 128].map((size) => new Uint8Array(size).fill(size));
    expect(trip(bytes, blobs)).toEqual(blobs);
  });
});
