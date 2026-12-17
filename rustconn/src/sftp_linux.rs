//! Which app "Open SFTP" starts on Linux. macOS has `sftp_opener`.

/// What "Open SFTP" starts on Linux: the app the desktop registered for
/// `sftp://`, else the first known SFTP client on `PATH`. The one lookup behind
/// both the action and the Settings row (see
/// [`rustconn_core::sftp::resolve_linux_sftp_client`]).
#[must_use]
pub fn linux_client() -> Option<rustconn_core::sftp::LinuxSftpClient> {
    use gtk4::gio::prelude::AppInfoExt;
    let system_default = gtk4::gio::AppInfo::default_for_uri_scheme("sftp").and_then(|app| {
        let argv = gtk4::glib::shell_parse_argv(app.commandline()?)
            .ok()?
            .into_iter()
            .map(|word| word.to_string_lossy().into_owned())
            .collect();
        Some(rustconn_core::sftp::SystemSftpHandler {
            name: app.display_name().to_string(),
            argv,
        })
    });
    rustconn_core::sftp::resolve_linux_sftp_client(
        rustconn_core::flatpak::is_flatpak(),
        system_default,
        rustconn_core::which::find_in_path,
    )
}
