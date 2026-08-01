// Standalone preview: render the real faces the device shows (idle gaze pair +
// a couple of mood faces) via the real layout engine to scaled PNGs, so we can
// eyeball the face + text before flashing.
use ui_display::layout::{LayoutConfig, LayoutEngine};

const SCALE: u32 = 5;

fn main() {
    let (w, h) = (250u32, 122u32);
    let mut buf = vec![0u8; (w as usize * h as usize).div_ceil(8)];
    let engine = LayoutEngine::new(LayoutConfig::default());
    // The exact faces from pwncore::Mood the device animates/shows.
    let frames = [
        ("( \u{2686}_\u{2686})", "Looking around ...", "gaze_r.png"), // LookR
        ("(\u{2609}_\u{2609} )", "Looking around ...", "gaze_l.png"), // LookL
        (
            "(\u{25d5}\u{203f}\u{203f}\u{25d5})",
            "This is working!",
            "happy.png",
        ), // Awake/happy
        (
            "(\u{00b0}\u{25c3}\u{25c3}\u{00b0})",
            "Deauthenticating Net...",
            "intense.png",
        ), // Intense
        ("(\u{2310}\u{25a0}_\u{25a0})", "Associating...", "cool.png"), // Cool (glasses)
        ("(\u{628}__\u{628})", "Where's everybody?", "lonely.png"),   // Lonely (arabic beh)
    ];
    for (face, status, name) in frames {
        for b in buf.iter_mut() {
            *b = 0;
        }
        engine
            .draw_pwnagotchi_frame(
                &mut buf, w, h, 6, 20, "00:22:36", "pwnghost", status, face, None, 0, 0, 3, 150,
                "AUTO", None, None,
            )
            .unwrap();
        let (ow, oh) = (w * SCALE, h * SCALE);
        let mut img = vec![255u8; (ow * oh) as usize];
        for y in 0..h {
            for x in 0..w {
                let idx = (y * w + x) as usize;
                if (buf[idx / 8] >> (idx % 8)) & 1 != 0 {
                    for dy in 0..SCALE {
                        for dx in 0..SCALE {
                            img[((y * SCALE + dy) * ow + (x * SCALE + dx)) as usize] = 0;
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
        println!("wrote {}", path);
    }
}
