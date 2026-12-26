//! What one launch of `rustconn` asks for: arguments in, requests out.
//!
//! The parse runs twice. `main()` runs it on its own arguments before GTK
//! starts, to answer `--help` and `--version` and to refuse, with exit status
//! 1, the errors a terminal user has to see: a missing `.rdp` file, a
//! `--connect` without a name. The primary instance runs it again in its
//! `command-line` handler (`app.rs`) on the arguments GApplication hands it:
//! this process's own on the first launch, or those of a later `rustconn …`,
//! which GApplication forwards over D-Bus while RustConn runs (issue #64).
//!
//! Nothing here touches GTK (GLib decodes `file://` URLs, which needs no
//! display), so the parse is tested on its own.

use std::cell::RefCell;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use gtk4::gio::prelude::FileExt;
use gtk4::{gio, glib};
use rustconn_core::connection_link::{self, ConnectionLink, LinkError};

/// One thing a launch asks RustConn to open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaunchRequest {
    /// `--shell`: a local shell tab.
    LocalShell,
    /// `--connect <NAME|UUID>`: a saved connection, looked up once the
    /// connections are loaded.
    Connect(String),
    /// `--quick-connect`: the Quick Connect dialog, empty.
    QuickConnect,
    /// `--minimized`: minimise the window once it is up.
    Minimize,
    /// An `.rdp` file to import and connect.
    RdpFile(PathBuf),
    /// A virt-viewer `.vv` file to import and connect.
    VvFile(PathBuf),
    /// A `telnet://`, `vnc://` or `rdp://` link, for Quick Connect to be
    /// filled in from (issue #487).
    Link(ConnectionLink),
    /// A link RustConn does not open, for the user to be told why.
    BadLink(LinkError),
}

impl LaunchRequest {
    /// Whether the request opens a session by itself. A link only opens Quick
    /// Connect, and the Welcome tab behind it is still worth having.
    const fn opens_session(&self) -> bool {
        !matches!(
            self,
            Self::Link(_) | Self::BadLink(_) | Self::QuickConnect | Self::Minimize
        )
    }
}

/// What a command line asks for as a whole.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Invocation {
    /// `--help` / `-h`: print the usage text and exit.
    Help,
    /// `--version` / `-V`: print the version and exit.
    Version,
    /// Open these, in the order given. Empty for a bare `rustconn`.
    Open(Vec<LaunchRequest>),
}

/// An argument error, printed on the terminal that launched RustConn.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ArgsError {
    /// `--connect` was the last argument.
    #[error("--connect requires a connection name or UUID")]
    MissingConnectTarget,
    /// `--config-dir` was the last argument, or its value was empty.
    #[error("--config-dir requires a directory")]
    MissingConfigDir,
    /// An `.rdp` argument names no existing file.
    #[error("RDP file not found: {}", .0.display())]
    RdpFileNotFound(PathBuf),
    /// A `.vv` argument names no existing file.
    #[error("Virt-viewer file not found: {}", .0.display())]
    VvFileNotFound(PathBuf),
}

/// Parses a command line, `args[0]` being the program name.
///
/// `--help` and `--version` end the parse where they stand. A relative file
/// name is resolved against `cwd`, the directory of the process that was
/// launched, which for a forwarded command line is not the primary instance's.
/// Every `scheme://` argument but a `file://` URL is a link, opened or
/// refused by the window. An argument that is none of these, nor an `.rdp` or
/// `.vv` file, is ignored.
pub fn parse(args: &[OsString], cwd: Option<&Path>) -> Result<Invocation, ArgsError> {
    let mut requests = Vec::new();
    let mut args = args.iter().skip(1);
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--shell") => requests.push(LaunchRequest::LocalShell),
            // Process-wide, applied by `main()` before anything reads the
            // configuration (`config_dir_arg`); no request to open.
            Some("--config-dir") => {
                config_dir_value(args.next())?;
            }
            Some(text) if text.starts_with("--config-dir=") => {
                config_dir_value(Some(&OsString::from(&text["--config-dir=".len()..])))?;
            }
            Some("--quick-connect") => requests.push(LaunchRequest::QuickConnect),
            Some("--minimized") => requests.push(LaunchRequest::Minimize),
            Some("--connect") => {
                let target = args.next().ok_or(ArgsError::MissingConnectTarget)?;
                requests.push(LaunchRequest::Connect(
                    target.to_string_lossy().into_owned(),
                ));
            }
            Some("--help" | "-h") => return Ok(Invocation::Help),
            Some("--version" | "-V") => return Ok(Invocation::Version),
            _ => {
                if let Some(request) = classify(arg, cwd) {
                    requests.push(request);
                } else {
                    // Without the argument: a `file://` URL on another host
                    // lands here and could carry a user name.
                    tracing::debug!("Ignored a command-line argument RustConn does not open");
                }
            }
        }
    }
    Ok(Invocation::Open(requests))
}

