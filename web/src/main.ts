import "@fontsource-variable/archivo/wdth.css";
import "./style.css";
import { Chart } from "./chart";
import { Field } from "./field";
import { clock, coins, count, percent, price, shortUsd } from "./format";
import { bars, fitText, fundChart, hoverFund, sentence, table, TRADERS, yourStory } from "./results";
import { cleanYou, DEFAULT, fromHash, MARGIN, PRESETS, sameRules, STOPS, toHash } from "./settings";
import { at, Col, frameCount, type Market, type Reply, type Run, type Settings, type You } from "./types";

const $ = <T extends HTMLElement = HTMLElement>(id: string) => document.getElementById(id) as T;
const radios = (name: string) => [...document.querySelectorAll<HTMLInputElement>(`input[name="${name}"]`)];
/** Seconds of market time per second of yours. */
const SPEED = 150;

const chart = new Chart($<HTMLCanvasElement>("chart"));
const field = new Field($<HTMLCanvasElement>("field"), $<HTMLCanvasElement>("over"));
const worker = new Worker(new URL("./engine.worker.ts", import.meta.url), { type: "module" });

let settings: Settings = fromHash(location.hash);
/** Kept when you switch to "Just watch", so your numbers come back. */
let lastYou: You = settings.you ?? { side: "long", leverage: 20, margin: 1000 };
const defaults = new Map<Market, Run>();
let run: Run | null = null;
let soFar = { closed: new Uint16Array(), forced: new Uint16Array() };
let frame = 0;
let playing = false;
let started = false;

// Running the engine: only the newest request matters.
let asked = 0;
const waiting = new Map<number, (r: Run) => void>();
function ask(s: Settings, done: (r: Run) => void) {
  const id = ++asked;
  waiting.set(id, done);
  worker.postMessage({ ...s, id });
}
worker.onmessage = ({ data }: MessageEvent<Reply>) => {
  const done = waiting.get(data.id);
  waiting.delete(data.id);
  if (data.ok) done?.(data);
  else trouble(`The replay couldn't run (${data.error}). Reload the page to try again.`);
};
worker.onerror = () => trouble("This browser couldn't start the engine. It needs WebAssembly, which every current browser has.");
function trouble(text: string) {
  $("trouble").textContent = text;
  $("trouble").hidden = false;
}

const isDefault = () => sameRules(settings.rules, DEFAULT);
let newest = 0;
function rerun() {
  history.replaceState(null, "", toHash(settings));
  const { market } = settings;
  if (!defaults.has(market)) ask({ market, rules: DEFAULT, you: null }, (r) => { defaults.set(market, r); ready(); });
  const mine = ++newest;
  ask(settings, (r) => { if (mine === newest) { run = r; ready(); } });
}

function ready() {
  const base = defaults.get(settings.market);
  if (!run || !base || run.market !== settings.market) return;
  soFar = { closed: running(run.closedAt, frameCount(run)), forced: running(run.forcedAt, frameCount(run)) };
  chart.setRun(run);
  field.setRun(run);
  $("between").style.top = `${field.gapTop}px`;
  const longs = run.lots.subarray(0, TRADERS).filter((l) => l > 0).length;
  $("shorts").textContent = `${count(TRADERS - longs)} short, betting on a fall`;
  $("longs").textContent = `${count(longs)} long, betting on a rise`;
  $<HTMLInputElement>("scrub").max = String(frameCount(run) - 1);

  $("finding").textContent = sentence(run, settings.rules, base, !isDefault());
  const story = yourStory(run, settings.you);
  $("yours").hidden = !story;
  $("yours").textContent = story ?? "";
  $("table").innerHTML = table(run, base);
  $("bars").innerHTML = bars(run, base);
  drawFund();
  $("fit").textContent = fitText(base);
  $("proof").textContent = `${count(run.commands)} exchange commands, run in this tab in ${Math.round(run.ms)} ms. Final state ${run.hash}. The native build ends in the same one.`;
  if (!started) {
    started = true;
    if (matchMedia("(prefers-reduced-motion: reduce)").matches) frame = frameCount(run) - 1;
    else play(true);
  }
  show();
}

