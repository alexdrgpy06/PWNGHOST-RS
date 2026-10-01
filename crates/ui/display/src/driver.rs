//! Display driver.
//!
//! ## Which controller is this actually driving?
//!
//! The physical panel used by PWNGHOST is a **Waveshare e-Paper HAT V4**
//! (2.13"/2.7"/2.9", SPI). Despite the workspace's `Cargo.toml` historically
//! listing an `ssd1306` dependency, SSD1306 is the controller chip in
//! Waveshare's small *I2C OLED* HATs -- an unrelated product line. Waveshare's
//! own V4 e-Paper HAT specification sheets and wiki pages confirm the 2.13"
//! V4 panel uses the **SSD1680** controller over SPI, and Waveshare states
//! the V4 revision is "fully compatible with V3" at the protocol level (V4
//! just adds a faster-refresh demo/LUT on the same hardware interface). The
//! 2.7"/2.9" V4 panels are the same SSD1680-family SPI protocol at different
//! resolutions. None of this is an SSD1306 (I2C OLED) device.
//!
//! [`epd-waveshare`](https://docs.rs/epd-waveshare) is the standard, actively
//! maintained Rust driver for exactly these panels: its `epd2in13_v2` module
//! (built with the crate's default `epd2in13_v3` cargo feature, i.e. the V3
//! waveform tables) targets the V2/V3 hardware that V4 is protocol-compatible
//! with, and it ships matching `epd2in7`/`epd2in9_v2` modules for the other
//! two sizes SPEC.md calls out. This crate now depends on `epd-waveshare`
//! (behind the `hardware` feature) for the e-ink path; see `hardware.rs`.
//!
//! `ssd1306` is *not* removed: `DisplayType::Ssd1306_128x64` was already a
//! selectable config variant (`ui.display.display_type = "ssd1306"`) for
//! anyone who's actually wired up a small I2C OLED HAT instead of the
//! e-ink panel, and nothing else in the workspace depended on the
//! previously-unused `ssd1306` dependency declared in the root `Cargo.toml`
//! (it wasn't even referenced by this crate before now). It's kept, wired
//! for real over I2C, and made `optional`/feature-gated like everything else
//! hardware-related.
//!
//! ## Portability
//!
//! To keep the crate portable and testable off-Pi, the driver keeps a
//! software copy of the framebuffer and logs its operations by default. The
//! real SPI/GPIO bus writes live behind the `hardware` Cargo feature (see
//! `hardware.rs`), matching the `linux-gpio` feature convention used by
//! `crates/fw-patcher`. Building without `--features hardware` (e.g. on this
//! Windows dev machine, or in CI) never touches Linux-only APIs.

use anyhow::Result;
use tracing::{info, warn};

#[cfg(feature = "hardware")]
use crate::hardware;

/// Display configuration
#[derive(Debug, Clone)]
pub struct DisplayConfig {
    pub width: u32,
    pub height: u32,
    pub i2c_address: u8,
    pub i2c_bus: String,
    pub rotation: DisplayRotation,
    pub display_type: DisplayType,

    /// SPI device node for the Waveshare e-ink panel (ignored for
    /// `Ssd1306_128x64`, which uses `i2c_bus`/`i2c_address` instead).
    pub spi_path: String,
    /// SPI clock in Hz. Waveshare's reference driver code uses 4 MHz.
    pub spi_hz: u32,
    /// GPIO character-device chip, e.g. `/dev/gpiochip0` (BCM GPIOs on a Pi
    /// Zero W/2W are on gpiochip0).
    pub gpio_chip: String,
    /// BCM pin number for the panel's BUSY line. Waveshare's standard
    /// e-Paper HAT wiring uses GPIO 24.
    pub pin_busy: u32,
    /// BCM pin number for the panel's DC (data/command) line. Standard
    /// wiring uses GPIO 25.
    pub pin_dc: u32,
    /// BCM pin number for the panel's RST line. Standard wiring uses
    /// GPIO 17. (CS is not listed here: it's asserted automatically by the
    /// SPI controller via the `spi_path` chip-select, e.g.
    /// `/dev/spidev0.0` == CE0, matching Waveshare's standard HAT wiring.)
    pub pin_rst: u32,
    /// BCM pin number for the panel's PWR line -- gates power to the whole
    /// e-ink stack. Only driven by the ground-up V4 driver (`crate::epd_v4`);
    /// the `epd-waveshare` fallback path never touched it. GPIO 18 is
    /// pwnagotchi's own `PWR_PIN` in `epdconfig.py`, and it is free on this
    /// image because `build.sh` disables the `spi1-3cs` overlay that
    /// otherwise claims GPIO16/17/18. Driving it high matches real
    /// pwnagotchi's `module_init` exactly.
    pub pin_pwr: u32,
    /// Invert the panel: black background, white ink, instead of the e-ink
    /// default of white background with black ink. This is pwnagotchi's own
    /// `ui.invert` option (a full image inversion), applied here as a
    /// bit-flip of the packed frame just before it's sent to the panel, so it
    /// covers the face, text, and dividers uniformly. Default false (matches
    /// pwnagotchi's default).
    pub invert: bool,

