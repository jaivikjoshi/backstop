use backstop_core::*;
use Side::*;
use Tif::*;

const USD: i64 = 1_000_000;

/// `deposits[i]` funds account i+1; the fund gets `fund`. Mark starts at $100,000.
fn setup(cfg: Config, fund: i64, deposits: &[i64]) -> Engine {
    let mut e = Engine::new(Config { accounts: deposits.len() as u32 + 1, ..cfg });
    if fund > 0 {
        e.apply(Command::Deposit { acct: FUND, amount: fund * USD });
    }
    for (i, d) in deposits.iter().enumerate() {
        e.apply(Command::Deposit { acct: i as u32 + 1, amount: d * USD });
    }
    e.apply(Command::Mark { index: 1_000_000 });
    e
}
fn place(e: &mut Engine, acct: u32, side: Side, price: u32, qty: i64, tif: Tif) {
    e.apply(Command::Place { acct, side, price, qty, tif, reduce_only: false });
}
/// `long` buys `qty` lots from `short` at `price`.
fn open(e: &mut Engine, long: u32, short: u32, price: u32, qty: i64) {
    place(e, short, Ask, price, qty, Gtc);
    place(e, long, Bid, price, qty, Ioc);
    assert_eq!(e.book().best_ask(), None);
}

#[test]
fn closes_into_book_above_bankruptcy() {
    // 1 BTC long on $3,000: bankrupt at $97,000, maintenance about $97,980.
    let mut e = setup(Config::default(), 0, &[3_000, 1_000_000, 1_000_000]);
    open(&mut e, 1, 2, 1_000_000, 1_000);
    place(&mut e, 3, Bid, 978_000, 5_000, Gtc);
    e.apply(Command::Mark { index: 979_000 });
    assert_eq!(e.pos(1), 0);
    assert_eq!(e.pos(3), 1_000);
    assert_eq!(e.equity(1), 800 * USD); // sold at $97,800
    assert_eq!(e.stats().liq_book, 1_000);
    e.check().unwrap();
}

#[test]
fn fund_takes_the_rest() {
    let mut e = setup(Config::default(), 1_000_000, &[3_000, 1_000_000, 1_000_000]);
    open(&mut e, 1, 2, 1_000_000, 1_000);
    place(&mut e, 3, Bid, 975_000, 400, Gtc);
    place(&mut e, 3, Bid, 960_000, 9_000, Gtc); // below bankruptcy, must not be used by the trader
    e.apply(Command::Mark { index: 978_000 });
    assert_eq!(e.pos(1), 0);
    assert!(e.equity(1) >= 0 && e.equity(1) < USD);
    assert_eq!(e.stats().liq_book, 400);
    assert_eq!(e.stats().liq_fund, 600);
    assert_eq!(e.stats().liq_adl, 0);
    e.check().unwrap();
}

#[test]
fn adl_when_fund_is_empty() {
    let mut e = setup(Config::default(), 0, &[3_000, 1_000_000]);
    open(&mut e, 1, 2, 1_000_000, 1_000);
    e.apply(Command::Mark { index: 950_000 }); // straight through bankruptcy, empty book
    assert_eq!((e.pos(1), e.pos(2)), (0, 0));
    assert_eq!(e.stats().liq_adl, 1_000);
    // The short made $3,000 (all the long had), not the $5,000 its position showed.
    assert_eq!(e.equity(2), 1_003_000 * USD);
    assert_eq!(e.equity(1), 0);
    e.check().unwrap();
}

#[test]
fn adl_picks_most_profitable_and_leveraged_first() {
    let mut e = setup(Config::default(), 0, &[3_000, 1_000_000, 20_000, 1_000_000]);
    open(&mut e, 4, 2, 1_000_000, 1_000); // short 2: same entry, low leverage
    open(&mut e, 1, 3, 1_000_000, 1_000); // short 3: same entry, high leverage
    e.apply(Command::Mark { index: 960_000 });
    assert_eq!(e.pos(1), 0);
    assert_eq!(e.pos(3), 0, "the leveraged winner goes first");
    assert_eq!(e.pos(2), -1_000);
    e.check().unwrap();
}

