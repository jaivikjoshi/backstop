import type { Run } from "./types";

export const count = (n: number) => n.toLocaleString("en-US");
export const plural = (n: number, one: string, many = one + "s") => `${count(n)} ${n === 1 ? one : many}`;
export const usd = (n: number) => (n < 0 ? "-$" : "$") + Math.abs(Math.round(n)).toLocaleString("en-US");
export const shortUsd = (n: number) =>
  Math.abs(n) >= 1e6 ? `$${+(n / 1e6).toFixed(2)}M` : Math.abs(n) >= 1e3 ? `$${+(n / 1e3).toFixed(1)}K` : usd(n);
export const price = (r: Run, ticks: number) => {
  const v = ticks / r.ticks;
  return "$" + v.toLocaleString("en-US", v < 10_000 ? { minimumFractionDigits: 2, maximumFractionDigits: 2 } : { maximumFractionDigits: 0 });
};
export const roundPrice = (v: number) => "$" + v.toLocaleString("en-US");
export const coins = (r: Run, lots: number) => {
  const c = Math.abs(lots) / 1000;
  return `${c.toLocaleString("en-US", { maximumFractionDigits: c < 10 ? 3 : c < 100 ? 1 : 0 })} ${r.market.toUpperCase()}`;
};
export const clock = (r: Run, frame: number, seconds = true) => new Date((r.start + frame) * 1000).toISOString().slice(11, seconds ? 19 : 16);
export const percent = (x: number) => `${x > 0 ? "+" : x < 0 ? "−" : ""}${Math.abs(x * 100).toFixed(1)}%`;
