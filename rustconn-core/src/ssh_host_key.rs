//! A changed SSH host key, as a background `ssh` run reports it.
//!
//! Background runs (the Proxmox VE folder refresh, monitoring) use
//! `StrictHostKeyChecking=yes`, so a host whose key differs from the one in
//! `known_hosts` makes `ssh` stop with its "REMOTE HOST IDENTIFICATION HAS
//! CHANGED" warning. [`classify`] reads that warning once, in the shared
//! `ssh` runner, and turns it into a [`ChangedHostKey`]: the host as `ssh`
//! names it, the new key's fingerprint as `ssh` printed it, and the
//! `known_hosts` file `ssh` read the old key from.
//!
//! What the GUI may do with a changed key, and only after the user confirmed
//! it in a dialog:
//!
//! - [`review_change`] fetches the new key with `ssh-keyscan`, which trusts
//!   nothing, so the dialog can show its algorithm and fingerprint. A host
//!   `ssh` reaches through a jump host cannot be scanned from here; neither
//!   can one whose scanned key is not the key `ssh` received.
//! - [`replace_host_key`] removes the old entry (`ssh-keygen -R`) and adds
//!   exactly the scanned key the dialog showed, and refuses any other key.
//! - [`remove_host_key`] only removes the old entry, for the hosts that
//!   cannot be scanned.
//!
//! Nothing here relaxes `StrictHostKeyChecking`: the retry after a
//! replacement is as strict as the run that failed, so a host that presents
//! yet another key fails again instead of being trusted.

use std::ffi::OsString;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

/// How long `ssh-keygen -R` or `-F` may take on a `known_hosts` file.
const KEYGEN_TIMEOUT: Duration = Duration::from_secs(10);

/// How long one `ssh-keyscan` run may take in all.
const KEYSCAN_TIMEOUT: Duration = Duration::from_secs(15);

/// `ssh-keyscan`'s own connection timeout (`-T`), in seconds.
const KEYSCAN_CONNECT_SECS: &str = "5";

/// The marker of a hashed `known_hosts` host field (`HashKnownHosts`).
const HASHED_PREFIX: &str = "|1|";

/// A host whose key differs from the one in `known_hosts`.
///
/// Built only by [`classify`], from `ssh`'s own warning, so it always names
/// a host on the route of the run that failed and the file `ssh` read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangedHostKey {
    host: String,
    key_type: Option<String>,
    sent_type: Option<String>,
    new_fingerprint: Option<String>,
    known_hosts: PathBuf,
    line: Option<usize>,
    direct: bool,
}

impl ChangedHostKey {
    /// The host as `ssh` names it in `known_hosts`: `pve`, or `[pve]:2222`
    /// for a port other than 22.
    #[must_use]
    pub fn host(&self) -> &str {
        &self.host
    }

    /// The type of the old key ("ED25519", "RSA", "ECDSA"), when `ssh` said.
    #[must_use]
    pub fn key_type(&self) -> Option<&str> {
        self.key_type.as_deref()
    }

    /// The fingerprint of the key the host sent this time, as `ssh` printed
    /// it (`SHA256:…`). Not trusted: it is shown so the user can compare it.
    #[must_use]
    pub fn new_fingerprint(&self) -> Option<&str> {
        self.new_fingerprint.as_deref()
    }

    /// The `known_hosts` file the old key is in, as `ssh` reported it.
    #[must_use]
    pub fn known_hosts(&self) -> &Path {
        &self.known_hosts
    }

    /// Whether this computer connects to the host itself: the target of a
    /// run without jump hosts, or the jump host the chain starts from. Only
    /// such a host can be scanned with `ssh-keyscan`.
    #[must_use]
    #[doc(hidden)]
    pub fn reachable_directly(&self) -> bool {
        self.direct
    }

    /// The type to ask `ssh-keyscan` for: the type of the key the host sent,
    /// else the type of the old one.
    fn scan_type(&self) -> Option<&str> {
        self.sent_type.as_deref().or(self.key_type.as_deref())
    }

    /// The SHA-256 fingerprint `ssh` printed, the only kind a scan can be
    /// compared with.
    fn reported_sha256(&self) -> Option<&str> {
        self.new_fingerprint
            .as_deref()
            .filter(|fp| fp.starts_with("SHA256:"))
    }
}

/// What a failed `ssh` run says about the host key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostKeyFailure {
    /// The key changed. `None` when `ssh`'s warning does not name a host on
    /// this route or the `known_hosts` file, so nothing can be removed.
    Changed(Option<ChangedHostKey>),
    /// No key for the host is in `known_hosts` yet.
    Unknown,
    /// Not a host key failure.
    Other,
}

/// Whether `stderr` is `ssh`'s warning about a changed host key.
///
/// A changed key also prints "Host key verification failed", so test this
/// before treating that line as an unknown key.
#[must_use]
pub fn is_changed_host_key(stderr: &str) -> bool {
    stderr.contains("REMOTE HOST IDENTIFICATION HAS CHANGED")
        || stderr
            .lines()
            .any(|line| changed_host_token(line).is_some())
}

/// Classifies the stderr of a failed `ssh` run.
///
/// `route` holds the target host and the host of every jump host of the run
/// (see [`route_hosts`]). A changed key is located only when the host `ssh`
/// names is on it, so output the remote side printed cannot point the
/// removal at an unrelated host.
#[must_use]
pub fn classify(stderr: &str, route: &[String]) -> HostKeyFailure {
    if is_changed_host_key(stderr) {
        return HostKeyFailure::Changed(locate_change(stderr, route));
    }
    if stderr.contains("Host key verification failed")
        || stderr.lines().any(|l| l.contains("host key is known for"))
    {
        return HostKeyFailure::Unknown;
    }
    HostKeyFailure::Other
}

/// The hosts of a run: `host`, then each jump host of the comma-separated
/// `jump_host` chain (`user@bastion:22`, `[fd00::1]:2222`), without user and
/// port.
///
/// The chain is in RustConn's order, the hop closest to the target first, so
/// the last host is the one this computer connects to itself.
#[must_use]
pub fn route_hosts(host: &str, jump_host: Option<&str>) -> Vec<String> {
    let mut hosts = vec![host.to_owned()];
    hosts.extend(
        jump_host
            .unwrap_or_default()
            .split(',')
            .map(str::trim)
            .filter(|hop| !hop.is_empty())
            .map(|hop| bare_host(hop.rsplit_once('@').map_or(hop, |(_, h)| h)).to_owned()),
    );
    hosts
}

/// `h` from `[h]:port`, `h:port` or `h`; a bare IPv6 address stays whole.
fn bare_host(address: &str) -> &str {
    if let Some(rest) = address.strip_prefix('[') {
        return rest.split_once(']').map_or(rest, |(h, _)| h);
    }
    match address.split_once(':') {
        Some((h, port)) if !port.contains(':') => h,
        _ => address,
    }
}

/// The host token of a `… host key for <host> has changed …` line.
fn changed_host_token(line: &str) -> Option<&str> {
    let lower = line.to_ascii_lowercase();
    let start = lower.find("host key for ")? + "host key for ".len();
    let end = lower[start..].find(" has changed")? + start;
    let token = line[start..end].trim().trim_matches('\'');
    (!token.is_empty() && !token.contains(char::is_whitespace)).then_some(token)
}

/// The type, file and line number of the `Offending <TYPE> key in
/// <file>:<line>` line.
fn offending_entry(line: &str) -> Option<(&str, PathBuf, usize)> {
    let rest = line.trim().strip_prefix("Offending ")?;
    let (key_type, location) = rest.split_once(" key in ")?;
    if key_type.is_empty() || key_type.contains(char::is_whitespace) {
        return None;
    }
    let (path, number) = location.rsplit_once(':')?;
    if path.is_empty() || number.is_empty() || !number.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some((key_type, PathBuf::from(path), number.parse().ok()?))
}