function drawFund() {
  const base = defaults.get(settings.market);
  if (run && base) $("fund-svg").innerHTML = fundChart(run, base, isDefault() && !settings.you, $("fund-svg").clientWidth);
}

function running(when: Int32Array, frames: number) {
  const out = new Uint16Array(frames);
  for (let i = 0; i < TRADERS; i++) if (when[i] >= 0) out[when[i]]++;
  for (let f = 1; f < frames; f++) out[f] += out[f - 1];
  return out;
}

function show() {
  if (!run) return;
  const f = Math.floor(frame);
  chart.draw(frame);
  field.draw(f);
  const now = at(run, f, Col.index);
  const moved = now / at(run, 0, Col.index) - 1;
  $("clock").textContent = clock(run, f);
  $("price").textContent = price(run, now);
  $("fall").textContent = Math.abs(moved) < 0.0005 ? "" : percent(moved);
  $("closed").textContent = count(soFar.closed[f]);
  $("forced").textContent = count(soFar.forced[f]);
  $("between").textContent = `${run.market.toUpperCase()} at ${price(run, now)}`;
  const scrub = $<HTMLInputElement>("scrub");
  scrub.value = String(f);
  scrub.setAttribute("aria-valuetext", `${clock(run, f)} UTC, ${price(run, now)}, ${soFar.closed[f]} closed out`);
}

let then = 0;
function play(on: boolean) {
  if (!run) return;
  if (on && frame >= frameCount(run) - 1) frame = 0;
  playing = on;
  $("play").textContent = on ? "Pause" : "Play";
  if (on) {
    then = performance.now();
    requestAnimationFrame(tick);
  }
}
// The first frame's timestamp can be earlier than the click that started it.
function tick(now: number) {
  if (!playing || !run) return;
  frame = Math.min(frameCount(run) - 1, frame + (Math.min(100, Math.max(0, now - then)) / 1000) * SPEED);
  then = now;
  show();
  if (frame >= frameCount(run) - 1) {
    play(false);
    $("play").textContent = "Play again";
  } else requestAnimationFrame(tick);
}
function goTo(f: number) {
  play(false);
  frame = f;
  show();
}

// Controls
const capStops = STOPS.cap, fundStops = STOPS.fund, liqStops = STOPS.liquidity;
const slider = (id: string) => $<HTMLInputElement>(id);
function paintControls() {
  const { market, rules, you } = settings;
  radios("market").forEach((r) => (r.checked = r.value === market));
  slider("cap").value = String(capStops.indexOf(rules.cap as never));
  slider("fund").value = String(fundStops.indexOf(rules.fund as never));
  slider("liquidity").value = String(liqStops.indexOf(rules.liquidity as never));
  $("cap-out").textContent = `${rules.cap}x`;
  $("fund-out").textContent = rules.fund ? `${shortUsd(rules.fund)}, or ${shortUsd(rules.fund * 100)} at full size` : "None";
  $("liquidity-out").textContent = `${rules.liquidity}%`;
  slider("cap").setAttribute("aria-valuetext", $("cap-out").textContent!);
  slider("fund").setAttribute("aria-valuetext", $("fund-out").textContent!);
  slider("liquidity").setAttribute("aria-valuetext", $("liquidity-out").textContent!);
  radios("loss").forEach((r) => (r.checked = r.value === rules.loss));
  radios("side").forEach((r) => (r.checked = r.value === (you?.side ?? "none")));
  $("your-position").hidden = !you;
  slider("lev").max = String(rules.cap);
  slider("lev").value = String(lastYou.leverage);
  $("lev-out").textContent = `${lastYou.leverage}x`;
  if (document.activeElement !== $("margin")) slider("margin").value = String(lastYou.margin);
  document.querySelectorAll<HTMLButtonElement>("#presets button").forEach((b, i) => b.setAttribute("aria-pressed", String(sameRules(PRESETS[i].rules, rules))));
}
function change(next: Partial<Settings>) {
  settings = { ...settings, ...next };
  lastYou = cleanYou(settings.you ?? lastYou, settings.rules.cap);
  if (settings.you) settings.you = lastYou;
  paintControls();
  rerun();
}

