// Draws the README's charts from the engine's own output, so they can't drift from the code.
// Writes a light and a dark version of each to docs/img.
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
process.chdir(new URL("..", import.meta.url).pathname);

const { instance } = await WebAssembly.instantiate(readFileSync("web/public/backstop.wasm"));
const x = instance.exports;
const TRADERS = 10_000, COLUMNS = 15, NEVER = -1;

function replay({ lev = 125, fund = 1_000_000, liq = 100 }) {
  const tape = readFileSync("web/public/tape-btc.bin");
  const at = x.alloc(tape.length);
  new Uint8Array(x.memory.buffer, at, tape.length).set(tape);
  const o = x.run(at, tape.length, lev, fund, 0, liq, 0, 0, 0);
  const ints = (k) => new Int32Array(x.memory.buffer, x.field_ptr(o, k), x.field_len(o, k)).slice();
  const frames = ints(0), closedAt = ints(4).subarray(0, TRADERS), forcedAt = ints(5).subarray(0, TRADERS);
  x.release(o);
  const count = (a) => a.filter((f) => f !== NEVER).length;
  const seconds = frames.length / COLUMNS;
  const closed = new Array(seconds).fill(0);
  for (const f of closedAt) if (f !== NEVER) closed[f]++;
  for (let i = 1; i < seconds; i++) closed[i] += closed[i - 1];
  // The tape's own 250 ms prices, so the low isn't lost between seconds. Layout: crates/replay/src/tape.rs.
  const word = (i) => tape.readUInt32LE(i * 4);
  const steps = 11 + word(7) + word(8) * 24 + word(9) * 2;
  const price = Array.from({ length: word(10) }, (_, i) => word(steps + i * 3) / word(3));
  return { price, closed, liquidated: count(closedAt), forced: count(forcedAt) };
}

const THEMES = {
  light: { text: "#191919", quiet: "#666666", grid: "#e4e4e4", one: "#257de0", two: "#f47230" },
  dark: { text: "#efefef", quiet: "#9c9c9c", grid: "#33383f", one: "#338ced", two: "#e76624" },
};
const n = (v) => Math.round(v).toLocaleString("en-US");
const svg = (w, h, title, body) =>
  `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 ${w} ${h}" width="${w}" height="${h}" role="img" ` +
  `font-family="-apple-system,BlinkMacSystemFont,'Segoe UI',Helvetica,Arial,sans-serif" font-size="13"><title>${title}</title>${body}</svg>\n`;

/** The price above, traders closed out below, on one clock. */
function hour(run, c) {
  const W = 800, L = 64, R = 76;
  const X = (share) => L + share * (W - L - R);
  const low = run.price.indexOf(Math.min(...run.price));
  let out = "";
  const panel = (top, high, title, values, lo, hi, stops, label) => {
    const Y = (v) => top + high - ((v - lo) / (hi - lo)) * high;
    out += `<text x="${L}" y="${top - 14}" fill="${c.text}" font-weight="600">${title}</text>`;
    for (const s of stops) {
      out += `<line x1="${L}" x2="${W - R}" y1="${Y(s)}" y2="${Y(s)}" stroke="${c.grid}"/>`;
      out += `<text x="${L - 8}" y="${Y(s) + 4}" text-anchor="end" fill="${c.quiet}">${label(s)}</text>`;
    }
    // About a point per pixel, always keeping the low.
    const at = [], last = values.length - 1, gap = Math.ceil(last / 900);
    for (let i = 0; i <= last; i += gap) at.push(values === run.price && low > i && low < i + gap ? low : i);
    if (at.at(-1) !== last) at.push(last);
    const line = at.map((i) => `${X(i / last).toFixed(1)},${Y(values[i]).toFixed(1)}`).join("L");
    out += `<path d="M${line}" fill="none" stroke="${c.one}" stroke-width="2" stroke-linejoin="round"/>`;
    return Y;
  };
  const P = panel(40, 180, "Bitcoin price", run.price, 100_000, 120_000, [100_000, 110_000, 120_000], (v) => `$${v / 1000}k`);
  const lowX = X(low / (run.price.length - 1)), end = run.closed.at(-1);
  out += `<circle cx="${lowX}" cy="${P(run.price[low])}" r="4" fill="${c.one}"/>`;
  out += `<text x="${lowX + 10}" y="${P(run.price[low]) + 5}" fill="${c.text}">$${n(run.price[low])}</text>`;
  const Q = panel(276, 120, "Traders closed out, of 10,000", run.closed, 0, 900, [0, 300, 600, 900], n);
  out += `<text x="${W - R + 8}" y="${Q(end) + 5}" fill="${c.text}">${n(end)}</text>`;
  for (const m of [0, 15, 30, 45, 60]) {
    const t = 20 * 60 + 45 + m;
    const clock = `${Math.floor(t / 60)}:${String(t % 60).padStart(2, "0")}`;
    out += `<text x="${X(m / 60)}" y="420" text-anchor="middle" fill="${c.quiet}">${clock}</text>`;
  }
  return svg(W, 432, "Bitcoin's price and the number of traders closed out, October 10, 2025, 20:45 to 21:45 UTC", out);
}