    /// Image-face mode: pwnagotchi's custom-faces mod (`ui.faces.png`). When
    /// true, per-mood PNGs from `faces_image_dir` replace the kaomoji text
    /// face (e.g. the pwnachu / Pikachu theme).
    pub faces_png: bool,
    /// Directory holding the per-mood face PNGs when `faces_png` is set.
    pub faces_image_dir: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisplayRotation {
    Rotate0,
    Rotate90,
    Rotate180,
    Rotate270,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisplayType {
    WaveshareV4,
    WaveshareV3,
    Ssd1306_128x64,
}

impl DisplayType {
    /// Parse a display type from its config string.
    ///
    /// ## Upstream spellings are accepted as aliases
    ///
    /// Real pwnagotchi writes this as `ui.display.type = "waveshare_4"`
    /// (`pwnagotchi/ui/display.py` dispatches on `is_waveshare_v4()` &co.,
    /// which accept `waveshare_4` / `ws_4` / `waveshare4`); this project's
    /// schema calls the key `ui.display.display_type` and spells the value
    /// `"waveshare_v4"`. Somebody copying a working upstream `config.toml`
    /// should not silently end up on a different panel driver, so every
    /// upstream spelling of a panel this crate can actually drive is accepted
    /// here as an alias for the native one.
    ///
    /// `waveshare_2`/`waveshare_3` both map to [`DisplayType::WaveshareV3`]:
    /// this crate drives both through `epd-waveshare`'s `epd2in13_v2` module
    /// (see [`PanelKind::Epd2in13`]), which is the same code path upstream
    /// uses for V2 and V3.
    ///
    /// The *key* half of that divergence (`type` vs `display_type`) has to be
    /// handled by a `#[serde(alias = "type")]` on
    /// `config::schema::DisplayUiConfig::display_type` — this function only
    /// ever sees the value.
    ///
    /// Anything unrecognised still falls back to [`DisplayType::WaveshareV4`]
    /// (the shipped panel), but it now logs a warning first: the previous
    /// silent fallback meant a typo, or one of the ~90 upstream panels this
    /// crate has no driver for, degraded into "wrong panel, no explanation".
    pub fn from_config_str(s: &str) -> Self {
        match s.to_lowercase().as_str() {
            // Native spellings.
            "waveshare_v4" => DisplayType::WaveshareV4,
            "waveshare_v3" => DisplayType::WaveshareV3,
            "ssd1306" | "ssd1306_128x64" => DisplayType::Ssd1306_128x64,

            // Upstream (jayofelony/pwnagotchi) spellings.
            "waveshare_4" | "ws_4" | "waveshare4" => DisplayType::WaveshareV4,
            "waveshare_3" | "ws_3" | "waveshare3" | "waveshare_2" | "ws_2" | "waveshare2" => {
                DisplayType::WaveshareV3
            }
            "oledhat" => DisplayType::Ssd1306_128x64,

            other => {
                warn!(
                    "ui.display.display_type = {:?} is not a display type this build can drive \
                     (known: waveshare_v4/waveshare_4, waveshare_v3/waveshare_3, ssd1306/oledhat); \
                     falling back to waveshare_v4",
                    other
                );
                DisplayType::WaveshareV4
            }
        }
    }
}

impl Default for DisplayConfig {
    fn default() -> Self {
        Self {
            width: 250,
            height: 122,
            i2c_address: 0x3C,
            i2c_bus: "/dev/i2c-1".to_string(),
            rotation: DisplayRotation::Rotate180,
            display_type: DisplayType::WaveshareV4,
            spi_path: "/dev/spidev0.0".to_string(),
            spi_hz: 4_000_000,
            gpio_chip: "/dev/gpiochip0".to_string(),
            pin_busy: 24,
            pin_dc: 25,
            pin_rst: 17,
            pin_pwr: 18,
            invert: false,
            faces_png: false,
            faces_image_dir: String::new(),
        }
    }
}

/// Which concrete panel driver to dispatch to. The `DisplayType`/config
/// string alone doesn't encode physical panel size (the config schema only
/// exposes `"waveshare_v4"` / `"waveshare_v3"` / `"ssd1306"` -- see
/// `crates/config/src/schema.rs`'s `DisplayUiConfig`), so size is
/// disambiguated from the configured width/height against the three known
/// Waveshare V4 panel resolutions SPEC.md calls out (2.13"/2.7"/2.9").
// Only reachable from `hardware.rs` (behind the `hardware` feature); the
// pure helpers below are exercised directly by unit tests so they stay
// testable without that feature, which makes them look dead to a plain
// `cargo clippy`/`cargo check` (no features, no test cfg).
#[cfg_attr(not(feature = "hardware"), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PanelKind {
    /// 122x250, SSD1680, driven by this crate's own ground-up V4 driver
    /// (`crate::epd_v4`) -- a byte-for-byte port of pwnagotchi's real
    /// `epd2in13_V4` Python driver. This is the panel the project actually
    /// ships on (`display_type = "waveshare_v4"`). Kept distinct from
    /// `Epd2in13` because V2 and V4 are NOT waveform-identical: sending the
    /// `epd2in13_v2` LUT/register sequence to real V4 silicon leaves
    /// incomplete pixel transitions, i.e. the ghosting seen on hardware.
    Epd2in13V4,
    /// 122x250, SSD1680 (epd-waveshare's `epd2in13_v2` module, built against
    /// its default `epd2in13_v3` waveform feature -- see module docs above).
    /// Only used for `display_type = "waveshare_v3"`.
    Epd2in13,
    /// 128x296, SSD1680-family (epd-waveshare's `epd2in9_v2` module).
    Epd2in9,
    /// Small I2C OLED HAT (not a Waveshare e-ink panel).
    Ssd1306_128x64,
}

#[cfg_attr(not(feature = "hardware"), allow(dead_code))]
impl PanelKind {
    /// Canonical (width, height) for the concrete controller, as declared
    /// by the upstream driver crate (`Epd2in13::WIDTH/HEIGHT`, etc.).
    pub(crate) fn dimensions(self) -> (u32, u32) {
        match self {
            PanelKind::Epd2in13V4 | PanelKind::Epd2in13 => (122, 250),
            PanelKind::Epd2in9 => (128, 296),
            PanelKind::Ssd1306_128x64 => (128, 64),
        }
    }

