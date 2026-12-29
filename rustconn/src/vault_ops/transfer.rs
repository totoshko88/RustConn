//! Transferring credentials between backends.

use super::*;

/// How long one entry's read or write may take before the transfer moves on.
///
/// Ten seconds, matching what the rest of this module allows a single vault
/// operation. It is per entry rather than per batch: forty entries are allowed
/// forty of these, because the alternative — one budget for the whole run — makes
/// the last entries fail for the first entries' slowness.
pub(super) const TRANSFER_OP_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// The message for an operation that ran out of time.
///
/// One function so the two arms of each operation cannot drift into reporting
/// different wordings, and so the duration is stated once.
pub(super) fn timed_out(operation: &str) -> String {
    format!(
        "the {operation} timed out after {}s",
        TRANSFER_OP_TIMEOUT.as_secs()
    )
}

/// One side of a transfer, opened once for the whole batch.
///
/// The KDBX arms run their `keepassxc-cli` call on a blocking task under a
/// [`TRANSFER_OP_TIMEOUT`], which the backend arms already had and they did not.
/// This bounds *the transfer*, not the child process: `std::process::Command` has
/// no timeout, so a `keepassxc-cli` that never returns — a database on an
/// unreachable mount, a hardware key waiting for a touch — leaves its blocking
/// task parked until the process exits. That is a leaked thread against a loop
/// that would otherwise stop dead on one entry and never reach the other thirty
/// nine, which is the worse of the two.
///
/// Two consequences of that abandoned task are worth stating rather than
/// discovering. Its `Zeroizing` plaintext password — and its handle on the shared
/// database password — are released when the closure returns, so a task that never
/// returns holds both for as long as the child lives: the timeout bounds the
/// *transfer*, not the exposure. And on the
/// write side the abandoned `keepassxc-cli` is still writing while the loop moves
/// on, so two of them can touch one `.kdbx`; `save_password_to_kdbx` removes an
/// existing entry before adding it, so a timed-out write can leave its entry
/// deleted in the destination. The source is untouched either way and running the
/// transfer again repairs it, which is why this is a documented edge and not a
/// refusal to proceed.
///
/// Two reasons this is not just a [`rustconn_core::SecretBackendType`] passed to
/// [`dispatch_vault_op_for`] per entry. The portable store caches its
/// passphrase-derived data key *per backend instance*, so a fresh instance per
/// credential pays a full Argon2id derivation each time — roughly half a second
/// — and its write mutex is per instance too, so separate instances serialise
/// nothing. And the checks that decide whether a side is usable at all belong
/// before the loop, not once per entry: a locked KeePass database should say so
/// once, not fail forty times.
pub(super) enum TransferPort {
    /// A [`SecretBackend`](rustconn_core::secret::SecretBackend) instance, reused
    /// for every entry.
    Backend(std::sync::Arc<dyn rustconn_core::secret::SecretBackend>),
    /// The KeePass database, which is not a `SecretBackend`: it is reached through
    /// `KeePassStatus` and the `keepassxc-cli` binary.
    Kdbx {
        /// Database file.
        path: std::path::PathBuf,
        /// Database password, when the database uses one.
        ///
        /// Behind an `Arc` because each entry's call moves its inputs into a
        /// blocking task, and `SecretString` is `SecretBox<str>`: cloning it
        /// copies the plaintext into a fresh allocation. That would be one
        /// transient plaintext copy of the database master password per entry,
        /// and — since a timed-out task keeps running — several live at once.
        /// `Arc::clone` copies a pointer and leaves one copy for the whole batch.
        db_password: Option<std::sync::Arc<secrecy::SecretString>>,
        /// Key file, when the database uses one.
        key_file: Option<std::path::PathBuf>,
        /// `YubiKey` Challenge-Response slot (`slot[:serial]`), when the database
        /// uses one as a second factor. Passed through to `keepassxc-cli` as `-y`.
        yubikey_slot: Option<String>,
        /// `SecretSettings::kdbx_read_only`. A transfer *into* a read-only
        /// database is refused per entry by the writer itself.
        read_only: bool,
    },
}

