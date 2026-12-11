//! Strips application mouse-capture requests from a PTY output stream.
//!
//! A program turns mouse reporting on with a DECSET sequence — `CSI ? 1000 h`
//! and friends (1002 drag, 1003 any-event, 1005/1006/1015/1016 extended
//! coordinates). From then on VTE forwards every mouse event to the program:
//! a drag no longer selects, right-click goes to the program, the wheel
//! scrolls the program's view. That is what tmux and clickable TUIs want, but
//! a harness whose own selection cannot reach the local clipboard (an agent
//! running over SSH on another host, for one) leaves the user with no working
//! way to copy at all.
//!
//! [`MouseCaptureFilter`] removes the *enable* half of those sequences from
//! the stream before VTE parses it, so the program is never told `no` — it
//! simply never receives a mouse event and the terminal keeps every one of
//! them: drag selects, right-click opens the menu, the wheel scrolls the
//! scrollback. Reset sequences (`… l`) pass through unchanged, because
//! resetting a mode that was never enabled is a no-op. A lone `ESC` at the
//! end of a chunk is held until the next one arrives — accepted, it is one
//! invisible byte and the next chunk almost always completes the sequence.
//! Opt-in via
//! `TerminalSettings::disable_app_mouse_capture`; [`set_enabled`] mirrors the
//! setting the same way [`super::osc52::set_enabled`] mirrors OSC 52's.
//!
//! Like the OSC 52 filter, one instance owns one PTY's cross-chunk state: a
//! sequence split across output chunks must still be recognised. A sequence
//! that has not reached its final byte by the end of the input is held back —
//! the same thing VTE does internally — and a `CSI` whose parameter string
//! grows past [`MAX_CSI_BYTES`] is passed through malformed rather than
//! dropped, so a hand-crafted stream can only ever lose its mouse capture,
//! never its text.

use std::cell::Cell;

thread_local! {
    /// Whether mouse-capture requests are stripped. Mirrors
    /// `TerminalSettings::disable_app_mouse_capture`; read once per chunk,
    /// so a Preferences change applies to the streams that are already
    /// running (an application that has already captured keeps its capture
    /// until it resets the mode or prints it again).
    static ENABLED: Cell<bool> = const { Cell::new(false) };
}

/// Records whether mouse-capture requests are stripped.
pub fn set_enabled(enabled: bool) {
    ENABLED.with(|flag| flag.set(enabled));
}

/// Whether mouse-capture requests are stripped.
///
/// `link_open` reads it too: with the terminal keeping the mouse, a plain
/// click on link text opens the link — Ctrl+click is a capture-era habit,
/// and in a session whose mouse was taken away from its program the user
/// clicks links the ordinary way.
pub(crate) fn enabled() -> bool {
    ENABLED.with(Cell::get)
}

/// The DECSET modes that enable or parameterise mouse reporting.
///
/// 9 is X10 mouse reporting and 1001 highlight tracking — old, but a program
/// that speaks them still captures the mouse. 1007 is alternate scroll: on
/// the alternate screen the wheel sends arrow keys instead of scrolling —
/// VTE then tells the user so in its own on-screen note. They are mouse
/// behaviours like the rest, and they go too.
const MOUSE_MODES: &[u32] = &[9, 1000, 1001, 1002, 1003, 1005, 1006, 1007, 1015, 1016];

/// Longest a `CSI` may grow before it is given up on and passed through.
///
/// A real DECSET is a handful of bytes; 128 leaves room for long parameter
/// lists of unrelated modes while bounding the hold-back buffer.
const MAX_CSI_BYTES: usize = 128;

/// Removes mouse-capture `DECSET` sequences from one PTY output stream.
#[derive(Default)]
pub struct MouseCaptureFilter {
    /// `PassThrough` while the stream is outside an escape sequence,
    /// `AfterEsc` once a lone `ESC` was seen (the next byte decides: `[`
    /// starts a `CSI`, anything else is a different escape sequence),
    /// `InCsi` while a `CSI` is being collected in `pending`.
    state: Scan,
    /// The bytes of a not-yet-terminated sequence, `ESC [ …` or a lone `ESC`.
    pending: Vec<u8>,
}

#[derive(Default, PartialEq)]
enum Scan {
    #[default]
    PassThrough,
    AfterEsc,
    InCsi,
}

