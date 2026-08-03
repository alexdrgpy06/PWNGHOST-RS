//! Layout engine for the display.
//!
//! Renders the pwnagotchi status frame into a 1-bit-per-pixel packed
//! framebuffer using `embedded-graphics` and its built-in ASCII fonts.

use crate::fonts;
use crate::png_faces;
use crate::ttf::{self, TtfStyle};
use anyhow::Result;
use embedded_graphics::{
    mono_font::{ascii::FONT_6X10, ascii::FONT_9X15, MonoTextStyle},
    pixelcolor::BinaryColor,
    prelude::*,
    primitives::{Line, Primitive, PrimitiveStyle},
    text::{Alignment, Baseline, Text},
};

/// Layout configuration.
///
/// Every position below is copied directly from real jayofelony/
/// pwnagotchi's own display driver for this exact panel --
/// `pwnagotchi/ui/hw/waveshare2in13_V4.py`'s `layout()` method (fetched
/// from the live repo, not eyeballed from a screenshot):
/// ```python
/// self._layout['face'] = (0, 40)
/// self._layout['name'] = (5, 20)
/// self._layout['channel'] = (0, 0)
/// self._layout['aps'] = (28, 0)
/// self._layout['uptime'] = (185, 0)
/// self._layout['line1'] = [0, 14, 250, 14]
/// self._layout['line2'] = [0, 108, 250, 108]
/// self._layout['friend_face'] = (0, 92)
/// self._layout['friend_name'] = (40, 94)
/// self._layout['shakes'] = (0, 109)
/// self._layout['mode'] = (225, 109)
/// self._layout['status'] = {'pos': (125, 20), 'max': 20}
/// ```
/// `name` and `status` share `y=20`, both *above* `face`'s `y=40` --
/// status's word-wrap extends downward from there, which is why it
/// visually reads as "beside" the face in a real screenshot despite
/// having a different anchor point. There is no dedicated CPU-temp/RAM
/// field anywhere in the real layout (that's normally a plugin adding
/// its own UI element at runtime, a capability this project's Lua
/// plugins don't have) -- rather than invent a row real pwnagotchi
/// doesn't have, that data stays on the web dashboard and in
/// `memtemp.status`/the log instead of crowding this screen.
#[derive(Debug, Clone)]
pub struct LayoutConfig {
    pub name_x: i32,
    pub name_y: i32,
    pub mode_x: i32,
    pub mode_y: i32,
    pub channel_x: i32,
    pub channel_y: i32,
    pub aps_x: i32,
    pub aps_y: i32,
    pub uptime_x: i32,
    pub uptime_y: i32,
    pub line1_y: i32,
    pub face_x: i32,
    pub face_y: i32,
    /// Face font size in pixels. Real pwnagotchi's 2.13" V4 layout uses
    /// `fonts.setup(..., huge=35, ...)` -- DejaVuSansMono-Bold at 35 px --
    /// for the face, the dominant element on the screen. We render the same
    /// font at the same size via `crate::ttf`, so this is an exact match to
    /// the original rather than the old bitmap-upscale approximation.
    pub face_size: u32,
    pub friend_face_x: i32,
    pub friend_face_y: i32,
    /// Friend-face font size in pixels -- smaller than the main face,
    /// matching real pwnagotchi's much smaller `friend_face` treatment.
    pub friend_face_size: u32,
    pub friend_x: i32,
    pub friend_y: i32,
    pub line2_y: i32,
    pub status_x: i32,
    pub status_y: i32,
    /// Word-wrap width for the status/phrase text, in characters --
    /// matches real pwnagotchi's `Text(wrap=True, max_length=20)`.
    pub status_max_chars: usize,
    pub shakes_x: i32,
    pub shakes_y: i32,
    pub font_size: u32,
    /// Image-face mode (pwnagotchi's custom-faces mod, `ui.faces.png`). When
    /// true and a matching `<face_image_dir>/<MOOD>.png` exists, the centered
    /// PNG face replaces the kaomoji text face.
    pub face_png: bool,
    /// Directory holding the per-mood face PNGs (e.g. the pwnachu theme).
    pub face_image_dir: String,
}

impl Default for LayoutConfig {
    fn default() -> Self {
        // 250x122 landscape canvas (Waveshare 2.13" V4) -- see the
        // struct doc comment above for the real source these positions
        // come from.
        Self {
            channel_x: 0,
            channel_y: 0,
            aps_x: 28,
            aps_y: 0,
            uptime_x: 185,
            uptime_y: 0,
            line1_y: 14,
            name_x: 5,
            name_y: 20,
            status_x: 125,
            status_y: 20,
            status_max_chars: 20,
            face_x: 0,
            face_y: 40,
            face_size: 35,
            friend_face_x: 0,
            friend_face_y: 92,
            friend_face_size: 16,
            friend_x: 40,
            friend_y: 94,
            line2_y: 108,
            shakes_x: 0,
            shakes_y: 109,
            mode_x: 225,
            mode_y: 109,
            font_size: 12,
            face_png: false,
            face_image_dir: String::new(),
        }
    }
}

/// A borrowed 1bpp packed framebuffer that implements `DrawTarget`.
///
/// Bit layout: pixel `(x, y)` maps to bit `y * width + x`, packed LSB-first
/// into `buffer`. Out-of-bounds pixels are ignored.
struct FrameBuffer<'a> {
    buffer: &'a mut [u8],
    width: u32,
    height: u32,
}

impl<'a> FrameBuffer<'a> {
    fn new(buffer: &'a mut [u8], width: u32, height: u32) -> Self {
        Self {
            buffer,
            width,
            height,
        }
    }

    fn set_pixel(&mut self, x: i32, y: i32, on: bool) {
        if x < 0 || y < 0 || x as u32 >= self.width || y as u32 >= self.height {
            return;
        }
        let index = y as usize * self.width as usize + x as usize;
        let byte = index / 8;
        let bit = (index % 8) as u8;
        if byte >= self.buffer.len() {
            return;
        }
        if on {
            self.buffer[byte] |= 1 << bit;
        } else {
            self.buffer[byte] &= !(1 << bit);
        }
    }
}

