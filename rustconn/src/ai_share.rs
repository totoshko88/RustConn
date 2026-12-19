//! What AI assistants may do through RustConn, and the record of what they did.
//!
//! The window serves the local socket of [`rustconn_core::terminal_share`]
//! while it runs; `rustconn-cli mcp` talks to it. Through it:
//!
//! - **Share with AI Assistant ▸ Read Only** or **Read and Write** in a terminal
//!   tab's menu lets the server list the tab and read its last lines. A tab
//!   that is not shared is never listed, read or typed into.
//! - In a tab shared with **Read and Write** the server may type. The first
//!   time, the window shows what it wants to type and asks: **Allow Once**, or
//!   **Allow Until Sharing Stops** for the rest of that share.
//! - Before the server opens a connection or runs a command, the window asks
//!   (the MCP client's own dialog is only the fallback when no window runs).
//!
//! Every share, answer and keystroke batch goes to the activity record: kept
//! in memory for **AI Assistant Activity**, and appended to
//! `ai-activity.log` in the configuration directory.
//!
//! The shares belong to the application, not to one window, so a tab keeps its
//! share when it moves to a window of its own; every window that shows shared
//! tabs subscribes to refresh their marks.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::io::Write as _;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::SyncSender;
use std::time::Duration;

use adw::prelude::*;
use gtk4::{gio, glib};
use libadwaita as adw;
use rustconn_core::terminal_share::{
    self, ConfirmAction, DEFAULT_LINES, Request, Response, Server, SharedTerminal,
    USER_ANSWER_TIMEOUT, last_lines,
};
use uuid::Uuid;
use vte4::Terminal;
use vte4::prelude::*;

use crate::i18n::{i18n, i18n_f};

/// How long a socket thread waits for the window to answer a request that
/// asks the user nothing.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(4);
/// Entries the activity record keeps in memory.
const ACTIVITY_KEPT: usize = 500;
/// Size past which `ai-activity.log` is moved to `ai-activity.log.1`.
const ACTIVITY_FILE_MAX: u64 = 1024 * 1024;
/// Characters of typed text an activity entry shows.
const ACTIVITY_TEXT_MAX: usize = 300;

struct Entry {
    id: Uuid,
    connection: Option<Uuid>,
    name: String,
    protocol: String,
    writable: bool,
    /// The user chose **Allow Until Sharing Stops** for this share.
    typing_allowed: bool,
    terminal: glib::WeakRef<Terminal>,
}

/// Called with a session, and its saved connection if it has one, whenever
/// the session is shared, changes permission or stops being shared.
type Listener = Box<dyn Fn(Uuid, Option<Uuid>)>;
/// Where a request's answer goes; it is sent once.
type Reply = Rc<RefCell<Option<SyncSender<Response>>>>;

thread_local! {
    static SHARED: RefCell<Vec<Entry>> = const { RefCell::new(Vec::new()) };
    static SERVER: RefCell<Option<Server>> = const { RefCell::new(None) };
    static LISTENERS: RefCell<Vec<Listener>> = const { RefCell::new(Vec::new()) };
    static ACTIVITY: RefCell<VecDeque<String>> = const { RefCell::new(VecDeque::new()) };
}

/// How the session's terminal is shared: `Some(true)` with **Read and
/// Write**, `Some(false)` read-only, `None` not at all.
#[must_use]
pub fn access(session: Uuid) -> Option<bool> {
    SHARED.with_borrow(|shared| {
        shared
            .iter()
            .find(|entry| entry.id == session)
            .map(|entry| entry.writable)
    })
}

/// How the sessions of a saved connection are shared, the widest one winning:
/// `Some(true)` when one of them is **Read and Write**.
#[must_use]
pub fn connection_access(connection: Uuid) -> Option<bool> {
    SHARED.with_borrow(|shared| {
        shared
            .iter()
            .filter(|entry| entry.connection == Some(connection))
            .map(|entry| entry.writable)
            .max()
    })
}

/// Calls `on_change` with a session and its saved connection whenever the
/// session is shared, changes permission or stops being shared, so a window
/// can refresh that tab's mark and the sidebar its row.
pub fn subscribe(on_change: impl Fn(Uuid, Option<Uuid>) + 'static) {
    LISTENERS.with_borrow_mut(|listeners| listeners.push(Box::new(on_change)));
}