impl MouseCaptureFilter {
    /// Filters one output chunk. Returns the bytes to feed on with: mouse
    /// mode `DECSET`s removed, everything else byte-for-byte. Sequences are
    /// never split: a `CSI` held across a chunk boundary is emitted whole
    /// when its final byte arrives in a later one.
    pub fn push(&mut self, chunk: &[u8]) -> Vec<u8> {
        if !enabled() {
            // The switch flipped off while a sequence sat half-collected: its
            // held bytes are text VTE must still see, so they go out ahead of
            // the chunk — only then does the filter stop filtering.
            let mut out = std::mem::take(&mut self.pending);
            out.extend_from_slice(chunk);
            self.state = Scan::PassThrough;
            return out;
        }

        let mut out = Vec::with_capacity(chunk.len());
        for &byte in chunk {
            match self.state {
                Scan::PassThrough => {
                    if byte == 0x1b {
                        self.pending.push(byte);
                        self.state = Scan::AfterEsc;
                    } else {
                        out.push(byte);
                    }
                }
                Scan::AfterEsc => {
                    if byte == b'[' {
                        self.pending.push(byte);
                        self.state = Scan::InCsi;
                    } else if byte == 0x1b {
                        // `ESC ESC`: the first one ends there and the second
                        // starts a sequence of its own, as VTE reads it.
                        // Passing both on would let `ESC ESC [ ? 1000 h`
                        // slip the `CSI` past the filter.
                        out.extend_from_slice(&self.pending);
                        self.pending.clear();
                        self.pending.push(byte);
                    } else {
                        // A different escape sequence (charset, OSC, DCS…):
                        // none of them carry a DECSET, pass both bytes on.
                        out.extend_from_slice(&self.pending);
                        self.pending.clear();
                        out.push(byte);
                        self.state = Scan::PassThrough;
                    }
                }
                Scan::InCsi => {
                    if byte == 0x1b {
                        // Malformed: a new escape starts inside a `CSI`. The
                        // collected bytes are text VTE would have handled, so
                        // they pass through, and the new sequence starts over.
                        let collected = std::mem::take(&mut self.pending);
                        out.extend_from_slice(&collected);
                        self.pending.push(byte);
                        self.state = Scan::AfterEsc;
                    } else if byte < 0x20 {
                        // A C0 control inside a `CSI` (`\n`, `\r`, …): VTE
                        // executes it at once. Pass it through now instead of
                        // holding it behind a sequence that may never end, so
                        // output keeps its order.
                        out.push(byte);
                    } else {
                        self.pending.push(byte);
                        if (0x40..=0x7e).contains(&byte) {
                            // The final byte: the sequence is complete.
                            let sequence = std::mem::take(&mut self.pending);
                            out.extend_from_slice(&Self::filtered(&sequence));
                            self.state = Scan::PassThrough;
                        } else if self.pending.len() > MAX_CSI_BYTES {
                            // No final byte in sight: pass it through
                            // malformed rather than swallow text.
                            out.extend_from_slice(&std::mem::take(&mut self.pending));
                            self.state = Scan::PassThrough;
                        }
                    }
                }
            }
        }
        out
    }

