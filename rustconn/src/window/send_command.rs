//! One-shot Send Command dialog.
//!
//! Sends a command once to an explicit checklist of open terminal sessions and
//! closes. It sits beside the cross-tab broadcast on purpose: it never reads or
//! mutates [`GroupBroadcast`](super::group_broadcast::GroupBroadcast) state, so
//! nothing here can leave broadcast active.

use std::collections::HashSet;

use super::*;
use crate::i18n::{i18n, i18n_f, ni18n_f};

/// One eligible terminal-backed session in the checklist.
#[derive(Debug, Clone, PartialEq, Eq)]
struct SendCommandTarget {
    id: Uuid,
    name: String,
    production: bool,
}

impl SendCommandTarget {
    /// Name shown in the confirmation list, with Production spelled out.
    fn confirmation_label(&self) -> String {
        if self.production {
            format!("{} ({})", self.name, i18n("Production"))
        } else {
            self.name.clone()
        }
    }
}

impl MainWindow {
    /// Registers `win.send-command`, which opens the one-shot dialog.
    pub(crate) fn setup_send_command_actions(
        &self,
        window: &adw::ApplicationWindow,
        terminal_notebook: &SharedNotebook,
    ) {
        let action = gio::SimpleAction::new("send-command", None);
        let window_weak = window.downgrade();
        let notebook = terminal_notebook.clone();
        action.connect_activate(move |_, _| {
            if let Some(win) = window_weak.upgrade() {
                show_send_command_dialog(&win, &notebook);
            }
        });
        window.add_action(&action);
    }
}

/// High-confidence destructive command shapes worth a specific warning.
///
/// Deliberately small and advisory, not a filter or a security boundary: a
/// shell command can hide harm in aliases, substitutions, scripts or unknown
/// tools. Warning on everything would train the user to click through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DangerKind {
    RecursiveDelete,
    FilesystemWipe,
    RawDiskWrite,
    PowerState,
}

impl DangerKind {
    fn reason(self) -> String {
        match self {
            Self::RecursiveDelete => i18n("recursive file deletion"),
            Self::FilesystemWipe => i18n("filesystem format or wipe"),
            Self::RawDiskWrite => i18n("raw write to a disk device"),
            Self::PowerState => i18n("system shutdown or reboot"),
        }
    }
}

/// Whether sending to `target_count` sessions including `production_count`
/// production ones asks for confirmation first.
///
/// Multi-target and production sends always ask; a command flagged by
/// [`dangerous_command_kinds`] asks even on a single non-production session.
const fn needs_confirmation(target_count: usize, production_count: usize, dangerous: bool) -> bool {
    target_count > 1 || production_count > 0 || dangerous
}

/// Joins the reasons for display.
fn danger_reasons_text(kinds: &[DangerKind]) -> String {
    kinds
        .iter()
        .map(|kind| kind.reason())
        .collect::<Vec<_>>()
        .join(", ")
}

/// Splits a shell command line into simple-command segments on unquoted shell
/// separators (`;`, newline, `&`, `&&`, `|`, `||`).
fn command_segments(command: &str) -> Vec<String> {
    let mut segments = Vec::new();
    let mut current = String::new();
    let mut quote = None;
    let mut chars = command.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\\' if quote != Some('\'') => {
                current.push(ch);
                if let Some(next) = chars.next() {
                    current.push(next);
                }
            }
            '\'' | '"' => {
                if quote == Some(ch) {
                    quote = None;
                } else if quote.is_none() {
                    quote = Some(ch);
                }
                current.push(ch);
            }
            ';' | '\n' | '\r' | '&' | '|' if quote.is_none() => {
                if matches!(ch, '&' | '|') && chars.peek() == Some(&ch) {
                    chars.next();
                }
                if !current.trim().is_empty() {
                    segments.push(std::mem::take(&mut current));
                }
            }
            _ => current.push(ch),
        }
    }
    if !current.trim().is_empty() {
        segments.push(current);
    }
    segments
}

fn is_env_assignment(token: &str) -> bool {
    token.split_once('=').is_some_and(|(name, _)| {
        !name.is_empty()
            && !name.starts_with('-')
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    })
}

