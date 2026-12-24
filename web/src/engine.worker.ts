// Runs the Rust engine off the main thread. One message in, one finished hour out.
import type { Market, Reply, Request } from "./types";

type Exports = {
  memory: WebAssembly.Memory;
  alloc(len: number): number;
  run(tape: number, len: number, lev: number, fund: number, haircut: number, liq: number, side: number, youLev: number, margin: number): number;
  field_ptr(o: number, which: number): number;
  field_len(o: number, which: number): number;
  hash(o: number): bigint;
  commands(o: number): number;
  release(o: number): void;
};

const base = self.location.href.replace(/(assets|src)\/[^/]*$/, "");
const get = async (name: string) => {
  const r = await fetch(new URL(name, base));
  if (!r.ok) throw new Error(`${name}: ${r.status}`);
  return r.arrayBuffer();
};

const engine = get("backstop.wasm").then((b) => WebAssembly.instantiate(b)).then((m) => m.instance.exports as unknown as Exports);
const tapes = new Map<Market, Promise<{ ptr: number; len: number; header: Uint32Array; interest: Uint32Array }>>();

function tape(market: Market) {
  let t = tapes.get(market);
  if (!t) {
    t = Promise.all([engine, get(`tape-${market}.bin`)]).then(([x, bytes]) => {
      const ptr = x.alloc(bytes.byteLength);
      new Uint8Array(x.memory.buffer, ptr, bytes.byteLength).set(new Uint8Array(bytes));
      const w = new Uint32Array(bytes);
      const interestAt = 11 + w[7] + w[8] * 24;
      return { ptr, len: bytes.byteLength, header: w.slice(0, 11), interest: w.slice(interestAt, interestAt + w[9] * 2) };
    });
    tapes.set(market, t);
  }
  return t;
}

self.onmessage = async (e: MessageEvent<Request>) => {
  const { id, market, rules, you } = e.data;
  try {
    const [x, t] = await Promise.all([engine, tape(market)]);
    const began = performance.now();
    const o = x.run(t.ptr, t.len, rules.cap, rules.fund, rules.loss === "haircut" ? 1 : 0, rules.liquidity,
      you ? (you.side === "long" ? 1 : 2) : 0, you?.leverage ?? 0, you?.margin ?? 0);
    const ms = performance.now() - began;
    if (!o) throw new Error("the crash-day file is damaged");
    const ints = (k: number) => new Int32Array(x.memory.buffer, x.field_ptr(o, k), x.field_len(o, k)).slice();
    const reply: Reply = {
      id, ok: true, market, ms,
      hash: BigInt.asUintN(64, x.hash(o)).toString(16).padStart(16, "0"),
      commands: x.commands(o),
      ticks: t.header[3], start: t.header[2], realOi: [t.interest[1], t.interest[t.interest.length - 1]],
      frames: ints(0), lots: ints(1), leverage: ints(2), liqPrice: ints(3), closedAt: ints(4), forcedAt: ints(5), before: ints(6), after: ints(7),
    };
    x.release(o);
    self.postMessage(reply, { transfer: [reply.frames.buffer, reply.lots.buffer, reply.leverage.buffer, reply.liqPrice.buffer, reply.closedAt.buffer, reply.forcedAt.buffer, reply.before.buffer, reply.after.buffer] });
  } catch (err) {
    self.postMessage({ id, ok: false, error: String((err as Error).message ?? err) } satisfies Reply);
  }
};
