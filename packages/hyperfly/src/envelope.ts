import { DecodeError, FingerprintMismatchError } from "./errors.js";

/** Envelope magic bytes `0x68 0x66` (wire-v0 §2). */
export const MAGIC = /* @__PURE__ */ new Uint8Array([0x68, 0x66]);
/** Wire major stored in the envelope and canonical artifact: 1 (wire-v0 §2, wire-v0 §5). */
export const WIRE_VERSION = 1;
/** Envelope header length in bytes, including the 16-byte fingerprint (wire-v0 §2). */
export const HEADER_SIZE = 19;

export function toHex(bytes: Uint8Array): string {
  return Array.from(bytes, (byte) => byte.toString(16).padStart(2, "0")).join("");
}

/** Magic and wire major in hex, in front of the fingerprint. */
const PREFIX = "686601";

/** The header of every envelope written under a fingerprint of 32 hex characters. */
export function envelopeHeader(fingerprint: string): Uint8Array {
  return Uint8Array.from((PREFIX + fingerprint).match(/../g)!, (byte) => parseInt(byte, 16));
}

/** Checks the header of an envelope against the fingerprint and returns a view of its body. */
export function openEnvelope(bytes: Uint8Array, fingerprint: string): Uint8Array {
  const header = toHex(bytes.subarray(0, HEADER_SIZE));
  if (bytes.length < HEADER_SIZE) throw new DecodeError("header", "shorter than envelope header");
  if (!header.startsWith(PREFIX)) throw new DecodeError("header", "bad magic or wire major");
  const actual = header.slice(PREFIX.length);
  if (actual !== fingerprint) throw new FingerprintMismatchError(fingerprint, actual);
  return bytes.subarray(HEADER_SIZE);
}
