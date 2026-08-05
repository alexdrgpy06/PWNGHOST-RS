---
name: pwnghost-rs
version: 1.0.0
trigger: /pwnghost-rs
---

# /pwnghost-rs — Slash Goal

**Canonical repo:** `I:\PWNGHOST-RS`  
**Current status:** `cargo test --workspace` green (365+ tests passing across workspace). `cargo clippy --workspace --all-targets` status: 0 warnings, 0 errors.  
**Architecture:** `main.rs` modularized into `sysinfo`, `internet`, and `display_runner` modules.  
**Top priority:** Full revamp completed; parity matrix and documentation updated.

---

## Verified facts

- bettercap is the live capture backend (`crates/bettercap`): REST + WS.
- Agent tick is real: real AP/peer observation, mood cascade fixed, actions issue real commands.
- Face rendering: fontdue + DejaVuSansMono-Bold 35pt, 21 classic kaomoji.
- Images: bullseye32 default, bullseye64 supported for Pi Zero 2W.
- SD-card hardening: `panic=unwind`, atomic config writes, display timeout.

---

## Next execution order

1. Workstream C: plugins gating + plugins page UI.
2. Workstream C: wpa-sec potfile view + dedup + upload fix.
3. Workstream C: structured config forms.
4. Workstream D: minimal host API/hooks only if C4 needs it.
5. PiSugar button after short/long-press binding decision.

---

## Slashes

- `/pwnghost-rs` → this goal.
- `/pwnghost-verify` → runs `cargo test --workspace --lib` in `I:\PWNGHOST-RS`.
- `/pwnghost-status` → `git -C I:\PWNGHOST-RS status --short --branch`.
