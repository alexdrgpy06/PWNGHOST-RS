//! Pure gesture recognition for a single momentary button.
//!
//! Takes timestamps as arguments rather than reading a clock, so the whole
//! state machine is unit-testable on any host with no GPIO involved. rppal's
//! interrupt `Event` carries a monotonic `timestamp: Duration`, so the real
//! caller passes the hardware's own timestamp straight through.
//!
//! Physical debounce is **not** handled here -- rppal's `set_async_interrupt`
//! takes a debounce duration and filters edges before we ever see them.
//!
//! The only non-test caller is `gpio_rppal::spawn`'s `#[cfg(feature =
//! "linux-gpio")]` branch, which is what the shipped image builds
//! (`Dockerfile.builder`) and what a default host `cargo check` never sees.
//! Deleting anything here because a host build calls it unused is exactly the
//! mistake that removed `GestureMachine` in `b5c36a8` and broke the image
//! build; verify against `--features linux-gpio` before believing "dead".

use std::time::Duration;

// Every `dead_code` suppression below is conditional on *not* having the
// feature that compiles the caller. Under `linux-gpio` the lint stays armed,
// so anything that genuinely goes unused in the shipping build still reports.
// The unconditional `#[allow(dead_code)]` these replace is what made deleting
// `GestureMachine` (b5c36a8) look harmless: it silenced the host build, and
// the host build is the only one that ever runs here.

#[cfg_attr(not(feature = "linux-gpio"), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edge {
    /// Line went low. The button is wired active-low against a pull-up.
    Press,
    /// Line went high: released.
    Release,
}

// The type is used by `mod.rs`'s `From<Gesture> for ButtonEvent`; only the
// variants' *construction* is confined to `GestureMachine`.
#[cfg_attr(not(feature = "linux-gpio"), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gesture {
    SingleTap,
    DoubleTap,
    LongHold,
}

// `spawn_watcher` builds this from config on every host, but only
// `GestureMachine` reads the fields back out.
#[cfg_attr(not(feature = "linux-gpio"), allow(dead_code))]
#[derive(Debug, Clone, Copy)]
pub struct GestureConfig {
    /// Hold at least this long for `LongHold`.
    pub long_press: Duration,
    /// A second press within this long of the previous release is a double tap.
    pub double_tap_window: Duration,
}

#[cfg_attr(not(feature = "linux-gpio"), allow(dead_code))]
pub struct GestureMachine {
    cfg: GestureConfig,
    /// Timestamp of the current press, if the button is down.
    press_start: Option<Duration>,
    /// True once this press has produced a terminal gesture, so neither its
    /// release nor a later poll can emit a second one for the same press.
    press_consumed: bool,
    /// Deadline after which an unmatched short press becomes a single tap.
    pending_single_until: Option<Duration>,
}

#[cfg_attr(not(feature = "linux-gpio"), allow(dead_code))]
impl GestureMachine {
    pub fn new(cfg: GestureConfig) -> Self {
        Self {
            cfg,
            press_start: None,
            press_consumed: false,
            pending_single_until: None,
        }
    }

    /// Feed a hardware edge. Returns a gesture when this edge completes one.
    pub fn on_edge(&mut self, ts: Duration, edge: Edge) -> Option<Gesture> {
        match edge {
            Edge::Press => {
                // A press arriving while a single tap is still provisional
                // resolves it as a double tap, immediately.
                if let Some(deadline) = self.pending_single_until {
                    if ts <= deadline {
                        self.pending_single_until = None;
                        self.press_start = Some(ts);
                        self.press_consumed = true;
                        return Some(Gesture::DoubleTap);
                    }
                    // Window already expired; poll() emits the single tap.
                }
                self.press_start = Some(ts);
                self.press_consumed = false;
                None
            }
            Edge::Release => {
                let Some(start) = self.press_start.take() else {
                    // Release with no press: a spurious edge, or the release
                    // of a press already consumed by a double tap.
                    return None;
                };
                if self.press_consumed {
                    self.press_consumed = false;
                    return None;
                }
                if ts.saturating_sub(start) >= self.cfg.long_press {
                    // poll() already emitted LongHold for this press.
                    return None;
                }
                self.pending_single_until = Some(ts + self.cfg.double_tap_window);
                None
            }
        }
    }