fn command_name(token: &str) -> &str {
    token.rsplit('/').next().unwrap_or(token)
}

/// Removes wrappers that do not change the command being run (`sudo`, `env`,
/// `command`, `nohup`, `time`, `exec`, leading variable assignments).
fn strip_wrappers(mut tokens: &[String]) -> &[String] {
    loop {
        while tokens.first().is_some_and(|token| is_env_assignment(token)) {
            tokens = &tokens[1..];
        }
        let Some(first) = tokens.first() else {
            return tokens;
        };
        match command_name(first) {
            "sudo" => {
                let mut i = 1;
                while i < tokens.len() {
                    let token = &tokens[i];
                    if token == "--" {
                        i += 1;
                        break;
                    }
                    if !token.starts_with('-') || token == "-" {
                        break;
                    }
                    i += 1;
                    if matches!(
                        token.as_str(),
                        "-u" | "-g"
                            | "-C"
                            | "-p"
                            | "-h"
                            | "-r"
                            | "-t"
                            | "-U"
                            | "-T"
                            | "--user"
                            | "--group"
                            | "--close-from"
                            | "--prompt"
                            | "--host"
                            | "--role"
                            | "--type"
                            | "--other-user"
                            | "--command-timeout"
                    ) && i < tokens.len()
                    {
                        i += 1;
                    }
                }
                tokens = &tokens[i.min(tokens.len())..];
            }
            "env" => {
                tokens = &tokens[1..];
                while let Some(token) = tokens.first() {
                    if token == "--" {
                        tokens = &tokens[1..];
                        break;
                    }
                    if matches!(token.as_str(), "-u" | "-C" | "-S") {
                        tokens = &tokens[1..];
                        if !tokens.is_empty() {
                            tokens = &tokens[1..];
                        }
                    } else if token.starts_with('-') || is_env_assignment(token) {
                        tokens = &tokens[1..];
                    } else {
                        break;
                    }
                }
            }
            "command" | "builtin" | "exec" | "nohup" | "time" => {
                tokens = &tokens[1..];
                while tokens.first().is_some_and(|token| token.starts_with('-')) {
                    tokens = &tokens[1..];
                }
            }
            _ => return tokens,
        }
    }
}

fn is_recursive_rm_flag(arg: &str) -> bool {
    arg == "--recursive"
        || (!arg.starts_with("--")
            && arg.starts_with('-')
            && arg[1..].chars().any(|c| matches!(c, 'r' | 'R')))
}

fn is_raw_block_device(path: &str) -> bool {
    path.starts_with("/dev/")
        && !matches!(
            path,
            "/dev/null" | "/dev/stdout" | "/dev/stderr" | "/dev/zero"
        )
}

fn analyze_segment(segment: &str, depth: u8, found: &mut Vec<DangerKind>) {
    if depth > 4 {
        return;
    }
    let tokens: Vec<String> = shell_words::split(segment)
        .unwrap_or_else(|_| segment.split_whitespace().map(str::to_owned).collect());
    let tokens = strip_wrappers(&tokens);
    let Some(first) = tokens.first() else {
        return;
    };
    let name = command_name(first);
    let args = &tokens[1..];
    let mut add = |kind: DangerKind| {
        if !found.contains(&kind) {
            found.push(kind);
        }
    };

    if name == "rm" {
        if args
            .iter()
            .take_while(|arg| arg.as_str() != "--")
            .any(|arg| is_recursive_rm_flag(arg))
        {
            add(DangerKind::RecursiveDelete);
        }
    } else if name == "mkfs" || name.starts_with("mkfs.") || name == "wipefs" {
        add(DangerKind::FilesystemWipe);
    } else if name == "dd" {
        if args
            .iter()
            .any(|arg| arg.strip_prefix("of=").is_some_and(is_raw_block_device))
        {
            add(DangerKind::RawDiskWrite);
        }
    } else if matches!(name, "reboot" | "poweroff" | "halt") {
        add(DangerKind::PowerState);
    } else if name == "shutdown" {
        if !args
            .iter()
            .any(|arg| matches!(arg.as_str(), "-c" | "--cancel"))
        {
            add(DangerKind::PowerState);
        }
    } else if matches!(name, "init" | "telinit") {
        if args
            .first()
            .is_some_and(|arg| matches!(arg.as_str(), "0" | "6"))
        {
            add(DangerKind::PowerState);
        }
    } else if name == "systemctl" {
        if args
            .iter()
            .find(|arg| !arg.starts_with('-'))
            .is_some_and(|verb| {
                matches!(
                    verb.as_str(),
                    "poweroff" | "reboot" | "halt" | "kexec" | "soft-reboot"
                )
            })
        {
            add(DangerKind::PowerState);
        }
    } else if matches!(name, "sh" | "bash" | "zsh" | "dash" | "ksh") {
        for (index, arg) in args.iter().enumerate() {
            if arg.starts_with('-')
                && !arg.starts_with("--")
                && arg[1..].chars().any(|c| c == 'c')
                && let Some(inner) = args.get(index + 1)
            {
                analyze_command(inner, depth + 1, found);
            }
        }
    }
}

