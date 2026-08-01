//! HID boot-keyboard report encoding + minimal DuckyScript parser.
//!
//! A keyboard report is 8 bytes: `[modifiers, 0x00, key1..key6, ...]`.
//! We emit one key per report (followed by an all-zero release report),
//! which is all BlueDucky-class targets need and keeps the table tiny.
//! Modifiers: 0x02 = Left Shift, 0x08 = Left GUI (Win/Home key — opens
//! the launcher/search on Android, which is how the rickroll URL opens).

/// A single HID key event: (modifier byte, keycode). Keycode 0 = none.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HidKey {
    pub modifier: u8,
    pub keycode: u8,
}

/// ASCII → (modifier, HID usage). Covers everything a URL or message
/// needs; unknown chars yield [`char_to_key`] = None.
fn char_to_key(c: char) -> Option<HidKey> {
    const SHIFT: u8 = 0x02;
    let k = match c {
        'a'..='z' => Some((0, c as u8 - b'a' + 0x04)),
        'A'..='Z' => Some((SHIFT, c as u8 - b'A' + 0x04)),
        '1' => Some((0, 0x1E)),
        '2' => Some((0, 0x1F)),
        '3' => Some((0, 0x20)),
        '4' => Some((0, 0x21)),
        '5' => Some((0, 0x22)),
        '6' => Some((0, 0x23)),
        '7' => Some((0, 0x24)),
        '8' => Some((0, 0x25)),
        '9' => Some((0, 0x26)),
        '0' => Some((0, 0x27)),
        '\n' => Some((0, 0x28)),
        ' ' => Some((0, 0x2C)),
        '-' => Some((0, 0x2D)),
        '=' => Some((0, 0x2E)),
        '[' => Some((0, 0x2F)),
        ']' => Some((0, 0x30)),
        '\\' => Some((0, 0x31)),
        ';' => Some((0, 0x33)),
        '\'' => Some((0, 0x34)),
        '`' => Some((0, 0x35)),
        ',' => Some((0, 0x36)),
        '.' => Some((0, 0x37)),
        '/' => Some((0, 0x38)),
        ':' => Some((SHIFT, 0x33)),
        '"' => Some((SHIFT, 0x34)),
        '<' => Some((SHIFT, 0x36)),
        '>' => Some((SHIFT, 0x37)),
        '?' => Some((SHIFT, 0x38)),
        '~' => Some((SHIFT, 0x35)),
        '!' => Some((SHIFT, 0x1E)),
        '@' => Some((SHIFT, 0x1F)),
        '#' => Some((SHIFT, 0x20)),
        '$' => Some((SHIFT, 0x21)),
        '%' => Some((SHIFT, 0x22)),
        '^' => Some((SHIFT, 0x23)),
        '&' => Some((SHIFT, 0x24)),
        '*' => Some((SHIFT, 0x25)),
        '(' => Some((SHIFT, 0x26)),
        ')' => Some((SHIFT, 0x27)),
        '_' => Some((SHIFT, 0x2D)),
        '+' => Some((SHIFT, 0x2E)),
        '{' => Some((SHIFT, 0x2F)),
        '}' => Some((SHIFT, 0x30)),
        '|' => Some((SHIFT, 0x31)),
        _ => None,
    };
    k.map(|(m, kc)| HidKey {
        modifier: m,
        keycode: kc,
    })
}

/// One keyboard report (8 bytes, boot protocol) for a single keypress
/// WITH its modifier — i.e. the key-down report. The caller follows it
/// with the all-zero release report.
pub fn key_down(key: HidKey) -> [u8; 8] {
    [key.modifier, 0, key.keycode, 0, 0, 0, 0, 0]
}

/// All-zero release report.
pub const RELEASE: [u8; 8] = [0; 8];

/// HIDP transaction header for a DATA/Input-Report transaction (Bluetooth
/// HID Profile v1.1a section 4): upper nibble `0xA` = DATA, lower nibble
/// `0x1` = Input Report. Every payload written to a Bluetooth HID
/// Interrupt L2CAP channel must be framed with this 1-byte header --
/// unlike a USB HID boot report (which the Windows local-test path in
/// `lib.rs::inject_local` sends unframed via `keybd_event`, since that's
/// not going over a Bluetooth transport at all). Without this header, the
/// L2CAP `connect()`/`write()` at the socket layer still succeed with no
/// error (which is why the CLI could report "rickroll delivered" and
/// increment `success_count`), but the target's Bluetooth stack can't
/// parse an unframed payload as a valid HIDP PDU and silently drops it --
/// no keystrokes ever appear on the target. This was the root cause of
/// BlueDucky injection reporting success while doing nothing on real
/// hardware.
pub const HIDP_DATA_INPUT_REPORT: u8 = 0xA1;

