//! Cheaper scrolling for the Cairo renderer.
//!
//! Both savings were found by Giulio Librando (@giuliolibrando) while profiling
//! a scroll through the connection editor under Cairo on a 120 Hz display
//! ([#535](https://github.com/totoshko88/RustConn/pull/535)): busy frames took
//! 11–14 ms against an 8.3 ms budget, and these two changes brought the median
//! from 14.2 to 8.9 ms. The parser below is his. The rest of that PR (blur-free
//! shadows, no animations) was not taken, because it changes how every dialog
//! looks.
//!
//! - **One-sided borders.** Boxed-list rows, sidebars and list separators draw a
//!   single side (`border-bottom: 1px solid …`) and leave the other three at
//!   width 0 in the default `currentColor`. GTK's Cairo border drawing compares
//!   the four colours, widths aside, and when they differ fills the border
//!   through a per-side mesh gradient, which Cairo rasterises over the whole row
//!   (a quarter of the drawing in the profile from #535). [`install`]
//!   copies those rules from libadwaita's own stylesheet, giving the three
//!   invisible sides the drawn side's colour, so the border is one plain fill
//!   and looks the same.
//! - **The overshoot glow.** Scrolling past an end lights two radial gradients,
//!   one half the height of the view. [`OVERSHOOT`] replaces them with one thin
//!   linear band.
//!
//! The GPU renderer draws both cheaply, so none of this is installed there.

use gtk4::gio;

/// Where libadwaita 1.6 and newer keep the stylesheet it loads as the theme.
const ADWAITA_STYLESHEET: &str = "/org/gnome/Adwaita/styles/gtk.css";

/// The scroll-edge glow, as a thin linear band instead of libadwaita's two
/// radial gradients (one of which spans half the view).
const OVERSHOOT: &str = "\
    scrolledwindow > overshoot.top { background-image: linear-gradient(to bottom, \
      alpha(currentColor, 0.12), transparent); background-size: 100% 3%; }\n\
    scrolledwindow > overshoot.bottom { background-image: linear-gradient(to top, \
      alpha(currentColor, 0.12), transparent); background-size: 100% 3%; }\n\
    scrolledwindow > overshoot.left { background-image: linear-gradient(to right, \
      alpha(currentColor, 0.12), transparent); background-size: 3% 100%; }\n\
    scrolledwindow > overshoot.right { background-image: linear-gradient(to left, \
      alpha(currentColor, 0.12), transparent); background-size: 3% 100%; }\n";

const SIDES: [&str; 4] = ["top", "right", "bottom", "left"];

/// Adds the Cairo-friendly borders and overshoot to the default display.
///
/// Placed just above the theme's priority: it changes the theme's rules and
/// nothing else, and RustConn's own stylesheet and a user's `gtk.css` still
/// override it. A libadwaita whose stylesheet is not at
/// [`ADWAITA_STYLESHEET`] gets the overshoot only.
pub fn install() {
    let mut css = gio::resources_lookup_data(ADWAITA_STYLESHEET, gio::ResourceLookupFlags::NONE)
        .ok()
        .and_then(|bytes| std::str::from_utf8(&bytes).ok().map(uniform_borders))
        .unwrap_or_default();
    tracing::debug!(
        border_rules = css.matches(" { border-").count(),
        "Cairo renderer: uniform border colours and a flat overshoot installed"
    );
    css.push_str(OVERSHOOT);
    let provider = gtk4::CssProvider::new();
    provider.load_from_string(&css);
    if !crate::utils::add_css_provider(&provider, gtk4::STYLE_PROVIDER_PRIORITY_THEME + 1) {
        tracing::warn!("Failed to add the Cairo stylesheet - no display available");
    }
}

