import { HyperflyError, isInstance } from "./errors.js";
import { checkIRNesting } from "./nesting.js";
import { INT_MAX, INT_MIN } from "./varint.js";

/** Constant encoded without payload bytes; numeric literals must be safe integers (wire-v0 §4.2). */
export type LiteralValue = string | number | boolean | null;

/**
 * Portable schema nodes whose declared order and bounds are part of the artifact (wire-v0 §4).
 * `union`, `oneOf`, `map`, `json`, `defs` and `ref` need the `pooled` plan (plan-pooled-v1 §4).
 */
export type IRNode =
  /** Boolean encoded as one byte, zero or one (wire-v0 §4.1). */
  | { kind: "bool" }
  /** Safe integer with optional inclusive bounds; a declared minimum selects offset encoding (wire-v0 §4.4). */
  | { kind: "int"; min?: number; max?: number }
  /** Finite binary64 value; encoding canonicalizes negative zero (wire-v0 §4.5). */
  | { kind: "float64" }
  /** Strict UTF-8 text with a byte-length prefix (wire-v0 §4.6). */
  | { kind: "string" }
  /** Raw bytes with a length prefix (wire-v0 §4.7). */
  | { kind: "bytes" }
  /** Exact schema constant with no body bytes (wire-v0 §4.2). */
  | { kind: "literal"; value: LiteralValue }
  /** Non-empty, unique string members indexed in declaration order (wire-v0 §4.3). */
  | { kind: "enum"; members: readonly string[] }
  /** Null marker or an inner value; nullable or null-literal inner nodes are invalid (wire-v0 §4.9). */
  | { kind: "nullable"; inner: IRNode }
  /** Repeated elements; an optional non-negative safe-integer length fixes the count and omits its prefix (wire-v0 §4.8). */
  | { kind: "array"; element: IRNode; length?: number }
  /** Named fields in declaration order, with presence and null bitmaps as needed (wire-v0 §4.10). */
  | { kind: "struct"; fields: readonly IRField[] }
  /** One of several structs, told apart by the string field `tag` that names the variant (plan-pooled-v1 §4.1). */
  | { kind: "union"; tag: string; variants: readonly IRNamed[] }
  /** One of several types told apart by the host type of the value alone (plan-pooled-v1 §4.2). */
  | { kind: "oneOf"; variants: readonly IRNode[] }
  /** String keys with one type of value; the order of entries carries no meaning (plan-pooled-v1 §4.3). */
  | { kind: "map"; value: IRNode }
  /** Any JSON value (plan-pooled-v1 §4.4). */
  | { kind: "json" }
  /** Definitions a `ref` can name, for types that contain themselves; only at the root (plan-pooled-v1 §4.5). */
  | { kind: "defs"; defs: readonly IRNamed[]; root: IRNode }
  /** The definition of that name (plan-pooled-v1 §4.5). */
  | { kind: "ref"; name: string };

/** Named node: a variant of a `union`, whose type is a struct, or a definition of `defs` (plan-pooled-v1 §4). */
export interface IRNamed {
  /** Unique, non-empty Unicode name. */
  name: string;
  /** Encoding of the variant or definition. */
  type: IRNode;
}

/** Ordered struct field with optional presence and null flags (wire-v0 §4.10). */
export interface IRField {
  /** Unique, non-empty Unicode name; `__proto__` and decimal array-index keys are invalid. */
  name: string;
  /** Encoding of a present, non-null field value. */
  type: IRNode;
  /** Permits an absent or undefined field and adds a presence bit. Default: false. */
  optional?: boolean;
  /** Permits null and adds a null bit instead of a nullable-node marker. Default: false. */
  nullable?: boolean;
}

function fail(path: string, message: string): never {
  throw new HyperflyError("ir", `${path}: ${message}`);
}

/** Message text for an untrusted JSON value, without calling any method it may carry. */
export function describeValue(v: unknown): string {
  if (Array.isArray(v)) return "an array";
  if (typeof v === "object" && v !== null) return "an object";
  return String(v);
}

/** Runs fn, reporting a call-stack overflow on deeply nested untrusted input as invalid IR. */
export function withinStack<T>(fn: () => T): T {
  try {
    return fn();
  } catch (e) {
    // untrusted JSON can nest deeper than the host stack; that is invalid IR, not a crash
    if (isInstance(e, RangeError)) throw new HyperflyError("ir", "IR or profile nesting exceeds the call stack");
    throw e;
  }
}

function isObject(v: unknown): boolean {
  return typeof v === "object" && v !== null && !Array.isArray(v);
}

