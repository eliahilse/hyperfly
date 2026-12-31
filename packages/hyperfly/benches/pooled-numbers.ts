import { compileIR, type IRNode } from "../src/index.js";
import { pooledReader, pooledWriter } from "../src/pooled.js";

// Lists of numbers under the pooled plan, alone and in a page of many short lists: as arrays, or with the argument
// `typed` as typed arrays, of which float64 is read back as such. One process measures one of the two, because engines
// compile the same code worse for both.
// Bun: bun benches/pooled-numbers.ts [typed]
// Node: bun build benches/pooled-numbers.ts --target node --outfile /tmp/numbers.mjs && node /tmp/numbers.mjs [typed]
const typed = process.argv[2] === "typed";
const F: IRNode = { kind: "float64" };
const U: IRNode = { kind: "int", min: 0, max: 2 ** 32 - 1 };
const list = (element: IRNode): IRNode => ({ kind: "array", element });
const page = list({ kind: "struct", fields: [
  { name: "text", type: { kind: "string" } }, { name: "x", type: F }, { name: "y", type: F },
  { name: "advances", type: list(F) }, { name: "glyphs", type: list(U) },
] });

let seed = 7;
const random = () => (seed = (seed * 48271) % 2147483647) / 2147483647;
const floats = (count: number) => Array.from({ length: count }, () => random() * 600);
const ints = (count: number) => Array.from({ length: count }, () => Math.floor(random() * 3000));
const runs = Array.from({ length: 400 }, (_, i) => {
  const count = 3 + Math.floor(random() * 25);
  return { text: `run ${i} ${"x".repeat(count)}`, x: random() * 600, y: random() * 800, advances: floats(count), glyphs: ints(count) };
});

const float64s = (numbers: number[]) => (typed ? Float64Array.from(numbers) : numbers);
const uint32s = (numbers: number[]) => (typed ? Uint32Array.from(numbers) : numbers);
const cases: [string, IRNode, unknown][] = [
  ...[3, 10, 30, 100, 300, 1000, 10_000].map((count): [string, IRNode, unknown] => [`${count} float64`, list(F), float64s(floats(count))]),
  ...[3, 10, 30, 100, 300, 1000, 10_000].map((count): [string, IRNode, unknown] => [`${count} u32`, list(U), uint32s(ints(count))]),
  ["page, 400 runs of 3 to 27 glyphs", page, runs.map((run) => ({ ...run, advances: float64s(run.advances), glyphs: uint32s(run.glyphs) }))],
];

let consumed = 0;
function best(message: Uint8Array, run: () => unknown): string {
  const repeats = Math.ceil(100_000 / message.length);
  let result = Infinity;
  for (let sample = 0; sample < 100; sample++) {
    const start = performance.now();
    for (let i = 0; i < repeats; i++) consumed += run() ? 1 : 0;
    result = Math.min(result, ((performance.now() - start) * 1e6) / repeats);
  }
  return result.toFixed(0).padStart(7);
}

console.log(`${typed ? "typed arrays" : "arrays"}: nanoseconds, the best of 100 samples`);
for (const [name, ir, value] of cases) {
  const schema = compileIR(ir, { plan: "pooled" });
  const writer = pooledWriter(schema);
  const read = pooledReader(schema, { float64Arrays: typed });
  const message = writer.write(value);
  const target = new Uint8Array(message.length);
  console.log(`${name.padEnd(34)} write ${best(message, () => writer.writeInto(value, () => target))}   read ${best(message, () => read(message))}`);
}
if (consumed === 0) console.log("nothing ran");