/// The type and fingerprint on the lines "The fingerprint for the `<TYPE>`
/// key sent by the remote host is" and the one after it.
fn sent_key(stderr: &str) -> (Option<String>, Option<String>) {
    let mut lines = stderr.lines();
    let Some(intro) = lines.find(|l| l.contains("key sent by the remote host is")) else {
        return (None, None);
    };
    let sent_type = intro
        .split_once("fingerprint for the ")
        .and_then(|(_, rest)| rest.split_once(" key sent"))
        .map(|(kind, _)| kind.trim())
        .filter(|kind| !kind.is_empty() && !kind.contains(char::is_whitespace))
        .map(str::to_owned);
    let fingerprint = lines.next().map(|l| l.trim().trim_end_matches('.'));
    let fingerprint = fingerprint
        .filter(|fp| fp.starts_with("SHA256:") || fp.starts_with("MD5:"))
        .filter(|fp| {
            fp.chars()
                .all(|c| c.is_ascii_alphanumeric() || "+/=:".contains(c))
        })
        .map(str::to_owned);
    (sent_type, fingerprint)
}

fn locate_change(stderr: &str, route: &[String]) -> Option<ChangedHostKey> {
    let host = stderr.lines().find_map(changed_host_token)?;
    let bare = bare_host(host);
    if !route.iter().any(|h| h.eq_ignore_ascii_case(bare)) {
        tracing::debug!(%host, "Changed host key reported for a host not on this route");
        return None;
    }
    let (key_type, known_hosts, line) = stderr.lines().find_map(offending_entry)?;
    let (sent_type, new_fingerprint) = sent_key(stderr);
    Some(ChangedHostKey {
        host: host.to_owned(),
        key_type: Some(key_type.to_owned()),
        sent_type,
        new_fingerprint,
        known_hosts,
        line: Some(line),
        direct: route.last().is_some_and(|h| h.eq_ignore_ascii_case(bare)),
    })
}

/// Why the old host key could not be removed.
#[derive(Debug, thiserror::Error)]
pub enum HostKeyRemovalError {
    /// `ssh-keygen` is not installed.
    #[error("ssh-keygen is not installed")]
    KeygenMissing,
    /// `ssh-keygen` could not be started.
    #[error("ssh-keygen could not be started: {0}")]
    Spawn(#[source] std::io::Error),
    /// `ssh-keygen` did not finish in time and was stopped.
    #[error("ssh-keygen did not finish in time")]
    TimedOut,
    /// `ssh-keygen` exited unsuccessfully; its stderr says why.
    #[error("ssh-keygen failed: {0}")]
    Failed(String),
}

/// The `ssh-keygen` arguments that remove `change`'s host from its file:
/// `-f <file> -R <host>`, and nothing else.
fn removal_args(change: &ChangedHostKey) -> Vec<OsString> {
    vec![
        "-f".into(),
        change.known_hosts.clone().into_os_string(),
        "-R".into(),
        change.host.clone().into(),
    ]
}

/// Runs `ssh-keygen` with `args`, bounded by [`KEYGEN_TIMEOUT`].
fn run_keygen(args: &[OsString]) -> Result<std::process::Output, HostKeyRemovalError> {
    let program =
        crate::which::find_in_path("ssh-keygen").ok_or(HostKeyRemovalError::KeygenMissing)?;
    let child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(HostKeyRemovalError::Spawn)?;
    crate::proc::wait_bounded(child, KEYGEN_TIMEOUT, "ssh-keygen")
        .map_err(HostKeyRemovalError::Spawn)?
        .output()
        .ok_or(HostKeyRemovalError::TimedOut)
}

/// Removes every key of `change`'s host from the `known_hosts` file `ssh`
/// read it from.
///
/// Runs `ssh-keygen -f <file> -R <host>`, which keeps the previous contents
/// as `<file>.old`. Other hosts' lines are left as they are, and no
/// key is written: the host is unknown afterwards.
///
/// Blocking. Call it only after the user confirmed the removal.
///
/// # Errors
///
/// Returns [`HostKeyRemovalError`] when `ssh-keygen` is missing, cannot be
/// started, times out or fails.
pub fn remove_host_key(change: &ChangedHostKey) -> Result<(), HostKeyRemovalError> {
    let output = run_keygen(&removal_args(change))?;
    if !output.status.success() {
        return Err(HostKeyRemovalError::Failed(
            String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        ));
    }
    tracing::info!(
        host = %change.host,
        known_hosts = %change.known_hosts.display(),
        "Removed a changed SSH host key at the user's request"
    );
    Ok(())
}

/// The type and fingerprint of every key `known_hosts` holds for
/// `change`'s host (`ssh-keygen -l -F`), empty when there is none.
fn stored_fingerprints(change: &ChangedHostKey) -> Vec<(String, String)> {
    let args: Vec<OsString> = vec![
        "-l".into(),
        "-F".into(),
        change.host.clone().into(),
        "-f".into(),
        change.known_hosts.clone().into_os_string(),
    ];
    match run_keygen(&args) {
        Ok(output) if output.status.success() => {
            lookup_entries(&String::from_utf8_lossy(&output.stdout))
        }
        _ => Vec::new(),
    }
}

/// The fingerprint of the key `known_hosts` holds for `change`'s host
/// (`ssh-keygen -l -F`), preferring the type `ssh` reported, or `None`.
///
/// Blocking. Reads the file only.
#[must_use]
#[doc(hidden)]
pub fn stored_fingerprint(change: &ChangedHostKey) -> Option<String> {
    pick_stored(&stored_fingerprints(change), change.key_type())
}

/// The `(type, fingerprint)` pairs of `ssh-keygen -l -F` output
/// (`<host> <TYPE> <fp>` lines after `#` comments).
fn lookup_entries(stdout: &str) -> Vec<(String, String)> {
    stdout
        .lines()
        .filter(|l| !l.trim_start().starts_with('#'))
        .filter_map(|l| {
            let mut fields = l.split_whitespace();
            let _host = fields.next()?;
            Some((fields.next()?.to_owned(), fields.next()?.to_owned()))
        })
        .collect()
}

/// The fingerprint of the entry of `key_type`, else the first one.
fn pick_stored(entries: &[(String, String)], key_type: Option<&str>) -> Option<String> {
    entries
        .iter()
        .find(|(t, _)| key_type.is_some_and(|k| t.eq_ignore_ascii_case(k)))
        .or_else(|| entries.first())
        .map(|(_, fp)| fp.clone())
}

/// The fingerprint from `ssh-keygen -l -F` output, the line of `key_type`
/// first.
#[cfg(test)]
fn parse_lookup(stdout: &str, key_type: Option<&str>) -> Option<String> {
    pick_stored(&lookup_entries(stdout), key_type)
}

/// A host key fetched with `ssh-keyscan`, not trusted by fetching it.
///
/// Built only from `ssh-keyscan` output, whose key blob is checked to carry
/// the algorithm it claims; the fingerprint is computed here, never read
/// from the remote side.
#[derive(Clone, PartialEq, Eq)]
pub struct ScannedKey {
    algorithm: String,
    key: String,
    fingerprint: String,
}

impl std::fmt::Debug for ScannedKey {
    /// The algorithm and fingerprint only: the key itself is not logged.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScannedKey")
            .field("algorithm", &self.algorithm)
            .field("fingerprint", &self.fingerprint)
            .finish_non_exhaustive()
    }
}

impl ScannedKey {
    /// The key algorithm as `known_hosts` writes it (`ssh-ed25519`).
    #[must_use]
    pub fn algorithm(&self) -> &str {
        &self.algorithm
    }

    /// The SHA-256 fingerprint (`SHA256:…`), as `ssh` prints it.
    #[must_use]
    pub fn fingerprint(&self) -> &str {
        &self.fingerprint
    }

