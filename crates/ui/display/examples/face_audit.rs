// Diagnostic: for every mood face variant the device can show (pulled straight
// from pwncore::Mood, the single source of truth), report which glyphs are
// served by the DejaVuSansMono-Bold TTF vs which fall back to the blocky
// Unifont bitmap atlas (the suspected cause of the "weird faces"), and render
// each to a scaled PNG for eyeballing. Run:
//   cargo run -p ui-display --example face_audit
use pwncore::Mood;
use ui_display::layout::{LayoutConfig, LayoutEngine};
use ui_display::ttf::{self, TtfStyle};

const MOODS: &[Mood] = &[
    Mood::LookR,
    Mood::LookL,
    Mood::LookRHappy,
    Mood::LookLHappy,
    Mood::Sleep,
    Mood::Awake,
    Mood::Bored,
    Mood::Intense,
    Mood::Cool,
    Mood::Happy,
    Mood::Excited,
    Mood::Grateful,
    Mood::Motivated,
    Mood::Demotivated,
    Mood::Smart,
    Mood::Lonely,
    Mood::Sad,
    Mood::Angry,
    Mood::Friend,
    Mood::Broken,
    Mood::Upload,
];

const SCALE: u32 = 4;

fn main() {
    let out_dir = std::env::var("OUT").unwrap_or_else(|_| ".".to_string());
    let cfg = LayoutConfig::default();
    let px = cfg.face_size;
    let engine = LayoutEngine::new(cfg);
    let (w, h) = (250u32, 122u32);
    println!("face_size (px) = {px}\n");

    let mut fallback_chars: std::collections::BTreeSet<char> = Default::default();
    let mut idx = 0;
    for mood in MOODS {
        for face in mood.face_variants() {
            let mut ttf_ok = String::new();
            let mut fb_glyphs = String::new();
            for ch in face.chars() {
                if ch == ' ' || ch == '(' || ch == ')' {
                    continue;
                }
                if ttf::rasterize_glyph(TtfStyle::Bold, ch, px).is_some() {
                    ttf_ok.push(ch);
                } else {
                    fb_glyphs.push(ch);
                    fallback_chars.insert(ch);
                }
            }
            let flag = if fb_glyphs.is_empty() { "   " } else { "!! " };
            println!(
                "{flag}{:14} {}   fallback=[{}]",
                format!("{mood:?}"),
                face,
                fb_glyphs
            );

            // Render to PNG.
            let mut buf = vec![0u8; (w as usize * h as usize).div_ceil(8)];
            engine
                .draw_pwnagotchi_frame(
                    &mut buf,
                    w,
                    h,
                    6,
                    20,
                    "00:22:36",
                    "pwnghost",
                    "Looking around ...",
                    face,
                    None,
                    0,
                    0,
                    3,
                    150,
                    "AUTO",
                    None,
                    None,
                )
                .unwrap();
            let (ow, oh) = (w * SCALE, h * SCALE);
            let mut img = vec![255u8; (ow * oh) as usize];
            for y in 0..h {
                for x in 0..w {
                    let i = (y * w + x) as usize;
                    if (buf[i / 8] >> (i % 8)) & 1 != 0 {
                        for dy in 0..SCALE {
                            for dx in 0..SCALE {
                                img[((y * SCALE + dy) * ow + (x * SCALE + dx)) as usize] = 0;
                            }
                        }
                    }
                }
            }
            let path = format!("{out_dir}/face_{idx:02}_{mood:?}.png");
            let file = std::fs::File::create(&path).unwrap();
            let mut enc = png::Encoder::new(std::io::BufWriter::new(file), ow, oh);
            enc.set_color(png::ColorType::Grayscale);
            enc.set_depth(png::BitDepth::Eight);
            enc.write_header().unwrap().write_image_data(&img).unwrap();
            idx += 1;
        }
    }

    // Second pass: render exactly what the DEVICE will show -- Mood::face()
    // now only returns font-clean variants -- for the moods that previously
    // had a broken variant, so we can eyeball the real result.
    for mood in [
        Mood::Cool,
        Mood::Intense,
        Mood::Sad,
        Mood::Demotivated,
        Mood::Lonely,
        Mood::Sleep,
    ] {
        let face = mood.face();
        let mut buf = vec![0u8; (w as usize * h as usize).div_ceil(8)];
        engine
            .draw_pwnagotchi_frame(
                &mut buf,
                w,
                h,
                6,
                20,
                "00:22:36",
                "pwnghost",
                "Looking around ...",
                face,
                None,
                0,
                0,
                3,
                150,
                "AUTO",
                None,
                None,
            )
            .unwrap();
        let (ow, oh) = (w * SCALE, h * SCALE);
        let mut img = vec![255u8; (ow * oh) as usize];
        for y in 0..h {
            for x in 0..w {
                let i = (y * w + x) as usize;
                if (buf[i / 8] >> (i % 8)) & 1 != 0 {
                    for dy in 0..SCALE {
                        for dx in 0..SCALE {
                            img[((y * SCALE + dy) * ow + (x * SCALE + dx)) as usize] = 0;
                        }
                    }
                }
            }
        }
        let path = format!("{out_dir}/pick_{mood:?}.png");
        let file = std::fs::File::create(&path).unwrap();
        let mut enc = png::Encoder::new(std::io::BufWriter::new(file), ow, oh);
        enc.set_color(png::ColorType::Grayscale);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header().unwrap().write_image_data(&img).unwrap();
    }

    println!("\nDistinct glyphs falling back to Unifont bitmap:");
    for c in &fallback_chars {
        println!("  U+{:04X}  {}", *c as u32, c);
    }
    println!("\nWrote {idx} PNGs to {out_dir}");
}
