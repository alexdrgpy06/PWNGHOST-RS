#!/usr/bin/env python3
"""Diff EVERY face string, name-by-name, between jayofelony/pwnagotchi's real
source (pwnagotchi/pwnagotchi/ui/faces.py, vendored checkout) and pwncore's
Mood::face_variants table -- programmatic, so it can't misread a screenshot.
"""
import pathlib
import re

ROOT = pathlib.Path(__file__).resolve().parents[3]

# 1. Parse real pwnagotchi's faces.py (NAME = 'value')
faces_py = (ROOT / "pwnagotchi/pwnagotchi/ui/faces.py").read_text(encoding="utf-8")
real = {}
for line in faces_py.splitlines():
    # ANGRY uses double quotes in the real source (its value contains an
    # apostrophe: "(-_-')") -- a single-quote-only pattern silently skips it.
    m = re.match(r"^([A-Z][A-Z0-9_]*)\s*=\s*'(.*)'\s*$", line) or \
        re.match(r'^([A-Z][A-Z0-9_]*)\s*=\s*"(.*)"\s*$', line)
    if m:
        real[m.group(1)] = m.group(2)

# 2. Parse pwncore's face_variants table ONLY -- lib.rs has other functions
# with the same `Mood::X => &[...]` shape (voice-line phrase tables), so
# scope strictly to the face_variants function body or those get conflated.
lib_rs = (ROOT / "crates/pwncore/src/lib.rs").read_text(encoding="utf-8")
fn_start = lib_rs.index("pub fn face_variants")
# End of this function: the next top-level `pub fn` after it, at the same
# (4-space, "    pub fn") indent as face_variants itself.
fn_end = lib_rs.index("\n    pub fn ", fn_start + 1)
face_variants_body = lib_rs[fn_start:fn_end]

ours = {}
for m in re.finditer(r"Mood::(\w+)\s*=>\s*&\[([^\]]*)\]", face_variants_body):
    name, body = m.group(1), m.group(2)
    variants = re.findall(r'"([^"]*)"', body)
    ours[name] = variants

# 3. Map real pwnagotchi names -> our Mood variant names (some 1:many, e.g.
#    LOOK_R/LOOK_R_HAPPY are separate consts upstream but folded differently
#    here; SLEEP/SLEEP2 are both upstream SLEEP-family faces).
name_map = {
    "LOOK_R": "LookR", "LOOK_L": "LookL",
    "LOOK_R_HAPPY": "LookRHappy", "LOOK_L_HAPPY": "LookLHappy",
    "SLEEP": "Sleep", "SLEEP2": "Sleep",
    "AWAKE": "Awake", "BORED": "Bored", "INTENSE": "Intense", "COOL": "Cool",
    "HAPPY": "Happy", "GRATEFUL": "Grateful", "EXCITED": "Excited",
    "MOTIVATED": "Motivated", "DEMOTIVATED": "Demotivated", "SMART": "Smart",
    "LONELY": "Lonely", "SAD": "Sad", "ANGRY": "Angry", "FRIEND": "Friend",
    "BROKEN": "Broken", "UPLOAD": "Upload", "UPLOAD1": "Upload", "UPLOAD2": "Upload",
    "DEBUG": None,  # not in pwncore at all -- check separately
}

print(f"{'upstream NAME':<16} {'upstream value':<14} in ours? mood")
print("-" * 70)
mismatches = []
for real_name, real_val in real.items():
    if real_name in ("PNG", "POSITION_X", "POSITION_Y"):
        continue
    mood = name_map.get(real_name, "???")
    if mood is None:
        status = "NO Mood::Debug in pwncore at all"
        mismatches.append((real_name, real_val, status))
    elif mood == "???":
        status = f"unmapped name {real_name!r}"
        mismatches.append((real_name, real_val, status))
    else:
        our_variants = ours.get(mood, [])
        if real_val in our_variants:
            status = "OK (exact match present)"
        else:
            status = f"MISMATCH -- ours has {our_variants!r}"
            mismatches.append((real_name, real_val, status))
    print(f"{real_name:<16} {real_val:<14} {str(mood):<10} {status}")

print()
print(f"=== {len(mismatches)} mismatches / gaps out of {len(real)-3} upstream faces ===")
for name, val, status in mismatches:
    print(f"  {name} = {val!r}: {status}")
