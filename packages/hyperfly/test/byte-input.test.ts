import { describe, expect, test } from "bun:test";
import { runInNewContext } from "node:vm";
import { compileIR, type IRNode } from "../src/index.js";
import { DecodeError, EncodeError } from "../src/errors.js";
import { defaultPackHooks } from "../src/pack.js";
import { bytesSubclasses } from "./bytes-subclasses.js";

const bytes: IRNode = { kind: "bytes" };
const shapes: [IRNode, (b: Uint8Array) => unknown, string, string][] = [
  [bytes, (b) => b, "$", "$"],
  [{ kind: "struct", fields: [{ name: "b", type: bytes }] }, (b) => ({ b }), "$.b", "$.b"],
  [{ kind: "array", element: bytes }, (b) => [b], "$[0]", "$[0]"],
  [{ kind: "array", element: { kind: "struct", fields: [{ name: "b", type: bytes }] } }, (b) => [{ b }], "$[0].b", "$[].b[0]"],
  [{ kind: "array", element: { kind: "struct", fields: [{ name: "nested", type: { kind: "struct", fields: [{ name: "b", type: bytes }] } }] } },
    (b) => [{ nested: { b } }], "$[0].nested.b", "$[].nested.b[0]"],
];

const foreignBytes = runInNewContext("(n) => new Uint8Array(n)") as (n: number) => Uint8Array;
const foreignOob = runInNewContext(`() => {
  const buffer = new ArrayBuffer(8, { maxByteLength: 16 });
  const view = new Uint8Array(buffer, 4, 4);
  buffer.resize(2);
  return view;
}`) as () => Uint8Array;

const unreadable: [string, () => Uint8Array][] = [
  ...[false, true].flatMap((foreign): [string, () => Uint8Array][] => [0, 8].map((length) => [
    `${foreign ? "foreign" : "local"} detached ${length}-byte view`,
    () => {
      const view = foreign ? foreignBytes(length) : new Uint8Array(length);
      structuredClone(view.buffer, { transfer: [view.buffer] });
      return view;
    },
  ])),
  ["local out-of-bounds fixed view", () => {
    const buffer = new ArrayBuffer(8, { maxByteLength: 16 });
    const view = new Uint8Array(buffer, 4, 4);
    buffer.resize(2);
    return view;
  }],
  ["foreign out-of-bounds fixed view", foreignOob],
  ["out-of-bounds zero-length fixed view", () => {
    const buffer = new ArrayBuffer(8, { maxByteLength: 16 });
    const view = new Uint8Array(buffer, 4, 0);
    buffer.resize(2);
    return view;
  }],
];

const impostors: [string, () => Uint8Array][] = ["Float32Array", "BigInt64Array", "Uint8ClampedArray"].flatMap((name) => [
  [`local ${name}`, () => {
    const constructors = { Float32Array, BigInt64Array, Uint8ClampedArray };
    const value = new constructors[name as keyof typeof constructors](2);
    Object.setPrototypeOf(value, Uint8Array.prototype);
    return value as unknown as Uint8Array;
  }] as [string, () => Uint8Array],
  [`foreign ${name}`, runInNewContext(`() => Object.setPrototypeOf(new ${name}(2), Uint8Array.prototype)`) as () => Uint8Array] as [string, () => Uint8Array],
]);

