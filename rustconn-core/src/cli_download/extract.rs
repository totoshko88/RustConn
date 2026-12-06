use std::path::{Path, PathBuf};

use super::{CliDownloadError, CliDownloadResult};

/// Find a binary in a directory, searching recursively if needed
pub(super) fn find_binary_in_dir(dir: &Path, binary_name: &str) -> CliDownloadResult<PathBuf> {
    // First check direct path
    let direct = dir.join(binary_name);
    if direct.exists() {
        return Ok(direct);
    }

    // Check common subdirectories (including SSM plugin path)
    let common_subdirs = [
        "bin",
        "usr/bin",
        "usr/local/bin",
        "usr/local/sessionmanagerplugin/bin", // AWS SSM Plugin
    ];
    for subdir in common_subdirs {
        let path = dir.join(subdir).join(binary_name);
        if path.exists() {
            return Ok(path);
        }
    }

    // Search recursively
    if let Some(found) = find_binary_recursive(dir, binary_name, 5) {
        return Ok(found);
    }

    Err(CliDownloadError::ExtractionFailed(format!(
        "Binary '{}' not found in extracted files",
        binary_name
    )))
}

/// Recursively search for a binary by name in a directory tree.
///
/// Returns the first matching file path, or `None` if not found.
/// `max_depth` limits recursion to avoid traversing very deep trees.
pub fn find_binary_recursive(dir: &Path, binary_name: &str, max_depth: u32) -> Option<PathBuf> {
    if max_depth == 0 || !dir.exists() {
        return None;
    }

    let entries = std::fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_file() {
            if let Some(name) = path.file_name()
                && name == binary_name
            {
                return Some(path);
            }
        } else if path.is_dir()
            && let Some(found) = find_binary_recursive(&path, binary_name, max_depth - 1)
        {
            return Some(found);
        }
    }
    None
}

/// An archive unpacker: [`extract_zip`], [`extract_tar_gz`] and the like.
pub(super) type Unpack = fn(&[u8], &Path) -> CliDownloadResult<()>;

/// Runs `unpack` on `data` into `dest` on tokio's blocking pool, and gives
/// `data` back.
///
/// The installers are async, and the GUI runs them on the GTK main thread,
/// where unpacking a download of hundreds of MiB, in three passes for a
/// `.tar.gz`, would stop the window for seconds.
pub(super) async fn unpack_in_background(
    unpack: Unpack,
    data: Vec<u8>,
    dest: &Path,
) -> CliDownloadResult<Vec<u8>> {
    let dest = dest.to_path_buf();
    in_background(move || unpack(&data, &dest).map(|()| data)).await
}

/// Runs `work` on tokio's blocking pool, for the reason
/// [`unpack_in_background`] gives.
pub(super) async fn in_background<T: Send + 'static>(
    work: impl FnOnce() -> CliDownloadResult<T> + Send + 'static,
) -> CliDownloadResult<T> {
    match tokio::task::spawn_blocking(work).await {
        Ok(result) => result,
        // As if `work` had run on this thread.
        Err(error) if error.is_panic() => std::panic::resume_unwind(error.into_panic()),
        // Only a runtime that shuts down cancels a blocking task.
        Err(error) => Err(std::io::Error::other(error).into()),
    }
}

pub(super) fn extract_zip(data: &[u8], dest: &Path) -> CliDownloadResult<()> {
    unzip(data, dest, MAX_EXTRACTED_BYTES)
}

/// [`extract_zip`], refusing entries that unpack to more than `limit` bytes
/// together.
fn unzip(data: &[u8], dest: &Path, limit: u64) -> CliDownloadResult<()> {
    use std::io::Cursor;

    let cursor = Cursor::new(data);
    let mut archive = zip::ZipArchive::new(cursor)
        .map_err(|e| CliDownloadError::ExtractionFailed(e.to_string()))?;
    // What the entries still to come may unpack to.
    let mut room = limit;

    for i in 0..archive.len() {
        let mut file = archive
            .by_index(i)
            .map_err(|e| CliDownloadError::ExtractionFailed(e.to_string()))?;

        // enclosed_name() validates against path traversal (e.g. "../../../etc/passwd")
        let relative = file.enclosed_name().ok_or_else(|| {
            CliDownloadError::ExtractionFailed(format!(
                "zip entry has unsafe path: {:?}",
                file.name()
            ))
        })?;
        let outpath = dest.join(relative);

        if file.is_dir() {
            std::fs::create_dir_all(&outpath)?;
        } else {
            if let Some(parent) = outpath.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let mut outfile = std::fs::File::create(&outpath)?;
            let mut entry = CappedReader::new(&mut file, room);
            let copied = std::io::copy(&mut entry, &mut outfile);
            if entry.passed_limit() {
                return Err(DecodeError::TooLarge(limit).into_extraction_error("zip"));
            }
            room -= copied?;

            // Set executable permission on Unix
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                if let Some(mode) = file.unix_mode() {
                    std::fs::set_permissions(&outpath, std::fs::Permissions::from_mode(mode))?;
                }
            }
        }
    }

    Ok(())
}

/// Extract .deb package (ar archive containing data.tar.gz or data.tar.xz)
pub(super) fn extract_deb(data: &[u8], dest: &Path) -> CliDownloadResult<()> {
    use std::io::{Cursor, Read};

    let cursor = Cursor::new(data);
    let mut archive = ar::Archive::new(cursor);

    // Find and extract data.tar.* from the .deb
    while let Some(entry_result) = archive.next_entry() {
        let mut entry = entry_result
            .map_err(|e| CliDownloadError::ExtractionFailed(format!("ar read error: {e}")))?;

        let name = String::from_utf8_lossy(entry.header().identifier()).to_string();

        if name.starts_with("data.tar") {
            // Read the data archive
            let mut data_archive = Vec::new();
            entry
                .read_to_end(&mut data_archive)
                .map_err(|e| CliDownloadError::ExtractionFailed(format!("read data.tar: {e}")))?;

            // Extract based on compression type
            #[expect(
                clippy::case_sensitive_file_extension_comparisons,
                reason = "extension comes from a controlled allow-list, not user input - case is already normalised upstream"
            )]
            if name.ends_with(".gz") {
                extract_tar_gz(&data_archive, dest)?;
            } else if name.ends_with(".xz") {
                extract_tar_xz(&data_archive, dest)?;
            } else if name.ends_with(".zst") {
                extract_tar_zst(&data_archive, dest)?;
            } else {
                // Uncompressed tar
                extract_tar(&data_archive, dest)?;
            }

            return Ok(());
        }
    }

    Err(CliDownloadError::ExtractionFailed(
        "data.tar not found in .deb package".to_string(),
    ))
}

/// Extract uncompressed tar archive
pub(super) fn extract_tar(data: &[u8], dest: &Path) -> CliDownloadResult<()> {
    use std::io::Cursor;

    use tar::Archive;

    let cursor = Cursor::new(data);
    let mut archive = Archive::new(cursor);

    safe_unpack_tar(&mut archive, dest, MAX_EXTRACTED_BYTES)
}

