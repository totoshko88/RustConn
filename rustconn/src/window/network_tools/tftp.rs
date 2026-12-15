//! TFTP server: pick a directory, then expose it read-only.

use std::cell::{Cell, RefCell};
use std::io::ErrorKind;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use adw::prelude::*;
use gtk4::prelude::*;
use gtk4::{gio, glib};
use libadwaita as adw;
use rustconn_core::transfer::priv_bind::{self, PrivBindError, TFTP_PORT};
use rustconn_core::transfer::tftp::{TftpError, TftpServer};

use super::share::quic_runtime;
use super::{Access, access_widgets, show_error};
use crate::i18n::{i18n, i18n_f};

thread_local! {
    static ACTIVE_TFTP: RefCell<Option<TftpServer>> = const { RefCell::new(None) };
    /// The number of the latest folder pick; see [`start_folder_pick`].
    static LATEST_FOLDER_PICK: Cell<u64> = const { Cell::new(0) };
}

/// Lets the user pick a directory, then the port and interface to expose.
///
/// The folder check runs on a worker thread, because resolving a folder on a
/// slow network mount can take seconds. The header-bar spinner shows while it
/// runs, and the next dialog appears once it is done, unless the folder
/// chooser was opened again meanwhile: that makes this pick stale.
pub(super) fn choose_tftp_directory(window: &adw::ApplicationWindow) {
    let pick = start_folder_pick();
    let win = window.downgrade();
    gtk4::FileDialog::new().select_folder(Some(window), None::<&gio::Cancellable>, move |result| {
        let Ok(file) = result else { return };
        let Some(path) = file.path() else { return };
        let checked = path.clone();
        let busy = crate::window::acquire_busy_guard();
        // ponytail: no time limit, so a mount that never answers shows no dialog
        // and keeps the spinner on. The window stays usable, and a new pick drops
        // this pick's result but not its spinner. Upgrade:
        // spawn_blocking_with_timeout and a message that the folder did not answer.
        crate::utils::spawn_blocking_with_callback(
            move || is_sensitive_folder(&checked),
            move |sensitive| {
                drop(busy);
                if !is_current_folder_pick(pick) {
                    tracing::debug!("tftp: dropped the folder check of a superseded pick");
                    return;
                }
                let Some(win) = win.upgrade() else { return };
                if sensitive {
                    confirm_sensitive_folder(&win, path);
                } else {
                    choose_tftp_bind(&win, path);
                }
            },
        );
    });
}

/// Starts a folder pick and returns its number. Every earlier pick is stale
/// from now on, so its folder check opens no dialog.
fn start_folder_pick() -> u64 {
    LATEST_FOLDER_PICK.with(|latest| {
        let pick = latest.get() + 1;
        latest.set(pick);
        pick
    })
}

/// True while `pick` is the latest folder pick, so its check may open a dialog.
fn is_current_folder_pick(pick: u64) -> bool {
    LATEST_FOLDER_PICK.with(|latest| latest.get() == pick)
}

/// True for the home folder itself or a folder that holds or sits inside `.ssh`.
///
/// Blocks on the file system; keep it off the GTK thread.
fn is_sensitive_folder(path: &Path) -> bool {
    let canonical = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let is_home = dirs::home_dir()
        .and_then(|home| home.canonicalize().ok())
        .is_some_and(|home| home == canonical);
    is_home
        || canonical.join(".ssh").exists()
        || canonical.components().any(|c| c.as_os_str() == ".ssh")
}

/// Warns that the chosen folder may hold private keys before it is shared.
fn confirm_sensitive_folder(window: &adw::ApplicationWindow, root: PathBuf) {
    let dialog = adw::AlertDialog::builder()
        .heading(i18n("Share this folder?"))
        .body(&i18n_f(
            "{} is your home folder or holds your SSH keys. Anyone who can reach the server could read private files in it. Choose a folder that has only the files you want to share.",
            &[&root.display().to_string()],
        ))
        .default_response("cancel")
        .close_response("cancel")
        .build();
    dialog.add_response("cancel", &i18n("Cancel"));
    dialog.add_response("share", &i18n("Share Anyway"));
    dialog.set_response_appearance("share", adw::ResponseAppearance::Destructive);
    let win = window.downgrade();
    dialog.connect_response(None, move |_, response| {
        if response == "share"
            && let Some(win) = win.upgrade()
        {
            choose_tftp_bind(&win, root.clone());
        }
    });
    dialog.present(Some(window));
}

