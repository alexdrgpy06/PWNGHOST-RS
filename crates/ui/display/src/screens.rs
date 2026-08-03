//! E-ink info screens, cycled by a single tap on the physical button.
//!
//! A headless unit has no keyboard and no monitor, so the only way to read its
//! state in the field used to be SSH. One button turns the panel into a
//! multi-page status readout.
//!
//! # Why time is a parameter
//! Auto-return is a timeout, and taking `Duration` (monotonic since process
//! start) rather than reading a clock makes it testable without sleeping --
//! the same reasoning as the button's gesture machine.
//!
//! # Refresh discipline
//! Screens change on tap and on auto-return only, never on a timer. On-device
//! testing established that per-tick redraws flash the panel too aggressively;
//! an earlier animated variant was reverted for exactly that reason.

use std::time::Duration;

/// Return to the face after this long with no tap, so the panel is never left
/// parked on a data screen.
pub const AUTO_RETURN: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    Face,
    Session,
    Network,
    WpaSec,
}

pub struct ScreenState {
    order: Vec<Screen>,
    idx: usize,
    last_tap: Option<Duration>,
}

impl ScreenState {
    /// `wpa_sec_enabled` omits the wpa-sec screen entirely when that plugin is
    /// off, so a tap can never land on a permanently empty panel.
    pub fn new(wpa_sec_enabled: bool) -> Self {
        let mut order = vec![Screen::Face, Screen::Session, Screen::Network];
        if wpa_sec_enabled {
            order.push(Screen::WpaSec);
        }
        Self {
            order,
            idx: 0,
            last_tap: None,
        }
    }

    pub fn current(&self) -> Screen {
        self.order[self.idx]
    }

    /// Advance one screen and restart the idle timer.
    pub fn advance(&mut self, now: Duration) -> Screen {
        self.idx = (self.idx + 1) % self.order.len();
        // Back on the face: nothing to auto-return from.
        self.last_tap = if self.idx == 0 { None } else { Some(now) };
        self.current()
    }

    /// Returns `Some(Screen::Face)` exactly once, when the idle timeout
    /// expires on a non-face screen.
    pub fn poll_auto_return(&mut self, now: Duration) -> Option<Screen> {
        let last = self.last_tap?;
        if self.idx == 0 {
            return None;
        }
        if now.saturating_sub(last) >= AUTO_RETURN {
            self.idx = 0;
            self.last_tap = None;
            return Some(Screen::Face);
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    #[test]
    fn a_tap_advances_through_every_screen_and_wraps_to_the_face() {
        let mut st = ScreenState::new(true);
        assert_eq!(st.current(), Screen::Face);
        assert_eq!(st.advance(s(1)), Screen::Session);
        assert_eq!(st.advance(s(2)), Screen::Network);
        assert_eq!(st.advance(s(3)), Screen::WpaSec);
        assert_eq!(st.advance(s(4)), Screen::Face);
    }

    #[test]
    fn the_wpa_sec_screen_is_absent_when_the_plugin_is_disabled() {
        let mut st = ScreenState::new(false);
        assert_eq!(st.advance(s(1)), Screen::Session);
        assert_eq!(st.advance(s(2)), Screen::Network);
        // Wraps without ever landing on a permanently empty panel.
        assert_eq!(st.advance(s(3)), Screen::Face);
    }

    #[test]
    fn a_data_screen_returns_to_the_face_after_the_idle_timeout() {
        let mut st = ScreenState::new(true);
        st.advance(s(10));
        assert_eq!(st.poll_auto_return(s(20)), None, "still within the window");
        assert_eq!(st.poll_auto_return(s(40)), Some(Screen::Face));
        assert_eq!(st.current(), Screen::Face);
    }

    #[test]
    fn auto_return_fires_once_and_does_not_repeat_while_already_on_the_face() {
        let mut st = ScreenState::new(true);
        st.advance(s(10));
        assert_eq!(st.poll_auto_return(s(41)), Some(Screen::Face));
        assert_eq!(st.poll_auto_return(s(80)), None);
    }

    #[test]
    fn tapping_again_restarts_the_idle_timer_rather_than_letting_it_expire() {
        let mut st = ScreenState::new(true);
        st.advance(s(10));
        st.advance(s(35));
        assert_eq!(st.poll_auto_return(s(50)), None, "timer restarted at t=35");
        assert_eq!(st.poll_auto_return(s(66)), Some(Screen::Face));
    }

    #[test]
    fn the_face_screen_never_auto_returns() {
        let mut st = ScreenState::new(true);
        assert_eq!(st.poll_auto_return(s(9999)), None);
    }

    #[test]
    fn wrapping_back_to_the_face_by_tapping_cancels_the_idle_timer() {
        // Otherwise a stale timer could fire a redundant redraw of the face.
        let mut st = ScreenState::new(false);
        st.advance(s(1));
        st.advance(s(2));
        st.advance(s(3)); // back to Face
        assert_eq!(st.current(), Screen::Face);
        assert_eq!(st.poll_auto_return(s(999)), None);
    }
}

#[cfg(test)]
mod render_tests {
    use crate::layout::{LayoutConfig, LayoutEngine};

    /// Count set pixels in a 1bpp framebuffer.
    fn ink(fb: &[u8]) -> u32 {
        fb.iter().map(|b| b.count_ones()).sum()
    }

    #[test]
    fn an_info_screen_actually_draws_something() {
        // Guards the whole point of the feature: a tap must change the panel.
        // Without this, a no-op renderer would look identical to a working one
        // in every other test.
        let (w, h) = (250u32, 122u32);
        let mut fb = vec![0u8; (w * h / 8) as usize];
        let layout = LayoutEngine::new(LayoutConfig::default());
        let rows = vec![
            ("QUEUE".to_string(), "3 pending".to_string()),
            ("CRACKED".to_string(), "7".to_string()),
        ];
        layout
            .draw_info_screen(&mut fb, w, h, "WPA-SEC", &rows)
            .unwrap();
        assert!(ink(&fb) > 100, "expected rendered text, got {} px", ink(&fb));
    }

    #[test]
    fn an_over_long_value_is_truncated_rather_than_overflowing_the_panel() {
        let (w, h) = (250u32, 122u32);
        let mut long = vec![0u8; (w * h / 8) as usize];
        let mut short = vec![0u8; (w * h / 8) as usize];
        let layout = LayoutEngine::new(LayoutConfig::default());

        layout
            .draw_info_screen(
                &mut long,
                w,
                h,
                "T",
                &[("X".to_string(), "M".repeat(400))],
            )
            .unwrap();
        layout
            .draw_info_screen(&mut short, w, h, "T", &[("X".to_string(), "M".repeat(20))])
            .unwrap();

        // A 400-char value must not render 20x the ink of a 20-char one: it is
        // clipped to the panel width, not wrapped down the screen.
        assert!(
            ink(&long) < ink(&short) * 3,
            "long={} short={} -- value was not truncated",
            ink(&long),
            ink(&short)
        );
    }

    #[test]
    fn rows_beyond_the_panel_height_are_dropped_not_drawn_off_the_edge() {
        let (w, h) = (250u32, 122u32);
        let mut many = vec![0u8; (w * h / 8) as usize];
        let layout = LayoutEngine::new(LayoutConfig::default());
        let rows: Vec<(String, String)> = (0..50)
            .map(|i| (format!("R{i}"), format!("v{i}")))
            .collect();
        // Must not panic or write out of bounds.
        layout.draw_info_screen(&mut many, w, h, "MANY", &rows).unwrap();
        assert!(ink(&many) > 0);
    }
}
