use backstop_core::journal::*;
use backstop_core::*;

fn all() -> Vec<Command> {
    vec![
        Command::Deposit { acct: 3, amount: i64::MAX },
        Command::Withdraw { acct: u32::MAX, amount: 1 },
        Command::Place { acct: 1, side: Side::Bid, price: 77, qty: 1 << 32, tif: Tif::Gtc, reduce_only: false },
        Command::Place { acct: 1, side: Side::Ask, price: 1, qty: 1, tif: Tif::Ioc, reduce_only: true },
        Command::Place { acct: 1, side: Side::Ask, price: 1, qty: 1, tif: Tif::PostOnly, reduce_only: false },
        Command::Cancel { acct: 9, id: u64::MAX },
        Command::CancelAll { acct: 9 },
        Command::Mark { index: 1_234_567 },
        Command::Funding { rate_ppm: -500 },
    ]
}
fn file() -> Vec<u8> {
    let mut f = Vec::new();
    for (i, c) in all().iter().enumerate() {
        append(&mut f, i as u64, c);
    }
    f
}

#[test]
fn every_command_round_trips() {
    let (cmds, len) = recover(&file());
    assert_eq!(cmds, all());
    assert_eq!(len, file().len());
}

#[test]
fn torn_tail_is_dropped_at_every_cut() {
    let f = file();
    let mut ends = vec![0];
    let mut partial = Vec::new();
    for (i, c) in all().iter().enumerate() {
        append(&mut partial, i as u64, c);
        ends.push(partial.len());
    }
    for cut in 0..=f.len() {
        let whole = ends.iter().filter(|e| **e <= cut).count() - 1;
        let (cmds, len) = recover(&f[..cut]);
        assert_eq!(cmds, all()[..whole], "cut at {cut}");
        assert_eq!(len, ends[whole]);
    }
}

#[test]
fn flipped_bit_stops_recovery() {
    let mut one = Vec::new();
    append(&mut one, 0, &all()[2]);
    for bit in 0..one.len() * 8 {
        let mut bad = one.clone();
        bad[bit / 8] ^= 1 << (bit % 8);
        assert_eq!(recover(&bad).0, vec![], "bit {bit} went unnoticed");
    }
}

#[test]
fn replayed_or_skipped_records_are_refused() {
    let mut f = Vec::new();
    append(&mut f, 0, &all()[0]);
    append(&mut f, 0, &all()[1]);
    assert_eq!(recover(&f).0.len(), 1);
    let mut f = Vec::new();
    append(&mut f, 0, &all()[0]);
    append(&mut f, 2, &all()[1]);
    assert_eq!(recover(&f).0.len(), 1);
}
