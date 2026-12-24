# How it works

Read this with the code open. Four files matter most, in this order: `book.rs`, `engine.rs`, `risk.rs`,
`journal.rs`, all in `crates/core/src`.

## The words

- **Perpetual future:** a bet on a price that never expires. Nobody holds the coin.
- **Long / short:** you gain when the price rises / falls. Every long has a matching short, so what one
  side wins the other loses.
- **Margin:** the money you put up. **Leverage** is position size divided by margin.
- **Mark price:** the price used to value everyone. It comes from outside markets rather than this
  exchange's last trade, so one odd trade can't close people out.
- **Initial margin:** needed to open or grow a position. **Maintenance margin:** the lower amount needed to
  keep it. Below that, you're liquidated.
- **Bankruptcy price:** where closing your position leaves you with exactly nothing.
- **Insurance fund:** the exchange's own money, used when a loser can't pay.
- **ADL (auto-deleveraging):** force-closing winners because nobody else can pay them.

## One command in, events out

The engine is a function: `apply(command)` changes its state and lists what happened in `events`. It never
reads a clock, a random number or a float. The same commands always give the same state, which is why:

- the browser and native builds end with the same fingerprint (`state_hash`),
- a crash is recovered by replaying the log,
- any failure the simulator finds can be reproduced from one seed number.

## Money: cash carries the trade

This is the idea to understand first. Buying does `cash -= price x qty`. Selling does
`cash += price x qty`. You're worth `cash + position x mark`.

Say you deposit $1,000 and buy 1 coin at $5,000. Your cash is now -$4,000 and you hold 1 coin, so you're
worth $1,000. If the mark goes to $5,200 you're worth $1,200. Nothing had to be updated for that to be true.

Each trade moves the same integer from one account to another, so total cash can't change by even one
micro-dollar. `Engine::check` tests that with `==`, not "close enough".

## The order book (`book.rs`)

Three structures work together:

1. **An array with one slot per price.** Finding a price level is one lookup.
2. **A bitmap over that array, summarised twice.** One bit per price says "someone is here", one bit per 64
   of those, and one per 64 again. Finding the next occupied price takes a few bit operations however far away it is.
3. **Orders in a reusable pool**, linked into a queue per price (first come, first served) and a list per
   owner (so "cancel all of mine" is quick).

An order's id contains its slot and a generation number. When a slot is reused the generation goes up, so
an old id can't cancel a new order.

## Margin (`engine.rs`)

`place()` checks the **worst case**: the biggest position you could end up with if every order on one side
filled. `affords()` checks again at each fill, because the price may have moved since the order was placed.

Growing or flipping a position needs initial margin. Shrinking one only needs maintenance margin, since it
makes things safer. Going from +10 to -9 counts as a flip: it closes 10 and opens 9.

## Checking 10,000 accounts in 2.5 microseconds

The obvious way is to add up every account at each price change. Instead, each account stores the range of
prices where it's safe, so the check is `mark < low || mark > high`. That inner loop has no branches, so the
processor compares several accounts at a time.

The stored range is only right if it's refreshed whenever cash or position changes. Every change to cash goes
through `credit()`, which marks the account for refresh, and a position can't change without cash changing
too. One function owns the write so it can't be forgotten.

## When someone can't pay (`risk.rs`)

For each account under maintenance margin:

1. Cancel its orders.
2. Sell the position into the book, at no worse than its bankruptcy price.
3. If some is left, the insurance fund takes it at the bankruptcy price, up to what the fund can carry.
4. If some is still left, the loss rule decides:
   - **ADL:** close it against winners, highest `profit ratio x leverage` first.
   - **Haircut:** the fund takes it anyway, and any debt is trimmed from winners' profits, in proportion.

Under ADL the fund can be closed out as well: if it falls below its own maintenance margin, its position is
closed against winners, at the mark price while it can still pay.

Then repeat until nothing changes, because closing one account can push another under. The fund also sells
what it's holding a little at a time. That can lose money, so everything is settled again afterwards.

## Surviving a crash (`journal.rs`)

Every command is written to a log before it runs, with its length, a checksum and a sequence number. On
restart the log is read until something doesn't add up, and the rest is dropped. A command that was synced
to disk always survives. One that wasn't may be lost, but can never come back changed.

The journal is a format plus recovery, tested against a simulated disk. The page and the benchmark don't write one.

## The simulator (`crates/sim`)

One seed number creates a random exchange (its rules, accounts and fees) and a stream of hostile commands.
After each command:

- **Shadow ledger** (`shadow.rs`): a second, slow, simple exchange that sees only the events. It rebuilds every balance
  and the whole order book, works out margin, funding and entry prices for itself, and must agree exactly.
- **Self-audit:** `Engine::check` recounts everything the engine caches.
- **After a price change:** nobody is left under maintenance margin, and the fund only owes money if no
  winner could have covered it.
- **Power cuts:** at random moments the disk loses unsynced writes, flips bits, adds garbage or repeats an
  old record. The recovered engine must match the state from before the crash.

When a seed fails, `shrink.rs` keeps deleting commands while the failure remains. The bug it found during
the build came down to eight commands.

## Suggested order

1. Run the page and break it. Then `./target/release/backstop replay btc fund=0`.
2. Read `book.rs`, then do practice bugs 5 and 8.
3. Read `engine.rs`, then bugs 1, 2, 3, 4 and 7.
4. Read `risk.rs`, then bugs 9 and 10. Read `journal.rs`, then bug 6.
