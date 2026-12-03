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

pub(super) fn extract_zip(data: &[u8], dest: &Path) -> CliDownloadResult<()> {
    use std::io::Cursor;

    let cursor = Cursor::new(data);
    let mut archive = zip::ZipArchive::new(cursor)
        .map_err(|e| CliDownloadError::ExtractionFailed(e.to_string()))?;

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
            std::io::copy(&mut file, &mut outfile)?;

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

    safe_unpack_tar(&mut archive, dest)
}

/// Safely unpacks a tar archive with manual path traversal validation.
fn safe_unpack_tar<R: std::io::Read>(
    archive: &mut tar::Archive<R>,
    dest: &Path,
) -> CliDownloadResult<()> {
    let entries = archive
        .entries()
        .map_err(|e| CliDownloadError::ExtractionFailed(format!("failed to read tar: {e}")))?;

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

        entry
            .unpack_in(dest)
            .map_err(|e| CliDownloadError::ExtractionFailed(format!("unpack failed: {e}")))?;
    }

    Ok(())
}

/// Gzip member magic (RFC 1952, ID1 and ID2).
const GZIP_MAGIC: [u8; 2] = [0x1f, 0x8b];

/// Extract tar.xz archive
pub(super) fn extract_tar_xz(data: &[u8], dest: &Path) -> CliDownloadResult<()> {
    extract_tar(&decompress_xz(data, "xz")?, dest)
}

/// Decompresses `.xz` data with the external `tool` (`xz`; tests name one that
/// does not exist).
///
/// Data the tool rejects is decoded as gzip only when it starts with the gzip
/// magic: some files named `.xz` are really gzip, and anything else run through
/// a gzip decoder can only fail with an error that hides the real one.
fn decompress_xz(data: &[u8], tool: &str) -> CliDownloadResult<Vec<u8>> {
    match run_decompressor(tool, data) {
        Ok(tar) => Ok(tar),
        Err(reason) if data.starts_with(&GZIP_MAGIC) => {
            tracing::debug!(%reason, "xz rejected gzip data, decoding it as gzip");
            gunzip(data)
        }
        Err(reason) => Err(CliDownloadError::ExtractionFailed(format!(
            "xz decompression failed: {reason}"
        ))),
    }
}

/// Extract tar.zst archive
pub(super) fn extract_tar_zst(data: &[u8], dest: &Path) -> CliDownloadResult<()> {
    let tar = run_decompressor("zstd", data).map_err(|reason| {
        CliDownloadError::ExtractionFailed(format!("zstd decompression failed: {reason}"))
    })?;
    extract_tar(&tar, dest)
}

/// Decodes gzip data in memory.
fn gunzip(data: &[u8]) -> CliDownloadResult<Vec<u8>> {
    use std::io::Read;

    let mut tar = Vec::new();
    flate2::read::GzDecoder::new(data)
        .read_to_end(&mut tar)
        .map_err(|e| {
            CliDownloadError::ExtractionFailed(format!("gzip decompression failed: {e}"))
        })?;
    Ok(tar)
}

