/** Local encode and decode resource policy; each value must be a non-negative safe integer (wire-v0 §6). */
export interface Limits {
  /** Maximum enclosing struct, array and nullable nodes. Default: 64 (wire-v0 §6). */
  maxDepth: number;
  /** Maximum elements in one fixed or variable array. Default: 2^24 (wire-v0 §6). */
  maxItems: number;
  /** Maximum bytes per string/bytes value, packed blob or declared inflated total; schema literals and enum members are not capped. Default: 2^28 (wire-v0 §6). */
  maxByteLength: number;
  /**
   * Caps array counts at maxAmplification * (remaining bytes + 1) and the body item
   * budget at maxAmplification * (body length + 1). Row arrays with nonzero-bit
   * elements use the stricter remaining-bit bound for their counts. Default: 32 (wire-v0 §6).
   */
  maxAmplification: number;
  /** Maximum sum of every array count in one body, nested and sibling arrays alike. Default: 2^24 (wire-v0 §6). */
  maxTotalItems: number;
  /**
   * Maximum sum of decoded bytes of every string and bytes value in one body, including
   * literals, enum members and profile reconstructions. Default: 2^26 (wire-v0 §6).
   */
  maxTotalBytes: number;
  /** Caps one body's decoded bytes at maxByteAmplification * (body length + 1). Default: 64 (wire-v0 §6). */
  maxByteAmplification: number;
}

/** Frozen default resource policy for encoders and decoders (wire-v0 §6). */
export const DEFAULT_LIMITS: Readonly<Limits> = Object.freeze({
  maxDepth: 64,
  maxItems: 2 ** 24,
  maxByteLength: 2 ** 28,
  maxAmplification: 32,
  maxTotalItems: 2 ** 24,
  maxTotalBytes: 2 ** 26,
  maxByteAmplification: 64,
});