fn analyze_command(command: &str, depth: u8, found: &mut Vec<DangerKind>) {
    for segment in command_segments(command) {
        analyze_segment(&segment, depth, found);
    }
}

/// Summarises the high-confidence destructive shapes in `command`, if any.
fn dangerous_command_kinds(command: &str) -> Vec<DangerKind> {
    let mut found = Vec::new();
    analyze_command(command, 0, &mut found);
    found
}

/// Adds the danger summary to a confirmation body.
fn confirmation_body_with_danger(
    target_count: usize,
    production_count: usize,
    kinds: &[DangerKind],
) -> String {
    let mut body = confirmation_body(target_count, production_count);
    if !kinds.is_empty() {
        body.push_str("\n\n");
        body.push_str(&i18n_f(
            "This command looks dangerous: {}",
            &[&danger_reasons_text(kinds)],
        ));
    }
    body
}

/// The bytes fed to a terminal: the command plus one Enter unless it already
/// ends with a newline.
fn command_to_send(command: &str) -> String {
    if command.ends_with('\n') {
        command.to_owned()
    } else {
        format!("{command}\n")
    }
}

/// Confirmation body naming the target count and production count.
fn confirmation_body(target_count: usize, production_count: usize) -> String {
    let count = u32::try_from(target_count).unwrap_or(u32::MAX);
    let mut body = ni18n_f(
        "The command will be sent to {} session.",
        "The command will be sent to {} sessions.",
        count,
        &[&target_count.to_string()],
    );
    if production_count > 0 {
        body.push_str("\n\n");
        body.push_str(&i18n_f(
            "{} of them are production sessions.",
            &[&production_count.to_string()],
        ));
    }
    body
}

/// Toast text after delivery; never implies the remote command succeeded.
fn sent_message(session_count: usize) -> String {
    let count = u32::try_from(session_count).unwrap_or(u32::MAX);
    ni18n_f(
        "Sent to {} session",
        "Sent to {} sessions",
        count,
        &[&session_count.to_string()],
    )
}

/// Builds the target entry for a live, terminal-backed session.
fn target_for(notebook: &TerminalNotebook, id: Uuid) -> Option<SendCommandTarget> {
    let terminal = notebook.get_terminal(id)?;
    let info = notebook.get_session_info(id)?;
    let name = notebook.shown_session_name(id).unwrap_or(info.name);
    Some(SendCommandTarget {
        id,
        name,
        production: terminal.has_css_class(crate::environment_ui::PRODUCTION_CSS_CLASS),
    })
}

fn target_still_live(notebook: &TerminalNotebook, id: Uuid) -> bool {
    !notebook.is_session_disconnected(id) && notebook.get_terminal(id).is_some()
}

