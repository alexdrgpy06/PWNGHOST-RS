// Standalone preview: render a realistic frame via the real layout engine to a
// PNG (scaled up) so we can eyeball text legibility + the face before flashing.
use ui_display::layout::{LayoutConfig, LayoutEngine};

const SCALE: u32 = 5;

fn main() {
    let (w, h) = (250u32, 122u32);
    let mut buf = vec![0u8; (w as usize * h as usize).div_ceil(8)];
    let engine = LayoutEngine::new(LayoutConfig::default());
    // Representative real-device content (matches the hardware photos).
    let frames = [
        ("( ⚆_⚆)", "Deauthenticating MuggleNet...", "look.png"),
        ("(⌐■_■)", "This is working!", "cool.png"),
    ];
    for (face, status, name) in frames {
        for b in buf.iter_mut() {
            *b = 0;
        }
        engine
            .draw_pwnagotchi_frame(
                &mut buf, w, h, 6, 20, "00:22:36", "pwnghost", status, face, 0, 0, 3, 150, "AUTO",
                None,
            )
            .unwrap();
        // Expand 1bpp buf -> SCALEx grayscale PNG (bit=1 => black ink).
        let (ow, oh) = (w * SCALE, h * SCALE);
        let mut img = vec![255u8; (ow * oh) as usize];
        for y in 0..h {
            for x in 0..w {
                let idx = (y * w + x) as usize;
                if (buf[idx / 8] >> (idx % 8)) & 1 != 0 {
                    for dy in 0..SCALE {
                        for dx in 0..SCALE {
                            let ox = x * SCALE + dx;
                            let oy = y * SCALE + dy;
                            img[(oy * ow + ox) as usize] = 0;
                        }
                    }
                }
            }
        }
        let path = format!("/tmp/{}", name);
        let file = std::fs::File::create(&path).unwrap();
        let mut enc = png::Encoder::new(std::io::BufWriter::new(file), ow, oh);
        enc.set_color(png::ColorType::Grayscale);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header().unwrap().write_image_data(&img).unwrap();
        println!("wrote {} ({}x{})", path, ow, oh);
    }
}