impl OriginDimensions for FrameBuffer<'_> {
    fn size(&self) -> Size {
        Size::new(self.width, self.height)
    }
}

impl DrawTarget for FrameBuffer<'_> {
    type Color = BinaryColor;
    type Error = core::convert::Infallible;

    fn draw_iter<I>(&mut self, pixels: I) -> core::result::Result<(), Self::Error>
    where
        I: IntoIterator<Item = Pixel<Self::Color>>,
    {
        for Pixel(coord, color) in pixels {
            self.set_pixel(coord.x, coord.y, color.is_on());
        }
        Ok(())
    }
}

/// Layout engine for drawing pwnagotchi frames
pub struct LayoutEngine {
    config: LayoutConfig,
}

impl LayoutEngine {
    pub fn new(config: LayoutConfig) -> Self {
        Self { config }
    }

    pub fn config(&self) -> &LayoutConfig {
        &self.config
    }

    /// Draw a complete pwnagotchi frame into `buffer`. Position-for-
    /// position match of real jayofelony/pwnagotchi's own
    /// `waveshare2in13_V4.py` layout (see the `LayoutConfig` doc comment
    /// for the exact source) -- channel/APs/uptime row, a divider,
    /// name+status (both above the face), the face itself, the closest
    /// mesh friend's own face + name/signal/handshakes line, a second
    /// divider, then PWND + mode. There is no CPU-temp/RAM field: real
    /// pwnagotchi doesn't have one without a plugin dynamically adding a
    /// UI element, a capability this project's Lua plugins don't have
    /// (see `LayoutConfig`'s doc comment) -- that data lives on the web
    /// dashboard and in the `memtemp` plugin's own log/status file
    /// instead of crowding a screen real pwnagotchi doesn't crowd either.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_pwnagotchi_frame(
        &self,
        buffer: &mut [u8],
        width: u32,
        height: u32,
        channel: u8,
        aps_count: usize,
        uptime: &str,
        name: &str,
        status: &str,
        face: &str,
        face_image: Option<&str>,
        handshakes: u32,
        total_handshakes: u32,
        level: u32,
        xp: u32,
        mode: &str,
        friend: Option<(&str, &str)>,
        info: Option<&str>,
    ) -> Result<()> {
        let mut fb = FrameBuffer::new(buffer, width, height);
        let line_style = PrimitiveStyle::with_stroke(BinaryColor::On, 1);

        // Channel / APs / uptime using DejaVu TTF (Bold label, Regular value)
        draw_labeled_value_ttf(
            &mut fb,
            "CH",
            &format!("{channel:02}"),
            self.config.channel_x,
            self.config.channel_y,
        );
        draw_labeled_value_ttf(
            &mut fb,
            "APS",
            &aps_count.to_string(),
            self.config.aps_x,
            self.config.aps_y,
        );
        draw_labeled_value_ttf(
            &mut fb,
            "UP",
            uptime,
            self.config.uptime_x,
            self.config.uptime_y,
        );

        // Divider between the top info row and the name/status/face section
        draw_horizontal_divider(&mut fb, width, self.config.line1_y, line_style);

        // Name (always shown, just below the top divider).
        draw_ttf_line(
            &mut fb,
            &format!("{name}>"),
            self.config.name_x,
            self.config.name_y,
            UI_TEXT_PX,
            TtfStyle::Bold,
        );

        // Two arrangements:
        //  * Image-face mode (custom-faces mod, e.g. pwnachu): the per-mood PNG
        //    sits on the LEFT below the name, the voice/status text runs down
        //    the RIGHT column beside it, and an optional info band (temp,
        //    pwned count, ...) sits below the face. Requested layout.
        //  * Text mode: faithful pwnagotchi layout -- status top-right, kaomoji
        //    face centered.
        let png_name = if self.config.face_png {
            face_image
        } else {
            None
        };
        let png_dims =
            png_name.and_then(|n| png_faces::face_dimensions(&self.config.face_image_dir, n));

        if let (Some(name), Some((fw, fh))) = (png_name, png_dims) {
            // Bottom band (just above line2) holds a single row: an XP progress
            // bar plus the one-line system-info string (CPU/MEM/TEMP). Keeping
            // the stats to one bottom row -- instead of stacking them in the
            // right column -- gives the voice text the whole right column, so
            // it's far more readable (requested).
            let band_h = UI_TEXT_PX as i32; // ~10px
            let band_y = self.config.line2_y - band_h - 1;

            // Face image on the left, below the name, scaled to fill the height
            // down to the bottom band while leaving a usable right column.
            let face_x = 1i32;
            let face_y = self.config.name_y + UI_TEXT_PX as i32;
            let avail_h = (band_y - face_y - 2).max(1) as f32;
            // Scale up to the smaller of the width budget (~58% of the panel,
            // leaving the right column for voice) and the available height.
            let target_w = (width as f32 * 0.58) / fw as f32;
            let target_h = avail_h / fh as f32;
            let scale = target_w.min(target_h).clamp(1.0, 2.6);
            let (dw, _dh) = png_faces::blit_face_at(
                &self.config.face_image_dir,
                name,
                face_x,
                face_y,
                scale,
                |x, y| fb.set_pixel(x, y, true),
            )
            .unwrap_or((0, 0));

            // Right column: voice/status text only, now with the full column
            // height available so it wraps to more (readable) lines.
            let col_x = face_x + dw as i32 + 5;
            let right_chars = (((width as i32 - col_x) / 6).max(5)) as usize;
            let line_h = UI_TEXT_PX as i32 + 2;
            let mut row_y = face_y;
            for line in wrap_status_text(status, right_chars).into_iter().take(5) {
                if row_y > band_y - line_h {
                    break;
                }
                draw_ttf_line(&mut fb, &line, col_x, row_y, UI_TEXT_PX, TtfStyle::Bold);
                row_y += line_h;
            }

            // Bottom band: XP bar on the left, system-info row on the right,
            // both on the same height. Bar kept narrow so the CPU/MEM/TEMP row
            // fits without clipping at the right edge.
            let bar_w = 70i32;
            let frac = (xp % 1000) as f32 / 1000.0;
            draw_xp_bar(&mut fb, 2, band_y, bar_w, band_h, level, frac);
            if let Some(info) = info {
                // Single line to the right of the XP bar (newlines flattened to
                // spaces so a multi-line info string still fits one row).
                let flat = info.replace('\n', "  ");
                draw_ttf_line(
                    &mut fb,
                    &flat,
                    2 + bar_w + 6,
                    band_y,
                    UI_TEXT_PX,
                    TtfStyle::Bold,
                );
            }
        } else {
            // Text mode: status top-right, kaomoji face centered (35pt).
            for (i, line) in wrap_status_text(status, self.config.status_max_chars)
                .into_iter()
                .take(2)
                .enumerate()
            {
                draw_ttf_line(
                    &mut fb,
                    &line,
                    self.config.status_x,
                    self.config.status_y + i as i32 * (UI_TEXT_PX as i32 + 1),
                    UI_TEXT_PX,
                    TtfStyle::Bold,
                );
            }
            draw_ttf_line(
                &mut fb,
                face,
                self.config.face_x,
                self.config.face_y,
                self.config.face_size,
                TtfStyle::Bold,
            );
        }

        // Closest mesh friend, if any
        if let Some((friend_face, friend_line)) = friend {
            draw_ttf_line(
                &mut fb,
                friend_face,
                self.config.friend_face_x,
                self.config.friend_face_y,
                self.config.friend_face_size,
                TtfStyle::Bold,
            );
            draw_ttf_line(
                &mut fb,
                friend_line,
                self.config.friend_x,
                self.config.friend_y,
                9,
                TtfStyle::Regular,
            );
        }

        // Divider between face/friend section and PWND/mode section
        draw_horizontal_divider(&mut fb, width, self.config.line2_y, line_style);

        // PWND: handshakes count formatted cleanly with DejaVu TTF
        draw_labeled_value_ttf(
            &mut fb,
            "PWND ",
            &format!("{handshakes} ({total_handshakes})"),
            self.config.shakes_x,
            self.config.shakes_y,
        );

        // Operating mode
        draw_ttf_line(
            &mut fb,
            mode,
            self.config.mode_x,
            self.config.mode_y,
            UI_TEXT_PX,
            TtfStyle::Bold,
        );

        Ok(())
    }

    /// Draw a single line of ASCII text centered horizontally, using
    /// `embedded-graphics`'s built-in font. Not suitable for kaomoji faces
    /// (use [`Self::draw_face_centered`] for those).
    /// Draw one of the tappable info screens: a title, a divider, then
    /// `(label, value)` rows.
    ///
    /// Plain labelled rows reusing the same TTF helpers as the main frame --
    /// no new font assets, and legible on a 2.13" panel while walking. Rows
    /// beyond what fits are dropped rather than drawn off the bottom edge, and
    /// an over-long value is truncated with an ellipsis rather than wrapped
    /// (see `truncate_to_width`).
    pub fn draw_info_screen(
        &self,
        buffer: &mut [u8],
        width: u32,
        height: u32,
        title: &str,
        rows: &[(String, String)],
    ) -> Result<()> {
        let mut fb = FrameBuffer::new(buffer, width, height);
        let line_style = PrimitiveStyle::with_stroke(BinaryColor::On, 1);

        let margin = 2i32;
        draw_ttf_line(&mut fb, title, margin, 0, UI_TEXT_PX, TtfStyle::Bold);

        let divider_y = INFO_ROW_HEIGHT;
        draw_horizontal_divider(&mut fb, width, divider_y, line_style);

        let mut y = divider_y + 3;
        for (label, value) in rows {
            // Stop before drawing past the bottom edge.
            if y + INFO_ROW_HEIGHT > height as i32 {
                break;
            }
            let label_text = format!("{label} ");
            let label_w: i32 = label_text
                .chars()
                .map(|c| ttf::advance_of(TtfStyle::Bold, c, UI_TEXT_PX))
                .sum();
            let avail = width as i32 - margin - label_w;
            let value = truncate_to_width(value, avail);
            draw_labeled_value_ttf(&mut fb, &label_text, &value, margin, y);
            y += INFO_ROW_HEIGHT;
        }
        Ok(())
    }

    pub fn draw_text_centered(
        &self,
        buffer: &mut [u8],
        width: u32,
        height: u32,
        text: &str,
    ) -> Result<()> {
        let mut fb = FrameBuffer::new(buffer, width, height);
        let style = MonoTextStyle::new(&FONT_9X15, BinaryColor::On);
        // `Baseline::Middle` (not the crate's default `Alphabetic`) so
        // the text is actually vertically centered on `height / 2`
        // instead of having that point treated as its bottom edge --
        // see `draw_line`'s doc comment for why Alphabetic baseline is
        // the wrong default here.
        let text_style = embedded_graphics::text::TextStyleBuilder::new()
            .alignment(Alignment::Center)
            .baseline(Baseline::Middle)
            .build();
        Text::with_text_style(
            text,
            Point::new(width as i32 / 2, height as i32 / 2),
            style,
            text_style,
        )
        .draw(&mut fb)
        .ok();
        Ok(())
    }

    /// Draw a kaomoji face string centered horizontally, using the bundled
    /// DejaVuSansMono-Bold TTF at the face size (see `crate::ttf`).
    pub fn draw_face_centered(
        &self,
        buffer: &mut [u8],
        width: u32,
        height: u32,
        face: &str,
    ) -> Result<()> {
        let mut fb = FrameBuffer::new(buffer, width, height);
        let px = self.config.face_size;
        let text_w = ttf_line_width(face, px, TtfStyle::Bold);
        let x = (width as i32 - text_w) / 2;
        let y = (height as i32 - px as i32) / 2;
        draw_ttf_line(&mut fb, face, x, y, px, TtfStyle::Bold);
        Ok(())
    }

    /// Draw text at an explicit position.
    pub fn draw_text(
        &self,
        buffer: &mut [u8],
        width: u32,
        height: u32,
        text: &str,
        x: i32,
        y: i32,
    ) -> Result<()> {
        let mut fb = FrameBuffer::new(buffer, width, height);
        let style = MonoTextStyle::new(&FONT_6X10, BinaryColor::On);
        draw_line(&mut fb, text, &style, x, y)
    }
}