/// Every live terminal-backed session, tabbed ones first in tab order and any
/// split guests or detached sessions after them by name.
///
/// Embedded RDP/VNC/SPICE viewers have no VTE terminal and are left out, as are
/// disconnected transcripts.
fn eligible_targets(notebook: &TerminalNotebook) -> Vec<SendCommandTarget> {
    let live: HashSet<Uuid> = notebook
        .live_sessions()
        .into_iter()
        .map(|session| session.id)
        .collect();
    let mut seen = HashSet::new();
    let mut targets = Vec::new();
    for id in notebook.ordered_session_ids() {
        if live.contains(&id)
            && let Some(target) = target_for(notebook, id)
        {
            seen.insert(id);
            targets.push(target);
        }
    }
    let mut rest: Vec<SendCommandTarget> = live
        .iter()
        .filter(|id| !seen.contains(id))
        .filter_map(|id| target_for(notebook, *id))
        .collect();
    rest.sort_by_cached_key(|target| (target.name.to_lowercase(), target.id));
    targets.extend(rest);
    targets
}

/// One checklist row: checkbox, session name, protocol (and detached note) and
/// a visible Production marker when applicable.
fn session_row(
    notebook: &TerminalNotebook,
    target: &SendCommandTarget,
) -> (adw::ActionRow, gtk4::CheckButton) {
    let check = gtk4::CheckButton::new();
    check.set_valign(gtk4::Align::Center);
    check.update_property(&[gtk4::accessible::Property::Label(&target.name)]);

    let info = notebook.get_session_info(target.id);
    let protocol = info
        .as_ref()
        .map_or_else(String::new, |s| s.protocol.to_uppercase());
    let subtitle = if notebook.is_detached(target.id) {
        i18n_f("{} — in a separate window", &[&protocol])
    } else {
        protocol
    };

    let row = adw::ActionRow::builder()
        .title(&target.name)
        .use_markup(false)
        .activatable(true)
        .build();
    if !subtitle.is_empty() {
        row.set_subtitle(&subtitle);
    }
    if target.production {
        let marker = gtk4::Label::builder()
            .label(i18n("Production"))
            .css_classes(["caption-heading", "error"])
            .build();
        row.add_suffix(&marker);
    }
    row.add_prefix(&check);
    row.set_activatable_widget(Some(&check));
    (row, check)
}