    /// Advance time without an edge. Required for the two gestures defined by
    /// a *timeout* rather than an edge: a hold reaching its threshold, and a
    /// short press outliving the double-tap window.
    pub fn poll(&mut self, now: Duration) -> Option<Gesture> {
        if let Some(start) = self.press_start {
            if !self.press_consumed && now.saturating_sub(start) >= self.cfg.long_press {
                // Fire on the threshold, not on release: the operator should
                // not have to guess how long is long enough, and a shutdown
                // that waits for release feels broken.
                self.press_consumed = true;
                return Some(Gesture::LongHold);
            }
        }
        if let Some(deadline) = self.pending_single_until {
            if now > deadline {
                self.pending_single_until = None;
                return Some(Gesture::SingleTap);
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    fn machine() -> GestureMachine {
        GestureMachine::new(GestureConfig {
            long_press: Duration::from_secs(3),
            double_tap_window: ms(400),
        })
    }

    #[test]
    fn a_short_press_becomes_a_single_tap_once_the_double_tap_window_expires() {
        let mut m = machine();
        assert_eq!(m.on_edge(ms(0), Edge::Press), None);
        assert_eq!(m.on_edge(ms(100), Edge::Release), None);
        // Still inside the window -- we cannot know yet whether a second tap
        // is coming, so nothing may be emitted.
        assert_eq!(m.poll(ms(400)), None);
        assert_eq!(m.poll(ms(501)), Some(Gesture::SingleTap));
        // Emitted exactly once.
        assert_eq!(m.poll(ms(900)), None);
    }

    #[test]
    fn a_second_press_inside_the_window_becomes_a_double_tap_immediately() {
        let mut m = machine();
        m.on_edge(ms(0), Edge::Press);
        m.on_edge(ms(100), Edge::Release);
        assert_eq!(m.on_edge(ms(300), Edge::Press), Some(Gesture::DoubleTap));
        // The release of that second press must not also produce a single tap.
        assert_eq!(m.on_edge(ms(380), Edge::Release), None);
        assert_eq!(m.poll(ms(2000)), None);
    }

    #[test]
    fn a_second_press_after_the_window_is_two_separate_single_taps() {
        let mut m = machine();
        m.on_edge(ms(0), Edge::Press);
        m.on_edge(ms(100), Edge::Release);
        assert_eq!(m.poll(ms(501)), Some(Gesture::SingleTap));
        m.on_edge(ms(600), Edge::Press);
        m.on_edge(ms(700), Edge::Release);
        assert_eq!(m.poll(ms(1101)), Some(Gesture::SingleTap));
    }

    #[test]
    fn a_hold_fires_long_hold_on_the_threshold_not_on_release() {
        let mut m = machine();
        m.on_edge(ms(0), Edge::Press);
        assert_eq!(m.poll(ms(2999)), None);
        assert_eq!(m.poll(ms(3000)), Some(Gesture::LongHold));
        // Fires once, and the eventual release produces nothing.
        assert_eq!(m.poll(ms(3500)), None);
        assert_eq!(m.on_edge(ms(4000), Edge::Release), None);
        assert_eq!(m.poll(ms(5000)), None);
    }

    #[test]
    fn a_long_hold_never_also_produces_a_single_tap() {
        let mut m = machine();
        m.on_edge(ms(0), Edge::Press);
        assert_eq!(m.poll(ms(3000)), Some(Gesture::LongHold));
        m.on_edge(ms(4000), Edge::Release);
        for t in [4100, 4500, 5000, 9000] {
            assert_eq!(m.poll(ms(t)), None, "spurious gesture at {t}ms");
        }
    }

    #[test]
    fn a_release_with_no_preceding_press_is_ignored() {
        let mut m = machine();
        assert_eq!(m.on_edge(ms(50), Edge::Release), None);
        assert_eq!(m.poll(ms(1000)), None);
    }

    #[test]
    fn a_triple_tap_yields_a_double_then_a_single_rather_than_nothing() {
        let mut m = machine();
        m.on_edge(ms(0), Edge::Press);
        m.on_edge(ms(80), Edge::Release);
        assert_eq!(m.on_edge(ms(200), Edge::Press), Some(Gesture::DoubleTap));
        m.on_edge(ms(280), Edge::Release);
        m.on_edge(ms(400), Edge::Press);
        m.on_edge(ms(480), Edge::Release);
        assert_eq!(m.poll(ms(1000)), Some(Gesture::SingleTap));
    }

    #[test]
    fn a_hold_that_starts_as_the_second_tap_does_not_also_shut_down() {
        // Double tap fires on the press. If the operator then keeps holding,
        // that must NOT additionally trigger a LongHold shutdown -- double
        // tap is bound to BLE injection, shutdown is a very different action.
        let mut m = machine();
        m.on_edge(ms(0), Edge::Press);
        m.on_edge(ms(80), Edge::Release);
        assert_eq!(m.on_edge(ms(200), Edge::Press), Some(Gesture::DoubleTap));
        assert_eq!(m.poll(ms(4000)), None, "held second tap must not shut down");
    }
}