#[test]
fn haircut_keeps_positions_open() {
    let cfg = Config { loss_rule: LossRule::Haircut, ..Config::default() };
    let mut e = setup(cfg, 0, &[3_000, 1_000_000, 1_000_000]);
    open(&mut e, 1, 2, 1_000_000, 1_000);
    e.apply(Command::Mark { index: 950_000 });
    assert_eq!(e.pos(1), 0);
    assert_eq!(e.pos(2), -1_000, "winner keeps the position");
    assert_eq!(e.pos(FUND), 1_000);
    assert_eq!(e.stats().liq_adl, 0);
    assert_eq!(e.stats().haircut_paid, 2_000 * USD);
    assert_eq!(e.equity(FUND), 0);
    assert_eq!(e.equity(2), 1_003_000 * USD);
    e.check().unwrap();
}

#[test]
fn gap_through_everyone_leaves_no_negative_trader() {
    for rule in [LossRule::Adl, LossRule::Haircut] {
        let deposits: Vec<i64> = (0..40).map(|i| if i % 2 == 0 { 2_100 + i * 90 } else { 60_000 }).collect();
        let mut e = setup(Config { loss_rule: rule, ..Config::default() }, 5_000, &deposits);
        for i in 0..20 {
            open(&mut e, 2 * i + 1, 2 * i + 2, 1_000_000, 1_000);
        }
        e.apply(Command::Mark { index: 600_000 });
        for a in 1..41 {
            assert!(e.equity(a) >= 0, "{rule:?} account {a} has {}", e.equity(a));
        }
        assert_eq!(e.stats().liquidations, 20);
        assert_eq!(e.stats().worst_bad_debt, 0);
        e.check().unwrap();
    }
}

#[test]
fn own_resting_orders_are_cancelled_first() {
    let mut e = setup(Config::default(), 0, &[3_000, 1_000_000, 1_000_000]);
    open(&mut e, 1, 2, 1_000_000, 1_000);
    place(&mut e, 1, Ask, 1_010_000, 1_000, Gtc); // its own take-profit
    place(&mut e, 3, Bid, 978_000, 5_000, Gtc);
    e.apply(Command::Mark { index: 979_000 });
    assert_eq!(e.pos(1), 0);
    assert_eq!(e.book().best_ask(), None);
    e.check().unwrap();
}

#[test]
fn empty_book_terminates_with_no_counterparty_profit() {
    // Both sides nearly broke: whoever loses, the other has little to give.
    let mut e = setup(Config::default(), 0, &[2_100, 2_100]);
    open(&mut e, 1, 2, 1_000_000, 1_000);
    e.apply(Command::Mark { index: 1 });
    assert_eq!(e.pos(1), 0);
    assert!(e.equity(1) >= 0 && e.equity(2) >= 0);
    e.check().unwrap();
}

#[test]
fn short_squeeze_mirrors_the_crash() {
    let mut e = setup(Config::default(), 0, &[1_000_000, 3_000]);
    open(&mut e, 1, 2, 1_000_000, 1_000);
    e.apply(Command::Mark { index: 1_050_000 });
    assert_eq!((e.pos(1), e.pos(2)), (0, 0));
    assert_eq!(e.equity(1), 1_003_000 * USD);
    e.check().unwrap();
}

#[test]
fn fund_sells_down_its_inventory() {
    let mut e = setup(Config { unwind_div: 2, ..Config::default() }, 1_000_000, &[3_000, 1_000_000, 1_000_000]);
    open(&mut e, 1, 2, 1_000_000, 1_000);
    e.apply(Command::Mark { index: 975_000 });
    assert_eq!(e.pos(FUND), 1_000);
    place(&mut e, 3, Bid, 975_000, 5_000, Gtc);
    for _ in 0..12 {
        e.apply(Command::Mark { index: 975_000 });
    }
    assert_eq!(e.pos(FUND), 0);
    e.check().unwrap();
}

#[test]
fn book_weighted_mark_feeds_back() {
    let cfg = Config { mark_book_bps: 5_000, ..Config::default() };
    let mut e = setup(cfg, 0, &[1_000_000, 1_000_000]);
    place(&mut e, 1, Bid, 980_000, 10, Gtc);
    place(&mut e, 2, Ask, 980_010, 10, Gtc);
    e.apply(Command::Mark { index: 1_000_000 });
    assert_eq!(e.mark(), 990_002);
}

