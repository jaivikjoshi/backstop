# Backstop

A perpetual futures exchange you can crash.

On October 10, 2025, exchanges force-closed over $19 billion of leveraged crypto positions in about a
day. Backstop runs the worst hour of it, 20:45 to 21:45 UTC, through a working exchange engine at 1/100
of Binance's size. Change the rules and see who gets closed out.

- **Engine:** Rust, one thread, integers only. Order matching, margin, funding, liquidation, insurance
  fund, and two ways of sharing losses the fund can't cover.
- **Page:** the same engine compiled to a 74 KB WebAssembly file. A full hour (about 750,000 commands)
  replays in 0.1 to 0.6 seconds in the browser, so every rule change shows its result almost at once.
- **Simulator:** random markets, price gaps, crashes and disk faults, checked after every command by a
  second exchange that shares no accounting code with the first.

Play money only. It isn't connected to any exchange.

## Run it

```bash
npm --prefix web install
```

```bash
npm --prefix web run dev
```

Then open http://localhost:5199. The tapes and the WebAssembly file are already in `web/public`.

To rebuild those from scratch you need Rust, and the raw Binance files in `data/raw` for `prep`:

```bash
cargo build --release && ./target/release/backstop prep && ./scripts/build-wasm.sh
```

## What it shows

Bitcoin, 10,000 modelled traders. "Closed out" means liquidated. Money is at 1/100 scale.

| Rules | Closed out | Winners force-closed | Taken from winners |
|---|---|---|---|
| Default: 125x cap, $1M fund | 800 | 0 | $0 |
| No insurance fund | 800 | 393 | $26,745 |
| No fund, 5% of the real orders to trade with | 800 | 752 | $50,461 |
| 5x cap | **1,795** | 0 | $0 |
| 3x cap | 0 | 0 | $0 |

The 5x row is the surprising one. Here a lower cap also raises the margin everyone must keep (half the
opening requirement), so people who would have survived at 5x with loose rules are closed out sooner.
The insurance fund ends the hour with $3.9M instead of $1.1M, because it collects what's left of their margin.

## How it's checked

| Check | Command | Takes |
|---|---|---|
| Unit tests | `cargo test --release --workspace` | seconds |
| Random crashes and faults | `cargo run --profile sim -p backstop-sim -- --seconds 60` | as long as you like |
| The same, for hours, in the background | `./scripts/overnight` | 8 hours |
| Does the simulator catch bugs? Plants 16, one at a time | `./scripts/test-the-tests` | about 1 minute |
| Browser and native builds end in the same state | `node scripts/check-wasm.mjs` | seconds |
| Is the stuck order in Binance's file real? | `./scripts/check-depth.py` | seconds |
| All 864 rule combinations on the page | `node scripts/check-replay.mjs` | 25 seconds |

The first version of the simulator missed 8 of those 16 planted bugs, and 4 of them got past the unit
tests too. The ledger now checks margin, funding, entry prices and hand-over prices itself, and catches all 16.

## Speed

`./target/release/backstop bench` on an Apple M5, one engine on one core, in memory. Networking and disk
are not included.

| Work | Rate | Median | 99% under |
|---|---|---|---|
| Order flow (50% new, 40% cancel, 10% trade), 1,000 accounts | 25 million commands/s | 42 ns | 209 ns |
| The crash hour, 10,000 accounts | 11 million commands/s | 42 ns | 2.5 µs |
| Re-checking 10,000 accounts after a price change | 0.41 million/s | 2.5 µs | 2.6 µs |

The clock on this machine can't see steps shorter than 41 ns, so the 42 ns medians mean "one tick".

## What's real and what's modelled

Real, from Binance's public files: every trade, total open interest, and how many accounts were long or short.

Worked out: the orders waiting near the price. Binance's file has a stuck order in it that overstates them by
about 2 to 5 times, so they're corrected here. `./scripts/check-depth.py` shows the evidence.

Modelled: the traders. No exchange publishes who holds what at which leverage. The leverage mix was set so
Bitcoin's open interest falls about as much as it did (17.5% here, 17.1% really). Ether wasn't used to set
it, so it's the fairer test: 19.7% here, 15.0% really.

The price follows history whatever rules you choose. Backstop answers "how would this exchange have coped
with that hour", not "would the crash have happened". More in [docs/notes/data.md](docs/notes/data.md).

## Find your way around

| Where | What |
|---|---|
| [crates/core](crates/core/src) | The engine: `book.rs`, `engine.rs`, `risk.rs`, `journal.rs` |
| [crates/sim](crates/sim/src) | The simulator and its independent ledger |
| [crates/replay](crates/replay/src) | The crash hour: data format, modelled traders, market makers |
| [crates/cli](crates/cli/src) | Data preparation, command-line replay, benchmark |
| [web](web/src) | The page. TypeScript and canvas, no framework |
| [docs/notes](docs/notes) | How it works, and the data |
| [practice](practice/bug) | Ten planted bugs to hunt: `./practice/bug list` |
