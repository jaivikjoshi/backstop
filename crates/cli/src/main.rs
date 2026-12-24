//! `backstop prep`    raw Binance files in data/raw to web/public/tape-*.bin
//! `backstop replay`  run the crash and print what happened
//! `backstop bench`   measure the engine

mod bench;
mod prep;

use backstop_core::{LossRule, Side};
use backstop_replay::{tape::Tape, Outcome, Params, Replay, You, NEVER};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("prep") => prep::run(),
        Some("replay") => replay(&args[1..]),
        Some("bench") => bench::run(),
        _ => eprintln!("usage: backstop prep | replay [btc|eth] [lev=125] [fund=1000000] [rule=adl|haircut] [liq=100] [you=long:20:1000] | bench"),
    }
}

pub fn load(name: &str) -> Tape {
    let path = format!("web/public/tape-{name}.bin");
    let bytes = std::fs::read(&path).unwrap_or_else(|e| panic!("{path}: {e}. Run `backstop prep` first."));
    Tape::parse(&bytes).expect("not a tape file")
}

fn replay(args: &[String]) {
    let mut market = "btc";
    let mut p = Params::default();
    for a in args {
        match a.split_once('=') {
            None => market = a,
            Some(("lev", v)) => p.max_leverage = v.parse().unwrap(),
            Some(("fund", v)) => p.fund_usd = v.parse().unwrap(),
            Some(("rule", v)) => p.loss_rule = if v == "haircut" { LossRule::Haircut } else { LossRule::Adl },
            Some(("liq", v)) => p.liquidity_pct = v.parse().unwrap(),
            Some(("you", v)) => {
                let f: Vec<&str> = v.split(':').collect();
                let side = if f[0] == "short" { Side::Ask } else { Side::Bid };
                p.you = Some(You { side, leverage: f[1].parse().unwrap(), margin_usd: f[2].parse().unwrap() });
            }
            Some((k, _)) => panic!("unknown setting {k}"),
        }
    }
    let tape = load(market);
    let start = std::time::Instant::now();
    let o = Replay::new(&tape, p.clone()).run();
    let took = start.elapsed();
    println!("{market} {p:?}\n");
    print(&tape, &o);
    println!("\n{} commands in {:.0} ms   state hash {:016x}", o.commands, took.as_secs_f64() * 1e3, o.hash);
}

fn print(tape: &Tape, o: &Outcome) {
    let coins = |lots: i64| lots as f64 / 1_000.0;
    let last = &o.frames[o.frames.len() - backstop_replay::COLUMNS..];
    let first = &o.frames[..backstop_replay::COLUMNS];
    let n = o.lots.len() - 1;
    let count = |f: &dyn Fn(usize) -> bool| (0..n).filter(|i| f(*i)).count();
    println!("traders                  {n}  ({} long, {} short)", count(&|i| o.lots[i] > 0), count(&|i| o.lots[i] < 0));
    println!("liquidated               {}  ({} long, {} short)", count(&|i| o.liquidated_at[i] != NEVER),
        count(&|i| o.liquidated_at[i] != NEVER && o.lots[i] > 0), count(&|i| o.liquidated_at[i] != NEVER && o.lots[i] < 0));
    println!("winners force-closed     {}", count(&|i| o.deleveraged_at[i] != NEVER));
    println!("liquidated size          {:.1}: book {:.1}, fund {:.1}, ADL {:.1}", coins(last[6] as i64), coins(last[7] as i64), coins(last[8] as i64), coins(last[9] as i64));
    println!("fund                     ${} -> ${}, holding {:.2}", first[10], last[10], coins(last[11] as i64));
    println!("fund low                 ${}", o.frames.chunks(backstop_replay::COLUMNS).map(|f| f[10]).min().unwrap());
    println!("taken from winners       ${}", last[13]);
    println!("worst bad debt           ${}", last[14]);
    let real = (tape.interest[0].1 as f64, tape.interest.last().unwrap().1 as f64);
    println!("open interest            model {:.1} -> {:.1} ({:+.1}%)   real {:+.1}%", coins(first[12] as i64), coins(last[12] as i64),
        (last[12] as f64 / first[12] as f64 - 1.0) * 100.0, (real.1 / real.0 - 1.0) * 100.0);
    if o.lots[n] != 0 {
        let at = |f: u32| if f == NEVER { "never".into() } else { format!("minute {:.1}", f as f64 / 60.0) };
        println!("you                      {:.3} coins, ${} -> ${}, liquidated {}, force-closed {}", coins(o.lots[n] as i64),
            o.equity_start[n], o.equity_end[n], at(o.liquidated_at[n]), at(o.deleveraged_at[n]));
    }
}
