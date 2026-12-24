use backstop_core::*;

const USD: i64 = 1_000_000;

fn engine(cfg: Config) -> Engine {
    let mut e = Engine::new(cfg);
    for a in 1..e.config().accounts {
        e.apply(Command::Deposit { acct: a, amount: 100_000 * USD });
    }
    e.apply(Command::Mark { index: 1_000_000 }); // $100,000.0
    e
}
fn place(e: &mut Engine, acct: u32, side: Side, price: u32, qty: i64, tif: Tif) {
    e.apply(Command::Place { acct, side, price, qty, tif, reduce_only: false });
}
use Side::*;
use Tif::*;

#[test]
fn trade_is_zero_sum() {
    let mut e = engine(Config { taker_fee_ppm: 450, maker_fee_ppm: 100, ..Config::default() });
    place(&mut e, 1, Ask, 1_000_007, 1234, Gtc);
    place(&mut e, 2, Bid, 1_000_050, 1234, Ioc);
    assert_eq!(e.pos(1), -1234);
    assert_eq!(e.pos(2), 1234);
    assert!(e.fees() > 0);
    let total: i64 = (0..16).map(|a| e.cash(a)).sum::<i64>() + e.fees();
    assert_eq!(total, 15 * 100_000 * USD);
    e.check().unwrap();
}

#[test]
fn fills_at_maker_price_best_first() {
    let mut e = engine(Config::default());
    place(&mut e, 1, Ask, 1_000_020, 10, Gtc);
    place(&mut e, 2, Ask, 1_000_010, 10, Gtc);
    place(&mut e, 3, Bid, 1_000_020, 15, Gtc);
    let fills: Vec<_> = e.events.iter().filter_map(|x| match *x {
        Event::Fill { maker, price, qty, .. } => Some((maker, price, qty)),
        _ => None,
    }).collect();
    assert_eq!(fills, vec![(2, 1_000_010, 10), (1, 1_000_020, 5)]);
}

#[test]
fn taker_stops_when_margin_runs_out() {
    let mut e = engine(Config::default()); // 50x: $100k carries 50 BTC at $100k
    for _ in 0..10 {
        for a in 3..13 {
            place(&mut e, a, Ask, 1_000_000, 1_000, Gtc);
        }
    }
    // Each order passes the entry check on its own; the position limit still holds.
    for _ in 0..60 {
        place(&mut e, 2, Bid, 1_000_000, 1_000, Ioc);
    }
    assert_eq!(e.pos(2), 50_000);
    assert!(matches!(e.events[0], Event::Rejected(Reject::Margin)));
    e.check().unwrap();
}

#[test]
fn underfunded_maker_is_removed() {
    let mut e = engine(Config::default());
    // Account 1 bids for as much as it can carry at the current mark...
    place(&mut e, 1, Bid, 1_000_000, 50_000, Gtc);
    // ...then the price drops 1%. Filling at the old bid would lose $50k at once and breach margin.
    e.apply(Command::Mark { index: 990_000 });
    place(&mut e, 2, Ask, 1_000_000, 50_000, Ioc);
    assert_eq!(e.pos(1), 0);
    assert!(e.events.iter().any(|x| matches!(x, Event::Canceled { acct: 1, why: CancelWhy::Margin, .. })));
    e.check().unwrap();
}

#[test]
fn post_only_never_takes_and_ioc_never_rests() {
    let mut e = engine(Config::default());
    place(&mut e, 1, Ask, 1_000_000, 10, Gtc);
    place(&mut e, 2, Bid, 1_000_000, 10, PostOnly);
    assert_eq!(e.events, vec![Event::Rejected(Reject::WouldTake)]);
    place(&mut e, 2, Bid, 1_000_000, 25, Ioc);
    assert_eq!(e.pos(2), 10);
    assert_eq!(e.book().best_bid(), None);
}

#[test]
fn self_trade_cancels_resting() {
    let mut e = engine(Config::default());
    place(&mut e, 1, Ask, 1_000_000, 10, Gtc);
    place(&mut e, 2, Ask, 1_000_000, 10, Gtc);
    place(&mut e, 1, Bid, 1_000_000, 10, Ioc);
    assert_eq!((e.pos(1), e.pos(2)), (10, -10));
    assert_eq!(e.book().best_ask(), None);
    e.check().unwrap();
}

#[test]
fn reduce_only_cannot_flip() {
    let mut e = engine(Config::default());
    place(&mut e, 1, Ask, 1_000_000, 10, Gtc);
    place(&mut e, 2, Bid, 1_000_000, 10, Ioc);
    place(&mut e, 3, Bid, 999_990, 100, Gtc);
    e.apply(Command::Place { acct: 2, side: Ask, price: 999_990, qty: 100, tif: Ioc, reduce_only: true });
    assert_eq!(e.pos(2), 0);
    e.apply(Command::Place { acct: 2, side: Ask, price: 999_990, qty: 100, tif: Ioc, reduce_only: true });
    assert_eq!(e.events, vec![Event::Rejected(Reject::NothingToReduce)]);
}

#[test]
fn withdraw_cannot_breach_initial_margin() {
    let mut e = engine(Config::default());
    place(&mut e, 1, Ask, 1_000_000, 10_000, Gtc);
    place(&mut e, 2, Bid, 1_000_000, 10_000, Ioc); // $1M position needs $20k
    e.apply(Command::Withdraw { acct: 2, amount: 80_000 * USD + 1 });
    assert_eq!(e.events, vec![Event::Rejected(Reject::Margin)]);
    e.apply(Command::Withdraw { acct: 2, amount: 80_000 * USD });
    assert_eq!(e.equity(2), 20_000 * USD);
    e.check().unwrap();
}

#[test]
fn funding_is_conserved() {
    let mut e = engine(Config::default());
    place(&mut e, 1, Ask, 1_000_000, 777, Gtc);
    place(&mut e, 2, Bid, 1_000_000, 333, Ioc);
    place(&mut e, 3, Bid, 1_000_000, 444, Ioc);
    e.apply(Command::Mark { index: 1_000_003 });
    let before = e.cash(2);
    e.apply(Command::Funding { rate_ppm: 137 });
    assert!(e.cash(2) < before);
    assert!((0..16).contains(&e.cash(FUND)));
    e.check().unwrap();
}

#[test]
fn same_commands_same_hash() {
    let run = |last: i64| {
        let mut e = engine(Config::default());
        place(&mut e, 1, Ask, 1_000_100, 10, Gtc);
        place(&mut e, 2, Bid, 1_000_100, last, Gtc);
        e.state_hash()
    };
    assert_eq!(run(4), run(4));
    assert_ne!(run(4), run(5));
}