function isSafeInt(v: unknown): v is number {
  return typeof v === "number" && Number.isSafeInteger(v);
}

export function hasLoneSurrogate(s: string): boolean {
  for (let i = 0; i < s.length; i++) {
    const c = s.charCodeAt(i);
    if (c >= 0xd800 && c <= 0xdbff) {
      const next = s.charCodeAt(i + 1);
      if (!(next >= 0xdc00 && next <= 0xdfff)) return true;
      i++;
    } else if (c >= 0xdc00 && c <= 0xdfff) {
      return true;
    }
  }
  return false;
}

function checkString(v: string, path: string, what: string): void {
  if (hasLoneSurrogate(v)) fail(path, `${what} contains a lone surrogate and has no portable encoding`);
}

const ARRAY_INDEX = /^(0|[1-9][0-9]*)$/;

/** Field names must survive as insertion-ordered object keys in every host language. */
function checkFieldName(name: string, path: string): void {
  if (name === "__proto__") fail(path, 'field name "__proto__" is not portable');
  if (ARRAY_INDEX.test(name) && Number(name) < 0xffffffff) {
    fail(path, `field name "${name}" is an array index and would reorder as an object key`);
  }
}

const NODE_KEYS: Record<string, readonly string[]> = {
  bool: ["kind"],
  int: ["kind", "min", "max"],
  float64: ["kind"],
  string: ["kind"],
  bytes: ["kind"],
  literal: ["kind", "value"],
  enum: ["kind", "members"],
  nullable: ["kind", "inner"],
  array: ["kind", "element", "length"],
  struct: ["kind", "fields"],
};

/** The kinds of plan-pooled-v1 §4; row and columnar report them as unknown. */
const POOLED_KEYS: Record<string, readonly string[]> = {
  ...NODE_KEYS,
  union: ["kind", "tag", "variants"],
  oneOf: ["kind", "variants"],
  map: ["kind", "value"],
  json: ["kind"],
  defs: ["kind", "defs", "root"],
  ref: ["kind", "name"],
};

const FIELD_KEYS: readonly string[] = ["name", "type", "optional", "nullable"];
const NAMED_KEYS: readonly string[] = ["name", "type"];

function checkKeys(value: object, allowed: readonly string[], path: string): void {
  for (const key of Object.keys(value)) {
    if (!allowed.includes(key)) fail(path, `unknown key ${key}`);
  }
}

/**
 * Validates closed IR shapes, portable names, bounds and artifact nesting; throws code `ir` (wire-v0 §4).
 * The kinds of plan-pooled-v1 §4 are valid only with `plan` `pooled`, which adds the rules of its §5. Default: `row`.
 */
export function validateIR(node: IRNode, path = "$", plan: "row" | "columnar" | "pooled" = "row"): void {
  checkIRNesting(node);
  withinStack(() => (plan === "pooled" ? checkPooled(node, path) : checkNode(node, path)));
}

/** What the rules of plan-pooled-v1 need beyond one node. They run once the shape of the whole IR is known to be sound. */
interface PooledScope {
  readonly defs: ReadonlyMap<string, IRNode>;
  /** Names the `ref` nodes of the tree being checked use. */
  refs: Set<string>;
  /** Every array element with the path of its array, for the payload rule of §5. */
  readonly arrays: [IRNode, string][];
  /** Field names per struct, so that a definition many variants share is read once. */
  readonly fields: Map<IRNode, ReadonlySet<string>>;
  /** Checks that look through a `ref`. */
  readonly later: (() => void)[];
}

function checkPooled(ir: IRNode, path: string): void {
  if (!isObject(ir)) fail(path, "IR node must be an object");
  const defs = new Map<string, IRNode>();
  const scope: PooledScope = { defs, refs: new Set(), arrays: [], fields: new Map(), later: [] };
  if (ir.kind === "defs") checkDefs(ir, path, defs, scope);
  else checkNode(ir, path, scope);
  for (const check of scope.later) check();
  const payload = solve(defs, payloadWhen);
  for (const [element, at] of scope.arrays) {
    let some = false;
    payloadWhen(element, () => { some = true; }, (name, holds) => { if (payload.has(name)) holds(); });
    if (!some) fail(at, "array elements must have a payload: an array of constants says nothing but its length");
  }
}

