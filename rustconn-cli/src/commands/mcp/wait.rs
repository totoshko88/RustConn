//! How long `send_input` waits before it reads the terminal back.
//!
//! Not a fixed sleep: it reads the terminal every [`POLL`] and stops as soon
//! as the shell prompt is back, or a program asks something, once the screen
//! has been still for [`SETTLE`]. A command that never ends (`tail -f`, a
//! program waiting on a lock, a pager) never holds it up: it gives up after
//! [`IDLE`] without a change, or at the caller's limit, and says the command is
//! still running, so the assistant can read again later or send Ctrl+C.

use std::time::Duration;

use serde::Serialize;

/// How often the terminal is read while waiting.
pub(super) const POLL: Duration = Duration::from_millis(250);
/// How long the screen must stay still before a prompt counts as the end.
pub(super) const SETTLE: Duration = Duration::from_millis(300);
/// How long without any change before giving up on a silent command.
pub(super) const IDLE: Duration = Duration::from_secs(2);
/// The longest wait when the caller names none.
pub(super) const DEFAULT_WAIT: Duration = Duration::from_secs(10);
/// The longest wait a caller may ask for.
pub(super) const MAX_WAIT: Duration = Duration::from_secs(60);

/// Where what was typed stands when `send_input` returns.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Progress {
    /// The shell prompt is back: the command finished.
    Finished,
    /// The last line asks something (a password, a yes/no): the program waits
    /// for an answer.
    WaitingForInput,
    /// Still running: no prompt yet, within the limit or after a silence.
    Running,
}

impl Progress {
    /// What the assistant can do next, when it has to do something.
    pub(super) const fn hint(self) -> Option<&'static str> {
        match self {
            Self::Finished => None,
            Self::WaitingForInput => Some(
                "The program is waiting for an answer. Reply with send_input, or send \
                 \"\\u0003\" with enter false to stop it. Never type a password: ask the \
                 user to type it.",
            ),
            Self::Running => Some(
                "No prompt yet: the command is still running, or waits without saying so. \
                 Read it again later with read_terminal, or send \"\\u0003\" with enter \
                 false to stop it.",
            ),
        }
    }
}

/// The last line of `text` with something on it.
fn last_line(text: &str) -> &str {
    text.lines()
        .rev()
        .map(str::trim_end)
        .find(|line| !line.is_empty())
        .unwrap_or("")
}

/// What the last line of the terminal says: a shell prompt, a question, or
/// neither (output still coming).
pub(super) fn classify(text: &str) -> Option<Progress> {
    let line = last_line(text);
    let end = line.chars().last()?;
    if matches!(
        end,
        '$' | '#' | '%' | '>' | '\u{276f}' | '\u{bb}' | '\u{279c}'
    ) {
        Some(Progress::Finished)
    } else if matches!(end, ':' | '?' | ']') {
        Some(Progress::WaitingForInput)
    } else {
        None
    }
}

/// The verdict after a read: `Some` to stop waiting.
///
/// - `changed`: the terminal changed since the text was typed;
/// - `still`: how long it has been the same;
/// - `elapsed`, `limit`: the time waited so far and the most allowed.
pub(super) fn verdict(
    text: &str,
    changed: bool,
    still: Duration,
    elapsed: Duration,
    limit: Duration,
) -> Option<Progress> {
    if changed
        && still >= SETTLE
        && let Some(progress) = classify(text)
    {
        return Some(progress);
    }
    (still >= IDLE || elapsed >= limit).then_some(Progress::Running)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ZERO: Duration = Duration::ZERO;

    #[test]
    fn a_prompt_ends_the_wait_once_the_screen_is_still() {
        let text = "user@web:~$ uptime\n 10:00 up 3 days\nuser@web:~$ \n\n";
        assert_eq!(classify(text), Some(Progress::Finished));
        assert_eq!(
            verdict(text, true, SETTLE, SETTLE, DEFAULT_WAIT),
            Some(Progress::Finished)
        );
        // Not before the screen settles, and not on the old prompt.
        assert_eq!(verdict(text, true, ZERO, ZERO, DEFAULT_WAIT), None);
        assert_eq!(verdict(text, false, SETTLE, SETTLE, DEFAULT_WAIT), None);
        assert_eq!(classify("root@db:/srv# "), Some(Progress::Finished));
        assert_eq!(classify("~/src \u{276f}"), Some(Progress::Finished));
    }

    #[test]
    fn a_question_is_waiting_for_input() {
        assert_eq!(
            classify("[sudo] password for user:"),
            Some(Progress::WaitingForInput)
        );
        assert_eq!(
            classify("Do you want to continue? [Y/n]"),
            Some(Progress::WaitingForInput)
        );
    }

    #[test]
    fn a_command_that_never_ends_holds_nothing_up() {
        let tail = "user@web:~$ tail -f /var/log/syslog\nDec 19 10:00:01 web cron[1]: ok";
        assert_eq!(classify(tail), None);
        // Output keeps coming: the limit ends it.
        assert_eq!(
            verdict(tail, true, ZERO, Duration::from_secs(5), DEFAULT_WAIT),
            None
        );
        assert_eq!(
            verdict(tail, true, ZERO, DEFAULT_WAIT, DEFAULT_WAIT),
            Some(Progress::Running)
        );
        // Silent: the idle time ends it, long before the limit.
        let silent = "user@web:~$ flock /tmp/lock sleep 999";
        assert_eq!(
            verdict(silent, true, IDLE, IDLE, MAX_WAIT),
            Some(Progress::Running)
        );
        // Nothing changed at all: same.
        assert_eq!(
            verdict("user@web:~$ ", false, IDLE, IDLE, MAX_WAIT),
            Some(Progress::Running)
        );
    }
}