fn changed(session: Uuid, connection: Option<Uuid>) {
    LISTENERS.with_borrow(|listeners| {
        for listener in listeners {
            listener(session, connection);
        }
    });
}

/// Starts serving the socket, once; the window calls it at startup so the MCP
/// server can ask the user before it opens or runs anything.
pub fn start() {
    if let Err(e) = ensure_server() {
        tracing::warn!(%e, "AI assistants: the local socket cannot be served");
    }
}

/// Shares a terminal, read-only or with `writable` typing too. Sharing a
/// shared terminal again changes its permission, and typing is asked about
/// again.
///
/// # Errors
///
/// A message for the user when the socket cannot be served.
pub fn share(
    session: Uuid,
    connection: Option<Uuid>,
    name: &str,
    protocol: &str,
    terminal: &Terminal,
    writable: bool,
) -> Result<(), String> {
    ensure_server()?;
    SHARED.with_borrow_mut(|shared| {
        if let Some(entry) = shared.iter_mut().find(|entry| entry.id == session) {
            entry.writable = writable;
            entry.typing_allowed = false;
        } else {
            shared.push(Entry {
                id: session,
                connection,
                name: name.to_string(),
                protocol: protocol.to_string(),
                writable,
                typing_allowed: false,
                terminal: terminal.downgrade(),
            });
        }
    });
    record(&if writable {
        i18n_f("Shared “{}” with Read and Write", &[name])
    } else {
        i18n_f("Shared “{}” read-only", &[name])
    });
    changed(session, connection);
    Ok(())
}

/// Stops sharing a terminal.
pub fn unshare(session: Uuid) {
    let removed = SHARED.with_borrow_mut(|shared| {
        let at = shared.iter().position(|entry| entry.id == session)?;
        Some(shared.remove(at))
    });
    if let Some(entry) = removed {
        record(&i18n_f("Stopped sharing “{}”", &[&entry.name]));
        changed(session, entry.connection);
    }
}

/// Starts the socket server unless it runs. Requests from its threads come to
/// the main loop, which alone may touch the terminals and show dialogs.
fn ensure_server() -> Result<(), String> {
    if SERVER.with_borrow(Option::is_some) {
        return Ok(());
    }
    let path = terminal_share::socket_path(rustconn_core::config::config_dir_override().as_deref())
        .map_err(|e| e.to_string())?;
    let (sender, receiver) = async_channel::unbounded::<(Request, SyncSender<Response>)>();
    let handler: terminal_share::Handler = Arc::new(move |request| {
        let wait = if request.may_ask_user() {
            USER_ANSWER_TIMEOUT + ANSWER_TIMEOUT
        } else {
            ANSWER_TIMEOUT
        };
        let (reply, answer) = std::sync::mpsc::sync_channel(1);
        if sender.send_blocking((request, reply)).is_err() {
            return Response::Error {
                message: "RustConn is closing".to_string(),
            };
        }
        answer
            .recv_timeout(wait)
            .unwrap_or_else(|_| Response::Error {
                message: "RustConn did not answer in time".to_string(),
            })
    });
    let server = Server::start(path, handler).map_err(|e| e.to_string())?;
    tracing::info!(socket = %server.path().display(), "serving AI assistants");
    glib::spawn_future_local(async move {
        while let Ok((request, reply)) = receiver.recv().await {
            handle(request, Rc::new(RefCell::new(Some(reply))));
        }
    });
    SERVER.with_borrow_mut(|slot| *slot = Some(server));
    Ok(())
}

fn answer(reply: &Reply, response: Response) {
    if let Some(reply) = reply.borrow_mut().take() {
        let _ = reply.send(response);
    }
}

fn error(reply: &Reply, message: String) {
    answer(reply, Response::Error { message });
}

/// Answers a request, at once or once the user has. Entries whose terminal is
/// gone (the tab closed) are dropped first.
fn handle(request: Request, reply: Reply) {
    let gone: Vec<Uuid> = SHARED.with_borrow(|shared| {
        shared
            .iter()
            .filter(|entry| entry.terminal.upgrade().is_none())
            .map(|entry| entry.id)
            .collect()
    });
    for session in gone {
        unshare(session);
    }
    match request {
        Request::List => answer(
            &reply,
            Response::Terminals {
                terminals: SHARED
                    .with_borrow(|shared| shared.iter().map(Entry::describe).collect()),
            },
        ),
        Request::Read { session, lines } => {
            answer(&reply, read(&session, lines.unwrap_or(DEFAULT_LINES)));
        }
        Request::Send { session, text } => send(&session, text, reply),
        Request::Confirm { action } => confirm(&action, reply),
    }
}