/// Safely unpacks a tar archive with manual path traversal validation,
/// refusing entries whose sizes add up to more than `limit` bytes.
fn safe_unpack_tar<R: std::io::Read>(
    archive: &mut tar::Archive<R>,
    dest: &Path,
    limit: u64,
) -> CliDownloadResult<()> {
    let entries = archive
        .entries()
        .map_err(|e| CliDownloadError::ExtractionFailed(format!("failed to read tar: {e}")))?;
    // The size of a sparse entry is the whole file, of which the archive holds
    // only the data blocks, so a cap on the tar stream does not bound it.
    let mut unpacked: u64 = 0;

    for entry in entries {
        let mut entry =
            entry.map_err(|e| CliDownloadError::ExtractionFailed(format!("bad entry: {e}")))?;

        let path = entry
            .path()
            .map_err(|e| CliDownloadError::ExtractionFailed(format!("bad path: {e}")))?;

        // Reject entries with ".." components or absolute paths
        for component in path.components() {
            match component {
                std::path::Component::ParentDir => {
                    return Err(CliDownloadError::ExtractionFailed(format!(
                        "tar entry has unsafe path (..): {}",
                        path.display()
                    )));
                }
                std::path::Component::RootDir | std::path::Component::Prefix(_) => {
                    return Err(CliDownloadError::ExtractionFailed(format!(
                        "tar entry has absolute path: {}",
                        path.display()
                    )));
                }
                _ => {}
            }
        }

        // Where `unpack_in` puts the entry, without the trailing `/` of a
        // directory entry, through which `symlink_metadata` would follow a
        // link.
        let target = dest.join(path.components().collect::<PathBuf>());

        unpacked = unpacked.saturating_add(entry.size());
        if unpacked > limit {
            return Err(DecodeError::TooLarge(limit).into_extraction_error("tar"));
        }
        entry
            .unpack_in(dest)
            .map_err(|e| CliDownloadError::ExtractionFailed(format!("unpack failed: {e}")))?;
        owner_keeps_access(&target)
            .map_err(|e| CliDownloadError::ExtractionFailed(format!("unpack failed: {e}")))?;
    }

    Ok(())
}

/// Gives the owner read, write and search on `path` if it is a directory.
///
/// `tar` applies a directory entry's mode as it unpacks it, so an archive
/// that lists a directory after its contents with mode 0555 would keep them
/// where nothing can delete them: not the cleanup of a failed install, and not
/// the sweep at the next start. A symlink is left alone, and so is its
/// target; an entry that wrote nothing, such as a PAX global header, has
/// nothing to change.
#[cfg(unix)]
fn owner_keeps_access(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;

    if let Ok(meta) = std::fs::symlink_metadata(path)
        && meta.is_dir()
    {
        let mode = meta.permissions().mode() & 0o7777;
        if mode & 0o700 != 0o700 {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode | 0o700))?;
        }
    }
    Ok(())
}

/// Off Unix a directory's mode does not keep its owner out of it.
#[cfg(not(unix))]
fn owner_keeps_access(_path: &Path) -> std::io::Result<()> {
    Ok(())
}

/// Gzip member magic (RFC 1952, ID1 and ID2).
const GZIP_MAGIC: [u8; 2] = [0x1f, 0x8b];

/// Largest `data.tar` the zstd and xz paths unpack into memory.
///
/// The component registry has no size limit to take this from (`size_hint` is
/// display text). The one `.deb` component, the AWS Session Manager plugin,
/// unpacks to about 11 MB; 512 MiB is the ceiling `MAX_DOWNLOAD_BYTES` puts on
/// a download, and bounds the memory a decompression bomb can take.
const MAX_DECOMPRESSED_BYTES: u64 = 512 * 1024 * 1024;

/// Most an archive may unpack to disk: what a gzip stream decodes to, all the
/// entries of a zip together, and the sizes the entries of a tar declare.
///
/// Above [`MAX_DECOMPRESSED_BYTES`] because these paths stream to disk rather
/// than into memory, and because the registry's archives are larger. What the
/// current releases unpack to, amd64 and arm64, read from the gzip size
/// trailer or the zip central directory on 2026-12-03:
///
/// | Archive | Unpacked |
/// |---|---|
/// | Teleport 18.11.10 `.tar.gz` | 799 and 741 MiB |
/// | Google Cloud CLI `.tar.gz` | 471 and 461 MiB |
/// | AWS CLI v2 `.zip` | 265 and 258 MiB |
/// | HashiCorp Boundary 0.21.3 `.zip` | 238 and 223 MiB |
/// | Hoop.dev 1.336.0 `.tar.gz` | 214 and 201 MiB |
/// | Tailscale 1.106.3 `.tgz` | 75 and 70 MiB |
/// | 1Password CLI 2.43.0 `.zip` | 46 and 44 MiB |
/// | AWS SSM plugin `.deb`, its `data.tar.gz` | 10 and 9 MiB |
///
/// 2 GiB leaves Teleport room to grow and bounds what a decompression bomb
/// can write. What `tar` itself holds in memory on the gzip paths is bounded
/// by [`MAX_TAR_EXTENSION_BYTES`] instead.
const MAX_EXTRACTED_BYTES: u64 = 2 * 1024 * 1024 * 1024;

/// Largest GNU long-name, long-link or PAX extended header a tar may carry.
///
/// `tar` 0.4 reads each of these whole into memory before it yields the entry
/// it describes, and on the gzip paths, which read from the stream, only
/// [`MAX_EXTRACTED_BYTES`] would bound that read. A Linux path stops at 4096
/// bytes, so this is sixteen times what a long name or link can use, and room
/// for a PAX header's path, link, times and owner names.
const MAX_TAR_EXTENSION_BYTES: u64 = 64 * 1024;

/// Reads `inner`, failing once it yields more than `limit` bytes.
///
/// `Read::take` would end the stream there instead, and `tar` reads a stream
/// that ends at an entry boundary as a complete archive.
struct CappedReader<R> {
    inner: R,
    limit: u64,
    read: u64,
}

impl<R> CappedReader<R> {
    fn new(inner: R, limit: u64) -> Self {
        Self {
            inner,
            limit,
            read: 0,
        }
    }

    /// Whether `inner` went past the limit. The code reading this reader
    /// wraps the failed read in an error of its own, so this is how its
    /// caller tells that error from the others.
    fn passed_limit(&self) -> bool {
        self.read > self.limit
    }
}

impl<R: std::io::Read> std::io::Read for CappedReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        // One byte past the limit is enough to know it is passed.
        let room = self.limit.saturating_sub(self.read).saturating_add(1);
        let len = buf.len().min(usize::try_from(room).unwrap_or(usize::MAX));
        let n = self.inner.read(&mut buf[..len])?;
        self.read = self.read.saturating_add(n as u64);
        if self.passed_limit() {
            return Err(std::io::Error::other(format!(
                "more than the {} byte limit",
                self.limit
            )));
        }
        Ok(n)
    }
}

/// Why a decoder produced no `data.tar`.
#[derive(Debug)]
enum DecodeError {
    /// The output passed the size limit. Final: a fallback decoder would only
    /// unpack the same bomb.
    TooLarge(u64),
    /// The decoder rejected the data, for the reason given.
    Rejected(String),
}

impl DecodeError {
    /// The extraction error for data in the `codec` format (`"xz"`, `"zstd"`,
    /// `"gzip"`, `"zip"`, `"tar"`).
    fn into_extraction_error(self, codec: &str) -> CliDownloadError {
        CliDownloadError::ExtractionFailed(match self {
            Self::TooLarge(limit) => {
                format!("{codec} data unpacks to more than the {limit} byte limit")
            }
            Self::Rejected(reason) => format!("{codec} decompression failed: {reason}"),
        })
    }
}

/// Extract tar.xz archive
pub(super) fn extract_tar_xz(data: &[u8], dest: &Path) -> CliDownloadResult<()> {
    extract_tar(&decompress_xz(data, "xz", MAX_DECOMPRESSED_BYTES)?, dest)
}

