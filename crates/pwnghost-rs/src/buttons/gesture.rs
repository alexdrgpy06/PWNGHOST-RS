//! Pure gesture recognition for a single momentary button.
//!
//! Takes timestamps as arguments rather than reading a clock, so the whole
//! state machine is unit-testable on any host with no GPIO involved. rppal's
//! interrupt `Event` carries a monotonic `timestamp: Duration`, so the real
//! caller passes the hardware's own timestamp straight through.
//!
//! Physical debounce is **not** handled here -- rppal's `set_async_interrupt`
//! takes a debounce duration and filters edges before we ever see them.

use std::time::Duration;

#[allow(dead_code)] // Used by linux-gpio feature backend
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edge {
    /// Line went low. The button is wired active-low against a pull-up.
    Press,
    /// Line went high: released.
    Release,
}

#[allow(dead_code)] // Used by linux-gpio feature backend
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gesture {
    SingleTap,
    DoubleTap,
    LongHold,
}

#[derive(Debug, Clone, Copy)]
pub struct GestureConfig {
    /// Hold at least this long for `LongHold`.
    #[allow(dead_code)] // Retained for config symmetry with buttons watcher
    pub long_press: Duration,
    /// A second press within this long of the previous release is a double tap.
    #[allow(dead_code)] // Retained for config symmetry with buttons watcher
    pub double_tap_window: Duration,
}
