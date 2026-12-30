import { deepStrictEqual } from "node:assert";
import { compileIR, type IRField, type IRNode } from "hyperfly";
import { pooledReader, pooledWriter } from "hyperfly/pooled";
import { intIn, mulberry32, pick } from "./prng.ts";

/** hyperfly/pooled against JSON on synthetic nested data, object to bytes and back. Runs in Bun and in Node. */

const string: IRNode = { kind: "string" };
const float: IRNode = { kind: "float64" };
const count: IRNode = { kind: "int", min: 0 };
const field = (name: string, type: IRNode, optional = false): IRField => (optional ? { name, type, optional } : { name, type });
const struct = (...fields: IRField[]): IRNode => ({ kind: "struct", fields });
const array = (element: IRNode): IRNode => ({ kind: "array", element });

const box = struct(field("x", float), field("y", float), field("width", float), field("height", float));
const style = Array.from({ length: 48 }, (_, i) => field(`style${i}`, [string, float, count, { kind: "bool" } as const][i % 4]!, true));
const run = [
  field("text", string), field("x", float), field("baseline", float), field("width", float), field("font", string),
  field("start", count, true), field("end", count, true), field("block", string, true), field("line", count, true), field("clip", box, true),
];
const page = (wide: boolean): IRNode => struct(
  field("index", count),
  field("width", float),
  field("height", float),
  field("items", array({
    kind: "union",
    tag: "kind",
    variants: [
      { name: "text", type: struct(...run, ...(wide ? style : [])) },
      { name: "rect", type: struct(field("box", box), field("fill", string, true), ...(wide ? style.slice(0, 12) : [])) },
    ],
  })),
);

function makePage(rng: () => number, index: number, unicode: boolean): unknown {
  const words = ["contract", "section", "the", "payment", "shall", "of", "party", unicode ? "“terms”" : "terms", "within", "30 days"];
  const items = Array.from({ length: 900 }, (_, i) => {
    const x = 72 + rng() * 400;
    const y = 72 + i * 0.7;
    if (i % 12 === 0) return { kind: "rect", box: { x, y, width: rng() * 100, height: 0.75 }, fill: "#d0d7de" };
    const present = style.filter((_, at) => (at * 7 + i) % 6 === 0);
    return {
      kind: "text", text: `${pick(rng, words)} ${pick(rng, words)}`, x, baseline: y, width: rng() * 80, font: pick(rng, ["11px Calibri", "bold 11px Calibri", "16px Cambria"]),
      start: i * 9, end: i * 9 + 8, block: `block-${Math.floor(i / 20)}`, line: i % 40,
      ...(i % 5 === 0 ? { clip: { x: 72, y: 72, width: 451.3, height: 700.1 } } : {}),
      ...Object.fromEntries(present.map((f, at) => [f.name, f.type.kind === "string" ? `value ${at}` : f.type.kind === "bool" ? at % 2 === 0 : f.type.kind === "int" ? at : at + 0.5])),
    };
  });
  return { index, width: 612, height: 792, items };
}

const rng = mulberry32(20261231);
const latin = Array.from({ length: 3 }, (_, i) => makePage(rng, i, false));
const unicode = Array.from({ length: 3 }, (_, i) => makePage(rng, i, true));
const hit = struct(field("region", { kind: "enum", members: ["body", "header", "footer"] }), field("part", string, true), { name: "position", type: { kind: "int" }, nullable: true }, field("target", { kind: "enum", members: ["text", "image", "none"] }));
const rects = (n: number): unknown[] => Array.from({ length: n }, () => ({ page: intIn(rng, 0, 99), box: { x: rng() * 500, y: rng() * 700, width: rng() * 400, height: 13.8 } }));
const rect = array(struct(field("page", count), field("box", box)));

const cases: [name: string, ir: IRNode, values: unknown[]][] = [
  ["page", page(true), unicode],
  ["page, Latin-1 only", page(true), latin],
  ["page, a third of the fields", page(false), unicode],
  ["hit", hit, [{ region: "body", position: 48_123, target: "text" }]],
  ["1 rectangle", rect, [rects(1)]],
  ["20 rectangles", rect, [rects(20)]],
];

const encoder = new TextEncoder();
const decoder = new TextDecoder();
const memory = new Uint8Array(1 << 24);
const arms = cases.map(([name, ir, values]) => {
  const { ir: checked, fingerprint } = compileIR(ir, { plan: "pooled" });
  const writer = pooledWriter({ ir: checked, fingerprint });
  const read = pooledReader({ ir: checked, fingerprint });
  const binary = values.map((v) => writer.write(v));
  // JSON of the fields the schema has, so that both sides build the same objects
  const json = binary.map((b) => encoder.encode(JSON.stringify(read(b))));
  binary.forEach((b, i) => deepStrictEqual(read(b), JSON.parse(decoder.decode(json[i]))));
  const each = <T>(list: readonly T[], run: (item: T) => unknown) => () => {
    for (const item of list) run(item);
  };
  return {
    name,
    bytes: [values.reduce<number>((n, v) => n + encoder.encode(JSON.stringify(v)).length, 0), binary.reduce((n, b) => n + b.length, 0)],
    run: [
      each(values, (v) => encoder.encodeInto(JSON.stringify(v), memory)),
      each(values, (v) => writer.writeInto(v, (size) => memory.subarray(0, size))),
      each(json, (b) => JSON.parse(decoder.decode(b))),
      each(binary, read),
    ],
    repeat: values.length > 1 ? 1 : 500,
    best: [Infinity, Infinity, Infinity, Infinity],
  };
});

for (let round = 0; round < 60; round++) {
  for (const arm of arms) {
    arm.run.forEach((run, i) => {
      const start = performance.now();
      for (let n = 0; n < arm.repeat; n++) run();
      const time = (performance.now() - start) / arm.repeat;
      if (round >= 10 && time < arm.best[i]!) arm.best[i] = time;
    });
  }
}

const time = (ms: number): string => (ms < 0.1 ? `${(ms * 1e6).toFixed(0)} ns` : `${ms.toFixed(2)} ms`).padStart(9);
const runtime = "Bun" in globalThis ? "Bun" : "Node";
console.log(`${runtime} ${"Bun" in globalThis ? process.versions.bun : process.versions.node}`.padEnd(29), "bytes JSON/hyperfly    write JSON/hyperfly            read JSON/hyperfly");
for (const { name, bytes, best } of arms) {
  const ratio = (a: number, b: number): string => `(${(b / a).toFixed(2)})`;
  console.log(name.padEnd(28), String(bytes[0]).padStart(8), String(bytes[1]).padStart(8), "  ", time(best[0]!), time(best[1]!), ratio(best[0]!, best[1]!), "  ", time(best[2]!), time(best[3]!), ratio(best[2]!, best[3]!));
}