/// Shows the checklist dialog. Session targets are snapshotted when it opens.
fn show_send_command_dialog(window: &adw::ApplicationWindow, notebook: &SharedNotebook) {
    let dialog = adw::Dialog::builder()
        .title(i18n("Send Command"))
        .content_width(520)
        .content_height(480)
        .build();

    let header = adw::HeaderBar::new();
    let cancel_btn = gtk4::Button::with_label(&i18n("Cancel"));
    let send_btn = gtk4::Button::with_label(&i18n("Send"));
    send_btn.add_css_class("suggested-action");
    send_btn.set_sensitive(false);
    header.pack_start(&cancel_btn);
    header.pack_end(&send_btn);

    let page = adw::PreferencesPage::new();

    let command_group = adw::PreferencesGroup::new();
    let command_row = adw::EntryRow::builder()
        .title(i18n("Command"))
        .use_markup(false)
        .build();
    command_group.add(&command_row);
    let warning_row = adw::ActionRow::builder()
        .title(i18n("This command looks dangerous"))
        .use_markup(false)
        .activatable(false)
        .visible(false)
        .build();
    let warning_icon = gtk4::Image::from_icon_name("dialog-warning-symbolic");
    warning_icon.set_valign(gtk4::Align::Center);
    warning_row.add_prefix(&warning_icon);
    command_group.add(&warning_row);
    page.add(&command_group);

    let sessions_group = adw::PreferencesGroup::builder()
        .title(i18n("Sessions"))
        .build();
    let targets = eligible_targets(notebook);
    let mut checks: Vec<(SendCommandTarget, gtk4::CheckButton)> = Vec::with_capacity(targets.len());
    if targets.is_empty() {
        let empty_row = adw::ActionRow::builder()
            .title(i18n("No active sessions"))
            .use_markup(false)
            .build();
        empty_row.set_sensitive(false);
        sessions_group.add(&empty_row);
    } else {
        for target in targets {
            let (row, check) = session_row(notebook, &target);
            sessions_group.add(&row);
            checks.push((target, check));
        }
    }
    page.add(&sessions_group);

    let toolbar_view = adw::ToolbarView::new();
    toolbar_view.add_top_bar(&header);
    toolbar_view.set_content(Some(&page));
    dialog.set_child(Some(&toolbar_view));

    let checks = Rc::new(checks);
    let update_send: Rc<dyn Fn()> = Rc::new({
        let send_btn = send_btn.clone();
        let command_row = command_row.clone();
        let warning_row = warning_row.clone();
        let checks = Rc::clone(&checks);
        move || {
            let command = command_row.text();
            let kinds = dangerous_command_kinds(&command);
            if kinds.is_empty() {
                warning_row.set_visible(false);
            } else {
                warning_row.set_subtitle(&danger_reasons_text(&kinds));
                warning_row.set_visible(true);
            }
            send_btn.set_sensitive(
                !command.trim().is_empty() && checks.iter().any(|(_, check)| check.is_active()),
            );
        }
    });
    update_send();
    command_row.connect_changed({
        let update_send = Rc::clone(&update_send);
        move |_| update_send()
    });
    for (_, check) in checks.iter() {
        let update_send = Rc::clone(&update_send);
        check.connect_toggled(move |_| update_send());
    }

    cancel_btn.connect_clicked({
        let dialog = dialog.downgrade();
        move |_| {
            if let Some(dialog) = dialog.upgrade() {
                dialog.close();
            }
        }
    });

    send_btn.connect_clicked({
        let dialog = dialog.downgrade();
        let window_weak = window.downgrade();
        let notebook = notebook.clone();
        let command_row = command_row.clone();
        let checks = Rc::clone(&checks);
        move |_| {
            let raw = command_row.text().to_string();
            if raw.trim().is_empty() {
                return;
            }
            let Some(dialog) = dialog.upgrade() else {
                return;
            };
            let Some(window) = window_weak.upgrade() else {
                return;
            };
            let selected: Vec<SendCommandTarget> = checks
                .iter()
                .filter(|(_, check)| check.is_active())
                .map(|(target, _)| target.clone())
                .filter(|target| target_still_live(&notebook, target.id))
                .collect();
            if selected.is_empty() {
                crate::toast::show_toast_on_window(
                    &window,
                    &i18n("No active sessions"),
                    crate::toast::ToastType::Warning,
                );
                return;
            }
            let payload = command_to_send(&raw);
            let production = selected.iter().filter(|target| target.production).count();
            let kinds = dangerous_command_kinds(&raw);
            if needs_confirmation(selected.len(), production, !kinds.is_empty()) {
                confirm_and_send(&dialog, &window, &notebook, &raw, selected, payload, kinds);
            } else {
                send_to_targets(&notebook, &window, &selected, &payload, false);
                dialog.close();
            }
        }
    });

    dialog.present(Some(window));
}