    /// The type name `ssh` uses in its messages ("ED25519", "ECDSA").
    fn family(&self) -> &str {
        key_family(&self.algorithm)
    }
}

/// The type name `ssh` prints for a key `algorithm`.
fn key_family(algorithm: &str) -> &str {
    match algorithm {
        "ssh-ed25519" => "ED25519",
        "ssh-rsa" => "RSA",
        "ssh-dss" => "DSA",
        "sk-ssh-ed25519@openssh.com" => "ED25519-SK",
        "sk-ecdsa-sha2-nistp256@openssh.com" => "ECDSA-SK",
        a if a.starts_with("ecdsa-sha2-") => "ECDSA",
        a => a,
    }
}

/// The `ssh-keyscan -t` name for a type `ssh` printed, or `None` for a type
/// it has no name for (then every type is asked for).
fn keyscan_type(family: &str) -> Option<&'static str> {
    match family.to_ascii_uppercase().as_str() {
        "ED25519" => Some("ed25519"),
        "RSA" => Some("rsa"),
        "ECDSA" => Some("ecdsa"),
        "ED25519-SK" => Some("ed25519-sk"),
        "ECDSA-SK" => Some("ecdsa-sk"),
        "DSA" => Some("dsa"),
        _ => None,
    }
}

/// `SHA256:` and the unpadded base64 of the SHA-256 of `blob`, as `ssh`.
fn sha256_fingerprint(blob: &[u8]) -> String {
    let digest = ring::digest::digest(&ring::digest::SHA256, blob);
    format!(
        "SHA256:{}",
        data_encoding::BASE64_NOPAD.encode(digest.as_ref())
    )
}

/// The key of one `<host> <algorithm> <base64> [comment]` line, when the
/// blob decodes and starts with that algorithm's name.
fn parse_key_line(line: &str) -> Option<ScannedKey> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let mut fields = line.split_whitespace();
    let _host = fields.next()?;
    let algorithm = fields.next()?;
    let key = fields.next()?;
    let plausible = algorithm
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"-@.".contains(&b));
    if algorithm.is_empty() || !plausible {
        return None;
    }
    let blob = data_encoding::BASE64.decode(key.as_bytes()).ok()?;
    let name_len = u32::from_be_bytes(blob.get(..4)?.try_into().ok()?) as usize;
    if blob.get(4..4_usize.checked_add(name_len)?)? != algorithm.as_bytes() {
        return None;
    }
    Some(ScannedKey {
        algorithm: algorithm.to_owned(),
        key: key.to_owned(),
        fingerprint: sha256_fingerprint(&blob),
    })
}

/// Every key in `ssh-keyscan` output; comments and malformed lines are
/// skipped.
fn parse_keyscan(stdout: &str) -> Vec<ScannedKey> {
    stdout.lines().filter_map(parse_key_line).collect()
}

/// Why the new key could not be fetched to show it.
#[derive(Debug, thiserror::Error)]
pub enum HostKeyScanError {
    /// `ssh` reaches the host through a jump host, so this computer cannot
    /// ask it for its key.
    #[error("the host is reached through a jump host")]
    NotDirect,
    /// The host name is not one `ssh-keyscan` can be given.
    #[error("the host name cannot be scanned")]
    Unscannable,
    /// `ssh-keyscan` is not installed.
    #[error("ssh-keyscan is not installed")]
    KeyscanMissing,
    /// `ssh-keyscan` could not be started.
    #[error("ssh-keyscan could not be started: {0}")]
    Spawn(#[source] std::io::Error),
    /// `ssh-keyscan` did not finish in time and was stopped.
    #[error("ssh-keyscan did not finish in time")]
    TimedOut,
    /// The host sent no key (refused, closed, or no key of that type).
    #[error("the host sent no host key")]
    NoKey,
    /// The scanned key is not the one `ssh` reported, so it is not the key
    /// the failed run met.
    #[error("the scanned key differs from the key ssh received")]
    Mismatch,
}

/// Host and port for `ssh-keyscan` from `ssh`'s `known_hosts` name.
fn scan_address(host: &str) -> Option<(&str, u16)> {
    let (name, port) = match host.strip_prefix('[') {
        Some(rest) => {
            let (name, port) = rest.split_once("]:")?;
            (name, port.parse().ok()?)
        }
        None => (host, 22),
    };
    let valid = !name.is_empty() && !name.starts_with('-') && !name.contains(char::is_whitespace);
    valid.then_some((name, port))
}

/// The `ssh-keyscan` arguments for `name` on `port`, of `key_type` or of
/// every type.
fn keyscan_args(name: &str, port: u16, key_type: Option<&str>) -> Vec<String> {
    let mut args = vec![
        "-T".to_owned(),
        KEYSCAN_CONNECT_SECS.to_owned(),
        "-p".to_owned(),
        port.to_string(),
    ];
    if let Some(kind) = key_type {
        args.extend(["-t".to_owned(), kind.to_owned()]);
    }
    args.extend(["--".to_owned(), name.to_owned()]);
    args
}

/// Runs `ssh-keyscan` without a shell and returns the keys it printed.
fn run_keyscan(args: &[String]) -> Result<Vec<ScannedKey>, HostKeyScanError> {
    let program =
        crate::which::find_in_path("ssh-keyscan").ok_or(HostKeyScanError::KeyscanMissing)?;
    let child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(HostKeyScanError::Spawn)?;
    let output = crate::proc::wait_bounded(child, KEYSCAN_TIMEOUT, "ssh-keyscan")
        .map_err(HostKeyScanError::Spawn)?
        .output()
        .ok_or(HostKeyScanError::TimedOut)?;
    Ok(parse_keyscan(&String::from_utf8_lossy(&output.stdout)))
}

/// The key among `keys` that the failed run met: the one with the
/// fingerprint `ssh` reported, else the one of the type it reported, else
/// the first.
fn choose_scanned(
    keys: Vec<ScannedKey>,
    change: &ChangedHostKey,
) -> Result<ScannedKey, HostKeyScanError> {
    if keys.is_empty() {
        return Err(HostKeyScanError::NoKey);
    }
    if let Some(reported) = change.reported_sha256() {
        return keys
            .into_iter()
            .find(|k| k.fingerprint == reported)
            .ok_or(HostKeyScanError::Mismatch);
    }
    let wanted = change.scan_type();
    let position = keys
        .iter()
        .position(|k| wanted.is_some_and(|w| k.family().eq_ignore_ascii_case(w)))
        .unwrap_or(0);
    keys.into_iter()
        .nth(position)
        .ok_or(HostKeyScanError::NoKey)
}

/// Every key `change`'s host presents now, fetched with `ssh-keyscan`.
///
/// Asks for the type `ssh` reported, then for every type if the host sent
/// none of it. The keys are not trusted or written by this.
///
/// Blocking: one or two `ssh-keyscan` runs of up to [`KEYSCAN_TIMEOUT`].
fn scan_keys(change: &ChangedHostKey) -> Result<Vec<ScannedKey>, HostKeyScanError> {
    if !change.direct {
        return Err(HostKeyScanError::NotDirect);
    }
    let (name, port) = scan_address(&change.host).ok_or(HostKeyScanError::Unscannable)?;
    let kind = change.scan_type().and_then(keyscan_type);
    let mut keys = run_keyscan(&keyscan_args(name, port, kind))?;
    if keys.is_empty() && kind.is_some() {
        keys = run_keyscan(&keyscan_args(name, port, None))?;
    }
    Ok(keys)
}

/// Fetches the key `change`'s host presents now, with `ssh-keyscan`.
///
/// Asks for the type `ssh` reported, then for every type if the host sent
/// none of it. The key is not trusted or written by this.
///
/// Blocking: one or two `ssh-keyscan` runs of up to [`KEYSCAN_TIMEOUT`].
///
/// # Errors
///
/// Returns [`HostKeyScanError`] when the host is not reached directly, the
/// scan cannot run or times out, the host sends no key, or the key differs
/// from the one `ssh` reported.
#[doc(hidden)]
pub fn scan_host_key(change: &ChangedHostKey) -> Result<ScannedKey, HostKeyScanError> {
    let key = choose_scanned(scan_keys(change)?, change)?;
    tracing::debug!(
        host = %change.host,
        algorithm = %key.algorithm,
        fingerprint = %key.fingerprint,
        "Scanned the changed SSH host key"
    );
    Ok(key)
}

/// What the dialog for a changed key can offer.
#[derive(Debug)]
pub enum HostKeyReview {
    /// The new key was fetched: show it and offer to replace the old one
    /// with it ([`replace_host_key`]).
    Replace {
        /// The key the host presents now.
        key: ScannedKey,
        /// The fingerprint on record, when it can be read.
        old_fingerprint: Option<String>,
    },
    /// The fetched key is already on record, so it did not change; nothing
    /// is to be removed.
    Unchanged {
        /// The key the host presents to this computer.
        key: ScannedKey,
    },
    /// The new key could not be fetched; only the removal of the old entry
    /// can be offered ([`remove_host_key`]).
    RemoveOnly {
        /// Why the new key could not be fetched.
        reason: HostKeyScanError,
        /// The fingerprint on record, when it can be read.
        old_fingerprint: Option<String>,
    },
}

/// Reads the stored key and scans the new one, for the dialog.
///
/// Blocking. Reads the file and the network only; writes nothing.
#[must_use]
pub fn review_change(change: &ChangedHostKey) -> HostKeyReview {
    review_scan(change, &stored_fingerprints(change), scan_keys(change))
}

/// What the dialog can offer, given the stored `(type, fingerprint)` pairs
/// and the scan's result.
///
/// A scanned key already on record wins over everything else: the host
/// still presents the recorded key to this computer, so nothing is to be
/// removed, even when `ssh` reported another key (it then reached the host
/// another way than `ssh-keyscan` did). Only after that must the scan hold
/// the key `ssh` received.
fn review_scan(
    change: &ChangedHostKey,
    stored: &[(String, String)],
    scan: Result<Vec<ScannedKey>, HostKeyScanError>,
) -> HostKeyReview {
    let old_fingerprint = pick_stored(stored, change.key_type());
    let keys = match scan {
        Ok(keys) => keys,
        Err(reason) => return remove_only(change, reason, old_fingerprint),
    };
    if let Some(key) = keys
        .iter()
        .find(|k| stored.iter().any(|(_, fp)| *fp == k.fingerprint))
    {
        tracing::info!(
            host = %change.host,
            fingerprint = %key.fingerprint,
            "The scanned SSH host key is already on record"
        );
        return HostKeyReview::Unchanged { key: key.clone() };
    }
    match choose_scanned(keys, change) {
        Ok(key) => {
            tracing::debug!(
                host = %change.host,
                algorithm = %key.algorithm,
                fingerprint = %key.fingerprint,
                "Scanned the changed SSH host key"
            );
            HostKeyReview::Replace {
                key,
                old_fingerprint,
            }
        }
        Err(reason) => remove_only(change, reason, old_fingerprint),
    }
}

/// The removal-only offer, with the reason the new key cannot be shown.
fn remove_only(
    change: &ChangedHostKey,
    reason: HostKeyScanError,
    old_fingerprint: Option<String>,
) -> HostKeyReview {
    tracing::info!(host = %change.host, %reason, "Could not scan the changed SSH host key");
    HostKeyReview::RemoveOnly {
        reason,
        old_fingerprint,
    }
}

/// How the new `known_hosts` entry was written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryForm {
    /// The host name in clear, as the old entry was.
    Plain,
    /// The host name hashed (`|1|salt|hash`), as the old entry was.
    Hashed,
}

