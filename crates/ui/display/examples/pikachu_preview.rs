// Preview the pwnachu (Pikachu) image-face theme through the real layout
// engine, exactly as the device draws it with `ui.faces.png = true`. Renders a
// few moods to scaled PNGs so we can eyeball the PNG face path before flashing.
//   OUT=/tmp/pk IMG_DIR=tools/rebase-jayofelony/overlay/etc/pwnghost/custom-faces \
//   cargo run -p ui-display --example pikachu_preview
use pwncore::Mood;
use ui_display::layout::{LayoutConfig, LayoutEngine};

const SCALE: u32 = 4;

fn main() {
    let out_dir = std::env::var("OUT").unwrap_or_else(|_| ".".to_string());
    let img_dir = std::env::var("IMG_DIR").unwrap_or_else(|_| {
        "tools/rebase-jayofelony/overlay/etc/pwnghost/custom-faces".to_string()
    });
    let engine = LayoutEngine::new(LayoutConfig {
        face_png: true,
        face_image_dir: img_dir.clone(),
        ..LayoutConfig::default()
    });
    let (w, h) = (250u32, 122u32);
    println!("image dir = {img_dir}");

    for mood in [
        Mood::LookR,
        Mood::Cool,
        Mood::Happy,
        Mood::Excited,
        Mood::Sad,
        Mood::Angry,
        Mood::Sleep,
        Mood::Intense,
    ] {
        let name = mood.face_image_name();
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
                "(text fallback)",
                Some(name),
                0,
                0,
                3,
                720,
                "AUTO",
                None,
                Some("CPU 0.42  MEM 34%  TMP 47C"),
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
        let path = format!("{out_dir}/pk_{mood:?}.png");
        let file = std::fs::File::create(&path).unwrap();
        let mut enc = png::Encoder::new(std::io::BufWriter::new(file), ow, oh);
        enc.set_color(png::ColorType::Grayscale);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header().unwrap().write_image_data(&img).unwrap();
        println!("wrote pk_{mood:?}.png ({name})");
    }
}