/// Asks for confirmation with the exact command and target list visible, then
/// sends and closes the checklist dialog only when accepted.
fn confirm_and_send(
    dialog: &adw::Dialog,
    window: &adw::ApplicationWindow,
    notebook: &SharedNotebook,
    command: &str,
    targets: Vec<SendCommandTarget>,
    payload: String,
    kinds: Vec<DangerKind>,
) {
    let production = targets.iter().filter(|target| target.production).count();
    let heading = if kinds.is_empty() {
        i18n("Send Command")
    } else {
        i18n("Send Dangerous Command?")
    };
    let confirm = adw::AlertDialog::new(
        Some(&heading),
        Some(&confirmation_body_with_danger(
            targets.len(),
            production,
            &kinds,
        )),
    );
    let dangerous = !kinds.is_empty();

    let command_view = gtk4::Label::builder()
        .label(command)
        .xalign(0.0)
        .selectable(true)
        .wrap(true)
        .wrap_mode(gtk4::pango::WrapMode::WordChar)
        .css_classes(["monospace"])
        .margin_top(6)
        .margin_bottom(6)
        .margin_start(12)
        .margin_end(12)
        .build();
    command_view.update_property(&[gtk4::accessible::Property::Label(&i18n("Command"))]);
    let target_names = targets
        .iter()
        .map(SendCommandTarget::confirmation_label)
        .collect::<Vec<_>>()
        .join("\n");
    let targets_view = gtk4::Label::builder()
        .label(&target_names)
        .xalign(0.0)
        .yalign(0.0)
        .selectable(true)
        .wrap(true)
        .wrap_mode(gtk4::pango::WrapMode::WordChar)
        .margin_top(6)
        .margin_bottom(6)
        .margin_start(12)
        .margin_end(12)
        .build();
    targets_view.update_property(&[gtk4::accessible::Property::Label(&i18n("Sessions"))]);
    let details = gtk4::Box::new(Orientation::Vertical, 6);
    details.append(&command_view);
    details.append(&gtk4::Separator::new(Orientation::Horizontal));
    details.append(&targets_view);
    confirm.set_extra_child(Some(
        &gtk4::ScrolledWindow::builder()
            .hscrollbar_policy(gtk4::PolicyType::Never)
            .min_content_width(320)
            .max_content_width(520)
            .propagate_natural_height(true)
            .max_content_height(240)
            .child(&details)
            .css_classes(["card"])
            .build(),
    ));
    confirm.add_response("cancel", &i18n("Cancel"));
    confirm.add_response("send", &i18n("Send"));
    confirm.set_response_appearance("send", adw::ResponseAppearance::Destructive);
    confirm.set_default_response(Some("cancel"));
    confirm.set_close_response("cancel");

    let checklist = dialog.downgrade();
    let window_weak = window.downgrade();
    let notebook = notebook.clone();
    let pending = RefCell::new(Some((targets, payload)));
    confirm.connect_response(None, move |_, response| {
        if response != "send" {
            return;
        }
        let Some((targets, payload)) = pending.borrow_mut().take() else {
            return;
        };
        let Some(window) = window_weak.upgrade() else {
            return;
        };
        send_to_targets(&notebook, &window, &targets, &payload, dangerous);
        if let Some(checklist) = checklist.upgrade() {
            checklist.close();
        }
    });
    confirm.present(Some(dialog));
}

/// Delivers `payload` once to every target that still has a terminal and
/// reports how many sessions were written to, never execution success.
fn send_to_targets(
    notebook: &SharedNotebook,
    window: &adw::ApplicationWindow,
    targets: &[SendCommandTarget],
    payload: &str,
    dangerous: bool,
) {
    let mut delivered = 0usize;
    for target in targets {
        if target_still_live(notebook, target.id) {
            notebook.send_text_to_session(target.id, payload);
            delivered += 1;
        }
    }
    if delivered == 0 {
        crate::toast::show_toast_on_window(
            window,
            &i18n("No active sessions"),
            crate::toast::ToastType::Warning,
        );
        return;
    }
    let message = sent_message(delivered);
    let toast_type = if dangerous {
        crate::toast::ToastType::Warning
    } else {
        crate::toast::ToastType::Info
    };
    crate::toast::show_toast_on_window(window, &message, toast_type);
    if dangerous {
        send_danger_notification(window, &message);
    }
}

/// Sends a desktop notification for a confirmed dangerous send: the command
/// text stays out (it may contain secrets), only the delivery count shows.
fn send_danger_notification(window: &adw::ApplicationWindow, message: &str) {
    if crate::app_lock::is_locked() {
        return;
    }
    let Some(app) = window.application() else {
        return;
    };
    let notification = gio::Notification::new(&i18n("Dangerous command sent"));
    notification.set_body(Some(message));
    notification.set_icon(&gio::ThemedIcon::new("dialog-warning-symbolic"));
    app.send_notification(Some("send-command-danger"), &notification);
}

#[cfg(test)]
mod tests {
    use super::{
        DangerKind, SendCommandTarget, command_to_send, confirmation_body,
        confirmation_body_with_danger, danger_reasons_text, dangerous_command_kinds,
        needs_confirmation, sent_message,
    };