/// Asks for the port and interface, then starts the read-only server.
fn choose_tftp_bind(window: &adw::ApplicationWindow, root: PathBuf) {
    let ports = gtk4::StringList::new(&[
        &i18n("6969 — unprivileged"),
        &i18n("69 — standard TFTP (needs privileges)"),
    ]);
    let port = gtk4::DropDown::new(Some(ports), gtk4::Expression::NONE);
    port.set_selected(0);
    port.set_hexpand(true);
    port.update_property(&[gtk4::accessible::Property::Label(&i18n("Port"))]);
    let port_column = gtk4::Box::new(gtk4::Orientation::Vertical, 4);
    let port_title = gtk4::Label::builder()
        .label(i18n("Port"))
        .xalign(0.0)
        .build();
    port_title.add_css_class("heading");
    let port_hint = gtk4::Label::builder()
        .label(i18n(
            "Port 69 is the standard; Linux, macOS and FreeBSD require elevated rights for it.",
        ))
        .xalign(0.0)
        .wrap(true)
        .build();
    port_hint.add_css_class("dim-label");
    port_column.append(&port_title);
    port_column.append(&port_hint);
    port_column.append(&port);

    let (access_box, access, addresses) = access_widgets(
        &i18n("Bind loopback or the interface a device connects to."),
        false,
    );
    let rows = gtk4::Box::new(gtk4::Orientation::Vertical, 16);
    rows.append(&access_box);
    rows.append(&port_column);

    let dialog = adw::AlertDialog::builder()
        .heading(i18n("TFTP server"))
        .body(&i18n_f(
            "Serve {} read-only. Choose the port and the interface a device will reach.",
            &[&root.display().to_string()],
        ))
        .extra_child(&rows)
        .default_response("cancel")
        .close_response("cancel")
        .build();
    dialog.add_response("cancel", &i18n("Cancel"));
    dialog.add_response("start", &i18n("Start Server"));
    dialog.set_response_appearance("start", adw::ResponseAppearance::Suggested);

    let win = window.downgrade();
    let access_row = access.clone();
    let port_row = port.clone();
    dialog.connect_response(None, move |_, response| {
        if response != "start" {
            return;
        }
        let Some(win) = win.upgrade() else { return };
        let index = usize::try_from(access_row.selected()).unwrap_or(0);
        let port = if port_row.selected() == 1 {
            TFTP_PORT
        } else {
            6969
        };
        let bind = match addresses.get(index).copied() {
            Some(Access::Interface(ip)) => SocketAddr::new(ip, port),
            _ => SocketAddr::from(([127, 0, 0, 1], port)),
        };
        start_tftp(&win, root.clone(), bind);
    });
    dialog.present(Some(window));
}

/// Starts the server and shows its address, or explains why port 69 failed.
///
/// The bind runs on the network tools' process-wide runtime and is awaited on
/// the main loop, so the window never blocks on it. That runtime, not the GTK
/// thread's `with_runtime` one, because the serve loop the bind spawns has to
/// outlive this call.
fn start_tftp(window: &adw::ApplicationWindow, root: PathBuf, bind: SocketAddr) {
    let started = match quic_runtime() {
        Ok(runtime) => runtime.spawn(TftpServer::start(bind, root.clone())),
        Err(e) => {
            show_error(window, &i18n("Could not start TFTP server"), &e);
            return;
        }
    };
    finish_tftp_start(window, started, bind, Some(root));
}

