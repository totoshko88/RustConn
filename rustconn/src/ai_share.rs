//! Sharing terminal tabs with an AI assistant.
//!
//! **Share with AI Assistant ▸ Read Only** or **Read and Write** in a terminal
//! tab's menu adds the tab here. While at least one tab is shared, the window
//! serves the local socket of [`rustconn_core::terminal_share`], through which
//! `rustconn-cli mcp --allow-terminals` lists the shared tabs, reads their last
//! lines and, in a tab shared with **Read and Write** only, types into it. A tab
//! that is not shared is never listed, read or typed into, and the socket
//! closes when the last share ends.
//!
//! The shares belong to the application, not to one window, so a tab keeps its
//! share when it moves to a window of its own; every window that shows shared
//! tabs subscribes to refresh their indicator.

use std::cell::RefCell;
use std::sync::Arc;
use std::time::Duration;

use gtk4::prelude::*;
use gtk4::{gio, glib};
use rustconn_core::terminal_share::{
    self, DEFAULT_LINES, Request, Response, Server, SharedTerminal, last_lines,
};
use uuid::Uuid;
use vte4::Terminal;
use vte4::prelude::*;

/// How long the socket thread waits for the window to answer.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(4);

struct Entry {
    id: Uuid,
    name: String,
    protocol: String,
    writable: bool,
    terminal: glib::WeakRef<Terminal>,
}

type Listener = Box<dyn Fn(Uuid)>;

thread_local! {
    static SHARED: RefCell<Vec<Entry>> = const { RefCell::new(Vec::new()) };
    static SERVER: RefCell<Option<Server>> = const { RefCell::new(None) };
    static LISTENERS: RefCell<Vec<Listener>> = const { RefCell::new(Vec::new()) };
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

/// Calls `on_change` with a session's id whenever it is shared or stops being
/// shared, so a window can refresh that tab's indicator.
pub fn subscribe(on_change: impl Fn(Uuid) + 'static) {
    LISTENERS.with_borrow_mut(|listeners| listeners.push(Box::new(on_change)));
}

fn changed(session: Uuid) {
    LISTENERS.with_borrow(|listeners| {
        for listener in listeners {
            listener(session);
        }
    });
}

/// Shares a terminal, read-only or with `writable` typing too, and starts
/// serving the socket if it is the first. Sharing a shared terminal again
/// changes its permission.
///
/// # Errors
///
/// A message for the user when the socket cannot be served.
pub fn share(
    session: Uuid,
    name: &str,
    protocol: &str,
    terminal: &Terminal,
    writable: bool,
) -> Result<(), String> {
    let updated = SHARED.with_borrow_mut(|shared| {
        shared
            .iter_mut()
            .find(|entry| entry.id == session)
            .map(|entry| entry.writable = writable)
            .is_some()
    });
    if !updated {
        ensure_server()?;
        SHARED.with_borrow_mut(|shared| {
            shared.push(Entry {
                id: session,
                name: name.to_string(),
                protocol: protocol.to_string(),
                writable,
                terminal: terminal.downgrade(),
            });
        });
    }
    changed(session);
    Ok(())
}

/// Stops sharing a terminal; the socket closes with the last one.
pub fn unshare(session: Uuid) {
    let was_shared = SHARED.with_borrow_mut(|shared| {
        let before = shared.len();
        shared.retain(|entry| entry.id != session);
        shared.len() != before
    });
    if !was_shared {
        return;
    }
    if SHARED.with_borrow(Vec::is_empty) {
        // Dropping the server stops its thread and removes the socket.
        SERVER.with_borrow_mut(Option::take);
    }
    changed(session);
}

/// Starts the socket server unless it runs. Requests from its thread come to
/// the main loop, which alone may touch the terminals.
fn ensure_server() -> Result<(), String> {
    if SERVER.with_borrow(Option::is_some) {
        return Ok(());
    }
    let path = terminal_share::socket_path(rustconn_core::config::config_dir_override().as_deref())
        .map_err(|e| e.to_string())?;
    let (sender, receiver) =
        async_channel::unbounded::<(Request, std::sync::mpsc::SyncSender<Response>)>();
    let handler: terminal_share::Handler = Arc::new(move |request| {
        let (reply, answer) = std::sync::mpsc::sync_channel(1);
        if sender.send_blocking((request, reply)).is_err() {
            return Response::Error {
                message: "RustConn is closing".to_string(),
            };
        }
        answer
            .recv_timeout(ANSWER_TIMEOUT)
            .unwrap_or_else(|_| Response::Error {
                message: "RustConn did not answer in time".to_string(),
            })
    });
    let server = Server::start(path, handler).map_err(|e| e.to_string())?;
    tracing::info!(socket = %server.path().display(), "sharing terminals with AI assistants");
    glib::spawn_future_local(async move {
        while let Ok((request, reply)) = receiver.recv().await {
            let _ = reply.send(answer(request));
        }
    });
    SERVER.with_borrow_mut(|slot| *slot = Some(server));
    Ok(())
}

/// Answers a request from the shared terminals. Entries whose terminal is gone
/// (the tab closed) are dropped first.
fn answer(request: Request) -> Response {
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
        Request::List => Response::Terminals {
            terminals: SHARED.with_borrow(|shared| shared.iter().map(Entry::describe).collect()),
        },
        Request::Read { session, lines } => read(&session, lines.unwrap_or(DEFAULT_LINES)),
        Request::Send { session, text } => send(&session, &text),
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
fn find(session: &str) -> Result<(SharedTerminal, Terminal), String> {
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
            [entry] => Ok((entry.describe(), entry.terminal.upgrade())),
            [] => Err(format!("No shared terminal is called {session}")),
            _ => Err(format!(
                "Several shared terminals are called {session}; name one by its id"
            )),
        }
    });
    match found {
        Ok((info, Some(terminal))) => Ok((info, terminal)),
        Ok((_, None)) => Err(format!("The terminal {session} has closed")),
        Err(message) => Err(message),
    }
}

/// The last `lines` lines of the shared terminal named `session`.
fn read(session: &str, lines: u32) -> Response {
    let (terminal_info, terminal) = match find(session) {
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
/// it, not to the screen.
fn send(session: &str, text: &str) -> Response {
    let (terminal_info, terminal) = match find(session) {
        Ok(found) => found,
        Err(message) => return Response::Error { message },
    };
    if !terminal_info.writable {
        return Response::Error {
            message: format!(
                "The user shared {} read-only. Ask them to choose Share with AI Assistant \
                 \u{25b8} Read and Write in the tab's menu",
                terminal_info.name
            ),
        };
    }
    if text.len() > terminal_share::MAX_SEND_BYTES {
        return Response::Error {
            message: format!(
                "At most {} bytes can be typed at once",
                terminal_share::MAX_SEND_BYTES
            ),
        };
    }
    terminal.feed_child(text.as_bytes());
    Response::Sent {
        terminal: terminal_info,
    }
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
