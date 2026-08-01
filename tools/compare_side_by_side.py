#!/usr/bin/env python3
"""
Side-by-Side Visual Comparison & Parity Suite

Renders e-ink frames from Original Python Pwnagotchi (using PIL + DejaVu TTF)
and PWNGHOST-RS (Rust fontdue + axum /ui), generating a high-resolution
side-by-side visual comparison image with pixel difference heatmaps.
"""

import os
import sys
import time
import io
import json
import urllib.request
import subprocess
from pathlib import Path

try:
    from PIL import Image, ImageDraw, ImageFont, ImageChops, ImageStat
except ImportError:
    import subprocess
    subprocess.check_call([sys.executable, "-m", "pip", "install", "Pillow"])
    from PIL import Image, ImageDraw, ImageFont, ImageChops, ImageStat

WORKSPACE = Path(__file__).resolve().parent.parent
MOCK_BETTERCAP = WORKSPACE / "tools" / "mock_bettercap_full.py"
CONFIG_PATH = WORKSPACE / "tools" / "side_by_side_config.toml"
BINARY_PATH = WORKSPACE / "target" / "debug" / "pwnghost-rs.exe"
FONT_BOLD_PATH = WORKSPACE / "crates" / "ui" / "display" / "assets" / "DejaVuSansMono-Bold.ttf"
FONT_REGULAR_PATH = WORKSPACE / "crates" / "ui" / "display" / "assets" / "DejaVuSansMono.ttf"
ARTIFACTS_DIR = WORKSPACE / "artifacts"

def render_og_python_frame(channel=1, aps=2, uptime="00:01:23", name="pwnagotchi>", phrase="Looking around...", face="( ⚆_⚆)", pwnd="5 (12)", mode="AUTO"):
    """
    Renders an exact 250x122 e-ink frame matching original Python Pwnagotchi
    (pwnagotchi/ui/hw/waveshare2in13_V4.py + pwnagotchi/ui/view.py layout).
    """
    img = Image.new('1', (250, 122), 255) # 1-bit white background
    draw = ImageDraw.Draw(img)

    font_bold_small = ImageFont.truetype(str(FONT_BOLD_PATH), 9)
    font_bold_med = ImageFont.truetype(str(FONT_BOLD_PATH), 10)
    font_reg_med = ImageFont.truetype(str(FONT_REGULAR_PATH), 9)
    font_face = ImageFont.truetype(str(FONT_BOLD_PATH), 35)

    # Line 1 divider (y=14)
    draw.line([(0, 14), (250, 14)], fill=0)

    # Line 2 divider (y=108)
    draw.line([(0, 108), (250, 108)], fill=0)

    # Top header: CH, APS, UP
    draw.text((0, 0), "CH", font=font_bold_small, fill=0)
    draw.text((15, 0), f"{channel:02d}", font=font_reg_med, fill=0)

    draw.text((28, 0), "APS", font=font_bold_small, fill=0)
    draw.text((52, 0), f"{aps}", font=font_reg_med, fill=0)

    draw.text((185, 0), "UP", font=font_bold_small, fill=0)
    draw.text((200, 0), uptime, font=font_reg_med, fill=0)

    # Name & Status
    draw.text((5, 20), name, font=font_bold_med, fill=0)
    draw.text((125, 20), phrase, font=font_reg_med, fill=0)

    # Main Face (0, 40)
    draw.text((0, 40), face, font=font_face, fill=0)

    # Footer: PWND & MODE
    draw.text((0, 109), "PWND ", font=font_bold_small, fill=0)
    draw.text((32, 109), pwnd, font=font_reg_med, fill=0)

    draw.text((225, 109), mode, font=font_bold_med, fill=0)

    return img.convert("L")

def fetch_pwnghost_frame():
    req = urllib.request.Request("http://127.0.0.1:8080/ui", headers={'User-Agent': 'PWNGHOST-SideBySide/1.0'})
    with urllib.request.urlopen(req, timeout=5) as resp:
        return Image.open(io.BytesIO(resp.read())).convert("L")