/// Why a scanned key did not replace the old one. On every variant before
/// [`HostKeyReplaceError::Removal`] the file is untouched.
#[derive(Debug, thiserror::Error)]
pub enum HostKeyReplaceError {
    /// The key is not the one whose fingerprint the user confirmed.
    #[error("the key is not the one that was confirmed")]
    NotConfirmed,
    /// The key is not the one `ssh` received on the failed run.
    #[error("the key differs from the key ssh received")]
    NotReported,
    /// The key is already on record, so there is nothing to replace.
    #[error("the key is already in known_hosts")]
    Unchanged,
    /// The `known_hosts` file could not be read.
    #[error("could not read the known_hosts file: {0}")]
    Read(#[source] std::io::Error),
    /// The old entry could not be removed.
    #[error(transparent)]
    Removal(#[from] HostKeyRemovalError),
    /// The old entry was removed but the new one could not be written.
    #[error("could not write the known_hosts file: {0}")]
    Write(#[source] std::io::Error),
    /// No random salt for a hashed entry could be drawn.
    #[error("could not hash the host name")]
    Hash,
}

/// Whether line `line` (1-based) of `contents` is a hashed entry.
fn line_is_hashed(contents: &str, line: Option<usize>) -> bool {
    line.and_then(|n| contents.lines().nth(n.checked_sub(1)?))
        .is_some_and(|l| l.trim_start().starts_with(HASHED_PREFIX))
}

/// The `known_hosts` host field `|1|<salt>|<hmac>` for `host`, as OpenSSH's
/// `HashKnownHosts` writes it: HMAC-SHA1 of the host keyed by a random
/// 20-byte salt.
fn hashed_host(host: &str) -> Result<String, HostKeyReplaceError> {
    use ring::rand::SecureRandom;
    let mut salt = [0_u8; 20];
    ring::rand::SystemRandom::new()
        .fill(&mut salt)
        .map_err(|_| HostKeyReplaceError::Hash)?;
    let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, &salt);
    let tag = ring::hmac::sign(&key, host.as_bytes());
    Ok(format!(
        "{HASHED_PREFIX}{}|{}",
        data_encoding::BASE64.encode(&salt),
        data_encoding::BASE64.encode(tag.as_ref())
    ))
}

/// The one `known_hosts` line for `key` under `host`, ending in a newline.
fn entry_line(
    host: &str,
    key: &ScannedKey,
    form: EntryForm,
) -> Result<String, HostKeyReplaceError> {
    let host_field = match form {
        EntryForm::Plain => host.to_owned(),
        EntryForm::Hashed => hashed_host(host)?,
    };
    Ok(format!("{host_field} {} {}\n", key.algorithm, key.key))
}

/// Appends `entry` to `path` in one write, after a newline when the file
/// does not end in one.
fn append_entry(path: &Path, entry: &str) -> std::io::Result<()> {
    let current = std::fs::read(path)?;
    let mut buf = String::with_capacity(entry.len() + 1);
    if current.last().is_some_and(|b| *b != b'\n') {
        buf.push('\n');
    }
    buf.push_str(entry);
    let mut file = std::fs::OpenOptions::new().append(true).open(path)?;
    file.write_all(buf.as_bytes())?;
    file.sync_all()
}

/// Replaces the old key of `change`'s host with `key`, the scanned key the
/// user confirmed.
///
/// `confirmed_fingerprint` is the fingerprint the dialog showed. The key is
/// refused, and the file left untouched, unless its own fingerprint is that
/// one, it is the key `ssh` reported on the failed run (when `ssh` printed a
/// SHA-256 fingerprint) and it is not on record already. Then the host's old
/// entries are removed with `ssh-keygen -R` (the previous contents stay in
/// `<file>.old`) and exactly one line for `key` is appended to the same
/// file, hashed when the old entry was hashed. Other hosts' lines are kept
/// and so are the file's permissions.
///
/// Blocking. Call it only after the user confirmed the key in the dialog.
///
/// # Errors
///
/// Returns [`HostKeyReplaceError`] when the key is refused, the file cannot
/// be read or written, or `ssh-keygen` fails.
pub fn replace_host_key(
    change: &ChangedHostKey,
    key: &ScannedKey,
    confirmed_fingerprint: &str,
) -> Result<EntryForm, HostKeyReplaceError> {
    let blob = data_encoding::BASE64
        .decode(key.key.as_bytes())
        .map_err(|_| HostKeyReplaceError::NotConfirmed)?;
    let fingerprint = sha256_fingerprint(&blob);
    if fingerprint != key.fingerprint || fingerprint != confirmed_fingerprint {
        return Err(HostKeyReplaceError::NotConfirmed);
    }
    if change.reported_sha256().is_some_and(|r| r != fingerprint) {
        return Err(HostKeyReplaceError::NotReported);
    }
    if stored_fingerprints(change)
        .iter()
        .any(|(_, fp)| *fp == fingerprint)
    {
        return Err(HostKeyReplaceError::Unchanged);
    }
    let path = change.known_hosts.as_path();
    let before = std::fs::read(path).map_err(HostKeyReplaceError::Read)?;
    let permissions = std::fs::metadata(path)
        .map_err(HostKeyReplaceError::Read)?
        .permissions();
    let form = if line_is_hashed(&String::from_utf8_lossy(&before), change.line) {
        EntryForm::Hashed
    } else {
        EntryForm::Plain
    };
    let entry = entry_line(&change.host, key, form)?;

    remove_host_key(change)?;
    append_entry(path, &entry).map_err(HostKeyReplaceError::Write)?;
    // `ssh-keygen -R` writes a fresh file, which can come out with other
    // permissions than the user gave the old one.
    std::fs::set_permissions(path, permissions).map_err(HostKeyReplaceError::Write)?;
    tracing::info!(
        host = %change.host,
        known_hosts = %path.display(),
        fingerprint = %fingerprint,
        ?form,
        "Replaced a changed SSH host key with the scanned key the user confirmed"
    );
    Ok(form)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// OpenSSH 9's output for a changed key, with the path left open.
    fn changed_output(host: &str, path: &str) -> String {
        changed_output_with(
            host,
            path,
            "SHA256:+Dl4dHEvwEXHsofKooZVrUF/XBtu/ao5yPdDKercIYI",
        )
    }

    /// The same output, with the fingerprint of the key the host sent.
    fn changed_output_with(host: &str, path: &str, fingerprint: &str) -> String {
        format!(
            "@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@\r\n\
             @    WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED!     @\r\n\
             @@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@\r\n\
             IT IS POSSIBLE THAT SOMEONE IS DOING SOMETHING NASTY!\r\n\
             Someone could be eavesdropping on you right now (man-in-the-middle attack)!\r\n\
             It is also possible that a host key has just been changed.\r\n\
             The fingerprint for the ED25519 key sent by the remote host is\r\n\
             {fingerprint}.\r\n\
             Please contact your system administrator.\r\n\
             Add correct host key in {path} to get rid of this message.\r\n\
             Offending ED25519 key in {path}:3\r\n  \
             remove with:\r\n  \
             ssh-keygen -f '{path}' -R '{host}'\r\n\
             Host key for {host} has changed and you have requested strict checking.\r\n\
             Host key verification failed.\r\n"
        )
    }

    fn route(host: &str, jump: Option<&str>) -> Vec<String> {
        route_hosts(host, jump)
    }

    fn changed(stderr: &str, route: &[String]) -> Option<ChangedHostKey> {
        match classify(stderr, route) {
            HostKeyFailure::Changed(change) => change,
            other => panic!("expected a changed key, got {other:?}"),
        }
    }

    #[test]
    fn classifies_changed_unknown_and_other() {
        let r = route("pve", None);
        let out = changed_output("pve", "/home/u/.ssh/known_hosts");
        let change = changed(&out, &r).expect("located");
        assert_eq!(change.host(), "pve");
        assert_eq!(change.key_type(), Some("ED25519"));
        assert_eq!(
            change.new_fingerprint(),
            Some("SHA256:+Dl4dHEvwEXHsofKooZVrUF/XBtu/ao5yPdDKercIYI")
        );
        assert_eq!(change.known_hosts(), Path::new("/home/u/.ssh/known_hosts"));

        for unknown in [
            "Host key verification failed.\r\n",
            "No ED25519 host key is known for [127.0.0.1]:2222 and you have requested strict checking.\r\nHost key verification failed.\r\n",
        ] {
            assert_eq!(classify(unknown, &r), HostKeyFailure::Unknown, "{unknown}");
        }
        for other in [
            "root@pve: Permission denied (publickey,password).",
            "ssh: connect to host pve port 22: Connection timed out",
            "",
        ] {
            assert_eq!(classify(other, &r), HostKeyFailure::Other, "{other}");
        }
    }

    #[test]
    fn keeps_spaces_in_the_path_and_the_port_in_the_host() {
        let path = "/home/u/.var/app/io.github.totoshko88.RustConn/my data/known_hosts";
        let out = changed_output("[pve]:2222", path);
        let change = changed(&out, &route("pve", None)).expect("located");
        assert_eq!(change.host(), "[pve]:2222");
        assert_eq!(change.known_hosts(), Path::new(path));
    }

    #[test]
    fn newer_wording_with_the_key_type_is_changed_too() {
        let out = "ED25519 host key for pve has changed and you have requested strict checking.\nOffending ED25519 key in /k:1\nHost key verification failed.\n";
        let change = changed(out, &route("PVE", None)).expect("located");
        assert_eq!(change.host(), "pve");
        assert_eq!(change.new_fingerprint(), None);
    }

    #[test]
    fn a_jump_host_on_the_route_is_located() {
        let r = route("10.0.0.5", Some("admin@pve2:22,root@bastion"));
        assert_eq!(r, ["10.0.0.5", "pve2", "bastion"]);
        let out = changed_output("bastion", "/k");
        assert_eq!(changed(&out, &r).expect("located").host(), "bastion");
        assert_eq!(route_hosts("h", Some("[fd00::1]:2222")), ["h", "fd00::1"]);
    }

    #[test]
    fn a_host_not_on_the_route_is_not_located() {
        // A remote command could print the warning itself; it must not get
        // another host's entry removed.
        let out = changed_output("other.example", "/home/u/.ssh/known_hosts");
        assert_eq!(
            classify(&out, &route("pve", None)),
            HostKeyFailure::Changed(None)
        );
    }

    #[test]
    fn a_warning_without_the_file_is_not_located() {
        let out = "@    WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED!     @\nHost key for pve has changed and you have requested strict checking.\n";
        assert_eq!(
            classify(out, &route("pve", None)),
            HostKeyFailure::Changed(None)
        );
        // "Offending key for IP" names the address entry, not the host's.
        let ip = format!("{out}Offending key for IP in /k:2\n");
        assert_eq!(
            classify(&ip, &route("pve", None)),
            HostKeyFailure::Changed(None)
        );
    }

    #[test]
    fn removal_only_names_the_file_and_the_reported_host() {
        let out = changed_output("[pve]:2222", "/a dir/known_hosts");
        let change = changed(&out, &route("pve", None)).expect("located");
        let args = removal_args(&change);
        assert_eq!(
            args,
            ["-f", "/a dir/known_hosts", "-R", "[pve]:2222"].map(OsString::from)
        );
    }

    #[test]
    fn parses_the_stored_fingerprint() {
        let out = "# Host pve found: line 1 \npve RSA SHA256:rsa\npve ED25519 SHA256:ed\n";
        assert_eq!(
            parse_lookup(out, Some("ED25519")).as_deref(),
            Some("SHA256:ed")
        );
        assert_eq!(parse_lookup(out, None).as_deref(), Some("SHA256:rsa"));
        assert_eq!(parse_lookup("# Host pve found\n", None), None);
    }

    fn have_keygen() -> bool {
        crate::which::find_in_path("ssh-keygen").is_some()
    }

    fn public_key(dir: &Path, name: &str) -> String {
        let path = dir.join(name);
        let status = Command::new("ssh-keygen")
            .args(["-q", "-t", "ed25519", "-N", ""])
            .arg("-f")
            .arg(&path)
            .status()
            .expect("ssh-keygen runs");
        assert!(status.success());
        let public = std::fs::read_to_string(path.with_extension("pub")).expect("public key");
        public
            .split_whitespace()
            .take(2)
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// The removal that a host which cannot be scanned is offered (variant A
    /// of issue #605) only takes the reported host out of the file ssh read.
    /// Nothing is added or accepted, other hosts keep their lines, and the
    /// host is unknown afterwards, so the next strict run still refuses it.
    #[test]
    fn a_changed_key_is_only_ever_removed_never_added() {
        if !have_keygen() {
            return;
        }
        let dir = tempfile::tempdir().expect("temp dir");
        let old = public_key(dir.path(), "old");
        let other = public_key(dir.path(), "other");
        let file = dir.path().join("known hosts");
        let before = format!("[pve]:2222 {old}\nbastion {other}\n");
        std::fs::write(&file, &before).expect("write known_hosts");

        let out = changed_output("[pve]:2222", &file.display().to_string());
        let change = changed(&out, &route("pve", Some("bastion"))).expect("located");
        let old_fp = stored_fingerprint(&change).expect("stored fingerprint");
        assert!(old_fp.starts_with("SHA256:"), "{old_fp}");
        assert_ne!(change.new_fingerprint(), Some(old_fp.as_str()));

        remove_host_key(&change).expect("removed");
        let after = std::fs::read_to_string(&file).expect("read known_hosts");
        assert_eq!(after, format!("bastion {other}\n"));
        assert!(!after.contains(&old), "the old key is gone");
        assert!(after.len() < before.len(), "nothing was added");
        assert_eq!(stored_fingerprint(&change), None, "the host is unknown now");

        // A second removal finds nothing and changes nothing.
        remove_host_key(&change).expect("idempotent");
        assert_eq!(std::fs::read_to_string(&file).expect("read"), after);
    }

    /// A base64 key blob that names `algorithm`, as a public key does.
    fn blob(algorithm: &str, filler: u8) -> String {
        let mut bytes = (algorithm.len() as u32).to_be_bytes().to_vec();
        bytes.extend(algorithm.as_bytes());
        bytes.extend([0, 0, 0, 4, filler, filler, filler, filler]);
        data_encoding::BASE64.encode(&bytes)
    }

    #[test]
    fn parses_keyscan_output_of_several_types() {
        let ed = blob("ssh-ed25519", 1);
        let rsa = blob("ssh-rsa", 2);
        let ecdsa = blob("ecdsa-sha2-nistp256", 3);
        let out = format!(
            "# pve:22 SSH-2.0-OpenSSH_9.6\n\
             pve ssh-rsa {rsa}\n\
             \n\
             pve ecdsa-sha2-nistp256 {ecdsa} a comment\n\
             |1|c2FsdA==|aGFzaA== ssh-ed25519 {ed}\n"
        );
        let keys = parse_keyscan(&out);
        let algorithms: Vec<&str> = keys.iter().map(ScannedKey::algorithm).collect();
        assert_eq!(
            algorithms,
            ["ssh-rsa", "ecdsa-sha2-nistp256", "ssh-ed25519"]
        );
        let families: Vec<&str> = keys.iter().map(ScannedKey::family).collect();
        assert_eq!(families, ["RSA", "ECDSA", "ED25519"]);
        for key in &keys {
            assert!(key.fingerprint().starts_with("SHA256:"), "{key:?}");
            assert!(!key.fingerprint().ends_with('='), "unpadded like ssh");
        }
        assert_ne!(keys[0].fingerprint(), keys[2].fingerprint());
        // Debug names the fingerprint, never the key itself.
        assert!(!format!("{:?}", keys[2]).contains(&ed));
    }

    #[test]
    fn keyscan_garbage_yields_no_key() {
        let ed = blob("ssh-ed25519", 1);
        for garbage in [
            String::new(),
            "garbage".to_owned(),
            "# only a comment".to_owned(),
            "pve ssh-ed25519".to_owned(),
            "pve ssh-ed25519 !!!not-base64!!!".to_owned(),
            // The blob names another algorithm than the line claims.
            format!("pve ssh-rsa {ed}"),
            format!("pve ssh-ed25519;rm {ed}"),
            "pve ssh-ed25519 AAAA".to_owned(),
        ] {
            assert!(parse_keyscan(&garbage).is_empty(), "{garbage}");
        }
    }

    #[test]
    fn the_fingerprint_is_the_one_ssh_keygen_prints() {
        if !have_keygen() {
            return;
        }
        let dir = tempfile::tempdir().expect("temp dir");
        let public = public_key(dir.path(), "k");
        let key = parse_key_line(&format!("pve {public}")).expect("a key");
        let listed = Command::new("ssh-keygen")
            .arg("-lf")
            .arg(dir.path().join("k.pub"))
            .output()
            .expect("ssh-keygen -l");
        let listed = String::from_utf8_lossy(&listed.stdout).into_owned();
        assert_eq!(listed.split_whitespace().nth(1), Some(key.fingerprint()));
    }

    #[test]
    fn the_scan_address_is_the_host_and_port_ssh_named() {
        assert_eq!(scan_address("pve"), Some(("pve", 22)));
        assert_eq!(scan_address("[pve]:2222"), Some(("pve", 2222)));
        assert_eq!(scan_address("[fd00::1]:2222"), Some(("fd00::1", 2222)));
        assert_eq!(scan_address("fd00::1"), Some(("fd00::1", 22)));
        assert_eq!(scan_address("-oProxyCommand=x"), None);
        assert_eq!(scan_address("[pve]:port"), None);
        assert_eq!(scan_address("[]:22"), None);
        let args = keyscan_args("pve", 2222, Some("ed25519"));
        assert_eq!(
            args,
            ["-T", "5", "-p", "2222", "-t", "ed25519", "--", "pve"]
        );
        assert_eq!(
            keyscan_args("pve", 22, None),
            ["-T", "5", "-p", "22", "--", "pve"]
        );
    }

    #[test]
    fn the_scan_asks_for_the_type_ssh_reported() {
        let change = changed(&changed_output("pve", "/k"), &route("pve", None)).expect("located");
        assert_eq!(change.scan_type(), Some("ED25519"));
        assert_eq!(change.scan_type().and_then(keyscan_type), Some("ed25519"));
        assert_eq!(keyscan_type("ECDSA"), Some("ecdsa"));
        assert_eq!(keyscan_type("XMSS"), None, "unknown: every type");
    }

    #[test]
    fn only_the_host_this_computer_connects_to_is_scanned() {
        let alone = changed(&changed_output("pve", "/k"), &route("pve", None)).expect("located");
        assert!(alone.reachable_directly());

        // Target-first chain: bastion is the hop this computer reaches.
        let r = route("10.0.0.5", Some("pve2,bastion"));
        for (host, direct) in [("10.0.0.5", false), ("pve2", false), ("bastion", true)] {
            let change = changed(&changed_output(host, "/k"), &r).expect("located");
            assert_eq!(change.reachable_directly(), direct, "{host}");
        }
        let inner = changed(&changed_output("pve2", "/k"), &r).expect("located");
        assert!(matches!(
            scan_host_key(&inner),
            Err(HostKeyScanError::NotDirect)
        ));
    }

    #[test]
    fn the_scanned_key_must_be_the_key_ssh_received() {
        let ed =
            parse_key_line(&format!("pve ssh-ed25519 {}", blob("ssh-ed25519", 1))).expect("ed");
        let rsa = parse_key_line(&format!("pve ssh-rsa {}", blob("ssh-rsa", 2))).expect("rsa");
        let r = route("pve", None);

        let reported =
            changed(&changed_output_with("pve", "/k", ed.fingerprint()), &r).expect("located");
        let chosen = choose_scanned(vec![rsa.clone(), ed.clone()], &reported).expect("chosen");
        assert_eq!(chosen, ed);
        assert!(matches!(
            choose_scanned(vec![rsa.clone()], &reported),
            Err(HostKeyScanError::Mismatch)
        ));
        assert!(matches!(
            choose_scanned(Vec::new(), &reported),
            Err(HostKeyScanError::NoKey)
        ));

        // Without a SHA-256 fingerprint from ssh the reported type decides.
        let out = "ED25519 host key for pve has changed and you have requested strict checking.\nOffending ED25519 key in /k:1\n";
        let unreported = changed(out, &r).expect("located");
        let chosen = choose_scanned(vec![rsa, ed.clone()], &unreported).expect("chosen");
        assert_eq!(chosen, ed);
    }

    #[test]
    fn a_hashed_host_field_is_what_ssh_hashes() {
        let field = hashed_host("[pve]:2222").expect("hashed");
        let rest = field.strip_prefix(HASHED_PREFIX).expect("prefix");
        let (salt, hash) = rest.split_once('|').expect("two parts");
        let salt = data_encoding::BASE64.decode(salt.as_bytes()).expect("salt");
        assert_eq!(salt.len(), 20);
        let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, &salt);
        let hash = data_encoding::BASE64.decode(hash.as_bytes()).expect("hash");
        assert!(ring::hmac::verify(&key, b"[pve]:2222", &hash).is_ok());
        assert!(line_is_hashed("a x y\n|1|s|h x y\n", Some(2)));
        assert!(!line_is_hashed("a x y\n|1|s|h x y\n", Some(1)));
        assert!(!line_is_hashed("a x y\n", Some(5)));
        assert!(!line_is_hashed("a x y\n", Some(0)));
    }

    /// A `known_hosts` in a directory with a space, holding the old key of
    /// `[pve]:2222` and two other hosts, and the scanned new key.
    struct ReplaceCase {
        _dir: tempfile::TempDir,
        file: PathBuf,
        before: String,
        others: [String; 2],
        old_line: String,
        new_key: ScannedKey,
    }

    fn replace_case(hash_old: bool) -> ReplaceCase {
        let dir = tempfile::tempdir().expect("temp dir");
        let keys = dir.path().join("my keys");
        std::fs::create_dir(&keys).expect("key dir");
        let old = public_key(&keys, "old");
        let new = public_key(&keys, "new");
        let other = public_key(&keys, "other");
        let file = keys.join("known hosts");
        let others = [
            format!("bastion {other}\n"),
            format!("other.example {other} a comment\n"),
        ];
        std::fs::write(&file, format!("[pve]:2222 {old}\n")).expect("write");
        if hash_old {
            let hashed = Command::new("ssh-keygen")
                .arg("-H")
                .arg("-f")
                .arg(&file)
                .output()
                .expect("ssh-keygen -H");
            assert!(hashed.status.success());
            std::fs::remove_file(keys.join("known hosts.old")).expect("drop .old");
        }
        let old_line = std::fs::read_to_string(&file).expect("read");
        // The old entry sits between the other hosts, and the file has no
        // trailing newline.
        let before = format!("{}{old_line}{}", others[0], others[1].trim_end());
        std::fs::write(&file, &before).expect("write");
        let new_key = parse_key_line(&format!("x {new}")).expect("new key");
        ReplaceCase {
            _dir: dir,
            file,
            before,
            others,
            old_line,
            new_key,
        }
    }

    impl ReplaceCase {
        fn change(&self, fingerprint: &str) -> ChangedHostKey {
            let out =
                changed_output_with("[pve]:2222", &self.file.display().to_string(), fingerprint)
                    .replace(":3\r\n", ":2\r\n");
            changed(&out, &route("pve", None)).expect("located")
        }

        fn contents(&self) -> String {
            std::fs::read_to_string(&self.file).expect("read")
        }
    }

    #[cfg(unix)]
    fn mode(path: &Path) -> u32 {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path)
            .expect("metadata")
            .permissions()
            .mode()
            & 0o777
    }

    #[cfg(unix)]
    #[test]
    fn replace_swaps_only_that_hosts_entry_for_the_scanned_key() {
        use std::os::unix::fs::PermissionsExt;
        if !have_keygen() {
            return;
        }
        let case = replace_case(false);
        std::fs::set_permissions(&case.file, std::fs::Permissions::from_mode(0o644))
            .expect("chmod");
        let change = case.change(case.new_key.fingerprint());

        let form =
            replace_host_key(&change, &case.new_key, case.new_key.fingerprint()).expect("replaced");
        assert_eq!(form, EntryForm::Plain);
        let after = case.contents();
        assert_eq!(
            after,
            format!(
                "{}{}[pve]:2222 {} {}\n",
                case.others[0], case.others[1], case.new_key.algorithm, case.new_key.key
            ),
            "other hosts byte-identical, one new line, trailing newline"
        );
        assert!(!after.contains(case.old_line.trim()));
        assert_eq!(mode(&case.file), 0o644, "permissions kept");
        assert_eq!(
            stored_fingerprints(&change),
            [("ED25519".to_owned(), case.new_key.fingerprint().to_owned())]
        );
    }

    #[test]
    fn replace_keeps_a_hashed_file_hashed() {
        if !have_keygen() {
            return;
        }
        let case = replace_case(true);
        assert!(case.old_line.starts_with(HASHED_PREFIX));
        let change = case.change(case.new_key.fingerprint());
        let form =
            replace_host_key(&change, &case.new_key, case.new_key.fingerprint()).expect("replaced");
        assert_eq!(form, EntryForm::Hashed);
        let after = case.contents();
        let last = after.lines().last().expect("a line");
        assert!(last.starts_with(HASHED_PREFIX), "{last}");
        assert!(!after.contains("[pve]:2222"), "the name stays hashed");
        assert!(!after.contains(case.old_line.trim()));
        // ssh-keygen finds the new key under the host name.
        assert_eq!(
            stored_fingerprint(&change).as_deref(),
            Some(case.new_key.fingerprint())
        );
    }

    /// The proof for issue #605: a changed key reaches `known_hosts` only as
    /// the scanned key whose fingerprint the user confirmed. Every other key
    /// is refused and the file stays byte for byte as it was.
    #[test]
    fn replace_refuses_any_key_but_the_confirmed_one() {
        if !have_keygen() {
            return;
        }
        let case = replace_case(false);
        let change = case.change(case.new_key.fingerprint());
        let other = parse_key_line(&format!("x ssh-ed25519 {}", blob("ssh-ed25519", 9)))
            .expect("other key");

        // The dialog showed another fingerprint than this key's.
        assert!(matches!(
            replace_host_key(&change, &case.new_key, other.fingerprint()),
            Err(HostKeyReplaceError::NotConfirmed)
        ));
        // A key whose fingerprint was tampered with after the scan.
        let mut forged = other.clone();
        forged.fingerprint = case.new_key.fingerprint().to_owned();
        assert!(matches!(
            replace_host_key(&change, &forged, case.new_key.fingerprint()),
            Err(HostKeyReplaceError::NotConfirmed)
        ));
        // Confirmed, but not the key ssh received on the failed run.
        assert!(matches!(
            replace_host_key(&change, &other, other.fingerprint()),
            Err(HostKeyReplaceError::NotReported)
        ));
        assert_eq!(case.contents(), case.before, "nothing written");
        assert!(!case.file.with_extension("old").exists());
    }

    #[test]
    fn an_unchanged_key_is_not_removed() {
        if !have_keygen() {
            return;
        }
        let case = replace_case(false);
        let stored = parse_key_line(&case.old_line).expect("old key");
        let change = case.change(stored.fingerprint());
        assert_eq!(
            stored_fingerprint(&change).as_deref(),
            Some(stored.fingerprint())
        );
        assert!(matches!(
            replace_host_key(&change, &stored, stored.fingerprint()),
            Err(HostKeyReplaceError::Unchanged)
        ));
        assert_eq!(case.contents(), case.before, "nothing removed");
    }

    /// ssh reported key B (its SHA-256 fingerprint), but the scan returns
    /// the stored key A: the key did not change for this computer, so the
    /// review offers no removal, even though B is not among the scanned keys.
    #[test]
    fn a_scan_of_the_stored_key_is_unchanged_even_when_ssh_reported_another() {
        if !have_keygen() {
            return;
        }
        let case = replace_case(false);
        let stored_key = parse_key_line(&case.old_line).expect("old key");
        let change = case.change(case.new_key.fingerprint());
        let stored = stored_fingerprints(&change);
        assert_eq!(stored.len(), 1);

        let review = review_scan(&change, &stored, Ok(vec![stored_key.clone()]));
        let HostKeyReview::Unchanged { key } = review else {
            panic!("expected Unchanged, got {review:?}");
        };
        assert_eq!(key, stored_key);

        // The stored key among others still decides, before ssh's report.
        let review = review_scan(&change, &stored, Ok(vec![case.new_key.clone(), stored_key]));
        assert!(
            matches!(review, HostKeyReview::Unchanged { .. }),
            "{review:?}"
        );

        // Without the stored key, the reported key is offered, else nothing.
        let review = review_scan(&change, &stored, Ok(vec![case.new_key.clone()]));
        assert!(
            matches!(review, HostKeyReview::Replace { .. }),
            "{review:?}"
        );
        let other = parse_key_line(&format!("pve ssh-rsa {}", blob("ssh-rsa", 9))).expect("rsa");
        let review = review_scan(&change, &stored, Ok(vec![other]));
        assert!(
            matches!(
                review,
                HostKeyReview::RemoveOnly {
                    reason: HostKeyScanError::Mismatch,
                    ..
                }
            ),
            "{review:?}"
        );
        assert_eq!(case.contents(), case.before, "the review writes nothing");
    }

    /// Outside the tests, the only write to a `known_hosts` file is
    /// `append_entry`, called only by `replace_host_key` after its checks,
    /// and nothing in this module accepts a key on ssh's behalf.
    #[test]
    fn the_replace_is_the_only_path_that_writes_a_key() {
        let source = include_str!("ssh_host_key.rs");
        let code = source
            .split("#[cfg(test)]\nmod tests {")
            .next()
            .expect("code part");
        assert_eq!(
            code.matches("append_entry(").count(),
            2,
            "definition and one call"
        );
        assert_eq!(code.matches("OpenOptions").count(), 1);
        assert_eq!(code.matches("fs::write").count(), 0);
        assert_eq!(code.matches("accept-new").count(), 0);
        assert_eq!(code.matches("StrictHostKeyChecking=no").count(), 0);
        assert_eq!(code.matches("StrictHostKeyChecking=accept").count(), 0);
        assert_eq!(
            code.matches(".arg(").count(),
            0,
            "no ssh option is built here"
        );
        let replace = code.find("pub fn replace_host_key").expect("replace");
        let call = code.find("append_entry(path, &entry)").expect("call");
        assert!(call > replace, "called from replace_host_key");
        let refusals = code[replace..call].matches("return Err(").count();
        assert_eq!(refusals, 3, "confirmed, reported, unchanged come first");
    }

    /// A free TCP port on the loopback interface.
    fn free_port() -> u16 {
        std::net::TcpListener::bind("127.0.0.1:0")
            .and_then(|l| l.local_addr())
            .expect("free port")
            .port()
    }

    /// An unprivileged `sshd` with `host_key`, on `port`, killed on drop.
    struct Sshd(std::process::Child);

    impl Sshd {
        fn start(host_key: &Path, port: u16) -> Self {
            let child = Command::new("/usr/sbin/sshd")
                .args(["-D", "-e", "-f", "/dev/null", "-h"])
                .arg(host_key)
                .args(["-p", &port.to_string()])
                .args(["-o", "ListenAddress=127.0.0.1", "-o", "PidFile=none"])
                .args(["-o", "UsePAM=no"])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .expect("start sshd");
            let sshd = Self(child);
            for _ in 0..100 {
                if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() {
                    return sshd;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            drop(sshd);
            panic!("sshd did not listen on {port}");
        }
    }

    impl Drop for Sshd {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    /// The stderr of a strict, batch `ssh` to the local sshd.
    fn strict_ssh(known_hosts: &Path, port: u16) -> String {
        let out = Command::new("ssh")
            .args(["-F", "/dev/null", "-o", "StrictHostKeyChecking=yes"])
            .args(["-o", "BatchMode=yes", "-o", "ConnectTimeout=5"])
            .args(["-o", "GlobalKnownHostsFile=/dev/null"])
            .arg("-o")
            .arg(
                crate::ssh_tunnel::user_known_hosts_option(known_hosts)
                    .expect("a path ssh can be given"),
            )
            .args(["-p", &port.to_string(), "-l", "nobody", "127.0.0.1", "true"])
            .output()
            .expect("run ssh");
        String::from_utf8_lossy(&out.stderr).into_owned()
    }

    /// End to end against a real, unprivileged `sshd` with throwaway host
    /// keys: a changed key is scanned, replaced after "confirmation", the
    /// strict retry accepts it, and a key that changes again is refused
    /// again rather than trusted. Needs `/usr/sbin/sshd`, `ssh`,
    /// `ssh-keyscan` and `ssh-keygen`; run with
    /// `cargo test -p rustconn-core --lib ssh_host_key::tests::real_sshd -- --ignored`.
    #[test]
    #[ignore = "starts a local sshd"]
    fn real_sshd_changed_key_is_scanned_replaced_and_rechecked() {
        let dir = tempfile::tempdir().expect("temp dir");
        let keys = dir.path().join("host keys");
        std::fs::create_dir(&keys).expect("dir");
        let old = public_key(&keys, "old");
        let _new = public_key(&keys, "new");
        let _third = public_key(&keys, "third");
        let port = free_port();
        let known_hosts = keys.join("known hosts");
        std::fs::write(&known_hosts, format!("[127.0.0.1]:{port} {old}\n")).expect("write");
        let route = route_hosts("127.0.0.1", None);

        let sshd = Sshd::start(&keys.join("new"), port);
        let change = changed(&strict_ssh(&known_hosts, port), &route).expect("located");
        let HostKeyReview::Replace {
            key,
            old_fingerprint,
        } = review_change(&change)
        else {
            panic!("the new key is scanned");
        };
        assert_eq!(Some(key.fingerprint()), change.new_fingerprint());
        assert!(old_fingerprint.is_some());
        replace_host_key(&change, &key, key.fingerprint()).expect("replaced");
        let retry = strict_ssh(&known_hosts, port);
        assert_eq!(classify(&retry, &route), HostKeyFailure::Other, "{retry}");
        drop(sshd);

        // The host changes its key once more: refused and scanned again.
        let _sshd = Sshd::start(&keys.join("third"), port);
        let again = changed(&strict_ssh(&known_hosts, port), &route).expect("located");
        let HostKeyReview::Replace { key: third, .. } = review_change(&again) else {
            panic!("scanned again");
        };
        assert_ne!(third.fingerprint(), key.fingerprint());
    }
}