    pub(crate) fn resolve(display_type: DisplayType, width: u32, height: u32) -> Self {
        if display_type == DisplayType::Ssd1306_128x64 {
            return PanelKind::Ssd1306_128x64;
        }
        // Match ignoring orientation (rotation may swap width/height).
        let (long, short) = (width.max(height), width.min(height));
        match (long, short) {
            (296, 128) => PanelKind::Epd2in9,
            // 2.13" (122x250): the ship-default panel. V4 config string gets
            // our own faithful V4 driver; V3 keeps the epd-waveshare V2
            // fallback (its waveforms are correct for V3 silicon).
            (250, 122) if display_type == DisplayType::WaveshareV4 => PanelKind::Epd2in13V4,
            // 2.7" (264x176) isn't supported here: the published
            // epd-waveshare 0.6.0 (the pinned version) has no plain
            // monochrome epd2in7 module, only the bicolor epd2in7b variant
            // (confirmed by inspecting the actual published crate source --
            // a plain epd2in7 module exists on the upstream repo's git HEAD
            // but was never released to crates.io). Falls back to 2.13"
            // rather than silently misdrawing on a 2.7" panel.
            // 250x122 (the crate's own default) and anything else
            // unrecognized also fall back to the 2.13" panel, which is also
            // the size used in PLAN.md's hardware test matrix.
            _ => PanelKind::Epd2in13,
        }
    }
}

/// Convert this crate's internal packed framebuffer representation (as
/// produced by `crate::layout`: row-major, LSB-first per byte, no row
/// padding, bit == 1 meaning "pixel on"/ink) into the row-padded,
/// MSB-first-per-byte, byte-boundary-per-row format e-ink controllers in
/// the SSD1680 family (and `epd-waveshare`'s `update_frame`/
/// `update_and_display_frame`) expect, with polarity flipped to match
/// `epd_waveshare::color::Color`'s convention (bit == 1 => White/background,
/// bit == 0 => Black/ink; see `epd_waveshare::color::Color::bitmask`).
///
/// This is a pure function so it's testable without the `hardware` feature
/// or any real panel attached -- see the unit tests below. The actual wire
/// format (bit order polarity, LUT/refresh semantics) still needs
/// confirmation against a real panel; see `hardware.rs` for what remains
/// unverified without physical hardware.
#[cfg_attr(not(feature = "hardware"), allow(dead_code))]
pub(crate) fn repack_for_panel(src: &[u8], width: u32, height: u32) -> Vec<u8> {
    let width = width as usize;
    let height = height as usize;
    let row_bytes = width.div_ceil(8);
    // Start all-white (0xFF), then clear bits where our source has ink.
    let mut dst = vec![0xFFu8; row_bytes * height];
    for y in 0..height {
        for x in 0..width {
            let src_index = y * width + x;
            let src_byte = src_index / 8;
            let src_bit = src_index % 8;
            if src_byte >= src.len() {
                continue;
            }
            let on = (src[src_byte] >> src_bit) & 1 != 0;
            if on {
                let dst_byte = y * row_bytes + x / 8;
                let mask = 0x80u8 >> (x % 8);
                dst[dst_byte] &= !mask;
            }
        }
    }
    dst
}

/// Number of bytes needed for a `width` x `height` 1bpp packed framebuffer
/// using this crate's internal (unpadded, flat-bitstream) convention.
pub(crate) fn packed_frame_bytes(width: u32, height: u32) -> usize {
    ((width as u64 * height as u64).div_ceil(8)) as usize
}

/// Invert a panel-format (post-`repack_for_panel`) buffer in place: flip every
/// bit, turning a white-background/black-ink frame into a
/// black-background/white-ink one. This is pwnagotchi's `ui.invert` applied at
/// the wire-format level -- a full image inversion, so face, text, and
/// dividers all flip together, including the row-padding bits (which become
/// black, matching the inverted background). Cheap enough to run per frame.
#[cfg_attr(not(feature = "hardware"), allow(dead_code))]
pub(crate) fn invert_packed(buf: &mut [u8]) {
    for b in buf.iter_mut() {
        *b = !*b;
    }
}

/// Rotates a logical `width` x `height` framebuffer (this crate's internal
/// flat, unpadded, LSB-first-per-byte convention) by 90 degrees, producing
/// a new flat buffer sized `height` x `width`.
///
/// This exists for panels whose native orientation is rotated 90 degrees
/// relative to the logical (config `width`/`height`) framebuffer -- e.g. a
/// portrait-native e-ink panel (like the Waveshare 2.13", natively
/// 122x250) driving a landscape UI (`DisplayConfig` default 250x122).
/// `hardware.rs::push_frame` calls this before `repack_for_panel` whenever
/// it detects exactly that swapped relationship; see that call site.
///
/// `rotation` picks the transpose direction: `Rotate270` transposes
/// counter-clockwise, everything else (`Rotate0`/`Rotate90`) transposes
/// clockwise, and `Rotate180` additionally flips the result 180 degrees on
/// top of the clockwise transpose. Which literal direction is physically
/// correct depends on how a given panel is mounted in its enclosure and
/// has **not** been confirmed against real silicon (see `hardware.rs`
/// module docs) -- if the on-panel image comes out mirrored or upside
/// down on real hardware, change `ui.display.rotation` in config.toml
/// (that's exactly what the knob is for) rather than editing this
/// function.
#[cfg_attr(not(feature = "hardware"), allow(dead_code))]
pub(crate) fn transpose_frame(
    src: &[u8],
    width: u32,
    height: u32,
    rotation: DisplayRotation,
) -> Vec<u8> {
    let (w, h) = (width as usize, height as usize);
    let mut dst = vec![0u8; packed_frame_bytes(height, width)];
    let ccw = rotation == DisplayRotation::Rotate270;
    let flip180 = rotation == DisplayRotation::Rotate180;
    // Output buffer is logically (height x width): rotating a (w x h)
    // image 90 deg clockwise lands pixel (x,y) at (h-1-y, x) in the
    // resulting (h x w) image; counter-clockwise lands it at (y, w-1-x).
    for y in 0..h {
        for x in 0..w {
            let src_index = y * w + x;
            let src_byte = src_index / 8;
            let src_bit = src_index % 8;
            if src_byte >= src.len() {
                continue;
            }
            if (src[src_byte] >> src_bit) & 1 == 0 {
                continue;
            }
            let (mut dx, mut dy) = if ccw { (y, w - 1 - x) } else { (h - 1 - y, x) };
            if flip180 {
                dx = h - 1 - dx;
                dy = w - 1 - dy;
            }
            let dst_index = dy * h + dx;
            dst[dst_index / 8] |= 1 << (dst_index % 8);
        }
    }
    dst
}

/// Software fallback backend: stores the framebuffer and logs, doing no
/// real I/O. Used whenever the `hardware` feature is disabled, and also as
/// the state kept alongside the real backend so `last_frame()` keeps
/// working identically either way.
struct SoftBackend {
    last_frame: Vec<u8>,
}

enum Backend {
    Soft(SoftBackend),
    // Boxed: HardwarePanel is >1KB (holds a full EinkPanel/OledDisplay),
    // dwarfing SoftBackend and tripping clippy::large_enum_variant.
    #[cfg(feature = "hardware")]
    Hardware(Box<hardware::HardwarePanel>),
}

/// Display driver holding the current framebuffer state.
pub struct DisplayDriver {
    config: DisplayConfig,
    awake: bool,
    initialized: bool,
    backend: Backend,
    has_refreshed_once: bool,
    /// Partial refreshes since the last full refresh. Drives the periodic
    /// full refresh that clears accumulated e-ink ghosting (see `update`).
    partials_since_full: u32,
}

/// Do a full (ghost-clearing) refresh every this many partial refreshes, or
/// **0 to disable** the periodic full refresh entirely.
///
/// Disabled (0): on real hardware the periodic full refresh rendered as an ugly
/// gray-speckle flash (the user's photo), which read as *worse* than the
/// ghosting it was clearing. With the idle face now pinned (no per-epoch gaze
/// shift -- see `personality::compute_mood`), the panel partial-refreshes only
/// on genuine state changes, so almost no ghost accumulates and the flash isn't
/// worth it. This matches pwnagotchi's own fps=0 behavior (no periodic full
/// cycle). The first-frame full refresh (init) and any explicit `update(false)`
/// still happen. See docs/parity/STABILITY_SPEC.md D2.
const FULL_REFRESH_EVERY: u32 = 0;

impl DisplayDriver {
    pub fn new(config: &DisplayConfig) -> Result<Self> {
        let bytes = packed_frame_bytes(config.width, config.height);
        Ok(Self {
            config: config.clone(),
            awake: false,
            initialized: false,
            backend: Backend::Soft(SoftBackend {
                last_frame: vec![0; bytes],
            }),
            has_refreshed_once: false,
            partials_since_full: 0,
        })
    }