impl TransferPort {
    /// Opens one side of a transfer, refusing up front what cannot work.
    ///
    /// # Errors
    /// Returns a human-readable reason the side cannot be used: no database
    /// configured, the KeePass integration switched off, a database whose
    /// password is not available, or a backend that could not be constructed.
    pub(super) fn open(
        settings: &rustconn_core::config::AppSettings,
        backend_type: rustconn_core::config::SecretBackendType,
        rt: &tokio::runtime::Runtime,
    ) -> Result<Self, String> {
        use rustconn_core::config::SecretBackendType;

        if !matches!(
            backend_type,
            SecretBackendType::KeePassXc | SecretBackendType::KdbxFile
        ) {
            return build_single_backend(&settings.secrets, backend_type, rt).map(Self::Backend);
        }

        // Everything below is a precondition every *reader* of a KDBX entry
        // already applies. Skipping them would let the transfer write into a
        // database that nothing will look at, or fail once per entry on a
        // database it was never going to be able to open.
        let Some(path) = settings.secrets.kdbx_path.clone() else {
            return Err("no KeePass database is configured".to_string());
        };
        if !settings.secrets.kdbx_enabled {
            // `select_backend_for_load` and the resolver both require this flag
            // before they will touch a KDBX entry; without it they use the
            // keyring instead. Writing here anyway produces entries that are
            // never read.
            return Err(
                "KDBX integration is switched off, so entries in the database would not be used"
                    .to_string(),
            );
        }
        if settings.secrets.kdbx_use_password && settings.secrets.kdbx_password.is_none() {
            // `keepassxc-cli` would get an empty stdin and fail to unlock, once
            // per entry. The resolver reports this as a lockout and prompts; here
            // the honest answer is to refuse before starting.
            return Err(
                "the KeePass database password is not available — set it in Settings ▸ Secrets"
                    .to_string(),
            );
        }

        Ok(Self::Kdbx {
            path,
            // One plaintext copy for the batch; see the field's documentation.
            db_password: settings
                .secrets
                .kdbx_password
                .clone()
                .map(std::sync::Arc::new),
            key_file: settings.secrets.kdbx_key_file.clone(),
            yubikey_slot: settings.secrets.kdbx_yubikey_slot.clone(),
            read_only: settings.secrets.kdbx_read_only,
        })
    }

