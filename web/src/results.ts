// What the rules did, in words, a table and two small charts.
import { clock, coins, count, percent, plural, price, shortUsd, usd } from "./format";
import { at, Col, frameCount, last, type Rules, type Run, type You } from "./types";

export const TRADERS = 10_000;

export type Totals = {
  closed: number; forced: number; taken: number; fundLow: number; fundEnd: number; interest: number;
  market: number; fund: number; winners: number;
};
const known = new WeakMap<Run, Totals>();

export function totals(r: Run): Totals {
  let t = known.get(r);
  if (t) return t;
  const happened = (a: Int32Array) => a.subarray(0, TRADERS).reduce((n, f) => n + (f >= 0 ? 1 : 0), 0);
  let fundLow = Infinity;
  for (let f = 0; f < frameCount(r); f++) fundLow = Math.min(fundLow, at(r, f, Col.fundUsd));
  t = {
    closed: happened(r.closedAt), forced: happened(r.forcedAt), taken: last(r, Col.taken), fundLow, fundEnd: last(r, Col.fundUsd),
    interest: last(r, Col.openInterest) / at(r, 0, Col.openInterest) - 1,
    market: last(r, Col.viaBook), fund: last(r, Col.viaFund), winners: last(r, Col.viaWinners),
  };
  known.set(r, t);
  return t;
}

const drop = (r: Run) => {
  let low = Infinity;
  for (let f = 0; f < frameCount(r); f++) low = Math.min(low, at(r, f, Col.index));
  return 1 - low / at(r, 0, Col.index);
};

/** Every number here comes from the run on screen. */
export function sentence(r: Run, rules: Rules, base: Run, changed: boolean): string {
  const [t, b] = [totals(r), totals(base)];
  if (!t.closed) {
    return `Nobody was closed out. With leverage capped at ${rules.cap}x, every trader had enough margin to sit through a ${(drop(r) * 100).toFixed(0)}% fall.`;
  }
  const out = [`${plural(t.closed, "trader")} out of ${count(TRADERS)} ${t.closed === 1 ? "was" : "were"} closed out.`];
  if (t.forced) {
    out.push(`${rules.fund ? "The market and the fund couldn't cover them all" : "The market couldn't absorb them all and there was no fund to step in"}, so ${plural(t.forced, "winning trader")} had positions closed too, giving up ${usd(t.taken)} of profit.`);
  } else if (t.taken > 0) {
    out.push(`${rules.fund ? "The losses ran past the fund" : "There was no fund to cover the losses"}, so ${usd(t.taken)} was trimmed from winners' profits.`);
  } else if (!rules.fund) {
    out.push("Even with an empty fund at the start, the margin left by people closed out covered every loss.");
  } else {
    out.push(t.fund > t.market ? "The insurance fund took on most of their positions, and no winner paid for it." : "The market absorbed most of their positions, and no winner paid for it.");
  }
  if (changed && t.closed > b.closed * 1.05 && rules.cap < 125) {
    out.push(`That's ${count(t.closed - b.closed)} more than under the default rules: a ${rules.cap}x cap asks for more margin, so positions are closed sooner.`);
  }
  return out.join(" ");
}

export function yourStory(r: Run, you: You | null): string | null {
  const i = r.lots.length - 1;
  if (!you) return null;
  if (!r.lots[i]) return `That's too small to trade. The smallest position here is ${coins(r, 1)}, about ${usd(at(r, 0, Col.index) / r.ticks / 1000)}, so use more margin or more leverage.`;
  const what = `You were ${r.lots[i] > 0 ? "long" : "short"} ${coins(r, r.lots[i])}.`;
  const [had, has] = [r.before[i], r.after[i]];
  const change = has - had;
  if (r.closedAt[i] >= 0) {
    const f = r.closedAt[i];
    return `${what} You were closed out at ${clock(r, f)} UTC, with ${r.market.toUpperCase()} at ${price(r, at(r, f, Col.index))}, and ${has > 0 ? `kept ${usd(has)} of your ${usd(had)}` : `lost all ${usd(had)}`}.`;
  }
  const end = `You ended the hour ${change >= 0 ? "up" : "down"} ${usd(Math.abs(change))} on ${usd(had)} of margin.`;
  if (r.forcedAt[i] >= 0) return `${what} You were winning, but at ${clock(r, r.forcedAt[i])} UTC the exchange closed your position to cover someone else's loss. ${end}`;
  return `${what} ${end}`;
}