/// The value of `--config-dir`, which must be present and not empty.
fn config_dir_value(value: Option<&OsString>) -> Result<&OsString, ArgsError> {
    value
        .filter(|value| !value.is_empty())
        .ok_or(ArgsError::MissingConfigDir)
}

/// The configuration directory the command line names, if any: the value of the
/// last `--config-dir <DIR>` or `--config-dir=<DIR>`, a relative one resolved
/// against `cwd`.
///
/// Kept apart from [`parse`] because it acts before GTK and before the
/// configuration is read, and on this process only: a launch with its own
/// directory never hands its arguments to a running instance.
///
/// # Errors
///
/// [`ArgsError::MissingConfigDir`] for a `--config-dir` with no value.
pub fn config_dir_arg(args: &[OsString], cwd: Option<&Path>) -> Result<Option<PathBuf>, ArgsError> {
    let mut found = None;
    let mut args = args.iter().skip(1);
    while let Some(arg) = args.next() {
        let value = match arg.to_str() {
            Some("--config-dir") => config_dir_value(args.next())?.clone(),
            Some(text) if text.starts_with("--config-dir=") => {
                let rest = OsString::from(&text["--config-dir=".len()..]);
                config_dir_value(Some(&rest))?.clone()
            }
            // The target of --connect is a name, never an option.
            Some("--connect") => {
                args.next();
                continue;
            }
            _ => continue,
        };
        let dir = PathBuf::from(value);
        found = Some(match cwd {
            Some(cwd) if dir.is_relative() => cwd.join(dir),
            _ => dir,
        });
    }
    Ok(found)
}

/// The requests for files a desktop hands over without a command line: a
/// Finder double-click on macOS reaches GApplication's `open` signal this way.
///
/// Each file goes through the same classification as a command-line argument,
/// by its URI, so an `.rdp` or `.vv` file opens and anything else is ignored.
pub fn from_files(files: &[gio::File]) -> Vec<LaunchRequest> {
    files
        .iter()
        .filter_map(|file| classify(OsStr::new(file.uri().as_str()), None))
        .collect()
}

/// Refuses the first file argument that does not exist.
///
/// Only the launching process asks, so the error reaches the terminal it was
/// started from. The primary instance reports a file that has gone since with
/// a notice in the window.
pub fn check_files(requests: &[LaunchRequest]) -> Result<(), ArgsError> {
    for request in requests {
        match request {
            LaunchRequest::RdpFile(path) if !path.exists() => {
                return Err(ArgsError::RdpFileNotFound(path.clone()));
            }
            LaunchRequest::VvFile(path) if !path.exists() => {
                return Err(ArgsError::VvFileNotFound(path.clone()));
            }
            _ => {}
        }
    }
    Ok(())
}

/// The request for an argument that is not an option: a link, a `file://`
/// URL or a file name.
fn classify(arg: &OsStr, cwd: Option<&Path>) -> Option<LaunchRequest> {
    // A link is text; an argument that is not UTF-8 can only be a file name.
    let Some(text) = arg.to_str() else {
        return file_request(Path::new(arg), cwd);
    };
    match connection_link::scheme(text) {
        None => file_request(Path::new(text), cwd),
        // `Exec=rustconn %U` hands a file manager's files over as `file://`
        // URLs. One that names another host is not a file here.
        Some(scheme) if scheme.eq_ignore_ascii_case("file") => {
            let (path, host) = glib::filename_from_uri(text).ok()?;
            if host.is_some_and(|host| host.as_str() != "localhost") {
                return None;
            }
            file_request(&path, None)
        }
        Some(_) => Some(match connection_link::parse(text) {
            Ok(link) => LaunchRequest::Link(link),
            Err(error) => LaunchRequest::BadLink(error),
        }),
    }
}

