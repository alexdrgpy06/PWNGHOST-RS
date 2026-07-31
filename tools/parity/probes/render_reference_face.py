#!/usr/bin/env python3
"""Render pwnagotchi faces through REAL PIL (ImageFont.truetype + ImageDraw.text),
using the exact same bundled DejaVuSansMono-Bold.ttf our Rust code embeds, at the
exact same layout position/size real pwnagotchi's view.py uses:

    self._layout['face'] = (0, 40)          # waveshare2in13_V4.py
    fonts.setup(10, 9, 10, 35, 25, 9)       # huge=35
    drawer.text(self.xy, text, font=self.font, fill=self.color)  # components.py Text.draw

This is ground truth for what real pwnagotchi actually draws -- not a qemu
emulation of the whole agent, just the identical rendering primitive real
pwnagotchi's own Text widget calls, on the identical font file.
"""
import pathlib
from PIL import Image, ImageDraw, ImageFont

ROOT = pathlib.Path(__file__).resolve().parents[3]
FONT = ROOT / "crates/ui/display/assets/DejaVuSansMono-Bold.ttf"
OUT = pathlib.Path(r"I:\tmp")

WIDTH, HEIGHT = 250, 122
FACE_XY = (0, 40)
HUGE = 35

FACES = {
    "cool": "(\u2310\u25a0_\u25a0)",
    "intense": "(\u00b0\u25c3\u25c3\u00b0)",
    "lonely": "(\u0628__\u0628)",
    "happy": "(\u2022\u203f\u203f\u2022)",
}

font = ImageFont.truetype(str(FONT), HUGE)
for name, text in FACES.items():
    img = Image.new("1", (WIDTH, HEIGHT), 1)  # 1-bit, white background
    draw = ImageDraw.Draw(img)
    draw.text(FACE_XY, text, font=font, fill=0)
    out_path = OUT / f"ref_{name}.png"
    img.convert("L").save(out_path)
    print(f"wrote {out_path}")