export function table(r: Run, base: Run): string {
  const [t, b] = [totals(r), totals(base)];
  const rows: [string, (t: Totals) => string][] = [
    ["Traders closed out", (t) => count(t.closed)],
    ["Winners force-closed", (t) => count(t.forced)],
    ["Taken from winners", (t) => usd(t.taken)],
    ["Insurance fund at its lowest", (t) => usd(t.fundLow)],
    ["Insurance fund at the end", (t) => usd(t.fundEnd)],
    ["Change in open positions", (t) => percent(t.interest)],
  ];
  return `<table><thead><tr><th scope="col">After the hour</th><th scope="col">Default</th><th scope="col">Your rules</th></tr></thead><tbody>${rows
    .map(([name, show]) => `<tr><th scope="row">${name}</th><td>${show(b)}</td><td class="mine">${show(t)}</td></tr>`).join("")}</tbody></table>`;
}

/** Who ended up with the positions of the people closed out. */
export function bars(r: Run, base: Run): string {
  const most = Math.max(1, ...[r, base].map((x) => { const t = totals(x); return t.market + t.fund + t.winners; }));
  const row = (name: string, x: Run) => {
    const t = totals(x);
    let left = 0;
    const parts = ([["market", t.market], ["fund", t.fund], ["winners", t.winners]] as const).filter(([, v]) => v > 0).map(([kind, v]) => {
      const width = (v / most) * 100;
      const piece = `<span class="part ${kind}" style="left:${left}%;width:calc(${width}% - 2px)" title="${{ market: "Sold in the market", fund: "Insurance fund", winners: "Forced on winners" }[kind]}: ${coins(x, v)}"></span>`;
      left += width;
      return piece;
    });
    return `<div class="bar"><span class="bar-name">${name}</span><span class="bar-track">${parts.join("") || '<span class="none">Nothing to take</span>'}</span><span class="bar-total">${coins(x, t.market + t.fund + t.winners)}</span></div>`;
  };
  return `${row("Default", base)}${row("Yours", r)}<ul class="key"><li><i class="market"></i>Sold in the market</li><li><i class="fund"></i>Insurance fund</li><li><i class="winners"></i>Forced on winners</li></ul>`;
}

const H = 150, L = 6, R = 104, T = 12, B = 22;

