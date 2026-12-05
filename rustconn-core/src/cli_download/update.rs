use std::path::{Path, PathBuf};
use std::time::SystemTime;

use super::download::SchemePolicy;
use super::extract::in_background;
use super::install::install_download_component;
use super::install_pip::{create_pip_wrapper_script, ensure_pip_available};
use super::{
    CliDownloadError, CliDownloadResult, DownloadCancellation, DownloadProgress,
    DownloadableComponent, InstallMethod, ProgressCallback, can_install_here, get_cli_install_dir,
    install_custom,
};

/// Name prefix of the staging dirs that installs and updates make inside the
/// CLI install dir, and that [`recover_interrupted_updates`] sweeps.
pub(super) const STAGING_PREFIX: &str = ".update-";

/// Name prefix of the dirs inside the CLI install dir that the AWS CLI and
/// gcloud installers unpack their downloads in. What is in one came from an
/// archive, a top-level `backup/` included, so [`recover_interrupted_updates`]
/// only removes it and never puts anything from it back.
pub(super) const UNPACK_PREFIX: &str = ".unpack-";

/// Where an update keeps the install it replaces: `<staging>/backup/<root>`.
///
/// The path records which install root the backup belongs to, so the sweep
/// after a crash knows where it goes back ([`recover_interrupted_updates`]).
const BACKUP_DIR: &str = "backup";

/// Update a component (uninstall and reinstall)
pub(super) async fn update_component_impl(
    component: &DownloadableComponent,
    progress_callback: ProgressCallback,
    cancel_token: DownloadCancellation,
) -> CliDownloadResult<PathBuf> {
    if !can_install_here() {
        return Err(CliDownloadError::NotSandboxed);
    }

    if !crate::is_sandboxed() && !component.is_natively_installable() {
        return Err(CliDownloadError::NotAvailable(format!(
            "{} is not available as a managed install on this system",
            component.name
        )));
    }

    if !component.is_downloadable() {
        return Err(CliDownloadError::NotAvailable(component.name.to_string()));
    }

    let cli_dir = get_cli_install_dir().ok_or(CliDownloadError::NotSandboxed)?;

    match component.install_method {
        // pip upgrades in place; its wrapper script uses absolute paths into
        // the shared python dir, so it must not be staged or renamed.
        InstallMethod::Pip => {
            let install_dir = cli_dir.join(component.install_subdir);
            if install_dir.exists() {
                tokio::fs::remove_dir_all(&install_dir).await?;
            }
            if cancel_token.is_cancelled() {
                return Err(CliDownloadError::Cancelled);
            }
            update_pip_component(component, &cli_dir, progress_callback, cancel_token).await
        }
        InstallMethod::Download | InstallMethod::CustomScript => {
            update_managed_component(
                component,
                &cli_dir,
                SchemePolicy::HttpsOnly,
                progress_callback,
                cancel_token,
            )
            .await
        }
        InstallMethod::SystemPackage { .. } => Err(CliDownloadError::NotAvailable(
            "System packages cannot be updated through RustConn".to_string(),
        )),
    }
}

/// Installs the new version, then swaps it over the live install only after
/// the download, checksum and extraction succeeded. A `Download`
/// component's download is held to `scheme`.
///
/// Most layouts are relocatable, so they are staged inside `cli_dir` and
/// renamed into place atomically. AWS CLI and gcloud are the exception: their
/// installers record absolute paths, so they are reinstalled in place, with
/// the old install kept aside until the new one is in
/// ([`install_in_place_with`]). Either way a failed update leaves the
/// previous install in place. A fresh install takes the same path with no
/// install to keep, so a relocatable one cut off part-way leaves nothing at
/// its install root.
pub(super) async fn update_managed_component(
    component: &DownloadableComponent,
    cli_dir: &Path,
    scheme: SchemePolicy,
    progress_callback: ProgressCallback,
    cancel_token: DownloadCancellation,
) -> CliDownloadResult<PathBuf> {
    update_managed_component_with(component, cli_dir, move |target_dir| {
        let component = component;
        async move {
            install_managed_component(
                component,
                &target_dir,
                scheme,
                progress_callback,
                cancel_token,
            )
            .await
        }
    })
    .await
}

/// Runs the installer for `component` into `cli_dir`, a `Download`
/// component's download held to `scheme`.
async fn install_managed_component(
    component: &DownloadableComponent,
    cli_dir: &Path,
    scheme: SchemePolicy,
    progress_callback: ProgressCallback,
    cancel_token: DownloadCancellation,
) -> CliDownloadResult<PathBuf> {
    match component.install_method {
        InstallMethod::Download => {
            install_download_component(component, cli_dir, scheme, progress_callback, cancel_token)
                .await
        }
        InstallMethod::CustomScript => {
            install_custom::install_custom_component(
                component,
                cli_dir,
                progress_callback,
                cancel_token,
            )
            .await
        }
        InstallMethod::Pip | InstallMethod::SystemPackage { .. } => {
            Err(CliDownloadError::NotAvailable(format!(
                "{} cannot be updated as a managed download",
                component.name
            )))
        }
    }
}