impl Entry {
    fn describe(&self) -> SharedTerminal {
        SharedTerminal {
            id: self.id.to_string(),
            name: self.name.clone(),
            protocol: self.protocol.clone(),
            writable: self.writable,
        }
    }
}

/// The shared terminal named `session` (its id, or its tab name when only one
/// shared tab has it), described and alive, or a message for the assistant.
fn find(session: &str) -> Result<(Uuid, SharedTerminal, Terminal), String> {
    let found = SHARED.with_borrow(|shared| {
        let by_id: Vec<&Entry> = shared
            .iter()
            .filter(|entry| entry.id.to_string() == session)
            .collect();
        let matches = if by_id.is_empty() {
            shared
                .iter()
                .filter(|entry| entry.name.eq_ignore_ascii_case(session))
                .collect()
        } else {
            by_id
        };
        match matches.as_slice() {
            [entry] => Ok((entry.id, entry.describe(), entry.terminal.upgrade())),
            [] => Err(format!("No shared terminal is called {session}")),
            _ => Err(format!(
                "Several shared terminals are called {session}; name one by its id"
            )),
        }
    });
    match found {
        Ok((id, info, Some(terminal))) => Ok((id, info, terminal)),
        Ok((_, _, None)) => Err(format!("The terminal {session} has closed")),
        Err(message) => Err(message),
    }
}

/// The last `lines` lines of the shared terminal named `session`.
fn read(session: &str, lines: u32) -> Response {
    let (_, terminal_info, terminal) = match find(session) {
        Ok(found) => found,
        Err(message) => return Response::Error { message },
    };
    match buffer_text(&terminal) {
        Ok(text) => {
            let (text, lines) = last_lines(&text, lines);
            Response::Text {
                terminal: terminal_info,
                text,
                lines,
            }
        }
        Err(e) => Response::Error {
            message: format!("Could not read the terminal: {e}"),
        },
    }
}

/// Types `text` into the shared terminal named `session`, which the user
/// shared with **Read and Write**, as keystrokes go: to the program running in
/// it, not to the screen. Unless the user already allowed it for this share,
/// the window shows the text and asks first.
fn send(session: &str, text: String, reply: Reply) {
    let (id, terminal_info, terminal) = match find(session) {
        Ok(found) => found,
        Err(message) => return error(&reply, message),
    };
    if !terminal_info.writable {
        return error(
            &reply,
            format!(
                "The user shared {} read-only. Ask them to choose Share with AI Assistant \
                 \u{25b8} Read and Write in the tab's menu",
                terminal_info.name
            ),
        );
    }
    if text.len() > terminal_share::MAX_SEND_BYTES {
        return error(
            &reply,
            format!(
                "At most {} bytes can be typed at once",
                terminal_share::MAX_SEND_BYTES
            ),
        );
    }
    let allowed = SHARED.with_borrow(|shared| {
        shared
            .iter()
            .any(|entry| entry.id == id && entry.typing_allowed)
    });
    if allowed {
        type_into(&terminal, &terminal_info, &text, &reply);
        return;
    }

    let name = terminal_info.name.clone();
    let dialog = adw::AlertDialog::new(
        Some(&i18n("Let the AI Assistant Type?")),
        Some(&i18n_f(
            "An AI assistant wants to type this into “{}”. It runs with the rights of that session.",
            &[&name],
        )),
    );
    dialog.set_extra_child(Some(&code_view(&visible_keys(&text))));
    dialog.add_response("deny", &i18n("Deny"));
    dialog.add_response("once", &i18n("Allow Once"));
    dialog.add_response("always", &i18n("Allow Until Sharing Stops"));
    dialog.set_response_appearance("once", adw::ResponseAppearance::Suggested);
    dialog.set_default_response(Some("deny"));
    dialog.set_close_response("deny");
    dialog.connect_response(None, move |_, response| {
        // The tab may have closed, or its permission changed, while asking.
        let still = find(&id.to_string())
            .ok()
            .filter(|(_, info, _)| info.writable);
        let Some((_, info, terminal)) = still.filter(|_| response != "deny") else {
            record(&i18n_f("Did not allow typing into “{}”", &[&name]));
            return error(&reply, format!("The user did not allow typing into {name}"));
        };
        if response == "always" {
            SHARED.with_borrow_mut(|shared| {
                if let Some(entry) = shared.iter_mut().find(|entry| entry.id == id) {
                    entry.typing_allowed = true;
                }
            });
            record(&i18n_f(
                "Allowed typing into “{}” until sharing stops",
                &[&name],
            ));
        }
        type_into(&terminal, &info, &text, &reply);
    });
    let parent = terminal.root().and_downcast::<gtk4::Window>();
    ask(&dialog, parent.as_ref());
}