describe.each(["row", "columnar"] as const)("%s byte input boundaries", (plan) => {
  test("preserves byte leaf paths for length and budget failures", () => {
    for (const [ir, wrap, rowPath, columnPath] of shapes) {
      const at = plan === "row" ? rowPath : columnPath;
      for (const [limits, message] of [
        [{ maxByteLength: 2 }, `${at}: bytes of 3 exceeds the codec limit`],
        [{ maxTotalBytes: 2 }, `${at}: 3 decoded bytes in this body exceed maxTotalBytes 2`],
      ] as const) {
        expect(() => compileIR(ir, { plan, limits }).encodeBody(wrap(new Uint8Array(3))))
          .toThrow(expect.objectContaining({ code: "limit", message }));
      }
    }
  });

  test.each([0, 1, 127, 128, 255, 256])("writes the %i-byte prefix and payload across writer capacity boundaries", (length) => {
    const value = Uint8Array.from({ length }, (_, i) => i & 255);
    const prefix = length < 128 ? [length] : [(length & 127) | 128, length >> 7];
    const codec = compileIR(bytes, { plan });
    expect(codec.encodeBody(value)).toEqual(new Uint8Array([...prefix, ...value]));
    expect(codec.decodeBody(codec.encodeBody(value))).toEqual(value);
  });

  test.each(unreadable)("rejects %s with a path and type code", (_, make) => {
    for (const [ir, wrap, rowPath, columnPath] of shapes) {
      const codec = compileIR(ir, { plan });
      for (const method of ["encode", "encodeBody"] as const) {
        expect(() => codec[method](wrap(make()))).toThrow(EncodeError);
        expect(() => codec[method](wrap(make()))).toThrow(expect.objectContaining({
          code: "type", message: `${plan === "row" ? rowPath : columnPath}: bytes buffer is detached or out of bounds`,
        }));
      }
    }
  });

  test.each(impostors)("rejects a %s wearing the Uint8Array prototype", (_, make) => {
    for (const [ir, wrap, rowPath, columnPath] of shapes) {
      const codec = compileIR(ir, { plan });
      expect(() => codec.encodeBody(wrap(make()))).toThrow(EncodeError);
      expect(() => codec.encodeBody(wrap(make()))).toThrow(expect.objectContaining({
        code: "type", message: `${plan === "row" ? rowPath : columnPath}: expected Uint8Array`,
      }));
    }
  });

  test.each(bytesSubclasses)("decodes through intrinsic input slots despite overridden %s", (_, make) => {
    const plain = new Uint8Array([1, 2, 3]);
    for (const [ir, wrap] of shapes) {
      const codec = compileIR(ir, { plan });
      const value = wrap(plain);
      expect(codec.decodeBody(make(codec.encodeBody(value)))).toEqual(value);
      expect(codec.decode(make(codec.encode(value)))).toEqual(value);
    }
  });

  test.each(unreadable)("rejects %s before decoding with header code", (_, make) => {
    for (const [ir] of shapes) {
      const codec = compileIR(ir, { plan });
      for (const method of ["decode", "decodeBody"] as const) {
        expect(() => codec[method](make())).toThrow(DecodeError);
        expect(() => codec[method](make())).toThrow(expect.objectContaining({ code: "header" }));
      }
    }
  });

  test("accepts empty readable views and rejects proxies without traps", () => {
    const buffer = new ArrayBuffer(8, { maxByteLength: 16 });
    const empty = new Uint8Array(buffer, 4, 0);
    const tracking = new Uint8Array(buffer);
    buffer.resize(0);
    for (const value of [tracking, new Uint8Array(), foreignBytes(0)]) {
      expect(compileIR(bytes, { plan }).encodeBody(value)).toEqual(new Uint8Array([0]));
      expect(compileIR({ kind: "literal", value: null }, { plan }).decodeBody(value)).toBeNull();
    }
    buffer.resize(8);
    expect(compileIR(bytes, { plan }).encodeBody(empty)).toEqual(new Uint8Array([0]));
    let traps = 0;
    const proxy = new Proxy(new Uint8Array(2), {
      get() { traps++; throw new Error("get"); },
      getPrototypeOf() { traps++; throw new Error("getPrototypeOf"); },
    });
    for (const [ir, wrap] of shapes) {
      expect(() => compileIR(ir, { plan }).encodeBody(wrap(proxy))).toThrow(expect.objectContaining({ code: "type" }));
    }
    expect(traps).toBe(0);
  });
});

test.each([...unreadable, ...impostors])("deflate returning %s fails with packed code at root and nested columns", (_, make) => {
  const strings: IRNode = { kind: "array", element: { kind: "struct", fields: [{ name: "s", type: { kind: "string" } }] } };
  const value = [{ s: "a".repeat(100) }];
  for (const nested of [false, true]) {
    const codec = compileIR(nested ? { kind: "struct", fields: [{ name: "rows", type: strings }] } : strings, {
      plan: "columnar", pack: { deflate: make, inflate: (data) => data },
    });
    for (const method of ["encode", "encodeBody"] as const) {
      expect(() => codec[method](nested ? { rows: value } : value)).toThrow(EncodeError);
      expect(() => codec[method](nested ? { rows: value } : value)).toThrow(expect.objectContaining({ code: "packed" }));
    }
  }
});

test("decoded bytes are independent copies of a Node Buffer input", () => {
  for (const plan of ["row", "columnar"] as const) {
    const codec = compileIR<{ data: Uint8Array }[]>(
      { kind: "array", element: { kind: "struct", fields: [{ name: "data", type: { kind: "bytes" } }] } }, { plan },
    );
    const input = Buffer.from(codec.encode([{ data: new Uint8Array([1, 2, 3]) }]));
    const decoded = codec.decode(input)[0]!.data;
    input.fill(0xff);
    expect(Object.getPrototypeOf(decoded)).toBe(Uint8Array.prototype);
    expect(decoded).toEqual(new Uint8Array([1, 2, 3]));
  }
});

test("an inflate hook's result is read by its real bytes", () => {
  const hooks = defaultPackHooks();
  class Overridden extends Uint8Array {
    override subarray(): Uint8Array<ArrayBuffer> { return Uint8Array.of(98); }
  }
  const ir: IRNode = { kind: "array", element: { kind: "struct", fields: [{ name: "s", type: { kind: "string" } }] } };
  const rows = Array.from({ length: 40 }, (_, i) => ({ s: `${"a".repeat(100)}${i}` }));
  const body = compileIR(ir, { plan: "columnar" }).encodeBody(rows);
  let inflations = 0;
  const codec = compileIR(ir, { plan: "columnar", pack: { inflate(data, max) {
    inflations++;
    return new Overridden(hooks.inflate!(data, max));
  } } });
  expect(codec.decodeBody(body)).toEqual(rows);
  expect(inflations).toBe(1);
});
