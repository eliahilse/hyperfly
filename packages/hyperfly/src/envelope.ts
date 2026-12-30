import { DecodeError, FingerprintMismatchError } from "./errors.js";

/** Envelope magic bytes `0x68 0x66` (wire-v0 §2). */
export const MAGIC = /* @__PURE__ */ new Uint8Array([0x68, 0x66]);
/** Wire major stored in the envelope and canonical artifact: 1 (wire-v0 §2, wire-v0 §5). */
export const WIRE_VERSION = 1;
/** Envelope header length in bytes, including the 16-byte fingerprint (wire-v0 §2). */
export const HEADER_SIZE = 19;

export function toHex(bytes: Uint8Array): string {
  let out = "";
  for (const b of bytes) out += b.toString(16).padStart(2, "0");
  return out;
}

/** The header of every envelope written under a fingerprint of 32 hex characters. */
export function envelopeHeader(fingerprint: string): Uint8Array {
  const header = new Uint8Array(HEADER_SIZE);
  header.set(MAGIC);
  header[2] = WIRE_VERSION;
  for (let i = 3; i < HEADER_SIZE; i++) header[i] = parseInt(fingerprint.slice(i * 2 - 6, i * 2 - 4), 16);
  return header;
}

/** Checks the header of an envelope against the fingerprint and returns a view of its body. */
export function openEnvelope(bytes: Uint8Array, fingerprint: string): Uint8Array {
  if (bytes.length < HEADER_SIZE) throw new DecodeError("header", "shorter than envelope header");
  if (bytes[0] !== MAGIC[0] || bytes[1] !== MAGIC[1]) throw new DecodeError("header", "bad magic");
  if (bytes[2] !== WIRE_VERSION) throw new DecodeError("header", `unsupported wire major ${bytes[2]}`);
  const actual = toHex(bytes.subarray(3, HEADER_SIZE));
  if (actual !== fingerprint) throw new FingerprintMismatchError(fingerprint, actual);
  return bytes.subarray(HEADER_SIZE);
}