fn type_into(terminal: &Terminal, info: &SharedTerminal, text: &str, reply: &Reply) {
    terminal.feed_child(text.as_bytes());
    record(&i18n_f(
        "Typed into “{}”: {}",
        &[&info.name, &one_line(&visible_keys(text))],
    ));
    answer(
        reply,
        Response::Sent {
            terminal: info.clone(),
        },
    );
}

/// Asks the user whether the MCP server may open a connection or run a command.
fn confirm(action: &ConfirmAction, reply: Reply) {
    let (body, code, verb, destructive, what) = match action {
        ConfirmAction::Open { name, detail } => (
            i18n_f("An AI assistant wants to open “{}” ({}).", &[name, detail]),
            None,
            i18n("Open"),
            false,
            name.clone(),
        ),
        ConfirmAction::Run { command, hosts } => (
            i18n_f(
                "An AI assistant wants to run this command on {}:",
                &[&hosts.join(", ")],
            ),
            Some(command.clone()),
            i18n("Run"),
            true,
            format!("{command} @ {}", hosts.join(", ")),
        ),
    };
    let dialog = adw::AlertDialog::new(Some(&i18n("Allow the AI Assistant?")), Some(&body));
    if let Some(code) = code {
        dialog.set_extra_child(Some(&code_view(&code)));
    }
    dialog.add_response("deny", &i18n("Deny"));
    dialog.add_response("allow", &verb);
    dialog.set_response_appearance(
        "allow",
        if destructive {
            adw::ResponseAppearance::Destructive
        } else {
            adw::ResponseAppearance::Suggested
        },
    );
    dialog.set_default_response(Some("deny"));
    dialog.set_close_response("deny");
    dialog.connect_response(None, move |_, response| {
        let allowed = response == "allow";
        record(&if allowed {
            i18n_f("Allowed: {}", &[&what])
        } else {
            i18n_f("Did not allow: {}", &[&what])
        });
        answer(&reply, Response::Answer { allowed });
    });
    let parent = gio::Application::default()
        .and_downcast::<gtk4::Application>()
        .and_then(|app| {
            app.active_window()
                .or_else(|| app.windows().into_iter().next())
        });
    ask(&dialog, parent.as_ref());
}

/// Shows `dialog` over `parent`, raised, and answers no for the user once
/// [`USER_ANSWER_TIMEOUT`] has passed, before the waiting socket thread gives up.
fn ask(dialog: &adw::AlertDialog, parent: Option<&gtk4::Window>) {
    if let Some(parent) = parent {
        parent.present();
    }
    dialog.present(parent);
    let open = dialog.downgrade();
    glib::timeout_add_local_once(USER_ANSWER_TIMEOUT, move || {
        if let Some(dialog) = open.upgrade() {
            dialog.close();
        }
    });
}

/// A selectable, monospace, scrollable view of `text`.
fn code_view(text: &str) -> gtk4::Widget {
    let label = gtk4::Label::new(Some(text));
    label.set_selectable(true);
    label.set_wrap(true);
    label.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
    label.set_xalign(0.0);
    label.add_css_class("monospace");
    label.set_margin_top(8);
    label.set_margin_bottom(8);
    label.set_margin_start(10);
    label.set_margin_end(10);
    let scroller = gtk4::ScrolledWindow::new();
    scroller.set_child(Some(&label));
    scroller.set_propagate_natural_height(true);
    scroller.set_max_content_height(240);
    scroller.set_hscrollbar_policy(gtk4::PolicyType::Never);
    scroller.add_css_class("card");
    scroller.upcast()
}

