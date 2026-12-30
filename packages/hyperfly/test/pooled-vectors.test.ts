import { describe, expect, test } from "bun:test";
import vectors from "../../../spec/vectors/pooled.json" with { type: "json" };
import { compileIR, HyperflyError, serializeArtifact, validateIR, type IRNode, type Limits } from "../src/index.js";
import { fingerprintOf, toHex } from "../src/canonical.js";
import { pooledReader, pooledWriter } from "../src/pooled.js";
import { loadableIR } from "./pooled-support.js";
import { fromHex, revive } from "./vector-values.js";

/** `{"$utf16": [units]}` is a string JSON cannot spell, `{"$entries": [[key, value]]}` a map with such keys. */
function host(value: unknown): unknown {
  if (Array.isArray(value)) return value.map(host);
  if (typeof value !== "object" || value === null) return value;
  const { $utf16, $entries } = value as { $utf16?: number[]; $entries?: [unknown, unknown][] };
  if ($utf16) return String.fromCharCode(...$utf16);
  if ($entries) return Object.fromEntries($entries.map(([key, item]) => [host(key), host(item)]));
  if ("$bytes" in value) return revive(value);
  return Object.fromEntries(Object.entries(value).map(([key, item]) => [key, host(item)]));
}

interface Row {
  name: string;
  ir: unknown;
  limits?: Partial<Limits>;
}

/** Both ways to the engine: the codec of compileIR, and the entry point with what a build step keeps. */
function both(row: Row) {
  const codec = compileIR(row.ir as IRNode, { plan: "pooled", limits: row.limits });
  const schema = loadableIR(codec);
  const head = fromHex(`686601${codec.fingerprint}`);
  const read = pooledReader(schema, { limits: row.limits });
  const writer = pooledWriter(schema, { limits: row.limits });
  return {
    codec,
    encode: [(value: unknown) => codec.encodeBody(value), (value: unknown) => writer.write(value).subarray(head.length)],
    decode: [(body: Uint8Array) => codec.decodeBody(body), (body: Uint8Array) => read(new Uint8Array([...head, ...body]))],
  };
}

function expectCode(run: () => unknown, code: string): void {
  try {
    run();
  } catch (error) {
    expect(error).toBeInstanceOf(HyperflyError);
    expect((error as HyperflyError).code as string).toBe(code);
    return;
  }
  throw new Error(`expected an error ${code}`);
}

describe("pooled vectors: valid", () => {
  for (const row of vectors.valid) {
    test(row.name, () => {
      const { codec, encode, decode } = both(row as Row);
      expect(codec.fingerprint).toBe(row.fingerprint);
      const value = host(row.value);
      for (const run of encode) expect(toHex(run(value))).toBe(row.hex);
      for (const run of decode) expect(Bun.deepEquals(run(fromHex(row.hex)), value, true)).toBe(true);
    });
  }
});

describe("pooled vectors: invalid decode", () => {
  for (const row of vectors.invalidDecode) {
    test(row.name, () => {
      for (const run of both(row as Row).decode) expectCode(() => run(fromHex(row.hex)), row.error);
    });
  }
});

describe("pooled vectors: invalid encode", () => {
  for (const row of vectors.invalidEncode) {
    test(row.name, () => {
      for (const run of both(row as Row).encode) expectCode(() => run(host(row.value)), row.error);
    });
  }
});

describe("pooled vectors: valid IR", () => {
  for (const row of vectors.validIR) {
    test(row.name, () => {
      const canonical = serializeArtifact(row.ir as IRNode, "pooled");
      expect(canonical).toBe(row.canonical);
      expect(toHex(fingerprintOf(canonical))).toBe(row.fingerprint);
      expect(compileIR(row.ir as IRNode, { plan: "pooled" }).artifact).toBe(row.canonical);
    });
  }
});

describe("pooled vectors: invalid IR", () => {
  for (const row of vectors.invalidIR) {
    test(row.name, () => {
      expectCode(() => validateIR(row.ir as IRNode, "$", "pooled"), row.error);
      expectCode(() => compileIR(row.ir as IRNode, { plan: "pooled" }), row.error);
    });
  }
});
