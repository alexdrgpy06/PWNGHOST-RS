//! The display arm: the ~1s redraw, plus the connectivity check that rides on
//! the same counter.
//!
//! Redraws every second regardless of the (much slower) agent/epoch cadence --
//! matches real pwnagotchi's `ui.fps=1` e-ink convention. Only `latest_face` is
//! cached from the epoch tick; everything else here is cheap and
//! side-effect-free to recompute fresh, so the uptime clock and current stats
//! visibly move every second instead of only when the agent tick happens to
//! fire.
//!
//! Two things in this arm are deliberately *outside* the `display` guard: the
//! tick counter and the connectivity check. A headless unit still has to drain
//! its upload backlog, and gating the counter on the panel meant
//! `display_tick % 30` never became true without one.

use tracing::{info, warn};

use crate::display_runner::{self, animated_mood, blueducky_mode_code};
use crate::loop_state::{frame_is_dirty, DisplaySnap, LoopState};
use crate::sysinfo;

/// How often the connectivity check runs, in display ticks (~1s each).
const CONNECTIVITY_CHECK_EVERY: u64 = 30;

/// Both display calls below are wrapped in this timeout. epd-waveshare's
/// `wait_until_idle` (the real SPI/GPIO BUSY-line poll under
/// `draw_pwnagotchi_frame`/`update`) is an unbounded busy-loop with no cap of
/// its own -- a stuck BUSY line (loose HAT connector, dead panel) would
/// otherwise hang this entire `select!` arm forever, which stalls the whole
/// main loop (radio, capture, healer, watchdog notify, everything else in the
/// `select!`), not just the display. 5s is well above any real draw+refresh
/// latency on this hardware but short enough that a genuine hang is caught
/// almost immediately rather than silently freezing the agent.
const DISPLAY_OP_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

/// Text for the e-ink mode slot.
///
/// `--manual` always wins: it is a safety statement ("this unit does not
/// transmit") and must never be masked by a transient action code. Otherwise
/// the AUTO slot doubles as the "what the device just did" sector -- a fresh
/// blueducky action code replaces the otherwise-stale AUTO text for 60s (that
/// freshness window lives in `blueducky_mode_code`), then it reverts.
///
/// The code is taken lazily so manual mode does not pay for the state-file read
/// it would then throw away -- this runs every second.
fn mode_slot(manual: bool, blueducky_code: impl FnOnce() -> Option<String>) -> String {
    if manual {
        "MANU".to_string()
    } else {
        blueducky_code().unwrap_or_else(|| "AUTO".to_string())
    }
}

/// The system-info row drawn beside the XP bar in image-face mode (like a
/// memtemp/system plugin's own UI element): CPU load, memory use, temp.
///
/// Channel and pwned count are deliberately omitted: they already show in the
/// top bar (CH) and bottom bar (PWND). `None` when nothing could be read at
/// all, so the layout draws no row rather than an empty one.
fn format_info_line(
    load: Option<f32>,
    mem_percent: Option<f32>,
    temp_c: Option<f32>,
) -> Option<String> {
    let mut lines: Vec<String> = Vec::new();
    if let Some(load) = load {
        lines.push(format!("CPU {load:.2}"));
    }
    if let Some(mem) = mem_percent {
        lines.push(format!("MEM {mem:.0}%"));
    }
    if let Some(t) = temp_c {
        lines.push(format!("TMP {t:.0}C"));
    }
    if lines.is_empty() {
        None
    } else {
        // One compact row (drawn beside the XP bar in the bottom band); layout
        // flattens any newlines too.
        Some(lines.join("  "))
    }
}

/// Blinking name cursor, matching real pwnagotchi's `_refresh_handler`
/// trailing block that toggles at fps -- a small always-moving element so the
/// screen never looks hung even when nothing else changed this second.
///
/// Deliberately not part of [`DisplaySnap`]: it changes every tick, so
/// including it would push a partial refresh every second and spend the panel's
/// wear budget on a cursor.
fn blinking_name(name: &str, tick: u64) -> String {
    if tick.is_multiple_of(2) {
        name.to_string()
    } else {
        format!("{name}\u{2588}")
    }
}

