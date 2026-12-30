import { HyperflyError } from "./errors.js";
import { validateIR, type IRField, type IRNamed, type IRNode, type LiteralValue } from "./ir.js";
import { checkedProfile, type Derivation, type GrammarToken, type Profile, type SharedProfile } from "./profile.js";
import { sha256 } from "./sha256.js";

/** Spec §5: not generic JSON canonicalization — key order and escaping are fixed here. */
function escapeString(s: string): string {
  let out = '"';
  for (const ch of s) {
    const cp = ch.codePointAt(0)!;
    if (ch === '"') out += '\\"';
    else if (ch === "\\") out += "\\\\";
    else if (cp < 0x20) out += `\\u00${cp.toString(16).padStart(2, "0")}`;
    else out += ch;
  }
  return out + '"';
}

function serializeLiteral(v: LiteralValue): string {
  if (v === null) return "null";
  if (typeof v === "boolean") return v ? "true" : "false";
  if (typeof v === "number") return String(v);
  return escapeString(v);
}

function serializeField(f: IRField): string {
  let out = `{"name":${escapeString(f.name)},"type":${serializeNode(f.type)}`;
  if (f.optional) out += ',"optional":true';
  if (f.nullable) out += ',"nullable":true';
  return out + "}";
}

function serializeNamed(list: readonly IRNamed[]): string {
  return `[${list.map(({ name, type }) => `{"name":${escapeString(name)},"type":${serializeNode(type)}}`).join(",")}]`;
}

export function serializeNode(node: IRNode): string {
  switch (node.kind) {
    case "bool":
    case "float64":
    case "string":
    case "bytes":
    case "json":
      return `{"kind":"${node.kind}"}`;
    case "int": {
      let out = '{"kind":"int"';
      if (node.min !== undefined) out += `,"min":${node.min}`;
      if (node.max !== undefined) out += `,"max":${node.max}`;
      return out + "}";
    }
    case "literal":
      return `{"kind":"literal","value":${serializeLiteral(node.value)}}`;
    case "enum":
      return `{"kind":"enum","members":[${node.members.map(escapeString).join(",")}]}`;
    case "nullable":
      return `{"kind":"nullable","inner":${serializeNode(node.inner)}}`;
    case "array": {
      let out = `{"kind":"array","element":${serializeNode(node.element)}`;
      if (node.length !== undefined) out += `,"length":${node.length}`;
      return out + "}";
    }
    case "struct":
      return `{"kind":"struct","fields":[${node.fields.map(serializeField).join(",")}]}`;
    case "union":
      return `{"kind":"union","tag":${escapeString(node.tag)},"variants":${serializeNamed(node.variants)}}`;
    case "oneOf":
      return `{"kind":"oneOf","variants":[${node.variants.map(serializeNode).join(",")}]}`;
    case "map":
      return `{"kind":"map","value":${serializeNode(node.value)}}`;
    case "defs":
      return `{"kind":"defs","defs":${serializeNamed(node.defs)},"root":${serializeNode(node.root)}}`;
    case "ref":
      return `{"kind":"ref","name":${escapeString(node.name)}}`;
  }
}

/** Artifact body layout: row v1, columnar v5 or pooled v1 (wire-v0 §5, plan-columnar-v5 §1, plan-pooled-v1). */
export type PlanLayout = "row" | "columnar" | "pooled";

const PLAN_VERSION: Record<PlanLayout, number> = { row: 1, columnar: 5, pooled: 1 };

export function isPlanLayout(value: unknown): value is PlanLayout {
  return typeof value === "string" && Object.hasOwn(PLAN_VERSION, value);
}

function serializeToken(token: GrammarToken): string {
  if ("lit" in token) return `{"lit":${escapeString(token.lit)}}`;
  return `{"num":{"base":${token.num.base},"len":${token.num.len},"case":${escapeString(token.num.case)}}}`;
}

function serializeDerived(derived: Derivation): string {
  return `{"source":${derived.source},"values":[${derived.values.map(escapeString).join(",")}]}`;
}

export function serializeShared(shared: SharedProfile): string {
  const columns = shared.columns.map((column) => {
    let out = `{"leaf":${column.leaf}`;
    if (column.dict) out += `,"dict":[${column.dict.map(escapeString).join(",")}]`;
    if (column.grammar) out += `,"grammar":[${column.grammar.map(serializeToken).join(",")}]`;
    if (column.derived) out += `,"derived":${serializeDerived(column.derived)}`;
    return out + "}";
  });
  return `{"columns":[${columns.join(",")}]}`;
}

/** The canonical artifact text of an IR and profile that compileIR has already checked. */
export function canonicalArtifact(
  ir: IRNode,
  layout: PlanLayout,
  profile?: { shared: SharedProfile },
): string {
  const head = `{"wire":1,"plan":{"layout":"${layout}","version":${PLAN_VERSION[layout]}},"ir":${serializeNode(ir)}`;
  return profile ? `${head},"profile":${serializeShared(profile.shared)}}` : `${head}}`;
}

/** Validates and serializes canonical artifact text; layout defaults to `row`, with no profile (wire-v0 §5). */
export function serializeArtifact(
  ir: IRNode,
  layout: PlanLayout = "row",
  profile?: { shared: SharedProfile },
): string {
  if (!isPlanLayout(layout)) throw new HyperflyError("options", "plan: must be row, columnar or pooled");
  validateIR(ir, "$", layout);
  if (profile === undefined || profile === null) return canonicalArtifact(ir, layout);
  if (layout !== "columnar") throw new HyperflyError("ir", "profiles apply to the columnar plan only");
  let document: Profile;
  try {
    document = { version: 2, ...profile } as Profile;
  } catch (cause) {
    throw new HyperflyError("ir", "profile: could not read JSON data", { cause });
  }
  return canonicalArtifact(ir, layout, checkedProfile(ir, document));
}

export function fingerprintOf(artifact: string): Uint8Array {
  return sha256(new TextEncoder().encode(artifact)).slice(0, 16);
}

export function toHex(bytes: Uint8Array): string {
  let out = "";
  for (const b of bytes) out += b.toString(16).padStart(2, "0");
  return out;
}
