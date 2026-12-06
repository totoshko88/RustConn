use super::{
    ChecksumPolicy, CliDownloadError, CliDownloadResult, DownloadCancellation, DownloadProgress,
    ProgressCallback,
};

/// Largest artifact a download may write to disk.
///
/// Registry components are at most a few hundred MB installed; 512 MiB is
/// above any real artifact and still bounds what a hostile or broken server
/// can make the app write. `Content-Length` is only a hint: the streamed byte
/// count is checked against the same ceiling.
pub(crate) const MAX_DOWNLOAD_BYTES: u64 = 512 * 1024 * 1024;

/// A downloaded artifact staged in a temporary file.
///
/// The file is deleted when this is dropped. Callers read it once for
/// verification/extraction; the download cap bounds that read.
pub(super) struct DownloadedFile {
    file: tempfile::NamedTempFile,
}

impl DownloadedFile {
    /// Reads the staged artifact. The download cap bounds the allocation.
    pub(super) fn into_bytes(self) -> CliDownloadResult<Vec<u8>> {
        Ok(std::fs::read(self.file.path())?)
    }
}

/// Which URL schemes a download accepts, redirects included.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SchemePolicy {
    /// `https://` only, the policy of every production download: a redirect
    /// to `http://` would let a network attacker swap a download whose
    /// checksum is not published (the `SkipLatest` components).
    HttpsOnly,
    /// Plain `http://` as well, for a test's local server. It exists only in
    /// test builds, so no production path can choose it.
    #[cfg(test)]
    AllowPlainHttp,
}

/// Download file with progress reporting, over HTTPS only.
///
/// The body is streamed to a temporary file. The server's `Content-Length` is
/// never used to size an allocation: a value above [`MAX_DOWNLOAD_BYTES`] is
/// refused before the body, and the streamed bytes are counted against the
/// same ceiling, so a missing or lying length cannot bypass it.
pub(super) async fn download_with_progress(
    url: &str,
    progress_callback: &ProgressCallback,
    cancel_token: &DownloadCancellation,
) -> CliDownloadResult<DownloadedFile> {
    download_with_progress_capped(
        url,
        SchemePolicy::HttpsOnly,
        MAX_DOWNLOAD_BYTES,
        progress_callback,
        cancel_token,
    )
    .await
}

/// [`download_with_progress`] with the scheme policy and the size cap given.
pub(super) async fn download_with_progress_capped(
    url: &str,
    scheme: SchemePolicy,
    max_bytes: u64,
    progress_callback: &ProgressCallback,
    cancel_token: &DownloadCancellation,
) -> CliDownloadResult<DownloadedFile> {
    use futures::StreamExt;

    // The read timeout is per chunk, so a large archive on a slow link still
    // completes while a stalled one fails.
    let client = reqwest::Client::builder()
        .https_only(scheme == SchemePolicy::HttpsOnly)
        .redirect(reqwest::redirect::Policy::limited(10))
        .connect_timeout(std::time::Duration::from_secs(30))
        .read_timeout(std::time::Duration::from_secs(60))
        .build()
        .map_err(|e| CliDownloadError::DownloadFailed(e.to_string()))?;

    let response = client
        .get(url)
        .send()
        .await
        .map_err(|e| CliDownloadError::DownloadFailed(e.to_string()))?;

    // Check for HTTP errors
    let status = response.status();
    if !status.is_success() {
        return Err(CliDownloadError::DownloadFailed(format!(
            "HTTP {} - {}",
            status.as_u16(),
            status.canonical_reason().unwrap_or("Unknown error")
        )));
    }

    let total_size = response.content_length();
    if total_size.is_some_and(|total| total > max_bytes) {
        return Err(CliDownloadError::TooLarge { limit: max_bytes });
    }

    let mut file = tempfile::Builder::new()
        .prefix("rustconn-download-")
        .tempfile()?;
    let mut downloaded: u64 = 0;

    let mut stream = response.bytes_stream();

    while let Some(chunk_result) = stream.next().await {
        // Check for cancellation
        if cancel_token.is_cancelled() {
            return Err(CliDownloadError::Cancelled);
        }

        let chunk = chunk_result.map_err(|e| CliDownloadError::DownloadFailed(e.to_string()))?;
        downloaded += chunk.len() as u64;
        if downloaded > max_bytes {
            return Err(CliDownloadError::TooLarge { limit: max_bytes });
        }
        std::io::Write::write_all(&mut file, &chunk)?;

        if let Some(cb) = progress_callback {
            cb(DownloadProgress {
                downloaded,
                total: total_size,
                status: format!("Downloading... {:.1} MB", downloaded as f64 / 1_000_000.0),
            });
        }
    }

    std::io::Write::flush(&mut file)?;
    Ok(DownloadedFile { file })
}

/// Verify SHA256 checksum of downloaded data
pub(super) fn verify_checksum(data: &[u8], expected: &str) -> CliDownloadResult<()> {
    use ring::digest::{Context, SHA256};

    let mut context = Context::new(&SHA256);
    context.update(data);
    let digest = context.finish();
    let actual = hex::encode(digest.as_ref());

    if actual != expected {
        return Err(CliDownloadError::ChecksumMismatch {
            expected: expected.to_string(),
            actual,
        });
    }

    Ok(())
}