$("presets").append(...PRESETS.map((p) => {
  const b = document.createElement("button");
  b.type = "button";
  b.textContent = p.name;
  b.onclick = () => change({ rules: { ...p.rules } });
  return b;
}));
slider("cap").oninput = () => change({ rules: { ...settings.rules, cap: capStops[+slider("cap").value] } });
slider("fund").oninput = () => change({ rules: { ...settings.rules, fund: fundStops[+slider("fund").value] } });
slider("liquidity").oninput = () => change({ rules: { ...settings.rules, liquidity: liqStops[+slider("liquidity").value] } });
radios("loss").forEach((r) => (r.onchange = () => change({ rules: { ...settings.rules, loss: r.value as "adl" | "haircut" } })));
radios("market").forEach((r) => (r.onchange = () => change({ market: r.value as Market })));
radios("side").forEach((r) => (r.onchange = () => change({ you: r.value === "none" ? null : { ...lastYou, side: r.value as You["side"] } })));
slider("lev").oninput = () => change({ you: { ...lastYou, leverage: +slider("lev").value } });
slider("margin").oninput = () => {
  const v = +slider("margin").value;
  if (v >= MARGIN.min && v <= MARGIN.max) change({ you: { ...lastYou, margin: v } });
};
slider("margin").onblur = () => change({ you: { ...lastYou, margin: +slider("margin").value || lastYou.margin } });

$("play").onclick = () => play(!playing);
slider("scrub").oninput = () => goTo(+slider("scrub").value);
const chartEl = $("chart");
const scrubTo = (e: PointerEvent) => run && goTo(chart.frameAt(e.clientX - chartEl.getBoundingClientRect().left));
chartEl.onpointerdown = (e) => { chartEl.setPointerCapture(e.pointerId); scrubTo(e); };
chartEl.onpointermove = (e) => { if (chartEl.hasPointerCapture(e.pointerId)) scrubTo(e); };

const dots = $("dots"), tip = $("dot-tip");
dots.onpointermove = (e) => {
  if (!run) return;
  const box = dots.getBoundingClientRect();
  const i = field.hit(e.clientX - box.left, e.clientY - box.top);
  field.point(i);
  tip.hidden = i < 0;
  if (i < 0) return;
  const f = Math.floor(frame);
  const side = run.lots[i] > 0 ? "Long" : "Short";
  const status = run.closedAt[i] >= 0 && run.closedAt[i] <= f ? `Closed out at ${clock(run, run.closedAt[i])}`
    : run.forcedAt[i] >= 0 && run.forcedAt[i] <= f ? `Winning, but force-closed at ${clock(run, run.forcedAt[i])}` : "Still open";
  tip.innerHTML = `<b>${i === TRADERS ? "You: " : ""}${side} ${coins(run, run.lots[i])} at ${run.leverage[i]}x</b><br>${run.liqPrice[i] ? `Closed out if the price ${run.lots[i] > 0 ? "falls" : "rises"} to ${price(run, run.liqPrice[i])}` : "No price closes this one out"}<br>${status}`;
  const p = field.placeOf(i);
  tip.style.left = `${Math.max(0, Math.min(box.width - 250, p.x + 12))}px`;
  tip.style.top = `${p.y > box.height - 90 ? p.y - 84 : p.y + 12}px`;
};
dots.onpointerleave = () => { field.point(-1); tip.hidden = true; };
hoverFund($("fund-chart"), $("fund-tip"), () => ({ mine: run!, base: defaults.get(settings.market)!, same: isDefault() && !settings.you }));

addEventListener("hashchange", () => { settings = fromHash(location.hash); lastYou = settings.you ?? lastYou; paintControls(); rerun(); });
let resizing = 0;
new ResizeObserver(() => {
  cancelAnimationFrame(resizing);
  resizing = requestAnimationFrame(() => {
    chart.resize();
    field.resize();
    if (run) $("between").style.top = `${field.gapTop}px`;
    drawFund();
    show();
  });
}).observe(document.querySelector(".stage")!);
document.fonts.ready.then(() => { field.resize(); show(); });

paintControls();
rerun();
