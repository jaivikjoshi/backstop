//! The browser's door into the replay. Plain C-style exports over shared memory: the page copies a
//! tape in, calls `run`, and reads the results straight out of WebAssembly memory as typed arrays.
//!
//! Safety: every pointer handed back in must have come from `alloc` or `run` and not been freed.

#![allow(clippy::missing_safety_doc, clippy::too_many_arguments)]

use backstop_core::{LossRule, Side};
use backstop_replay::{tape::Tape, Outcome, Params, Replay, You};

#[no_mangle]
pub extern "C" fn alloc(len: usize) -> *mut u8 {
    // Backed by `u32`s so the page can treat it as aligned words.
    Box::leak(vec![0u32; len.div_ceil(4)].into_boxed_slice()).as_mut_ptr().cast()
}

/// Returns null if the bytes aren't a tape. `side`: 0 = just watch, 1 = you're long, 2 = you're short.
#[no_mangle]
pub unsafe extern "C" fn run(
    tape: *const u8, len: usize, max_leverage: u32, fund_usd: u32, haircut: u32, liquidity_pct: u32,
    side: u32, leverage: u32, margin_usd: u32,
) -> *mut Outcome {
    let Some(tape) = Tape::parse(std::slice::from_raw_parts(tape, len)) else { return std::ptr::null_mut() };
    let you = (side > 0).then_some(You {
        side: if side == 1 { Side::Bid } else { Side::Ask },
        leverage,
        margin_usd: margin_usd as i64,
    });
    let loss_rule = if haircut == 1 { LossRule::Haircut } else { LossRule::Adl };
    let params = Params { max_leverage, fund_usd: fund_usd as i64, loss_rule, liquidity_pct, you };
    Box::into_raw(Box::new(Replay::new(&tape, params).run()))
}

fn field(o: &Outcome, which: u32) -> (*const u32, usize) {
    fn of<T>(v: &[T]) -> (*const u32, usize) {
        (v.as_ptr().cast(), v.len())
    }
    match which {
        0 => of(&o.frames),
        1 => of(&o.lots),
        2 => of(&o.leverage),
        3 => of(&o.liq_price),
        4 => of(&o.liquidated_at),
        5 => of(&o.deleveraged_at),
        6 => of(&o.equity_start),
        7 => of(&o.equity_end),
        _ => (std::ptr::null(), 0),
    }
}

#[no_mangle]
pub unsafe extern "C" fn field_ptr(o: *const Outcome, which: u32) -> *const u32 {
    field(&*o, which).0
}
#[no_mangle]
pub unsafe extern "C" fn field_len(o: *const Outcome, which: u32) -> usize {
    field(&*o, which).1
}
#[no_mangle]
pub unsafe extern "C" fn hash(o: *const Outcome) -> u64 {
    (*o).hash
}
#[no_mangle]
pub unsafe extern "C" fn commands(o: *const Outcome) -> u32 {
    (*o).commands as u32
}
#[no_mangle]
pub unsafe extern "C" fn release(o: *mut Outcome) {
    drop(Box::from_raw(o));
}