function checkDefs(ir: Extract<IRNode, { kind: "defs" }>, path: string, defs: Map<string, IRNode>, scope: PooledScope): void {
  checkKeys(ir, POOLED_KEYS.defs!, path);
  checkNamed(ir.defs, path, "definition");
  for (const { name, type } of ir.defs) defs.set(name, type);
  const used = new Map<string, Set<string>>();
  for (const { name, type } of ir.defs) {
    if (isObject(type) && type.kind === "ref") fail(`<${name}>`, "a definition must not be a ref");
    scope.refs = new Set();
    checkNode(type, `<${name}>`, scope);
    used.set(name, scope.refs);
  }
  const reached = (scope.refs = new Set());
  checkNode(ir.root, path, scope);
  // a Set yields what is added while it is iterated, so this follows refs of refs
  for (const name of reached) for (const next of used.get(name)!) reached.add(next);
  const finite = solve(defs, finiteWhen);
  for (const name of defs.keys()) {
    if (!reached.has(name)) fail(`<${name}>`, "definition is not reachable from root");
    if (!finite.has(name)) fail(`<${name}>`, "definition is not finite: every value of it contains another one");
  }
}

/** The shape shared by the variants of a `union` and by `defs`: a non-empty list of uniquely named nodes. */
function checkNamed(list: readonly IRNamed[], path: string, what: string): void {
  if (!Array.isArray(list)) fail(path, `${what}s must be an array`);
  if (list.length === 0) fail(path, `needs at least one ${what}`);
  const seen = new Set<string>();
  for (const entry of list) {
    if (!isObject(entry)) fail(path, `${what}s must be objects`);
    checkKeys(entry, NAMED_KEYS, path);
    if (typeof entry.name !== "string" || entry.name.length === 0) fail(path, `${what} names must be non-empty strings`);
    checkString(entry.name, path, `${what} name`);
    if (seen.has(entry.name)) fail(path, `duplicate ${what} "${entry.name}"`);
    seen.add(entry.name);
  }
}

type Rule = (node: IRNode, holds: () => void, onRef: (name: string, holds: () => void) => void) => void;

/**
 * The definitions a rule holds for: the least fixed point over their refs. Each node is visited once and refs are
 * followed by a queue, so a hostile artifact costs time linear in its size and no stack.
 */
function solve(defs: ReadonlyMap<string, IRNode>, rule: Rule): Set<string> {
  const found = new Set<string>();
  const waiting = new Map<string, (() => void)[]>();
  const onRef = (name: string, holds: () => void): void => {
    if (found.has(name)) holds();
    else if (waiting.has(name)) waiting.get(name)!.push(holds);
    else waiting.set(name, [holds]);
  };
  const queue: string[] = [];
  for (const [name, type] of defs) rule(type, () => queue.push(name), onRef);
  for (const name of queue) {
    if (found.has(name)) continue;
    found.add(name);
    for (const holds of waiting.get(name) ?? []) holds();
  }
  return found;
}

/** Spec §4.5: some value of the node ends. */
const finiteWhen: Rule = (node, holds, onRef) => {
  switch (node.kind) {
    case "ref":
      return onRef(node.name, holds);
    case "array":
      return node.length ? finiteWhen(node.element, holds, onRef) : holds();
    case "struct": {
      const needed = node.fields.filter((f) => !f.optional && !f.nullable);
      let left = needed.length;
      if (left === 0) return holds();
      for (const f of needed) finiteWhen(f.type, () => { if (--left === 0) holds(); }, onRef);
      return;
    }
    case "union":
    case "oneOf": {
      let once = false;
      const first = (): void => {
        if (!once) holds();
        once = true;
      };
      for (const v of node.variants) finiteWhen("type" in v ? v.type : v, first, onRef);
      return;
    }
    default:
      return holds();
  }
};

/** Spec §5: some value of the node costs at least one byte. Arrays with elements do, since their element must. */
const payloadWhen: Rule = (node, holds, onRef) => {
  switch (node.kind) {
    case "literal":
      return;
    case "ref":
      return onRef(node.name, holds);
    case "array":
      return node.length === 0 ? undefined : holds();
    case "struct":
      for (const f of node.fields) {
        if (f.optional || f.nullable) return holds();
        payloadWhen(f.type, holds, onRef);
      }
      return;
    default:
      return holds();
  }
};

/** The node a value is encoded as: the definition behind a `ref`, else the node itself (plan-pooled-v1 §4.5). */
export function resolveRef(node: IRNode, defs: ReadonlyMap<string, IRNode>): IRNode {
  return node.kind === "ref" ? defs.get(node.name)! : node;
}

/** Whether null is a value of the node itself, looking through a `ref` (plan-pooled-v1 §3). */
export function admitsNull(node: IRNode, defs: ReadonlyMap<string, IRNode>): boolean {
  node = resolveRef(node, defs);
  return node.kind === "nullable" || node.kind === "json" || (node.kind === "literal" && node.value === null);
}

