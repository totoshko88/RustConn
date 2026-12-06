use std::path::{Path, PathBuf};

use super::download::{
    MAX_DOWNLOAD_BYTES, SchemePolicy, download_with_progress_capped, enforce_checksum_policy,
};
use super::extract::{
    extract_deb, extract_tar_gz, extract_zip, find_binary_in_dir, unpack_in_background,
};
use super::{
    CliDownloadError, CliDownloadResult, DownloadCancellation, DownloadProgress,
    DownloadableComponent, ProgressCallback,
};

/// Downloads, verifies and extracts a `Download` component into `cli_dir`.
///
/// Production callers pass [`SchemePolicy::HttpsOnly`], the only policy a
/// non-test build has.
pub(super) async fn install_download_component(
    component: &DownloadableComponent,
    cli_dir: &Path,
    scheme: SchemePolicy,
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
            status: format!("Downloading {}...", component.name),
        });
    }

    // Download with progress
    let bytes = download_with_progress_capped(
        url,
        scheme,
        MAX_DOWNLOAD_BYTES,
        &progress_callback,
        &cancel_token,
    )
    .await?
    .into_bytes()?;

    // Check cancellation before verification
    if cancel_token.is_cancelled() {
        return Err(CliDownloadError::Cancelled);
    }

    if let Some(ref cb) = progress_callback {
        cb(DownloadProgress {
            downloaded: bytes.len() as u64,
            total: Some(bytes.len() as u64),
            status: "Verifying checksum...".to_string(),
        });
    }

    // Verify checksum based on policy (shared with the cloud/custom installers).
    enforce_checksum_policy(component.checksum, component.name, &bytes)?;

    if let Some(ref cb) = progress_callback {
        cb(DownloadProgress {
            downloaded: bytes.len() as u64,
            total: Some(bytes.len() as u64),
            status: "Extracting...".to_string(),
        });
    }

    let install_dir = cli_dir.join(component.install_subdir);
    tokio::fs::create_dir_all(&install_dir).await?;

    // Determine file type and extract
    let bytes = match ArtifactKind::of_url(url) {
        ArtifactKind::Zip => unpack_in_background(extract_zip, bytes, &install_dir).await?,
        ArtifactKind::TarGz => unpack_in_background(extract_tar_gz, bytes, &install_dir).await?,
        ArtifactKind::Deb => unpack_in_background(extract_deb, bytes, &install_dir).await?,
        ArtifactKind::Binary => {
            let binary_path = install_dir.join(component.binary_name);
            tokio::fs::write(&binary_path, &bytes).await?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mut perms = tokio::fs::metadata(&binary_path).await?.permissions();
                perms.set_mode(0o755);
                tokio::fs::set_permissions(&binary_path, perms).await?;
            }
            bytes
        }
    };

    if let Some(ref cb) = progress_callback {
        cb(DownloadProgress {
            downloaded: bytes.len() as u64,
            total: Some(bytes.len() as u64),
            status: "Done".to_string(),
        });
    }

    // Try to find the binary - it might be in a subdirectory or have a different name
    let binary_path = find_binary_in_dir(&install_dir, component.binary_name)?;
    Ok(binary_path)
}

/// How [`install_download_component`] unpacks a download.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ArtifactKind {
    Zip,
    TarGz,
    Deb,
    /// A program, installed as it is.
    Binary,
}

