//! Image (PNG) face rendering -- pwnagotchi's "custom faces mod" (e.g. the
//! pwnachu / Pikachu theme).
//!
//! When `ui.faces.png = true`, the centered kaomoji text face is replaced by a
//! per-mood PNG loaded from `<image_dir>/<MOOD>.png` (e.g. `COOL.png`,
//! `LOOK_R.png`; see [`pwncore::Mood::face_image_name`]). The image is decoded
//! once and cached, then thresholded to 1bpp and blitted into the framebuffer.
//! If the file is missing or fails to decode, the caller falls back to the
//! text face, so a broken/absent theme never blanks the screen.
//!
//! Ink rule: a source pixel becomes ink (black) when it is sufficiently opaque
//! AND dark. Theme art is black line-work on a transparent or white background,
//! so transparent/white pixels stay as panel background and only the drawn
//! strokes become ink -- the same result as PIL pasting the PNG over the white
//! e-ink canvas.

use std::cell::RefCell;
use std::collections::HashMap;

/// A decoded 1bpp-ready image: per-pixel "is ink" plus dimensions.
#[derive(Clone)]
struct DecodedFace {
    width: usize,
    height: usize,
    /// `width * height`, row-major; true = ink (draw black).
    ink: Vec<bool>,
}

thread_local! {
    // Keyed by full path. `None` caches a decode failure / missing file so we
    // don't stat+fail every single 1s display tick.
    static CACHE: RefCell<HashMap<String, Option<DecodedFace>>> = RefCell::new(HashMap::new());
}

/// Opacity/darkness cutoffs for turning a source pixel into ink.
const ALPHA_MIN: u8 = 128;
const LUMA_MAX: u8 = 128;

fn decode(path: &str) -> Option<DecodedFace> {
    let file = std::fs::File::open(path).ok()?;
    let decoder = png::Decoder::new(std::io::BufReader::new(file));
    let mut reader = decoder.read_info().ok()?;
    let mut buf = vec![0u8; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).ok()?;
    let (w, h) = (info.width as usize, info.height as usize);
    let bytes = &buf[..info.buffer_size()];

    // Only 8-bit inputs are handled; every pwnagotchi custom-face theme ships
    // 8-bit PNGs (gray+alpha most commonly). Anything else falls back to text.
    if info.bit_depth != png::BitDepth::Eight {
        return None;
    }
    let channels = match info.color_type {
        png::ColorType::Grayscale => 1,
        png::ColorType::GrayscaleAlpha => 2,
        png::ColorType::Rgb => 3,
        png::ColorType::Rgba => 4,
        // Indexed would need palette expansion; not emitted by these themes.
        png::ColorType::Indexed => return None,
    };
    if bytes.len() < w * h * channels {
        return None;
    }

    let mut ink = vec![false; w * h];
    for i in 0..(w * h) {
        let px = &bytes[i * channels..i * channels + channels];
        let (luma, alpha) = match channels {
            1 => (px[0], 255u8),
            2 => (px[0], px[1]),
            3 => (luma_rgb(px[0], px[1], px[2]), 255),
            4 => (luma_rgb(px[0], px[1], px[2]), px[3]),
            _ => unreachable!(),
        };
        ink[i] = alpha >= ALPHA_MIN && luma <= LUMA_MAX;
    }
    Some(DecodedFace {
        width: w,
        height: h,
        ink,
    })
}

fn luma_rgb(r: u8, g: u8, b: u8) -> u8 {
    // Rec. 601 luma, integer approximation.
    ((77 * r as u32 + 150 * g as u32 + 29 * b as u32) >> 8) as u8
}

/// Look up (decoding+caching on first use) the ink bitmap for `path`.
/// Returns `(width, height, ink_row_major)` or `None` if unavailable.
fn cached(path: &str) -> Option<DecodedFace> {
    CACHE.with(|c| {
        let mut map = c.borrow_mut();
        if let Some(entry) = map.get(path) {
            return entry.clone();
        }
        let decoded = decode(path);
        map.insert(path.to_string(), decoded.clone());
        decoded
    })
}

/// Decoded dimensions of the mood's face PNG, if it exists and decodes.
/// Lets the layout compute placement (centering, right-column voice offset)
/// before blitting.
pub(crate) fn face_dimensions(image_dir: &str, name: &str) -> Option<(usize, usize)> {
    let path = format!("{}/{}.png", image_dir.trim_end_matches('/'), name);
    cached(&path).map(|img| (img.width, img.height))
}

/// Blit the mood's face PNG (`<image_dir>/<name>.png`) into the framebuffer
/// with its top-left at `(x0, y0)`, nearest-neighbor scaled by `scale`
/// (`1.0` = native). `set_ink` sets one pixel to ink. Returns the drawn
/// (scaled) `(width, height)` on success, or `None` if the file was
/// missing/undecodable (caller should draw the text face instead).
pub(crate) fn blit_face_at(
    image_dir: &str,
    name: &str,
    x0: i32,
    y0: i32,
    scale: f32,
    mut set_ink: impl FnMut(i32, i32),
) -> Option<(usize, usize)> {
    let path = format!("{}/{}.png", image_dir.trim_end_matches('/'), name);
    let img = cached(&path)?;
    if img.width == 0 || img.height == 0 {
        return None;
    }
    let scale = if scale > 0.1 { scale } else { 1.0 };
    let dw = ((img.width as f32) * scale).round() as usize;
    let dh = ((img.height as f32) * scale).round() as usize;
    for dy in 0..dh {
        // Nearest-neighbor source row/col.
        let sy = ((dy as f32) / scale) as usize;
        let sy = sy.min(img.height - 1);
        for dx in 0..dw {
            let sx = ((dx as f32) / scale) as usize;
            let sx = sx.min(img.width - 1);
            if img.ink[sy * img.width + sx] {
                set_ink(x0 + dx as i32, y0 + dy as i32);
            }
        }
    }
    Some((dw, dh))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_file_returns_none() {
        let mut drew = false;
        let got = blit_face_at("/nonexistent/dir", "COOL", 0, 0, 1.0, |_x, _y| drew = true);
        assert!(got.is_none());
        assert!(!drew);
        assert!(face_dimensions("/nonexistent/dir", "COOL").is_none());
    }

    #[test]
    fn luma_of_black_is_dark_white_is_light() {
        assert!(luma_rgb(0, 0, 0) <= LUMA_MAX);
        assert!(luma_rgb(255, 255, 255) > LUMA_MAX);
    }
}