/// Enforce a component's [`ChecksumPolicy`] against freshly downloaded bytes.
///
/// This is the single decision point that `install.rs`, `install_cloud.rs` and
/// the custom (`install_custom.rs`) installers all funnel through, so every
/// download path treats checksums identically:
/// - `Static` → verified against the pinned SHA256 (hard failure on mismatch),
/// - `SkipLatest` → allowed, but logged with a `warn!` so the skip is visible
///   in the logs rather than silent (these are "latest" URLs with no stable
///   published hash to pin against),
/// - `None` → refused ([`CliDownloadError::NoChecksum`]).
///
/// The custom installers previously never consulted the policy at all, so the
/// module's "all downloads are verified" claim was false for kubectl, tsh,
/// tailscale, boundary and hoop; routing them here fixes that.
pub(super) fn enforce_checksum_policy(
    policy: ChecksumPolicy,
    component_name: &str,
    bytes: &[u8],
) -> CliDownloadResult<()> {
    match policy {
        ChecksumPolicy::Static(expected) => verify_checksum(bytes, expected),
        ChecksumPolicy::SkipLatest => {
            tracing::warn!(
                "Skipping checksum for {component_name} (latest URL, no stable hash) — \
                 the download is not integrity-verified"
            );
            Ok(())
        }
        // The installer must verify against the published hash itself (see
        // `verify_published_sha256`); reaching here means it did not, so fail
        // closed rather than install unverified bytes.
        ChecksumPolicy::Published | ChecksumPolicy::None => Err(CliDownloadError::NoChecksum),
    }
}

/// Finds the SHA256 for `file_name` in a published checksum file.
///
/// Accepts a single-artifact `.sha256` file (a bare hash, optionally followed
/// by the name) and a multi-line `SHA256SUMS` / `checksums.txt` (`<hash>
/// [*]<path>` per line, matched on the last path component).
pub(super) fn find_published_sha256(text: &str, file_name: &str) -> Option<String> {
    let mut bare = None;
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        let Some(hash) = parts.next() else { continue };
        if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            continue;
        }
        let hash = hash.to_ascii_lowercase();
        match parts.next() {
            Some(name) => {
                let name = name.trim_start_matches('*');
                if name.rsplit('/').next() == Some(file_name) {
                    return Some(hash);
                }
            }
            None => bare = Some(hash),
        }
    }
    bare
}

