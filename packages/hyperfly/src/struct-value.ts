const objectToString = Object.prototype.toString;

/** A struct value is an object tagged "[object Object]": typed arrays, Map, Set, Date and boxed primitives are not. */
export function isStructValue(value: unknown): value is Record<string, unknown> {
  if (typeof value !== "object" || value === null) return false;
  try {
    return objectToString.call(value) === "[object Object]";
  } catch {
    return false;
  }
}
