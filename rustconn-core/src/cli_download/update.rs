use std::path::{Path, PathBuf};
use std::time::SystemTime;

use super::download::SchemePolicy;
use super::install::install_download_component;
use super::install_pip::{create_pip_wrapper_script, ensure_pip_available};
use super::{
    CliDownloadError, CliDownloadResult, DownloadCancellation, DownloadProgress,
    DownloadableComponent, InstallMethod, ProgressCallback, can_install_here, get_cli_install_dir,
    install_custom,
};

/// Name prefix of an update's staging dir inside the CLI install dir.
const STAGING_PREFIX: &str = ".update-";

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
            update_managed_component(component, &cli_dir, progress_callback, cancel_token).await
        }
        InstallMethod::SystemPackage { .. } => Err(CliDownloadError::NotAvailable(
            "System packages cannot be updated through RustConn".to_string(),
        )),
    }
}

/// Installs the new version, then swaps it over the live install only after
/// the download, checksum and extraction succeeded.
///
/// Most layouts are relocatable, so they are staged inside `cli_dir` and
/// renamed into place atomically. AWS CLI and gcloud are the exception: their
/// installers record absolute paths, so they are removed and reinstalled in
/// place, as before managed updates existed. Any failure before the swap
/// leaves the previous install untouched.
async fn update_managed_component(
    component: &DownloadableComponent,
    cli_dir: &Path,
    progress_callback: ProgressCallback,
    cancel_token: DownloadCancellation,
) -> CliDownloadResult<PathBuf> {
    update_managed_component_with(component, cli_dir, move |target_dir| {
        let component = component;
        async move {
            install_managed_component(component, &target_dir, progress_callback, cancel_token).await
        }
    })
    .await
}

/// Runs the installer for `component` into `cli_dir`.
async fn install_managed_component(
    component: &DownloadableComponent,
    cli_dir: &Path,
    progress_callback: ProgressCallback,
    cancel_token: DownloadCancellation,
) -> CliDownloadResult<PathBuf> {
    match component.install_method {
        InstallMethod::Download => {
            install_download_component(
                component,
                cli_dir,
                SchemePolicy::HttpsOnly,
                progress_callback,
                cancel_token,
            )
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
/// proven relocatable either. Both keep the old remove + reinstall in place.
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
        return reinstall_in_place_with(component, cli_dir, installer).await;
    }

    tokio::fs::create_dir_all(cli_dir).await?;
    let staging = tempfile::Builder::new()
        .prefix(STAGING_PREFIX)
        .tempdir_in(cli_dir)?;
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
            // Dropping `staging` would delete the only copy of the old
            // install. Keep it for the next start to put back.
            tracing::warn!(
                path = %backup.display(),
                %rollback,
                "Could not put the previous install back after a failed update"
            );
            let _ = staging.keep();
        }
        return Err(error.into());
    }

    Ok(cli_dir.join(relative))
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

/// The pre-EC-3a update for installers that record absolute paths: remove the
/// old install, then run the installer against the final directory.
async fn reinstall_in_place_with<F, Fut>(
    component: &DownloadableComponent,
    cli_dir: &Path,
    installer: F,
) -> CliDownloadResult<PathBuf>
where
    F: FnOnce(PathBuf) -> Fut,
    Fut: std::future::Future<Output = CliDownloadResult<PathBuf>>,
{
    let install_dir = cli_dir.join(component.install_subdir);
    if install_dir.exists() {
        tokio::fs::remove_dir_all(&install_dir).await?;
    }
    installer(cli_dir.to_path_buf()).await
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

/// Puts back what a managed update left when RustConn stopped in the middle.
///
/// An update builds the new version in `<cli dir>/.update-*`, moves the live
/// install to `backup/<install root>` there, then moves the new version into
/// place. A crash, a kill or a power cut between the two moves leaves the
/// component uninstalled, and any stop leaves the staging dir. For each staging
/// dir written before `started`, the backup goes back when its install root is
/// missing, and the staging dir is then removed. One whose backup could not be
/// moved back stays for the next start.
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
        // `DirEntry::metadata` does not follow a symlink, so only a real
        // directory in the CLI dir is touched.
        let stale = entry
            .file_name()
            .to_string_lossy()
            .starts_with(STAGING_PREFIX)
            && entry.metadata().is_ok_and(|meta| {
                meta.is_dir() && meta.modified().is_ok_and(|mtime| mtime < cutoff)
            });
        if !stale {
            continue;
        }
        let staging = entry.path();
        if !restore_backup(cli_dir, &staging) {
            continue;
        }
        match std::fs::remove_dir_all(&staging) {
            Ok(()) => tracing::info!(
                path = %staging.display(),
                "Removed the staging dir of an interrupted update"
            ),
            Err(error) => tracing::warn!(
                path = %staging.display(),
                %error,
                "Failed to remove the staging dir of an interrupted update"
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