/// Verifies `bytes` against the SHA256 upstream publishes at `sums_url` for
/// `file_name` ([`ChecksumPolicy::Published`]).
///
/// The hash comes from the same vendor as the artifact, so this catches a
/// corrupted, truncated or swapped download and a CDN serving the wrong
/// release, not a compromised vendor.
///
/// # Errors
///
/// [`CliDownloadError::DownloadFailed`] if the checksum file cannot be fetched,
/// [`CliDownloadError::NoChecksum`] if it has no entry for `file_name`, and
/// [`CliDownloadError::ChecksumMismatch`] if the hash differs.
pub(super) async fn verify_published_sha256(
    sums_url: &str,
    file_name: &str,
    bytes: &[u8],
) -> CliDownloadResult<()> {
    let client = reqwest::Client::builder()
        .timeout(super::HTTP_DOWNLOAD_TIMEOUT)
        .user_agent("RustConn")
        .build()
        .map_err(|e| CliDownloadError::DownloadFailed(e.to_string()))?;
    let response = client
        .get(sums_url)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|e| CliDownloadError::DownloadFailed(e.to_string()))?;
    let text = response
        .text()
        .await
        .map_err(|e| CliDownloadError::DownloadFailed(e.to_string()))?;
    let expected = find_published_sha256(&text, file_name).ok_or(CliDownloadError::NoChecksum)?;
    verify_checksum(bytes, &expected)?;
    tracing::info!(%file_name, "Download verified against the published SHA256");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    // SHA256 of the ASCII bytes "hello" — precomputed, so a Static policy over
    // exactly this input must verify and any other hash must be a mismatch.
    const HELLO_SHA256: &str = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";

    #[test]
    fn verify_checksum_accepts_matching_hash() {
        assert!(verify_checksum(b"hello", HELLO_SHA256).is_ok());
    }

    #[test]
    fn verify_checksum_rejects_wrong_hash() {
        // A mismatch (different bytes, same expected hash) must fail.
        assert!(matches!(
            verify_checksum(b"goodbye", HELLO_SHA256),
            Err(CliDownloadError::ChecksumMismatch { .. })
        ));
    }

    #[test]
    fn enforce_static_policy_verifies() {
        assert!(
            enforce_checksum_policy(ChecksumPolicy::Static(HELLO_SHA256), "test", b"hello").is_ok()
        );
        assert!(matches!(
            enforce_checksum_policy(ChecksumPolicy::Static(HELLO_SHA256), "test", b"tampered"),
            Err(CliDownloadError::ChecksumMismatch { .. })
        ));
    }

    #[test]
    fn enforce_skip_latest_allows_any_bytes() {
        // SkipLatest is not integrity-verified: it must succeed regardless of
        // content (the warning is a side effect we don't assert here).
        assert!(enforce_checksum_policy(ChecksumPolicy::SkipLatest, "test", b"anything").is_ok());
    }

    #[test]
    fn enforce_published_policy_fails_closed() {
        assert!(matches!(
            enforce_checksum_policy(ChecksumPolicy::Published, "test", b"anything"),
            Err(CliDownloadError::NoChecksum)
        ));
    }

    #[test]
    fn find_published_sha256_handles_every_upstream_format() {
        let h = HELLO_SHA256;
        // kubectl / tailscale: bare hash.
        assert_eq!(
            find_published_sha256(&format!("{h}\n"), "kubectl"),
            Some(h.into())
        );
        // teleport: hash + name.
        let tsh = format!("{h}  teleport-v18-linux-amd64-bin.tar.gz\n");
        assert_eq!(
            find_published_sha256(&tsh, "teleport-v18-linux-amd64-bin.tar.gz"),
            Some(h.into())
        );
        // hashicorp SHA256SUMS / goreleaser checksums.txt with paths and `*`.
        let other = "0".repeat(64);
        let sums = format!(
            "{other}  boundary_1_darwin_amd64.zip\n{h} *./dist/binaries/boundary_1_linux_amd64.zip\n"
        );
        assert_eq!(
            find_published_sha256(&sums, "boundary_1_linux_amd64.zip"),
            Some(h.into())
        );
        // Nearby inputs that must not match.
        assert_eq!(
            find_published_sha256(&sums, "boundary_1_linux_arm64.zip"),
            None
        );
        assert_eq!(find_published_sha256(&sums, "linux_amd64.zip"), None);
        assert_eq!(find_published_sha256("", "kubectl"), None);
        assert_eq!(find_published_sha256("<html>404</html>", "kubectl"), None);
        assert_eq!(find_published_sha256(&h[..63], "kubectl"), None);
        assert_eq!(
            find_published_sha256(&h.to_uppercase(), "kubectl"),
            Some(h.into()),
            "uppercase hex is normalised"
        );
    }

    #[test]
    fn enforce_none_policy_refuses() {
        assert!(matches!(
            enforce_checksum_policy(ChecksumPolicy::None, "test", b"anything"),
            Err(CliDownloadError::NoChecksum)
        ));
    }

    /// Serves one HTTP response on a local port. A test reaches it with
    /// [`SchemePolicy::AllowPlainHttp`] (production is HTTPS-only); the server
    /// thread ends after one request.
    fn serve_once(response: Vec<u8>) -> String {
        use std::io::{Read, Write};

        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = listener.local_addr().expect("addr");
        std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut request = [0_u8; 4096];
                let _ = stream.read(&mut request);
                let _ = stream.write_all(&response);
            }
        });
        format!("http://{addr}/artifact")
    }

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime")
    }

    fn download(url: &str, max_bytes: u64) -> CliDownloadResult<Vec<u8>> {
        runtime().block_on(async {
            download_with_progress_capped(
                url,
                SchemePolicy::AllowPlainHttp,
                max_bytes,
                &None,
                &DownloadCancellation::new(),
            )
            .await
            .and_then(DownloadedFile::into_bytes)
        })
    }

    /// The entry point every production download goes through refuses an
    /// `http://` URL, though the server there would answer 200.
    #[test]
    fn the_production_download_refuses_plain_http() {
        let url = serve_once(
            b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello".to_vec(),
        );
        let result = runtime().block_on(download_with_progress(
            &url,
            &None,
            &DownloadCancellation::new(),
        ));
        assert!(
            matches!(result, Err(CliDownloadError::DownloadFailed(_))),
            "a plain-HTTP download was not refused"
        );
    }

    #[test]
    fn a_download_streams_into_a_temp_file() {
        let url = serve_once(
            b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello".to_vec(),
        );
        assert_eq!(download(&url, 1024).expect("download"), b"hello");
    }

    /// The server's length is a claim, not an allocation: a body that would
    /// exceed the ceiling is refused before it is read.
    #[test]
    fn a_content_length_over_the_cap_is_refused() {
        let url = serve_once(
            b"HTTP/1.1 200 OK\r\nContent-Length: 4096\r\nConnection: close\r\n\r\n".to_vec(),
        );
        assert!(matches!(
            download(&url, 1024),
            Err(CliDownloadError::TooLarge { limit: 1024 })
        ));
    }

    /// A missing or lying length does not bypass the cap: the streamed bytes
    /// are counted too.
    #[test]
    fn a_body_over_the_cap_is_refused_without_a_content_length() {
        let mut response = b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n".to_vec();
        response.extend(std::iter::repeat_n(b'x', 2048));
        let url = serve_once(response);
        assert!(matches!(
            download(&url, 1024),
            Err(CliDownloadError::TooLarge { limit: 1024 })
        ));
    }
}