/// Runs `tool -d -c` (`xz` and `zstd` share the flags) with `data` on stdin and
/// returns what it writes to stdout, or why it failed.
///
/// stdin is an anonymous temporary file, which the OS deletes when its last
/// handle closes, so no exit path leaves a file behind in the install directory.
fn run_decompressor(tool: &str, data: &[u8]) -> Result<Vec<u8>, String> {
    use std::io::{Seek, Write};

    let mut input = tempfile::tempfile().map_err(|e| format!("cannot stage the input: {e}"))?;
    input
        .write_all(data)
        .and_then(|()| input.rewind())
        .map_err(|e| format!("cannot stage the input: {e}"))?;

    let output = std::process::Command::new(tool)
        .args(["-d", "-c"])
        .stdin(input)
        .output()
        .map_err(|e| format!("{tool} command not available: {e}"))?;
    if output.status.success() {
        return Ok(output.stdout);
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    Err(format!(
        "{tool} failed ({}): {}",
        output.status,
        stderr.trim()
    ))
}

pub(super) fn extract_tar_gz(data: &[u8], dest: &Path) -> CliDownloadResult<()> {
    use std::io::Cursor;

    use flate2::read::GzDecoder;
    use tar::Archive;

    let cursor = Cursor::new(data);
    let decoder = GzDecoder::new(cursor);
    let mut archive = Archive::new(decoder);

    // First, try to get entries to check the archive structure
    let cursor2 = Cursor::new(data);
    let decoder2 = GzDecoder::new(cursor2);
    let mut archive2 = Archive::new(decoder2);

    // Check if archive has a single top-level directory
    let entries = archive2
        .entries()
        .map_err(|e| CliDownloadError::ExtractionFailed(format!("failed to read archive: {e}")))?;

    let mut top_dirs: std::collections::HashSet<String> = std::collections::HashSet::new();
    for entry in entries {
        let entry =
            entry.map_err(|e| CliDownloadError::ExtractionFailed(format!("bad entry: {e}")))?;
        if let Ok(path) = entry.path()
            && let Some(std::path::Component::Normal(name)) = path.components().next()
        {
            top_dirs.insert(name.to_string_lossy().to_string());
        }
    }

    // Extract to destination with path traversal validation
    safe_unpack_tar(&mut archive, dest)?;

    // If there's exactly one top-level directory, move its contents up
    if top_dirs.len() == 1 {
        let top_dir_name = top_dirs.into_iter().next().unwrap_or_default();
        let top_dir = dest.join(&top_dir_name);
        if top_dir.is_dir() {
            if let Ok(dir_entries) = std::fs::read_dir(&top_dir) {
                for entry in dir_entries.flatten() {
                    let src = entry.path();
                    let file_name = entry.file_name();
                    let target = dest.join(&file_name);
                    if !target.exists()
                        && let Err(e) = std::fs::rename(&src, &target)
                    {
                        tracing::debug!(
                            "Could not move {:?} to {:?}: {}, trying copy",
                            src,
                            target,
                            e
                        );
                        if src.is_dir() {
                            copy_dir_recursive(&src, &target)?;
                        } else {
                            std::fs::copy(&src, &target)?;
                        }
                    }
                }
            }
            let _ = std::fs::remove_dir_all(&top_dir);
        }
    }

    Ok(())
}

/// Extract tar.gz archive preserving directory structure (no flattening)
pub(super) fn extract_tar_gz_preserve(data: &[u8], dest: &Path) -> CliDownloadResult<()> {
    use std::io::Cursor;

    use flate2::read::GzDecoder;
    use tar::Archive;

    let cursor = Cursor::new(data);
    let decoder = GzDecoder::new(cursor);
    let mut archive = Archive::new(decoder);

    safe_unpack_tar(&mut archive, dest)?;

    Ok(())
}

pub(super) fn copy_dir_recursive(src: &Path, dst: &Path) -> CliDownloadResult<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let src_path = entry.path();
        let dst_path = dst.join(entry.file_name());
        if src_path.is_dir() {
            copy_dir_recursive(&src_path, &dst_path)?;
        } else {
            std::fs::copy(&src_path, &dst_path)?;
        }
    }
    Ok(())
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
    fn xz_data_is_never_decoded_as_gzip() {
        let error = decompress_xz(&HELLO_TAR_XZ, MISSING_TOOL)
            .unwrap_err()
            .to_string();
        assert!(error.contains("xz decompression failed"), "{error}");
        assert!(error.contains(MISSING_TOOL), "{error}");
        assert!(!error.contains("gzip"), "{error}");
    }

    #[test]
    fn gzip_data_named_xz_is_decoded_as_gzip() {
        let tar = hello_tar();
        assert_eq!(decompress_xz(&gzip(&tar), MISSING_TOOL).unwrap(), tar);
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
}
