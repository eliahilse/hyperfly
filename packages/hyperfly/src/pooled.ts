import { checkHeader, envelopeHeader } from "./envelope.js";
import { HyperflyError } from "./errors.js";
import type { IRNode } from "./ir.js";
import { DEFAULT_LIMITS, type Limits } from "./limits.js";
import { pooledDecoder, type PooledReadOptions } from "./pooled-reader.js";
import { pooledEncoder, type PooledWriteOptions } from "./pooled-writer.js";

export { DecodeError, EncodeError, FingerprintMismatchError, HyperflyError, type ErrorCode } from "./errors.js";
export type { Limits } from "./limits.js";
export type { PooledReadOptions } from "./pooled-reader.js";
export type { PooledWriteOptions } from "./pooled-writer.js";

/**
 * What a reader or writer needs of a codec: a build step runs `compileIR(ir, { plan: "pooled" })`, which checks the
 * schema, and keeps these two members of the result, for example as JSON. A codec itself fits as well.
 */
export interface PooledSchema {
  /**
   * The checked IR. Nothing of it is checked again here, and it must not change afterwards: a definition is read when its
   * first value comes.
   */
  readonly ir: object;
  /** The fingerprint of the pooled artifact of that IR, 32 hex characters; anything else is code `fingerprint`. */
  readonly fingerprint: string;
  /** The plan of a codec. One of another plan is code `options`: its fingerprint stands for other bytes. */
  readonly plan?: string;
}

interface LimitOptions {
  /** Resource caps; omitted entries use the defaults of `DEFAULT_LIMITS` (plan-pooled-v1 §7). */
  limits?: Partial<Limits>;
}

/** Options of `pooledReader`. */
export interface PooledReaderOptions extends LimitOptions, PooledReadOptions {}

/** Options of `pooledWriter`. */
export interface PooledWriterOptions extends LimitOptions, PooledWriteOptions {}

/**
 * Writes envelopes of one schema. It keeps one buffer, as large as its largest message. An `array` of `float64` or `int`
 * also takes a typed array of numbers and gives the bytes and errors of the plain array of the same numbers.
 */
export interface PooledWriter<T = unknown> {
  /** Encodes a value into a new envelope. */
  write(value: T): Uint8Array;
  /**
   * Encodes a value, asks `alloc` for a target of exactly that many bytes and copies the envelope into it, once.
   * Returns the number of bytes. `alloc` may grow a WebAssembly memory, which detaches the buffer it had: read
   * `memory.buffer` after the allocation, as in
   * `(size) => { const ptr = malloc(size); return new Uint8Array(memory.buffer, ptr, size); }`.
   */
  writeInto(value: T, alloc: (size: number) => Uint8Array): number;
}

function limitsOf(options: LimitOptions): Limits {
  const limits: Record<string, number> = { ...DEFAULT_LIMITS };
  for (const [key, value] of Object.entries(options.limits ?? {})) {
    if (value === undefined) continue;
    // a limit that is NaN or misspelled would be no limit at all
    if (!(limits[key]! >= 0 && Number.isSafeInteger(value) && value >= 0)) throw new HyperflyError("options", `limits.${key}: invalid`);
    limits[key] = value;
  }
  return limits as unknown as Limits;
}

function headerOf({ plan = "pooled", fingerprint }: PooledSchema): Uint8Array {
  if (plan !== "pooled") throw new HyperflyError("options", `schema: has plan ${plan}, not pooled`);
  return envelopeHeader(fingerprint);
}

/** Compiles a reader of envelopes: it checks the header and fingerprint, then decodes the complete body. */
export function pooledReader<T = unknown>(schema: PooledSchema, options: PooledReaderOptions = {}): (bytes: Uint8Array) => T {
  const decode = pooledDecoder(schema.ir as IRNode, limitsOf(options), options);
  const header = headerOf(schema);
  return (bytes) => {
    checkHeader(bytes, header);
    return decode(bytes, header.length) as T;
  };
}

/** Compiles a writer of envelopes. */
export function pooledWriter<T = unknown>(schema: PooledSchema, options: PooledWriterOptions = {}): PooledWriter<T> {
  const encode = pooledEncoder(schema.ir as IRNode, limitsOf(options), options, headerOf(schema));
  return {
    write: (value) => encode(value, (message) => message.slice()),
    writeInto: (value, alloc) => encode(value, (message) => {
      alloc(message.length).set(message);
      return message.length;
    }),
  };
}
