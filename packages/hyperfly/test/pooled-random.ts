import type { IRField, IRNamed, IRNode } from "../src/index.js";

/** Seeded random schemas of the pooled plan and values of them. */

export type Rng = () => number;

export function mulberry32(seed: number): Rng {
  let a = seed >>> 0;
  return () => {
    a |= 0;
    a = (a + 0x6d2b79f5) | 0;
    let t = Math.imul(a ^ (a >>> 15), 1 | a);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

const below = (rng: Rng, n: number): number => Math.floor(rng() * n);
const pick = <T>(rng: Rng, items: readonly T[]): T => items[below(rng, items.length)]!;

const NAMES = ["id", "text", "constructor", "toString", "valueOf", "a", "é", "🚀", "with space", "x", "hasOwnProperty", "length"];
const STRINGS = ["", "a", "b", "kind", "__proto__", "0", "7", "constructor", "naïve", "日本語", "🚀", "\0", "\ufeff", "a longer string of ASCII text", "x".repeat(200)];
const FLOATS = [0, 0.5, -1.25, 1e300, 5e-324, 2 ** 53, -(2 ** 60), 3];
const INTS = [0, 1, -1, 63, 64, -64, -65, 127, 128, 16383, 16384, 2 ** 31, -(2 ** 31), 2 ** 32, 2 ** 52, 2 ** 53 - 1, -(2 ** 53 - 1)];

const names = (rng: Rng, count: number, not?: string): string[] =>
  [...NAMES].sort(() => rng() - 0.5).filter((n) => n !== not).slice(0, count);

/** A valid IR. Definitions refer to each other only where a value can end. */
export function randomIR(rng: Rng): IRNode {
  const defs = rng() < 0.5 ? ["d0", "d1"].slice(0, 1 + below(rng, 2)) : [];
  const ref = (): IRNode => ({ kind: "ref", name: pick(rng, defs) });

  const literal = (): IRNode => ({ kind: "literal", value: pick(rng, ["x", "", true, false, 7, -1, null]) });
  const struct = (depth: number, not?: string): Extract<IRNode, { kind: "struct" }> => {
    // some structs are as wide as real records, to cover several bitmap bytes
    const wide = rng() < 0.15;
    const chosen = names(rng, below(rng, 6), not);
    if (wide) for (let i = 0; i < 20; i++) chosen.push(`f${i}`);
    return {
      kind: "struct",
      fields: chosen.map((name): IRField => {
        const optional = rng() < 0.5;
        const nullable = rng() < 0.25;
        const type = wide && name.startsWith("f") ? scalar() : optional && defs.length && rng() < 0.4 ? ref() : node(depth - 1);
        const admits = type.kind === "json" || type.kind === "nullable" || (type.kind === "literal" && type.value === null);
        return { name, type, ...(optional ? { optional } : {}), ...(nullable && !admits && type.kind !== "ref" ? { nullable } : {}) };
      }),
    };
  };
  const scalar = (): IRNode => {
    switch (below(rng, 8)) {
      case 0: return { kind: "bool" };
      case 1: return { kind: "int" };
      case 2: return { kind: "int", min: pick(rng, [0, -5, 100, -(2 ** 53 - 1)]) };
      case 3: return { kind: "int", min: -10, max: 10 };
      case 4: return { kind: "float64" };
      case 5: return { kind: "bytes" };
      case 6: return { kind: "enum", members: ["one", "two", "three"].slice(0, 1 + below(rng, 3)) };
      default: return { kind: "string" };
    }
  };
  const object = (depth: number): IRNode => {
    const r = rng();
    if (r < 0.4) return struct(depth);
    if (r < 0.7) return { kind: "map", value: node(depth - 1) };
    const tag = pick(rng, ["kind", "type", "constructor"]);
    const variants = ["text", "toString", "🚀"].slice(0, 1 + below(rng, 3)).map((name): IRNamed => ({ name, type: struct(depth, tag) }));
    return { kind: "union", tag, variants };
  };
  const array = (depth: number): IRNode => {
    const inner = defs.length && rng() < 0.3 ? ref() : node(depth - 1);
    // an element must cost at least one byte, which every kind here does but constants and structs of them
    const element: IRNode = inner.kind === "literal" || inner.kind === "struct" || inner.kind === "array" ? { kind: "map", value: inner } : inner;
    return rng() < 0.2 && element.kind !== "ref" ? { kind: "array", element, length: below(rng, 4) } : { kind: "array", element };
  };
  const node = (depth: number): IRNode => {
    const r = rng();
    if (depth <= 0 || r < 0.35) return rng() < 0.1 ? literal() : scalar();
    if (r < 0.45) return { kind: "json" };
    if (r < 0.55) {
      const inner = node(depth - 1);
      return inner.kind === "json" || inner.kind === "nullable" || (inner.kind === "literal" && inner.value === null) ? inner : { kind: "nullable", inner };
    }
    if (r < 0.65) return array(depth);
    if (r < 0.75) {
      const text = rng() < 0.7;
      const classes: IRNode[] = [
        { kind: "bool" },
        pick<IRNode>(rng, [{ kind: "int" }, { kind: "float64" }, { kind: "literal", value: 3 }]),
        text ? pick<IRNode>(rng, [{ kind: "string" }, { kind: "enum", members: ["one", "two"] }]) : { kind: "bytes" },
        array(depth),
        object(depth),
      ];
      return { kind: "oneOf", variants: classes.sort(() => rng() - 0.5).slice(0, 2 + below(rng, 4)) };
    }
    return object(depth);
  };

  if (defs.length === 0) return node(3);
  return {
    kind: "defs",
    // a definition with a payload whatever its fields are
    defs: defs.map((name) => ({ name, type: { kind: "struct", fields: [{ name: "v", type: scalar(), optional: true }, ...struct(2, "v").fields] } })),
    root: { kind: "struct", fields: [...defs.map((name): IRField => ({ name: `ref ${name}`, type: { kind: "ref", name }, optional: true })), { name: "rest", type: node(3) }] },
  };
}

function randomJson(rng: Rng, depth: number): unknown {
  switch (below(rng, depth > 0 ? 7 : 5)) {
    case 0: return null;
    case 1: return rng() < 0.5;
    case 2: return pick(rng, INTS);
    case 3: return pick(rng, FLOATS);
    case 4: return pick(rng, STRINGS);
    case 5: return Array.from({ length: below(rng, 4) }, () => randomJson(rng, depth - 1));
    default: return record(names(rng, below(rng, 4)).concat(rng() < 0.2 ? "__proto__" : []), () => randomJson(rng, depth - 1));
  }
}

/** An object with every key as its own property, `__proto__` included. */
function record(keys: readonly string[], value: (key: string) => unknown): Record<string, unknown> {
  return Object.fromEntries(keys.map((key) => [key, value(key)]));
}

/** A value of the schema exactly as a decoder returns it: absent fields missing, zero without a sign. */
export function randomValue(ir: IRNode, rng: Rng): unknown {
  const defs = new Map(ir.kind === "defs" ? ir.defs.map((d) => [d.name, d.type]) : []);
  const go = (node: IRNode, depth: number): unknown => {
    switch (node.kind) {
      case "defs": return go(node.root, depth);
      case "ref": return go(defs.get(node.name)!, depth);
      case "bool": return rng() < 0.5;
      case "int": {
        const { min = -Infinity, max = Infinity } = node;
        const fitting = INTS.filter((i) => i >= min && i <= max);
        return fitting.length ? pick(rng, fitting) : node.min;
      }
      case "float64": return pick(rng, FLOATS);
      case "string": return pick(rng, STRINGS);
      case "bytes": return Uint8Array.from({ length: pick(rng, [0, 1, 3, 200]) }, () => below(rng, 256));
      case "enum": return pick(rng, node.members);
      case "literal": return node.value;
      case "json": return randomJson(rng, 2);
      case "nullable": return rng() < 0.3 ? null : go(node.inner, depth + 1);
      case "array": return Array.from({ length: node.length ?? below(rng, depth > 8 ? 1 : 4) }, () => go(node.element, depth + 1));
      case "map": return record([...new Set(Array.from({ length: below(rng, depth > 8 ? 1 : 4) }, () => pick(rng, STRINGS)))], () => go(node.value, depth + 1));
      case "oneOf": return go(pick(rng, node.variants), depth);
      case "union": {
        const variant = pick(rng, node.variants);
        return { ...record([node.tag], () => variant.name), ...(go(variant.type, depth) as object) };
      }
      case "struct":
        return Object.fromEntries(node.fields
          .filter((f) => !f.optional || rng() < (depth > 6 ? 0.05 : 0.5))
          .map((f) => [f.name, f.nullable && rng() < 0.3 ? null : go(f.type, depth + 1)]));
    }
  };
  return go(ir, 0);
}

/**
 * The same value the way a program may hold it: keys in another order, absent fields as undefined, fields behind
 * getters or on a class instance, and fields the schema does not name. Every object of a union or struct changes.
 */
export function disguise(ir: IRNode, value: unknown, rng: Rng): unknown {
  const defs = new Map(ir.kind === "defs" ? ir.defs.map((d) => [d.name, d.type]) : []);
  class Host {}
  const struct = (fields: readonly IRField[], x: Record<string, unknown>, tag?: string): unknown => {
    const entries = fields.map((f): [string, unknown] => [
      f.name,
      Object.hasOwn(x, f.name) && !(x[f.name] === null && f.nullable) ? go(f.type, x[f.name]) : Object.hasOwn(x, f.name) ? null : undefined,
    ]);
    if (tag !== undefined) entries.push([tag, x[tag]]);
    entries.push(["not in the schema", { any: 1n }]);
    entries.sort(() => rng() - 0.5);
    const out = pick<object>(rng, [{}, new Host(), Object.create(null) as object]);
    for (const [key, item] of entries) {
      Object.defineProperty(out, key, rng() < 0.2 ? { enumerable: true, get: () => item } : { enumerable: true, value: item });
    }
    return out;
  };
  const go = (node: IRNode, x: unknown): unknown => {
    switch (node.kind) {
      case "defs": return go(node.root, x);
      case "ref": return go(defs.get(node.name)!, x);
      case "nullable": return x === null ? null : go(node.inner, x);
      case "array": return (x as unknown[]).map((e) => go(node.element, e));
      case "map": return Object.fromEntries(Object.entries(x as object).map(([k, v]) => [k, go(node.value, v)]));
      case "struct": return struct(node.fields, x as Record<string, unknown>);
      case "union": {
        const type = node.variants.find((v) => v.name === (x as Record<string, unknown>)[node.tag])!.type;
        return struct((type as Extract<IRNode, { kind: "struct" }>).fields, x as Record<string, unknown>, node.tag);
      }
      case "float64": return x === 0 ? -0 : x;
      case "int": return x === 0 ? -0 : x;
      default: return x;
    }
  };
  return go(ir, value);
}