/// Shows the running server, or offers the elevation path for port 69.
fn finish_tftp_start(
    window: &adw::ApplicationWindow,
    started: tokio::task::JoinHandle<Result<TftpServer, TftpError>>,
    bind: SocketAddr,
    root: Option<PathBuf>,
) {
    let win = window.downgrade();
    glib::spawn_future_local(async move {
        match started.await {
            Ok(Ok(server)) => {
                let address = server.local_addr().to_string();
                ACTIVE_TFTP.with(|cell| {
                    if let Some(old) = cell.borrow_mut().replace(server) {
                        stop_tftp_server(old);
                    }
                });
                if let Some(win) = win.upgrade() {
                    show_tftp_running(&win, &address);
                }
            }
            Ok(Err(TftpError::Bind(error)))
                if error.kind() == ErrorKind::PermissionDenied
                    && bind.port() == TFTP_PORT
                    && root.is_some()
                    && can_elevate() =>
            {
                if let Some(win) = win.upgrade()
                    && let Some(root) = root
                {
                    offer_elevated(&win, root, bind);
                }
            }
            Ok(Err(error)) => {
                if let Some(win) = win.upgrade() {
                    show_error(
                        &win,
                        &i18n("Could not start TFTP server"),
                        &tftp_bind_error(&error, bind.port()),
                    );
                }
            }
            // The start task panicked or was cancelled.
            Err(error) => {
                if let Some(win) = win.upgrade() {
                    show_error(
                        &win,
                        &i18n("Could not start TFTP server"),
                        &error.to_string(),
                    );
                }
            }
        }
    });
}

/// Whether this build can ask the OS to open port 69 for it.
///
/// Snap runs confined and Flatpak has no route to the host's polkit, so both
/// keep the plain error that names port 6969.
fn can_elevate() -> bool {
    cfg!(any(target_os = "linux", target_os = "macos")) && !rustconn_core::snap::is_sandboxed()
}

/// Offers the one-time administrator prompt that opens port 69.
fn offer_elevated(window: &adw::ApplicationWindow, root: PathBuf, bind: SocketAddr) {
    let dialog = adw::AlertDialog::builder()
        .heading(i18n("Port 69 needs administrator rights"))
        .body(i18n(
            "RustConn can ask for administrator rights once to open port 69. Only the port is opened with those rights; files are still served with your own permissions.",
        ))
        .default_response("cancel")
        .close_response("cancel")
        .build();
    dialog.add_response("cancel", &i18n("Cancel"));
    dialog.add_response("elevate", &i18n("Start with Administrator Rights"));
    dialog.set_response_appearance("elevate", adw::ResponseAppearance::Suggested);
    let win = window.downgrade();
    dialog.connect_response(None, move |_, response| {
        if response == "elevate"
            && let Some(win) = win.upgrade()
        {
            start_elevated(&win, root.clone(), bind);
        }
    });
    dialog.present(Some(window));
}

/// Asks the elevated helper for the bound socket off the GTK thread.
///
/// A server already running on port 69 would make the helper fail after the
/// user has authenticated, so it is stopped first; only one server runs at a
/// time by design.
fn start_elevated(window: &adw::ApplicationWindow, root: PathBuf, bind: SocketAddr) {
    // Refuse before touching the running server: an untrusted or missing
    // helper, or no runtime to stop it on, must leave it running.
    if let Err(error) = priv_bind::check_helper() {
        show_error(
            window,
            &i18n("Could not open port 69"),
            &elevated_bind_error(&error),
        );
        return;
    }
    let runtime = match quic_runtime() {
        Ok(runtime) => runtime,
        Err(error) => {
            show_error(window, &i18n("Could not open port 69"), &error);
            return;
        }
    };
    let stopped = ACTIVE_TFTP
        .with(|cell| cell.borrow_mut().take())
        .map(|server| runtime.spawn(server.stop()));
    let win = window.downgrade();
    glib::spawn_future_local(async move {
        if let Some(stopped) = stopped {
            let _ = stopped.await;
        }
        if let Some(win) = win.upgrade() {
            request_elevated_socket(&win, root, bind);
        }
    });
}