/** Host types a `oneOf` can tell apart (plan-pooled-v1 §4.2). */
export type ValueClass = "boolean" | "number" | "string" | "bytes" | "array" | "object";

/** The class of host values a node encodes, or undefined for a node that has none (plan-pooled-v1 §4.2). */
export function valueClass(node: IRNode, defs: ReadonlyMap<string, IRNode>): ValueClass | undefined {
  node = resolveRef(node, defs);
  switch (node.kind) {
    case "bool":
      return "boolean";
    case "int":
    case "float64":
      return "number";
    case "literal":
      return node.value === null ? undefined : (typeof node.value as ValueClass);
    case "enum":
      return "string";
    case "string":
    case "bytes":
    case "array":
      return node.kind;
    case "struct":
    case "union":
    case "map":
      return "object";
    default:
      return undefined;
  }
}

function checkNode(node: IRNode, path: string, scope?: PooledScope): void {
  if (!isObject(node)) fail(path, "IR node must be an object");
  const keys = scope ? POOLED_KEYS : NODE_KEYS;
  if (typeof node.kind !== "string" || !Object.hasOwn(keys, node.kind)) {
    fail(path, `unknown IR kind ${describeValue((node as { kind: unknown }).kind)}`);
  }
  checkKeys(node, keys[node.kind]!, path);
  switch (node.kind) {
    case "bool":
    case "float64":
    case "string":
    case "bytes":
      return;
    case "int": {
      if (node.min !== undefined && (!isSafeInt(node.min) || node.min < INT_MIN)) {
        fail(path, "int min must be a safe integer in the v0 domain");
      }
      if (node.max !== undefined && (!isSafeInt(node.max) || node.max > INT_MAX)) {
        fail(path, "int max must be a safe integer in the v0 domain");
      }
      if (node.min !== undefined && node.max !== undefined && node.min > node.max) {
        fail(path, "int min exceeds max");
      }
      return;
    }
    case "literal": {
      const v = node.value;
      const ok = v === null || typeof v === "string" || typeof v === "boolean" || isSafeInt(v);
      if (!ok) fail(path, "literal must be string, boolean, null, or a safe integer");
      if (typeof v === "string") checkString(v, path, "literal string");
      return;
    }
    case "enum": {
      if (!Array.isArray(node.members)) fail(path, "enum members must be an array");
      if (node.members.length === 0) fail(path, "enum needs at least one member");
      let width = 0;
      let highest = BigInt(node.members.length - 1);
      while (highest > 0n) {
        highest >>= 1n;
        width++;
      }
      if (width > 56) fail(path, "enum member count requires a column width above 56 bits");
      const seen = new Set<string>();
      for (const m of node.members) {
        if (typeof m !== "string" || m.length === 0) fail(path, "enum members must be non-empty strings");
        checkString(m, path, "enum member");
        if (seen.has(m)) fail(path, `duplicate enum member "${m}"`);
        seen.add(m);
      }
      return;
    }
    case "nullable": {
      if (!isObject(node.inner)) fail(path, "nullable inner must be an IR object");
      if (node.inner.kind === "nullable") fail(path, "nullable(nullable) is invalid");
      if (node.inner.kind === "literal" && node.inner.value === null) {
        fail(path, "nullable(literal null) has two encodings for null");
      }
      scope?.later.push(() => {
        if (admitsNull(node.inner, scope.defs)) fail(path, "nullable over a type that admits null has two encodings for null");
      });
      checkNode(node.inner, `${path}?`, scope);
      return;
    }
    case "array": {
      if (node.length !== undefined && (!isSafeInt(node.length) || node.length < 0)) {
        fail(path, "fixed array length must be a non-negative safe integer");
      }
      checkNode(node.element, `${path}[]`, scope);
      scope?.arrays.push([node.element, path]);
      return;
    }
    case "struct": {
      if (!Array.isArray(node.fields)) fail(path, "struct fields must be an array");
      const seen = new Set<string>();
      for (const f of node.fields) {
        if (!isObject(f)) fail(path, "struct fields must be objects");
        checkKeys(f, FIELD_KEYS, path);
        if (typeof f.name !== "string" || f.name.length === 0) fail(path, "field names must be non-empty strings");
        checkString(f.name, path, "field name");
        checkFieldName(f.name, path);
        if (seen.has(f.name)) fail(path, `duplicate field "${f.name}"`);
        seen.add(f.name);
        for (const flag of ["optional", "nullable"] as const) {
          if (f[flag] !== undefined && typeof f[flag] !== "boolean") fail(`${path}.${f.name}`, `${flag} flag must be a boolean`);
        }
        if (!isObject(f.type)) fail(`${path}.${f.name}`, "field type must be an IR object");
        if (f.nullable && f.type.kind === "nullable") {
          fail(`${path}.${f.name}`, "nullable flag on a nullable type is ambiguous");
        }
        if (f.nullable && f.type.kind === "literal" && f.type.value === null) {
          fail(`${path}.${f.name}`, "nullable flag on a null literal has two encodings for null");
        }
        if (f.nullable) {
          scope?.later.push(() => {
            if (admitsNull(f.type, scope.defs)) fail(`${path}.${f.name}`, "nullable flag over a type that admits null has two encodings for null");
          });
        }
        checkNode(f.type, `${path}.${f.name}`, scope);
      }
      scope?.fields.set(node, seen);
      return;
    }
    case "union": {
      const { tag } = node;
      if (typeof tag !== "string" || tag.length === 0) fail(path, "union tag must be a non-empty string");
      checkString(tag, path, "union tag");
      checkFieldName(tag, path);
      checkNamed(node.variants, path, "variant");
      for (const { name, type } of node.variants) {
        checkNode(type, `${path}<${name}>`, scope);
        scope!.later.push(() => {
          const fields = scope!.fields.get(resolveRef(type, scope!.defs));
          if (!fields) fail(`${path}<${name}>`, "union variants must be structs");
          if (fields.has(tag)) fail(`${path}<${name}>`, `field "${tag}" is the tag of the union`);
        });
      }
      return;
    }
    case "oneOf": {
      const { variants } = node;
      if (!Array.isArray(variants)) fail(path, "oneOf variants must be an array");
      if (variants.length < 2) fail(path, "oneOf needs at least two variants");
      variants.forEach((v, i) => checkNode(v, `${path}|${i}`, scope));
      scope!.later.push(() => {
        const seen = new Set<string>();
        for (const v of variants) {
          const type = valueClass(v, scope!.defs);
          if (!type) fail(path, "oneOf variants must be told apart by the host type of the value");
          if (seen.has(type)) fail(path, `oneOf has two variants for a value of type ${type}`);
          seen.add(type);
        }
        // in a JSON body both are strings (negotiation-v1 §2)
        if (seen.has("string") && seen.has("bytes")) fail(path, "oneOf cannot tell bytes from a string in JSON");
      });
      return;
    }
    case "map":
      checkNode(node.value, `${path}{}`, scope);
      return;
    case "json":
      return;
    case "defs":
      fail(path, "defs must be the root of the IR");
      break;
    case "ref":
      if (typeof node.name !== "string" || !scope!.defs.has(node.name)) fail(path, `ref names no definition: ${describeValue(node.name)}`);
      scope!.refs.add(node.name);
      return;
  }
}