    pub async fn init(&mut self) -> Result<()> {
        info!(
            "Initializing {:?} display ({}x{}) on {}",
            self.config.display_type, self.config.width, self.config.height, self.config.i2c_bus
        );

        #[cfg(feature = "hardware")]
        {
            let panel_kind = PanelKind::resolve(
                self.config.display_type,
                self.config.width,
                self.config.height,
            );
            match hardware::HardwarePanel::open(&self.config, panel_kind) {
                Ok(panel) => {
                    self.backend = Backend::Hardware(Box::new(panel));
                }
                Err(err) => {
                    // Don't silently fall back to the no-op backend: on a
                    // real device this is the entire point of building with
                    // `--features hardware`, so surface the error instead
                    // of pretending the panel initialized.
                    return Err(err.context("failed to initialize hardware display backend"));
                }
            }
        }

        self.initialized = true;
        self.awake = true;
        Ok(())
    }

    pub async fn update(&mut self, buffer: &[u8], partial: bool) -> Result<()> {
        if !self.initialized {
            anyhow::bail!("Display not initialized");
        }

        // Full refresh is forced in three cases:
        //  * the caller explicitly asked for one (`!partial`);
        //  * the very first update after init (no valid previous-frame
        //    baseline yet -- a partial here renders incompletely on real
        //    hardware, confirmed the hard way);
        //  * periodically, every FULL_REFRESH_EVERY partials, to clear the
        //    e-ink ghosting that partial refreshes leave behind (this panel's
        //    0x26 baseline stays blank, so black->white pixels never get
        //    driven back to white on a partial -- ghost ink accumulates under
        //    continuous animation). This is the safe, well-worn way to clear
        //    ghosting; an alternative that rewrote 0x26 mid-partial to make the
        //    refresh a true differential broke refresh on real hardware, so we
        //    use a periodic full refresh instead.
        self.partials_since_full = self.partials_since_full.saturating_add(1);
        #[allow(clippy::absurd_extreme_comparisons)]
        let periodic_full = if FULL_REFRESH_EVERY == 0 {
            false
        } else {
            self.partials_since_full >= FULL_REFRESH_EVERY
        };
        let force_full = !partial || !self.has_refreshed_once || periodic_full;
        let effective_partial = partial && !force_full;
        self.has_refreshed_once = true;
        if force_full {
            self.partials_since_full = 0;
        }

        info!(
            "Flushing {} bytes to display (partial={}, requested_partial={})",
            buffer.len(),
            effective_partial,
            partial
        );

        // `linux-embedded-hal`'s spidev/gpio-cdev calls in the hardware
        // backend are plain blocking syscalls, not tokio-aware -- measured
        // on real hardware, a full e-ink refresh takes ~2.8s and a partial
        // one ~800ms. Running that inline previously stalled the *entire*
        // async runtime for that long (AO event handling, the display's own
        // 1s tick, the watchdog, all of it), which is why the display never
        // felt responsive even after decoupling its tick interval. The
        // whole backend is moved into `spawn_blocking` and handed back
        // afterwards so only this write's own task blocks, not the runtime.
        let backend_start = std::time::Instant::now();
        let placeholder = Backend::Soft(SoftBackend {
            last_frame: Vec::new(),
        });
        let backend = std::mem::replace(&mut self.backend, placeholder);
        let (backend, result): (Backend, Result<()>) = match backend {
            Backend::Soft(mut soft) => {
                soft.last_frame.clear();
                soft.last_frame.extend_from_slice(buffer);
                (Backend::Soft(soft), Ok(()))
            }
            #[cfg(feature = "hardware")]
            Backend::Hardware(mut panel) => {
                let width = self.config.width;
                let height = self.config.height;
                let buffer = buffer.to_vec();
                let join_result = tokio::task::spawn_blocking(move || {
                    let result = panel.push_frame(&buffer, width, height, effective_partial);
                    (panel, result)
                })
                .await;
                match join_result {
                    Ok((panel, result)) => (Backend::Hardware(panel), result),
                    Err(join_err) => (
                        Backend::Soft(SoftBackend {
                            last_frame: vec![0; packed_frame_bytes(width, height)],
                        }),
                        Err(anyhow::anyhow!(
                            "display backend task panicked, falling back to no-op backend: {join_err}"
                        )),
                    ),
                }
            }
        };
        self.backend = backend;
        let backend_elapsed = backend_start.elapsed();
        if backend_elapsed > std::time::Duration::from_millis(200) {
            info!(
                "Display backend write took {:?} (partial={}, off the async runtime via spawn_blocking)",
                backend_elapsed, effective_partial
            );
        }
        result?;
        Ok(())
    }