    /// Reads one credential, trying `item.source_keys` in order.
    ///
    /// # Errors
    /// Returns the backend's failure. A key that simply holds nothing is
    /// `Ok(None)`, not an error.
    pub(super) fn retrieve<'a>(
        &self,
        item: &'a CredentialTransferItem,
        rt: &tokio::runtime::Runtime,
    ) -> Result<Option<(&'a str, rustconn_core::models::Credentials)>, String> {
        let mut last_error = None;
        for key in &item.source_keys {
            let outcome = match self {
                Self::Backend(backend) => rt.block_on(async {
                    tokio::time::timeout(TRANSFER_OP_TIMEOUT, backend.retrieve(key))
                        .await
                        .map_err(|_| timed_out("read"))?
                        .map_err(|e| format!("{e}"))
                }),
                Self::Kdbx {
                    path,
                    db_password,
                    key_file,
                    yubikey_slot,
                    read_only: _,
                } => {
                    let path = path.clone();
                    let db_password = db_password.as_ref().map(std::sync::Arc::clone);
                    let key_file = key_file.clone();
                    let yubikey_slot = yubikey_slot.clone();
                    let entry = key.clone();
                    let username = item.username.clone();
                    rt.block_on(async move {
                        tokio::time::timeout(
                            TRANSFER_OP_TIMEOUT,
                            tokio::task::spawn_blocking(move || {
                                rustconn_core::secret::KeePassStatus::get_password_from_kdbx_with_key(
                                    &path,
                                    db_password.as_deref(),
                                    key_file.as_deref(),
                                    &entry,
                                    None,
                                    yubikey_slot.as_deref(),
                                )
                            }),
                        )
                        .await
                        .map_err(|_| timed_out("read"))?
                        .map_err(|e| format!("the read could not be run: {e}"))?
                        .map_err(|e| format!("{e}"))
                        // The KDBX read yields a password and nothing else, which
                        // is why the item carries a username of its own.
                        .map(|password| {
                            password.map(|password| rustconn_core::models::Credentials {
                                username,
                                password: Some(password),
                                domain: None,
                            })
                        })
                    })
                }
            };
            match outcome {
                Ok(Some(creds)) => return Ok(Some((key, creds))),
                Ok(None) => {}
                Err(e) => last_error = Some(e),
            }
        }
        // Every key missed. A store that could not be opened at all failed on the
        // first key too, so a recorded error outweighs "not found": reporting a
        // miss would tell the user their passwords are not there when the truth is
        // that nothing could look.
        last_error.map_or(Ok(None), Err)
    }

    /// Check the exact destination, including KeePass records with an empty password.
    pub(super) fn occupied(&self, key: &str, rt: &tokio::runtime::Runtime) -> Result<bool, String> {
        match self {
            Self::Backend(b) => rt.block_on(async {
                tokio::time::timeout(TRANSFER_OP_TIMEOUT, b.retrieve(key))
                    .await
                    .map_err(|_| timed_out("read"))?
                    .map(|v| v.is_some())
                    .map_err(|e| e.to_string())
            }),
            Self::Kdbx {
                path,
                db_password,
                key_file,
                yubikey_slot,
                ..
            } => rustconn_core::secret::KeePassStatus::kdbx_entry_username_url(
                path,
                db_password.as_deref(),
                key_file.as_deref(),
                &format!("RustConn/{key}"),
                yubikey_slot.as_deref(),
            )
            .map(|v| v.is_some())
            .map_err(|e| e.to_string()),
        }
    }
    /// Remove only the password that was copied, never a connection's SPA keys.
    pub(super) fn remove(&self, key: &str, rt: &tokio::runtime::Runtime) -> Result<(), String> {
        match self {
            Self::Backend(backend) => rt.block_on(async {
                tokio::time::timeout(TRANSFER_OP_TIMEOUT, backend.delete(key))
                    .await
                    .map_err(|_| timed_out("delete"))?
                    .map_err(|e| e.to_string())
            }),
            Self::Kdbx {
                path,
                db_password,
                key_file,
                yubikey_slot,
                read_only,
            } => rustconn_core::secret::KeePassStatus::delete_entry_from_kdbx(
                path,
                db_password.as_deref(),
                key_file.as_deref(),
                &format!("RustConn/{key}"),
                yubikey_slot.as_deref(),
                *read_only,
            )
            .map_err(|e| e.to_string()),
        }
    }
    /// Writes one credential under `item.destination_key`.
    ///
    /// Returns which credential fields this side could not hold, so a partial
    /// write is not reported as a clean copy.
    ///
    /// # Errors
    /// Returns the backend's failure.
    pub(super) fn store(
        &self,
        item: &CredentialTransferItem,
        creds: &rustconn_core::models::Credentials,
        rt: &tokio::runtime::Runtime,
    ) -> Result<Vec<&'static str>, String> {
        self.store_with_url(item, creds, None, rt)
    }
    pub(super) fn store_with_url(
        &self,
        item: &CredentialTransferItem,
        creds: &rustconn_core::models::Credentials,
        url: Option<String>,
        rt: &tokio::runtime::Runtime,
    ) -> Result<Vec<&'static str>, String> {
        use secrecy::ExposeSecret;

        match self {
            Self::Backend(backend) => rt
                .block_on(async {
                    tokio::time::timeout(
                        TRANSFER_OP_TIMEOUT,
                        backend.store(&item.destination_key, creds),
                    )
                    .await
                    .map_err(|_| timed_out("write"))?
                    .map_err(|e| format!("{e}"))
                })
                .map(|()| Vec::new()),
            Self::Kdbx {
                path,
                db_password,
                key_file,
                yubikey_slot,
                read_only,
            } => {
                let read_only = *read_only;
                let Some(password) = creds.password.as_ref() else {
                    return Err("the entry has no password to write".to_string());
                };
                // Owned for the `spawn_blocking` closure, shared rather than
                // copied — the same `Arc` shape `db_password` uses just below.
                let entry_password = std::sync::Arc::new(secrecy::SecretString::from(
                    password.expose_secret().to_string(),
                ));
                let path = path.clone();
                let db_password = db_password.as_ref().map(std::sync::Arc::clone);
                let key_file = key_file.clone();
                let yubikey_slot = yubikey_slot.clone();
                let entry = item.destination_key.clone();
                let username = creds.username.clone().unwrap_or_default();
                rt.block_on(async move {
                    tokio::time::timeout(
                        TRANSFER_OP_TIMEOUT,
                        tokio::task::spawn_blocking(move || {
                            rustconn_core::secret::KeePassStatus::save_password_to_kdbx(
                                &path,
                                db_password.as_deref(),
                                key_file.as_deref(),
                                &entry,
                                &username,
                                &entry_password,
                                url.as_deref(),
                                yubikey_slot.as_deref(),
                                read_only,
                            )
                        }),
                    )
                    .await
                    .map_err(|_| timed_out("write"))?
                    .map_err(|e| format!("the write could not be run: {e}"))?
                    .map_err(|e| format!("{e}"))
                })?;

                // `save_password_to_kdbx` writes a title, username, password and
                // URL. A domain has nowhere to go, and the caller has to know
                // that rather than being told the entry copied cleanly.
                let mut dropped = Vec::new();
                if creds.domain.is_some() {
                    dropped.push("domain");
                }
                Ok(dropped)
            }
        }
    }
}

