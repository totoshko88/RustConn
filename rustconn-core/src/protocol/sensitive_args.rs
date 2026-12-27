//! Masking passwords and tokens in command arguments before they are shown.

use super::{contains_freerdp_secret_field, freerdp_secret_field_takes_following_value};

/// Returns true if the argument contains a sensitive pattern that should
/// be masked in output.
#[must_use]
pub fn is_sensitive_arg(arg: &str) -> bool {
    let lower = arg.to_lowercase();
    contains_freerdp_secret_field(arg)
        || lower.starts_with("--password")
        || lower == "--passwd"
        || lower == "-p"
        || lower.starts_with("-p ")
        || lower.starts_with("--token")
        || lower.starts_with("--secret")
        || lower.contains("password=")
        || lower.contains("passwd=")
        || lower.contains("secret=")
        || lower.contains("token=")
}

fn sensitive_arg_takes_following_value(arg: &str) -> bool {
    let lower = arg.trim().to_ascii_lowercase();
    freerdp_secret_field_takes_following_value(arg)
        || matches!(
            lower.as_str(),
            "-p" | "--password" | "--passwd" | "--secret" | "--token"
        )
}

/// Masks the value portion of a sensitive argument, preserving the key
/// prefix for readability.
fn mask_arg(arg: &str) -> String {
    if contains_freerdp_secret_field(arg) && !arg.trim_start().starts_with('-') {
        return String::from("****");
    }

    // Handle `--key=value` and `--key value`-style flags.
    for sep in ['=', ' '] {
        if let Some(pos) = arg.find(sep) {
            let prefix = &arg[..=pos];
            return format!("{prefix}****");
        }
    }

    // Fallback: mask the entire argument.
    "****".to_string()
}

/// Returns `args` with the value of each password or token masked, whether it is in
/// the same argument as its name or in the next one.
#[must_use]
pub fn mask_sensitive_args(args: &[String]) -> Vec<String> {
    let mut mask_following_value = false;
    args.iter()
        .map(|arg| {
            if mask_following_value {
                mask_following_value = false;
                return String::from("****");
            }
            if is_sensitive_arg(arg) {
                mask_following_value = sensitive_arg_takes_following_value(arg);
                mask_arg(arg)
            } else {
                arg.clone()
            }
        })
        .collect()
}
