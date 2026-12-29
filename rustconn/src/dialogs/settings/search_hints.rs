//! Subtitles of Settings rows that carry search synonyms.
//!
//! `AdwPreferencesDialog` search matches only a row's title and, for action
//! rows, its subtitle; libadwaita has no hidden keyword property. So a synonym
//! the user is likely to type has to appear in the visible text. The subtitles
//! here are the ones reworded for that. Each goes through `i18n`, so a
//! translation carries the synonyms of its own language.

use crate::i18n::i18n;

/// "Global Jump Host": found by gateway, bastion and proxy.
pub fn jump_host_subtitle() -> String {
    i18n("Gateway, bastion or proxy host that every inheriting connection goes through")
}

/// "Add SSH Key": found by private key and certificate.
pub fn add_key_subtitle() -> String {
    i18n("Load a private key (and its certificate, if present) from a file")
}

/// "Terminal Output" log switch: found by recording.
pub fn log_output_subtitle() -> String {
    i18n("Full session transcript, a recording of the terminal")
}

/// "Color scheme" row: found by dark, light and appearance.
pub fn color_scheme_subtitle() -> String {
    i18n("Light, dark or follow the system appearance")
}

/// "Confirm multi-line paste": found by multiline and multiple lines.
pub fn multiline_paste_subtitle() -> String {
    i18n("Show a preview and ask before pasting multiline text from the clipboard")
}

/// "Family" row of the terminal font: found by font.
pub fn font_family_subtitle() -> String {
    i18n("Terminal font family")
}

/// "Size" row of the terminal font: found by font.
pub fn font_size_subtitle() -> String {
    i18n("Terminal font size in points")
}

/// "Shape" row of the cursor: found by cursor.
pub fn cursor_shape_subtitle() -> String {
    i18n("Cursor shape in the terminal")
}

/// "Blink" row of the cursor: found by cursor.
pub fn cursor_blink_subtitle() -> String {
    i18n("Cursor blink mode in the terminal")
}

/// "Persist logs" switch: found by enable logging.
pub fn persist_logs_subtitle() -> String {
    i18n("Enable logging: save session logs to disk")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each synonym a user is likely to search for must appear in the visible
    /// text of the row that owns the feature (the same case-insensitive
    /// substring match `AdwPreferencesDialog` applies).
    #[test]
    fn subtitles_contain_the_search_synonyms() {
        let cases: [(String, &[&str]); 10] = [
            (jump_host_subtitle(), &["gateway", "bastion", "proxy"]),
            (add_key_subtitle(), &["certificate", "private key"]),
            (log_output_subtitle(), &["recording", "transcript"]),
            (color_scheme_subtitle(), &["dark", "light", "appearance"]),
            (multiline_paste_subtitle(), &["multiline", "clipboard"]),
            (font_family_subtitle(), &["font", "family"]),
            (font_size_subtitle(), &["font", "size"]),
            (cursor_shape_subtitle(), &["cursor", "shape"]),
            (cursor_blink_subtitle(), &["cursor", "blink"]),
            (persist_logs_subtitle(), &["enable logging", "session logs"]),
        ];
        for (subtitle, terms) in cases {
            let folded = subtitle.to_lowercase();
            for term in terms {
                assert!(folded.contains(term), "{subtitle:?} lacks {term:?}");
            }
        }
    }
}