/// Decompresses `.xz` data in process. The external `tool` (`xz`; tests name
/// one that does not exist) runs only on data the library rejects, so output
/// past `limit` fails without it.
///
/// Data both reject is decoded as gzip only when it starts with the gzip
/// magic: some files named `.xz` are really gzip, and anything else run through
/// a gzip decoder can only fail with an error that hides the real one.
fn decompress_xz(data: &[u8], tool: &str, limit: u64) -> CliDownloadResult<Vec<u8>> {
    // Concatenated streams are valid .xz, and `xz -d` reads them as well.
    let native = read_capped(lzma_rust2::XzReader::new(data, true), limit);
    match or_run_tool(native, tool, data, limit) {
        Err(DecodeError::Rejected(reason)) if data.starts_with(&GZIP_MAGIC) => {
            tracing::debug!(%reason, "xz rejected gzip data, decoding it as gzip");
            read_capped(flate2::read::GzDecoder::new(data), limit)
                .map_err(|e| e.into_extraction_error("gzip"))
        }
        decoded => decoded.map_err(|e| e.into_extraction_error("xz")),
    }
}

/// Extract tar.zst archive
pub(super) fn extract_tar_zst(data: &[u8], dest: &Path) -> CliDownloadResult<()> {
    extract_tar(&decompress_zst(data, "zstd", MAX_DECOMPRESSED_BYTES)?, dest)
}

/// Decompresses `.zst` data in process. The external `tool` (`zstd`; tests name
/// one that does not exist) runs only on data the library rejects, so output
/// past `limit` fails without it.
fn decompress_zst(data: &[u8], tool: &str, limit: u64) -> CliDownloadResult<Vec<u8>> {
    let native = zstd::stream::read::Decoder::with_buffer(data)
        .map_err(|e| DecodeError::Rejected(e.to_string()))
        .and_then(|decoder| read_capped(decoder, limit));
    or_run_tool(native, tool, data, limit).map_err(|e| e.into_extraction_error("zstd"))
}

/// Runs the external `tool` on `data` when the in-process decoder rejected it,
/// and keeps both reasons if the tool fails too. A result past `limit` is
/// final: the tool would only unpack the same bomb.
fn or_run_tool(
    native: Result<Vec<u8>, DecodeError>,
    tool: &str,
    data: &[u8],
    limit: u64,
) -> Result<Vec<u8>, DecodeError> {
    match native {
        Err(DecodeError::Rejected(reason)) => {
            tracing::debug!(%reason, "in-process decoding failed, running {tool}");
            run_decompressor(tool, data, limit).map_err(|e| match e {
                DecodeError::Rejected(external) => {
                    DecodeError::Rejected(format!("{reason}; {external}"))
                }
                too_large @ DecodeError::TooLarge(_) => too_large,
            })
        }
        decoded => decoded,
    }
}

/// Reads `reader` into memory, failing once it yields more than `limit` bytes.
fn read_capped(reader: impl std::io::Read, limit: u64) -> Result<Vec<u8>, DecodeError> {
    use std::io::Read;

    let mut out = Vec::new();
    reader
        .take(limit.saturating_add(1))
        .read_to_end(&mut out)
        .map_err(|e| DecodeError::Rejected(e.to_string()))?;
    if out.len() as u64 > limit {
        return Err(DecodeError::TooLarge(limit));
    }
    Ok(out)
}

/// Runs `tool -d -c` (`xz` and `zstd` share the flags) with `data` on stdin and
/// returns what it writes to stdout, failing once that passes `limit` bytes.
///
/// stdin and stderr are anonymous temporary files, which the OS deletes when
/// their last handle closes, so no exit path leaves a file behind in the install
/// directory. With stdout the only pipe, the tool cannot stall on a full stderr
/// pipe while stdout is being read.
fn run_decompressor(tool: &str, data: &[u8], limit: u64) -> Result<Vec<u8>, DecodeError> {
    use std::io::{Read, Seek, Write};
    use std::process::{Command, Stdio};

    let staging =
        |e: std::io::Error| DecodeError::Rejected(format!("cannot stage the {tool} input: {e}"));
    let mut input = tempfile::tempfile().map_err(staging)?;
    input
        .write_all(data)
        .and_then(|()| input.rewind())
        .map_err(staging)?;
    let mut errors = tempfile::tempfile().map_err(staging)?;

    let mut child = Command::new(tool)
        .args(["-d", "-c"])
        .stdin(input)
        .stdout(Stdio::piped())
        .stderr(errors.try_clone().map_err(staging)?)
        .spawn()
        .map_err(|e| DecodeError::Rejected(format!("{tool} command not available: {e}")))?;
    let output = match child.stdout.take() {
        Some(stdout) => read_capped(stdout, limit),
        None => Err(DecodeError::Rejected(format!("no stdout from {tool}"))),
    };
    if output.is_err() {
        // Past the limit, or stdout broke: stop the tool instead of waiting it out.
        let _ = child.kill();
    }
    let status = child
        .wait()
        .map_err(|e| DecodeError::Rejected(format!("{tool} did not finish: {e}")))?;
    let output = output?;
    if status.success() {
        return Ok(output);
    }
    let mut message = String::new();
    // Best effort: the exit status alone still says the tool failed.
    let _ = errors
        .rewind()
        .and_then(|()| errors.take(4096).read_to_string(&mut message));
    Err(DecodeError::Rejected(format!(
        "{tool} failed ({status}): {}",
        message.trim()
    )))
}

pub(super) fn extract_tar_gz(data: &[u8], dest: &Path) -> CliDownloadResult<()> {
    untar_gz(data, dest, MAX_EXTRACTED_BYTES)
}

/// [`extract_tar_gz`], refusing a tar of more than `limit` bytes.
fn untar_gz(data: &[u8], dest: &Path, limit: u64) -> CliDownloadResult<()> {
    // Each pass is capped, and the header check, which decodes the whole
    // stream, comes first.
    with_gzip_tar(data, limit, check_tar_headers)?;

    let top_dir = with_gzip_tar(data, limit, single_top_dir)?;

    // Extract to destination with path traversal validation
    with_gzip_tar(data, limit, |archive| safe_unpack_tar(archive, dest, limit))?;

    // If there's exactly one top-level directory, move its contents up
    if let Some(top_dir_name) = top_dir {
        let top_dir = dest.join(&top_dir_name);
        // Not `is_dir()`, which follows a symlink: an archive whose one entry
        // links to a directory of the user's would have that directory's
        // files moved into `dest`, and a failed install deletes `dest`.
        if std::fs::symlink_metadata(&top_dir).is_ok_and(|meta| meta.is_dir()) {
            if let Ok(dir_entries) = std::fs::read_dir(&top_dir) {
                for entry in dir_entries.flatten() {
                    let target = dest.join(entry.file_name());
                    // Both paths are in `dest`, on one filesystem and in
                    // directories the owner can write (`owner_keeps_access`),
                    // so this needs no copy fallback, which would follow a
                    // link that the rename moves as it is.
                    if !target.exists() {
                        std::fs::rename(entry.path(), &target)?;
                    }
                }
            }
            let _ = std::fs::remove_dir_all(&top_dir);
        }
    }

    Ok(())
}

/// The first path component that every entry of `archive` starts with, if
/// they all start with the same one.
///
/// Stops at the second distinct name, so it holds one name, however many
/// entries follow: names of up to [`MAX_TAR_EXTENSION_BYTES`] each would
/// otherwise add up to what the stream cap lets through. The header pass
/// before it has decoded the whole stream, so stopping skips no check.
fn single_top_dir<R: std::io::Read>(
    archive: &mut tar::Archive<R>,
) -> CliDownloadResult<Option<String>> {
    let entries = archive
        .entries()
        .map_err(|e| CliDownloadError::ExtractionFailed(format!("failed to read archive: {e}")))?;
    let mut top_dir: Option<String> = None;
    for entry in entries {
        let entry =
            entry.map_err(|e| CliDownloadError::ExtractionFailed(format!("bad entry: {e}")))?;
        if let Ok(path) = entry.path()
            && let Some(std::path::Component::Normal(name)) = path.components().next()
        {
            let name = name.to_string_lossy();
            match top_dir.as_deref() {
                Some(first) if first == name => {}
                Some(_) => return Ok(None),
                None => top_dir = Some(name.into_owned()),
            }
        }
    }
    Ok(top_dir)
}