pub async fn run(state: &mut LoopState) {
    let LoopState {
        agent,
        config,
        display,
        web_state,
        screen_state,
        manual,
        latest_face,
        latest_peers,
        display_tick,
        last_display,
        display_force,
        was_online,
        internet_trigger,
        ..
    } = state;
    let config = &*config;
    let display = &*display;
    let web_state = &*web_state;
    let manual = *manual;
    let latest_face: &'static str = latest_face;

    // Advanced outside the `display` guard below: a headless unit still has to
    // reach the connectivity check, and gating the counter on the display meant
    // `display_tick % 30` never became true without a panel. Every other use of
    // this counter lives inside the display branch, so hoisting it changes
    // nothing there.
    *display_tick = display_tick.wrapping_add(1);
    let tick = *display_tick;

    // Connectivity check, deliberately OUTSIDE the `display` guard: a headless
    // unit still has to drain its upload backlog.
    if tick.is_multiple_of(CONNECTIVITY_CHECK_EVERY) {
        let online = crate::internet::check_internet().await;
        if online && !*was_online {
            info!("Internet available");
        }
        *was_online = online;
        // Fires on a cadence while online, not merely on the rising edge. A
        // unit that boots online and stays online used to fire this exactly
        // once per session, so every handshake captured afterwards was never
        // drained.
        if internet_trigger.should_fire(online, agent.start.elapsed().as_secs()) {
            if let Err(e) = agent.plugins.on_internet_available().await {
                warn!("Plugin on_internet_available error: {}", e);
            }
        }
    }

    // An untouched info screen falls back to the face, so the panel is never
    // left parked on stale data.
    if let Some(screen) = screen_state.poll_auto_return(agent.start.elapsed()) {
        info!("button: idle, screen -> {:?}", screen);
    }

    // Only redraw the face when the face is what's showing. Without this guard
    // the next status change would silently stomp an info screen the operator
    // is still reading.
    if screen_state.current() != ui::display::screens::Screen::Face {
        return;
    }

    let Some(d) = display.as_ref() else {
        return;
    };

    // NOTE: no per-tick status "muttering" here. Re-rolling the phrase every
    // second forced a panel refresh every second (the "looping too hard on
    // looking around" the stock unit never does at ui.fps=0). The status line
    // changes only when the agent sets a new phrase on a real event (mood
    // shift, deauth/assoc, capture) -- calm and event-driven.
    let uptime = display_runner::format_uptime(agent.start.elapsed().as_secs());
    let stats = agent.personality.stats();
    let phrase = agent.current_phrase().to_string();
    let aps_count = agent.aps_count();
    let mode = mode_slot(manual, blueducky_mode_code);
    // Reuse the peer list the epoch arm already fetched from pwngrid rather
    // than hitting the daemon again on every ~1s display tick: this arm redraws
    // far more often than peers can plausibly change, and it must stay well
    // inside the watchdog budget.
    let peers = latest_peers.clone();
    let friend = sysinfo::closest_peer_face_and_line(&peers);
    // "Good mood" (happy gaze variant) when peers are nearby or we just caught
    // something, mirroring real pwnagotchi's `in_good_mood` gate in its
    // `wait()` loop.
    let good_mood = !peers.is_empty() || agent.epoch_tracker.current.handshakes_this_epoch > 0;
    let face = display_runner::animated_face(agent.current_mood(), latest_face, tick, good_mood);
    // Image-face mode (custom-faces mod, e.g. pwnachu): the per-mood PNG to
    // draw instead of the text face, keyed off the same animated
    // (gaze-alternating) mood so the PNG eyes move in lockstep with the text
    // path.
    let face_image: Option<&'static str> = if config.ui.faces.png {
        Some(animated_mood(agent.current_mood(), tick, good_mood).face_image_name())
    } else {
        None
    };
    // Only built when image faces are on.
    let info_line: Option<String> = if config.ui.faces.png {
        format_info_line(
            sysinfo::read_loadavg1(),
            sysinfo::read_mem_percent(),
            sysinfo::read_cpu_temp_c(),
        )
    } else {
        None
    };
    let name = blinking_name(&config.main.name, tick);

    // Dirty-track the semantically meaningful state so we can skip the physical
    // e-ink update when nothing actually changed (partial refreshes still
    // contribute to panel wear over time).
    let snap = DisplaySnap {
        channel: agent.current_channel(),
        aps: aps_count,
        mood: format!("{:?}", agent.current_mood()),
        phrase: phrase.clone(),
        handshakes: agent.epoch_tracker.current.handshakes_this_epoch,
        total: stats.handshakes,
        level: stats.level,
        xp: stats.xp,
        friend: friend.as_ref().map(|(f, l)| (f.clone(), l.clone())),
        face: face.to_string(),
        mode: mode.clone(),
    };
    let dirty = frame_is_dirty(&snap, last_display, *display_force);
    if dirty {
        *last_display = snap;
        *display_force = 0;
    } else {
        *display_force += 1;
    }

    let draw_result = tokio::time::timeout(
        DISPLAY_OP_TIMEOUT,
        d.draw_pwnagotchi_frame(
            agent.current_channel(),
            aps_count,
            &uptime,
            &name,
            &phrase,
            face,
            face_image,
            agent.epoch_tracker.current.handshakes_this_epoch,
            stats.handshakes,
            stats.level,
            stats.xp,
            &mode,
            friend
                .as_ref()
                .map(|(face, line)| (face.as_str(), line.as_str())),
            info_line.as_deref(),
        ),
    )
    .await;
    match draw_result {
        Err(_) => warn!(
            "Display draw timed out after {:?} (possible stuck BUSY line)",
            DISPLAY_OP_TIMEOUT
        ),
        Ok(Err(e)) => warn!("Display draw failed: {}", e),
        Ok(Ok(())) => {
            // Always publish the freshly-drawn frame to the web UI live view
            // regardless of dirty status -- the browser cache is cheap even
            // when we skip the physical e-ink update.
            if let Some(state_arc) = web_state {
                // `frame_png` must not be able to wedge this arm either -- like
                // `draw`/`update` below, it touches the same framebuffer mutex
                // the (bounded) draw path holds, so a stuck panel lock must not
                // stall the whole loop including the watchdog tick.
                match tokio::time::timeout(DISPLAY_OP_TIMEOUT, d.frame_png()).await {
                    Ok(Ok(png)) => {
                        state_arc.write().await.frame_png = png;
                    }
                    Ok(Err(e)) => warn!("Display frame_png failed: {}", e),
                    Err(_) => warn!(
                        "Display frame_png timed out after {:?} (possible stuck BUSY line)",
                        DISPLAY_OP_TIMEOUT
                    ),
                }
            }
            // Only push to the physical e-ink panel when the semantically
            // meaningful state changed or the periodic force timer elapsed.
            if dirty {
                match tokio::time::timeout(DISPLAY_OP_TIMEOUT, d.update(true)).await {
                    Err(_) => warn!(
                        "Display update timed out after {:?} (possible stuck BUSY line)",
                        DISPLAY_OP_TIMEOUT
                    ),
                    Ok(Err(e)) => warn!("Display update failed: {}", e),
                    Ok(Ok(())) => {}
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `--manual` is a safety statement, not a preference: the slot must read
    /// MANU even when a blueducky action code is fresh.
    #[test]
    fn manual_mode_wins_over_a_fresh_action_code() {
        assert_eq!(mode_slot(true, || Some("RL7".into())), "MANU");
        assert_eq!(mode_slot(true, || None), "MANU");
    }

    /// Manual mode must not even *ask* for the code: this runs every second and
    /// the lookup is a state-file read.
    #[test]
    fn manual_mode_does_not_read_the_action_code_at_all() {
        let mut asked = false;
        let slot = mode_slot(true, || {
            asked = true;
            None
        });
        assert_eq!(slot, "MANU");
        assert!(!asked);
    }

    #[test]
    fn a_fresh_action_code_replaces_auto() {
        assert_eq!(mode_slot(false, || Some("RL7".into())), "RL7");
        assert_eq!(mode_slot(false, || Some("ERR".into())), "ERR");
    }

    #[test]
    fn a_stale_or_absent_action_code_falls_back_to_auto() {
        assert_eq!(mode_slot(false, || None), "AUTO");
    }

    #[test]
    fn the_info_line_is_none_when_nothing_could_be_read() {
        assert_eq!(format_info_line(None, None, None), None);
    }

    #[test]
    fn the_info_line_keeps_whatever_could_be_read() {
        assert_eq!(
            format_info_line(Some(0.75), None, None).as_deref(),
            Some("CPU 0.75")
        );
        assert_eq!(
            format_info_line(None, Some(43.2), None).as_deref(),
            Some("MEM 43%")
        );
        assert_eq!(
            format_info_line(None, None, Some(48.6)).as_deref(),
            Some("TMP 49C")
        );
    }

    /// The slot is one short row beside the XP bar -- the fields are
    /// double-space separated, not newline separated, and the precisions differ
    /// per field so the row stays inside its band.
    #[test]
    fn the_full_info_line_is_one_compact_row() {
        assert_eq!(
            format_info_line(Some(1.5), Some(60.0), Some(51.0)).as_deref(),
            Some("CPU 1.50  MEM 60%  TMP 51C")
        );
    }

    #[test]
    fn the_name_cursor_blinks_on_alternate_ticks() {
        assert_eq!(blinking_name("pwnghost", 0), "pwnghost");
        assert_eq!(blinking_name("pwnghost", 1), "pwnghost\u{2588}");
        assert_eq!(blinking_name("pwnghost", 2), "pwnghost");
        assert_eq!(blinking_name("pwnghost", 3), "pwnghost\u{2588}");
    }

    /// The connectivity check rides the display counter, and `wrapping_add`
    /// means it must survive the u64 wrap without ever going silent.
    #[test]
    fn the_connectivity_check_stays_on_cadence_across_a_counter_wrap() {
        let mut tick = u64::MAX - 1;
        let mut fired = 0;
        for _ in 0..CONNECTIVITY_CHECK_EVERY * 2 + 2 {
            tick = tick.wrapping_add(1);
            if tick.is_multiple_of(CONNECTIVITY_CHECK_EVERY) {
                fired += 1;
            }
        }
        assert!(
            fired >= 2,
            "the check must keep firing across the wrap, fired {fired}"
        );
    }
}
