use std::path::{Path, PathBuf};

use super::download::{download_with_progress, enforce_checksum_policy, verify_checksum};
use super::extract::{
    extract_tar_gz_preserve, extract_zip, find_binary_recursive, in_background,
    unpack_in_background,
};
use super::update::{UNPACK_PREFIX, remove_in_background};
use super::{
    CliDownloadError, CliDownloadResult, DownloadCancellation, DownloadProgress,
    DownloadableComponent, ProgressCallback,
};

pub(super) async fn install_gcloud(
    component: &DownloadableComponent,
    cli_dir: &Path,
    progress_callback: ProgressCallback,
    cancel_token: DownloadCancellation,
) -> CliDownloadResult<PathBuf> {
    let url = component
        .download_url_for_arch()
        .ok_or_else(|| CliDownloadError::NotAvailable("No download URL".to_string()))?;

    if let Some(ref cb) = progress_callback {
        cb(DownloadProgress {
            downloaded: 0,
            total: None,
            status: "Downloading Google Cloud CLI...".to_string(),
        });
    }

    let bytes = download_with_progress(url, &progress_callback, &cancel_token)
        .await?
        .into_bytes()?;

    if cancel_token.is_cancelled() {
        return Err(CliDownloadError::Cancelled);
    }

    enforce_checksum_policy(component.checksum, component.name, &bytes)?;

    if let Some(ref cb) = progress_callback {
        cb(DownloadProgress {
            downloaded: bytes.len() as u64,
            total: Some(bytes.len() as u64),
            status: "Extracting...".to_string(),
        });
    }

    let bytes = unpack_in_background(unpack_gcloud, bytes, cli_dir).await?;

    if cancel_token.is_cancelled() {
        return Err(CliDownloadError::Cancelled);
    }

    if let Some(ref cb) = progress_callback {
        cb(DownloadProgress {
            downloaded: bytes.len() as u64,
            total: Some(bytes.len() as u64),
            status: "Running install script...".to_string(),
        });
    }

    // Run install.sh
    let install_script = cli_dir.join("google-cloud-sdk/install.sh");
    if install_script.exists() {
        let mut cmd = tokio::process::Command::new("bash");
        cmd.args([
            install_script.to_str().unwrap_or("install.sh"),
            "--quiet",
            "--path-update=false",
            "--command-completion=false",
            "--usage-reporting=false",
        ]);

        if crate::flatpak::is_flatpak()
            && let Some(config_dir) = crate::flatpak::get_flatpak_gcloud_config_dir()
        {
            cmd.env("CLOUDSDK_CONFIG", &config_dir);
        } else if crate::snap::is_snap()
            && let Some(config_dir) = crate::snap::get_snap_gcloud_config_dir()
        {
            cmd.env("CLOUDSDK_CONFIG", &config_dir);
        }

        let output = cmd.output().await?;

        if !output.status.success() {
            tracing::warn!(
                "gcloud install.sh returned non-zero: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
    } else {
        tracing::warn!("gcloud install.sh not found at {:?}", install_script);
    }

    if let Some(ref cb) = progress_callback {
        cb(DownloadProgress {
            downloaded: bytes.len() as u64,
            total: Some(bytes.len() as u64),
            status: "Done".to_string(),
        });
    }

    let binary_path = cli_dir.join("google-cloud-sdk/bin/gcloud");
    if binary_path.exists() {
        Ok(binary_path)
    } else {
        tracing::error!("gcloud binary not found at {:?}", binary_path);
        if let Ok(entries) = std::fs::read_dir(cli_dir) {
            for entry in entries.flatten() {
                tracing::debug!("  cli_dir contains: {:?}", entry.path());
            }
        }
        let sdk_dir = cli_dir.join("google-cloud-sdk");
        if sdk_dir.exists()
            && let Ok(entries) = std::fs::read_dir(&sdk_dir)
        {
            for entry in entries.flatten() {
                tracing::debug!("  google-cloud-sdk contains: {:?}", entry.path());
            }
        }
        Err(CliDownloadError::ExtractionFailed(
            "gcloud binary not found. Check logs for details.".to_string(),
        ))
    }
}

/// Unpacks the gcloud archive `bytes` to `cli_dir/google-cloud-sdk`.
///
/// The archive goes to an unpack dir first ([`UNPACK_PREFIX`]), so nothing
/// beside its `google-cloud-sdk/` reaches the CLI dir, and nothing at all of
/// an archive that is refused.
fn unpack_gcloud(bytes: &[u8], cli_dir: &Path) -> CliDownloadResult<()> {
    let staging = tempfile::Builder::new()
        .prefix(UNPACK_PREFIX)
        .tempdir_in(cli_dir)?;
    extract_tar_gz_preserve(bytes, staging.path())?;
    let unpacked = staging.path().join("google-cloud-sdk");
    // Not `is_dir()`, which follows a symlink out of the staging dir.
    if !std::fs::symlink_metadata(&unpacked).is_ok_and(|meta| meta.is_dir()) {
        return Err(CliDownloadError::ExtractionFailed(
            "the archive has no google-cloud-sdk directory".to_string(),
        ));
    }
    std::fs::rename(unpacked, cli_dir.join("google-cloud-sdk"))?;
    Ok(())
}

/// Install AWS CLI v2
pub(super) async fn install_aws_cli(
    component: &DownloadableComponent,
    cli_dir: &Path,
    progress_callback: ProgressCallback,
    cancel_token: DownloadCancellation,
) -> CliDownloadResult<PathBuf> {
    let url = component
        .download_url_for_arch()
        .ok_or_else(|| CliDownloadError::NotAvailable("No download URL".to_string()))?;

    if let Some(ref cb) = progress_callback {
        cb(DownloadProgress {
            downloaded: 0,
            total: None,
            status: "Downloading AWS CLI...".to_string(),
        });
    }

    let bytes = download_with_progress(url, &progress_callback, &cancel_token)
        .await?
        .into_bytes()?;

    if cancel_token.is_cancelled() {
        return Err(CliDownloadError::Cancelled);
    }

    enforce_checksum_policy(component.checksum, component.name, &bytes)?;

    if let Some(ref cb) = progress_callback {
        cb(DownloadProgress {
            downloaded: bytes.len() as u64,
            total: Some(bytes.len() as u64),
            status: "Extracting...".to_string(),
        });
    }

    // Unpacked and removed on the blocking pool, on every way out: a refused
    // archive, a cancel and a failed installer included.
    let unpack_in = cli_dir.to_path_buf();
    let (bytes, unpacked) = in_background(move || {
        let unpacked = tempfile::Builder::new()
            .prefix(UNPACK_PREFIX)
            .tempdir_in(&unpack_in)?;
        extract_zip(&bytes, unpacked.path())?;
        Ok((bytes, unpacked))
    })
    .await?;

    let install_dir = cli_dir.join("aws-cli");
    let installed = if cancel_token.is_cancelled() {
        Err(CliDownloadError::Cancelled)
    } else {
        if let Some(ref cb) = progress_callback {
            cb(DownloadProgress {
                downloaded: bytes.len() as u64,
                total: Some(bytes.len() as u64),
                status: "Running installer...".to_string(),
            });
        }
        run_aws_installer(unpacked.path(), &install_dir).await
    };
    remove_in_background(unpacked).await;
    installed?;

    if let Some(ref cb) = progress_callback {
        cb(DownloadProgress {
            downloaded: bytes.len() as u64,
            total: Some(bytes.len() as u64),
            status: "Done".to_string(),
        });
    }

    let binary_path = install_dir.join("bin/aws");
    if binary_path.exists() {
        return Ok(binary_path);
    }

    let v2_binary = install_dir.join("v2/current/bin/aws");
    if v2_binary.exists() {
        return Ok(v2_binary);
    }

    if let Some(found) = find_binary_recursive(&install_dir, "aws", 5) {
        return Ok(found);
    }

    tracing::error!("AWS CLI binary not found after installation");
    Err(CliDownloadError::ExtractionFailed(
        "AWS CLI binary not found. Check logs for details.".to_string(),
    ))
}

/// Runs the AWS CLI installer that the zip put in `unpacked`, installing into
/// `install_dir`.
async fn run_aws_installer(unpacked: &Path, install_dir: &Path) -> CliDownloadResult<()> {
    let install_script = unpacked.join("aws/install");

    if install_script.exists() {
        let output = tokio::process::Command::new(&install_script)
            .args([
                "--install-dir",
                install_dir.to_str().unwrap_or("aws-cli"),
                "--bin-dir",
                install_dir.join("bin").to_str().unwrap_or("bin"),
                "--update",
            ])
            .output()
            .await?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            tracing::warn!("AWS CLI installer returned non-zero: {}", stderr);
        }
    } else {
        tracing::warn!("AWS CLI installer not found at {:?}", install_script);
        if let Some(found) = find_binary_recursive(unpacked, "install", 3) {
            tracing::info!("Found installer at {:?}", found);
            let output = tokio::process::Command::new(&found)
                .args([
                    "--install-dir",
                    install_dir.to_str().unwrap_or("aws-cli"),
                    "--bin-dir",
                    install_dir.join("bin").to_str().unwrap_or("bin"),
                    "--update",
                ])
                .output()
                .await?;

            if !output.status.success() {
                let stderr = String::from_utf8_lossy(&output.stderr);
                tracing::warn!("AWS CLI installer returned non-zero: {}", stderr);
            }
        }
    }
    Ok(())
}

/// Installs Bitwarden CLI by auto-detecting the latest version from GitHub.
pub(super) async fn install_bitwarden(
    component: &DownloadableComponent,
    cli_dir: &Path,
    progress_callback: ProgressCallback,
    cancel_token: DownloadCancellation,
) -> CliDownloadResult<PathBuf> {
    if let Some(ref cb) = progress_callback {
        cb(DownloadProgress {
            downloaded: 0,
            total: None,
            status: "Detecting latest Bitwarden CLI version...".to_string(),
        });
    }

    let client = reqwest::Client::builder()
        .timeout(super::HTTP_DOWNLOAD_TIMEOUT)
        .user_agent("RustConn")
        .build()
        .map_err(|e| CliDownloadError::DownloadFailed(e.to_string()))?;

    let response = client
        .get("https://api.github.com/repos/bitwarden/clients/releases?per_page=30")
        .send()
        .await
        .map_err(|e| CliDownloadError::DownloadFailed(e.to_string()))?
        .text()
        .await
        .map_err(|e| CliDownloadError::DownloadFailed(e.to_string()))?;

    if cancel_token.is_cancelled() {
        return Err(CliDownloadError::Cancelled);
    }

    let tag_re = regex::Regex::new(r#""tag_name"\s*:\s*"cli-v([^"]+)""#)
        .map_err(|e| CliDownloadError::NotAvailable(format!("Regex error: {e}")))?;

    let version = tag_re
        .captures(&response)
        .and_then(|caps| caps.get(1))
        .map(|m| m.as_str().to_string())
        .ok_or_else(|| {
            CliDownloadError::NotAvailable(
                "Could not detect latest Bitwarden CLI version from GitHub API".to_string(),
            )
        })?;

    let asset_name = format!("bw-linux-{version}.zip");
    let download_url = format!(
        "https://github.com/bitwarden/clients/releases/download/cli-v{version}/{asset_name}"
    );
    // GitHub publishes a SHA256 `digest` per release asset; without it the
    // download is refused rather than installed unverified.
    let expected_sha256 = github_asset_sha256(&response, &format!("cli-v{version}"), &asset_name)
        .ok_or(CliDownloadError::NoChecksum)?;

    tracing::info!(%version, %download_url, "Bitwarden CLI: detected latest version");

    if let Some(ref cb) = progress_callback {
        cb(DownloadProgress {
            downloaded: 0,
            total: None,
            status: format!("Downloading Bitwarden CLI {version}..."),
        });
    }

    let bytes = download_with_progress(&download_url, &progress_callback, &cancel_token)
        .await?
        .into_bytes()?;

    if cancel_token.is_cancelled() {
        return Err(CliDownloadError::Cancelled);
    }

    verify_checksum(&bytes, &expected_sha256)?;

    if let Some(ref cb) = progress_callback {
        cb(DownloadProgress {
            downloaded: bytes.len() as u64,
            total: Some(bytes.len() as u64),
            status: "Extracting Bitwarden CLI...".to_string(),
        });
    }

    let install_dir = cli_dir.join(component.install_subdir);
    tokio::fs::create_dir_all(&install_dir).await?;

    let bytes = unpack_in_background(extract_zip, bytes, &install_dir).await?;

    let binary_path = install_dir.join(component.binary_name);
    if !binary_path.exists() {
        return Err(CliDownloadError::NotAvailable(
            "bw binary not found after extraction".to_string(),
        ));
    }

    let version_file = install_dir.join(".version");
    tokio::fs::write(&version_file, &version).await?;

    if let Some(ref cb) = progress_callback {
        cb(DownloadProgress {
            downloaded: bytes.len() as u64,
            total: Some(bytes.len() as u64),
            status: format!("Bitwarden CLI {version} installed successfully"),
        });
    }

    Ok(binary_path)
}

/// Installs 1Password CLI by auto-detecting the latest version.
pub(super) async fn install_1password(
    component: &DownloadableComponent,
    cli_dir: &Path,
    progress_callback: ProgressCallback,
    cancel_token: DownloadCancellation,
) -> CliDownloadResult<PathBuf> {
    if let Some(ref cb) = progress_callback {
        cb(DownloadProgress {
            downloaded: 0,
            total: None,
            status: "Detecting latest 1Password CLI version...".to_string(),
        });
    }

    let client = reqwest::Client::builder()
        .timeout(super::HTTP_DOWNLOAD_TIMEOUT)
        .build()
        .map_err(|e| CliDownloadError::DownloadFailed(e.to_string()))?;

    let response = client
        .get("https://app-updates.agilebits.com/check/1/0/CLI2/en/2.0.0/N")
        .send()
        .await
        .map_err(|e| CliDownloadError::DownloadFailed(e.to_string()))?
        .text()
        .await
        .map_err(|e| CliDownloadError::DownloadFailed(e.to_string()))?;

    if cancel_token.is_cancelled() {
        return Err(CliDownloadError::Cancelled);
    }

    let version_re = regex::Regex::new(r#""version"\s*:\s*"([^"]+)""#)
        .map_err(|e| CliDownloadError::NotAvailable(format!("Regex error: {e}")))?;

    let version = version_re
        .captures(&response)
        .and_then(|caps| caps.get(1))
        .map(|m| m.as_str().to_string())
        .ok_or_else(|| {
            CliDownloadError::NotAvailable(
                "Could not detect latest 1Password CLI version from update API".to_string(),
            )
        })?;

    let arch = if cfg!(target_arch = "aarch64") {
        "arm64"
    } else {
        "amd64"
    };

    let download_url = format!(
        "https://cache.agilebits.com/dist/1P/op2/pkg/v{version}/op_linux_{arch}_v{version}.zip"
    );

    tracing::info!(%version, %download_url, "1Password CLI: detected latest version");

    if let Some(ref cb) = progress_callback {
        cb(DownloadProgress {
            downloaded: 0,
            total: None,
            status: format!("Downloading 1Password CLI {version}..."),
        });
    }

    let bytes = download_with_progress(&download_url, &progress_callback, &cancel_token)
        .await?
        .into_bytes()?;

    if cancel_token.is_cancelled() {
        return Err(CliDownloadError::Cancelled);
    }

    enforce_checksum_policy(component.checksum, component.name, &bytes)?;

    if let Some(ref cb) = progress_callback {
        cb(DownloadProgress {
            downloaded: bytes.len() as u64,
            total: Some(bytes.len() as u64),
            status: "Extracting 1Password CLI...".to_string(),
        });
    }

    let install_dir = cli_dir.join(component.install_subdir);
    tokio::fs::create_dir_all(&install_dir).await?;

    let bytes = unpack_in_background(extract_zip, bytes, &install_dir).await?;

    let binary_path = install_dir.join(component.binary_name);
    if !binary_path.exists() {
        return Err(CliDownloadError::NotAvailable(
            "op binary not found after extraction".to_string(),
        ));
    }

    let version_file = install_dir.join(".version");
    tokio::fs::write(&version_file, &version).await?;

    if let Some(ref cb) = progress_callback {
        cb(DownloadProgress {
            downloaded: bytes.len() as u64,
            total: Some(bytes.len() as u64),
            status: format!("1Password CLI {version} installed successfully"),
        });
    }

    Ok(binary_path)
}

/// The SHA256 GitHub publishes for `asset` of release `tag`, read from the
/// releases API JSON (`assets[].digest`, `"sha256:<hex>"`).
fn github_asset_sha256(releases_json: &str, tag: &str, asset: &str) -> Option<String> {
    let releases: Vec<serde_json::Value> = serde_json::from_str(releases_json).ok()?;
    let release = releases.iter().find(|r| r["tag_name"] == tag)?;
    let digest = release["assets"]
        .as_array()?
        .iter()
        .find(|a| a["name"] == asset)?["digest"]
        .as_str()?;
    let hex = digest.strip_prefix("sha256:")?;
    (hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| hex.to_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A gzip tar of `(path, contents)` files, then, if `past_the_limit`, a
    /// sparse file declaring 3 GiB, which the 2 GiB unpacking limit refuses.
    fn tarball(files: &[(&str, &[u8])], past_the_limit: bool) -> Vec<u8> {
        use std::io::Write;

        let mut builder = tar::Builder::new(Vec::new());
        for &(path, contents) in files {
            let mut header = tar::Header::new_gnu();
            header.set_size(contents.len() as u64);
            header.set_mode(0o755);
            builder.append_data(&mut header, path, contents).unwrap();
        }
        if past_the_limit {
            let real_size = 3 << 30;
            let mut sparse = tar::Header::new_gnu();
            sparse.set_path("google-cloud-sdk/huge").unwrap();
            sparse.set_entry_type(tar::EntryType::GNUSparse);
            sparse.set_mode(0o644);
            sparse.set_size(512);
            let gnu = sparse.as_gnu_mut().unwrap();
            gnu.sparse[0].set_offset(real_size - 512);
            gnu.sparse[0].set_length(512);
            gnu.set_real_size(real_size);
            sparse.set_cksum();
            builder.append(&sparse, &[0_u8; 512][..]).unwrap();
        }
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        gz.write_all(&builder.into_inner().unwrap()).unwrap();
        gz.finish().unwrap()
    }

    /// The names in `dir`, sorted.
    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    /// The gcloud archive unpacks in a staging dir: nothing of a refused one
    /// reaches the CLI dir, and of an accepted one only `google-cloud-sdk/`,
    /// whatever else it holds.
    #[test]
    fn gcloud_unpacks_only_its_sdk_dir_into_the_cli_dir() {
        let cli = tempfile::tempdir().unwrap();
        std::fs::create_dir(cli.path().join("kubectl")).unwrap();
        std::fs::write(cli.path().join("kubectl/kubectl"), b"other").unwrap();
        let gcloud = ("google-cloud-sdk/bin/gcloud", &b"#!/bin/sh\n"[..]);

        let refused = tarball(&[gcloud], true);
        let error = unpack_gcloud(&refused, cli.path()).unwrap_err().to_string();
        assert!(error.contains("tar data unpacks to more than"), "{error}");
        assert_eq!(names(cli.path()), ["kubectl"]);

        let crowded = tarball(
            &[gcloud, ("kubectl/kubectl", b"planted"), ("evil", b"x")],
            false,
        );
        unpack_gcloud(&crowded, cli.path()).unwrap();
        assert_eq!(names(cli.path()), ["google-cloud-sdk", "kubectl"]);
        assert_eq!(
            std::fs::read(cli.path().join("google-cloud-sdk/bin/gcloud")).unwrap(),
            b"#!/bin/sh\n"
        );
        assert_eq!(
            std::fs::read(cli.path().join("kubectl/kubectl")).unwrap(),
            b"other"
        );
    }

    #[test]
    fn github_asset_sha256_reads_the_matching_asset_only() {
        let h = "a".repeat(64);
        let json = format!(
            r#"[{{"tag_name":"web-v1","assets":[{{"name":"bw-linux-1.zip","digest":"sha256:{z}"}}]}},
                {{"tag_name":"cli-v1","assets":[
                    {{"name":"bw-linux-arm64-1.zip","digest":"sha256:{z}"}},
                    {{"name":"bw-linux-1.zip","digest":"sha256:{h}"}}]}}]"#,
            z = "0".repeat(64)
        );
        assert_eq!(
            github_asset_sha256(&json, "cli-v1", "bw-linux-1.zip"),
            Some(h)
        );
        // Nearby inputs: wrong tag, missing asset, no digest, bad digest, not JSON.
        assert_eq!(github_asset_sha256(&json, "cli-v2", "bw-linux-1.zip"), None);
        assert_eq!(github_asset_sha256(&json, "cli-v1", "bw-macos-1.zip"), None);
        let no_digest = r#"[{"tag_name":"cli-v1","assets":[{"name":"bw-linux-1.zip"}]}]"#;
        assert_eq!(
            github_asset_sha256(no_digest, "cli-v1", "bw-linux-1.zip"),
            None
        );
        let md5 =
            r#"[{"tag_name":"cli-v1","assets":[{"name":"bw-linux-1.zip","digest":"md5:abc"}]}]"#;
        assert_eq!(github_asset_sha256(md5, "cli-v1", "bw-linux-1.zip"), None);
        assert_eq!(
            github_asset_sha256("rate limited", "cli-v1", "bw-linux-1.zip"),
            None
        );
    }
}