/// Extract tar.gz archive preserving directory structure (no flattening)
pub(super) fn extract_tar_gz_preserve(data: &[u8], dest: &Path) -> CliDownloadResult<()> {
    unpack_tar_gz(data, dest, MAX_EXTRACTED_BYTES)
}

/// Unpacks the gzip tar `data` into `dest` as it is, refusing a tar of more
/// than `limit` bytes.
fn unpack_tar_gz(data: &[u8], dest: &Path, limit: u64) -> CliDownloadResult<()> {
    with_gzip_tar(data, limit, check_tar_headers)?;
    with_gzip_tar(data, limit, |archive| safe_unpack_tar(archive, dest, limit))
}

/// Refuses a tar with a GNU long-name, long-link or PAX extended header over
/// [`MAX_TAR_EXTENSION_BYTES`], so a later pass never has `tar` read one into
/// memory.
///
/// The walk is raw, which reads no header data into memory. It visits the
/// headers `tar`'s own walk visits unless a header moves where the next one
/// starts: a PAX `size` record resizes the entry it describes, and a GNU
/// sparse entry can be followed by extension blocks. Both are refused too, or
/// a header could sit where only `tar`'s own walk finds it (checked against
/// `tar` 0.4.46).
fn check_tar_headers<R: std::io::Read>(archive: &mut tar::Archive<R>) -> CliDownloadResult<()> {
    use std::io::Read;

    let entries = archive
        .entries()
        .map_err(|e| CliDownloadError::ExtractionFailed(format!("failed to read tar: {e}")))?
        .raw(true);
    for entry in entries {
        let mut entry =
            entry.map_err(|e| CliDownloadError::ExtractionFailed(format!("bad entry: {e}")))?;
        let header = entry.header();
        let kind = header.entry_type();
        let extension = match kind {
            tar::EntryType::GNULongName => "long-name",
            tar::EntryType::GNULongLink => "long-link",
            tar::EntryType::XHeader => "PAX",
            tar::EntryType::GNUSparse
                if header.as_gnu().is_some_and(tar::GnuHeader::is_extended) =>
            {
                return Err(CliDownloadError::ExtractionFailed(
                    "tar sparse entry continues in extension headers, which is not supported"
                        .to_string(),
                ));
            }
            _ => continue,
        };
        if entry.size() > MAX_TAR_EXTENSION_BYTES {
            return Err(CliDownloadError::ExtractionFailed(format!(
                "tar {extension} header of {} bytes is over the {MAX_TAR_EXTENSION_BYTES} byte limit",
                entry.size()
            )));
        }
        if kind == tar::EntryType::XHeader {
            // Within the limit just checked.
            let mut records = Vec::new();
            entry
                .read_to_end(&mut records)
                .map_err(|e| CliDownloadError::ExtractionFailed(format!("bad PAX header: {e}")))?;
            // `tar` stops at the first malformed record too.
            if tar::PaxExtensions::new(&records)
                .map_while(Result::ok)
                .any(|record| record.key_bytes() == b"size")
            {
                return Err(CliDownloadError::ExtractionFailed(
                    "tar PAX header sets an entry size, which is not supported".to_string(),
                ));
            }
        }
    }
    Ok(())
}

