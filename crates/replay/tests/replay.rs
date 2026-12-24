use backstop_core::{LossRule, Side};
use backstop_replay::population::{traders, SCALE, TRADERS};
use backstop_replay::{tape::Tape, Params, Replay, You, FIRST, NEVER};

fn tape(name: &str) -> Tape {
    let path = format!("{}/../../web/public/tape-{name}.bin", env!("CARGO_MANIFEST_DIR"));
    Tape::parse(&std::fs::read(path).unwrap()).unwrap()
}

#[test]
fn population_matches_open_interest_and_account_ratio() {
    for name in ["btc", "eth"] {
        let t = tape(name);
        let p = traders(&t);
        for side in [Side::Bid, Side::Ask] {
            let lots: i64 = p.iter().filter(|x| x.side == side).map(|x| x.lots).sum();
            assert_eq!(lots, t.open_interest as i64 / SCALE);
        }
        let longs = p.iter().filter(|x| x.side == Side::Bid).count() as f64;
        let ratio = longs / (TRADERS as f64 - longs);
        assert!((ratio / (t.long_short_ppm as f64 / 1e6) - 1.0).abs() < 0.001);
    }
}

#[test]
fn everyone_opens_as_planned_under_every_cap() {
    let t = tape("btc");
    let people = traders(&t);
    for max_leverage in [125, 20, 5, 1] {
        let r = Replay::new(&t, Params { max_leverage, ..Params::default() });
        r.engine.check().unwrap();
        assert_eq!(r.engine.stats().liquidations, 0);
        for (i, p) in people.iter().enumerate() {
            assert_eq!(r.engine.pos(FIRST + i as u32), p.side.sign() * p.lots);
        }
    }
}

#[test]
fn extremes_finish_and_balance() {
    let t = tape("btc");
    for loss_rule in [LossRule::Adl, LossRule::Haircut] {
        for liquidity_pct in [0, 100] {
            let you = Some(You { side: Side::Bid, leverage: 125, margin_usd: 10_000 });
            let o = Replay::new(&t, Params { max_leverage: 125, fund_usd: 0, loss_rule, liquidity_pct, you }).run();
            assert!(o.liquidated_at[TRADERS] != NEVER, "125x long survived a 13% drop");
            assert!(o.equity_end.iter().all(|e| *e >= 0));
        }
    }
}

#[test]
fn same_rules_same_hash() {
    let t = tape("eth");
    let run = || Replay::new(&t, Params::default()).run().hash;
    assert_eq!(run(), run());
}
