import type { ErrorCode } from "./errors.js";
import type { IRField, IRNode } from "./ir.js";

/** One function per node kind; `compile` handles `defs` and `ref` itself. */
export type Kinds<F> = { [K in Exclude<IRNode["kind"], "defs" | "ref">]: (node: Extract<IRNode, { kind: K }>) => F };

/** The node a value is encoded as: the definition behind a `ref`, else the node itself (plan-pooled-v1 §4.5). */
export type Resolve = (node: IRNode) => IRNode;

export function resolver(ir: IRNode): Resolve {
  const defs = new Map(ir.kind === "defs" ? ir.defs.map((d) => [d.name, d.type]) : []);
  return (node) => (node.kind === "ref" ? defs.get(node.name)! : node);
}

/**
 * Compiles a valid IR into functions of a value and a depth. What has a name is built once, when its first value comes:
 * a schema may have many definitions, and a message few.
 */
export function compile<F extends (a: never, b: never, c: never) => unknown>(
  ir: IRNode,
  resolve: Resolve,
  kindsOf: (compile: (node: IRNode) => F) => Kinds<F>,
): F {
  const done = new Map<string, F>();
  const visit = (node: IRNode): F => {
    if (node.kind === "defs") return visit(node.root);
    if (node.kind !== "ref") return (kinds[node.kind] as (node: IRNode) => F)(node);
    const type = resolve(node);
    // a list knows numbers by their function
    if (type.kind === "float64") return visit(type);
    let f = done.get(node.name);
    if (!f) {
      let built: F | undefined;
      done.set(node.name, (f = ((a, b, c) => (built ??= visit(type))(a, b, c)) as F));
    }
    return f;
  };
  const kinds = kindsOf(visit);
  return visit(ir);
}

/** Whether null is a value of the node itself, looking through a `ref` (plan-pooled-v1 §3). */
export function admitsNull(node: IRNode, resolve: Resolve): boolean {
  const { kind, value } = resolve(node) as { kind: string; value?: unknown };
  return kind === "nullable" || kind === "json" || (kind === "literal" && value === null);
}

/** One field of a struct as an engine sees it. */
export interface Field<F> {
  readonly index: number;
  readonly name: string;
  readonly type: IRNode;
  /** Reads or writes a value of the field. */
  readonly run: F;
  /** Its bits in the presence and null bitmaps, or -1. */
  readonly present: number;
  readonly null: number;
}

/** The fields of a struct, the bits of its two bitmaps, and the fields to visit for each byte of the first one. */
export interface Layout<F> {
  readonly fields: readonly Field<F>[];
  readonly present: number;
  readonly nulls: number;
  /**
   * `at` counts presence bytes from zero to `last`. Gives, in order, the present fields when that byte is `bits`, with
   * the required ones up to the next byte's and all nullable ones. Absent fields cost nothing this way.
   */
  visit(at: number, bits: number): readonly Field<F>[];
  readonly last: number;
}

export function layoutOf<F>(declared: readonly IRField[], run: (node: IRNode) => F): Layout<F> {
  let present = 0;
  let nulls = 0;
  const bytes: Field<F>[][] = [[]];
  const fields = declared.map(({ name, type, optional, nullable }, index) => {
    const field = { index, name, type, run: run(type), present: optional ? present++ : -1, null: nullable ? nulls++ : -1 };
    (bytes[optional ? field.present >> 3 : bytes.length - 1] ??= []).push(field);
    return field;
  });
  // filled as values occur, at most 256 lists per byte
  const lists = bytes.map((): Field<F>[][] => []);
  return {
    fields,
    present,
    nulls,
    last: bytes.length - 1,
    visit: (at, bits) => (lists[at]![bits] ??= bytes[at]!.filter((f) => f.present < 0 || f.null >= 0 || (bits >> (f.present & 7)) & 1)),
  };
}

/** UTF-8 length of a string, or -1 when it holds a lone surrogate. */
export function utf8Size(s: string): number {
  let size = s.length;
  for (let i = 0; i < s.length; i++) {
    const c = s.charCodeAt(i);
    if (c > 127) size += c > 2047 ? 2 : 1;
    // the second half of a pair is skipped, so a low surrogate here is alone; NaN past the end fails too
    if (c >> 11 === 27 && (c > 0xdbff || s.charCodeAt(++i) >> 10 !== 55)) return -1;
  }
  return size;
}

/** A failure on its way up. Containers put their step in front of the path, so a value that works never builds one. */
export class Fault {
  constructor(readonly code: ErrorCode, public path: string) {}
}

/** Fails at the value itself, or at its field or entry `key`. */
export function fail(code: ErrorCode, key?: string): never {
  throw new Fault(code, key === undefined ? "" : `.${key}`);
}

/** Rethrows what a child threw, with the step that leads to the child in front of its path. */
export function within(error: unknown, step: string): never {
  if (error instanceof Fault) error.path = step + error.path;
  throw error;
}

/**
 * Whether a caught value is the engine's own report of a full call stack: a RangeError in V8 and JSC, an InternalError in
 * SpiderMonkey. Only the text tells it from an error of the same class that a getter throws.
 */
export function isStackOverflow(error: unknown): boolean {
  try {
    return /^(Maximum call stack|too much recursion)/.test((error as Error).message);
  } catch {
    return false;
  }
}