/** Two bars per set of rules. */
function rules(rows, c) {
  const W = 800, L = 210, R = 64, max = Math.max(...rows.flatMap((r) => [r.liquidated, r.forced]));
  const bar = (y, v, fill) => {
    const w = (v / max) * (W - L - R), r = Math.min(4, w), flat = (w - r).toFixed(1);
    const shape = v ? `<path d="M${L},${y}h${flat}q${r},0 ${r},${r}v${14 - 2 * r}q0,${r} ${-r},${r}h-${flat}z" fill="${fill}"/>` : "";
    return `${shape}<text x="${L + w + 7}" y="${y + 11.5}" fill="${c.text}">${n(v)}</text>`;
  };
  let out = `<rect x="${L}" y="8" width="12" height="12" rx="2" fill="${c.one}"/>`;
  out += `<text x="${L + 18}" y="18.5" fill="${c.text}">Closed out</text>`;
  out += `<rect x="${L + 106}" y="8" width="12" height="12" rx="2" fill="${c.two}"/>`;
  out += `<text x="${L + 124}" y="18.5" fill="${c.text}">Winners force-closed</text>`;
  rows.forEach((r, i) => {
    const y = 42 + i * 48;
    out += `<text x="${L - 12}" y="${y + 19}" text-anchor="end" fill="${c.text}">${r.name}</text>`;
    out += bar(y, r.liquidated, c.one) + bar(y + 16, r.forced, c.two);
  });
  const bottom = 42 + rows.length * 48 - 12;
  out += `<line x1="${L}" x2="${L}" y1="36" y2="${bottom}" stroke="${c.quiet}"/>`;
  return svg(W, bottom + 6, "Traders closed out and winners force-closed under five sets of rules", out);
}

const rows = [
  { name: "Default: 125x cap, $1M fund" },
  { name: "No insurance fund", fund: 0 },
  { name: "No fund, 5% of the orders", fund: 0, liq: 5 },
  { name: "5x cap", lev: 5 },
  { name: "3x cap", lev: 3 },
].map((r) => ({ ...r, ...replay(r) }));
mkdirSync("docs/img", { recursive: true });
for (const [theme, c] of Object.entries(THEMES)) {
  writeFileSync(`docs/img/hour-${theme}.svg`, hour(rows[0], c));
  writeFileSync(`docs/img/rules-${theme}.svg`, rules(rows, c));
}
for (const r of rows) console.log(`${r.name.padEnd(30)} closed out ${n(r.liquidated).padStart(5)}   winners force-closed ${n(r.forced)}`);
console.log(`price ${n(rows[0].price[0])}, low ${n(Math.min(...rows[0].price))}, end ${n(rows[0].price.at(-1))}`);