/// The request for a file argument RustConn opens, chosen by extension:
/// `.rdp` and `.vv`, the two file types the desktop entry registers.
fn file_request(path: &Path, cwd: Option<&Path>) -> Option<LaunchRequest> {
    let extension = path.extension()?;
    let path = match cwd {
        Some(cwd) if path.is_relative() => cwd.join(path),
        _ => path.to_path_buf(),
    };
    if extension.eq_ignore_ascii_case("rdp") {
        Some(LaunchRequest::RdpFile(path))
    } else if extension.eq_ignore_ascii_case("vv") {
        Some(LaunchRequest::VvFile(path))
    } else {
        None
    }
}

std::thread_local! {
    /// The first launch's requests, kept for `build_ui`: the `command-line`
    /// handler stores them before it activates the application, and
    /// `build_ui` opens them once the window exists. A later launch finds the
    /// window and opens its requests there at once, unless App Lock is engaged:
    /// then they wait here for the unlock.
    static PENDING: RefCell<Vec<LaunchRequest>> = const { RefCell::new(Vec::new()) };
}

/// Keeps a launch's requests until the window exists or is unlocked, after those
/// of an earlier launch that still wait.
pub fn add_pending(requests: Vec<LaunchRequest>) {
    PENDING.with_borrow_mut(|pending| pending.extend(requests));
}

/// Takes the requests [`add_pending`] kept, leaving none behind.
pub fn take_pending() -> Vec<LaunchRequest> {
    PENDING.take()
}

/// Whether a pending request opens a session as soon as the window exists,
/// which makes the Welcome tab pointless (issue #232).
pub fn pending_opens_session() -> bool {
    PENDING.with_borrow(|requests| requests.iter().any(LaunchRequest::opens_session))
}

#[cfg(test)]
mod tests {
    use super::{
        ArgsError, Invocation, LaunchRequest, check_files, config_dir_arg, from_files, parse,
    };
    use rustconn_core::connection_link::LinkError;
    use std::ffi::OsString;
    use std::path::{Path, PathBuf};

    fn argv(args: &[&str]) -> Vec<OsString> {
        std::iter::once("rustconn")
            .chain(args.iter().copied())
            .map(OsString::from)
            .collect()
    }

    fn open(args: &[&str]) -> Vec<LaunchRequest> {
        match parse(&argv(args), Some(Path::new("/launch/dir"))) {
            Ok(Invocation::Open(requests)) => requests,
            other => panic!("expected requests to open, got {other:?}"),
        }
    }

    #[test]
    fn a_bare_launch_opens_nothing() {
        assert!(open(&[]).is_empty());
    }

    /// Every request is kept, in order: a launch with two files opens both.
    #[test]
    fn options_and_files_become_requests_in_order() {
        assert_eq!(
            open(&[
                "--shell",
                "--connect",
                "Production Server",
                "/srv/a.rdp",
                "b.vv"
            ]),
            vec![
                LaunchRequest::LocalShell,
                LaunchRequest::Connect("Production Server".to_string()),
                LaunchRequest::RdpFile(PathBuf::from("/srv/a.rdp")),
                LaunchRequest::VvFile(PathBuf::from("/launch/dir/b.vv")),
            ]
        );
    }

    /// The value after `--connect` is taken as it is, even when it looks like
    /// an option, so a connection may be called `--shell`.
    #[test]
    fn connect_takes_the_next_argument_as_its_target() {
        assert_eq!(
            open(&["--connect", "--shell"]),
            vec![LaunchRequest::Connect("--shell".to_string())]
        );
    }

    /// `--quick-connect` and `--minimized` take no value, so the argument after
    /// them is parsed on its own, and neither opens a session.
    #[test]
    fn quick_connect_and_minimized_are_flags_without_a_value() {
        let requests = open(&["--quick-connect", "--minimized", "/srv/a.rdp"]);
        assert_eq!(
            requests,
            vec![
                LaunchRequest::QuickConnect,
                LaunchRequest::Minimize,
                LaunchRequest::RdpFile(PathBuf::from("/srv/a.rdp")),
            ]
        );
        assert!(!requests[0].opens_session());
        assert!(!requests[1].opens_session());
        assert!(requests[2].opens_session());
    }

