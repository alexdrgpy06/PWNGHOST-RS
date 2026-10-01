//! The bodies of the main loop's three large `select!` arms, one per module.
//!
//! `main.rs`'s `select!` now reads as a dispatch table: each arm marks the
//! liveness tag and calls one `async fn(&mut LoopState)`. The arms were 295,
//! 363 and 255 lines inline, with zero tests between them, because they closed
//! over `main`'s locals and could not be named. They are behaviour-identical
//! here -- this is a move, not a rewrite -- with the pure decisions
//! (frame dirtiness, peer diffing, upload targeting, the mode/info/name slots)
//! lifted out as testable functions along the way.
//!
//! Naming: `loop_arms`, not `loop`, because `loop` is a keyword and `r#loop`
//! in a path is worse than a two-word module name.

pub mod bettercap_poll;
pub mod display_tick;
pub mod epoch;
