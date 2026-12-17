//! Which macOS app opens an `sftp://` URI for the "Open SFTP" action.
//!
//! On Linux the action starts a file manager directly. On macOS it used to
//! hand the URI to `open`, which gives it to whatever app is registered for
//! the `sftp` scheme — and Finder is not one. On many Macs the only app that
//! registers it is VLC, which lists `sftp` among the network protocols it can
//! *play media from*, so "Open SFTP" started a video player.
//!
//! [`choose`] asks LaunchServices first. A registered app that is not a media
//! player (Cyberduck, Transmit, ForkLift, …) is used as before. Otherwise
//! FileZilla, which takes an `sftp://` URL on its command line but registers no
//! URL scheme, is started directly. With neither, the caller tells the user
//! instead of opening anything.

use std::path::PathBuf;

/// How to open an `sftp://` URI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SftpOpener {
    /// Hand it to `open`: the registered app is a file-transfer client.
    Registered,
    /// Run this FileZilla executable with the URI as its argument.
    FileZilla(PathBuf),
    /// Nothing suitable is installed.
    None,
}

/// Bundle identifiers of media players that register the `sftp` URL scheme
/// for streaming, not for browsing files.
const MEDIA_PLAYERS: &[&str] = &[
    "org.videolan.vlc",
    "com.colliderli.iina",
    "io.mpv",
    "com.firecore.infuse",
    "com.apple.QuickTimePlayerX",
];

const FILEZILLA: &str = "org.filezilla-project.filezilla";

/// Whether `bundle_id` is a media player rather than a file-transfer client.
#[must_use]
pub fn is_media_player(bundle_id: &str) -> bool {
    MEDIA_PLAYERS
        .iter()
        .any(|player| player.eq_ignore_ascii_case(bundle_id))
}

/// Picks the app for `uri` from what LaunchServices knows.
#[cfg(target_os = "macos")]
#[must_use]
pub fn choose(uri: &str) -> SftpOpener {
    use objc2_app_kit::NSWorkspace;
    use objc2_foundation::{NSBundle, NSString, NSURL};

    let workspace = NSWorkspace::sharedWorkspace();
    let registered = NSURL::URLWithString(&NSString::from_str(uri))
        .and_then(|url| workspace.URLForApplicationToOpenURL(&url))
        .and_then(|app| NSBundle::bundleWithURL(&app))
        .and_then(|bundle| bundle.bundleIdentifier())
        .map(|id| id.to_string());
    if let Some(id) = &registered
        && !is_media_player(id)
    {
        tracing::debug!(handler = %id, "sftp:// handled by a registered client");
        return SftpOpener::Registered;
    }
    let filezilla = workspace
        .URLForApplicationWithBundleIdentifier(&NSString::from_str(FILEZILLA))
        .and_then(|app| app.path())
        .map(|path| PathBuf::from(path.to_string()).join("Contents/MacOS/filezilla"))
        .filter(|exe| exe.is_file());
    tracing::debug!(
        handler = registered.as_deref().unwrap_or("none"),
        filezilla = ?filezilla,
        "sftp:// has no file-transfer client registered"
    );
    filezilla.map_or(SftpOpener::None, SftpOpener::FileZilla)
}

/// The app "Open SFTP" would use, for the Clients page: its name and the path
/// of its bundle. `None` when [`choose`] would find nothing.
#[cfg(target_os = "macos")]
#[must_use]
pub fn installed_client() -> Option<(String, PathBuf)> {
    use objc2_app_kit::NSWorkspace;
    use objc2_foundation::{NSBundle, NSString, NSURL};

    let workspace = NSWorkspace::sharedWorkspace();
    let registered = NSURL::URLWithString(&NSString::from_str("sftp://localhost/"))
        .and_then(|url| workspace.URLForApplicationToOpenURL(&url))
        .and_then(|app| app.path())
        .map(|path| PathBuf::from(path.to_string()))
        .filter(|app| {
            NSBundle::bundleWithPath(&NSString::from_str(&app.to_string_lossy()))
                .and_then(|bundle| bundle.bundleIdentifier())
                .is_some_and(|id| !is_media_player(&id.to_string()))
        });
    let app = registered.or_else(|| {
        workspace
            .URLForApplicationWithBundleIdentifier(&NSString::from_str(FILEZILLA))
            .and_then(|app| app.path())
            .map(|path| PathBuf::from(path.to_string()))
            .filter(|app| app.join("Contents/MacOS/filezilla").is_file())
    })?;
    let name = app.file_stem()?.to_string_lossy().into_owned();
    Some((name, app))
}

#[cfg(test)]
mod tests {
    use super::is_media_player;

    #[test]
    fn media_players_are_recognised() {
        assert!(is_media_player("org.videolan.vlc"));
        assert!(is_media_player("com.colliderli.IINA"));
    }

    #[test]
    fn file_transfer_clients_are_not() {
        for id in [
            "ch.sudo.cyberduck",
            "com.panic.transmit",
            "com.binarynights.ForkLift",
            "org.filezilla-project.filezilla",
        ] {
            assert!(!is_media_player(id), "{id}");
        }
    }
}