/// The one-sided border rules of `stylesheet`, with uniform side colours.
///
/// Each top-level rule and each rule inside an `@media` block that draws exactly
/// one solid side is copied with only the colours of the other three sides, in
/// the theme's order and under the same queries, so dark and high-contrast
/// variants still override each other as they do in the theme.
#[must_use]
fn uniform_borders(stylesheet: &str) -> String {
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
                if let Some(rule) = uniform_rule(statement_free(selector), declarations) {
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
            && let Some(rule) = uniform_rule(prelude, body)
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

/// One rule's uniform side colours; `None` when it is not a one-sided border.
fn uniform_rule(selector: &str, declarations: &str) -> Option<String> {
    if selector.is_empty() {
        return None;
    }
    let declarations: Vec<(&str, &str)> = declarations
        .split(';')
        .filter_map(|declaration| {
            let (property, value) = declaration.split_once(':')?;
            Some((property.trim(), value.trim()))
        })
        .collect();
    let colours = uniform_border_colours(&declarations);
    (!colours.is_empty()).then(|| format!("{selector} {{ {} }} ", colours.join(" ")))
}

/// For a rule that draws exactly one side — `border-<side>: <width> solid
/// <colour>` and no shorthand for all four — the other three sides' colours,
/// set to that colour. Their width stays 0, so nothing new is drawn; GTK just
/// sees four equal colours and fills the border instead of meshing it.
fn uniform_border_colours(declarations: &[(&str, &str)]) -> Vec<String> {
    if declarations.iter().any(|(p, _)| {
        matches!(
            *p,
            "border" | "border-color" | "border-style" | "border-width"
        )
    }) {
        return Vec::new();
    }
    let mut drawn = declarations.iter().filter_map(|(property, value)| {
        let side = property.strip_prefix("border-")?;
        SIDES.contains(&side).then_some((side, *value))
    });
    let (Some((side, value)), None) = (drawn.next(), drawn.next()) else {
        return Vec::new();
    };
    let tokens = split_top_level(value, ' ');
    let Some(width) = tokens.iter().find(|t| is_length(t)) else {
        return Vec::new();
    };
    if length_value(width) <= 0.0 || !tokens.contains(&"solid") {
        return Vec::new();
    }
    let colour: Vec<&str> = tokens
        .iter()
        .copied()
        .filter(|t| !is_length(t) && *t != "solid")
        .collect();
    // A transparent side is a spacer, not a line. An element can match a
    // spacer rule for one side and a drawn rule for another (column-view
    // headers do), and the spacer's colour copied at this priority would
    // then hide the drawn side.
    if colour.is_empty() || colour == ["transparent"] {
        return Vec::new();
    }
    let colour = colour.join(" ");
    SIDES
        .iter()
        .filter(|other| **other != side)
        .map(|other| format!("border-{other}-color: {colour};"))
        .collect()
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
/// Braces nest, so an `@media` block comes back whole as one body. An
/// unbalanced `}` ends the scan rather than underflowing.
fn next_block(text: &str) -> Option<(&str, &str, &str)> {
    let open = text.find('{')?;
    let mut depth = 0usize;
    for (index, c) in text[open..].char_indices() {
        match c {
            '{' => depth += 1,
            '}' => {
                depth = depth.checked_sub(1)?;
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
    fn a_one_sided_border_gets_uniform_colours() {
        let css = "/* rows */ list.boxed-list > row { color: red; border-bottom: 1px solid \
                   color-mix(in srgb, currentColor var(--border-opacity), transparent); }";
        let c = "color-mix(in srgb, currentColor var(--border-opacity), transparent)";
        assert_eq!(
            uniform_borders(css),
            format!(
                "list.boxed-list > row {{ border-top-color: {c}; border-right-color: {c}; \
                 border-left-color: {c}; }} \n"
            )
        );
    }

    #[test]
    fn borders_that_are_not_one_solid_side_are_left_alone() {
        // Hidden, zero-width, colourless, two-sided, four-sided, dashed and
        // transparent borders, and a rule with no border at all.
        let css = "a { border-bottom: none; } b { border-bottom-width: 0; } \
                   c { border-left: 1px solid; } \
                   d { border-top: 1px solid red; border-bottom: 1px solid blue; } \
                   e { border: 1px solid red; border-bottom: 2px solid blue; } \
                   f { border-right: 1px dashed red; } \
                   g { border-left: 1px solid transparent; } \
                   h { box-shadow: 0 0 4px black; }";
        assert_eq!(uniform_borders(css), "");
    }

    #[test]
    fn media_queries_are_kept_around_their_rules() {
        let css = "@media (prefers-contrast: more) { .sidebar { border-right: 1px solid red; } \
                   label { color: red; } } \
                   @media (prefers-color-scheme: dark) { label { color: white; } }";
        assert_eq!(
            uniform_borders(css),
            "@media (prefers-contrast: more) { .sidebar { border-top-color: red; \
             border-bottom-color: red; border-left-color: red; } }\n"
        );
    }

    #[test]
    fn other_at_rules_and_statements_are_skipped() {
        let css = "@keyframes spin { to { transform: rotate(1turn); } } \
                   @define-color accent #000; .x { border-top: 1px solid red; }";
        assert_eq!(
            uniform_borders(css),
            ".x { border-right-color: red; border-bottom-color: red; \
             border-left-color: red; } \n"
        );
    }

    #[test]
    fn an_unclosed_block_ends_the_scan() {
        assert_eq!(uniform_borders(".x { border-top: 1px solid red;"), "");
        assert_eq!(uniform_borders(".x { } }"), "");
    }
}