fn draw_line(
    fb: &mut FrameBuffer<'_>,
    text: &str,
    style: &MonoTextStyle<'_, BinaryColor>,
    x: i32,
    y: i32,
) -> Result<()> {
    // `Baseline::Top`, not the crate's default `Baseline::Alphabetic`:
    // every y-coordinate in this layout (copied from real pwnagotchi's
    // own PIL-based `waveshare2in13_V4.py`, which anchors text at its
    // top-left corner) assumes `y` is the top of the glyph. Confirmed by
    // direct experiment that the default Alphabetic baseline treats `y`
    // as the text's *bottom* edge instead, so most of a glyph drawn at
    // e.g. y=0 (the channel/aps/uptime row) rendered above row 0 and got
    // silently clipped off the framebuffer -- on real hardware this
    // showed up as the top status row being reduced to unreadable
    // fragments (confirmed against a real device photo).
    Text::with_baseline(text, Point::new(x, y), *style, Baseline::Top)
        .draw(fb)
        .ok();
    Ok(())
}

/// Draw a "LABEL value" pair the way real pwnagotchi's `LabeledValue`
/// widget does: the label and value are two separately-positioned draw
/// calls (offset a fixed gap apart), not one concatenated string. Assumes
/// `FONT_6X10`, whose glyphs are exactly 6px wide, so the value's x
/// position can be computed directly from the label's length instead of
/// needing a text-measurement API.
/// Vertical distance between rows on an info screen. `UI_TEXT_PX` is the glyph
/// height; a few px of leading keeps rows from touching on the panel.
const INFO_ROW_HEIGHT: i32 = UI_TEXT_PX as i32 + 4;

