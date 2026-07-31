#!/usr/bin/env python3
"""Which face-set glyphs are missing from the pre-rasterized display atlas?

Compares the characters used by pwncore's Mood::face_variants table against the
characters present in ui-display's kaomoji_font_data.rs atlas. A character in
the faces but not the atlas (and not covered by the DejaVu TTF, which lacks all
these symbols) is what renders garbled on the panel.
"""
import re
import pathlib

ROOT = pathlib.Path(__file__).resolve().parents[3]

lib = (ROOT / "crates/pwncore/src/lib.rs").read_text(encoding="utf-8")
faces = re.findall(r'"(\([^"]*\))"', lib)
face_chars = set()
for f in faces:
    face_chars.update(f)

atlas = (ROOT / "crates/ui/display/src/kaomoji_font_data.rs").read_text(encoding="utf-8")
atlas_chars = set()
# entries look like:  '\u{25A0}',   or   'A',
for m in re.finditer(r"'\\u\{([0-9a-fA-F]+)\}'", atlas):
    atlas_chars.add(chr(int(m.group(1), 16)))
for m in re.finditer(r"'(.)'", atlas):
    atlas_chars.add(m.group(1))

structural = set("() _")
missing = sorted(c for c in face_chars if c not in atlas_chars and c not in structural)

print(f"distinct face chars wanted : {len(face_chars)}")
print(f"atlas glyphs present       : {len(atlas_chars)}")
print(f"missing from atlas         : {len(missing)}\n")
for c in missing:
    print(f"  U+{ord(c):04X}  {c!r}")

print("\nfaces that contain a missing glyph (these render wrong):")
for f in sorted(set(faces)):
    bad = [c for c in f if c in missing]
    if bad:
        print(f"  {f}   missing: {' '.join(bad)}")