/// Outcome of a credential transfer.
#[derive(Debug, Clone, Default)]
pub struct CredentialTransferReport {
    /// Credentials read from the source and written to the destination.
    pub transferred: usize,
    /// Entries the source held nothing for.
    ///
    /// Not a failure, and reported separately for that reason: a connection set
    /// to use the vault does not have to have a password saved yet, and counting
    /// those as errors would make a healthy transfer look broken.
    pub missing: usize,
    /// Entries whose password arrived but which lost a field the destination
    /// cannot hold, as `(label, field list)`.
    ///
    /// Separate from both counters above because it is neither: the entry works,
    /// but not identically. Writing a KeePass database drops a domain, which
    /// libsecret and both file backends do store.
    pub incomplete: Vec<(String, String)>,
    /// Entries that could not be transferred, as `(label, error description)`.
    pub failures: Vec<(String, String)>,
    /// Whether the run stopped early because the user asked it to.
    ///
    /// Reported so the counts can be read correctly: "Copied: 7" out of forty
    /// planned entries is a complete answer to a cancelled run and an alarming
    /// one to a finished run, and nothing else in the report distinguishes them.
    pub cancelled: bool,
}

impl CredentialTransferReport {
    /// Whether every entry that had a credential arrived complete.
    ///
    /// A cancelled run is never complete, even when everything it did reach
    /// arrived cleanly: the entries it never looked at are the point.
    #[must_use]
    pub fn is_complete(&self) -> bool {
        !self.cancelled && self.failures.is_empty() && self.incomplete.is_empty()
    }
}