/// Wrap a raw boot-keyboard report in its Bluetooth HIDP DATA/Input-Report
/// transaction header, ready to write to the HID Interrupt L2CAP channel.
pub fn hidp_wire_report(report: &[u8]) -> Vec<u8> {
    let mut wire = Vec::with_capacity(report.len() + 1);
    wire.push(HIDP_DATA_INPUT_REPORT);
    wire.extend_from_slice(report);
    wire
}

/// Report pair (down, release) for a single character.
pub fn char_reports(c: char) -> Option<([u8; 8], [u8; 8])> {
    char_to_key(c).map(|k| (key_down(k), RELEASE))
}

/// DuckyScript instructions understood by this subset.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Duck {
    /// Type the following string, char by char.
    String(String),
    /// Press Enter.
    Enter,
    /// Wait `ms` milliseconds.
    Delay(u64),
    /// Press+release the GUI (Win/Home) key — opens launcher/search.
    Gui,
}

/// Parse a DuckyScript payload (one directive per line) into instructions.
/// Case-insensitive directives; `STRING <text>` takes the rest of the line
/// verbatim.
pub fn parse_duckyscript(payload: &str) -> Result<Vec<Duck>, String> {
    let mut out = Vec::new();
    for raw in payload.lines() {
        let line = raw.trim_end_matches('\r');
        if line.trim().is_empty() {
            continue;
        }
        let (cmd, rest) = match line.find(char::is_whitespace) {
            Some(i) => (&line[..i], line[i..].trim_start()),
            None => (line, ""),
        };
        match cmd.to_uppercase().as_str() {
            "STRING" => out.push(Duck::String(rest.to_string())),
            "ENTER" => out.push(Duck::Enter),
            "DELAY" => {
                let ms = rest
                    .trim()
                    .parse::<u64>()
                    .map_err(|_| format!("DELAY needs a number, got: {rest}"))?;
                out.push(Duck::Delay(ms));
            }
            "GUI" => out.push(Duck::Gui),
            other => return Err(format!("unknown DuckyScript directive: {other}")),
        }
    }
    Ok(out)
}

/// One step the transport plays in order: either write an 8-byte HID report,
/// or sleep for `Delay(ms)`. Keeping DELAY inline (rather than dropping it)
/// is what lets a payload like `GUI` / `DELAY 500` / `STRING <url>` / `ENTER`
/// actually work -- the pause after GUI gives the target's launcher/search
/// time to appear before the URL is typed. A previous version discarded every
/// DELAY (`Duck::Delay(_) => {}`) and relied on a single fixed inter-report
/// delay, so the URL was typed before anything was ready to receive it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HidStep {
    Report(Vec<u8>),
    Delay(u64),
}

/// Expand a DuckyScript payload into an ordered step stream (reports + delays).
/// Errors on the first unknown character or directive.
pub fn duckyscript_to_steps(payload: &str) -> Result<Vec<HidStep>, String> {
    let ducks = parse_duckyscript(payload)?;
    let mut steps = Vec::new();
    let push_key = |down: [u8; 8], steps: &mut Vec<HidStep>| {
        steps.push(HidStep::Report(down.to_vec()));
        steps.push(HidStep::Report(RELEASE.to_vec()));
    };
    for d in ducks {
        match d {
            Duck::String(s) => {
                for c in s.chars() {
                    let (down, _release) = char_reports(c)
                        .ok_or_else(|| format!("unsupported character in payload: {c:?}"))?;
                    push_key(down, &mut steps);
                }
            }
            Duck::Enter => push_key(
                key_down(HidKey {
                    modifier: 0,
                    keycode: 0x28,
                }),
                &mut steps,
            ),
            Duck::Gui => push_key(
                key_down(HidKey {
                    modifier: 0x08,
                    keycode: 0,
                }),
                &mut steps,
            ),
            Duck::Delay(ms) => steps.push(HidStep::Delay(ms)),
        }
    }
    Ok(steps)
}

