import { DecodeError, FingerprintMismatchError, HyperflyError } from "./errors.js";

/** Envelope magic bytes `0x68 0x66` (wire-v0 §2). */
export const MAGIC = /* @__PURE__ */ new Uint8Array([0x68, 0x66]);
/** Wire major stored in the envelope and canonical artifact: 1 (wire-v0 §2, wire-v0 §5). */
export const WIRE_VERSION = 1;
/** Envelope header length in bytes, including the 16-byte fingerprint (wire-v0 §2). */
export const HEADER_SIZE = 19;

export function toHex(bytes: Uint8Array): string {
  return Array.from(bytes, (byte) => byte.toString(16).padStart(2, "0")).join("");
}

/** The header of every envelope written under a fingerprint; one that is not 32 hex characters is code `fingerprint`. */
export function envelopeHeader(fingerprint: string): Uint8Array {
  if (!/^[0-9a-f]{32}$/i.test(fingerprint)) throw new HyperflyError("fingerprint", "fingerprint is not 32 hex characters");
  return Uint8Array.from(`686601${fingerprint}`.match(/../g)!, (byte) => parseInt(byte, 16));
}

/** Checks that an envelope starts with the header of its codec. */
export function checkHeader(bytes: Uint8Array, header: Uint8Array): void {
  for (let i = 0; i < HEADER_SIZE; i++) {
    if (bytes[i] === header[i]) continue;
    if (bytes.length < HEADER_SIZE) throw new DecodeError("header", "shorter than envelope header");
    if (i < 3) throw new DecodeError("header", "bad magic or wire major");
    throw new FingerprintMismatchError(toHex(header.subarray(3)), toHex(bytes.subarray(3, HEADER_SIZE)));
  }
}
