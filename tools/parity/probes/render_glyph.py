#!/usr/bin/env python3
"""Render a kaomoji atlas glyph as ASCII art from its actual packed bytes, so
a rendering bug can be diagnosed by eye instead of by reasoning about codepoints.
"""
import re
import sys
import pathlib

ROOT = pathlib.Path(__file__).resolve().parents[3]
atlas = (ROOT / "crates/ui/display/src/kaomoji_font_data.rs").read_text(encoding="utf-8")


def render(cp: int, name: str) -> None:
    # The generated file emits lowercase hex escapes (e.g. '\u{25a0}'), so
    # search case-insensitively rather than assuming a casing.
    needle_lower = "'\\u{{{:04x}}}'".format(cp)
    needle_upper = "'\\u{{{:04X}}}'".format(cp)
    idx = atlas.find(needle_lower)
    if idx == -1:
        idx = atlas.find(needle_upper)
    if idx == -1:
        print(f"U+{cp:04X} ({name}): NOT FOUND (tried {needle_lower!r} and {needle_upper!r})")
        return
    # Grab the bracketed byte list that follows this char literal.
    start = atlas.find("[", idx)
    end = atlas.find("]", start)
    chunk = atlas[start:end]
    vals = [int(x, 16) for x in re.findall(r"0x[0-9a-fA-F]+", chunk)]
    print(f"=== U+{cp:04X} {name} -- {len(vals)} bytes ===")
    for row in range(16):
        b0, b1 = vals[row * 2], vals[row * 2 + 1]
        bits = f"{b0:08b}{b1:08b}"
        print("".join("#" if c == "1" else "." for c in bits))
    print()


if __name__ == "__main__":
    targets = [
        (0x2310, "REVERSED NOT SIGN (glasses bridge, ⌐)"),
        (0x25A0, "BLACK SQUARE (glasses lens, ■)"),
        (0x2500, "BOX DRAWINGS LIGHT HORIZONTAL (— dash, seen in photos)"),
    ]
    for cp, name in targets:
        render(cp, name)
