import { describe, expect, test } from "bun:test";
import { decodeResponse, encodeFor, negotiate } from "../src/http.js";
import { CodecRegistry, compileIR, DecodeError, EncodeError, loadableIR } from "./pooled-support.js";
import { pooledReader, pooledWriter } from "../src/pooled.js";
import { disguise, mulberry32, randomIR, randomValue } from "./pooled-random.js";

/**
 * Properties over seeded random schemas of the pooled plan. HYPERFLY_FUZZ_SECONDS=<n> runs the damage loop for n seconds,
 * seeded by HYPERFLY_FUZZ_SEED or the clock; a failure names its seed.
 */
const SCHEMAS = 400;
const VALUES = 4;

const hex = (bytes: Uint8Array): string => Buffer.from(bytes).toString("hex");

describe("pooled round trips", () => {
  test("every encoder and decoder agrees on every value, however the host holds it", () => {
    const kinds = new Set<string>();
    for (let seed = 0; seed < SCHEMAS; seed++) {
      const rng = mulberry32(seed);
      const ir = randomIR(rng);
      const codec = compileIR(ir, { plan: "pooled" });
      // what a build step would keep, after a trip through JSON
      const schema = loadableIR(codec);
      const writer = pooledWriter(schema);
      const read = pooledReader(schema);
      JSON.stringify(ir, (key, value: unknown) => {
        if (key === "kind") kinds.add(value as string);
        return value;
      });
      for (let i = 0; i < VALUES; i++) {
        const value = randomValue(ir, rng);
        const bytes = codec.encode(value);
        const context = `seed ${seed}.${i} ${hex(bytes)}`;
        expect(hex(writer.write(value)), context).toBe(hex(bytes));
        expect(hex(writer.write(disguise(ir, value, rng))), `${context} disguised`).toBe(hex(bytes));
        let target: Uint8Array = new Uint8Array();
        expect(writer.writeInto(value, (size) => (target = new Uint8Array(size)))).toBe(bytes.length);
        expect(hex(target), context).toBe(hex(bytes));
        expect(Bun.deepEquals(codec.decode(bytes), value, true), context).toBe(true);
        expect(Bun.deepEquals(read(bytes), value, true), context).toBe(true);
        expect(hex(codec.encode(read(bytes))), context).toBe(hex(bytes));
      }
    }
    expect(kinds.size).toBe(16);
  });

  test("the JSON fallback gives the same value, bytes at every depth included", () => {
    for (let seed = 0; seed < SCHEMAS; seed++) {
      const rng = mulberry32(seed);
      const ir = randomIR(rng);
      const registry = new CodecRegistry([compileIR(ir, { plan: "pooled" })]);
      const value = randomValue(ir, rng);
      const { body } = encodeFor(negotiate(null, registry), value);
      const decoded = decodeResponse("application/json", body, registry) as { value: unknown };
      expect(Bun.deepEquals(decoded.value, value, true), `seed ${seed} ${body as string}`).toBe(true);
    }
  });
});

describe("pooled damage", () => {
  const seconds = Number(process.env.HYPERFLY_FUZZ_SECONDS ?? 0);

  /** A damaged body gives a DecodeError or a value that encodes and decodes to itself. */
  function check(seed: number, budget: number): number {
    const rng = mulberry32(seed);
    const ir = randomIR(rng);
    const codec = compileIR(ir, { plan: "pooled" });
    const body = codec.encodeBody(randomValue(ir, rng));
    let accepted = 0;
    const attempt = (damaged: Uint8Array): void => {
      const context = `seed ${seed} body ${hex(damaged)}`;
      let value: unknown;
      try {
        value = codec.decodeBody(damaged);
      } catch (error) {
        if (error instanceof DecodeError) return;
        throw new Error(`${context}: not a DecodeError`, { cause: error });
      }
      accepted++;
      let again: Uint8Array;
      try {
        again = codec.encodeBody(value);
      } catch (error) {
        // merging equal strings can shorten a body below what its byte budget needs
        if (error instanceof EncodeError && error.code === "limit") return;
        throw new Error(`${context}: decoded to a value that does not encode`, { cause: error });
      }
      if (!Bun.deepEquals(codec.decodeBody(again), value, true)) throw new Error(`${context}: not stable`);
    };
    for (let i = 0; i < budget; i++) attempt(body.subarray(0, Math.floor(rng() * body.length)));
    for (let i = 0; i < budget; i++) {
      const damaged = body.slice();
      for (let flips = 1 + Math.floor(rng() * 3); flips > 0; flips--) damaged[Math.floor(rng() * damaged.length)]! ^= 1 << Math.floor(rng() * 8);
      attempt(damaged);
    }
    for (let i = 0; i < budget; i++) attempt(Uint8Array.from({ length: 4 + Math.floor(rng() * 20) }, () => Math.floor(rng() * (rng() < 0.5 ? 8 : 256))));
    return accepted;
  }

  test("cut, flipped and random bodies give a typed error or a clean value", () => {
    let accepted = 0;
    if (seconds > 0) {
      const first = Number(process.env.HYPERFLY_FUZZ_SEED ?? Date.now() % 2 ** 31);
      const end = Date.now() + seconds * 1000;
      let seed = first;
      for (; Date.now() < end; seed++) accepted += check(seed, 60);
      console.log(`pooled fuzz seeds ${first} to ${seed}: ${accepted} damaged bodies decoded`);
    } else for (let seed = 0; seed < SCHEMAS; seed++) accepted += check(seed, 25);
    // the test means nothing if every body fails
    expect(accepted).toBeGreaterThan(100);
  }, seconds * 1000 + 20_000);

  test("a damaged envelope never reaches the body", () => {
    const codec = compileIR({ kind: "string" }, { plan: "pooled" });
    const read = pooledReader(loadableIR(codec));
    const bytes = codec.encode("text");
    for (let i = 0; i < 19; i++) {
      const damaged = bytes.slice();
      damaged[i]! ^= 1;
      const code = i < 3 ? "header" : "fingerprint";
      expect(() => read(damaged)).toThrow(expect.objectContaining({ code }));
      expect(() => codec.decode(damaged)).toThrow(expect.objectContaining({ code }));
      expect(() => read(bytes.subarray(0, i))).toThrow(expect.objectContaining({ code: "header" }));
    }
  });
});