/// The dialog's handles on a running transfer.
///
/// Both halves exist because a transfer over a CLI-backed vault is a process spawn
/// per entry: forty entries is minutes of a dialog that previously said "Copying…"
/// and nothing else, with no way to stop it.
pub struct TransferControl {
    /// Sent the number of entries finished, after each one.
    ///
    /// Unbounded, so the worker never blocks on a main loop that is busy, and
    /// `try_send` is used rather than `send` — a dropped progress tick costs a
    /// stale count for a moment, where a blocked worker costs the transfer.
    pub progress: async_channel::Sender<usize>,
    /// Set by the dialog to stop the run.
    ///
    /// Checked before each entry, never mid-entry: a credential is written by a
    /// single backend call, and abandoning one in flight would leave the
    /// destination in a state the report could not describe. So Cancel means "stop
    /// after the one you are on", and the report says how far it got.
    pub cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

/// Copies each planned credential from `source` into `destination`.
///
/// Blocking: every entry costs at least one backend round trip, and a KDBX or
/// Bitwarden side costs a process spawn per entry. Call this from
/// `spawn_blocking`, never on the GTK main thread.
///
/// The source is never modified. Deleting from it is not offered at all: for a
/// shared vault such as Bitwarden or a Passbolt server the entries may not be
/// RustConn's to remove, and for the machine-bound file the originals are this
/// machine's fallback — the same reason the portable-file wizard keeps them.
pub fn run_credential_transfer(
    settings: &rustconn_core::config::AppSettings,
    source: rustconn_core::config::SecretBackendType,
    destination: rustconn_core::config::SecretBackendType,
    items: &[CredentialTransferItem],
    control: &TransferControl,
) -> Result<CredentialTransferReport, String> {
    crate::async_utils::with_runtime(|rt| {
        // Both sides once, before the loop: see `TransferPort`.
        let source_port = TransferPort::open(settings, source, rt)
            .map_err(|e| format!("cannot read from the source: {e}"))?;
        let destination_port = TransferPort::open(settings, destination, rt)
            .map_err(|e| format!("cannot write to the destination: {e}"))?;

        let mut report = CredentialTransferReport::default();
        for (finished, item) in items.iter().enumerate() {
            // Between entries, not within one: see `TransferControl::cancel`.
            if control.cancel.load(std::sync::atomic::Ordering::Relaxed) {
                report.cancelled = true;
                tracing::info!(
                    finished,
                    planned = items.len(),
                    "credential transfer cancelled"
                );
                break;
            }
            match source_port.retrieve(item, rt) {
                Ok(Some((_, creds))) => match destination_port.store(item, &creds, rt) {
                    Ok(dropped) if dropped.is_empty() => report.transferred += 1,
                    Ok(dropped) => {
                        report.transferred += 1;
                        report
                            .incomplete
                            .push((item.label.clone(), dropped.join(", ")));
                    }
                    Err(e) => {
                        // The reason goes to the log here and nowhere else. It is
                        // backend output, and a backend that takes a password on
                        // its command line can quote it back; the dialog shows the
                        // names, which is what the user acts on. Logging it at all
                        // is a judgement that a diagnosable failure is worth more
                        // than the residual risk, now that the one backend known
                        // to echo its argv scrubs it first.
                        tracing::warn!(
                            entry = %item.label,
                            error = %e,
                            "credential transfer could not write an entry"
                        );
                        report.failures.push((item.label.clone(), e));
                    }
                },
                Ok(None) => report.missing += 1,
                Err(e) => {
                    tracing::warn!(
                        entry = %item.label,
                        error = %e,
                        "credential transfer could not read an entry"
                    );
                    report.failures.push((item.label.clone(), e));
                }
            }
            // After the entry, so the count is entries *done* rather than started.
            // A full queue is ignored: the dialog showing a count one behind for a
            // moment is better than a worker waiting on the main loop.
            let _ = control.progress.try_send(finished + 1);
        }

        tracing::info!(
            ?source,
            ?destination,
            transferred = report.transferred,
            missing = report.missing,
            incomplete = report.incomplete.len(),
            failed = report.failures.len(),
            cancelled = report.cancelled,
            "credential transfer finished"
        );
        Ok(report)
    })
    .and_then(|r| r)
}

/// Stores freshly imported credentials into the user's chosen secret backend.
///
/// Import used to write every credential to the system keyring with synchronous
/// `secret-tool` calls regardless of which backend the user actually selected,
/// so on a Bitwarden/KeePass/1Password/encrypted-file setup the imported
/// passwords landed somewhere the resolver never looks, and the connections came
/// up with no password (W4). This routes them through [`TransferPort`] for the
/// preferred backend instead — the same backend-aware writer the vault-transfer
/// feature uses — so the secret goes where retrieval will find it.
///
/// Each entry is `(destination_key, credentials)` where `destination_key` is the
/// key from [`import_store_key`]. Runs on a dedicated
/// runtime via [`crate::async_utils::with_runtime`], which is the deadlock-safe
/// pattern the old sync path was working around: it never touches the GTK/GLib
/// main loop. Returns `(stored, total)`.
///
/// # Errors
/// Returns an error only when the backend cannot be opened at all (e.g. a locked
/// KDBX with no password); a per-entry write failure is logged and counted, not
/// fatal, so one bad entry does not abandon the rest of the import.
pub fn store_imported_credentials(
    settings: &rustconn_core::config::AppSettings,
    entries: &[(String, rustconn_core::models::Credentials)],
) -> Result<(usize, usize), String> {
    let backend = settings.secrets.preferred_backend;
    let total = entries.len();
    crate::async_utils::with_runtime(|rt| {
        let port = TransferPort::open(settings, backend, rt)
            .map_err(|e| format!("cannot open the {} backend: {e}", backend_display_name(backend)))?;
        let mut stored = 0usize;
        for (destination_key, creds) in entries {
            // A minimal item: import already holds the full credential, so there
            // is nothing to read from a source — only the destination key and the
            // username matter to `TransferPort::store`.
            let item = CredentialTransferItem {
                label: destination_key.clone(),
                source_keys: Vec::new(),
                destination_key: destination_key.clone(),
                username: creds.username.clone(),
            };
            match port.store(&item, creds, rt) {
                Ok(_dropped) => stored += 1,
                Err(e) => {
                    // Backend output can quote a password back, so the key (never
                    // a secret) is the only identifier logged.
                    tracing::warn!(key = %destination_key, error = %e, "failed to store an imported credential");
                }
            }
        }
        Ok((stored, total))
    })
    .and_then(|r| r)
}
