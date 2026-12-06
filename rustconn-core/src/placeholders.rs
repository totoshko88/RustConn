//! Filling positional `{}` placeholders in a message.
//!
//! Translated messages carry `{}` placeholders that are filled at run time,
//! because a gettext msgid cannot be a `format!` string. The GUI's `i18n_f` and
//! `ni18n_f`, the tray menu and [`crate::import::ImportWarning`] all render
//! through [`fill`].
//!
//! Each of them used to have its own copy, and every copy searched for the next
//! `{}` from the start of the text built so far. An argument that itself
//! contained `{}` therefore took the next argument in: "Invalid pattern “{}”:
//! {}" with `a{}b` and `x` came out as "Invalid pattern “axb”: {}".

/// Replaces the `{}` placeholders in `template` with `args`, left to right.
///
/// Text inserted from an argument is never scanned again, so an argument that
/// contains `{}` (a regex, a `find … -exec rm {} \;` macro, a name from an
/// imported file) stays as it is and cannot take the next argument's place.
/// Arguments beyond the last placeholder are ignored, and placeholders beyond
/// the last argument stay `{}`.
///
/// # Examples
///
/// ```
/// use rustconn_core::placeholders::fill;
///
/// assert_eq!(fill("Deleted '{}'", &["web-01"]), "Deleted 'web-01'");
/// assert_eq!(
///     fill("Invalid pattern “{}”: {}", &["a{}b", "unclosed group"]),
///     "Invalid pattern “a{}b”: unclosed group",
/// );
/// ```
#[must_use]
pub fn fill(template: &str, args: &[&str]) -> String {
    let inserted: usize = args.iter().map(|arg| arg.len()).sum();
    let mut out = String::with_capacity(template.len() + inserted);
    let mut rest = template;
    for arg in args {
        let Some(at) = rest.find("{}") else {
            break;
        };
        out.push_str(&rest[..at]);
        out.push_str(arg);
        rest = &rest[at + 2..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::fill;

    #[test]
    fn an_argument_with_braces_is_not_rescanned() {
        assert_eq!(
            fill("Invalid pattern “{}”: {}", &["a{}b", "x"]),
            "Invalid pattern “a{}b”: x"
        );
        assert_eq!(
            fill("Run {} on {}", &["find . -exec rm {} \\;", "web-01"]),
            "Run find . -exec rm {} \\; on web-01"
        );
    }

    #[test]
    fn surplus_arguments_are_ignored_and_missing_ones_leave_the_placeholder() {
        assert_eq!(fill("{} and {}", &["a", "b", "c"]), "a and b");
        assert_eq!(fill("{} and {}", &["a"]), "a and {}");
        assert_eq!(fill("no placeholder", &["a"]), "no placeholder");
        assert_eq!(fill("{}{}", &["{", "}"]), "{}");
    }
}