    /// Decides what survives of one complete `CSI` sequence.
    ///
    /// A `DECSET` (`CSI ? Pm h`) whose parameter list is made only of mouse
    /// modes is dropped entirely; one that mixes mouse modes with unrelated
    /// ones keeps the unrelated ones. Every other `CSI` — including a
    /// `DECRST` (`… l`): resetting a mode the filter let through, or that the
    /// program enabled before the switch was turned on, must still land —
    /// passes through unchanged.
    fn filtered(sequence: &[u8]) -> Vec<u8> {
        debug_assert!(
            !sequence.is_empty()
                && sequence
                    .last()
                    .is_some_and(|last| (0x40..=0x7e).contains(last)),
        );
        let Some(&final_byte) = sequence.last() else {
            return Vec::new();
        };
        if final_byte != b'h' {
            return sequence.to_vec();
        }
        // `ESC [ ? …` — without the `?` it is a generic CSI, not a DECSET.
        if sequence.len() < 4 || sequence[2] != b'?' {
            return sequence.to_vec();
        }
        let params = std::str::from_utf8(&sequence[3..sequence.len() - 1]).unwrap_or("");
        let mut kept: Vec<String> = Vec::new();
        for param in params.split(';') {
            let is_mouse = param
                .parse::<u32>()
                .is_ok_and(|mode| MOUSE_MODES.contains(&mode));
            if !is_mouse {
                kept.push(param.to_string());
            }
        }
        if kept.is_empty() {
            return Vec::new();
        }
        let mut out = Vec::with_capacity(kept.join(";").len() + 4);
        out.extend_from_slice(b"\x1b[?");
        out.extend_from_slice(kept.join(";").as_bytes());
        out.push(final_byte);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::{MouseCaptureFilter, set_enabled};

    /// A fresh filter must not carry state between `push` calls beyond the
    /// documented cross-chunk sequence hold, so every test starts from one.
    fn filter() -> MouseCaptureFilter {
        MouseCaptureFilter::default()
    }

    #[test]
    fn passthrough_when_disabled() {
        set_enabled(false);
        let mut f = filter();
        assert_eq!(
            f.push(b"\x1b[?1000h plain text \x1b[?1002;1006h"),
            b"\x1b[?1000h plain text \x1b[?1002;1006h".to_vec()
        );
        // Re-enable and the same bytes are stripped: the flag is read per
        // chunk, like the OSC 52 filter's.
        set_enabled(true);
        assert_eq!(f.push(b"\x1b[?1000h"), b"");
        set_enabled(false);
    }

    #[test]
    fn strips_each_mouse_mode_alone() {
        set_enabled(true);
        for mode in [
            "9", "1000", "1001", "1002", "1003", "1005", "1006", "1007", "1015", "1016",
        ] {
            let mut f = filter();
            let sequence = format!("\x1b[?{mode}h");
            assert_eq!(
                f.push(sequence.as_bytes()),
                b"",
                "mode {mode} must be stripped"
            );
        }
        set_enabled(false);
    }

    #[test]
    fn strips_a_combined_mouse_decset() {
        set_enabled(true);
        let mut f = filter();
        assert_eq!(f.push(b"\x1b[?1000;1002;1006h"), b"");
        set_enabled(false);
    }

    #[test]
    fn keeps_unrelated_modes_of_a_mixed_decset() {
        set_enabled(true);
        let mut f = filter();
        // 1049 is the alternate screen: a legitimate mode that must survive,
        // with the mouse mode next to it gone.
        assert_eq!(f.push(b"\x1b[?1049;1000h"), b"\x1b[?1049h".to_vec());
        // A mixed DECRST passes whole: its `1002l` only resets a mode that was
        // never enabled, which is inert, and the reset must land even when the
        // program captured before the switch was turned on.
        assert_eq!(f.push(b"\x1b[?25;1002l"), b"\x1b[?25;1002l".to_vec());
        set_enabled(false);
    }

    #[test]
    fn keeps_reset_sequences_and_generic_csi() {
        set_enabled(true);
        let mut f = filter();
        // Resetting a mode that was never enabled is a no-op: pass it on.
        assert_eq!(f.push(b"\x1b[?1000l"), b"\x1b[?1000l".to_vec());
        // Without the `?` it is a generic CSI, not a DECSET at all.
        assert_eq!(f.push(b"\x1b[2J"), b"\x1b[2J".to_vec());
        assert_eq!(f.push(b"\x1b[1;31m"), b"\x1b[1;31m".to_vec());
        // Other escape sequences pass through untouched.
        assert_eq!(
            f.push(b"\x1b(B\x1b]0;title\x07"),
            b"\x1b(B\x1b]0;title\x07".to_vec()
        );
        set_enabled(false);
    }

    #[test]
    fn survives_a_sequence_split_across_chunks() {
        set_enabled(true);
        let mut f = filter();
        let first = f.push(b"\x1b[?10");
        assert!(first.is_empty(), "the partial sequence is held back");
        let second = f.push(b"00h after");
        assert_eq!(second, b" after".to_vec());
        set_enabled(false);
    }

    #[test]
    fn passes_a_partial_sequence_through_when_it_outgrows_the_cap() {
        set_enabled(true);
        let mut f = filter();
        // A `CSI ?` whose parameters never end: past the cap the held bytes
        // must come out unchanged, and the text after them must not be held.
        let mut input = b"\x1b[?".to_vec();
        input.extend(std::iter::repeat_n(b'1', 200));
        let out = f.push(&input);
        assert_eq!(out, input, "the malformed sequence must surface whole");
        assert_eq!(f.push(b"text"), b"text".to_vec());
        set_enabled(false);
    }

    #[test]
    fn restarts_on_a_new_escape_inside_a_partial_csi() {
        set_enabled(true);
        let mut f = filter();
        // `ESC [ ? 1` then a fresh `ESC [ ? 1000 h`: the abandoned parameters
        // are dropped (they were never a valid sequence) and the new one is
        // still stripped.
        assert_eq!(f.push(b"\x1b[?1\x1b[?1000h"), b"\x1b[?1".to_vec());
        set_enabled(false);
    }

    #[test]
    fn a_doubled_escape_does_not_hide_a_mouse_decset() {
        set_enabled(true);
        let mut f = filter();
        assert_eq!(f.push(b"\x1b\x1b[?1000h"), b"\x1b".to_vec());
        // Across a chunk boundary too.
        assert_eq!(f.push(b"\x1b"), b"");
        assert_eq!(f.push(b"\x1b[?1006h!"), b"\x1b!".to_vec());
        set_enabled(false);
    }

    #[test]
    fn turning_the_switch_off_flushes_a_held_sequence() {
        set_enabled(true);
        let mut f = filter();
        assert_eq!(f.push(b"\x1b[?10"), b"");
        // The switch flips off with the sequence still split: its held half
        // must reach VTE, or the tail arrives as plain text.
        set_enabled(false);
        assert_eq!(f.push(b"00h after"), b"\x1b[?1000h after".to_vec());
    }

    #[test]
    fn a_c0_control_inside_a_csi_passes_through_at_once() {
        set_enabled(true);
        let mut f = filter();
        // The `\n` executes when VTE reads it, not after the sequence ends;
        // the mouse DECSET around it is still stripped.
        assert_eq!(f.push(b"\x1b[?1000;\n1000h"), b"\n".to_vec());
        set_enabled(false);
    }

    #[test]
    fn plain_text_flows_through_unharmed() {
        set_enabled(true);
        let mut f = filter();
        let text = b"pearluser@UDCRECEPTION C:\\Users\\pearluser> _";
        assert_eq!(f.push(text), text.to_vec());
        set_enabled(false);
    }
}
