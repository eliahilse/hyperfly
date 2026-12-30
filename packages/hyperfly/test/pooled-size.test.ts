import { afterAll, expect, test } from "bun:test";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { gzipSync } from "node:zlib";

/**
 * hyperfly/pooled is made for browsers, so what an application ships of it is part of its contract. The bounds stand
 * about 5 percent above the size when they were set, to catch growth: raise them only for something worth its bytes.
 */
const entry = JSON.stringify(join(import.meta.dir, "../src/pooled.ts"));
const directory = mkdtempSync(join(tmpdir(), "hyperfly-size-"));
afterAll(() => rmSync(directory, { recursive: true }));

async function bundle(names: readonly string[]): Promise<string> {
  const file = join(directory, `${names.join("-")}.ts`);
  writeFileSync(file, `import { ${names.join(", ")} } from ${entry};\nconsole.log(${names.join(", ")});\n`);
  const result = await Bun.build({ entrypoints: [file], minify: true, target: "browser" });
  return result.outputs[0]!.text();
}

for (const [names, bytes] of [
  [["pooledReader"], 3030],
  [["pooledWriter"], 3620],
  [["pooledReader", "pooledWriter"], 5400],
] as const) {
  test(`${names.join(" and ")} take at most ${bytes} bytes, minified and gzipped`, async () => {
    const code = await bundle(names);
    expect(gzipSync(code, { level: 9 }).length).toBeLessThanOrEqual(bytes);
    // the other half, columnar, inflate, IR validation and hashing stay out
    expect(code.includes("TextDecoder")).toBe((names as readonly string[]).includes("pooledReader"));
    expect(code.includes("TextEncoder")).toBe((names as readonly string[]).includes("pooledWriter"));
    for (const foreign of ["BigInt", "0x6a09e667", "1779033703", "portable", "inflate", "grammar"]) expect(code).not.toContain(foreign);
  });
}
