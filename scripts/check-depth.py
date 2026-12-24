#!/usr/bin/env python3
"""Tests the claim in docs/notes/data.md: a stuck buy order skews Binance's depth file for October 10.

The file says how much was waiting between 1% and 2% from the price, 2% and 3%, and so on. The average
price inside each of those bands has to lie between the band's edges. This counts how often it does, with
the edges measured from the real price and then from halfway to the stuck order.
"""
import io, struct, zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
START = (20 * 60 + 45) * 60  # the hour begins at 20:45 UTC


def prices(name):
    raw = (ROOT / f"web/public/tape-{name}.bin").read_bytes()
    w = struct.unpack(f"<{len(raw) // 4}I", raw)
    entries, depth, interest, steps = w[7:11]
    at = 11 + entries + depth * 24 + interest * 2
    assert at + steps * 3 == len(w), "the tape layout has changed"
    return [w[at + 3 * k] / w[3] for k in range(steps)]


def snapshots(symbol):
    z = zipfile.ZipFile(ROOT / f"data/raw/{symbol}-bookDepth-2025-10-10.zip")
    lines = io.TextIOWrapper(z.open(z.namelist()[0]))
    next(lines)
    out = {}
    for line in lines:
        stamp, pct, coins, usd = line.split(",")
        h, m, s = map(int, stamp[11:].split(":"))
        out.setdefault(h * 3600 + m * 60 + s, {})[float(pct)] = (float(coins), float(usd))
    return out


for symbol, name in (("BTCUSDT", "btc"), ("ETHUSDT", "eth")):
    px, snaps = prices(name), snapshots(symbol)
    coins, usd = snaps[max(snaps)][-1.0]
    stuck = usd / coins
    same = [t for t, r in snaps.items() if abs(r[-1.0][1] / r[-1.0][0] - stuck) < 0.01]
    print(f"{symbol}: within 1% below, the day ends with {coins:g} coins at an average of ${stuck:,.2f}.")
    print(f"  {len(same)} of {len(snaps)} snapshots say exactly that, the first at {min(same) // 3600:02}:{min(same) // 60 % 60:02} UTC.")
    fits = {"the real price": 0, "halfway to the stuck order": 0}
    bands, reach = 0, []
    for t, r in sorted(snaps.items()):
        k = (t - START) * 4
        if not 0 <= k < len(px):
            continue
        near = px[max(0, k - 8) : k + 9]  # the snapshot's clock is only good to a second or two
        lo, hi = min(near), max(near)
        reach.append(((stuck + px[k]) / 2 * 1.01 / px[k] - 1) * 100)
        for p in (2.0, 3.0, 4.0, 5.0):
            average = (r[p][1] - r[p - 1][1]) / (r[p][0] - r[p - 1][0])
            bands += 1
            for label, a, b in (("the real price", lo, hi), ("halfway to the stuck order", (stuck + lo) / 2, (stuck + hi) / 2)):
                fits[label] += a * (1 + (p - 1) / 100) <= average <= b * (1 + p / 100)
    for label, n in fits.items():
        print(f"  measured from {label}: {n} of {bands} bands make sense")
    print(f"  so 'within 1% above' really reached {min(reach):.1f}% to {max(reach):.1f}% above the price\n")
