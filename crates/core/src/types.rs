//! Units, commands and events. Everything is an integer: prices in ticks, sizes in lots,
//! money in micro-dollars. There is no floating point anywhere in the engine.

pub type Price = u32;
pub type Qty = i64;
pub type Cash = i64;
pub type AcctId = u32;
pub type OrderId = u64;

/// Account 0 is the insurance fund. It never rests orders and is never "liquidated" like a trader.
pub const FUND: AcctId = 0;
/// Largest position or order, in lots. Keeps `pos * mark * tick_value` inside an `i64`.
pub const MAX_POS: Qty = 1 << 32;
/// Largest single deposit, in micro-dollars ($1 trillion).
pub const MAX_CASH: Cash = 1_000_000_000_000_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Bid,
    Ask,
}

impl Side {
    pub fn opposite(self) -> Side {
        match self {
            Side::Bid => Side::Ask,
            Side::Ask => Side::Bid,
        }
    }
    /// +1 for a buy, -1 for a sell.
    pub fn sign(self) -> i64 {
        match self {
            Side::Bid => 1,
            Side::Ask => -1,
        }
    }
}

/// Time in force.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tif {
    /// Rest whatever doesn't fill.
    Gtc,
    /// Fill now, cancel the rest.
    Ioc,
    /// Only ever rest; rejected if it would trade immediately.
    PostOnly,
}

/// Who pays when a bankrupt position can't be sold and the insurance fund can't carry it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LossRule {
    /// Auto-deleveraging: force-close the most profitable, most leveraged opposite positions.
    Adl,
    /// Leave positions open and take the shortfall from winners' unrealized profit, pro rata.
    Haircut,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    /// Number of accounts, including the fund at index 0.
    pub accounts: u32,
    /// Prices run from 1 to `max_ticks - 1`.
    pub max_ticks: Price,
    /// Micro-dollars per tick per lot.
    pub tick_value: i64,
    /// Initial margin, basis points of notional. 200 = 50x maximum leverage.
    pub initial_bps: i64,
    /// Maintenance margin, basis points of notional. Below this an account is liquidated.
    pub maint_bps: i64,
    /// Margin the fund must keep against inventory it takes over.
    pub fund_bps: i64,
    pub taker_fee_ppm: i64,
    pub maker_fee_ppm: i64,
    /// Charged to an account that is fully closed in the book. Paid to the fund.
    pub liq_fee_ppm: i64,
    pub loss_rule: LossRule,
    /// Weight of the local book in the mark price. 0 = outside index only.
    pub mark_book_bps: i64,
    /// The book's say in the mark is clamped to this distance from the index.
    pub mark_band_bps: i64,
    /// How far from mark the fund will chase when selling inventory.
    pub unwind_slip_bps: i64,
    /// The fund sells `1 / unwind_div` of its inventory per mark update.
    pub unwind_div: i64,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            accounts: 16,
            max_ticks: 1 << 21,
            tick_value: 100,
            initial_bps: 200,
            maint_bps: 100,
            fund_bps: 1000,
            taker_fee_ppm: 0,
            maker_fee_ppm: 0,
            liq_fee_ppm: 0,
            loss_rule: LossRule::Adl,
            mark_book_bps: 0,
            mark_band_bps: 1000,
            unwind_slip_bps: 50,
            unwind_div: 20,
        }
    }
}

/// The only way to change engine state. The journal is a list of these.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Deposit { acct: AcctId, amount: Cash },
    Withdraw { acct: AcctId, amount: Cash },
    Place { acct: AcctId, side: Side, price: Price, qty: Qty, tif: Tif, reduce_only: bool },
    Cancel { acct: AcctId, id: OrderId },
    CancelAll { acct: AcctId },
    /// New outside index price. Recomputes the mark and runs the risk pass.
    Mark { index: Price },
    /// Longs pay shorts `rate_ppm` of notional (negative: shorts pay longs). Runs the risk pass.
    Funding { rate_ppm: i32 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reject {
    BadAccount,
    BadPrice,
    BadQty,
    BadAmount,
    NoMark,
    Margin,
    WouldTake,
    NothingToReduce,
    UnknownOrder,
    BadRate,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CancelWhy {
    User,
    Ioc,
    SelfTrade,
    /// The order's owner could no longer afford the fill.
    Margin,
    Liquidation,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    Rejected(Reject),
    Rested { id: OrderId, acct: AcctId, side: Side, price: Price, qty: Qty },
    /// `id` is `None` for the unfilled part of an order that never rested.
    Canceled { id: Option<OrderId>, acct: AcctId, qty: Qty, why: CancelWhy },
    /// `side` is the taker's side.
    Fill { maker: AcctId, taker: AcctId, side: Side, price: Price, qty: Qty },
    /// An account fell below maintenance. `qty` is the signed position it had.
    Liquidated { acct: AcctId, qty: Qty, mark: Price },
    /// The fund took over `qty` (signed) at the bankruptcy price.
    FundTook { acct: AcctId, qty: Qty, price: Price },
    /// `winner` had `qty` (unsigned) of a profitable position force-closed against `loser`.
    Adl { winner: AcctId, loser: AcctId, qty: Qty, price: Price },
    Haircut { acct: AcctId, amount: Cash },
    /// Paid to the fund by an account closed in the book.
    LiqFee { acct: AcctId, amount: Cash },
    /// Positive: the account paid. The fund keeps the rounding.
    FundingPaid { acct: AcctId, amount: Cash },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    pub fills: u64,
    pub volume: Qty,
    pub liquidations: u64,
    /// Lots of liquidated positions closed in the book, by the fund, and by ADL.
    pub liq_book: Qty,
    pub liq_fund: Qty,
    pub liq_adl: Qty,
    pub adl_events: u64,
    pub haircut_paid: Cash,
    /// Worst amount the fund has ever been under water.
    pub worst_bad_debt: Cash,
}
