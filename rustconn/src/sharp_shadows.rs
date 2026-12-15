//! Blur-free shadows for the Cairo renderer.
//!
//! libadwaita gives cards, boxed lists, popovers, dialogs, toasts, switches and
//! the client-side window frame soft shadows with a blur radius. The GPU
//! renderer blurs on the GPU and caches the result; Cairo blurs on the CPU,
//! with no cache, every time a shadowed widget is redrawn. Under Cairo that
//! blur was the largest single cost on the GTK thread: profiling the
//! connection editor on an M1 Pro put more of the thread in
//! `gsk_cairo_blur_finish_drawing` than in building the whole dialog.
//!
//! When Cairo is the renderer, [`install`] reads libadwaita's own stylesheet,
//! keeps every rule that sets `box-shadow` — in the same order and under the
//! same `@media` queries, so dark, high-contrast, maximized and backdrop
//! variants still override each other as they do in the theme — and drops the
//! blurred layers from each value. The hard-edged layers (the 1 px rings and
//! offset lines) stay, so cards and dialogs keep their outline. The copy is
//! added just above the theme's priority: it replaces the theme's shadows and
//! nothing else, and RustConn's own stylesheet and a user's `gtk.css` still
//! override it.

use gtk4::gio;

/// Where libadwaita 1.6 and newer keep the stylesheet it loads as the theme.
const ADWAITA_STYLESHEET: &str = "/org/gnome/Adwaita/styles/gtk.css";

/// The floating dialog's shadow, for a libadwaita whose stylesheet is not
/// found at [`ADWAITA_STYLESHEET`]: the most expensive shadow, the one that
/// covers a whole dialog through its open and close animations.
const FALLBACK: &str = "floating-sheet > sheet { box-shadow: 0 0 0 1px RGB(0 0 0/5%), \
    0 0 0 2px RGB(0 0 6/6%); }";

/// Adds the blur-free copy of the theme's shadows to the default display.
pub fn install() {
    let css = gio::resources_lookup_data(ADWAITA_STYLESHEET, gio::ResourceLookupFlags::NONE)
        .ok()
        .and_then(|bytes| std::str::from_utf8(&bytes).ok().map(sharpen_stylesheet))
        .filter(|css| !css.is_empty())
        .unwrap_or_else(|| FALLBACK.to_string());
    let provider = gtk4::CssProvider::new();
    provider.load_from_string(&css);
    crate::utils::add_css_provider(&provider, gtk4::STYLE_PROVIDER_PRIORITY_THEME + 1);
}

/// The `box-shadow` rules of `stylesheet`, with every blurred layer removed.
///
/// Each top-level rule and each rule inside an `@media` block that declares
/// `box-shadow` is copied with that one declaration; other declarations and
/// other at-rules are left out. Rules whose shadow has no blur are copied
/// unchanged, so the copy keeps the theme's own cascade between them.
#[must_use]
pub fn sharpen_stylesheet(stylesheet: &str) -> String {
    let stylesheet = strip_comments(stylesheet);
    let mut out = String::new();
    let mut rest = stylesheet.as_str();
    while let Some((prelude, body, tail)) = next_block(rest) {
        rest = tail;
        let prelude = statement_free(prelude);
        if let Some(query) = prelude.strip_prefix("@media") {
            let mut inner = String::new();
            let mut body_rest = body;
            while let Some((selector, declarations, tail)) = next_block(body_rest) {
                body_rest = tail;
                if let Some(rule) = sharpen_rule(statement_free(selector), declarations) {
                    inner.push_str(&rule);
                }
            }
            if !inner.is_empty() {
                out.push_str("@media");
                out.push_str(query);
                out.push_str(" { ");
                out.push_str(&inner);
                out.push_str("}\n");
            }
        } else if !prelude.starts_with('@')
            && let Some(rule) = sharpen_rule(prelude, body)
        {
            out.push_str(&rule);
            out.push('\n');
        }
    }
    out
}

/// A block's prelude without the brace-less statements before it, such as
/// `@define-color name value;`.
fn statement_free(prelude: &str) -> &str {
    prelude.rsplit(';').next().unwrap_or(prelude).trim()
}

/// One rule's `box-shadow`, sharpened, or `None` when it declares none.
fn sharpen_rule(selector: &str, declarations: &str) -> Option<String> {
    let value = declarations.split(';').find_map(|declaration| {
        let (property, value) = declaration.split_once(':')?;
        (property.trim() == "box-shadow").then(|| value.trim())
    })?;
    Some(format!(
        "{selector} {{ box-shadow: {}; }} ",
        sharpen_value(value)
    ))
}

/// A `box-shadow` value without its blurred layers; `none` when none is left.
fn sharpen_value(value: &str) -> String {
    let kept: Vec<&str> = split_top_level(value, ',')
        .into_iter()
        .map(str::trim)
        .filter(|layer| !layer.is_empty() && !is_blurred(layer))
        .collect();
    if kept.is_empty() {
        "none".to_string()
    } else {
        kept.join(", ")
    }
}