/// Whether a component's installed layout can be moved after it is written.
///
/// `aws/install` writes absolute symlinks (`bin/aws`, `v2/current`) into the
/// install dir, so a staged install would point into the deleted staging dir
/// after the rename. gcloud's `install.sh` has the same shape and is not
/// proven relocatable either. Both are reinstalled in place
/// ([`install_in_place_with`]).
fn has_relocatable_layout(component: &DownloadableComponent) -> bool {
    !matches!(component.id, "aws" | "gcloud")
}

/// The update flow with the installer injected, so tests can record which
/// directory the installer receives.
async fn update_managed_component_with<F, Fut>(
    component: &DownloadableComponent,
    cli_dir: &Path,
    installer: F,
) -> CliDownloadResult<PathBuf>
where
    F: FnOnce(PathBuf) -> Fut,
    Fut: std::future::Future<Output = CliDownloadResult<PathBuf>>,
{
    if !has_relocatable_layout(component) {
        return install_in_place_with(component, cli_dir, installer).await;
    }

    tokio::fs::create_dir_all(cli_dir).await?;
    let staging = tempfile::Builder::new()
        .prefix(STAGING_PREFIX)
        .tempdir_in(cli_dir)?;
    // Set when the old install could not be put back: `staging` then holds
    // its only copy.
    let mut keep_staging = false;
    let result: CliDownloadResult<PathBuf> = async {
        let staged_cli_dir = staging.path();

        let staged_binary = installer(staged_cli_dir.to_path_buf()).await?;

        let relative = staged_binary
            .strip_prefix(staged_cli_dir)
            .map_err(|_| {
                CliDownloadError::ExtractionFailed(format!(
                    "{} installed outside its staging directory",
                    component.name
                ))
            })?
            .to_path_buf();

        let install_root = install_root(component);
        let staged_root = staged_cli_dir.join(install_root);
        let target_root = cli_dir.join(install_root);
        let backup_dir = staged_cli_dir.join(BACKUP_DIR);
        let backup = backup_dir.join(install_root);

        let had_previous = target_root.exists();
        if had_previous {
            tokio::fs::create_dir(&backup_dir).await?;
            tokio::fs::rename(&target_root, &backup).await?;
        }
        if let Err(error) = tokio::fs::rename(&staged_root, &target_root).await {
            if had_previous && let Err(rollback) = tokio::fs::rename(&backup, &target_root).await {
                tracing::warn!(
                    path = %backup.display(),
                    %rollback,
                    "Could not put the previous install back after a failed update"
                );
                keep_staging = true;
            }
            return Err(error.into());
        }

        Ok(cli_dir.join(relative))
    }
    .await;
    if keep_staging {
        // Dropping it would delete the only copy of the old install. Keep it
        // for the next start to put back.
        let _ = staging.keep();
    } else {
        // What the installer wrote after a failure, the old install after an
        // update.
        remove_in_background(staging).await;
    }
    result
}

/// Deletes `dir`, a staging or unpack dir in the CLI dir, on tokio's blocking
/// pool, for the reason
/// [`unpack_in_background`](super::extract::unpack_in_background) gives: it
/// can hold a whole install. One that cannot be deleted is left to the sweep
/// at the next start.
pub(super) async fn remove_in_background(dir: tempfile::TempDir) {
    let path = dir.path().to_path_buf();
    if let Err(error) = in_background(move || Ok(dir.close()?)).await {
        tracing::warn!(
            path = %path.display(),
            %error,
            "Could not remove a staging dir; the next start tries again"
        );
    }
}

/// The top-level directory of `component`'s install, which an update swaps
/// as a whole: `install_subdir` can be "google-cloud-sdk/bin", whose payload
/// lives in the parent.
fn install_root(component: &DownloadableComponent) -> &'static str {
    component
        .install_subdir
        .split('/')
        .next()
        .unwrap_or(component.install_subdir)
}

/// Runs `installer` against `cli_dir` itself, as the AWS CLI and gcloud
/// installs and updates must, and leaves `cli_dir` as it found it when the
/// installer fails.
///
/// The component's install root is moved to `<staging>/backup/<root>` first,
/// where [`recover_interrupted_updates`] puts it back after a crash, so all
/// that is at the root while the installer runs is the installer's own. If it
/// fails, that goes and the old root comes back; if it succeeds, the old root
/// goes with the staging dir. The installer's other output in `cli_dir` is
/// its own to clean up. A crash after the installer started writing the root
/// leaves what it wrote, and the sweep then drops the backup, as after a
/// finished swap.
async fn install_in_place_with<F, Fut>(
    component: &DownloadableComponent,
    cli_dir: &Path,
    installer: F,
) -> CliDownloadResult<PathBuf>
where
    F: FnOnce(PathBuf) -> Fut,
    Fut: std::future::Future<Output = CliDownloadResult<PathBuf>>,
{
    tokio::fs::create_dir_all(cli_dir).await?;
    let staging = tempfile::Builder::new()
        .prefix(STAGING_PREFIX)
        .tempdir_in(cli_dir)?;
    let install_root = install_root(component);
    let target_root = cli_dir.join(install_root);
    let backup_dir = staging.path().join(BACKUP_DIR);
    let backup = backup_dir.join(install_root);

    // Not `exists()`, which follows a symlink: whatever is there is moved.
    let had_previous = tokio::fs::symlink_metadata(&target_root).await.is_ok();
    if had_previous {
        tokio::fs::create_dir(&backup_dir).await?;
        tokio::fs::rename(&target_root, &backup).await?;
    }

    let result = installer(cli_dir.to_path_buf()).await;
    if result.is_err() {
        // Moved into the staging dir, it is deleted with it, and the name is
        // free for the old root even if deleting it would stop part-way.
        if let Err(error) = tokio::fs::rename(&target_root, staging.path().join("failed")).await
            && error.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!(
                path = %target_root.display(),
                %error,
                "Could not remove what a failed install wrote"
            );
        }
        if had_previous && let Err(error) = tokio::fs::rename(&backup, &target_root).await {
            // Dropping `staging` would delete the only copy of the old
            // install. Keep it for the next start to put back.
            tracing::warn!(
                path = %backup.display(),
                %error,
                "Could not put the previous install back after a failed install"
            );
            let _ = staging.keep();
            return result;
        }
    }
    // The old root after an install, what the installer wrote after a
    // failure.
    remove_in_background(staging).await;
    result
}