/// `text` with its control keys made visible: Enter as `⏎` and a line break,
/// others as `^C`, `^D`, `^[`, `^?`.
fn visible_keys(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\r' | '\n' => out.push_str("⏎\n"),
            '\t' => out.push('\t'),
            c if u32::from(c) < 0x20 => {
                out.push('^');
                out.push(char::from_u32(u32::from(c) + 0x40).unwrap_or('?'));
            }
            '\u{7f}' => out.push_str("^?"),
            c => out.push(c),
        }
    }
    out
}

/// `text` on one line and at most [`ACTIVITY_TEXT_MAX`] characters.
fn one_line(text: &str) -> String {
    let flat = text.replace('\n', " ");
    let flat = flat.trim_end();
    if flat.chars().count() > ACTIVITY_TEXT_MAX {
        let cut: String = flat.chars().take(ACTIVITY_TEXT_MAX).collect();
        format!("{cut}…")
    } else {
        flat.to_string()
    }
}

/// Adds `what` to the activity record, with the time.
fn record(what: &str) {
    let time = glib::DateTime::now_local()
        .and_then(|now| now.format("%Y-%m-%d %H:%M:%S"))
        .map(|time| time.to_string())
        .unwrap_or_default();
    let line = format!("{time}  {what}");
    ACTIVITY.with_borrow_mut(|activity| {
        if activity.len() == ACTIVITY_KEPT {
            activity.pop_front();
        }
        activity.push_back(line.clone());
    });
    if let Some(path) = activity_file()
        && let Err(e) = append(&path, &line)
    {
        tracing::warn!(%e, path = %path.display(), "AI activity: not written to the file");
    }
}

/// `ai-activity.log` in the configuration directory.
fn activity_file() -> Option<PathBuf> {
    rustconn_core::config::rustconn_config_dir().map(|dir| dir.join("ai-activity.log"))
}

fn append(path: &std::path::Path, line: &str) -> std::io::Result<()> {
    if std::fs::metadata(path).is_ok_and(|meta| meta.len() > ACTIVITY_FILE_MAX) {
        std::fs::rename(path, path.with_extension("log.1"))?;
    }
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(path)?;
    writeln!(file, "{line}")
}

/// **AI Assistant Activity**: what AI assistants did through RustConn since it
/// started, newest last, and where the full record is kept.
pub fn show_activity(parent: &impl IsA<gtk4::Widget>) {
    let lines: Vec<String> = ACTIVITY.with_borrow(|activity| activity.iter().cloned().collect());
    let text = if lines.is_empty() {
        i18n("Nothing yet.")
    } else {
        lines.join("\n")
    };
    let body = activity_file().map_or_else(
        || i18n("What AI assistants did through RustConn since it started, newest last."),
        |path| {
            i18n_f(
                "What AI assistants did through RustConn since it started, newest last. The full record is in {}.",
                &[&path.display().to_string()],
            )
        },
    );
    let dialog = adw::AlertDialog::new(Some(&i18n("AI Assistant Activity")), Some(&body));
    dialog.set_extra_child(Some(&code_view(&text)));
    dialog.add_response("close", &i18n("Close"));
    dialog.set_close_response("close");
    dialog.present(Some(parent));
}

/// The whole buffer, scrollback and screen, as plain text. Read the way
/// **Save Output** reads it, so rows VTE has dropped from the scrollback do not
/// shift what comes back.
fn buffer_text(terminal: &Terminal) -> Result<String, glib::Error> {
    let stream = gio::MemoryOutputStream::new_resizable();
    terminal.write_contents_sync(&stream, vte4::WriteFlags::Default, gio::Cancellable::NONE)?;
    stream.close(gio::Cancellable::NONE)?;
    let bytes = stream.steal_as_bytes();
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

#[cfg(test)]
mod tests {
    use super::{one_line, visible_keys};

    #[test]
    fn control_keys_are_shown_not_hidden() {
        assert_eq!(visible_keys("ls -l\r"), "ls -l⏎\n");
        assert_eq!(visible_keys("\u{3}"), "^C");
        assert_eq!(visible_keys("\u{1b}:wq\r"), "^[:wq⏎\n");
        assert_eq!(visible_keys("x\u{7f}"), "x^?");
    }

    #[test]
    fn an_activity_entry_stays_on_one_line() {
        assert_eq!(one_line("ls⏎\npwd⏎\n"), "ls⏎ pwd⏎");
        let long = "a".repeat(400);
        assert_eq!(one_line(&long).chars().count(), 301);
    }
}
