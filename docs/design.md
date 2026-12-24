# Backstop: design

A perpetual futures exchange you can crash. It replays October 10, 2025 (over $19B of leveraged
crypto positions liquidated in about a day) through an exchange engine, and lets you change the
rules to see who survives.

## Why

- To understand how a perpetual futures exchange works on the inside, by building one.
- Someone should be able to open the page and understand it in ten seconds, then find an hour's worth
  of real systems work underneath.

## Goals

1. **Engine (Rust):** price-time matching, margin, funding, liquidations, insurance fund, ADL.
2. **Deterministic:** the same commands give the same state hash, natively and in the browser.
3. **Simulator:** random crashes, price gaps, disk faults and restarts, with exact checks that no
   money or position appears or vanishes. Failing runs shrink to a short repro.
4. **Replay page:** the real day at 1:N scale, with rule controls and a "put yourself in" position.
5. **Measured speed** on an Apple M5, reproducible with one command.
6. **Notes and 10 planted bugs** so the code can be studied and debugged, not just read.

## Non-goals

Real money, live trading, user accounts, a network server, multi-node replication, cross-margin
across markets, on-chain settlement. One market per engine instance.

## Anti-goals (a failure even if it works)

- Presenting modelled data as real. Trades, depth, open interest and long/short ratios are real.
  Who held what, and at what leverage, is not public, so it is modelled and labelled.
- Any speed or test number that was not measured here.

## Approaches

| Option | Trade-off | Decision |
|---|---|---|
| **A. One Rust core, compiled natively and to WebAssembly** | One engine to verify; the page needs no server | **Chosen** |
| B. Rust server with a web front end | Shows networking, but costs money to host and can go down | Not chosen |
| C. TypeScript simulation | Fastest to build; no Rust, no systems story | Not chosen |

## Core decisions

- **Integers only.** Prices in ticks, sizes in lots, money in micro-dollars (`i64`, `i128` for products).
- **Cash carries the trade.** A buy does `cash -= price*qty`, a sell does `cash += price*qty`.
  Equity is `cash + pos*mark`. Every trade is then exactly zero-sum with no rounding, so conservation
  can be checked with `==` rather than a tolerance.
- **Order book:** one array of price levels with a three-level bitmap for best-price lookup, and
  linked lists of orders in a slab. It is checked against a slow, obvious reference book.
- **Liquidation waterfall:** cancel orders; sell into the book no worse than the bankruptcy price;
  the insurance fund takes what's left if it can carry it; otherwise the loss rule applies.
- **Loss rules:** `Adl` force-closes the most profitable, most leveraged opposite positions at the
  bankruptcy price. `Haircut` leaves positions open and takes the shortfall from winners' unrealized
  profit, pro rata.
- **Mark price:** outside index, or a blend with the local book. The blend is what lets a venue's
  own liquidations feed back on themselves.
- **Journal:** length + CRC + sequence per command; recovery drops a torn tail; a synced command survives.

## What the replay can and can't say

The outside price path is history and does not react to your rules. Your venue's own book, fund and
accounts do. So the page answers "how would this venue have coped with that day", not "would the
crash have happened". Every quantity is scaled by the same factor.

## Free to change

Names, file layout, page design, scale factor, leverage distribution (documented and labelled).
