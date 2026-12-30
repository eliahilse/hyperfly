import type { Codec } from "../src/index.js";
import type { PooledSchema } from "../src/pooled.js";

export { CodecRegistry, compileIR, DecodeError, EncodeError } from "../src/index.js";

/** What a build step keeps of a codec for the browser: plain JSON. */
export function loadableIR(codec: Codec): PooledSchema {
  return JSON.parse(JSON.stringify({ ir: codec.ir, fingerprint: codec.fingerprint })) as PooledSchema;
}
