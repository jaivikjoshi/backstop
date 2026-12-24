# The data, and a mistake in it

## Sources

Binance USD-margined futures, public daily files for 2025-10-10, BTCUSDT and ETHUSDT. Each file's published
checksum was verified on download.

| File | Used for |
|---|---|
| `aggTrades` | Price and buy/sell volume, in 250 ms steps. 1,531,845 BTC rows in the hour |
| `bookDepth` | Orders waiting near the price, about every 30 seconds |
| `metrics` | Open interest and the long/short account ratio, every 5 minutes |

`backstop prep` turns these into two 180 KB files the page loads.

## The stuck order

`bookDepth` is meant to say how much is for sale within 1% to 5% above the price, and how much is wanted
within 1% to 5% below. For the hour of the crash it's wrong, on both sides, in both markets.

**What gave it away.** Within 1% below the Bitcoin price, the file ends the day with 17.654 BTC at an average of
$121,363. From 19:15 UTC on, 440 snapshots say exactly that, while Bitcoin trades at least $4,000 lower and
at worst nearly $20,000 lower. That looks like a stale order left in Binance's snapshot.

**What it does to the rest.** If that order counts as the best bid, the middle of the market is halfway between
it and the real price, and every "within 1%" band is measured from there. So during the crash "within 1%"
really reached 3% to 11% above the Bitcoin price, and 5% to 14% above Ether's. Read as labelled, the file
overstates Bitcoin's nearby sell orders by about 2 times before the crash and about 5 times in the worst 20 minutes.

**Testing the idea.** The average price inside each band has to fall between that band's edges:

| Bands measured from | BTC | ETH |
|---|---|---|
| The real price (as the file claims) | 0 of 480 | 0 of 480 |
| Halfway to the stuck order | 430 of 480 | 416 of 480 |

`./scripts/check-depth.py` reruns this test. (It needs the raw files in `data/raw`.)

So the band edges are known after all, and the depth can be worked out properly. `decode()` in
`crates/cli/src/prep.rs` does it. After correction, Bitcoin's sell orders within 1% of the price go from
about 1,600 BTC before the crash to a typical 240 BTC between 21:10 and 21:30, and 2 BTC in the thinnest
snapshot. The explanation fits the numbers, but Binance hasn't confirmed it.

## Assumptions

- **Buy orders mirror sell orders.** The buy side of the file only contains the stuck order near the price,
  so there's nothing to recover.
- **Orders come back over five seconds** after being hit. Nothing in the files measures this.
- **Whatever really traded in a quarter second could be traded against here.** Those orders must have
  existed, whatever a 30-second snapshot says.
- **Liquidations stand in for real trades.** Real volume already includes real liquidations, so when this
  exchange force-sells 5 BTC, the next 5 BTC of real selling is skipped.
- **10,000 traders.** Long/short counts and total size are real. Sizes are skewed (each doubling is half as
  likely). Entry prices are drawn from that day's real trades, except that nobody enters below the hour's opening
  price. Leverage is a guess, weighted to low leverage.
- **Maintenance margin is half of initial margin** at every leverage cap. Real exchanges use tiers by position size.
- **Under a tighter cap, people already short of margin topped up** and start the hour with a quarter more
  than maintenance.
- **Funding isn't charged** during the replayed hour.

## What would make it better

Real liquidation prints, per-tier margin tables, and full order book snapshots. With those, the leverage mix
could be fitted rather than guessed.
