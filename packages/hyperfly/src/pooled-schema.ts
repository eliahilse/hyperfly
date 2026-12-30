import type { ErrorCode } from "./errors.js";
import type { IRNode } from "./ir.js";

/** Definitions by name; empty for an IR without `defs`. */
export type Defs = ReadonlyMap<string, IRNode>;

export function defsOf(ir: IRNode): Defs {
  return new Map(ir.kind === "defs" ? ir.defs.map((d) => [d.name, d.type]) : []);
}

/** The node a value is encoded as: the definition behind a `ref`, else the node itself (plan-pooled-v1 §4.5). */
export function resolveRef(node: IRNode, defs: Defs): IRNode {
  return node.kind === "ref" ? defs.get(node.name)! : node;
}

/** Whether null is a value of the node itself, looking through a `ref` (plan-pooled-v1 §3). */
export function admitsNull(node: IRNode, defs: Defs): boolean {
  const { kind, value } = resolveRef(node, defs) as { kind: string; value?: unknown };
  return kind === "nullable" || kind === "json" || (kind === "literal" && value === null);
}

/** The class of host values a node encodes, or undefined for a node that has none (plan-pooled-v1 §4.2). */
export function valueClass(node: IRNode, defs: Defs): string | undefined {
  const { kind, value } = resolveRef(node, defs) as { kind: string; value?: unknown };
  if (kind === "literal") return value === null ? undefined : typeof value;
  return {
    bool: "boolean", int: "number", float64: "number", string: "string", enum: "string",
    bytes: "bytes", array: "array", struct: "object", union: "object", map: "object",
  }[kind];
}

/** UTF-8 length of a string, or -1 when it holds a lone surrogate. */
export function utf8Size(s: string): number {
  let size = s.length;
  for (let i = 0; i < s.length; i++) {
    const c = s.charCodeAt(i);
    if (c < 0x80) continue;
    size += c < 0x800 ? 1 : 2;
    if (c >= 0xd800 && c < 0xe000) {
      const low = s.charCodeAt(++i);
      if (c > 0xdbff || !(low >= 0xdc00 && low < 0xe000)) return -1;
    }
  }
  return size;
}

/**
 * A failure on its way up. Every container adds its step to the path while this unwinds, so a value that works
 * never builds a path.
 */
export class Fault {
  constructor(readonly code: ErrorCode, readonly message: string, public path: string) {}
}

export function fail(code: ErrorCode, message: string, path = ""): never {
  throw new Fault(code, message, path);
}

/** Rethrows what a child threw, with the step that leads to the child in front of its path. */
export function within(error: unknown, step: string): never {
  if (error instanceof Fault) error.path = step + error.path;
  throw error;
}
