use std::path::{Path, PathBuf};

use super::install::install_download_component;
use super::install_pip::{create_pip_wrapper_script, ensure_pip_available};
use super::{
    CliDownloadError, CliDownloadResult, DownloadCancellation, DownloadProgress,
    DownloadableComponent, InstallMethod, ProgressCallback, can_install_here, get_cli_install_dir,
    install_custom,
};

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
            install_download_component(component, cli_dir, progress_callback, cancel_token).await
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
        .prefix(".update-")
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

    // Move the top-level install directory: install_subdir can be
    // "google-cloud-sdk/bin", whose payload lives in the parent.
    let install_root = component
        .install_subdir
        .split('/')
        .next()
        .unwrap_or(component.install_subdir);
    let staged_root = staged_cli_dir.join(install_root);
    let target_root = cli_dir.join(install_root);
    let backup = staged_cli_dir.join("previous");

    let had_previous = target_root.exists();
    if had_previous {
        tokio::fs::rename(&target_root, &backup).await?;
    }
    if let Err(error) = tokio::fs::rename(&staged_root, &target_root).await {
        if had_previous {
            let _ = tokio::fs::rename(&backup, &target_root).await;
        }
        return Err(error.into());
    }

    Ok(cli_dir.join(relative))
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

    #[test]
    fn update_swaps_the_new_install_in_after_verification() {
        let cli = tempfile::tempdir().expect("tempdir");
        let install = old_install(cli.path());
        let url = Box::leak(serve_once("200 OK", b"hello").into_boxed_str());
        let component = component(url, ChecksumPolicy::Static(HELLO_SHA256));

        let path = runtime()
            .block_on(update_managed_component(
                &component,
                cli.path(),
                None,
                DownloadCancellation::new(),
            ))
            .expect("update");

        assert_eq!(path, cli.path().join("test-tool/test-tool"));
        assert_eq!(std::fs::read(&path).expect("new binary"), b"hello");
        assert!(!install.join("previous").exists());
    }

    /// A bad checksum must not remove the working install.
    #[test]
    fn update_with_a_bad_checksum_keeps_the_old_install() {
        let cli = tempfile::tempdir().expect("tempdir");
        let install = old_install(cli.path());
        let url = Box::leak(serve_once("200 OK", b"goodbye").into_boxed_str());
        let component = component(url, ChecksumPolicy::Static(HELLO_SHA256));

        let result = runtime().block_on(update_managed_component(
            &component,
            cli.path(),
            None,
            DownloadCancellation::new(),
        ));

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

        let result = runtime().block_on(update_managed_component(
            &component,
            cli.path(),
            None,
            DownloadCancellation::new(),
        ));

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
            let seen_by_installer = seen.clone();
            let root = subdir.split('/').next().unwrap();

            let path = runtime()
                .block_on(update_managed_component_with(
                    &component,
                    cli.path(),
                    move |dir| {
                        let seen = seen_by_installer.clone();
                        async move {
                            *seen.borrow_mut() = Some(dir.to_path_buf());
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
        let seen_by_installer = seen.clone();

        let path = runtime()
            .block_on(update_managed_component_with(
                &component,
                cli.path(),
                move |dir| {
                    let seen = seen_by_installer.clone();
                    async move {
                        *seen.borrow_mut() = Some(dir.to_path_buf());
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
}