impl ArtifactKind {
    /// The kind of the file `url` names: the last segment of its path, or the
    /// one before a trailing `download` segment, where SourceForge serves every
    /// file (`<file>/download`, the TigerVNC entry's form). The query and the
    /// fragment are not part of the name.
    #[expect(
        clippy::case_sensitive_file_extension_comparisons,
        reason = "the name is lowercased first, and the URLs come from the component registry"
    )]
    fn of_url(url: &str) -> Self {
        let path = url.split(['?', '#']).next().unwrap_or_default();
        let mut segments = path.rsplit('/');
        let mut name = segments.next().unwrap_or_default();
        if name.eq_ignore_ascii_case("download") {
            name = segments.next().unwrap_or_default();
        }
        let name = name.to_lowercase();
        if name.ends_with(".zip") {
            Self::Zip
        } else if name.ends_with(".tar.gz") || name.ends_with(".tgz") {
            Self::TarGz
        } else if name.ends_with(".deb") {
            Self::Deb
        } else {
            Self::Binary
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};

    use super::*;
    use crate::cli_download::{ChecksumPolicy, ComponentCategory, InstallMethod};

    /// Serves `body` once on a local port, whatever path is asked for, and
    /// returns the server's base URL.
    fn serve_once(body: Vec<u8>) -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let mut response = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        )
        .into_bytes();
        response.extend(body);
        std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut request = [0_u8; 4096];
                let _ = stream.read(&mut request);
                let _ = stream.write_all(&response);
            }
        });
        format!("http://{addr}")
    }

    /// Installs `component` into `cli_dir`, its download allowed plain HTTP to
    /// reach [`serve_once`].
    fn install_over_plain_http(
        component: &DownloadableComponent,
        cli_dir: &Path,
    ) -> CliDownloadResult<PathBuf> {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(install_download_component(
                component,
                cli_dir,
                SchemePolicy::AllowPlainHttp,
                None,
                DownloadCancellation::new(),
            ))
    }

    /// The TigerVNC entry's URL shape: SourceForge serves every file at
    /// `<file>/download`, so the URL does not end in the file's extension.
    #[test]
    fn a_tarball_served_at_a_download_url_is_unpacked() {
        let script = b"#!/bin/sh\n";
        let mut header = tar::Header::new_ustar();
        header.set_size(script.len() as u64);
        header.set_mode(0o755);
        let mut archive = tar::Builder::new(Vec::new());
        archive
            .append_data(
                &mut header,
                "tigervnc-1.16.2.x86_64/usr/bin/vncviewer",
                &script[..],
            )
            .unwrap();
        let mut tgz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        tgz.write_all(&archive.into_inner().unwrap()).unwrap();
        let url = format!(
            "{}/tigervnc-1.16.2.x86_64.tar.gz/download",
            serve_once(tgz.finish().unwrap())
        );
        let url: &'static str = Box::leak(url.into_boxed_str());
        let component = DownloadableComponent {
            id: "vncviewer",
            name: "TigerVNC Viewer",
            description: "test",
            category: ComponentCategory::ProtocolClient,
            install_method: InstallMethod::Download,
            download_url: Some(url),
            aarch64_url: Some(url),
            native_builds: &[],
            checksum: ChecksumPolicy::SkipLatest,
            pip_package: None,
            size_hint: "1 KB",
            binary_name: "vncviewer",
            install_subdir: "tigervnc",
            pinned_version: None,
            works_in_sandbox: true,
        };

        let cli = tempfile::tempdir().unwrap();
        let binary = install_over_plain_http(&component, cli.path()).unwrap();
        assert_eq!(binary, cli.path().join("tigervnc/usr/bin/vncviewer"));
        assert_eq!(std::fs::read(&binary).unwrap(), script);
    }

    /// How each URL of every `Download` entry in the registry is unpacked.
    /// Only the TigerVNC URLs end in `/download`; the SSM plugin `.deb` and
    /// the Cloudflare Tunnel program keep the kind their URL ends in.
    #[test]
    fn every_registry_download_url_names_its_artifact() {
        let kinds: Vec<_> = crate::cli_download::DOWNLOADABLE_COMPONENTS
            .iter()
            .filter(|c| c.install_method == InstallMethod::Download)
            .flat_map(|c| {
                c.download_url
                    .into_iter()
                    .chain(c.aarch64_url)
                    .chain(c.native_builds.iter().map(|build| build.url))
                    .map(move |url| (c.id, ArtifactKind::of_url(url)))
            })
            .collect();
        assert_eq!(
            kinds,
            [
                ("vncviewer", ArtifactKind::TarGz),
                ("vncviewer", ArtifactKind::TarGz),
                ("session-manager-plugin", ArtifactKind::Deb),
                ("session-manager-plugin", ArtifactKind::Deb),
                ("cloudflared", ArtifactKind::Binary),
                ("cloudflared", ArtifactKind::Binary),
            ]
        );
    }
}
