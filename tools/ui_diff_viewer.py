#!/usr/bin/env python3
"""
UI Frame Visual Diff & Parity Checker

Fetches e-ink PNG frame buffers from one or two endpoints (e.g. PWNGHOST-RS on :8080 and OG Pwnagotchi on :8081)
and computes pixel difference statistics.
"""

import sys
import time
import urllib.request
import io
try:
    from PIL import Image, ImageChops, ImageStat
except ImportError:
    print("Pillow (PIL) is required for ui_diff_viewer.py. Installing via pip...")
    import subprocess
    subprocess.check_call([sys.executable, "-m", "pip", "install", "Pillow"])
    from PIL import Image, ImageChops, ImageStat

def fetch_ui_frame(url):
    req = urllib.request.Request(url, headers={'User-Agent': 'PWNGHOST-DiffViewer/1.0'})
    with urllib.request.urlopen(req, timeout=5) as resp:
        img_bytes = resp.read()
        return Image.open(io.BytesIO(img_bytes)).convert("L")

def compare_frames(img1, img2):
    if img1.size != img2.size:
        print(f"[Diff] Size mismatch: {img1.size} vs {img2.size}")
        img2 = img2.resize(img1.size)

    diff = ImageChops.difference(img1, img2)
    stat = ImageStat.Stat(diff)
    mean_diff = stat.mean[0]
    total_pixels = img1.size[0] * img1.size[1]
    
    # Count pixels that differ by more than threshold (10/255)
    diff_data = list(diff.getdata())
    differing_pixels = sum(1 for p in diff_data if p > 10)
    diff_percent = (differing_pixels / total_pixels) * 100.0

    return {
        "mean_diff": mean_diff,
        "diff_pixels": differing_pixels,
        "total_pixels": total_pixels,
        "diff_percent": diff_percent,
        "diff_image": diff
    }

def main():
    url1 = sys.argv[1] if len(sys.argv) > 1 else "http://127.0.0.1:8080/ui"
    url2 = sys.argv[2] if len(sys.argv) > 2 else None

    print(f"[UI Diff Viewer] Fetching frame from {url1}...")
    try:
        frame1 = fetch_ui_frame(url1)
        print(f"[UI Diff Viewer] Frame 1 loaded successfully: {frame1.size} ({frame1.mode})")
    except Exception as e:
        print(f"[UI Diff Viewer] Error fetching frame 1 from {url1}: {e}")
        return 1

    if url2:
        print(f"[UI Diff Viewer] Fetching comparison frame from {url2}...")
        try:
            frame2 = fetch_ui_frame(url2)
            results = compare_frames(frame1, frame2)
            print(f"[UI Diff Viewer] Comparison Results:")
            print(f"  - Different Pixels: {results['diff_pixels']} / {results['total_pixels']}")
            print(f"  - Discrepancy Percentage: {results['diff_percent']:.2f}%")
            print(f"  - Mean Difference Score: {results['mean_diff']:.4f}")
        except Exception as e:
            print(f"[UI Diff Viewer] Error fetching frame 2 from {url2}: {e}")
            return 1
    else:
        # Single frame verification mode
        non_zero_pixels = sum(1 for p in frame1.getdata() if p < 250)
        print(f"[UI Diff Viewer] Frame content check: {non_zero_pixels} non-white pixels rendered.")

    return 0

if __name__ == '__main__':
    sys.exit(main())