/** The fund's balance through the hour, default against yours. */
export function fundChart(r: Run, base: Run, same: boolean, W: number): string {
  const n = frameCount(r);
  let hi = 1;
  for (const x of [r, base]) for (let f = 0; f < n; f += 10) hi = Math.max(hi, at(x, f, Col.fundUsd));
  hi *= 1.05;
  const x = (f: number) => L + (f / (n - 1)) * (W - L - R);
  const y = (v: number) => H - B - (v / hi) * (H - T - B);
  const path = (run: Run) => {
    let d = "";
    for (let f = 0; f < n; f += 10) d += `${d ? "L" : "M"}${x(f).toFixed(1)} ${y(at(run, f, Col.fundUsd)).toFixed(1)}`;
    return d + `L${x(n - 1).toFixed(1)} ${y(last(run, Col.fundUsd)).toFixed(1)}`;
  };
  const [yb, ym] = [y(last(base, Col.fundUsd)), y(last(r, Col.fundUsd))];
  const near = !same && Math.abs(yb - ym) < 15;
  const [lb, lm] = near ? (yb <= ym ? [Math.min(yb, H - B - 15), Math.min(yb, H - B - 15) + 15] : [Math.min(ym, H - B - 15) + 15, Math.min(ym, H - B - 15)]) : [yb, ym];
  const label = (at: number, name: string, v: number, cls: string) => `<text x="${W - R + 8}" y="${at + 4}" class="${cls}">${name} ${shortUsd(v)}</text>`;
  const times = [0, 1200, 2400, 3599].map((f, i) => `<text x="${x(f)}" y="${H - 5}" text-anchor="${i === 0 ? "start" : i === 3 ? "end" : "middle"}">${clock(r, Math.min(f, n - 1) + (i === 3 ? 1 : 0), false)}</text>`).join("");
  return `<svg viewBox="0 0 ${W} ${H}" role="img" aria-label="Insurance fund balance. Default ends at ${usd(last(base, Col.fundUsd))}, your rules end at ${usd(last(r, Col.fundUsd))}.">
    <line x1="${L}" x2="${W - R}" y1="${y(0)}" y2="${y(0)}" class="axis"/>
    ${same ? "" : `<path d="${path(base)}" class="base"/>${label(lb, "Default", last(base, Col.fundUsd), "quiet")}`}
    <path d="${path(r)}" class="mine"/>${label(lm, same ? "" : "Yours", last(r, Col.fundUsd), "strong")}
    ${times}<g class="cross" hidden><line y1="${T}" y2="${H - B}"/><circle r="4.5"/></g><rect x="${L}" y="0" width="${W - L - R}" height="${H}" fill="transparent"/></svg>`;
}

/** Crosshair and tooltip for the fund chart. */
export function hoverFund(host: HTMLElement, tip: HTMLElement, get: () => { mine: Run; base: Run; same: boolean }) {
  host.addEventListener("pointermove", (e) => {
    const svg = host.querySelector("svg");
    if (!svg) return;
    const box = svg.getBoundingClientRect();
    const { mine, base, same } = get();
    const W = box.width;
    const n = frameCount(mine);
    const f = Math.round(Math.min(1, Math.max(0, (e.clientX - box.left - L) / (W - L - R))) * (n - 1));
    let hi = 1;
    for (const x of [mine, base]) for (let k = 0; k < n; k += 10) hi = Math.max(hi, at(x, k, Col.fundUsd));
    const cross = svg.querySelector<SVGGElement>(".cross")!;
    const x = L + (f / (n - 1)) * (W - L - R);
    cross.removeAttribute("hidden");
    cross.querySelector("line")!.setAttribute("x1", String(x));
    cross.querySelector("line")!.setAttribute("x2", String(x));
    cross.querySelector("circle")!.setAttribute("cx", String(x));
    cross.querySelector("circle")!.setAttribute("cy", String(H - B - (at(mine, f, Col.fundUsd) / (hi * 1.05)) * (H - T - B)));
    tip.hidden = false;
    tip.innerHTML = `<b>${clock(mine, f)} UTC</b><br>${same ? "Fund" : "Yours"} ${usd(at(mine, f, Col.fundUsd))}${same ? "" : `<br>Default ${usd(at(base, f, Col.fundUsd))}`}`;
    const inHost = host.getBoundingClientRect();
    tip.style.left = `${Math.min(inHost.width - 150, x + 10)}px`;
    tip.style.top = "0px";
  });
  host.addEventListener("pointerleave", () => {
    tip.hidden = true;
    host.querySelector(".cross")?.setAttribute("hidden", "");
  });
}

/** How closely the default rules reproduce what really happened to open positions. */
export function fitText(base: Run): string {
  const real = base.realOi[1] / base.realOi[0] - 1;
  const [name, note] = base.market === "btc" ? ["Bitcoin", "the leverage mix was set to match this"] : ["Ether", "it wasn't used to set the leverage mix, so this is the fairer test"];
  return `${name}'s open positions shrink ${Math.abs(totals(base).interest * 100).toFixed(1)}% here under the default rules. They really shrank ${Math.abs(real * 100).toFixed(1)}% (${note}).`;
}