#[test]
fn solvent_fund_is_deleveraged_at_mark_not_at_its_bankruptcy_price() {
    // The fund takes 1 BTC with 10% margin, then the price falls until it is thin but not broke.
    let mut e = setup(Config::default(), 12_000, &[3_000, 1_000_000]);
    open(&mut e, 1, 2, 1_000_000, 1_000);
    e.apply(Command::Mark { index: 975_000 });
    assert_eq!(e.pos(FUND), 1_000);
    e.apply(Command::Mark { index: 858_000 }); // fund: 12,000 - (97,000 - 85,800) = 800
    assert_eq!(e.pos(FUND), 0);
    assert_eq!(e.equity(FUND), 800 * USD, "a solvent fund keeps what it has left");
    e.check().unwrap();
}

#[test]
fn winner_skipped_for_one_loser_still_serves_the_next() {
    // Account 3 can't afford the first loser's bankruptcy price but can afford the second's.
    let mut e = setup(Config::default(), 0, &[2_100, 9_000, 2_100, 9_000]);
    open(&mut e, 1, 3, 1_000_000, 1_000);
    open(&mut e, 2, 4, 1_000_000, 1_000);
    e.apply(Command::Mark { index: 700_000 });
    assert_eq!((1..5).map(|a| e.pos(a)).collect::<Vec<_>>(), vec![0, 0, 0, 0]);
    assert_eq!(e.stats().worst_bad_debt, 0);
    e.check().unwrap();
}

/// Found by the simulator (seed 2): the fund's own selling happened after its solvency check.
#[test]
fn fund_selling_at_a_loss_is_still_covered() {
    let cfg = Config { loss_rule: LossRule::Haircut, unwind_slip_bps: 200, unwind_div: 1, ..Config::default() };
    let mut e = setup(cfg, 0, &[3_000, 1_000_000, 1_000_000]);
    open(&mut e, 1, 2, 1_000_000, 1_000);
    // Below the long's $97,000 bankruptcy price, but within 2% of the new mark.
    place(&mut e, 3, Bid, 935_000, 5_000, Gtc);
    e.apply(Command::Mark { index: 950_000 });
    assert_eq!(e.pos(FUND), 0);
    assert_eq!(e.equity(FUND), 0);
    e.check().unwrap();
}

/// Found by the simulator (seed 14345129): the deleveraging list was made once per pass, so it missed
/// a trader whose resting order was filled by a liquidation later in the same pass.
#[test]
fn position_opened_during_the_pass_can_be_deleveraged() {
    let cfg = Config { maint_bps: 50, fund_bps: 0, ..Config::default() };
    let mut e = setup(cfg, 200, &[3_000, 20_000, 2_000, 1_000_000, 1_000_000]);
    // The fund ends up long 1 BTC, taken from account 1.
    open(&mut e, 1, 3, 1_000_000, 1_000);
    e.apply(Command::Mark { index: 973_000 });
    assert_eq!(e.pos(FUND), 1_000);
    // Two thin shorts, and an order that only the second one's liquidation can reach.
    open(&mut e, 5, 2, 973_000, 10_000);
    e.apply(Command::Withdraw { acct: 3, amount: 2_000 * USD });
    e.apply(Command::Mark { index: 987_000 });
    place(&mut e, 4, Ask, 990_000, 1_000, Gtc);
    assert_eq!((e.pos(2), e.pos(3), e.pos(4)), (-10_000, -1_000, 0));

    // Account 2 can't pay its funding, which puts the fund in debt. Closing 2 makes the list, then
    // closing 3 leaves account 4 as the only short.
    e.apply(Command::Funding { rate_ppm: -10_000 });
    assert!(e.events.iter().any(|v| matches!(v, Event::Fill { maker: 4, taker: 3, qty: 1_000, .. })));
    assert_eq!((e.pos(FUND), e.pos(4)), (0, 0), "account 4 covers the fund");
    assert_eq!(e.equity(FUND), 0);
    assert_eq!(e.stats().worst_bad_debt, 0);
    e.check().unwrap();
}
