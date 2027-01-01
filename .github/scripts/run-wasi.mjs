// Runs a test program built for wasm32-wasip1: node run-wasi.mjs <program.wasm> [arguments]
import { readFileSync } from "node:fs";
import { WASI } from "node:wasi";

const [program, ...args] = process.argv.slice(2);
// The tests read the vectors of the repository.
const root = new URL("../..", import.meta.url).pathname;
const wasi = new WASI({
	version: "preview1",
	args: [program, ...args],
	env: {},
	preopens: { [root]: root },
	returnOnExit: true,
});
const module = await WebAssembly.compile(readFileSync(program));
process.exit(wasi.start(await WebAssembly.instantiate(module, wasi.getImportObject())));