    #[test]
    fn confirmation_covers_multi_target_production_and_danger() {
        assert!(!needs_confirmation(0, 0, false));
        assert!(!needs_confirmation(1, 0, false));
        assert!(needs_confirmation(2, 0, false));
        assert!(needs_confirmation(1, 1, false));
        assert!(needs_confirmation(2, 1, false));
        assert!(needs_confirmation(1, 0, true));
    }

    #[test]
    fn command_gets_one_trailing_newline() {
        assert_eq!(command_to_send("ls"), "ls\n");
        assert_eq!(command_to_send("ls\n"), "ls\n");
        assert_eq!(command_to_send("echo a\necho b"), "echo a\necho b\n");
    }

    #[test]
    fn confirmation_body_counts_targets_and_names_production() {
        let body = confirmation_body(2, 1);
        assert!(body.contains("2 sessions"), "{body}");
        assert!(
            body.contains("1 of them are production sessions."),
            "{body}"
        );
        let without = confirmation_body(2, 0);
        assert!(!without.contains("production"), "{without}");
    }

    #[test]
    fn sent_message_reports_delivery_count() {
        assert_eq!(sent_message(1), "Sent to 1 session");
        assert_eq!(sent_message(3), "Sent to 3 sessions");
    }

    #[test]
    fn confirmation_label_marks_production() {
        let plain = SendCommandTarget {
            id: uuid::Uuid::nil(),
            name: "web-1".to_owned(),
            production: false,
        };
        let prod = SendCommandTarget {
            production: true,
            ..plain.clone()
        };
        assert_eq!(plain.confirmation_label(), "web-1");
        assert_eq!(prod.confirmation_label(), "web-1 (Production)");
    }

    #[test]
    fn dangerous_commands_are_flagged_with_reasons() {
        for (command, expected) in [
            ("rm -rf /", DangerKind::RecursiveDelete),
            ("/bin/rm -fr /tmp/work", DangerKind::RecursiveDelete),
            ("ls && rm -R build", DangerKind::RecursiveDelete),
            ("sudo -u root rm -rf /var", DangerKind::RecursiveDelete),
            ("env -u FOO rm -rf /srv", DangerKind::RecursiveDelete),
            ("mkfs.ext4 /dev/sdb1", DangerKind::FilesystemWipe),
            ("wipefs -a /dev/sdb", DangerKind::FilesystemWipe),
            ("dd if=/dev/zero of=/dev/sda", DangerKind::RawDiskWrite),
            ("shutdown -h now", DangerKind::PowerState),
            ("systemctl --no-block reboot", DangerKind::PowerState),
            ("init 0", DangerKind::PowerState),
            ("sh -c 'reboot'", DangerKind::PowerState),
            (
                "bash -lc \"dd if=/dev/zero of=/dev/nvme0n1\"",
                DangerKind::RawDiskWrite,
            ),
        ] {
            let kinds = dangerous_command_kinds(command);
            assert!(kinds.contains(&expected), "{command:?} gave {kinds:?}");
        }
    }

    #[test]
    fn harmless_and_quoted_commands_are_not_flagged() {
        for command in [
            "rm file.txt",
            "rm -f file.txt",
            "echo 'rm -rf /'",
            "printf '%s' \"shutdown -h now\"",
            "ls; echo reboot",
            "dd if=/etc/hosts of=/dev/null",
            "dd if=/etc/hosts of=/tmp/copy",
            "shutdown -c",
            "systemctl status nginx",
            "cat /dev/sda",
        ] {
            let kinds = dangerous_command_kinds(command);
            assert!(kinds.is_empty(), "{command:?} gave {kinds:?}");
        }
    }

    #[test]
    fn danger_summary_is_added_to_the_confirmation_body() {
        let kinds = dangerous_command_kinds("rm -rf /");
        let body = confirmation_body_with_danger(2, 1, &kinds);
        assert!(body.contains("2 sessions"), "{body}");
        assert!(
            body.contains("This command looks dangerous: recursive file deletion"),
            "{body}"
        );
        assert!(!danger_reasons_text(&kinds).is_empty());
    }
}