/// Runs the helper handshake on a worker thread and starts the server on the
/// socket it returns.
fn request_elevated_socket(window: &adw::ApplicationWindow, root: PathBuf, bind: SocketAddr) {
    let win = window.downgrade();
    crate::utils::spawn_blocking_with_callback(
        move || priv_bind::request_bound_socket(bind),
        move |result| {
            let Some(win) = win.upgrade() else { return };
            match result {
                Ok(socket) => match quic_runtime() {
                    Ok(runtime) => {
                        let started = runtime.spawn(TftpServer::start_bound(socket, root));
                        finish_tftp_start(&win, started, bind, None);
                    }
                    Err(error) => show_error(&win, &i18n("Could not open port 69"), &error),
                },
                Err(error) => show_error(
                    &win,
                    &i18n("Could not open port 69"),
                    &elevated_bind_error(&error),
                ),
            }
        },
    );
}

/// Turns the helper's failures into what the user can act on.
fn elevated_bind_error(error: &PrivBindError) -> String {
    match error {
        PrivBindError::Denied => {
            i18n("Administrator rights were not granted. Approve the prompt, or choose port 6969.")
        }
        PrivBindError::Timeout => {
            i18n("The administrator prompt did not answer in time. Try again or choose port 6969.")
        }
        PrivBindError::Unavailable => i18n(
            "No administrator prompt is available here. Choose port 6969 or start RustConn with the needed rights.",
        ),
        PrivBindError::HelperMissing => i18n(
            "The rustconn-cli helper is missing from this installation. Reinstall RustConn, or choose port 6969.",
        ),
        PrivBindError::HelperUntrusted => i18n(
            "Administrator rights are only offered for a system-wide RustConn installation (for example a distribution package). Choose port 6969 or install RustConn system-wide.",
        ),
        // The remaining failures (I/O, a helper that misbehaved) carry
        // technical detail that is not worth a catalogue entry each; only the
        // framing sentence is translated.
        other => i18n_f("The administrator helper failed: {}", &[&other.to_string()]),
    }
}

/// Stops `server` on the runtime it runs on, without blocking the caller.
fn stop_tftp_server(server: TftpServer) {
    match quic_runtime() {
        Ok(runtime) => {
            runtime.spawn(server.stop());
        }
        Err(error) => tracing::warn!(%error, "tftp: no runtime to stop the server"),
    }
}

/// Shows the address the server listens on, with Copy Address and Stop Server.
fn show_tftp_running(window: &adw::ApplicationWindow, address: &str) {
    let dialog = adw::AlertDialog::builder()
        .heading(i18n("TFTP server running"))
        .body(&i18n_f(
            "Read-only TFTP is listening on {} for the chosen folder.",
            &[address],
        ))
        .default_response("close")
        .close_response("close")
        .build();
    dialog.add_response("copy", &i18n("Copy Address"));
    dialog.add_response("stop", &i18n("Stop Server"));
    dialog.add_response("close", &i18n("Close"));
    let win2 = window.downgrade();
    let address_for_copy = address.to_owned();
    dialog.connect_response(None, move |_, response| match response {
        "copy" => {
            if let Some(win) = win2.upgrade() {
                let display = gtk4::prelude::WidgetExt::display(&win);
                display.clipboard().set_text(&address_for_copy);
            }
        }
        "stop" => {
            if let Some(server) = ACTIVE_TFTP.with(|cell| cell.borrow_mut().take()) {
                stop_tftp_server(server);
            }
        }
        _ => {}
    });
    dialog.present(Some(window));
}

/// Turns a bind failure on the privileged port into something actionable.
fn tftp_bind_error(error: &TftpError, port: u16) -> String {
    if port == 69
        && let TftpError::Bind(err) = error
        && err.kind() == ErrorKind::PermissionDenied
    {
        return i18n(
            "Port 69 needs elevated rights. Start RustConn as root/administrator, grant CAP_NET_BIND_SERVICE on Linux, or choose port 6969.",
        );
    }
    error.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opening_the_chooser_again_makes_the_earlier_pick_stale() {
        let first = start_folder_pick();
        assert!(is_current_folder_pick(first));

        // The chooser opens again while the first folder is still checked.
        let second = start_folder_pick();
        assert!(
            !is_current_folder_pick(first),
            "a late check of the first pick must open no dialog"
        );
        assert!(is_current_folder_pick(second));
    }
}