/** False exactly for the zero-bit types of wire-v0 §6, which the one-bit floor does not cover. */
export function hasPayload(node: IRNode): boolean {
  switch (node.kind) {
    case "literal":
      return false;
    case "struct":
      return node.fields.some((f) => f.optional || f.nullable || hasPayload(f.type));
    case "array":
      return node.length === undefined || (node.length > 0 && hasPayload(node.element));
    default:
      return true;
  }
}

/** UTF-8 byte length of a string without lone surrogates, computed without encoding it. */
export function utf8Length(s: string): number {
  let n = s.length;
  for (let i = 0; i < s.length; i++) {
    const c = s.charCodeAt(i);
    if (c < 0x80) continue;
    if (c < 0x800) n += 1;
    else if (c >= 0xd800 && c <= 0xdbff) {
      n += 2;
      i++;
    } else n += 2;
  }
  return n;
}

const lengthCache = new WeakMap<object, readonly number[]>();

/** UTF-8 byte lengths of a frozen schema or profile string list, computed once per list. */
export function utf8Lengths(strings: readonly string[]): readonly number[] {
  let lengths = lengthCache.get(strings);
  if (!lengths) {
    lengths = strings.map(utf8Length);
    lengthCache.set(strings, lengths);
  }
  return lengths;
}

const literalCache = new WeakMap<object, number>();

/** Decoded bytes a literal node charges to the byte budget: its UTF-8 length, or 0 when not a string. */
export function literalBytes(node: Extract<IRNode, { kind: "literal" }>): number {
  if (typeof node.value !== "string") return 0;
  let n = literalCache.get(node);
  if (n === undefined) {
    n = utf8Length(node.value);
    literalCache.set(node, n);
  }
  return n;
}