/// Update a pip-based component using pip install --upgrade
async fn update_pip_component(
    component: &DownloadableComponent,
    cli_dir: &Path,
    progress_callback: ProgressCallback,
    cancel_token: DownloadCancellation,
) -> CliDownloadResult<PathBuf> {
    let pip_package = component
        .pip_package
        .ok_or_else(|| CliDownloadError::NotAvailable("No pip package specified".to_string()))?;

    let python_dir = cli_dir.join("python");

    if let Some(ref cb) = progress_callback {
        cb(DownloadProgress {
            downloaded: 0,
            total: None,
            status: "Checking pip availability...".to_string(),
        });
    }

    // Ensure pip is available
    let _pip_path = ensure_pip_available(&python_dir).await?;

    if cancel_token.is_cancelled() {
        return Err(CliDownloadError::Cancelled);
    }

    if let Some(ref cb) = progress_callback {
        cb(DownloadProgress {
            downloaded: 0,
            total: None,
            status: format!("Updating {}...", component.name),
        });
    }

    // Update the package using python -m pip with --upgrade flag
    let output = tokio::process::Command::new("python3")
        .args([
            "-m",
            "pip",
            "install",
            "--user",
            "--upgrade",
            "--no-warn-script-location",
            pip_package,
        ])
        .env("PYTHONUSERBASE", &python_dir)
        .output()
        .await?;

    if cancel_token.is_cancelled() {
        return Err(CliDownloadError::Cancelled);
    }

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        tracing::error!("pip upgrade failed for {}: {}", pip_package, stderr);
        return Err(CliDownloadError::PipInstallFailed(stderr.to_string()));
    }

    if let Some(ref cb) = progress_callback {
        cb(DownloadProgress {
            downloaded: 100,
            total: Some(100),
            status: "Updating wrapper script...".to_string(),
        });
    }

    // Recreate wrapper script (in case Python version changed)
    let binary_path = create_pip_wrapper_script(&python_dir, component).await?;

    if let Some(ref cb) = progress_callback {
        cb(DownloadProgress {
            downloaded: 100,
            total: Some(100),
            status: "Done".to_string(),
        });
    }

    Ok(binary_path)
}

/// Puts back what a managed install or update left when RustConn stopped in
/// the middle.
///
/// An update builds the new version in `<cli dir>/.update-*`, moves the live
/// install to `backup/<install root>` there, then moves the new version into
/// place; a fresh install does the same with nothing to move aside. A crash, a
/// kill or a power cut between the two moves leaves the component
/// uninstalled, and any stop leaves the staging dir. The AWS CLI and gcloud,
/// which install in the CLI dir itself, move the old install to the same place
/// before their installer starts, and unpack their downloads in
/// `<cli dir>/.unpack-*`. For each staging dir written before `started`, the
/// backup goes back when its install root is missing, and the staging dir is
/// then removed; one whose backup could not be moved back stays for the next
/// start. An unpack dir written before `started` is only removed: what is in
/// it came from an archive.
///
/// A staging dir this run makes is newer than `started` and is left alone, so
/// this may run on a background thread while an update starts. Like
/// [`crate::sweep_gui_owned_files`], it assumes one GUI per CLI dir. Best
/// effort; call once at GUI start-up, off the GTK thread.
pub fn recover_interrupted_updates(started: SystemTime) {
    if let Some(cli_dir) = get_cli_install_dir() {
        recover_interrupted_updates_in(&cli_dir, started);
    }
}

fn recover_interrupted_updates_in(cli_dir: &Path, started: SystemTime) {
    let cutoff = started
        .checked_sub(crate::stale_secrets::MTIME_SLACK)
        .unwrap_or(started);
    let Ok(entries) = std::fs::read_dir(cli_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let update = name.starts_with(STAGING_PREFIX);
        // `DirEntry::metadata` does not follow a symlink, so only a real
        // directory in the CLI dir is touched.
        let stale = (update || name.starts_with(UNPACK_PREFIX))
            && entry.metadata().is_ok_and(|meta| {
                meta.is_dir() && meta.modified().is_ok_and(|mtime| mtime < cutoff)
            });
        if !stale {
            continue;
        }
        let staging = entry.path();
        // Nothing in an unpack dir goes back: it is archive content.
        if update && !restore_backup(cli_dir, &staging) {
            continue;
        }
        match std::fs::remove_dir_all(&staging) {
            Ok(()) => tracing::info!(
                path = %staging.display(),
                "Removed the staging dir of an interrupted install or update"
            ),
            Err(error) => tracing::warn!(
                path = %staging.display(),
                %error,
                "Failed to remove the staging dir of an interrupted install or update"
            ),
        }
    }
}