    /// A connection may be called `--minimized`: the value of `--connect` is
    /// never read as a flag.
    #[test]
    fn connect_still_takes_a_flag_looking_target() {
        assert_eq!(
            open(&["--connect", "--minimized"]),
            vec![LaunchRequest::Connect("--minimized".to_string())]
        );
    }

    #[test]
    fn config_dir_is_read_from_both_forms_and_the_last_wins() {
        let cwd = Some(Path::new("/launch/dir"));
        assert_eq!(config_dir_arg(&argv(&[]), cwd), Ok(None));
        assert_eq!(
            config_dir_arg(&argv(&["--config-dir", "/srv/a"]), cwd),
            Ok(Some(PathBuf::from("/srv/a")))
        );
        assert_eq!(
            config_dir_arg(&argv(&["--config-dir=rel/b", "--shell"]), cwd),
            Ok(Some(PathBuf::from("/launch/dir/rel/b")))
        );
        assert_eq!(
            config_dir_arg(&argv(&["--config-dir", "/a", "--config-dir=/b"]), None),
            Ok(Some(PathBuf::from("/b")))
        );
    }

    /// A connection may be called `--config-dir`, and the directory is not a
    /// request: the pair is consumed, the rest still parses.
    #[test]
    fn config_dir_is_not_a_request_and_not_read_from_a_connect_target() {
        assert_eq!(
            config_dir_arg(&argv(&["--connect", "--config-dir"]), None),
            Ok(None)
        );
        assert_eq!(
            open(&["--config-dir", "/srv/x.rdp", "--shell", "--config-dir=/y"]),
            vec![LaunchRequest::LocalShell]
        );
    }

    #[test]
    fn config_dir_without_a_value_is_an_error() {
        assert_eq!(
            config_dir_arg(&argv(&["--config-dir"]), None),
            Err(ArgsError::MissingConfigDir)
        );
        assert_eq!(
            parse(&argv(&["--config-dir"]), None),
            Err(ArgsError::MissingConfigDir)
        );
        assert_eq!(
            parse(&argv(&["--config-dir", ""]), None),
            Err(ArgsError::MissingConfigDir)
        );
        assert_eq!(
            parse(&argv(&["--config-dir="]), None),
            Err(ArgsError::MissingConfigDir)
        );
    }

    #[test]
    fn connect_without_a_target_is_an_error() {
        assert_eq!(
            parse(&argv(&["--shell", "--connect"]), None),
            Err(ArgsError::MissingConnectTarget)
        );
    }

    #[test]
    fn help_and_version_end_the_parse() {
        assert_eq!(
            parse(&argv(&["--help", "--connect"]), None),
            Ok(Invocation::Help)
        );
        assert_eq!(parse(&argv(&["--shell", "-h"]), None), Ok(Invocation::Help));
        assert_eq!(parse(&argv(&["--version"]), None), Ok(Invocation::Version));
        assert_eq!(
            parse(&argv(&["-V", "--help"]), None),
            Ok(Invocation::Version)
        );
    }

    /// A forwarded command line comes from another directory: a relative name
    /// is the launching process's file, not one next to the primary instance.
    #[test]
    fn a_relative_file_is_resolved_against_the_launching_directory() {
        assert_eq!(
            open(&["lab/node1.rdp"]),
            vec![LaunchRequest::RdpFile(PathBuf::from(
                "/launch/dir/lab/node1.rdp"
            ))]
        );
        assert_eq!(
            parse(&argv(&["node1.rdp"]), None),
            Ok(Invocation::Open(vec![LaunchRequest::RdpFile(
                PathBuf::from("node1.rdp")
            )]))
        );
    }

    #[test]
    fn file_types_are_recognised_by_extension_in_any_case() {
        assert_eq!(
            open(&["/tmp/A.RDP", "/tmp/b.Vv"]),
            vec![
                LaunchRequest::RdpFile(PathBuf::from("/tmp/A.RDP")),
                LaunchRequest::VvFile(PathBuf::from("/tmp/b.Vv")),
            ]
        );
    }