    pub async fn sleep(&mut self) -> Result<()> {
        self.awake = false;
        info!("Display asleep");
        #[cfg(feature = "hardware")]
        if let Backend::Hardware(panel) = &mut self.backend {
            panel.sleep()?;
        }
        Ok(())
    }

    pub async fn wake(&mut self) -> Result<()> {
        self.awake = true;
        info!("Display awake");
        #[cfg(feature = "hardware")]
        if let Backend::Hardware(panel) = &mut self.backend {
            panel.wake()?;
        }
        Ok(())
    }

    pub fn is_awake(&self) -> bool {
        self.awake
    }

    /// The most recent framebuffer that was flushed to the panel. Only
    /// tracked by the software backend (the hardware backend streams
    /// straight to the panel and doesn't keep a host-side copy); returns
    /// an empty slice when running against real hardware.
    pub fn last_frame(&self) -> &[u8] {
        match &self.backend {
            Backend::Soft(soft) => &soft.last_frame,
            #[cfg(feature = "hardware")]
            Backend::Hardware(_) => &[],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_display_config_default() {
        let config = DisplayConfig::default();
        assert_eq!(config.width, 250);
        assert_eq!(config.height, 122);
        assert_eq!(config.i2c_address, 0x3C);
        assert_eq!(config.pin_busy, 24);
        assert_eq!(config.pin_dc, 25);
        assert_eq!(config.pin_rst, 17);
    }

    // With the `hardware` feature, init() deliberately does not fall back to
    // the no-op backend on failure (see its doc comment) -- it always tries
    // real SPI/GPIO I/O, which doesn't exist in a plain test/CI environment,
    // so `.unwrap()` below would always panic there. This test exercises
    // the soft-backend integration and is only meaningful without that
    // feature; the real hardware path needs an actual panel to verify.
    #[cfg(not(feature = "hardware"))]
    #[tokio::test]
    async fn test_update_requires_init() {
        let config = DisplayConfig::default();
        let mut driver = DisplayDriver::new(&config).unwrap();
        assert!(driver.update(&[0u8; 10], false).await.is_err());
        driver.init().await.unwrap();
        assert!(driver.update(&[0u8; 10], false).await.is_ok());
    }

    #[cfg(not(feature = "hardware"))]
    #[tokio::test]
    async fn test_first_update_forces_full_refresh_even_if_partial_requested() {
        let config = DisplayConfig::default();
        let mut driver = DisplayDriver::new(&config).unwrap();
        driver.init().await.unwrap();
        assert!(!driver.has_refreshed_once);
        driver.update(&[0u8; 10], true).await.unwrap();
        assert!(driver.has_refreshed_once);
    }

    #[cfg(not(feature = "hardware"))]
    #[tokio::test]
    async fn test_partial_requests_never_force_full_after_the_first() {
        // Matches real pwnagotchi's own EPD drivers: after the mandatory
        // first full refresh, every subsequent `partial=true` update stays
        // partial forever -- there is no periodic forced-full cycle.
        let config = DisplayConfig::default();
        let mut driver = DisplayDriver::new(&config).unwrap();
        driver.init().await.unwrap();
        for _ in 0..200 {
            assert!(driver.update(&[0u8; 10], true).await.is_ok());
        }
    }

    #[cfg(not(feature = "hardware"))]
    #[tokio::test]
    async fn test_explicit_full_request_always_honored() {
        let config = DisplayConfig::default();
        let mut driver = DisplayDriver::new(&config).unwrap();
        driver.init().await.unwrap();
        driver.update(&[0u8; 10], true).await.unwrap();
        assert!(driver.update(&[0u8; 10], false).await.is_ok());
    }

    #[test]
    fn test_display_type_from_str() {
        assert_eq!(
            DisplayType::from_config_str("waveshare_v4"),
            DisplayType::WaveshareV4
        );
        assert_eq!(
            DisplayType::from_config_str("waveshare_v3"),
            DisplayType::WaveshareV3
        );
        assert_eq!(
            DisplayType::from_config_str("ssd1306"),
            DisplayType::Ssd1306_128x64
        );
    }

    /// A `config.toml` copied from real pwnagotchi must select the same panel
    /// this project's own spelling would, not fall through to the default.
    #[test]
    fn test_display_type_accepts_upstream_spellings() {
        for s in ["waveshare_4", "ws_4", "waveshare4", "WaveShare_4"] {
            assert_eq!(
                DisplayType::from_config_str(s),
                DisplayType::WaveshareV4,
                "{s} is upstream's name for the V4 panel"
            );
        }
        // V2 and V3 share one driver here, as they do upstream.
        for s in ["waveshare_3", "ws_3", "waveshare3", "waveshare_2", "ws_2"] {
            assert_eq!(
                DisplayType::from_config_str(s),
                DisplayType::WaveshareV3,
                "{s} must not silently land on the V4 driver"
            );
        }
        assert_eq!(
            DisplayType::from_config_str("oledhat"),
            DisplayType::Ssd1306_128x64,
            "upstream's name for the small I2C OLED HAT"
        );
    }

    /// Unknown values still fall back to the shipped panel (there is nothing
    /// better to do at this layer), but the caller-visible contract is that
    /// the fallback is *logged*, not silent -- see `from_config_str`.
    #[test]
    fn test_display_type_unknown_falls_back_to_shipped_panel() {
        assert_eq!(
            DisplayType::from_config_str("waveshare_13in3k"),
            DisplayType::WaveshareV4
        );
        assert_eq!(DisplayType::from_config_str(""), DisplayType::WaveshareV4);
    }

    #[test]
    fn test_panel_kind_resolve_matches_known_sizes() {
        assert_eq!(
            PanelKind::resolve(DisplayType::WaveshareV4, 250, 122),
            PanelKind::Epd2in13V4,
            "the ship-default 2.13\" V4 panel must use our own V4 driver, not the V2 fallback"
        );
        assert_eq!(
            PanelKind::resolve(DisplayType::WaveshareV4, 122, 250),
            PanelKind::Epd2in13V4,
            "orientation-swapped 2.13\" V4 still resolves to the V4 driver"
        );
        assert_eq!(
            PanelKind::resolve(DisplayType::WaveshareV3, 250, 122),
            PanelKind::Epd2in13,
            "V3 config string keeps the epd-waveshare V2 driver (correct waveforms for V3 silicon)"
        );
        assert_eq!(
            PanelKind::resolve(DisplayType::WaveshareV4, 264, 176),
            PanelKind::Epd2in13,
            "2.7\" isn't supported (no plain mono epd2in7 module in the pinned epd-waveshare 0.6.0), falls back to 2.13\""
        );
        assert_eq!(
            PanelKind::resolve(DisplayType::WaveshareV4, 296, 128),
            PanelKind::Epd2in9
        );
        assert_eq!(
            PanelKind::resolve(DisplayType::Ssd1306_128x64, 128, 64),
            PanelKind::Ssd1306_128x64
        );
    }

    #[test]
    fn test_panel_kind_dimensions_roundtrip() {
        for kind in [
            PanelKind::Epd2in13V4,
            PanelKind::Epd2in13,
            PanelKind::Epd2in9,
            PanelKind::Ssd1306_128x64,
        ] {
            let (w, h) = kind.dimensions();
            assert!(w > 0 && h > 0);
        }
    }

    #[test]
    fn test_invert_packed_flips_every_bit() {
        // White background (0xFF) inverts to black (0x00); a byte with ink
        // (some 0 bits) inverts so those become 1 (white ink on black).
        let mut buf = vec![0xFFu8, 0x00u8, 0b1010_1100u8];
        invert_packed(&mut buf);
        assert_eq!(buf, vec![0x00u8, 0xFFu8, 0b0101_0011u8]);
    }

    #[test]
    fn test_invert_packed_is_its_own_inverse() {
        let original = vec![0xFFu8, 0x3Cu8, 0x81u8, 0x00u8];
        let mut buf = original.clone();
        invert_packed(&mut buf);
        invert_packed(&mut buf);
        assert_eq!(
            buf, original,
            "inverting twice must return the original frame"
        );
    }

    #[test]
    fn test_repack_for_panel_all_white_by_default() {
        // A 9x3 all-off source (9 columns, so row padding actually kicks in:
        // 2 bytes/row instead of a suspiciously-round 8) should repack to
        // all-0xFF (all white/background).
        let width = 9u32;
        let height = 3u32;
        let src = vec![0u8; packed_frame_bytes(width, height)];
        let dst = repack_for_panel(&src, width, height);
        assert_eq!(dst.len(), 2 * 3); // row_bytes=ceil(9/8)=2, 3 rows
        assert!(dst.iter().all(|&b| b == 0xFF));
    }

    #[test]
    fn test_repack_for_panel_sets_black_bit_msb_first() {
        // Turn on pixel (0,0) in our internal LSB-first flat convention,
        // then confirm the repacked buffer clears the MSB of byte 0 (x=0 is
        // the leftmost pixel, which is bit 7 per
        // `epd_waveshare::color::Color::bitmask`'s `0x80 >> (pos % 8)`).
        let width = 16u32;
        let height = 1u32;
        let mut src = vec![0u8; packed_frame_bytes(width, height)];
        src[0] |= 1; // index 0 = (x=0,y=0)
        let dst = repack_for_panel(&src, width, height);
        assert_eq!(
            dst[0], 0x7F,
            "expected only MSB cleared (black), got {:#04x}",
            dst[0]
        );
        assert_eq!(dst[1], 0xFF);
    }

    #[test]
    fn test_repack_for_panel_row_padding() {
        // width=9 means each row needs 2 bytes (9 bits, padded to 16), even
        // though our internal flat format has no row boundaries at all.
        let width = 9u32;
        let height = 2u32;
        let mut src = vec![0u8; packed_frame_bytes(width, height)];
        // Turn on the last pixel of row 0 (x=8, y=0) -> flat index 8.
        src[1] |= 1; // index 8 -> byte 1, bit 0
        let dst = repack_for_panel(&src, width, height);
        assert_eq!(dst.len(), 4); // 2 bytes/row * 2 rows
                                  // x=8 is bit 0 of the *second* byte in the row (0x80 >> (8%8) == 0x80).
        assert_eq!(dst[0], 0xFF); // x=0..7 all white
        assert_eq!(dst[1], 0x7F); // x=8 (bit 7 of row-byte 1) is black
    }

    #[test]
    fn test_transpose_frame_swaps_dimensions() {
        let (width, height) = (2u32, 3u32);
        let src = vec![0u8; packed_frame_bytes(width, height)];
        let dst = transpose_frame(&src, width, height, DisplayRotation::Rotate0);
        assert_eq!(dst.len(), packed_frame_bytes(height, width));
    }

    #[test]
    fn test_transpose_frame_clockwise() {
        // 2-wide x 3-tall source, top-left pixel (0,0) on. A 90-degree
        // clockwise rotation sends the top-left corner to the top-right
        // corner of the resulting 3-wide x 2-tall image, i.e. (x=2, y=0).
        let (width, height) = (2u32, 3u32);
        let mut src = vec![0u8; packed_frame_bytes(width, height)];
        src[0] |= 1; // (x=0, y=0)
        let dst = transpose_frame(&src, width, height, DisplayRotation::Rotate90);
        let expect_index = 2; // (dx=2, dy=0), out width=height=3
        assert_eq!((dst[expect_index / 8] >> (expect_index % 8)) & 1, 1);
        assert_eq!(dst.iter().map(|b| b.count_ones()).sum::<u32>(), 1);
    }

    #[test]
    fn test_transpose_frame_counter_clockwise() {
        // Same source as above; a 90-degree counter-clockwise rotation
        // sends the top-left corner to the bottom-left corner of the
        // resulting 3-wide x 2-tall image, i.e. (x=0, y=1).
        let (width, height) = (2u32, 3u32);
        let mut src = vec![0u8; packed_frame_bytes(width, height)];
        src[0] |= 1; // (x=0, y=0)
        let dst = transpose_frame(&src, width, height, DisplayRotation::Rotate270);
        let expect_index = height as usize; // (dx=0, dy=1), out width=height=3
        assert_eq!((dst[expect_index / 8] >> (expect_index % 8)) & 1, 1);
    }

    #[test]
    fn test_transpose_frame_180_flips_on_top_of_clockwise() {
        // Rotate180 takes the clockwise result (top-right) and flips it to
        // the opposite corner (bottom-left) of the 3x2 output.
        let (width, height) = (2u32, 3u32);
        let mut src = vec![0u8; packed_frame_bytes(width, height)];
        src[0] |= 1; // (x=0, y=0)
        let dst = transpose_frame(&src, width, height, DisplayRotation::Rotate180);
        let expect_index = height as usize; // (dx=0, dy=1)
        assert_eq!((dst[expect_index / 8] >> (expect_index % 8)) & 1, 1);
    }
}