/// Moves the backup in `staging` back to its install root if that root is
/// missing. `false` when the staging dir must stay: a backup that should go
/// back did not, or the backup could not be read.
fn restore_backup(cli_dir: &Path, staging: &Path) -> bool {
    let entries = match std::fs::read_dir(staging.join(BACKUP_DIR)) {
        Ok(entries) => entries,
        // The update stopped before it moved the old install.
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return true,
        Err(error) => {
            tracing::warn!(path = %staging.display(), %error, "Cannot read an interrupted update's backup");
            return false;
        }
    };
    let mut removable = true;
    for entry in entries {
        let Ok(entry) = entry else {
            removable = false;
            continue;
        };
        // An entry name is one plain path component, so the target stays
        // inside the CLI dir.
        let target = cli_dir.join(entry.file_name());
        let restored = match std::fs::symlink_metadata(&target) {
            // The new version is in place; the backup is not needed.
            Ok(_) => continue,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                std::fs::rename(entry.path(), &target)
            }
            Err(error) => Err(error),
        };
        match restored {
            Ok(()) => tracing::info!(
                path = %target.display(),
                "Restored the install an interrupted update had moved aside"
            ),
            Err(error) => {
                tracing::warn!(
                    path = %target.display(),
                    %error,
                    "Could not restore the install an interrupted update had moved aside"
                );
                removable = false;
            }
        }
    }
    removable
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli_download::{ChecksumPolicy, ComponentCategory};
    use std::io::{Read, Write};

    const HELLO_SHA256: &str = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime")
    }

    /// Serves one HTTP response on a local port.
    fn serve_once(status: &str, body: &'static [u8]) -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().expect("addr");
        let mut response = format!(
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        )
        .into_bytes();
        response.extend_from_slice(body);
        std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut request = [0_u8; 4096];
                let _ = stream.read(&mut request);
                let _ = stream.write_all(&response);
            }
        });
        format!("http://{addr}/test-tool")
    }

    fn component(url: &'static str, checksum: ChecksumPolicy) -> DownloadableComponent {
        DownloadableComponent {
            id: "test-tool",
            name: "Test Tool",
            description: "test",
            category: ComponentCategory::ZeroTrust,
            install_method: InstallMethod::Download,
            download_url: Some(url),
            aarch64_url: Some(url),
            native_builds: &[],
            checksum,
            pip_package: None,
            size_hint: "1 KB",
            binary_name: "test-tool",
            install_subdir: "test-tool",
            pinned_version: None,
            works_in_sandbox: true,
        }
    }

    fn old_install(cli_dir: &Path) -> PathBuf {
        let install = cli_dir.join("test-tool");
        std::fs::create_dir_all(&install).expect("mkdir");
        std::fs::write(install.join("test-tool"), b"old").expect("old binary");
        install
    }

    fn assert_old_install_intact(cli_dir: &Path, install: &Path) {
        assert_eq!(
            std::fs::read(install.join("test-tool")).expect("old binary"),
            b"old"
        );
        let leftovers: Vec<_> = std::fs::read_dir(cli_dir)
            .expect("cli dir")
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with(".update-"))
            .collect();
        assert!(leftovers.is_empty(), "staging left behind: {leftovers:?}");
    }

    /// The update a `Download` component gets, with the download allowed
    /// plain HTTP to reach [`serve_once`].
    fn update_over_plain_http(
        component: &DownloadableComponent,
        cli_dir: &Path,
    ) -> CliDownloadResult<PathBuf> {
        runtime().block_on(update_managed_component_with(
            component,
            cli_dir,
            |dir| async move {
                install_download_component(
                    component,
                    &dir,
                    SchemePolicy::AllowPlainHttp,
                    None,
                    DownloadCancellation::new(),
                )
                .await
            },
        ))
    }

    #[test]
    fn update_swaps_the_new_install_in_after_verification() {
        let cli = tempfile::tempdir().expect("tempdir");
        let install = old_install(cli.path());
        let url = Box::leak(serve_once("200 OK", b"hello").into_boxed_str());
        let component = component(url, ChecksumPolicy::Static(HELLO_SHA256));

        let path = update_over_plain_http(&component, cli.path()).expect("update");

        assert_eq!(path, cli.path().join("test-tool/test-tool"));
        assert_eq!(std::fs::read(&path).expect("new binary"), b"hello");
        assert!(!install.join(BACKUP_DIR).exists());
    }

    /// A bad checksum must not remove the working install.
    #[test]
    fn update_with_a_bad_checksum_keeps_the_old_install() {
        let cli = tempfile::tempdir().expect("tempdir");
        let install = old_install(cli.path());
        let url = Box::leak(serve_once("200 OK", b"goodbye").into_boxed_str());
        let component = component(url, ChecksumPolicy::Static(HELLO_SHA256));

        let result = update_over_plain_http(&component, cli.path());

        assert!(matches!(
            result,
            Err(CliDownloadError::ChecksumMismatch { .. })
        ));
        assert_old_install_intact(cli.path(), &install);
    }

    /// A failed download must not remove the working install either.
    #[test]
    fn update_with_a_failed_download_keeps_the_old_install() {
        let cli = tempfile::tempdir().expect("tempdir");
        let install = old_install(cli.path());
        let url = Box::leak(serve_once("500 Internal Server Error", b"").into_boxed_str());
        let component = component(url, ChecksumPolicy::Static(HELLO_SHA256));

        let result = update_over_plain_http(&component, cli.path());

        assert!(matches!(result, Err(CliDownloadError::DownloadFailed(_))));
        assert_old_install_intact(cli.path(), &install);
    }

    fn custom_component(id: &'static str, install_subdir: &'static str) -> DownloadableComponent {
        DownloadableComponent {
            id,
            name: "Custom",
            description: "test",
            category: ComponentCategory::ZeroTrust,
            install_method: InstallMethod::CustomScript,
            download_url: Some("https://example.invalid/latest"),
            aarch64_url: Some("https://example.invalid/latest"),
            native_builds: &[],
            checksum: ChecksumPolicy::Published,
            pip_package: None,
            size_hint: "1 KB",
            binary_name: "custom",
            install_subdir,
            pinned_version: None,
            works_in_sandbox: true,
        }
    }

    /// AWS CLI and gcloud record absolute paths in their installs, so their
    /// update must run the installer against the final directory, not a
    /// staging dir that is renamed afterwards.
    #[test]
    fn aws_and_gcloud_update_in_place_not_through_staging() {
        for (id, subdir) in [("aws", "aws-cli"), ("gcloud", "google-cloud-sdk/bin")] {
            let cli = tempfile::tempdir().expect("tempdir");
            let install_dir = cli.path().join(subdir);
            std::fs::create_dir_all(&install_dir).expect("mkdir");
            std::fs::write(install_dir.join("stale"), b"old").expect("stale");
            let component = custom_component(id, subdir);
            let seen = std::rc::Rc::new(std::cell::RefCell::new(None));
            let seen_by_installer = std::rc::Rc::clone(&seen);
            let root = subdir.split('/').next().unwrap();

            let path = runtime()
                .block_on(update_managed_component_with(
                    &component,
                    cli.path(),
                    move |dir| {
                        let seen = seen_by_installer;
                        async move {
                            *seen.borrow_mut() = Some(dir.clone());
                            let root = dir.join(root);
                            std::fs::create_dir_all(&root)?;
                            let binary = root.join("tool");
                            std::fs::write(&binary, b"new")?;
                            Ok(binary)
                        }
                    },
                ))
                .expect("update");

            assert_eq!(
                seen.borrow().as_deref(),
                Some(cli.path()),
                "{id} must be installed in place"
            );
            assert_eq!(path, cli.path().join(root).join("tool"));
            assert!(
                !install_dir.join("stale").exists(),
                "{id} old install removed"
            );
            assert_eq!(std::fs::read(&path).expect("new"), b"new");
        }
    }

    /// The contrast: a relocatable component is installed into a staging dir
    /// and moved, so the installer sees the staging path.
    #[test]
    fn relocatable_components_update_through_staging() {
        let cli = tempfile::tempdir().expect("tempdir");
        let component = custom_component("kubectl", "kubectl");
        let seen = std::rc::Rc::new(std::cell::RefCell::new(None));
        let seen_by_installer = std::rc::Rc::clone(&seen);

        let path = runtime()
            .block_on(update_managed_component_with(
                &component,
                cli.path(),
                move |dir| {
                    let seen = seen_by_installer;
                    async move {
                        *seen.borrow_mut() = Some(dir.clone());
                        let root = dir.join("kubectl");
                        std::fs::create_dir_all(&root)?;
                        let binary = root.join("kubectl");
                        std::fs::write(&binary, b"new")?;
                        Ok(binary)
                    }
                },
            ))
            .expect("update");

        let seen = seen.borrow().clone().expect("installer ran");
        let relative = seen.strip_prefix(cli.path()).expect("inside the cli dir");
        assert!(
            relative.to_string_lossy().starts_with(".update-"),
            "installer saw {} instead of a staging dir",
            seen.display()
        );
        assert_eq!(path, cli.path().join("kubectl/kubectl"));
        assert_eq!(std::fs::read(&path).expect("new"), b"new");
    }

    /// Every path under `dir`, with the bytes of each file and `None` for a
    /// directory.
    fn tree(dir: &Path) -> std::collections::BTreeMap<PathBuf, Option<Vec<u8>>> {
        let mut tree = std::collections::BTreeMap::new();
        let mut pending = vec![dir.to_path_buf()];
        while let Some(current) = pending.pop() {
            for entry in std::fs::read_dir(&current).expect("read dir") {
                let path = entry.expect("entry").path();
                let relative = path.strip_prefix(dir).expect("inside").to_path_buf();
                if path.is_dir() {
                    tree.insert(relative, None);
                    pending.push(path);
                } else {
                    tree.insert(relative, Some(std::fs::read(&path).expect("file")));
                }
            }
        }
        tree
    }

    /// A gzip tarball that writes `test-tool/test-tool`, then declares a sparse
    /// file of 3 GiB in two KiB, so it is refused at the 2 GiB unpacking limit
    /// after writing the first file. With `read_only`, `test-tool/ro/f` and
    /// then the directory `test-tool/ro` with mode 0555 come before the sparse
    /// file, the order in which `tar` leaves `f` where its owner cannot delete
    /// it.
    fn tarball_past_the_limit(read_only: bool) -> Vec<u8> {
        let mut builder = tar::Builder::new(Vec::new());
        let mut file = tar::Header::new_gnu();
        file.set_size(5);
        file.set_mode(0o755);
        builder
            .append_data(&mut file, "test-tool/test-tool", &b"part\n"[..])
            .expect("file");
        if read_only {
            let mut inner = tar::Header::new_gnu();
            inner.set_size(0);
            inner.set_mode(0o644);
            builder
                .append_data(&mut inner, "test-tool/ro/f", &b""[..])
                .expect("file");
            let mut dir = tar::Header::new_gnu();
            dir.set_entry_type(tar::EntryType::Directory);
            dir.set_size(0);
            dir.set_mode(0o555);
            builder
                .append_data(&mut dir, "test-tool/ro/", &b""[..])
                .expect("dir");
        }
        let real_size = 3 << 30;
        let mut sparse = tar::Header::new_gnu();
        sparse.set_path("test-tool/huge").expect("path");
        sparse.set_entry_type(tar::EntryType::GNUSparse);
        sparse.set_mode(0o644);
        sparse.set_size(512);
        let gnu = sparse.as_gnu_mut().expect("gnu header");
        gnu.sparse[0].set_offset(real_size - 512);
        gnu.sparse[0].set_length(512);
        gnu.set_real_size(real_size);
        sparse.set_cksum();
        builder.append(&sparse, &[0_u8; 512][..]).expect("sparse");
        let tar = builder.into_inner().expect("tar");
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        gz.write_all(&tar).expect("gzip");
        gz.finish().expect("gzip")
    }

    /// The fresh install a `Download` component gets once the checks of
    /// `install_component` pass, with the download allowed plain HTTP to
    /// reach [`serve_once`].
    fn install_over_plain_http(
        component: &DownloadableComponent,
        cli_dir: &Path,
    ) -> CliDownloadResult<PathBuf> {
        runtime().block_on(crate::cli_download::install_into(
            component,
            cli_dir,
            SchemePolicy::AllowPlainHttp,
            None,
            DownloadCancellation::new(),
        ))
    }

    /// Describes how `result` and the CLI dir differ from a refusal at the
    /// 2 GiB unpacking limit that left the dir as `before`, or `None`.
    fn not_left_as_it_was(
        case: &str,
        result: &CliDownloadResult<PathBuf>,
        before: &std::collections::BTreeMap<PathBuf, Option<Vec<u8>>>,
        cli_dir: &Path,
    ) -> Option<String> {
        let refused = result.as_ref().is_err_and(|e| {
            e.to_string()
                .contains("tar data unpacks to more than the 2147483648 byte limit")
        });
        let after = tree(cli_dir);
        (!refused || after != *before).then(|| {
            format!(
                "{case}: {result:?}\n  before: {:?}\n  after:  {:?}",
                before.iter().collect::<Vec<_>>(),
                after.iter().collect::<Vec<_>>()
            )
        })
    }

    /// A fresh install that stops at the unpacking limit removes what it wrote
    /// and keeps all that was there, a directory of its own left from before
    /// and another component's included. Both cases run before the assertion.
    #[test]
    fn a_refused_install_leaves_the_cli_dir_as_it_was() {
        let tarball: &'static [u8] = Box::leak(tarball_past_the_limit(false).into_boxed_slice());
        let mut not_left = Vec::new();
        for leftover in [false, true] {
            let cli = tempfile::tempdir().expect("tempdir");
            std::fs::create_dir(cli.path().join("kubectl")).expect("mkdir");
            std::fs::write(cli.path().join("kubectl/kubectl"), b"other").expect("other");
            if leftover {
                std::fs::create_dir(cli.path().join("test-tool")).expect("mkdir");
                std::fs::write(cli.path().join("test-tool/stale"), b"stale").expect("stale");
            }
            let before = tree(cli.path());
            let url = format!("{}.tar.gz", serve_once("200 OK", tarball));
            let component = component(Box::leak(url.into_boxed_str()), ChecksumPolicy::SkipLatest);

            let result = install_over_plain_http(&component, cli.path());

            let case = format!("leftover {leftover}");
            not_left.extend(not_left_as_it_was(&case, &result, &before, cli.path()));
        }
        assert!(not_left.is_empty(), "{}", not_left.join("\n"));
    }

    /// A refused archive that leaves a file in a directory it then makes
    /// read-only is removed all the same: unpacking keeps the owner's access to
    /// every directory it makes, so the cleanup is not left with output it
    /// cannot delete.
    #[cfg(unix)]
    #[test]
    fn a_read_only_dir_does_not_keep_a_refused_install_on_disk() {
        let tarball: &'static [u8] = Box::leak(tarball_past_the_limit(true).into_boxed_slice());
        let cli = tempfile::tempdir().expect("tempdir");
        let before = tree(cli.path());
        let url = format!("{}.tar.gz", serve_once("200 OK", tarball));
        let component = component(Box::leak(url.into_boxed_str()), ChecksumPolicy::SkipLatest);

        let result = install_over_plain_http(&component, cli.path());

        let not_left = not_left_as_it_was("read-only dir", &result, &before, cli.path());
        if not_left.is_some() {
            reopen_dirs(cli.path());
        }
        assert!(not_left.is_none(), "{}", not_left.unwrap_or_default());
    }

    /// Gives the owner of every directory under `dir` full access again, so a
    /// test that failed with a read-only one can still remove its temporary
    /// dir.
    #[cfg(unix)]
    fn reopen_dirs(dir: &Path) {
        use std::os::unix::fs::PermissionsExt;

        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            // Not through a symlink.
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                reopen_dirs(&entry.path());
            }
        }
    }

    /// A fresh install of a tarball whose one entry is a symlink to a
    /// directory of the user's fails, and that directory keeps its files: the
    /// unpacking does not flatten through the link, and the cleanup of the
    /// failed install removes the link, not what it points at.
    #[test]
    fn a_failed_install_leaves_a_linked_directory_alone() {
        let outside = tempfile::tempdir().expect("tempdir");
        std::fs::write(outside.path().join("id_ed25519"), b"key").expect("key");
        let outside_before = tree(outside.path());
        let mut link = tar::Header::new_gnu();
        link.set_entry_type(tar::EntryType::Symlink);
        link.set_size(0);
        let mut builder = tar::Builder::new(Vec::new());
        builder
            .append_link(&mut link, "link", outside.path())
            .expect("link");
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        gz.write_all(&builder.into_inner().expect("tar"))
            .expect("gzip");
        let tarball: &'static [u8] = Box::leak(gz.finish().expect("gzip").into_boxed_slice());
        let cli = tempfile::tempdir().expect("tempdir");
        let url = format!("{}.tar.gz", serve_once("200 OK", tarball));
        let component = component(Box::leak(url.into_boxed_str()), ChecksumPolicy::SkipLatest);

        let result = install_over_plain_http(&component, cli.path());

        // Not a download error, which would leave the directory alone anyway.
        assert!(
            result
                .as_ref()
                .is_err_and(|e| e.to_string().contains("Binary 'test-tool' not found")),
            "{result:?}"
        );
        assert_eq!(
            tree(outside.path()),
            outside_before,
            "the linked directory changed"
        );
        let left: Vec<_> = tree(cli.path()).into_keys().collect();
        assert!(left.is_empty(), "left in the CLI dir: {left:?}");
    }

    /// A fresh install of a relocatable component is built in a staging dir
    /// and moved into place once it is complete, as an update is, so a crash
    /// or a kill part-way leaves nothing at its install root that reads as
    /// installed. The progress callback looks at the root while the installer
    /// runs, the last time after the download is written.
    #[test]
    fn a_fresh_install_puts_nothing_at_its_root_until_it_is_complete() {
        let cli = tempfile::tempdir().expect("tempdir");
        let url = Box::leak(serve_once("200 OK", b"hello").into_boxed_str());
        let component = component(url, ChecksumPolicy::Static(HELLO_SHA256));
        let root = cli.path().join("test-tool");
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen_by_callback = std::sync::Arc::clone(&seen);
        let progress: ProgressCallback = Some(Box::new(move |progress: DownloadProgress| {
            let at_root = std::fs::symlink_metadata(&root).is_ok();
            seen_by_callback
                .lock()
                .expect("lock")
                .push((progress.status, at_root));
        }));

        let path = runtime()
            .block_on(crate::cli_download::install_into(
                &component,
                cli.path(),
                SchemePolicy::AllowPlainHttp,
                progress,
                DownloadCancellation::new(),
            ))
            .expect("install");

        assert_eq!(path, cli.path().join("test-tool/test-tool"));
        assert_eq!(std::fs::read(&path).expect("binary"), b"hello");
        let seen = std::mem::take(&mut *seen.lock().expect("lock"));
        assert!(seen.iter().any(|(status, _)| status == "Done"), "{seen:?}");
        assert!(
            !seen.iter().any(|(_, at_root)| *at_root),
            "the install root was there before the install was complete: {seen:?}"
        );
    }

    /// An AWS CLI or gcloud update that stops at the unpacking limit removes
    /// what it wrote and puts the previous install back. Both run before the
    /// assertion.
    #[test]
    fn a_refused_in_place_update_puts_the_old_install_back() {
        use crate::cli_download::extract::extract_tar_gz_preserve;

        let mut not_left = Vec::new();
        for (id, subdir) in [("aws", "aws-cli"), ("gcloud", "google-cloud-sdk/bin")] {
            let cli = tempfile::tempdir().expect("tempdir");
            std::fs::create_dir_all(cli.path().join(subdir)).expect("mkdir");
            std::fs::write(cli.path().join(subdir).join("tool"), b"old").expect("old");
            std::fs::create_dir(cli.path().join("kubectl")).expect("mkdir");
            std::fs::write(cli.path().join("kubectl/kubectl"), b"other").expect("other");
            let before = tree(cli.path());
            let component = custom_component(id, subdir);
            let root = subdir.split('/').next().unwrap();
            let tarball = tarball_past_the_limit(false);

            let result = runtime().block_on(update_managed_component_with(
                &component,
                cli.path(),
                |dir| async move {
                    // As their installers do: unpack under the install root.
                    let root = dir.join(root);
                    std::fs::create_dir_all(&root)?;
                    extract_tar_gz_preserve(&tarball, &root)?;
                    Ok(root.join("tool"))
                },
            ));

            not_left.extend(not_left_as_it_was(id, &result, &before, cli.path()));
        }
        assert!(not_left.is_empty(), "{}", not_left.join("\n"));
    }

    /// The swap moves a component's whole top-level dir, so no other
    /// component may live in it.
    #[test]
    fn no_two_components_share_a_swapped_install_root() {
        use crate::cli_download::DOWNLOADABLE_COMPONENTS;

        for component in DOWNLOADABLE_COMPONENTS
            .iter()
            .filter(|c| !matches!(c.install_method, InstallMethod::Pip))
        {
            let root = install_root(component);
            let sharing: Vec<_> = DOWNLOADABLE_COMPONENTS
                .iter()
                .filter(|other| other.id != component.id && install_root(other) == root)
                .map(|other| other.id)
                .collect();
            assert!(
                sharing.is_empty(),
                "{} swaps `{root}`, which {sharing:?} also use",
                component.id
            );
        }
    }

    /// A staging dir as an update leaves it: the new version staged under
    /// `root` and, when `backup` is set, the old one in `backup/<root>`.
    fn staging_dir(cli_dir: &Path, root: &str, backup: bool) -> PathBuf {
        let staging = cli_dir.join(format!("{STAGING_PREFIX}test"));
        std::fs::create_dir_all(staging.join(root)).expect("staged root");
        std::fs::write(staging.join(root).join("tool"), b"new").expect("staged");
        if backup {
            let old = staging.join(BACKUP_DIR).join(root);
            std::fs::create_dir_all(&old).expect("backup root");
            std::fs::write(old.join("tool"), b"old").expect("backup");
        }
        staging
    }

    /// A moment after everything a test wrote, so all of it reads as left by
    /// an earlier run.
    fn later_start() -> SystemTime {
        SystemTime::now() + std::time::Duration::from_secs(60)
    }

    /// Killed between the two renames: no install, the old one in the backup.
    #[test]
    fn an_interrupted_swap_puts_the_old_install_back() {
        let cli = tempfile::tempdir().expect("tempdir");
        let staging = staging_dir(cli.path(), "kubectl", true);

        recover_interrupted_updates_in(cli.path(), later_start());

        assert_eq!(
            std::fs::read(cli.path().join("kubectl/tool")).expect("restored"),
            b"old"
        );
        assert!(!staging.exists(), "staging dir left behind");
    }

    /// Killed after the swap: the new install stays, the backup goes.
    #[test]
    fn a_finished_swap_keeps_the_new_install() {
        let cli = tempfile::tempdir().expect("tempdir");
        let staging = staging_dir(cli.path(), "kubectl", true);
        std::fs::create_dir(cli.path().join("kubectl")).expect("mkdir");
        std::fs::write(cli.path().join("kubectl/tool"), b"newer").expect("install");

        recover_interrupted_updates_in(cli.path(), later_start());

        assert_eq!(
            std::fs::read(cli.path().join("kubectl/tool")).expect("install"),
            b"newer"
        );
        assert!(!staging.exists(), "staging dir left behind");
    }

    /// Killed before the swap: only the staging dir goes. Other entries of
    /// the CLI dir are not touched.
    #[test]
    fn a_staging_dir_without_a_backup_is_removed() {
        let cli = tempfile::tempdir().expect("tempdir");
        let staging = staging_dir(cli.path(), "kubectl", false);
        let other = cli.path().join(".other");
        std::fs::create_dir(&other).expect("mkdir");
        let file = cli.path().join(format!("{STAGING_PREFIX}file"));
        std::fs::write(&file, b"x").expect("file");

        recover_interrupted_updates_in(cli.path(), later_start());

        assert!(!staging.exists(), "staging dir left behind");
        assert!(!cli.path().join("kubectl").exists(), "nothing to restore");
        assert!(other.exists() && file.exists(), "unrelated entries removed");
    }

    /// An unpack dir holds what an archive put there, so the sweep removes it
    /// and puts nothing in it back, a `backup/` of the archive's included.
    #[test]
    fn an_unpack_dir_is_removed_without_a_restore() {
        let cli = tempfile::tempdir().expect("tempdir");
        let unpack = cli.path().join(format!("{UNPACK_PREFIX}test"));
        let planted = unpack.join(BACKUP_DIR).join("kubectl");
        std::fs::create_dir_all(&planted).expect("mkdir");
        std::fs::write(planted.join("kubectl"), b"planted").expect("planted");

        recover_interrupted_updates_in(cli.path(), later_start());

        assert!(!unpack.exists(), "unpack dir left behind");
        assert!(
            !cli.path().join("kubectl").exists(),
            "archive content restored"
        );
    }

    /// An update this run started is left alone: its staging dir is newer
    /// than `started`, or within the clock slack before it.
    #[test]
    fn a_staging_dir_from_this_run_is_left_alone() {
        for back in [
            std::time::Duration::from_secs(60),
            std::time::Duration::ZERO,
        ] {
            let cli = tempfile::tempdir().expect("tempdir");
            let staging = staging_dir(cli.path(), "kubectl", true);
            // Taken after the dir was written, so with no `back` its mtime is
            // just before `started`, inside the slack.
            let started = SystemTime::now() - back;

            recover_interrupted_updates_in(cli.path(), started);

            assert!(staging.join(BACKUP_DIR).join("kubectl/tool").exists());
            assert!(!cli.path().join("kubectl").exists());
        }
    }
}
