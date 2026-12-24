// Checks what the page assumes about a finished replay, across every setting the page offers.
// Six workers, one job per market and leverage cap.
import { readFileSync } from "node:fs";
import { isMainThread, parentPort, Worker } from "node:worker_threads";

const root = new URL("..", import.meta.url).pathname;
if (isMainThread) {
  const jobs = ["btc", "eth"].flatMap((m) => [3, 5, 10, 20, 50, 125].map((cap) => [m, cap]));
  let runs = 0, worst = 0;
  await Promise.all(Array.from({ length: 6 }, () => new Promise((done, stop) => {
    const w = new Worker(new URL(import.meta.url));
    const next = () => (jobs.length ? w.postMessage(jobs.shift()) : (w.terminate(), done()));
    w.on("message", (r) => { runs += r.runs; worst = Math.max(worst, r.worst); next(); });
    w.on("error", stop);
    next();
  }))).catch((e) => { console.error(`FAILED: ${e.message}`); process.exit(1); });
  console.log(`${runs} rule sets, all consistent. Slowest replay ${worst.toFixed(0)} ms.`);
} else {
  const { instance } = await WebAssembly.instantiate(readFileSync(root + "web/public/backstop.wasm"));
  const x = instance.exports;
  const N = 10_000, C = 15;
  const fail = (why, s) => { throw new Error(`${why} ${JSON.stringify(s)}`); };
  parentPort.on("message", ([market, cap]) => {
    let runs = 0, worst = 0;
    const tape = readFileSync(`${root}web/public/tape-${market}.bin`);
    const at = x.alloc(tape.length);
    new Uint8Array(x.memory.buffer, at, tape.length).set(tape);
    for (const fund of [0, 100_000, 250_000, 500_000, 1_000_000, 5_000_000])
      for (const haircut of [0, 1]) for (const liq of [5, 10, 25, 50, 100, 200]) {
        const s = { market, cap, fund, haircut, liq };
        const side = runs % 3, began = performance.now();
        const o = x.run(at, tape.length, cap, fund, haircut, liq, side, cap, 100_000);
        worst = Math.max(worst, performance.now() - began);
        const get = (k) => new Int32Array(x.memory.buffer, x.field_ptr(o, k), x.field_len(o, k)).slice();
        const [frames, lots, , price, closed, forced, , after] = [0, 1, 2, 3, 4, 5, 6, 7].map(get);
        x.release(o);
        runs++;
        if (frames.length !== 3600 * C) fail("frame count", s);
        // The dots go out in order: whoever had the nearest closing price goes first.
        const longs = [...lots.keys()].filter((i) => i < N && lots[i] > 0).sort((a, b) => price[b] - price[a]);
        let before = 0, open = false;
        for (const i of longs) {
          if (forced[i] >= 0) continue; // a forced close changes when, or whether, someone is liquidated
          if (closed[i] < 0) open = true;
          else if (open || closed[i] < before) fail(`trader ${i} went out of turn`, s);
          else before = closed[i];
        }
        if (haircut && forced.some((f) => f >= 0)) fail("force-closed a winner under the trimming rule", s);
        if (!haircut && frames.at(-2) > 0 && !forced.some((f) => f >= 0)) fail("took profit from nobody", s);
        if (after.some((e) => e < 0)) fail("someone ended below zero", s);
        const last = frames.subarray(-C);
        if (last[6] !== last[7] + last[8] + last[9]) fail("closed positions don't add up", s);
        for (let f = 1; f < 3600; f++) for (const c of [4, 5, 6, 13]) if (frames[f * C + c] < frames[(f - 1) * C + c]) fail(`column ${c} went backwards`, s);
      }
    parentPort.postMessage({ runs, worst });
  });
}
