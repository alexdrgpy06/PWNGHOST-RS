//! PiSugar S button input.
//!
//! Replaces the previous `gpio_buttons.lua`, which spawned a detached
//! `nohup sh` loop measuring hold duration with `sleep 1`. That design could
//! not be stopped or reconfigured after start, had one-second resolution and
//! no debounce, and -- decisively -- a detached shell process had no channel
//! through which to tell the in-process e-ink display to change screens.

pub mod gesture;
mod gpio_rppal;

// Only what this module's own API needs. `Edge` and `GestureMachine` stay
// unexported and are reached as `gesture::{Edge, GestureMachine}` by
// `gpio_rppal`'s `linux-gpio` branch -- the sole non-test caller, and one that
// a default host build never compiles. Confirm with
// `cargo check -p pwnghost-rs --features linux-gpio` before calling them dead.
pub use gesture::{Gesture, GestureConfig};

use anyhow::Result;
use std::time::Duration;
use tokio::sync::mpsc;

/// What the main loop receives. Mirrors [`Gesture`] but is the public,
/// transport-level type, so the classifier stays an implementation detail.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ButtonEvent {
    SingleTap,
    DoubleTap,
    LongHold,
}

impl From<Gesture> for ButtonEvent {
    fn from(g: Gesture) -> Self {
        match g {
            Gesture::SingleTap => ButtonEvent::SingleTap,
            Gesture::DoubleTap => ButtonEvent::DoubleTap,
            Gesture::LongHold => ButtonEvent::LongHold,
        }
    }
}

/// Start watching the button. Returns the receiver the main loop selects on.
///
/// Errors rather than silently no-op'ing when unavailable: the previous Lua
/// implementation failed completely silently when it could not claim the line,
/// so the button simply never worked with nothing in the log to explain it.
pub fn spawn_watcher(cfg: &config::ButtonsConfig) -> Result<mpsc::Receiver<ButtonEvent>> {
    if !cfg.enabled {
        anyhow::bail!("[buttons] disabled in config");
    }
    let gesture_cfg = GestureConfig {
        long_press: Duration::from_secs(cfg.long_press_secs),
        double_tap_window: Duration::from_millis(cfg.double_tap_ms),
    };
    gpio_rppal::spawn(cfg.pin, cfg.debounce_ms, gesture_cfg)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(enabled: bool) -> config::ButtonsConfig {
        config::ButtonsConfig {
            enabled,
            pin: 3,
            long_press_secs: 3,
            double_tap_ms: 400,
            debounce_ms: 30,
        }
    }

    #[test]
    fn a_disabled_config_is_rejected_before_any_hardware_is_touched() {
        let err = spawn_watcher(&cfg(false)).unwrap_err().to_string();
        assert!(err.contains("disabled"), "got: {err}");
    }

    #[test]
    fn an_enabled_watcher_reports_a_useful_error_when_hardware_is_absent() {
        // Asserts something real in BOTH build configurations: without the
        // feature the stub must name the missing feature; with it, on a host
        // that has no /dev/gpiochip0, rppal must surface a claim failure. The
        // point either way is that it never silently pretends to work -- which
        // is exactly how the old Lua watcher failed.
        let err = match spawn_watcher(&cfg(true)) {
            Err(e) => format!("{e:#}").to_lowercase(),
            // Only reachable on a real Pi with a free GPIO3. The test does not
            // run on hardware, so reaching here means the feature works.
            Ok(_) => return,
        };
        #[cfg(not(feature = "linux-gpio"))]
        assert!(
            err.contains("linux-gpio"),
            "stub must name the missing feature, got: {err}"
        );
        #[cfg(feature = "linux-gpio")]
        assert!(
            err.contains("gpio") || err.contains("permission") || err.contains("chip"),
            "must surface the real GPIO claim failure, got: {err}"
        );
    }

    #[test]
    fn gesture_maps_onto_the_public_event_type() {
        assert_eq!(ButtonEvent::from(Gesture::SingleTap), ButtonEvent::SingleTap);
        assert_eq!(ButtonEvent::from(Gesture::DoubleTap), ButtonEvent::DoubleTap);
        assert_eq!(ButtonEvent::from(Gesture::LongHold), ButtonEvent::LongHold);
    }
}
