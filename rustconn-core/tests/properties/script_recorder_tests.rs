//! Property tests for the script recorder's secret handling.
//!
//! A recording is written to disk, so whatever is typed while the terminal does
//! not echo (a password prompt) must never reach the steps, whatever escape
//! sequences, control bytes or chunking surround it.

use proptest::prelude::*;
use rustconn_core::{ScriptStep, StepRecorder};

/// Marker that no generated filler can contain, so finding it in the rendered
/// steps proves a hidden character leaked.
const SECRET_PREFIX: &str = "ZQSECRETQZ";

fn render(steps: &[ScriptStep]) -> String {
    steps
        .iter()
        .map(|step| format!("{step:?}"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Visible input without the marker letters, split at arbitrary points later.
fn arb_visible() -> impl Strategy<Value = String> {
    proptest::collection::vec(
        prop_oneof![
            "[a-yA-Y0-9 ./_-]{0,12}",
            Just("\r".to_owned()),
            Just("\x1b[A".to_owned()),
            Just("\x1b[1;1R".to_owned()),
            Just("\t".to_owned()),
        ],
        0..6,
    )
    .prop_map(|parts| parts.concat())
}

/// A secret that always contains the marker, plus arbitrary characters.
fn arb_secret() -> impl Strategy<Value = String> {
    "[a-zA-Z0-9!@#$%^&*(){}]{0,16}".prop_map(|tail| format!("{SECRET_PREFIX}{tail}"))
}

proptest! {
    /// Characters typed while the terminal does not echo never appear in the
    /// recorded steps, wherever the chunk boundaries fall; Enter records the
    /// `${password}` variable instead.
    #[test]
    fn hidden_input_never_reaches_the_steps(
        before in arb_visible(),
        secret in arb_secret(),
        after in arb_visible(),
        split in 0usize..40,
    ) {
        let mut recorder = StepRecorder::new();
        recorder.record(&before);
        let cut = split.min(secret.len());
        recorder.record_hidden(&secret[..cut]);
        recorder.record_hidden(&secret[cut..]);
        recorder.record_hidden("\r");
        recorder.record(&after);
        let rendered = render(&recorder.finish());
        prop_assert!(
            !rendered.contains(SECRET_PREFIX),
            "secret leaked into: {rendered}"
        );
    }

    /// An escape sequence split across hidden chunks does not leak its tail.
    #[test]
    fn hidden_escape_sequences_leave_no_residue(chunks in proptest::collection::vec(
        prop_oneof![Just("\x1b".to_owned()), Just("[".to_owned()), Just("A".to_owned()),
                    Just("\x1b[1;1R".to_owned()), Just("\x1b]0;title\x07".to_owned())],
        0..8,
    )) {
        let mut recorder = StepRecorder::new();
        for chunk in &chunks {
            recorder.record_hidden(chunk);
        }
        recorder.record_hidden("\r");
        let rendered = render(&recorder.finish());
        prop_assert!(!rendered.contains("title"), "{rendered}");
    }
}