/// Truncate `s` so it fits in `max_px`, appending an ellipsis when it does not.
///
/// Wrapping is deliberately not an option: a 2.13" panel has ~6 usable rows, so
/// a wrapped value would push later rows off-screen entirely. A visibly
/// truncated value is far better than a silently missing row.
fn truncate_to_width(s: &str, max_px: i32) -> String {
    let measure =
        |t: &str| -> i32 { t.chars().map(|c| ttf::advance_of(TtfStyle::Bold, c, UI_TEXT_PX)).sum() };
    if measure(s) <= max_px {
        return s.to_string();
    }
    let budget = (max_px - measure("...")).max(0);
    let mut out = String::new();
    let mut used = 0;
    for ch in s.chars() {
        let w = ttf::advance_of(TtfStyle::Bold, ch, UI_TEXT_PX);
        if used + w > budget {
            break;
        }
        out.push(ch);
        used += w;
    }
    out.push_str("...");
    out
}

fn draw_labeled_value_ttf(fb: &mut FrameBuffer<'_>, label: &str, value: &str, x: i32, y: i32) {
    // Both parts bold: our unhinted rasterizer drops the ~1px stems of Regular
    // glyphs at this size, so bold (thicker stems that survive thresholding)
    // reads far more clearly on the panel.
    let label_w = draw_ttf_line(fb, label, x, y, UI_TEXT_PX, TtfStyle::Bold);
    draw_ttf_line(fb, value, x + label_w, y, UI_TEXT_PX, TtfStyle::Bold);
}

/// Draw an XP progress bar: a `LvN` label, an outlined track, and a filled
/// portion proportional to `frac` (0..=1, progress within the current level).
/// Used at the bottom band of the image-face (pwnachu) layout.
fn draw_xp_bar(fb: &mut FrameBuffer<'_>, x: i32, y: i32, w: i32, h: i32, level: u32, frac: f32) {
    // "LvN " label, then the track starts after it.
    let label = format!("Lv{level}");
    let label_w = draw_ttf_line(fb, &label, x, y, UI_TEXT_PX, TtfStyle::Bold);
    let track_x = x + label_w + 3;
    let track_w = (w - label_w - 3).max(4);
    // Outline.
    for gx in 0..track_w {
        fb.set_pixel(track_x + gx, y, true);
        fb.set_pixel(track_x + gx, y + h - 1, true);
    }
    for gy in 0..h {
        fb.set_pixel(track_x, y + gy, true);
        fb.set_pixel(track_x + track_w - 1, y + gy, true);
    }
    // Fill (inset by 2px so it reads distinctly inside the outline).
    let fill_w = ((track_w - 4) as f32 * frac.clamp(0.0, 1.0)).round() as i32;
    for gy in 2..(h - 2).max(2) {
        for gx in 0..fill_w {
            fb.set_pixel(track_x + 2 + gx, y + gy, true);
        }
    }
}

/// Draw a full-width horizontal divider line at `y` -- the section
/// borders that make this read as an actual pwnagotchi screen instead of
/// unbordered stacked text.
fn draw_horizontal_divider(
    fb: &mut FrameBuffer<'_>,
    width: u32,
    y: i32,
    style: PrimitiveStyle<BinaryColor>,
) {
    Line::new(Point::new(0, y), Point::new(width as i32 - 1, y))
        .into_styled(style)
        .draw(fb)
        .ok();
}

/// Word-wrap `text` into lines of at most `max_chars` characters, the way
/// real pwnagotchi's `status` field wraps via Python's
/// `textwrap.TextWrapper`. A word longer than `max_chars` on its own
/// still gets its own line rather than being split mid-word.
fn wrap_status_text(text: &str, max_chars: usize) -> Vec<String> {
    if max_chars == 0 {
        return vec![text.to_string()];
    }
    let mut lines = Vec::new();
    let mut current = String::new();
    for word in text.split_whitespace() {
        if current.is_empty() {
            current.push_str(word);
        } else if current.chars().count() + 1 + word.chars().count() <= max_chars {
            current.push(' ');
            current.push_str(word);
        } else {
            lines.push(std::mem::take(&mut current));
            current.push_str(word);
        }
    }
    if !current.is_empty() || lines.is_empty() {
        lines.push(current);
    }
    lines
}

