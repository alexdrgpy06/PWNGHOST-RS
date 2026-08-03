//! Real GPIO edge capture, behind the `linux-gpio` feature.
//!
//! Same conditional-compilation pattern as `crates/fw-patcher/src/gpio.rs`:
//! the real implementation only exists on the Pi target, and a stub keeps the
//! workspace compiling everywhere else.

use super::{ButtonEvent, GestureConfig};
use anyhow::Result;
use tokio::sync::mpsc;

// `GestureConfig` is used by both the real and stub signatures; `Edge` and
// `GestureMachine` only by the real one, so they are imported inside it.

/// How often the gesture machine is polled for the timeout-defined gestures
/// (long hold, and expiry of the double-tap window). 50 ms keeps perceived
/// latency well under the ~100 ms threshold where a button starts to feel
/// unresponsive, at negligible CPU cost.
#[cfg(feature = "linux-gpio")]
const POLL_INTERVAL_MS: u64 = 50;

#[cfg(feature = "linux-gpio")]
pub(super) fn spawn(
    pin: u8,
    debounce_ms: u64,
    cfg: GestureConfig,
) -> Result<mpsc::Receiver<ButtonEvent>> {
    use super::gesture::{Edge, GestureMachine};
    use anyhow::Context;
    use rppal::gpio::{Gpio, Trigger};
    use std::sync::mpsc as std_mpsc;
    use std::time::Duration;
    use tracing::{info, warn};

    let gpio = Gpio::new().context("opening the GPIO chip")?;
    // Active-low against the internal pull-up: the PiSugar S button works by
    // pulling SCL (GPIO3) to ground.
    let mut input = gpio
        .get(pin)
        .with_context(|| {
            format!(
                "claiming GPIO{pin}. On a PiSugar S this is also I2C1 SCL -- if I2C1 is \
                 enabled (dtparam=i2c_arm=on) the kernel owns the line and it cannot be \
                 claimed here."
            )
        })?
        .into_input_pullup();

    // Edges arrive on rppal's own thread; hand them to our loop through a std
    // channel, which is safe to send to from a non-tokio thread.
    let (raw_tx, raw_rx) = std_mpsc::channel::<(Duration, Edge)>();
    let debounce = (debounce_ms > 0).then(|| Duration::from_millis(debounce_ms));

    input
        .set_async_interrupt(Trigger::Both, debounce, move |event| {
            let edge = match event.trigger {
                Trigger::FallingEdge => Edge::Press,
                Trigger::RisingEdge => Edge::Release,
                // Trigger::Both/Disabled never appear on a delivered event.
                _ => return,
            };
            let _ = raw_tx.send((event.timestamp, edge));
        })
        .context("registering the GPIO interrupt")?;

    let (tx, rx) = mpsc::channel::<ButtonEvent>(8);

    // The InputPin must outlive the interrupt registration -- dropping it
    // unregisters the handler -- so it is moved into the task and held there.
    tokio::task::spawn_blocking(move || {
        let _held_pin = input;
        let mut machine = GestureMachine::new(cfg);
        let poll = Duration::from_millis(POLL_INTERVAL_MS);
        // rppal timestamps are monotonic since boot. We only ever compare them
        // to each other inside the machine, and `last_ts` carries the most
        // recent hardware timestamp forward so `poll` advances on the same
        // clock the edges use rather than mixing in a second origin.
        let mut last_ts = Duration::ZERO;

        info!("button watcher active on GPIO{}", pin);

        loop {
            // Drain every edge that arrived since the last tick.
            while let Ok((ts, edge)) = raw_rx.try_recv() {
                last_ts = ts;
                if let Some(g) = machine.on_edge(ts, edge) {
                    if tx.blocking_send(g.into()).is_err() {
                        warn!("button watcher: receiver dropped, stopping");
                        return;
                    }
                }
            }
            // Advance the machine's clock so timeout-defined gestures fire
            // even while no edge is arriving (a held button produces none).
            last_ts = last_ts.saturating_add(poll);
            if let Some(g) = machine.poll(last_ts) {
                if tx.blocking_send(g.into()).is_err() {
                    return;
                }
            }
            std::thread::sleep(poll);
        }
    });

    Ok(rx)
}

#[cfg(not(feature = "linux-gpio"))]
pub(super) fn spawn(
    _pin: u8,
    _debounce_ms: u64,
    _cfg: GestureConfig,
) -> Result<mpsc::Receiver<ButtonEvent>> {
    anyhow::bail!(
        "button input requires the `linux-gpio` feature (Raspberry Pi only); \
         this build has no GPIO support"
    )
}
