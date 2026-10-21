/** The intrinsic getters see a value's internal slots, so neither a subclass nor another realm can misreport it. */
const TYPED_ARRAY_PROTOTYPE = Object.getPrototypeOf(Uint8Array.prototype) as object;
const typedArrayTag = Object.getOwnPropertyDescriptor(TYPED_ARRAY_PROTOTYPE, Symbol.toStringTag)!.get!;
const typedArrayByteLength = Object.getOwnPropertyDescriptor(TYPED_ARRAY_PROTOTYPE, "byteLength")!.get!;
const typedArrayBuffer = Object.getOwnPropertyDescriptor(TYPED_ARRAY_PROTOTYPE, "buffer")!.get!;
const typedArrayByteOffset = Object.getOwnPropertyDescriptor(TYPED_ARRAY_PROTOTYPE, "byteOffset")!.get!;
const typedArraySet = Uint8Array.prototype.set;
const empty = new Uint8Array(0);

/** Whether `value` is a Uint8Array of any realm, subclasses included. */
export function isUint8Array(value: unknown): value is Uint8Array {
  return typedArrayTag.call(value) === "Uint8Array";
}

/** The real byte length of a value `isUint8Array` accepted, zero for detached/OOB views. */
export function byteLengthOf(value: Uint8Array): number {
  return typedArrayByteLength.call(value) as number;
}

/** Validate a zero-length view: intrinsic set rejects detached/OOB views without user calls. */
export function checkEmptyBytes(value: Uint8Array): void {
  typedArraySet.call(empty, value, 0);
}

/** A plain, copy-free view of real Uint8Array input; other input retains its existing behavior. */
export function plainBytes(value: Uint8Array): Uint8Array {
  if (!isUint8Array(value)) return value;
  const length = byteLengthOf(value);
  if (length === 0) checkEmptyBytes(value);
  return new Uint8Array(typedArrayBuffer.call(value) as ArrayBuffer, typedArrayByteOffset.call(value) as number, length);
}

/** Copy internal bytes, ignoring subclass accessors, iterators and methods in either realm. */
export function copyBytes(target: Uint8Array, source: Uint8Array, offset: number): void {
  typedArraySet.call(target, source, offset);
}