/// Draw a face/text string using the bundled DejaVuSansMono TTF at `px`
/// pixels, matching real pwnagotchi's PIL/FreeType rendering (the face is
/// DejaVuSansMono-Bold @ 35 px). `(x, y)` is the top-left anchor, the same
/// convention real pwnagotchi's layout uses.
///
/// For each character we rasterize the outline via `crate::ttf` (smooth,
/// size-accurate) and threshold its coverage into the 1bpp framebuffer.
/// DejaVu covers every symbol our face set uses, so this is pixel-faithful
/// to the original. For any codepoint DejaVu lacks (rare -- e.g. a CJK
/// symbol), we fall back to the legacy Unifont bitmap atlas
/// (`fonts::kaomoji_glyph`), upscaled to approximately `px` so it doesn't
/// look tiny beside the TTF glyphs. Returns the total advanced width in px.
fn draw_ttf_line(
    fb: &mut FrameBuffer<'_>,
    text: &str,
    x: i32,
    y: i32,
    px: u32,
    style: TtfStyle,
) -> i32 {
    let ascent = ttf::line_ascent(style, px);
    let mut pen_x = x;
    for ch in text.chars() {
        match ttf::rasterize_glyph(style, ch, px) {
            Some(g) => {
                // Place the glyph bitmap: its left edge at pen+left, its top
                // edge at baseline-top where baseline = y + ascent.
                blit_coverage(
                    fb,
                    &g.coverage,
                    g.width,
                    g.height,
                    pen_x + g.left,
                    y + ascent - g.top,
                );
                pen_x += g.advance;
            }
            None => {
                // Unifont fallback for a codepoint DejaVu lacks. Upscale the
                // 16 px cell to ~px so it visually matches the TTF glyphs.
                let scale = ((px as i32 + 8) / 16).max(1);
                if let Some(bits) = fonts::kaomoji_glyph(ch) {
                    blit_glyph(fb, bits, pen_x, unifont_cell_top(y, ascent, scale), scale);
                    // Advance by the cell's ACTUAL rendered width, not the
                    // generic tofu-box heuristic below. At the real face size
                    // (px=35, scale=2) the heuristic returns ~21px while the
                    // cell painted is 32px wide -- the next character started
                    // 11px inside the glyph just drawn, overlapping it. For a
                    // face like "(\u{2310}\u{25a0}_\u{25a0})", where both
                    // symbols after '(' fall back to Unifont, that stacked
                    // into the merged, garbled clump seen on real hardware
                    // (confirmed against the user's photos), not just a minor
                    // vertical misalignment.
                    pen_x += fonts::GLYPH_CELL_W as i32 * scale;
                } else {
                    // No bitmap either (codepoint outside the pre-rasterized
                    // set) -- nothing was drawn, so fall back to the TTF
                    // advance heuristic just to keep the cursor moving.
                    pen_x += ttf::advance_of(style, ch, px);
                }
            }
        }
    }
    pen_x - x
}

/// Row (0..16) of Unifont's 16px-em glyph cell that its baseline sits on.
///
/// Unifont's published metrics are a 16px em with a 14px ascent and 2px
/// descent (<https://unifoundry.com/unifont/>), so the baseline sits 14 rows
/// down from the top of every glyph's 16x16 cell -- this holds for the whole
/// font at its native size, not per-glyph, since it's a fixed-metrics bitmap
/// font.
const UNIFONT_BASELINE_ROW: i32 = 14;

/// Top-left y for a Unifont fallback cell so its baseline lands on the same
/// line the TTF path uses (`y + ascent`), instead of the cell's *top* sitting
/// at the line's top.
///
/// Before this, `draw_ttf_line`'s fallback branch passed `y` (line-top)
/// straight to [`blit_glyph`] while the TTF branch placed glyphs at
/// `y + ascent - g.top` (baseline-aligned) -- every Unifont glyph rendered
/// `ascent` pixels too high, floating disconnected above the TTF-drawn
/// characters around it. This is what made mixed-font kaomoji (e.g. the COOL
/// face `(⌐■_■)`, whose `⌐`/`■` fall back to Unifont) look wrong on real
/// hardware even though each individual glyph bitmap was correct in isolation
/// (confirmed by inspecting the raw atlas bytes for U+2310/U+25A0).
fn unifont_cell_top(y: i32, ascent: i32, scale: i32) -> i32 {
    y + ascent - UNIFONT_BASELINE_ROW * scale
}

/// Total pixel width [`draw_ttf_line`] would occupy for `text` at `px`.
fn ttf_line_width(text: &str, px: u32, style: TtfStyle) -> i32 {
    text.chars().map(|c| ttf::advance_of(style, c, px)).sum()
}

/// Threshold-blit a fontdue coverage bitmap (`width * height` bytes, one per
/// pixel, 0..=255) onto `fb` at top-left `(x, y)`. Coverage > 127 becomes
/// ink -- a simple 1bpp threshold, which is what the e-ink panel needs.
fn blit_coverage(
    fb: &mut FrameBuffer<'_>,
    coverage: &[u8],
    width: usize,
    height: usize,
    x: i32,
    y: i32,
) {
    for gy in 0..height {
        for gx in 0..width {
            // Lower-than-50% threshold. On a 1bpp panel a thin (~1px) stem of
            // an unhinted glyph anti-aliases to ~half coverage split across two
            // pixel columns, so a 50% (>127) cut drops the stem entirely --
            // exactly the "letters missing strokes / not legible" look on real
            // hardware (fontdue does no grid-fitting/hinting, unlike the
            // FreeType rendering upstream's PIL uses). Cutting at ~35% keeps
            // those partial-coverage stems as ink, giving fuller, more legible
            // glyphs at the small UI sizes.
            if coverage[gy * width + gx] >= COVERAGE_INK_THRESHOLD {
                fb.set_pixel(x + gx as i32, y + gy as i32, true);
            }
        }
    }
}

