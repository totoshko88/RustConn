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
//! The only thing this module can do with a changed key is remove the old
//! entry ([`remove_host_key`], `ssh-keygen -R`). It never writes a key, never
//! accepts one and never relaxes `StrictHostKeyChecking`: after a removal the
//! host is simply unknown, and the next background run refuses it until the
//! user has connected once and accepted the new key in a terminal. The GUI
//! calls [`remove_host_key`] only from the confirmation dialog.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

/// How long `ssh-keygen -R` or `-F` may take on a `known_hosts` file.
const KEYGEN_TIMEOUT: Duration = Duration::from_secs(10);

/// A host whose key differs from the one in `known_hosts`.
///
/// Built only by [`classify`], from `ssh`'s own warning, so it always names
/// a host on the route of the run that failed and the file `ssh` read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangedHostKey {
    host: String,
    key_type: Option<String>,
    new_fingerprint: Option<String>,
    known_hosts: PathBuf,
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

/// The type and file of the `Offending <TYPE> key in <file>:<line>` line.
fn offending_entry(line: &str) -> Option<(&str, PathBuf)> {
    let rest = line.trim().strip_prefix("Offending ")?;
    let (key_type, location) = rest.split_once(" key in ")?;
    if key_type.is_empty() || key_type.contains(char::is_whitespace) {
        return None;
    }
    let (path, number) = location.rsplit_once(':')?;
    if path.is_empty() || number.is_empty() || !number.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some((key_type, PathBuf::from(path)))
}

/// The fingerprint on the line after "The fingerprint for the … key sent by
/// the remote host is".
fn new_fingerprint(stderr: &str) -> Option<String> {
    let mut lines = stderr.lines();
    lines.find(|l| l.contains("key sent by the remote host is"))?;
    let fingerprint = lines.next()?.trim().trim_end_matches('.');
    let plausible = fingerprint.starts_with("SHA256:") || fingerprint.starts_with("MD5:");
    (plausible
        && fingerprint
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "+/=:".contains(c)))
    .then(|| fingerprint.to_owned())
}

fn locate_change(stderr: &str, route: &[String]) -> Option<ChangedHostKey> {
    let host = stderr.lines().find_map(changed_host_token)?;
    let bare = bare_host(host);
    if !route.iter().any(|h| h.eq_ignore_ascii_case(bare)) {
        tracing::debug!(%host, "Changed host key reported for a host not on this route");
        return None;
    }
    let (key_type, known_hosts) = stderr.lines().find_map(offending_entry)?;
    Some(ChangedHostKey {
        host: host.to_owned(),
        key_type: Some(key_type.to_owned()),
        new_fingerprint: new_fingerprint(stderr),
        known_hosts,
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

/// The fingerprint of the key `known_hosts` holds for `change`'s host
/// (`ssh-keygen -l -F`), preferring the type `ssh` reported, or `None`.
///
/// Blocking. Reads the file only.
#[must_use]
pub fn stored_fingerprint(change: &ChangedHostKey) -> Option<String> {
    let args: Vec<OsString> = vec![
        "-l".into(),
        "-F".into(),
        change.host.clone().into(),
        "-f".into(),
        change.known_hosts.clone().into_os_string(),
    ];
    let output = run_keygen(&args).ok()?;
    if !output.status.success() {
        return None;
    }
    parse_lookup(&String::from_utf8_lossy(&output.stdout), change.key_type())
}

/// The fingerprint from `ssh-keygen -l -F` output (`<host> <TYPE> <fp>`
/// lines after `#` comments), the line of `key_type` first.
fn parse_lookup(stdout: &str, key_type: Option<&str>) -> Option<String> {
    let entries: Vec<(&str, &str)> = stdout
        .lines()
        .filter(|l| !l.trim_start().starts_with('#'))
        .filter_map(|l| {
            let mut fields = l.split_whitespace();
            let _host = fields.next()?;
            Some((fields.next()?, fields.next()?))
        })
        .collect();
    entries
        .iter()
        .find(|(t, _)| key_type.is_some_and(|k| t.eq_ignore_ascii_case(k)))
        .or_else(|| entries.first())
        .map(|(_, fp)| (*fp).to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// OpenSSH 9's output for a changed key, with the path left open.
    fn changed_output(host: &str, path: &str) -> String {
        format!(
            "@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@\r\n\
             @    WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED!     @\r\n\
             @@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@\r\n\
             IT IS POSSIBLE THAT SOMEONE IS DOING SOMETHING NASTY!\r\n\
             Someone could be eavesdropping on you right now (man-in-the-middle attack)!\r\n\
             It is also possible that a host key has just been changed.\r\n\
             The fingerprint for the ED25519 key sent by the remote host is\r\n\
             SHA256:+Dl4dHEvwEXHsofKooZVrUF/XBtu/ao5yPdDKercIYI.\r\n\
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

    /// The proof for issue #605: the one action a changed key leads to only
    /// takes the reported host out of the file ssh read. Nothing is added or
    /// accepted, other hosts keep their lines, and the host is unknown
    /// afterwards, so the next strict run still refuses it.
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
}
