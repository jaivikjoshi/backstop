// Runs the same replays natively and in WebAssembly and compares the final state hashes.
import { readFileSync } from "node:fs";
import { execFileSync } from "node:child_process";
process.chdir(new URL("..", import.meta.url).pathname);

const { instance } = await WebAssembly.instantiate(readFileSync("web/public/backstop.wasm"));
const x = instance.exports;
const cases = [
  ["btc", 125, 1_000_000, 0, 100, 0, 0, 0],
  ["btc", 125, 0, 0, 10, 0, 0, 0],
  ["btc", 125, 0, 1, 10, 1, 20, 1000],
  ["btc", 5, 1_000_000, 0, 100, 2, 5, 5000],
  ["eth", 125, 1_000_000, 0, 100, 0, 0, 0],
  ["eth", 10, 100_000, 1, 25, 1, 10, 250],
];
let bad = 0;
for (const [market, lev, fund, haircut, liq, side, youLev, margin] of cases) {
  const tape = readFileSync(`web/public/tape-${market}.bin`);
  const at = x.alloc(tape.length);
  new Uint8Array(x.memory.buffer, at, tape.length).set(tape);
  const t = performance.now();
  const o = x.run(at, tape.length, lev, fund, haircut, liq, side, youLev, margin);
  const ms = performance.now() - t;
  const wasm = BigInt.asUintN(64, x.hash(o)).toString(16).padStart(16, "0");
  x.release(o);
  const args = ["replay", market, `lev=${lev}`, `fund=${fund}`, `rule=${haircut ? "haircut" : "adl"}`, `liq=${liq}`];
  if (side) args.push(`you=${side === 1 ? "long" : "short"}:${youLev}:${margin}`);
  const native = execFileSync("target/release/backstop", args, { encoding: "utf8" }).match(/state hash (\w+)/)[1];
  const same = native === wasm;
  bad += !same;
  console.log(`${same ? "same" : "DIFFERENT"}  ${native}  ${wasm}  ${ms.toFixed(0).padStart(4)} ms in WebAssembly  ${args.slice(1).join(" ")}`);
}
process.exit(bad ? 1 : 0);