/// Coverage (0..=255) at or above which a rasterized glyph pixel becomes ink.
/// See [`blit_coverage`] for why this is well below 50%.
const COVERAGE_INK_THRESHOLD: u8 = 150;

/// Pixel size for the UI text (header/name/status/footer). Matches upstream
/// pwnagotchi's DejaVuSansMono 10px here (`fonts.setup(10, 9, 10, ...)`). The
/// legibility win over the previous 9px comes mostly from the lower
/// [`COVERAGE_INK_THRESHOLD`] (fuller stems), not raw size, so this stays at 10
/// to keep the header/footer within the OG's own field x-positions.
const UI_TEXT_PX: u32 = 10;

/// Blit a single pre-rasterized Unifont glyph cell onto `fb` at `(x, y)`
/// (top-left origin), each source pixel replicated as a `scale x scale`
/// block. Bits are packed MSB-first, padded to a byte boundary per row;
/// bit == 1 means "ink". Retained only as the missing-glyph fallback path
/// inside [`draw_ttf_line`].
fn blit_glyph(
    fb: &mut FrameBuffer<'_>,
    bits: &[u8; fonts::GLYPH_BYTES],
    x: i32,
    y: i32,
    scale: i32,
) {
    let row_bytes = (fonts::GLYPH_CELL_W as usize).div_ceil(8);
    for gy in 0..fonts::GLYPH_CELL_H as i32 {
        for gx in 0..fonts::GLYPH_CELL_W as i32 {
            let byte = bits[gy as usize * row_bytes + (gx as usize / 8)];
            let bit = (byte >> (7 - (gx as u32 % 8))) & 1;
            if bit == 1 {
                for sy in 0..scale {
                    for sx in 0..scale {
                        fb.set_pixel(x + gx * scale + sx, y + gy * scale + sy, true);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_layout_config_default() {
        let config = LayoutConfig::default();
        assert_eq!(config.face_x, 0);
        assert_eq!(config.face_y, 40);
        assert_eq!(config.name_x, 5);
        assert_eq!(config.mode_x, 225);
    }

    #[test]
    fn test_draw_sets_pixels() {
        let width = 128u32;
        let height = 64u32;
        let mut buffer = vec![0u8; (width * height / 8) as usize];
        let engine = LayoutEngine::new(LayoutConfig::default());
        engine
            .draw_text(&mut buffer, width, height, "HELLO", 0, 12)
            .unwrap();
        // Some pixels should now be set.
        assert!(buffer.iter().any(|&b| b != 0));
    }

    #[test]
    fn test_unifont_cell_top_aligns_baseline_with_ttf_line() {
        // ascent=20, scale=2: the cell's baseline row (14*scale=28 rows down
        // from the cell's top) must land exactly on the TTF baseline (y+ascent).
        assert_eq!(unifont_cell_top(100, 20, 2), 100 + 20 - 28);
    }

    #[test]
    fn test_unifont_fallback_glyph_shares_baseline_with_ttf_glyphs() {
        // Regression test for the fallback-cell vertical alignment: '\u{5355}'
        // (单, CJK -- confirmed missing from DejaVu by
        // `ttf::test_missing_glyph_returns_none`, and confirmed present in the
        // Unifont atlas by `test_draw_face_centered_renders_kaomoji`'s
        // "(单__单)" face) genuinely exercises the fallback path, unlike
        // '\u{25a0}' (BLACK SQUARE) or '\u{2310}' (the COOL face's glasses
        // symbols) -- DejaVu Sans Mono Bold actually HAS native glyphs for
        // those (confirmed via a real-PIL reference render using the same
        // bundled font, see tools/parity/probes/render_reference_face.py),
        // so they take the `Some(g)` branch above and never reach this
        // fallback at all. Before this fix, the fallback cell's TOP was
        // pinned to the line's top instead of its BASELINE being aligned to
        // the TTF baseline via `unifont_cell_top`. Both should reach down to
        // roughly the same bottom row -- "roughly" because this compares two
        // different font systems' metrics (DejaVu's real ascent vs Unifont's
        // assumed 14-row baseline), so a few pixels of per-glyph variance is
        // expected and not a regression: measured directly, 'H' (TTF) vs
        // '\u{5355}' (fallback) differ by 4px even with the fix correctly
        // applied, because 单's own ink doesn't reach as far down inside its
        // 16x16 cell as a glyph like '\u{25a0}' (BLACK SQUARE, which nearly
        // fills its cell) would -- that's the glyph's shape, not the cell's
        // position. At `face_size = 35` (`LayoutConfig::default`,
        // `TtfStyle::Bold` -- the real face-rendering parameters), DejaVu
        // Bold's ascent happens to sit very close to Unifont's 14*scale=28
        // assumption, so this fix's practical impact at this specific
        // font/size is modest; the threshold below guards against a GROSS
        // regression (the old bug's magnitude was `ascent` pixels, tens of
        // px), not sub-pixel-perfect cross-font alignment.
        let width = 96u32;
        let height = 64u32;
        let px = 35u32;
        let y = 4i32;

        let mut buf_ttf = vec![0u8; (width * height).div_ceil(8) as usize];
        let mut buf_fallback = vec![0u8; (width * height).div_ceil(8) as usize];
        {
            let mut fb = FrameBuffer::new(&mut buf_ttf, width, height);
            draw_ttf_line(&mut fb, "H", 2, y, px, TtfStyle::Bold);
        }
        {
            let mut fb = FrameBuffer::new(&mut buf_fallback, width, height);
            draw_ttf_line(&mut fb, "\u{5355}", 2, y, px, TtfStyle::Bold);
        }

        let bottom_ink_row = |buf: &[u8]| -> Option<u32> {
            (0..height)
                .rev()
                .find(|&row| (0..width).any(|col| pixel_on(buf, width, col, row)))
        };
        let ttf_bottom = bottom_ink_row(&buf_ttf).expect("TTF glyph 'H' drew no pixels");
        let fallback_bottom =
            bottom_ink_row(&buf_fallback).expect("fallback glyph U+5355 drew no pixels");

        let diff = (ttf_bottom as i32 - fallback_bottom as i32).abs();
        assert!(
            diff <= 8,
            "fallback glyph's baseline diverges from the TTF baseline by {diff}px \
             (ttf_bottom={ttf_bottom}, fallback_bottom={fallback_bottom}) -- \
             measured natural per-glyph variance for this font/size is ~4px \
             (see comment above), so this large a gap means the cell itself \
             is mispositioned, not just a differently-shaped glyph"
        );
    }

    #[test]
    fn test_unifont_fallback_advance_matches_rendered_cell_width() {
        // Regression test: at the real face size (px=35, TtfStyle::Bold --
        // LayoutConfig::default), draw two consecutive Unifont-fallback
        // glyphs ('\u{5355}\u{5355}' -- 单, confirmed missing from DejaVu, see
        // the sibling baseline test above for why this char and not the COOL
        // face's own '\u{2310}'/'\u{25a0}' -- those ARE covered by DejaVu and
        // never reach this path) and assert the pen advanced by the FULL
        // rendered cell width between them, not the generic TTF tofu-box
        // heuristic (~21px vs the actual 32px cell at scale=2), which used to
        // make the second glyph start 11px inside the first one's footprint.
        let width = 96u32;
        let height = 64u32;
        let px = 35u32;
        let y = 4i32;
        let scale = ((px as i32 + 8) / 16).max(1);

        let mut buf = vec![0u8; (width * height).div_ceil(8) as usize];
        let advanced = {
            let mut fb = FrameBuffer::new(&mut buf, width, height);
            draw_ttf_line(&mut fb, "\u{5355}\u{5355}", 2, y, px, TtfStyle::Bold)
        };
        let expected = fonts::GLYPH_CELL_W as i32 * scale * 2; // two fallback cells
        assert_eq!(
            advanced,
            expected,
            "pen advanced {advanced}px for two Unifont fallback glyphs, expected \
             {expected}px (2 * {}px cell) -- a shorter advance means the second \
             glyph overlaps the first",
            fonts::GLYPH_CELL_W as i32 * scale
        );
    }

    #[test]
    fn test_draw_face_centered_renders_kaomoji() {
        // Regression test for the "kaomoji renders as tofu" bug: every mood
        // face in `agent::faces` must actually paint pixels, not just
        // advance the cursor over unsupported codepoints.
        let width = 128u32;
        let height = 64u32;
        for face in ["( ⚆_⚆)", "(♥‿‿♥)", "(单__单)", "(•̀ᴗ•́)", "(ب__ب)"] {
            let mut buffer = vec![0u8; (width * height / 8) as usize];
            let engine = LayoutEngine::new(LayoutConfig::default());
            engine
                .draw_face_centered(&mut buffer, width, height, face)
                .unwrap();
            assert!(
                buffer.iter().any(|&b| b != 0),
                "face {face:?} produced an empty framebuffer"
            );
        }
    }

    // Shared test scaffolding: 250x122 matches this project's default
    // DisplayConfig (Waveshare 2.13" V4 landscape).
    fn new_test_buffer() -> (u32, u32, Vec<u8>) {
        let (width, height) = (250u32, 122u32);
        let buffer = vec![0u8; (width as usize * height as usize).div_ceil(8)];
        (width, height, buffer)
    }

    fn pixel_on(buffer: &[u8], width: u32, x: u32, y: u32) -> bool {
        let index = (y as usize) * (width as usize) + (x as usize);
        (buffer[index / 8] >> (index % 8)) & 1 != 0
    }

    fn region_has_pixels(
        buffer: &[u8],
        width: u32,
        x_range: std::ops::Range<u32>,
        y_range: std::ops::Range<u32>,
    ) -> bool {
        x_range
            .clone()
            .any(|x| y_range.clone().any(|y| pixel_on(buffer, width, x, y)))
    }

    #[test]
    fn test_draw_pwnagotchi_frame_places_labeled_fields_at_configured_positions() {
        let (width, height, mut buffer) = new_test_buffer();
        let config = LayoutConfig::default();
        let (ch_x, ch_y) = (config.channel_x as u32, config.channel_y as u32);
        let (aps_x, aps_y) = (config.aps_x as u32, config.aps_y as u32);
        let (up_x, up_y) = (config.uptime_x as u32, config.uptime_y as u32);
        let engine = LayoutEngine::new(config);
        engine
            .draw_pwnagotchi_frame(
                &mut buffer,
                width,
                height,
                6,
                3,
                "01:02:03",
                "pwn",
                "hello",
                "(◕‿‿◕)",
                None,
                1,
                5,
                2,
                150,
                "AUTO",
                None,
                None,
            )
            .unwrap();

        assert!(
            region_has_pixels(&buffer, width, ch_x..ch_x + 20, ch_y..ch_y + 10),
            "expected CH field near (channel_x={ch_x}, channel_y={ch_y})"
        );
        assert!(
            region_has_pixels(&buffer, width, aps_x..aps_x + 20, aps_y..aps_y + 10),
            "expected APS field near (aps_x={aps_x}, aps_y={aps_y})"
        );
        assert!(
            region_has_pixels(&buffer, width, up_x..up_x + 40, up_y..up_y + 10),
            "expected UP field near (uptime_x={up_x}, uptime_y={up_y})"
        );
    }

    #[test]
    fn test_draw_pwnagotchi_frame_draws_section_dividers() {
        // The horizontal divider lines separating the top info row, the
        // face/friend section, and the status/PWND section are what
        // makes this read as an actual pwnagotchi screen instead of
        // stacked, unbordered lines of text.
        let (width, height, mut buffer) = new_test_buffer();
        let config = LayoutConfig::default();
        let (line1_y, line2_y) = (config.line1_y as u32, config.line2_y as u32);
        let engine = LayoutEngine::new(config);
        engine
            .draw_pwnagotchi_frame(
                &mut buffer,
                width,
                height,
                1,
                0,
                "0s",
                "pwn",
                "",
                "",
                None,
                0,
                0,
                0,
                0,
                "AUTO",
                None,
                None,
            )
            .unwrap();

        let row_coverage = |y: u32| {
            (0..width)
                .filter(|&x| pixel_on(&buffer, width, x, y))
                .count()
        };

        assert!(
            row_coverage(line1_y) > (width as usize) / 2,
            "expected a full-width divider at line1_y={line1_y}"
        );
        assert!(
            row_coverage(line2_y) > (width as usize) / 2,
            "expected a full-width divider at line2_y={line2_y}"
        );
    }

    #[test]
    fn test_draw_pwnagotchi_frame_draws_friend_line_when_present() {
        let (width, height, mut buffer) = new_test_buffer();
        let config = LayoutConfig::default();
        let (friend_x, friend_y) = (config.friend_x as u32, config.friend_y as u32);
        let engine = LayoutEngine::new(config);
        engine
            .draw_pwnagotchi_frame(
                &mut buffer,
                width,
                height,
                1,
                0,
                "0s",
                "pwn",
                "",
                "",
                None,
                0,
                0,
                0,
                0,
                "AUTO",
                Some(("(♥‿‿♥)", "|||| buddy 2 (5)")),
                None,
            )
            .unwrap();

        assert!(
            region_has_pixels(
                &buffer,
                width,
                friend_x..friend_x + 60,
                friend_y..friend_y + 10
            ),
            "expected a friend line near (friend_x={friend_x}, friend_y={friend_y})"
        );
    }

    #[test]
    fn test_draw_pwnagotchi_frame_draws_friend_face_when_present() {
        let (width, height, mut buffer) = new_test_buffer();
        let config = LayoutConfig::default();
        let (ff_x, ff_y) = (config.friend_face_x as u32, config.friend_face_y as u32);
        let engine = LayoutEngine::new(config);
        engine
            .draw_pwnagotchi_frame(
                &mut buffer,
                width,
                height,
                1,
                0,
                "0s",
                "pwn",
                "",
                "",
                None,
                0,
                0,
                0,
                0,
                "AUTO",
                Some(("(♥‿‿♥)", "|||| buddy 2 (5)")),
                None,
            )
            .unwrap();

        assert!(
            region_has_pixels(&buffer, width, ff_x..ff_x + 16, ff_y..ff_y + 16),
            "expected the friend's own face bitmap near (friend_face_x={ff_x}, friend_face_y={ff_y})"
        );
    }

    #[test]
    fn test_draw_pwnagotchi_frame_face_renders_at_ttf_size() {
        // Regression test for the "face isn't even close to the original"
        // gap: the face must render at the real pwnagotchi size (35 px
        // DejaVuSansMono-Bold), noticeably taller than the old 16 px base
        // cell -- so there must be face ink well below `face_y + 16`.
        let (width, height, mut buffer) = new_test_buffer();
        let config = LayoutConfig::default();
        assert_eq!(
            config.face_size, 35,
            "face should render at real pwnagotchi's 35px"
        );
        let (face_x, face_y, px) = (config.face_x as u32, config.face_y as u32, config.face_size);
        let engine = LayoutEngine::new(config);
        engine
            .draw_pwnagotchi_frame(
                &mut buffer,
                width,
                height,
                1,
                0,
                "0s",
                "pwn",
                "",
                "(◕‿‿◕)",
                None,
                0,
                0,
                0,
                0,
                "AUTO",
                None,
                None,
            )
            .unwrap();

        // A 16px render would never place ink below `face_y + 16`. A 35px
        // TTF face reaches well beyond that. The parens span most of the
        // face height, so there must be ink in the lower part of the glyph.
        let old_cell_bottom = face_y + 16;
        let ttf_bottom = (face_y + px).min(height);
        assert!(
            region_has_pixels(
                &buffer,
                width,
                face_x..face_x + 30,
                old_cell_bottom..ttf_bottom
            ),
            "expected face ink below the old 16px cell (in the 35px TTF region), \
             found none -- face may still be rendering small"
        );
    }

    #[test]
    fn test_wrap_status_text_splits_on_word_boundaries() {
        let wrapped = wrap_status_text("the quick brown fox jumps", 10);
        assert_eq!(wrapped, vec!["the quick", "brown fox", "jumps"]);
    }

    #[test]
    fn test_wrap_status_text_short_text_is_single_line() {
        assert_eq!(wrap_status_text("hi", 10), vec!["hi"]);
    }

    #[test]
    fn test_ttf_line_width_is_monospace_multiple() {
        // DejaVuSansMono is monospace: a line's TTF width is N glyphs times
        // the single-glyph advance. Every ASCII face char shares that advance.
        let px = 35u32;
        let single = ttf::advance_of(TtfStyle::Bold, '(', px);
        assert_eq!(ttf_line_width("(-_-)", px, TtfStyle::Bold), single * 5);
    }

    #[test]
    fn test_ttf_line_width_scales_with_size() {
        // A face rendered at the 35px face size is wider than at a small size.
        let big = ttf_line_width("(-_-)", 35, TtfStyle::Bold);
        let small = ttf_line_width("(-_-)", 12, TtfStyle::Bold);
        assert!(big > small);
    }

    #[test]
    fn test_draw_ttf_line_advances_left_to_right() {
        // Drawing a multi-char face must place later glyphs to the right of
        // earlier ones (monospace advance), producing a compact face across
        // roughly `chars * advance` pixels -- not scattered across the panel.
        let (width, height) = (250u32, 40u32);
        let mut buffer = vec![0u8; (width as usize * height as usize).div_ceil(8)];
        let mut fb = FrameBuffer::new(&mut buffer, width, height);
        let advanced = draw_ttf_line(&mut fb, "(-_-)", 0, 0, 35, TtfStyle::Bold);
        let expected = ttf_line_width("(-_-)", 35, TtfStyle::Bold);
        assert_eq!(advanced, expected);
        // The 5-glyph face at ~21px advance should span well under half the
        // 250px panel, i.e. it's compact, not spread across the screen.
        assert!(
            advanced < 130,
            "face should be compact, spanned {advanced}px"
        );
        assert!(
            advanced > 40,
            "face should have real width, spanned {advanced}px"
        );
    }
}
