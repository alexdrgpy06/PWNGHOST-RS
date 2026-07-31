# Hardware test plan — 2026-07-31 build

I can build, verify, and boot-partition-audit these images from here, but I
can't physically insert an SD card or plug in the device — that half needs
you. This is what to run and, specifically, what evidence to bring back so I
can confirm or refute each fix without guessing from a photo.

## What's in this build

1. **Boot-hang fix** (already confirmed working over the last two rounds —
   this is a re-confirmation, not a new risk).
2. **bt-agent fix** (`bluetoothctl power on` before `discoverable on`) —
   confirmed logically correct, partially confirmed in a log (process actually
   launched), never seen fully `active (running)`.
3. **Real V4 e-ink driver + `ui.invert`** — confirmed on hardware already
   (dark background, no ghosting, `display: init()` timing matches the new
   driver's two-full-refresh init sequence).
4. **Face-mood fix** — deauth/associate now set `current_mood`
   (Intense/Cool), not just the voice line. **Not yet seen on real hardware.**
   This is the one genuinely new behavior to watch for.
5. Widened `bootlog.sh` (brcmfmac/nexmon/SDIO capture) — already proven useful
   (caught the `-110` timeout question, reg-domain confirmation).

## What to watch for, live

- **During a deauth**: does the face visibly change to the INTENSE look
  `(°▃▃°)` (or `(°ロ°)`) while it's happening, not just the phrase text?
- **During an associate**: does the face show the COOL/glasses look
  `(⌐■_■)`? (Reminder: I confirmed this specific glyph combination is faithful
  to real pwnagotchi's own rendering — it's *supposed* to look blocky at this
  size, that's not a bug.)
- **bt-agent**: if you have shell access, `systemctl status bt-agent` and
  `bluetoothctl show` — is `Powered: yes`?
- **Long-session channel behavior**: leave it running past the ~8-10 minute
  mark where the `-110` timeout flood appeared before. Does it recur? The
  widened bootlog now captures the failure count + first/last timestamp
  automatically, so this doesn't need a photo — just pull the card after.

## After the session: what to pull off the card

Same evidence channel as before — pull the SD card, read from Windows:

- `bootstage.txt` — confirms clean boot, no hang.
- `bootlog.txt` — now includes (search for these headers):
  - `channel-set failure count` — if nonzero, the `first and last channel-set
    failure` lines pin exactly when it started.
  - `bt-agent (NoInputNoOutput pairing agent)` section — `Active:` state and
    `Powered:` line.
  - `regulatory domain` — should read `country US: DFS-FCC` (already
    confirmed correct last round).

## Known-open items this test won't resolve

- The `-110` channel-set timeout's root cause (SDIO firmware wedge vs.
  something else) — this session's job is just to capture *whether and when*
  it recurs, not fix it yet.
- Parity harness Phase 0 (pwnagotchi headless under qemu) — independent of
  this hardware test, tracked separately in `tools/parity/sim/spike_notes.md`.
