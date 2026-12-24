# Backstop

A perpetual futures exchange you can crash.

On October 10, 2025, exchanges force-closed over $19 billion of leveraged crypto positions in about a day.
Backstop runs the worst hour of it through a working exchange engine at 1/100 of Binance's size. Change the
rules, such as the leverage cap or the insurance fund, and see who gets closed out.

![The replay page at the bottom of the crash, with no insurance fund and few orders to trade against](docs/img/page.png)

- **Engine:** Rust, one thread, whole numbers only, no outside libraries.
- **Page:** the same engine compiled to a 75 KB WebAssembly file. The full hour, about 750,000 commands, reruns
  in 0.1 to 0.6 seconds.
- **Simulator:** random markets, price gaps, power cuts and disk faults, checked after every command by a
  second exchange that shares no accounting code with the first.

Play money only. It isn't connected to any exchange.

**Contents:** [Run it](#run-it) · [What it shows](#what-it-shows) · [How it fits together](#how-it-fits-together) ·
[The engine](#the-engine) · [The replay](#the-replay) · [The testing](#the-testing) · [Speed](#speed) ·
[What's real](#whats-real-and-whats-modelled) · [Code map](#code-map)

## Run it

```bash
npm --prefix web install
```

```bash
npm --prefix web run dev
```

Then open http://localhost:5199. The crash data and the WebAssembly file are already in `web/public`, so you
don't need Rust just to look.

## What it shows

Each new low closes out another group of traders. When the price recovers, they're already gone.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/img/hour-dark.svg">
  <img alt="Bitcoin falls from $116,979 to $101,666 at about 21:20 UTC, then recovers to $111,243. Traders closed out rise in steps to 800 at the low and stay there." src="docs/img/hour-light.svg">
</picture>

Changing the rules changes who pays:

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/img/rules-dark.svg">
  <img alt="Closed out and winners force-closed. Default: 800 and 0. No insurance fund: 800 and 393. No fund with 5% of the orders: 800 and 752. 5x cap: 1,795 and 0. 3x cap: 0 and 0." src="docs/img/rules-light.svg">
</picture>

- **No insurance fund:** the same people are closed out, but now 393 winning traders lose their positions to
  cover the losses, giving up $26,745. With few orders to trade against it's 752 traders and $50,461.
- **A 5x cap closes out more people than a 125x cap.** That's the surprising one. Here a lower cap also raises
  the margin everyone must keep, from 0.4% to 10% of their position. Someone at 5x used to survive a fall of
  nearly 20%, and now goes after about 11%.

Bitcoin, 10,000 modelled traders, money at 1/100 scale.

## How it fits together

```mermaid
flowchart LR
  A["Binance's public files<br/>1.5M Bitcoin trade rows"] -->|prep| B["Crash file<br/>180 KB"]
  B --> C["Replay<br/>14,400 steps of 250 ms"]
  C -->|commands| D(["Engine"])
  D -->|events| C
  C --> E["Web page<br/>(WebAssembly)"]
  C --> F["Command line<br/>(native)"]
  G["Simulator"] -->|hostile commands| D
  D -->|events| H["Second ledger"]
  H -->|must agree| G
```

There is one engine. The page, the command line and the simulator all run the same code, so testing it once
tests it everywhere.

## The engine

### Same commands in, same state out

The engine is one function, `apply(command)`. It changes the state and lists what happened. It never reads a
clock, a random number or a decimal, so the same commands always end in exactly the same state.

```mermaid
flowchart LR
  A["Command<br/>deposit, order, cancel, new price"] --> B(["apply()"])
  B --> C["New state"]
  B --> D["Events<br/>fill, liquidation, fee"]
```

That one property pays for three others: the browser and native builds can be compared by fingerprint, a crash
can be recovered by replaying a log, and any bug can be reproduced from one seed number.

### Cash carries the trade

Buying subtracts the full cost from your cash. Selling adds it. You're worth `cash + position × price`.

| What happens | Cash | Position | Price | Worth |
|---|---|---|---|---|
| You deposit $12,000 | $12,000 | 0 | $120,000 | $12,000 |
| You buy 1 BTC, 10x leverage | -$108,000 | 1 BTC | $120,000 | $12,000 |
| The price rises | -$108,000 | 1 BTC | $125,000 | $17,000 |
| The price falls | -$108,000 | 1 BTC | $110,000 | $2,000 |

A price change updates nobody's balance. And because each trade moves the same whole number from one account to
another, the total can be checked with `==` instead of "close enough".

### The order book

Each price has a slot in an array, holding a queue of orders, first come, first served. A bitmap marks which
slots are in use.

```
price     100    101    102    103    104    105    106
queue     A, B    ·      C      ·      ·      D     E, F
in use     1      0      1      0      0      1      1
                         ↑                    ↑
                     best buy             best sell
```

Bitcoin needs about 2 million slots, and most are empty. To skip them, the bitmap is summarised twice: one bit
stands for 64 prices, and one bit above that for 4,096. Finding the next order takes a few steps however far
away it is.

### When a trader can't pay

Take the trader above, with $12,000 behind 1 BTC. At a 0.4% maintenance margin they're liquidated just under
$108,434. Selling at $108,000 would leave them with exactly nothing, which is their **bankruptcy price**.

```mermaid
flowchart TD
  A["Worth less than maintenance margin"] --> B["Cancel their orders"]
  B --> C["Sell into the book,<br/>no worse than the bankruptcy price"]
  C -->|all sold| Z["Closed"]
  C -->|some left| D["The insurance fund takes<br/>what it can carry"]
  D -->|all taken| Z
  D -->|some left| E{"Loss rule"}
  E -->|ADL| F["Force-close winners:<br/>most profit × leverage first"]
  E -->|Haircut| G["The fund takes it. Any debt is<br/>trimmed from winners' profits"]
  F --> Z
  G --> Z
  Z --> H["Check everyone again:<br/>one can sink another"]
```

### Checking 10,000 accounts in 2.5 microseconds

Adding up every account at every price change is slow. Instead, each account stores the range of prices where
it's safe, and the check becomes two comparisons:

```
unsafe = price < low  or  price > high
```

The loop has no branches, so the processor checks several accounts at once. A range is only worked out again
when that account's cash or position changes.

### Surviving a power cut

Every command goes into a log before it runs:

```
┌──────────┬────────────┬────────────┬───────────┐
│ length   │ checksum   │ sequence   │ command   │
│ 4 bytes  │ 4 bytes    │ 8 bytes    │           │
└──────────┴────────────┴────────────┴───────────┘
```

On restart the log is read until a record doesn't add up, and the rest is dropped. A command that reached the
disk always survives. One that didn't may be lost, but never comes back changed. This is tested against a
simulated disk. The page and the benchmark don't write a log.

## The replay

Every 250 ms of the crash becomes four actions:

```mermaid
flowchart LR
  A["1. Place buy and sell orders<br/>around the real price"] --> B["2. Update the price"]
  B --> C["3. Liquidate<br/>whoever can't pay"]
  C --> D["4. Send in the rest of<br/>the real buying and selling"]
  D -->|next 250 ms| A
```

Real volume already includes real liquidations. So when Backstop force-sells 5 BTC, it skips the next 5 BTC of
real selling. Otherwise the crash would be counted twice.

**A mistake in the data.** Binance's order book file for that day has a buy order stuck at $121,363 while
Bitcoin traded as much as $19,700 lower. It drags the middle of the market upwards, so the file overstates nearby
sell orders by about 2 times before the crash and 5 times during it. The test: does the
average price in each band fall inside that band?

| Bands measured from | Bitcoin | Ether |
|---|---|---|
| The real price, as the file claims | 0 of 480 fit | 0 of 480 fit |
| Halfway to the stuck order | **430 of 480** | **416 of 480** |

Knowing the cause makes it possible to correct for it. More in [docs/notes/data.md](docs/notes/data.md).

## The testing

One seed number creates a random exchange and a stream of hostile commands. After each one, a second ledger
(slow, simple and separate) works out every balance and order from the events alone, and has to match exactly.
At random moments the power is cut and the log damaged, and the recovered engine has to match too.

```mermaid
flowchart LR
  S["Seed number"] --> T["Random exchange,<br/>hostile commands"]
  T --> E(["Engine"])
  E --> A["Second ledger<br/>agrees?"]
  E --> B["Its own recount<br/>agrees?"]
  E --> C["Same state after<br/>a power cut?"]
  A -->|no| X["Save the seed, and cut the<br/>commands down if possible"]
  B -->|no| X
  C -->|no| X
```

It has found two real bugs so far:

- **While the engine was being built:** the insurance fund could lose money just after the step that checked it
  was solvent. The simulator cut the failing run down to the eight commands that caused it.
- **After billions of clean commands:** the list of traders to deleverage was made once per price or funding
  update. A liquidation later in the same update could fill someone's resting order and give them a new
  position, but they weren't on the list, so the fund was left with a debt that trader could have covered.

**Testing the test.** A simulator that always passes proves little, so 16 bugs were planted in the engine, one
at a time. The first version caught 8. The misses showed what the second ledger wasn't checking (margin,
funding, entry prices, hand-over prices). It now catches all 16.

A run of 5.7 billion commands and 65 million power cuts passed on December 23, 2026. The second bug turned up
the next night, 9.1 billion commands into a longer run. Both bugs now have their own unit test, and the fixed
engine has since passed 17.2 billion new commands and 194 million power cuts.

| Check | Command | Takes |
|---|---|---|
| Unit tests | `cargo test --release --workspace` | seconds |
| Random crashes and faults | `cargo run --profile sim -p backstop-sim -- --seconds 60` | as long as you like |
| The same, for hours, in the background | `./scripts/overnight` | 8 hours |
| Does the simulator catch planted bugs? | `./scripts/test-the-tests` | about 1 minute |
| Browser and native builds end in the same state | `node scripts/check-wasm.mjs` | seconds |
| All 864 rule combinations on the page | `node scripts/check-replay.mjs` | 25 seconds |
| Is the stuck order real? | `./scripts/check-depth.py` | seconds |

## Speed

`./target/release/backstop bench` on an Apple M5: one engine, one core, in memory. Network and disk are not
included.

| Work | Rate | Median | 99% under |
|---|---|---|---|
| Order flow (50% new, 40% cancel, 10% trade), 1,000 accounts | 25 million commands/s | 42 ns | 209 ns |
| The crash hour, 10,000 accounts | 11 million commands/s | 42 ns | 2.5 µs |
| Re-checking 10,000 accounts after a price change | 0.41 million/s | 2.5 µs | 2.6 µs |

The clock on this machine can't see steps shorter than 41 ns, so the 42 ns medians mean "one tick".

## What's real and what's modelled

| | |
|---|---|
| **Real** | Every trade, total open interest, and how many accounts were long or short, from Binance's public files |
| **Worked out** | The orders waiting near the price, corrected for the stuck order. Buy orders mirror sell orders |
| **Modelled** | The 10,000 traders. No exchange publishes who holds what at which leverage |

The leverage mix was set so Bitcoin's open interest falls about as much as it did: 17.5% here, 17.1% really.
Ether wasn't used to set it, so it's the fairer test: 19.7% here, 15.0% really.

**The main limit:** the price follows history whatever rules you choose. Backstop answers "how would this
exchange have coped with that hour", not "would the crash have happened".

## Code map

| Where | What |
|---|---|
| [crates/core](crates/core/src) | The engine: `book.rs`, `engine.rs`, `risk.rs`, `journal.rs` |
| [crates/sim](crates/sim/src) | The simulator and its second ledger |
| [crates/replay](crates/replay/src) | The crash hour: data format, modelled traders, market makers |
| [crates/cli](crates/cli/src) | Data preparation, command-line replay, benchmark |
| [crates/wasm](crates/wasm/src) | The engine's doorway into the browser |
| [web](web/src) | The page. TypeScript and canvas, no framework |
| [docs/notes](docs/notes) | A longer explanation, and the data |
| [practice](practice/bug) | Ten planted bugs to hunt: `./practice/bug list` |

To rebuild everything from scratch you need Rust, and the raw Binance files in `data/raw`:

```bash
cargo build --release && ./target/release/backstop prep && ./scripts/build-wasm.sh && node scripts/readme-charts.mjs
```
