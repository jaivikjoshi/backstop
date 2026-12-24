//! Backstop's exchange engine: a pure state machine with no I/O, clock, threads or floats.

mod book;
mod engine;
pub mod journal;
mod risk;
pub mod rng;
mod types;

pub use book::{Book, Order, NIL};
pub use engine::Engine;
pub use types::*;
