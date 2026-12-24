//! Turns a failure thousands of commands long into the few that matter: delete a chunk, keep the
//! deletion if it still fails the same way, halve the chunk, repeat.

use crate::scenario::{replay, Failure};
use backstop_core::*;

/// The part of a message that identifies the check, ignoring numbers.
fn kind(what: &str) -> String {
    what.chars().filter(|c| !c.is_ascii_digit() && *c != '-').take(40).collect()
}

pub fn shrink(cfg: &Config, mut cmds: Vec<Command>) -> Option<(Vec<Command>, Failure)> {
    let first = replay(cfg, &cmds).err()?;
    let want = kind(&first.what);
    cmds.truncate(first.step + 1);
    let mut best = first;
    loop {
        let before = cmds.len();
        let mut chunk = (cmds.len() / 2).max(1);
        loop {
            let mut at = 0;
            while at < cmds.len() {
                let mut fewer = cmds.clone();
                fewer.drain(at..(at + chunk).min(cmds.len()));
                match replay(cfg, &fewer) {
                    Err(f) if kind(&f.what) == want => {
                        fewer.truncate(f.step + 1);
                        cmds = fewer;
                        best = f;
                    }
                    _ => at += chunk,
                }
            }
            if chunk == 1 {
                break;
            }
            chunk /= 2;
        }
        if cmds.len() == before {
            return Some((cmds, best));
        }
    }
}