/// Flat list of just the HID reports (no delays). Retained for callers/tests
/// that only care about the report sequence; use [`duckyscript_to_steps`] for
/// the transport so DELAYs are honored.
pub fn duckyscript_to_reports(payload: &str) -> Result<Vec<Vec<u8>>, String> {
    Ok(duckyscript_to_steps(payload)?
        .into_iter()
        .filter_map(|s| match s {
            HidStep::Report(r) => Some(r),
            HidStep::Delay(_) => None,
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_lowercase_letter() {
        let (down, release) = char_reports('a').unwrap();
        assert_eq!(down, [0, 0, 0x04, 0, 0, 0, 0, 0]);
        assert_eq!(release, RELEASE);
    }

    #[test]
    fn test_uppercase_letter_uses_shift() {
        let (down, _) = char_reports('A').unwrap();
        assert_eq!(down[0], 0x02);
        assert_eq!(down[2], 0x04);
    }

    #[test]
    fn test_url_punctuation() {
        // ':' is shift+';', '/' plain, '.' plain
        let (colon, _) = char_reports(':').unwrap();
        assert_eq!(colon, [0x02, 0, 0x33, 0, 0, 0, 0, 0]);
        let (slash, _) = char_reports('/').unwrap();
        assert_eq!(slash, [0, 0, 0x38, 0, 0, 0, 0, 0]);
        let (dot, _) = char_reports('.').unwrap();
        assert_eq!(dot, [0, 0, 0x37, 0, 0, 0, 0, 0]);
        // '?' is shift+'/'
        let (q, _) = char_reports('?').unwrap();
        assert_eq!(q, [0x02, 0, 0x38, 0, 0, 0, 0, 0]);
    }

    #[test]
    fn test_enter_and_space() {
        let (enter, _) = char_reports('\n').unwrap();
        assert_eq!(enter[2], 0x28);
        let (space, _) = char_reports(' ').unwrap();
        assert_eq!(space[2], 0x2C);
    }

    #[test]
    fn test_unknown_char_rejected() {
        assert!(char_reports('ñ').is_none());
        let err = duckyscript_to_reports("STRING ñ").unwrap_err();
        assert!(err.contains("unsupported character"));
    }

    #[test]
    fn test_parse_directives() {
        let ducks = parse_duckyscript("GUI\nDELAY 500\nSTRING hi\nENTER").unwrap();
        assert_eq!(
            ducks,
            vec![
                Duck::Gui,
                Duck::Delay(500),
                Duck::String("hi".into()),
                Duck::Enter
            ]
        );
    }

    #[test]
    fn test_parse_unknown_directive_errors() {
        assert!(parse_duckyscript("CTRL x").is_err());
        assert!(parse_duckyscript("DELAY abc").is_err());
    }

    #[test]
    fn test_hidp_wire_report_prepends_data_input_header() {
        let (down, _release) = char_reports('a').unwrap();
        let wire = hidp_wire_report(&down);
        assert_eq!(wire.len(), 9);
        assert_eq!(wire[0], 0xA1);
        assert_eq!(&wire[1..], &down);

        let wire_release = hidp_wire_report(&RELEASE);
        assert_eq!(wire_release[0], 0xA1);
        assert_eq!(&wire_release[1..], &RELEASE);
    }

    #[test]
    fn test_roundtrip_rickroll() {
        let payload = "GUI\nDELAY 500\nSTRING https://www.youtube.com/watch?v=dQw4w9WgXcQ\nENTER";
        let reports = duckyscript_to_reports(payload).unwrap();
        // GUI down+up (2) + 43 URL chars x2 + ENTER down+up (2) = 90 reports
        assert_eq!(reports.len(), 90);
        assert_eq!(
            reports[0],
            key_down(HidKey {
                modifier: 0x08,
                keycode: 0
            })
        );
        // Last report is the ENTER release
        assert_eq!(reports[89], RELEASE);
        assert_eq!(reports[88][2], 0x28);

        // The step stream keeps the DELAY inline: GUI down+up, then Delay(500),
        // then the URL chars, etc. -- proving the pause survives to the
        // transport (a previous version dropped it).
        let steps = duckyscript_to_steps(payload).unwrap();
        assert_eq!(
            steps[0],
            HidStep::Report(
                key_down(HidKey {
                    modifier: 0x08,
                    keycode: 0
                })
                .to_vec()
            )
        );
        assert_eq!(steps[1], HidStep::Report(RELEASE.to_vec()));
        assert_eq!(steps[2], HidStep::Delay(500));
        // Exactly one delay, and 90 report steps.
        assert_eq!(
            steps
                .iter()
                .filter(|s| matches!(s, HidStep::Delay(_)))
                .count(),
            1
        );
        assert_eq!(
            steps
                .iter()
                .filter(|s| matches!(s, HidStep::Report(_)))
                .count(),
            90
        );
    }
}