def create_comparison_panel(og_img, rust_img, title="Pwnagotchi Visual Parity Check"):
    """
    Creates a composite side-by-side panel with 3x scaling, pixel delta heatmap,
    and visual metadata.
    """
    # 3x nearest-neighbor scaling for crisp pixel view
    scale = 3
    og_scaled = og_img.resize((250 * scale, 122 * scale), Image.NEAREST)
    rust_scaled = rust_img.resize((250 * scale, 122 * scale), Image.NEAREST)

    # Compute difference heatmap
    diff = ImageChops.difference(og_img, rust_img)
    diff_scaled = diff.resize((250 * scale, 122 * scale), Image.NEAREST)

    # Create difference heatmap visualization (RGB: red highlights differences)
    heatmap = Image.new("RGB", (250 * scale, 122 * scale), (255, 255, 255))
    h_draw = ImageDraw.Draw(heatmap)
    
    diff_data = list(diff_scaled.getdata())
    rust_data = list(rust_scaled.getdata())
    for y in range(122 * scale):
        for x in range(250 * scale):
            idx = y * (250 * scale) + x
            d_val = diff_data[idx]
            r_val = rust_data[idx]
            if d_val > 10:
                # Differing pixel: Red
                heatmap.putpixel((x, y), (255, 50, 50))
            else:
                # Matching pixel: Grey/Black ink
                val = r_val
                heatmap.putpixel((x, y), (val, val, val))

    # Canvas dimensions
    panel_w = 250 * scale # 750
    panel_h = 122 * scale # 366
    margin = 20
    header_h = 60
    footer_h = 40

    canvas_w = panel_w * 3 + margin * 4 # 750 * 3 + 80 = 2330
    canvas_h = header_h + panel_h + footer_h # 60 + 366 + 40 = 466

    canvas = Image.new("RGB", (canvas_w, canvas_h), (245, 247, 250))
    c_draw = ImageDraw.Draw(canvas)

    # Header font
    try:
        font_title = ImageFont.truetype("arial.ttf", 24)
        font_label = ImageFont.truetype("arial.ttf", 18)
        font_sub = ImageFont.truetype("arial.ttf", 14)
    except Exception:
        font_title = font_label = font_sub = ImageFont.load_default()

    # Title
    c_draw.text((margin, 15), f"PWNGHOST-RS Visual Parity Comparison: {title}", fill=(20, 30, 45), font=font_title)

    # Column 1: Original Python Pwnagotchi
    c1_x = margin
    c1_y = header_h
    c_draw.rectangle([c1_x - 2, c1_y - 2, c1_x + panel_w + 2, c1_y + panel_h + 2], outline=(200, 205, 215), width=2)
    canvas.paste(og_scaled.convert("RGB"), (c1_x, c1_y))
    c_draw.text((c1_x, 10), "OG Pwnagotchi (Python / PIL FreeType)", fill=(40, 60, 100), font=font_label)

    # Column 2: PWNGHOST-RS
    c2_x = margin * 2 + panel_w
    c2_y = header_h
    c_draw.rectangle([c2_x - 2, c2_y - 2, c2_x + panel_w + 2, c2_y + panel_h + 2], outline=(200, 205, 215), width=2)
    canvas.paste(rust_scaled.convert("RGB"), (c2_x, c2_y))
    c_draw.text((c2_x, 10), "PWNGHOST-RS (Rust / fontdue)", fill=(40, 120, 60), font=font_label)

    # Column 3: Pixel Difference Heatmap
    c3_x = margin * 3 + panel_w * 2
    c3_y = header_h
    c_draw.rectangle([c3_x - 2, c3_y - 2, c3_x + panel_w + 2, c3_y + panel_h + 2], outline=(200, 205, 215), width=2)
    canvas.paste(heatmap, (c3_x, c3_y))
    c_draw.text((c3_x, 10), "Pixel Delta Heatmap (Red = Diff)", fill=(180, 40, 40), font=font_label)

    # Calculate statistics
    total_pix = 250 * 122
    diff_pix = sum(1 for p in diff.getdata() if p > 10)
    match_pct = 100.0 - (diff_pix / total_pix * 100.0)

    # Footer metadata
    footer_text = f"Resolution: 250x122 Monochrome | Pixel Match Score: {match_pct:.2f}% | Differing Pixels: {diff_pix} / {total_pix}"
    c_draw.text((margin, canvas_h - 30), footer_text, fill=(80, 90, 105), font=font_sub)

    return canvas

def main():
    print("=" * 80)
    print("      PWNGHOST-RS VISUAL SIDE-BY-SIDE PARITY COMPARISON ENGINE")
    print("=" * 80)

    ARTIFACTS_DIR.mkdir(parents=True, exist_ok=True)

    # 1. Create config for rust daemon
    content = """
[main]
name = "pwnghost>"
lang = "en"
iface = "wlan0mon"
whitelist = []

[personality]
deauth = true
associate = true

[ui.display]
enabled = true
display_type = "dummy"
rotation = 0

[ui.web]
enabled = true
address = "127.0.0.1"
port = 8080

[bettercap]
hostname = "127.0.0.1"
port = 8081
"""
    with open(CONFIG_PATH, "w") as f:
        f.write(content)

    # 2. Launch Mock Bettercap
    print("[1/4] Launching Mock Bettercap...")
    mock_proc = subprocess.Popen([sys.executable, str(MOCK_BETTERCAP), "--port", "8081"])
    time.sleep(1)

    # 3. Launch PWNGHOST-RS
    print("[2/4] Starting PWNGHOST-RS daemon...")
    agent_proc = subprocess.Popen([str(BINARY_PATH), "--config", str(CONFIG_PATH)], cwd=WORKSPACE)
    time.sleep(3)

    try:
        print("[3/4] Rendering OG Python Pwnagotchi frame...")
        og_frame = render_og_python_frame(
            channel=1,
            aps=2,
            uptime="00:01:23",
            name="pwnagotchi>",
            phrase="Looking around...",
            face="( ⚆_⚆)",
            pwnd="5 (12)",
            mode="AUTO"
        )

        print("[4/4] Fetching PWNGHOST-RS live frame (/ui)...")
        rust_frame = fetch_pwnghost_frame()

        print("[Processing] Generating 3x Side-by-Side Visual Comparison Composite...")
        composite = create_comparison_panel(og_frame, rust_frame, title="Recon / Idle State ( ( ⚆_⚆) )")

        out_path1 = ARTIFACTS_DIR / "side_by_side_comparison.png"
        out_path2 = WORKSPACE / "tools" / "rebase-jayofelony" / "side_by_side_comparison.png"
        
        composite.save(out_path1)
        composite.save(out_path2)

        print(f"\n[SUCCESS] Side-by-Side Comparison Image Saved:")
        print(f"  - {out_path1}")
        print(f"  - {out_path2}")
        print("=" * 80)

    finally:
        agent_proc.terminate()
        mock_proc.terminate()
        try:
            agent_proc.wait(timeout=2)
            mock_proc.wait(timeout=2)
        except Exception:
            pass

if __name__ == '__main__':
    main()
