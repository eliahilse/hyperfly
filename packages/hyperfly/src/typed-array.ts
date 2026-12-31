/** The intrinsic getters see a value's internal slots, so neither a subclass nor another realm can misreport it. */
const TYPED_ARRAY_PROTOTYPE = Object.getPrototypeOf(Uint8Array.prototype) as object;
const intrinsicGetter = (name: PropertyKey) => Object.getOwnPropertyDescriptor(TYPED_ARRAY_PROTOTYPE, name)!.get!;
// marked pure so that a bundle holds only the getters it uses
const typedArrayTag = /* @__PURE__ */ intrinsicGetter(Symbol.toStringTag);
const typedArrayByteLength = /* @__PURE__ */ intrinsicGetter("byteLength");
const typedArrayLength = /* @__PURE__ */ intrinsicGetter("length");
const typedArrayBuffer = /* @__PURE__ */ intrinsicGetter("buffer");
const typedArrayByteOffset = /* @__PURE__ */ intrinsicGetter("byteOffset");
const typedArraySet = /* @__PURE__ */ (() => Uint8Array.prototype.set)();
const empty = /* @__PURE__ */ new Uint8Array(0);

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

/** The real length of a typed array of numbers of any realm, or undefined for a detached one and for any other value. */
export function numbersLengthOf(value: unknown): number | undefined {
  try {
    // the getter throws for a value without the slots, and the constructor for a detached buffer, which has length zero
    const length = (typedArrayLength.call(value) as number) || new Uint8Array(value as Uint8Array).length;
    // BigInt64Array and BigUint64Array hold no numbers
    return (typedArrayTag.call(value) as string).startsWith("Big") ? undefined : length;
  } catch {
    return undefined;
  }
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