/// Runs `read` on the tar that the gzip `data` decodes to, and fails with the
/// size error once that tar passes `limit` bytes, whatever error `tar` made of
/// the refused read.
///
/// Callers run [`check_tar_headers`] in a pass of its own first, so the passes
/// after it never have `tar` read a long-name, long-link or PAX header past
/// [`MAX_TAR_EXTENSION_BYTES`] into memory.
fn with_gzip_tar<'a, T>(
    data: &'a [u8],
    limit: u64,
    read: impl FnOnce(
        &mut tar::Archive<CappedReader<flate2::read::GzDecoder<&'a [u8]>>>,
    ) -> CliDownloadResult<T>,
) -> CliDownloadResult<T> {
    let decoder = CappedReader::new(flate2::read::GzDecoder::new(data), limit);
    let mut archive = tar::Archive::new(decoder);
    let result = read(&mut archive);
    if archive.into_inner().passed_limit() {
        return Err(DecodeError::TooLarge(limit).into_extraction_error("gzip"));
    }
    result
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;

    /// A program on no `PATH`: stands in for a missing `xz` or `zstd`.
    const MISSING_TOOL: &str = "rustconn-test-no-such-decompressor";

    /// `usr/bin/hello` (mode 755, `hello\n`) in a ustar archive written by
    /// Python's `tarfile` (padded to 10 KiB), compressed by XZ Utils 5.8.4 with
    /// `xz --check=crc64 -6`.
    const HELLO_TAR_XZ: [u8; 172] = [
        0xfd, 0x37, 0x7a, 0x58, 0x5a, 0x00, 0x00, 0x04, 0xe6, 0xd6, 0xb4, 0x46, 0x04, 0xc0, 0x6b,
        0x80, 0x50, 0x21, 0x01, 0x16, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x19, 0x47,
        0x08, 0x94, 0xe0, 0x27, 0xff, 0x00, 0x63, 0x5d, 0x00, 0x3a, 0x9c, 0xca, 0x8b, 0x09, 0x1e,
        0x01, 0x5e, 0x50, 0xd7, 0x29, 0x1c, 0x07, 0xc6, 0x5e, 0xd8, 0xa1, 0x26, 0x81, 0xf2, 0x7a,
        0xf0, 0x5d, 0x15, 0x63, 0x9f, 0xb1, 0x71, 0x87, 0x8b, 0x1e, 0x9d, 0xdc, 0xe0, 0x52, 0x29,
        0xc2, 0x9c, 0xb0, 0xb3, 0x10, 0x7e, 0x7c, 0x15, 0x5e, 0x41, 0x32, 0x24, 0x61, 0x56, 0x2b,
        0x78, 0x2d, 0xff, 0x76, 0x47, 0xc1, 0xf8, 0x2c, 0x18, 0x61, 0x00, 0x10, 0x64, 0x13, 0x2c,
        0xd3, 0xc2, 0xdc, 0x83, 0x7f, 0x2a, 0x9c, 0x6f, 0xa0, 0x1e, 0xcb, 0x5f, 0xb1, 0x5c, 0x2e,
        0x24, 0xe9, 0x7e, 0x65, 0xe1, 0xd0, 0x65, 0x61, 0xd3, 0xa3, 0x04, 0x99, 0xed, 0x38, 0xbb,
        0x32, 0x2d, 0x00, 0x00, 0x00, 0xac, 0x9c, 0xd8, 0x6c, 0xc7, 0xeb, 0x6a, 0x0e, 0x00, 0x01,
        0x87, 0x01, 0x80, 0x50, 0x00, 0x00, 0x86, 0x41, 0x65, 0x7c, 0xb1, 0xc4, 0x67, 0xfb, 0x02,
        0x00, 0x00, 0x00, 0x00, 0x04, 0x59, 0x5a,
    ];

    /// The tar inside [`HELLO_TAR_XZ`], compressed by Zstandard 1.6.0 with
    /// `zstd -19`.
    const HELLO_TAR_ZST: [u8; 83] = [
        0x28, 0xb5, 0x2f, 0xfd, 0x64, 0x00, 0x27, 0x2d, 0x02, 0x00, 0xe2, 0x42, 0x0a, 0x10, 0xa0,
        0x1d, 0x0e, 0xf4, 0x27, 0xf5, 0x0b, 0x55, 0x63, 0xf3, 0x68, 0x8b, 0xa8, 0x71, 0x46, 0x0a,
        0x83, 0xdb, 0x21, 0x92, 0x71, 0x7e, 0xc3, 0xa4, 0x90, 0x8e, 0xde, 0x4d, 0x2f, 0xe5, 0xf4,
        0xd7, 0x9a, 0x5a, 0xc2, 0xb1, 0x24, 0x60, 0x9c, 0x01, 0x0a, 0x20, 0x90, 0xdb, 0x1e, 0xf6,
        0x05, 0x38, 0xee, 0x0b, 0x61, 0x9e, 0x3a, 0x3f, 0xd3, 0x1e, 0x0f, 0xe0, 0x01, 0x83, 0x02,
        0xd8, 0x99, 0x8a, 0x12, 0x8e, 0xd5, 0x16, 0x9f,
    ];

    /// Size of the tar inside the fixtures: one file, padded to 10 KiB.
    const HELLO_TAR_LEN: usize = 10 * 1024;

    /// Unpacks `tar` and returns the contents of its `usr/bin/hello`.
    fn hello_from(tar: &[u8]) -> Vec<u8> {
        let dest = tempfile::tempdir().unwrap();
        extract_tar(tar, dest.path()).unwrap();
        std::fs::read(dest.path().join("usr/bin/hello")).unwrap()
    }

    /// Whether `tool` runs on this machine.
    fn installed(tool: &str) -> bool {
        std::process::Command::new(tool)
            .arg("--version")
            .output()
            .is_ok_and(|output| output.status.success())
    }

    /// A tar archive of `(path, mode, contents)` regular files.
    fn tar_of(files: &[(&str, u32, &[u8])]) -> Vec<u8> {
        let mut builder = tar::Builder::new(Vec::new());
        for &(path, mode, contents) in files {
            let mut header = tar::Header::new_ustar();
            header.set_size(contents.len() as u64);
            header.set_mode(mode);
            builder.append_data(&mut header, path, contents).unwrap();
        }
        builder.into_inner().unwrap()
    }

    /// `usr/bin/hello`, mode 755, holding `hello\n`.
    fn hello_tar() -> Vec<u8> {
        tar_of(&[("usr/bin/hello", 0o755, b"hello\n")])
    }

    fn gzip(data: &[u8]) -> Vec<u8> {
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(data).unwrap();
        encoder.finish().unwrap()
    }

    #[test]
    fn xz_is_decoded_in_process() {
        let tar = decompress_xz(&HELLO_TAR_XZ, MISSING_TOOL, MAX_DECOMPRESSED_BYTES).unwrap();
        assert_eq!(tar.len(), HELLO_TAR_LEN);
        assert_eq!(hello_from(&tar), b"hello\n");
    }

    #[test]
    fn xz_past_the_limit_fails_without_the_fallback() {
        let error = decompress_xz(&HELLO_TAR_XZ, MISSING_TOOL, 100)
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("xz data unpacks to more than the 100 byte limit"),
            "{error}"
        );
        assert!(!error.contains(MISSING_TOOL), "{error}");
    }

    #[test]
    fn xz_data_is_never_decoded_as_gzip() {
        // Cut short, so the library and the tool both reject it.
        let error = decompress_xz(&HELLO_TAR_XZ[..100], MISSING_TOOL, MAX_DECOMPRESSED_BYTES)
            .unwrap_err()
            .to_string();
        assert!(error.contains("xz decompression failed"), "{error}");
        assert!(error.contains(MISSING_TOOL), "{error}");
        assert!(!error.contains("gzip"), "{error}");
    }

    #[test]
    fn gzip_data_named_xz_is_decoded_as_gzip() {
        let tar = hello_tar();
        let gzipped = gzip(&tar);
        let decoded = decompress_xz(&gzipped, MISSING_TOOL, MAX_DECOMPRESSED_BYTES).unwrap();
        assert_eq!(decoded, tar);
        let error = decompress_xz(&gzipped, MISSING_TOOL, 100)
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("gzip data unpacks to more than the 100 byte limit"),
            "{error}"
        );
    }

    #[test]
    fn zstd_is_decoded_in_process() {
        let tar = decompress_zst(&HELLO_TAR_ZST, MISSING_TOOL, MAX_DECOMPRESSED_BYTES).unwrap();
        assert_eq!(tar.len(), HELLO_TAR_LEN);
        assert_eq!(hello_from(&tar), b"hello\n");
    }

    #[test]
    fn zstd_past_the_limit_fails_without_the_fallback() {
        let error = decompress_zst(&HELLO_TAR_ZST, MISSING_TOOL, 100)
            .unwrap_err()
            .to_string();
        assert!(error.contains("more than the 100 byte limit"), "{error}");
        assert!(!error.contains(MISSING_TOOL), "{error}");
    }

    #[test]
    fn zstd_the_library_rejects_goes_to_the_tool() {
        let error = decompress_zst(b"not zstd", MISSING_TOOL, MAX_DECOMPRESSED_BYTES)
            .unwrap_err()
            .to_string();
        assert!(error.contains("zstd decompression failed"), "{error}");
        assert!(error.contains(MISSING_TOOL), "{error}");
    }

    /// The fallback against the real tools. Skips a tool that is not installed
    /// (CI's Ubuntu image and Homebrew have both).
    #[test]
    fn external_tools_decode_and_stop_at_the_limit() {
        for (tool, fixture) in [("xz", &HELLO_TAR_XZ[..]), ("zstd", &HELLO_TAR_ZST[..])] {
            if !installed(tool) {
                continue;
            }
            let tar = run_decompressor(tool, fixture, MAX_DECOMPRESSED_BYTES).unwrap();
            assert_eq!(hello_from(&tar), b"hello\n", "{tool}");
            let capped = run_decompressor(tool, fixture, 100);
            assert!(
                matches!(capped, Err(DecodeError::TooLarge(100))),
                "{tool}: {capped:?}"
            );
        }
    }

    #[test]
    fn failed_extraction_leaves_no_temporary_file() {
        let dest = tempfile::tempdir().unwrap();
        // The real tool names: installed or not, neither input is their format.
        assert!(extract_tar_xz(b"neither xz nor gzip", dest.path()).is_err());
        assert!(extract_tar_zst(b"not zstd either", dest.path()).is_err());
        assert_eq!(std::fs::read_dir(dest.path()).unwrap().count(), 0);
    }

    /// Same shape as the real AWS `session-manager-plugin` .deb (both arches,
    /// checked 2026-12-03): a GNU ar archive of `debian-binary`,
    /// `control.tar.gz` and a gzip `data.tar.gz` with several top-level dirs.
    #[test]
    fn deb_with_gzip_data_member_unpacks_the_plugin() {
        let data_tar = tar_of(&[
            (
                "usr/local/sessionmanagerplugin/bin/session-manager-plugin",
                0o755,
                b"#!/bin/sh\n",
            ),
            ("etc/init/session-manager-plugin.conf", 0o644, b"\n"),
        ]);
        let members: [(&[u8], Vec<u8>); 3] = [
            (b"debian-binary", b"2.0\n".to_vec()),
            (b"control.tar.gz", gzip(&tar_of(&[("control", 0o644, b"")]))),
            (b"data.tar.gz", gzip(&data_tar)),
        ];
        let names = members.iter().map(|(name, _)| name.to_vec()).collect();
        let mut deb = ar::GnuBuilder::new(Vec::new(), names);
        for (name, body) in &members {
            let header = ar::Header::new(name.to_vec(), body.len() as u64);
            deb.append(&header, body.as_slice()).unwrap();
        }
        let deb = deb.into_inner().unwrap();

        let dest = tempfile::tempdir().unwrap();
        extract_deb(&deb, dest.path()).unwrap();
        let binary = find_binary_in_dir(dest.path(), "session-manager-plugin").unwrap();
        assert_eq!(
            binary,
            dest.path()
                .join("usr/local/sessionmanagerplugin/bin/session-manager-plugin")
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&binary).unwrap().permissions().mode();
            assert_eq!(mode & 0o111, 0o111, "mode {mode:o}");
        }
    }

    /// A limit the size checks below use: far under the 1 MiB their fixtures
    /// unpack to, far over what those fixtures take compressed.
    const TEST_LIMIT: u64 = 64 * 1024;

    /// Panics unless everyone may run `path`.
    fn assert_executable(path: &Path) {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(path).unwrap().permissions().mode();
            assert_eq!(mode & 0o111, 0o111, "{}: mode {mode:o}", path.display());
        }
    }

    /// A deflated zip of `(path, mode, contents)` files.
    fn zip_of(files: &[(&str, u32, &[u8])]) -> Vec<u8> {
        let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for &(path, mode, contents) in files {
            let options = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated)
                .unix_permissions(mode);
            writer.start_file(path, options).unwrap();
            writer.write_all(contents).unwrap();
        }
        writer.finish().unwrap().into_inner()
    }

    /// A GNU tar with one sparse file, `usr/bin/sparse`, that unpacks to
    /// `real_size` bytes from a single 512-byte data block at its end.
    fn sparse_tar(real_size: u64) -> Vec<u8> {
        let mut header = tar::Header::new_gnu();
        header.set_path("usr/bin/sparse").unwrap();
        header.set_entry_type(tar::EntryType::GNUSparse);
        header.set_mode(0o644);
        header.set_size(512);
        let gnu = header.as_gnu_mut().unwrap();
        gnu.sparse[0].set_offset(real_size - 512);
        gnu.sparse[0].set_length(512);
        gnu.set_real_size(real_size);
        header.set_cksum();
        let mut builder = tar::Builder::new(Vec::new());
        builder.append(&header, &[0x55_u8; 512][..]).unwrap();
        builder.into_inner().unwrap()
    }

    /// A GNU tar of an empty file called `name`. A name over 100 bytes goes in
    /// a long-name entry of its own, which `tar` reads into memory before it
    /// yields the file.
    fn long_name_tar(name: &str) -> Vec<u8> {
        let mut header = tar::Header::new_gnu();
        header.set_size(0);
        header.set_mode(0o644);
        let mut builder = tar::Builder::new(Vec::new());
        builder.append_data(&mut header, name, &b""[..]).unwrap();
        builder.into_inner().unwrap()
    }

    /// A GNU tar of a symlink `link` to `target`. A target over 100 bytes goes
    /// in a long-link entry of its own.
    fn long_link_tar(target: &str) -> Vec<u8> {
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(tar::EntryType::Symlink);
        header.set_size(0);
        let mut builder = tar::Builder::new(Vec::new());
        builder.append_link(&mut header, "link", target).unwrap();
        builder.into_inner().unwrap()
    }

    /// One PAX record: its length, which counts its own digits, then
    /// `key=value`.
    fn pax_record(key: &str, value: &str) -> Vec<u8> {
        let body = format!(" {key}={value}\n");
        let mut len = body.len();
        while body.len() + len.to_string().len() != len {
            len = body.len() + len.to_string().len();
        }
        format!("{len}{body}").into_bytes()
    }

    /// A GNU header of `kind` for `path`, declaring `size` bytes.
    fn gnu_header(kind: tar::EntryType, path: &str, size: u64) -> tar::Header {
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(kind);
        header.set_path(path).unwrap();
        header.set_mode(0o644);
        header.set_size(size);
        header.set_cksum();
        header
    }

    /// A tar of an empty file `name` whose PAX header holds `records`.
    fn pax_tar(records: &[u8], name: &str) -> Vec<u8> {
        let mut builder = tar::Builder::new(Vec::new());
        let pax = gnu_header(
            tar::EntryType::XHeader,
            "PaxHeaders/file",
            records.len() as u64,
        );
        builder.append(&pax, records).unwrap();
        builder
            .append(&gnu_header(tar::EntryType::Regular, name, 0), &b""[..])
            .unwrap();
        builder.into_inner().unwrap()
    }

    /// A tar with a long-name header of `name_len` bytes that only `tar`'s own
    /// walk reaches. Its PAX `size` record makes the empty file `a` one block
    /// long, so `tar` takes the header after it for `a`'s data. The raw walk
    /// reads that header as a file `b` whose data covers the long name.
    fn hidden_long_name_tar(name_len: usize) -> Vec<u8> {
        let records = pax_record("size", "512");
        let mut name = vec![b'n'; name_len];
        name.push(0);
        let covered = 512 + (name.len() as u64).next_multiple_of(512) + 512;
        let mut builder = tar::Builder::new(Vec::new());
        let entries = [
            (
                gnu_header(
                    tar::EntryType::XHeader,
                    "PaxHeaders/a",
                    records.len() as u64,
                ),
                records.as_slice(),
            ),
            (gnu_header(tar::EntryType::Regular, "a", 0), &b""[..]),
            (gnu_header(tar::EntryType::Regular, "b", covered), &b""[..]),
            (
                gnu_header(
                    tar::EntryType::GNULongName,
                    "././@LongLink",
                    name.len() as u64,
                ),
                name.as_slice(),
            ),
            (gnu_header(tar::EntryType::Regular, "c", 0), &b""[..]),
        ];
        for (header, data) in entries {
            builder.append(&header, data).unwrap();
        }
        builder.into_inner().unwrap()
    }

    /// A tar with a long-name header of `name_len` bytes that only `tar`'s own
    /// walk reaches. The sparse file `s` goes on with its map in an extension
    /// block, which `tar` reads between the header and the data, so it finds
    /// the next header one block later than the raw walk. The raw walk reads
    /// the last block of `s`'s data as a file `b` whose data covers the long
    /// name.
    fn sparse_hidden_long_name_tar(name_len: usize) -> Vec<u8> {
        let mut name = vec![b'n'; name_len];
        name.push(0);
        let covered = 512 + (name.len() as u64).next_multiple_of(512) + 512;
        let mut sparse = tar::Header::new_gnu();
        sparse.set_path("s").unwrap();
        sparse.set_entry_type(tar::EntryType::GNUSparse);
        sparse.set_mode(0o644);
        sparse.set_size(1024);
        let gnu = sparse.as_gnu_mut().unwrap();
        gnu.sparse[0].set_offset(0);
        gnu.sparse[0].set_length(512);
        gnu.set_is_extended(true);
        gnu.set_real_size(4608);
        sparse.set_cksum();
        let mut extension = tar::GnuExtSparseHeader::new();
        extension.sparse_mut()[0].set_offset(4096);
        extension.sparse_mut()[0].set_length(512);
        let mut data = extension.as_bytes().to_vec();
        data.extend_from_slice(&[0x55; 512]);
        data.extend_from_slice(gnu_header(tar::EntryType::Regular, "b", covered).as_bytes());
        let long_name = gnu_header(
            tar::EntryType::GNULongName,
            "././@LongLink",
            name.len() as u64,
        );
        let mut builder = tar::Builder::new(Vec::new());
        builder.append(&sparse, data.as_slice()).unwrap();
        builder.append(&long_name, name.as_slice()).unwrap();
        builder
            .append(&gnu_header(tar::EntryType::Regular, "c", 0), &b""[..])
            .unwrap();
        builder.into_inner().unwrap()
    }

    /// The two gzip entry points, by name.
    const GZIP_UNPACKERS: [(&str, Unpack); 2] = [
        ("extract_tar_gz", extract_tar_gz),
        ("extract_tar_gz_preserve", extract_tar_gz_preserve),
    ];

    /// Unpacks `tgz` with each gzip entry point, and describes each run that
    /// did not fail with a message containing `expected` or that wrote
    /// anything.
    fn gzip_runs_not_refused(case: &str, tgz: &[u8], expected: &str) -> Vec<String> {
        let mut not_refused = Vec::new();
        for (unpacker, unpack) in GZIP_UNPACKERS {
            let dest = tempfile::tempdir().unwrap();
            let result = unpack(tgz, dest.path()).map_err(|e| e.to_string());
            let written = std::fs::read_dir(dest.path()).unwrap().count();
            if !result.as_ref().is_err_and(|e| e.contains(expected)) || written > 0 {
                // An error can quote a path of a megabyte.
                let result = format!("{result:?}");
                not_refused.push(format!(
                    "{case} via {unpacker}: {:.300}, {written} entries written",
                    result
                ));
            }
        }
        not_refused
    }

    /// A `.deb` in the shape of the AWS plugin package, with `data` as the
    /// member called `name`.
    fn deb_of(name: &[u8], data: &[u8]) -> Vec<u8> {
        let members: [(&[u8], Vec<u8>); 3] = [
            (b"debian-binary", b"2.0\n".to_vec()),
            (b"control.tar.gz", gzip(&tar_of(&[("control", 0o644, b"")]))),
            (name, data.to_vec()),
        ];
        let ids = members.iter().map(|(id, _)| id.to_vec()).collect();
        let mut deb = ar::GnuBuilder::new(Vec::new(), ids);
        for (id, body) in &members {
            let header = ar::Header::new(id.to_vec(), body.len() as u64);
            deb.append(&header, body.as_slice()).unwrap();
        }
        deb.into_inner().unwrap()
    }

    /// The unpacker runs on tokio's blocking pool, not on the thread that
    /// awaits it, which in the GUI is the GTK main thread, and the download
    /// comes back.
    #[test]
    fn unpacking_leaves_the_awaiting_thread() {
        static UNPACKED_ON: std::sync::Mutex<Option<std::thread::ThreadId>> =
            std::sync::Mutex::new(None);
        fn record(data: &[u8], _: &Path) -> CliDownloadResult<()> {
            assert_eq!(data, b"archive");
            *UNPACKED_ON.lock().unwrap() = Some(std::thread::current().id());
            Ok(())
        }

        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let data = runtime
            .block_on(unpack_in_background(
                record,
                b"archive".to_vec(),
                Path::new("unused"),
            ))
            .unwrap();

        assert_eq!(data, b"archive");
        let unpacked_on = UNPACKED_ON.lock().unwrap().expect("the unpacker ran");
        assert_ne!(unpacked_on, std::thread::current().id());
    }

    /// The cap fails the read that passes it. `take` would end the stream
    /// there, and `tar` reads a stream that ends between entries as a whole
    /// archive.
    #[test]
    fn capped_reader_fails_the_read_past_the_limit() {
        use std::io::Read;

        let mut exact = CappedReader::new(&b"0123456789"[..], 10);
        let mut out = Vec::new();
        exact.read_to_end(&mut out).unwrap();
        assert_eq!(out, b"0123456789");
        assert!(!exact.passed_limit());

        let mut short = CappedReader::new(&b"0123456789"[..], 9);
        assert!(short.read_to_end(&mut Vec::new()).is_err());
        assert!(short.passed_limit());
    }

    /// A tarball in the Teleport shape, one top-level directory that is
    /// flattened. The passes before the unpacking one already stop at the
    /// limit, so nothing reaches the disk.
    #[test]
    fn gzip_tarball_past_the_limit_is_refused() {
        let zeros = vec![0_u8; 1 << 20];
        let tgz = gzip(&tar_of(&[("teleport/tsh", 0o755, zeros.as_slice())]));
        assert!(tgz.len() < 8 * 1024, "{} bytes", tgz.len());

        let dest = tempfile::tempdir().unwrap();
        let error = untar_gz(&tgz, dest.path(), TEST_LIMIT)
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("gzip data unpacks to more than the 65536 byte limit"),
            "{error}"
        );
        assert_eq!(std::fs::read_dir(dest.path()).unwrap().count(), 0);

        extract_tar_gz(&tgz, dest.path()).unwrap();
        let tsh = dest.path().join("tsh");
        assert_eq!(std::fs::metadata(&tsh).unwrap().len(), 1 << 20);
        assert_executable(&tsh);
    }

    /// The gcloud path, which keeps the top-level directory and unpacks in one
    /// pass. Empty files declare no size, so only the cap on the decoded
    /// stream stops their headers, and the header check before the unpacking
    /// pass decodes the whole stream, so nothing reaches the disk.
    #[test]
    fn gzip_preserve_past_the_limit_is_refused() {
        let names: Vec<_> = (0..256)
            .map(|i| format!("google-cloud-sdk/lib/{i}"))
            .collect();
        let files: Vec<_> = names
            .iter()
            .map(|name| (name.as_str(), 0o644, &b""[..]))
            .collect();
        let tgz = gzip(&tar_of(&files));
        assert!(tgz.len() < 16 * 1024, "{} bytes", tgz.len());

        let dest = tempfile::tempdir().unwrap();
        let error = unpack_tar_gz(&tgz, dest.path(), TEST_LIMIT)
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("gzip data unpacks to more than the 65536 byte limit"),
            "{error}"
        );
        assert_eq!(std::fs::read_dir(dest.path()).unwrap().count(), 0);

        let sdk = gzip(&tar_of(&[(
            "google-cloud-sdk/bin/gcloud",
            0o755,
            b"#!/bin/sh\n",
        )]));
        extract_tar_gz_preserve(&sdk, dest.path()).unwrap();
        assert_executable(&dest.path().join("google-cloud-sdk/bin/gcloud"));
    }

    /// `tar` reads a long-name, long-link or PAX header into memory whole, so
    /// one over 64 KiB is refused before any pass reads it: at the real limits
    /// on both gzip paths, and before the stream reaches 64 KiB. Headers that
    /// fit still unpack. Every case is tried before the assertion, so a
    /// failure names each one that got through.
    #[test]
    fn tar_extension_header_past_the_limit_is_refused() {
        let big = 1 << 20;
        let comment = pax_record("comment", &"c".repeat(big));
        // With the size each header declares: a GNU long name or link counts
        // its terminating NUL.
        let cases = [
            ("long-name", big + 1, long_name_tar(&"n".repeat(big))),
            ("long-link", big + 1, long_link_tar(&"t".repeat(big))),
            ("PAX", comment.len(), pax_tar(&comment, "file")),
        ];
        let mut not_refused = Vec::new();
        for (kind, size, tar) in &cases {
            let tgz = gzip(tar);
            assert!(tgz.len() < 8 * 1024, "{kind}: {} bytes", tgz.len());
            let expected =
                format!("tar {kind} header of {size} bytes is over the 65536 byte limit");
            not_refused.extend(gzip_runs_not_refused(kind, &tgz, &expected));
        }
        assert!(not_refused.is_empty(), "{not_refused:#?}");

        // A stream cap below the header: the check fires on the header, not
        // on reading what it holds.
        let dest = tempfile::tempdir().unwrap();
        let error = unpack_tar_gz(&gzip(&cases[0].2), dest.path(), TEST_LIMIT)
            .unwrap_err()
            .to_string();
        assert!(error.contains("tar long-name header of "), "{error:.300}");

        let deep = format!("sdk/{}hello", "lib/".repeat(70));
        let path = pax_record("path", "usr/bin/hello");
        let fits = [
            (long_name_tar(&deep), deep.as_str()),
            (pax_tar(&path, "placeholder"), "usr/bin/hello"),
        ];
        for (tar, unpacked) in &fits {
            let tgz = gzip(tar);
            extract_tar_gz(&tgz, tempfile::tempdir().unwrap().path()).unwrap();
            let dest = tempfile::tempdir().unwrap();
            extract_tar_gz_preserve(&tgz, dest.path()).unwrap();
            assert!(dest.path().join(unpacked).is_file(), "{unpacked}");
        }
    }

    /// The raw walk reaches the headers `tar` reads only while no header moves
    /// the next one. A long name of 1 MiB hidden from it by a PAX `size`
    /// record, or by a sparse entry's extension block, is refused with the
    /// header that would hide it, before `tar` reads the name.
    #[test]
    fn tar_header_the_raw_walk_would_miss_is_refused() {
        let cases = [
            (
                "PAX size",
                hidden_long_name_tar(1 << 20),
                "tar PAX header sets an entry size",
            ),
            (
                "sparse extension",
                sparse_hidden_long_name_tar(1 << 20),
                "tar sparse entry continues in extension headers",
            ),
        ];
        let mut not_refused = Vec::new();
        for (case, tar, expected) in &cases {
            not_refused.extend(gzip_runs_not_refused(case, &gzip(tar), expected));
        }
        assert!(not_refused.is_empty(), "{not_refused:#?}");
    }

    /// The top-level-dir pass stops at the second distinct name, so it holds
    /// one name at most: here it never reaches the header after `b/2`, which
    /// `tar` rejects, and a pass that read on would fail there. One shared
    /// name, as in the Teleport tarball, is still found.
    #[test]
    fn the_top_dir_pass_stops_at_the_second_name() {
        let mut tar = tar_of(&[
            ("a/1", 0o644, b""),
            ("a/2", 0o644, b""),
            ("b/2", 0o644, b""),
        ]);
        // The two zero blocks that end the archive give way to a block of
        // junk, whose checksum is wrong.
        tar.truncate(tar.len() - 1024);
        tar.extend_from_slice(&[0x55; 512]);
        let result = single_top_dir(&mut tar::Archive::new(tar.as_slice()));
        assert!(matches!(result, Ok(None)), "{result:?}");

        let shared = tar_of(&[("teleport/tsh", 0o755, b""), ("teleport/tctl", 0o755, b"")]);
        let result = single_top_dir(&mut tar::Archive::new(shared.as_slice()));
        assert_eq!(result.unwrap().as_deref(), Some("teleport"));
    }

    /// An archive whose one entry is a symlink has that entry's name for its
    /// top-level directory. Flattening through the link would move the files
    /// of the directory it points at into the destination, where the cleanup
    /// of a failed install deletes them; the link stays a link instead.
    #[test]
    fn a_top_level_symlink_is_not_flattened() {
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("id_ed25519"), b"key").unwrap();
        let tgz = gzip(&long_link_tar(outside.path().to_str().unwrap()));

        let dest = tempfile::tempdir().unwrap();
        extract_tar_gz(&tgz, dest.path()).unwrap();

        assert_eq!(
            std::fs::read(outside.path().join("id_ed25519")).ok(),
            Some(b"key".to_vec()),
            "the linked directory lost its file"
        );
        let link = std::fs::symlink_metadata(dest.path().join("link")).unwrap();
        assert!(link.file_type().is_symlink(), "{link:?}");
    }

    /// `tar` gives a directory its archive mode when it unpacks the entry, so
    /// one listed after its contents with mode 0555 would hold them where its
    /// owner cannot delete them. The owner keeps read, write and search.
    #[cfg(unix)]
    #[test]
    fn an_unpacked_directory_stays_open_to_its_owner() {
        use std::os::unix::fs::PermissionsExt;

        let mut builder = tar::Builder::new(Vec::new());
        let mut file = tar::Header::new_ustar();
        file.set_size(0);
        file.set_mode(0o644);
        builder.append_data(&mut file, "d/f", &b""[..]).unwrap();
        let mut dir = tar::Header::new_ustar();
        dir.set_entry_type(tar::EntryType::Directory);
        dir.set_size(0);
        dir.set_mode(0o555);
        builder.append_data(&mut dir, "d/", &b""[..]).unwrap();
        let tar = builder.into_inner().unwrap();

        let dest = tempfile::tempdir().unwrap();
        extract_tar(&tar, dest.path()).unwrap();

        let unpacked = dest.path().join("d");
        let mode = std::fs::metadata(&unpacked).unwrap().permissions().mode() & 0o777;
        let removed = std::fs::remove_dir_all(&unpacked);
        if removed.is_err() {
            // So the temporary dir can still be removed when this fails.
            std::fs::set_permissions(&unpacked, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        assert_eq!(mode, 0o755, "mode {mode:o}");
        removed.unwrap();
    }

    /// One budget covers every entry: two that each fit are refused together.
    #[test]
    fn zip_past_the_limit_is_refused() {
        let zeros = vec![0_u8; 1 << 20];
        let bomb = zip_of(&[("bw", 0o755, zeros.as_slice())]);
        assert!(bomb.len() < 8 * 1024, "{} bytes", bomb.len());
        let half = vec![0_u8; 40 * 1024];
        let pair = zip_of(&[("a", 0o644, half.as_slice()), ("b", 0o644, half.as_slice())]);

        for archive in [&bomb, &pair] {
            let dest = tempfile::tempdir().unwrap();
            let error = unzip(archive, dest.path(), TEST_LIMIT)
                .unwrap_err()
                .to_string();
            assert!(
                error.contains("zip data unpacks to more than the 65536 byte limit"),
                "{error}"
            );
        }

        let dest = tempfile::tempdir().unwrap();
        extract_zip(&bomb, dest.path()).unwrap();
        extract_zip(&pair, dest.path()).unwrap();
        let bw = dest.path().join("bw");
        assert_eq!(std::fs::metadata(&bw).unwrap().len(), 1 << 20);
        assert_executable(&bw);
    }

    /// A sparse file takes one data block in the archive, so only the size it
    /// declares bounds what it unpacks to: the stream cap cannot see it. The
    /// fixture is 2 KiB and declares just over the real limit.
    #[test]
    fn sparse_tar_entry_past_the_limit_is_refused() {
        let tar = sparse_tar(MAX_EXTRACTED_BYTES + 1024);
        assert!(tar.len() <= 2048, "{} bytes", tar.len());

        let dest = tempfile::tempdir().unwrap();
        let error = extract_tar(&tar, dest.path()).unwrap_err().to_string();
        assert!(
            error.contains(&format!(
                "tar data unpacks to more than the {MAX_EXTRACTED_BYTES} byte limit"
            )),
            "{error}"
        );
        assert_eq!(std::fs::read_dir(dest.path()).unwrap().count(), 0);

        extract_tar(&sparse_tar(1 << 20), dest.path()).unwrap();
        let sparse = dest.path().join("usr/bin/sparse");
        assert_eq!(std::fs::metadata(sparse).unwrap().len(), 1 << 20);
    }

    /// The plugin's gzip `data.tar.gz` member, a zstd `data.tar.zst` and an
    /// uncompressed `data.tar`, each holding the sparse file above, are refused
    /// at the real limit with nothing written. Every member kind is tried
    /// before the assertion, so a failure names each one that got through.
    #[test]
    fn deb_data_member_past_the_limit_is_refused() {
        let tar = sparse_tar(MAX_EXTRACTED_BYTES + 1024);
        let members = [
            ("data.tar.gz", gzip(&tar)),
            (
                "data.tar.zst",
                zstd::stream::encode_all(tar.as_slice(), 3).unwrap(),
            ),
            ("data.tar", tar),
        ];
        let mut not_refused = Vec::new();
        for (name, member) in &members {
            let dest = tempfile::tempdir().unwrap();
            let result = extract_deb(&deb_of(name.as_bytes(), member), dest.path());
            let refused = result
                .as_ref()
                .is_err_and(|e| e.to_string().contains("tar data unpacks to more than"));
            let written = std::fs::read_dir(dest.path()).unwrap().count();
            if !refused || written > 0 {
                not_refused.push(format!("{name}: {result:?}, {written} entries written"));
            }
        }
        assert!(not_refused.is_empty(), "{not_refused:#?}");
    }
}