/// Whether a shadow layer has a blur radius above zero.
///
/// The blur radius is the third length of a layer (after the two offsets);
/// a layer with two lengths has none. Lengths are told from colours by being
/// numbers, with or without a unit, outside any function's parentheses.
fn is_blurred(layer: &str) -> bool {
    split_top_level(layer, ' ')
        .into_iter()
        .filter(|token| is_length(token))
        .nth(2)
        .is_some_and(|blur| length_value(blur) > 0.0)
}

fn is_length(token: &str) -> bool {
    let number = token.trim_end_matches(|c: char| c.is_ascii_alphabetic());
    !number.is_empty() && number.parse::<f64>().is_ok()
}

fn length_value(token: &str) -> f64 {
    token
        .trim_end_matches(|c: char| c.is_ascii_alphabetic())
        .parse()
        .unwrap_or(0.0)
}

/// Splits on `separator` where it is not inside parentheses.
fn split_top_level(text: &str, separator: char) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut depth = 0usize;
    let mut start = 0;
    for (index, c) in text.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            c if c == separator && depth == 0 => {
                parts.push(&text[start..index]);
                start = index + c.len_utf8();
            }
            _ => {}
        }
    }
    parts.push(&text[start..]);
    parts.into_iter().filter(|part| !part.is_empty()).collect()
}

/// The next `prelude { body }` block of `text`, with what follows it.
///
/// Braces nest, so an `@media` block comes back whole as one body.
fn next_block(text: &str) -> Option<(&str, &str, &str)> {
    let open = text.find('{')?;
    let mut depth = 0usize;
    for (index, c) in text[open..].char_indices() {
        match c {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    let close = open + index;
                    return Some((&text[..open], &text[open + 1..close], &text[close + 1..]));
                }
            }
            _ => {}
        }
    }
    None
}

fn strip_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("/*") {
        out.push_str(&rest[..start]);
        match rest[start + 2..].find("*/") {
            Some(end) => rest = &rest[start + 2 + end + 2..],
            None => return out,
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blurred_layers_are_dropped_and_rings_kept() {
        let css = "/* Cards */ .card { color: red; box-shadow: 0 0 0 1px RGB(0 0 6/3%), \
                   0 1px 3px 1px RGB(0 0 6/7%), 0 2px 6px 2px RGB(0 0 6/3%); }";
        assert_eq!(
            sharpen_stylesheet(css),
            ".card { box-shadow: 0 0 0 1px RGB(0 0 6/3%); } \n"
        );
    }

    #[test]
    fn a_shadow_with_only_blurred_layers_becomes_none() {
        let css = "switch > slider { box-shadow: 0 2px 4px RGB(0 0 6/20%); }";
        assert_eq!(
            sharpen_stylesheet(css),
            "switch > slider { box-shadow: none; } \n"
        );
    }

    #[test]
    fn unblurred_rules_are_copied_to_keep_the_cascade() {
        let css = "window.csd { box-shadow: 0 0 14px 5px RGB(0 0 0/15%), 0 0 0 1px RGB(0 0 0/5%); }\
                   window.csd.maximized { outline: none; box-shadow: none; }\
                   label { color: blue; }";
        assert_eq!(
            sharpen_stylesheet(css),
            "window.csd { box-shadow: 0 0 0 1px RGB(0 0 0/5%); } \n\
             window.csd.maximized { box-shadow: none; } \n"
        );
    }

    #[test]
    fn media_queries_are_kept_around_their_rules() {
        let css = "@media (prefers-contrast: more) { popover > contents { box-shadow: \
                   0 0 0 1px RGB(0 0 0/80%), 0 1px 5px 1px RGB(0 0 0/9%); } label { color: red; } }\
                   @media (prefers-color-scheme: dark) { label { color: white; } }";
        assert_eq!(
            sharpen_stylesheet(css),
            "@media (prefers-contrast: more) { popover > contents { box-shadow: \
             0 0 0 1px RGB(0 0 0/80%); } }\n"
        );
    }

    #[test]
    fn colours_with_functions_and_inset_layers_are_parsed() {
        assert_eq!(
            sharpen_value(
                "inset 0 0 0 1px color-mix(in srgb, currentColor 15%, transparent), \
                 0 1px color-mix(in srgb, var(--headerbar-shade-color) 50%, transparent), \
                 0 2px 4px color-mix(in srgb, var(--headerbar-shade-color) 50%, transparent)"
            ),
            "inset 0 0 0 1px color-mix(in srgb, currentColor 15%, transparent), \
             0 1px color-mix(in srgb, var(--headerbar-shade-color) 50%, transparent)"
        );
        assert_eq!(sharpen_value("none"), "none");
    }

    #[test]
    fn other_at_rules_are_skipped() {
        let css = "@keyframes spin { to { transform: rotate(1turn); } } \
                   @define-color accent #000; .x { box-shadow: 0 0 2px red; }";
        assert_eq!(sharpen_stylesheet(css), ".x { box-shadow: none; } \n");
    }
}