    /// A link is a request for Quick Connect, a link RustConn does not open is
    /// a request to say why, and neither opens a session by itself.
    #[test]
    fn links_become_requests_and_refused_links_errors() {
        let requests = open(&["telnet://eve.lab:32769", "ssh://eve.lab", "--shell"]);
        let link = rustconn_core::connection_link::parse("telnet://eve.lab:32769").expect("link");
        assert_eq!(
            requests,
            vec![
                LaunchRequest::Link(link),
                LaunchRequest::BadLink(LinkError::UnsupportedScheme("ssh".to_owned())),
                LaunchRequest::LocalShell,
            ]
        );
        assert!(!requests[0].opens_session());
        assert!(!requests[1].opens_session());
        assert!(requests[2].opens_session());
        // A host that could be an option never gets past the parse.
        assert_eq!(
            open(&["telnet://-oProxyCommand=x"]),
            vec![LaunchRequest::BadLink(LinkError::InvalidHost)]
        );
    }

    /// `Exec=rustconn %U` passes a file manager's files as `file://` URLs.
    #[test]
    fn a_file_url_is_the_file_it_names() {
        assert_eq!(
            open(&[
                "file:///home/me/My%20Lab/node%201.rdp",
                "file://localhost/tmp/b.vv"
            ]),
            vec![
                LaunchRequest::RdpFile(PathBuf::from("/home/me/My Lab/node 1.rdp")),
                LaunchRequest::VvFile(PathBuf::from("/tmp/b.vv")),
            ]
        );
        // On another host, or of a type RustConn does not open: ignored.
        assert!(open(&["file://fileserver/share/node.rdp", "file:///tmp/notes.txt"]).is_empty());
    }

    #[test]
    fn unknown_arguments_are_ignored() {
        assert_eq!(
            open(&["--verbose", "notes.txt", "rdp", "--shell"]),
            vec![LaunchRequest::LocalShell]
        );
    }

    #[test]
    fn a_missing_file_is_reported_with_its_kind() {
        let dir = tempfile::tempdir().expect("temp dir");
        let present = dir.path().join("present.rdp");
        std::fs::write(&present, "full address:s:192.0.2.1\n").expect("write .rdp");
        let missing_rdp = dir.path().join("missing.rdp");
        let missing_vv = dir.path().join("missing.vv");

        assert_eq!(
            check_files(&[
                LaunchRequest::RdpFile(present.clone()),
                LaunchRequest::LocalShell
            ]),
            Ok(())
        );
        assert_eq!(
            check_files(&[
                LaunchRequest::RdpFile(present),
                LaunchRequest::RdpFile(missing_rdp.clone()),
            ]),
            Err(ArgsError::RdpFileNotFound(missing_rdp))
        );
        let error = check_files(&[LaunchRequest::VvFile(missing_vv.clone())])
            .expect_err("a missing .vv file is an error");
        assert_eq!(error, ArgsError::VvFileNotFound(missing_vv.clone()));
        assert_eq!(
            error.to_string(),
            format!("Virt-viewer file not found: {}", missing_vv.display())
        );
    }

    /// A Finder double-click arrives as files, not arguments; the same two
    /// extensions open, whatever their case, and anything else is ignored.
    #[test]
    fn files_from_the_desktop_open_by_extension() {
        use gtk4::gio::File;
        let files = [
            File::for_path("/srv/a.rdp"),
            File::for_path("/srv/B.VV"),
            File::for_path("/srv/notes.txt"),
            File::for_uri("telnet://switch:2323"),
        ];
        let requests = from_files(&files);
        assert_eq!(requests.len(), 3, "{requests:?}");
        assert_eq!(
            requests[0],
            LaunchRequest::RdpFile(PathBuf::from("/srv/a.rdp"))
        );
        assert_eq!(
            requests[1],
            LaunchRequest::VvFile(PathBuf::from("/srv/B.VV"))
        );
        assert!(
            matches!(requests[2], LaunchRequest::Link(_)),
            "{requests:?}"
        );
    }
}
