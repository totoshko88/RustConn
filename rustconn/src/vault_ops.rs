//! Vault credential operations
//!
//! Functions for saving, loading, renaming, deleting, and copying credentials
//! in the configured secret backend (KeePass, libsecret, Bitwarden, 1Password,
//! Passbolt, Pass). Extracted from `state.rs` to reduce module complexity.

/// Returns the name to show a user for `backend`, translated.
///
/// One helper rather than `i18n(backend.display_name())` at each call site,
/// because the reason it is safe needs saying once: `po/update-pot.sh` extracts
/// translatable strings by matching `i18n("…")` on a *literal*, so this call
/// contributes nothing to the catalogue. It does not need to — the only two
/// backend names that are words rather than product names, "Encrypted file" and
/// "Portable encrypted file", are extracted from the literals in
/// `secrets_tab::backend_choices`, and gettext looks up whatever string it is
/// handed at runtime. A name added to `display_name()` and nowhere else would
/// appear untranslated; the test in `secrets_tab` is what keeps the two in step.
pub fn backend_display_name(backend: rustconn_core::config::SecretBackendType) -> String {
    crate::i18n::i18n(backend.display_name())
}

/// Reports that the portable credential file could not be written because it is
/// locked, or because the passphrase in force does not open it.
///
/// `wrong_passphrase` picks between the two: they need different next steps, and
/// telling someone to "enter the passphrase" when they already have one entered
/// and wrong is the kind of advice that gets a bug report.
///
/// The suggested action opens Settings ▸ Secrets rather than the unlock dialog
/// directly. The unlock dialog hands its result to `AppState::unlock_portable_store`,
/// and this function is reached from `spawn_blocking_with_callback` on paths that
/// hold no state handle — routing through Settings keeps one place responsible
/// for recording a verified passphrase instead of adding a second.
fn show_portable_locked_error(wrong_passphrase: bool) {
    use gtk4::prelude::*;
    use libadwaita as adw;
    use libadwaita::prelude::*;

    gtk4::glib::idle_add_local_once(move || {
        let Some(window) = gtk4::gio::Application::default()
            .and_then(|app| app.downcast_ref::<gtk4::Application>().cloned())
            .and_then(|app| app.active_window())
        else {
            tracing::warn!("Could not show portable store lock dialog: no active window");
            return;
        };

        let (heading, body) = if wrong_passphrase {
            (
                crate::i18n::i18n("Passphrase Does Not Open the Portable File"),
                crate::i18n::i18n(
                    "The password was not saved. The passphrase in use does not decrypt the portable credential file. Open Settings, then Secrets, and enter the passphrase the file was created with.",
                ),
            )
        } else {
            (
                crate::i18n::i18n("Portable File Is Locked"),
                crate::i18n::i18n(
                    "The password was not saved because the portable credential file has not been unlocked in this session. Open Settings, then Secrets, and enter its passphrase.",
                ),
            )
        };

        let dialog = adw::AlertDialog::new(Some(&heading), Some(&body));
        dialog.add_response("close", &crate::i18n::i18n("Close"));
        dialog.add_response("settings", &crate::i18n::i18n("Open Settings"));
        dialog.set_response_appearance("settings", adw::ResponseAppearance::Suggested);
        dialog.set_default_response(Some("settings"));
        dialog.set_close_response("close");

        let window_for_action = window.clone();
        dialog.connect_response(None, move |_, response| {
            if response == "settings" {
                let _ = gtk4::prelude::WidgetExt::activate_action(
                    &window_for_action,
                    "win.settings",
                    None,
                );
            }
        });

        dialog.present(Some(&window));
    });
}

/// Confirms that a credential went to `destination` after the user chose it there.
///
/// This is a result notification for an action the user just approved, so it is a
/// toast rather than a dialog, and `Info` rather than `Warning` — nothing is
/// degraded or unexpected at this point.
///
/// It replaces a toast that fired after a *silent* relocation and read
/// "Saved to the encrypted file store because the system keyring was
/// unavailable." Two things were wrong with it. It said "system keyring"
/// whatever the failing backend was, so a locked Bitwarden produced a sentence
/// about a keyring the user had not selected; and it reported a decision the
/// user was never asked about, at which point the password was in a store the
/// connect path does not read — `resolve_credentials_blocking` queries the
/// selected backend alone. Naming the destination is now the *smaller* half of
/// the fix; the larger half is that there is a choice to name.
fn show_saved_to_fallback_toast(destination: rustconn_core::config::SecretBackendType) {
    use gtk4::prelude::*;

    gtk4::glib::idle_add_local_once(move || {
        let Some(window) = gtk4::gio::Application::default()
            .and_then(|app| app.downcast_ref::<gtk4::Application>().cloned())
            .and_then(|app| app.active_window())
        else {
            tracing::warn!("Could not show vault fallback toast: no active window");
            return;
        };

        let message = crate::i18n::i18n_f(
            "Password saved to {}.",
            &[&backend_display_name(destination)],
        );
        crate::toast::show_toast_on_window(&window, &message, crate::toast::ToastType::Info);
    });
}

/// Whether the encrypted file takes part as the fallback store.
///
/// One predicate for both directions, and that is the point rather than a
/// convenience: the destination a refused write is *offered* has to be a store the
/// connect path will actually *look in*, and the two answering differently is the
/// exact shape of the bug this release is about. So the offer in
/// [`show_vault_store_failed_dialog`] and the read in
/// [`retrieve_from_encrypted_file_fallback`] are governed from here.
///
/// Two conditions. The user has to have left **Also read from the encrypted
/// file** on, or a credential written there would not be found again; and the
/// encrypted file must not already *be* the selected backend, which on the write
/// side would offer to retry the failure and on the read side would query one
/// store twice.
///
/// Both conditions are the same test `SecretManager::build_from_settings` applies
/// before appending `EncryptedFileBackend` to its chain, which is deliberate: the
/// paths that go through the manager and the paths that go through
/// [`dispatch_vault_op_for`] have to reach the same store or the setting means two
/// things depending on the password source.
pub fn encrypted_file_fallback_enabled(
    secret_settings: &rustconn_core::config::SecretSettings,
) -> bool {
    secret_settings.enable_fallback
        && !matches!(
            secret_settings.preferred_backend,
            rustconn_core::config::SecretBackendType::EncryptedFile
        )
}

/// Reads a credential out of the encrypted file after the selected backend missed.
///
/// The read half of what the **Also read from the encrypted file** switch
/// promises, and what makes the "Save to This Computer" destination in
/// [`show_vault_store_failed_dialog`] reachable at all: that write goes to the
/// encrypted file under the *selected backend's* lookup key, so the read has to
/// use the same keys. They are passed in rather than derived here for that
/// reason — a key computed independently is a key that can disagree, and a
/// password saved to a store nothing queries is what the dialog was added to stop
/// happening silently.
///
/// Call this after a miss and never after an error. A backend that could not be
/// read has not said the password is absent, so answering it with a password from
/// somewhere else is the defect fixed on the KeePass resolve path in this same
/// release. An empty password is not a hit, matching the selected-backend loop:
/// older releases left such entries behind and accepting one ends the search
/// before the key holding the secret is tried.
///
/// A failure to read the fallback is logged and treated as a miss. The caller is
/// already on its way to a password prompt, and a broken store the user did not
/// choose must not turn that into an error dialog about it.
pub fn retrieve_from_encrypted_file_fallback(
    secret_settings: &rustconn_core::config::SecretSettings,
    lookup_keys: &[String],
) -> Option<rustconn_core::models::Credentials> {
    use secrecy::ExposeSecret;

    if !encrypted_file_fallback_enabled(secret_settings) {
        return None;
    }

    for lookup_key in lookup_keys {
        match dispatch_vault_op_for(
            secret_settings,
            rustconn_core::config::SecretBackendType::EncryptedFile,
            lookup_key,
            VaultOp::Retrieve,
        ) {
            Ok(Some(creds))
                if creds
                    .password
                    .as_ref()
                    .is_some_and(|password| !password.expose_secret().is_empty()) =>
            {
                tracing::warn!(
                    %lookup_key,
                    preferred = ?secret_settings.preferred_backend,
                    "credential read from the encrypted-file fallback, not the selected backend"
                );
                return Some(creds);
            }
            Ok(_) => {}
            Err(e) => {
                tracing::warn!(
                    %lookup_key,
                    error = %e,
                    "encrypted-file fallback could not be read; treating it as a miss"
                );
            }
        }
    }

    None
}

/// Asks where a credential should go after the chosen backend refused it.
///
/// The chosen backend is named, and so is the reason it gave. `on_fallback`, when
/// present, writes the credential to the encrypted file on this computer; it is
/// `None` when [`encrypted_file_fallback_enabled`] says that is not on offer, and
/// then the dialog is a plain report with no destination to choose.
///
/// This is a dialog and not a toast because the project's HIG notes put a failed
/// save — where an unfinished user action is at stake — in the dialog column, and
/// because the thing being decided is *where a password lives*. It replaces a
/// silent relocation: the write used to walk the backend chain on any primary
/// error and report the result in a toast, which meant a locked vault quietly
/// moved the password into a store the connect path never queries. The password
/// was then simultaneously saved and, from the connection's point of view,
/// missing — the reported symptom being "Vault entry not found. You will be
/// prompted for a password" for a password that was on disk the whole time.
///
/// The credential is captured in `on_fallback` and therefore stays in memory for
/// as long as the dialog is open. That is deliberate and it is the narrow cost of
/// asking: the alternative is to decide for the user, which is what this replaces.
fn show_vault_store_failed_dialog(
    backend: rustconn_core::config::SecretBackendType,
    err: &rustconn_core::error::SecretError,
    on_fallback: Option<Box<dyn FnOnce()>>,
) {
    use gtk4::prelude::*;
    use libadwaita as adw;
    use libadwaita::prelude::*;

    // A locked portable store needs its own advice — "pick another backend" is
    // the wrong next step when the store is fine and merely closed.
    if matches!(
        err,
        rustconn_core::error::SecretError::PassphraseRequired
            | rustconn_core::error::SecretError::IncorrectPassphrase
    ) {
        show_portable_locked_error(matches!(
            err,
            rustconn_core::error::SecretError::IncorrectPassphrase
        ));
        return;
    }

    // The SecretError Display string carries operation context and backend
    // diagnostics only — never a secret value — so it is safe to show verbatim.
    let cause = err.to_string();
    let backend_name = backend_display_name(backend);

    gtk4::glib::idle_add_local_once(move || {
        let Some(window) = gtk4::gio::Application::default()
            .and_then(|app| app.downcast_ref::<gtk4::Application>().cloned())
            .and_then(|app| app.active_window())
        else {
            tracing::warn!("Could not show vault store failure dialog: no active window");
            return;
        };

        let heading = crate::i18n::i18n_f("{} did not accept this password", &[&backend_name]);

        // What to do next depends on which backend refused. The keyring cases
        // keep the advice the old `show_vault_save_error` carried, including the
        // snap interface hint (#249) — that text was right, it was just applied
        // to every backend, so a locked Bitwarden was answered with instructions
        // about a keyring the user had not selected.
        let recovery = match backend {
            rustconn_core::config::SecretBackendType::LibSecret
            | rustconn_core::config::SecretBackendType::MacOsKeychain => {
                if rustconn_core::snap::is_snap() {
                    crate::i18n::i18n(
                        "The system keyring is not accessible. Run: sudo snap connect rustconn:password-manager-service — or open Settings, then Secrets, and choose another backend.",
                    )
                } else {
                    crate::i18n::i18n(
                        "No system keyring is responding. Open Settings, then Secrets, and choose another backend such as Encrypted file or KeePassXC.",
                    )
                }
            }
            _ => crate::i18n::i18n_f(
                "Fix {} and save again, or choose a different backend in Settings, then Secrets.",
                &[&backend_name],
            ),
        };

        let body = if on_fallback.is_some() {
            let offer = crate::i18n::i18n(
                "You can also save it to this computer's encrypted file instead — it will still be found when you connect.",
            );
            crate::i18n::i18n_f(
                "{}\n\nThe password has not been saved. {}\n\n{}",
                &[&cause, &recovery, &offer],
            )
        } else {
            crate::i18n::i18n_f(
                "{}\n\nThe password has not been saved. {}",
                &[&cause, &recovery],
            )
        };

        let dialog = adw::AlertDialog::new(Some(&heading), Some(&body));
        dialog.add_response("close", &crate::i18n::i18n("Cancel"));
        dialog.add_response("settings", &crate::i18n::i18n("Open Settings"));
        if on_fallback.is_some() {
            dialog.add_response("fallback", &crate::i18n::i18n("Save to This Computer"));
        }
        // Unconditional, and deliberately the *only* suggested response: saving
        // somewhere the user did not originally choose is a real decision, so it
        // is offered without being pushed. The safe next step is to go and fix
        // the backend they did choose, whether or not there is another
        // destination on the dialog.
        dialog.set_response_appearance("settings", adw::ResponseAppearance::Suggested);
        dialog.set_default_response(Some("settings"));
        dialog.set_close_response("close");

        let window_for_action = window.clone();
        // `connect_response` wants an `Fn`, and running the action consumes it, so
        // the `FnOnce` lives in a `Cell` and is taken out on use. `Cell` rather
        // than `RefCell` because `Cell::take` is exactly this operation and cannot
        // panic; a second response cannot fire for one dialog, but neither type
        // system nor reviewer should have to take that on trust.
        let on_fallback = std::cell::Cell::new(on_fallback);
        dialog.connect_response(None, move |_, response| match response {
            "settings" => {
                let _ = gtk4::prelude::WidgetExt::activate_action(
                    &window_for_action,
                    "win.settings",
                    None,
                );
            }
            "fallback" => {
                if let Some(action) = on_fallback.take() {
                    action();
                }
            }
            _ => {}
        });

        dialog.present(Some(&window));
    });
}

/// How long one vault operation may take before the GUI stops waiting for it.
///
/// Two budgets, because the backends are two different kinds of thing and until
/// now the smaller number was applied to both. A keyring, a KDBX database and the
/// two file stores answer locally — a D-Bus round trip, a read, an Argon2id
/// derivation — so ten seconds there already means something is wrong. A
/// CLI-backed backend is child processes and network: one Bitwarden store is
/// `bw list folders`, then `bw list items`, then `bw create item` or
/// `bw edit item`, and each of those is a fresh `node` plus a round trip to the
/// vault server.
///
/// Measured on the reporter's machine in issue
/// [#312](https://github.com/totoshko88/RustConn/issues/312) against
/// `bitwarden.eu`: 2.9 s for the folder list, 5.0 s for the item search, and
/// `create item` still in flight when the ten-second budget expired at 10.008 s.
/// The consequence was worse than a save that failed, because dropping that future
/// does not stop the child — `tokio::process` does not kill on drop — so `bw` ran
/// to completion, the item landed in the vault, and RustConn told the user the
/// write had been refused and offered to put the password somewhere else.
///
/// Forty-five seconds is about three times that measured worst case. It is not the
/// only thing bounding a hung CLI: every `bw` invocation carries its own 30 s
/// ceiling inside `rustconn-core`. And none of these calls run on the GTK thread —
/// [`store_primary_blocking`] is reached through `spawn_blocking_with_callback`,
/// and the connect-path resolution runs off the main loop — so a long wait here
/// costs a slow save, not a frozen window.
///
/// The credential-transfer loop keeps its own, deliberately smaller
/// [`TRANSFER_OP_TIMEOUT`]: that budget is per entry across a batch of forty, and
/// changing it is a different trade-off from the one made here.
const fn vault_op_timeout(
    backend: rustconn_core::config::SecretBackendType,
) -> std::time::Duration {
    use rustconn_core::config::SecretBackendType;

    match backend {
        // Shells out to a CLI that talks to a remote vault.
        SecretBackendType::Bitwarden
        | SecretBackendType::OnePassword
        | SecretBackendType::Passbolt
        | SecretBackendType::Pass
        | SecretBackendType::ProtonPass => rustconn_core::secret::CLI_VAULT_OP_TIMEOUT,
        // Answers from this machine.
        SecretBackendType::LibSecret
        | SecretBackendType::MacOsKeychain
        | SecretBackendType::KeePassXc
        | SecretBackendType::KdbxFile
        | SecretBackendType::EncryptedFile
        | SecretBackendType::PortableEncryptedFile => std::time::Duration::from_secs(10),
    }
}

/// The message for a vault operation that ran out of its budget.
///
/// One function so the wording and the number cannot drift apart, and so the
/// number shown is the one that was actually applied — the previous messages said
/// "after 10s" as a literal, which would have started lying the moment
/// [`vault_op_timeout`] returned anything else.
fn vault_op_timed_out(operation: &str, budget: std::time::Duration) -> String {
    format!("Vault {operation} timed out after {}s", budget.as_secs())
}

/// The fixed `transport` label a vault op's perf line carries for `backend`.
///
/// A `&'static str` per backend so a [`rustconn_core::tracing::perf::PerfSpan`]
/// over a vault operation names which store it hit without ever putting a
/// backend's own `Debug` (which could grow fields) into the log. One mapping so
/// the labels stay stable across the baseline and post-change tables.
const fn perf_transport_label(backend: rustconn_core::config::SecretBackendType) -> &'static str {
    use rustconn_core::config::SecretBackendType;

    match backend {
        SecretBackendType::Bitwarden => "bitwarden",
        SecretBackendType::OnePassword => "1password",
        SecretBackendType::Passbolt => "passbolt",
        SecretBackendType::Pass => "pass",
        SecretBackendType::ProtonPass => "proton-pass",
        SecretBackendType::LibSecret => "libsecret",
        SecretBackendType::MacOsKeychain => "macos-keychain",
        SecretBackendType::KeePassXc => "keepassxc",
        SecretBackendType::KdbxFile => "kdbx-file",
        SecretBackendType::EncryptedFile => "encrypted-file",
        SecretBackendType::PortableEncryptedFile => "portable-encrypted-file",
    }
}

/// Stores credentials in the selected backend, and only in the selected backend.
///
/// `allow_fallback` is passed as `false` to [`SecretManager::store_reported`], so
/// the primary backend's own error comes back unchanged and nothing else in the
/// chain is written to. That is the point: this used to pass
/// `secret_settings.enable_fallback`, which is `true` by default, so any primary
/// failure — a locked vault, an unresponsive keyring — walked the chain and put
/// the password in the encrypted file instead. Nobody was asked, and the connect
/// path does not read that store when another backend is selected, so the
/// password was saved and missing at the same time.
///
/// Where a refused write goes now is the user's call:
/// [`show_vault_store_failed_dialog`] asks, and the encrypted-file destination is
/// reached through [`dispatch_vault_op_for`] naming it explicitly.
///
/// The read side is unchanged and still walks the chain — a password saved before
/// the user switched backend has to keep resolving. `enable_fallback` now governs
/// only that.
///
/// # Errors
///
/// Returns the backend's own [`SecretError`] if the store exceeds
/// [`vault_op_timeout`] for the selected backend, or the backend rejects the
/// write. The typed error is preserved rather than flattened to a string because
/// the caller has to tell a locked portable store apart from an unresponsive
/// keyring — the two need different advice, and a formatted string cannot be
/// matched on.
///
/// [`SecretManager`]: rustconn_core::secret::SecretManager
/// [`SecretManager::store_reported`]: rustconn_core::secret::SecretManager::store_reported
/// [`SecretError`]: rustconn_core::error::SecretError
fn store_primary_blocking(
    secret_settings: &rustconn_core::config::SecretSettings,
    lookup_key: &str,
    creds: &rustconn_core::models::Credentials,
) -> Result<(), rustconn_core::error::SecretError> {
    use rustconn_core::error::SecretError;

    let manager = rustconn_core::secret::SecretManager::build_from_settings(secret_settings);
    // The budget follows the backend the manager will actually write to: a hung
    // keyring must not block the callback for as long as a Bitwarden round trip
    // legitimately needs.
    let budget = vault_op_timeout(secret_settings.preferred_backend);

    crate::async_utils::with_runtime(|rt| {
        rt.block_on(async {
            tokio::time::timeout(budget, manager.store_reported(lookup_key, creds, false))
                .await
                .map_err(|_| SecretError::StoreFailed(vault_op_timed_out("store", budget)))?
        })
    })
    .map_err(SecretError::StoreFailed)
    .and_then(|r| r)
    .map(|_| ())
}

/// Writes a credential to the machine-bound encrypted file, naming it explicitly.
///
/// The destination is passed to [`dispatch_vault_op_for`] rather than reached by
/// falling off the end of the backend chain, so this can only ever write where
/// the caller said. Used by the "Save to This Computer" response of
/// [`show_vault_store_failed_dialog`].
///
/// # Errors
///
/// Returns a human-readable error when the encrypted file rejects the write.
fn store_in_encrypted_file_blocking(
    secret_settings: &rustconn_core::config::SecretSettings,
    lookup_key: &str,
    creds: &rustconn_core::models::Credentials,
) -> Result<(), String> {
    dispatch_vault_op_for(
        secret_settings,
        rustconn_core::config::SecretBackendType::EncryptedFile,
        lookup_key,
        VaultOp::Store(creds),
    )
    .map(|_| ())
}

/// `settings` narrowed to one backend profile: `.secrets` becomes the
/// profile's own settings. The default backend (`None`), or a profile not
/// configured on this computer, borrows `settings` as it is: such a
/// connection or group always works on the global backend, for a read, a
/// write and a delete alike, so what it saved is what it loads.
///
/// Every function here that reads or writes one connection's or group's
/// credential starts with this, so the rest of its body, which reads the
/// backend and its options from `settings.secrets`, goes to the right
/// backend unchanged. Calling it on already narrowed settings is a no-op: a
/// profile's settings list no profiles of their own.
#[must_use]
pub fn settings_for_profile(
    settings: &rustconn_core::config::AppSettings,
    profile: Option<uuid::Uuid>,
) -> std::borrow::Cow<'_, rustconn_core::config::AppSettings> {
    let Some(found) = profile.and_then(|id| {
        settings
            .secrets
            .backend_profiles
            .iter()
            .find(|p| p.id == id)
    }) else {
        if let Some(id) = profile {
            // A profile removed, or chosen on another computer: the global
            // backend stands in for it everywhere.
            tracing::warn!(profile = %id, "Backend profile not configured here; using the default backend");
        }
        return std::borrow::Cow::Borrowed(settings);
    };
    let mut narrowed = settings.clone();
    narrowed.secrets = found.settings.clone();
    std::borrow::Cow::Owned(narrowed)
}

fn same_file(a: &std::path::Path, b: &std::path::Path) -> Option<bool> {
    use std::os::unix::fs::MetadataExt;
    if a == b {
        return Some(true);
    }
    let (a, b) = (a.metadata().ok()?, b.metadata().ok()?);
    Some(a.dev() == b.dev() && a.ino() == b.ino())
}
/// Whether two store addresses with the same lookup key identify one record.
/// `None` means the backend does not expose enough identity to decide safely.
fn same_profile_store(
    from: &rustconn_core::config::SecretSettings,
    to: &rustconn_core::config::SecretSettings,
) -> Option<bool> {
    use rustconn_core::config::SecretBackendType as B;
    match (select_backend_for_load(from), select_backend_for_load(to)) {
        (B::KdbxFile | B::KeePassXc, B::KdbxFile | B::KeePassXc) => {
            same_file(from.kdbx_path.as_deref()?, to.kdbx_path.as_deref()?)
        }
        (B::PortableEncryptedFile, B::PortableEncryptedFile) => same_file(
            &rustconn_core::secret::resolve_portable_store_path(from.portable_file_path.as_deref()),
            &rustconn_core::secret::resolve_portable_store_path(to.portable_file_path.as_deref()),
        ),
        (B::LibSecret | B::MacOsKeychain, B::LibSecret | B::MacOsKeychain)
        | (B::EncryptedFile, B::EncryptedFile) => Some(true),
        (a, b) if a != b => Some(false),
        _ if from.keyring_scope == to.keyring_scope => Some(true),
        _ => None,
    }
}

/// Never remove an unconfirmed or shared source, even after a successful write.
fn finish_profile_copy(
    complete: bool,
    exclusive: bool,
    remove: impl FnOnce() -> Result<(), String>,
    warning: String,
) -> Option<String> {
    (!(complete && exclusive && remove().is_ok())).then_some(warning)
}
fn profile_label(
    settings: &rustconn_core::config::SecretSettings,
    id: Option<uuid::Uuid>,
) -> String {
    settings
        .backend_profiles
        .iter()
        .find(|p| Some(p.id) == id)
        .map_or_else(
            || crate::dialogs::backend_profiles::default_backend_label(settings),
            |p| p.name.clone(),
        )
}

/// A successful write whose old key still exists. Cleanup runs only after the
/// new binding is committed, against the then-current owners.
pub struct PasswordCopy {
    from: TransferPort,
    key: String,
    source: rustconn_core::config::SecretSettings,
    complete: bool,
    warning: String,
}
impl PasswordCopy {
    fn is_exclusive(
        &self,
        settings: &rustconn_core::config::AppSettings,
        live: &[GroupMoveAddress],
    ) -> bool {
        key_is_exclusive(settings, &self.source, &self.key, live)
    }
    pub fn exclusive_after_edit(&self, state: &crate::state::AppState) -> bool {
        let groups = state.list_groups_owned();
        let live = password_addresses(
            state.settings(),
            &groups,
            state.list_connections().into_iter(),
        );
        self.is_exclusive(state.settings(), &live)
    }
    pub fn retained_message(&self) -> &str {
        &self.warning
    }
    pub fn finish(self, exclusive: bool) -> Option<String> {
        let warning = self.warning.clone();
        crate::async_utils::with_runtime(|rt| self.finish_with_runtime(exclusive, rt))
            .unwrap_or(Some(warning))
    }
    fn finish_with_runtime(self, exclusive: bool, rt: &tokio::runtime::Runtime) -> Option<String> {
        finish_profile_copy(
            self.complete,
            exclusive,
            || self.from.remove(&self.key, rt),
            self.warning,
        )
    }
}
/// Whether no address in `live` can hold `key` in the store `source`, so
/// removing it there takes no other owner's password.
fn key_is_exclusive(
    settings: &rustconn_core::config::AppSettings,
    source: &rustconn_core::config::SecretSettings,
    key: &str,
    live: &[GroupMoveAddress],
) -> bool {
    !live.iter().any(|addr| {
        (addr.keys.is_empty() || addr.keys.iter().any(|k| k == key))
            && same_profile_store(source, &addr.settings(settings).secrets) != Some(false)
    })
}
/// The password addresses of the connections in `live` other than `own`, and
/// of every group, for [`key_is_exclusive`].
fn other_password_addresses(
    settings: &rustconn_core::config::AppSettings,
    groups: &[rustconn_core::ConnectionGroup],
    live: &[rustconn_core::Connection],
    own: uuid::Uuid,
) -> Vec<GroupMoveAddress> {
    password_addresses(settings, groups, live.iter().filter(|c| c.id != own))
}
fn password_addresses<'a>(
    settings: &rustconn_core::config::AppSettings,
    groups: &'a [rustconn_core::ConnectionGroup],
    connections: impl Iterator<Item = &'a rustconn_core::Connection>,
) -> Vec<GroupMoveAddress> {
    use rustconn_core::models::PasswordSource;
    connections
        .filter(|c| c.password_source == PasswordSource::Vault)
        .map(PasswordOwner::Connection)
        .chain(
            groups
                .iter()
                .filter(|g| g.password_source == Some(PasswordSource::Vault))
                .map(PasswordOwner::Group),
        )
        .map(|owner| {
            let mut addr = owner.address(settings, groups);
            // A chosen entry can name the old key by an opaque backend ID.
            // In that store we cannot disprove ownership by comparing names.
            if matches!(owner, PasswordOwner::Connection(c) if c.chosen_vault_entry().is_some()) {
                addr.keys.clear();
            }
            addr
        })
        .collect()
}
// A backend has no conditional insert. Serialize our own preflights and writes
// so two concurrent pastes cannot both observe an empty destination.
static COPY_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Copy before publishing an edited or pasted connection. An occupied
/// destination is an error even when the old key has no saved password.
pub fn copy_connection_password(
    settings: &rustconn_core::config::AppSettings,
    old_groups: &[rustconn_core::ConnectionGroup],
    new_groups: &[rustconn_core::ConnectionGroup],
    old: &rustconn_core::Connection,
    new: &rustconn_core::Connection,
    password: Option<&secrecy::SecretString>,
) -> Result<Option<PasswordCopy>, String> {
    let _guard = COPY_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let source = PasswordOwner::Connection(old).address(settings, old_groups);
    let dest = PasswordOwner::Connection(new).address(settings, new_groups);
    let copy = GroupCopy {
        item: CredentialTransferItem {
            label: PasswordOwner::Connection(new).label(new_groups),
            source_keys: source.keys.clone(),
            destination_key: dest.keys[0].clone(),
            username: new.username.clone(),
        },
        source,
        dest,
    };
    crate::async_utils::with_runtime(|rt| {
        let failure = |_| {
            crate::i18n::i18n("Failed to save secret to vault. Check secret backend in Settings.")
        };
        match copy
            .prepare(
                settings,
                password,
                old.password_source == rustconn_core::models::PasswordSource::Vault,
                rt,
            )
            .map_err(failure)?
        {
            CopyCheck::Skip => Ok(None),
            CopyCheck::Occupied => Err(crate::i18n::i18n(
                "These entries would end up in the same place in the destination, so one would overwrite the other. Rename one of them, or choose a destination that keeps groups apart.",
            )),
            CopyCheck::Ready(ready) => {
                let ReadyCopy { source, to, creds } = *ready;
                let url = format!(
                    "{}://{}",
                    new.protocol_config.protocol_type().as_str().to_lowercase(),
                    new.host
                );
                let dropped = to
                    .store_with_url(&copy.item, &creds, Some(url), rt)
                    .map_err(failure)?;
                crate::vault_miss_cache::forget(new.id);
                Ok(source.map(|(from, key)| PasswordCopy {
                    from,
                    complete: dropped.is_empty()
                        && (key != copy.item.destination_key
                            || copy.source.same_store(&copy.dest, settings) == Some(false)),
                    key: key.to_owned(),
                    source: copy.source.settings(settings).secrets.clone(),
                    warning: copy.warning(settings),
                }))
            }
        }
    })?
}
/// The `.kdbx` file a connection's Vault entry lives in (issue #411): the
/// connection's own override, else the nearest group's, else the global
/// database from Settings → Secrets.
///
/// Every KDBX read and write for one connection goes through this, so a
/// password is written to the same file a connect reads it from.
#[must_use]
pub fn kdbx_path_for_connection(
    settings: &rustconn_core::config::AppSettings,
    conn: &rustconn_core::models::Connection,
    groups: &[rustconn_core::models::ConnectionGroup],
) -> Option<std::path::PathBuf> {
    let local = rustconn_core::secret::resolve_kdbx_path_override(conn, groups);
    settings
        .secrets
        .database_for(
            rustconn_core::secret::resolve_secret_backend(conn, groups),
            local.as_deref(),
        )
        .map(std::path::Path::to_owned)
}

/// The `.kdbx` file a group's own Vault credential lives in (issue #411): the
/// group's override, else the nearest ancestor's, else the global database.
#[must_use]
pub fn kdbx_path_for_group(
    settings: &rustconn_core::config::AppSettings,
    group_id: uuid::Uuid,
    groups: &[rustconn_core::models::ConnectionGroup],
) -> Option<std::path::PathBuf> {
    let local = rustconn_core::secret::resolve_group_kdbx_path_override(Some(group_id), groups);
    settings
        .secrets
        .database_for(
            rustconn_core::secret::resolve_group_secret_backend(Some(group_id), groups),
            local.as_deref(),
        )
        .map(std::path::Path::to_owned)
}

/// Saves a connection password to the configured vault backend.
///
/// Dispatches to KeePass (hierarchical) or generic backend (flat key)
/// based on the current settings. Password is taken as `&SecretString`
/// so plaintext copies do not leak via call-site `String`s — see
/// `secrets-guide.md`.
#[expect(
    clippy::too_many_arguments,
    reason = "function parameters mirror upstream API or struct fields 1:1; bundling into a struct only restates the field list"
)]
pub fn save_password_to_vault(
    settings: &rustconn_core::config::AppSettings,
    groups: &[rustconn_core::models::ConnectionGroup],
    conn: Option<&rustconn_core::models::Connection>,
    conn_name: &str,
    conn_host: &str,
    protocol: rustconn_core::models::ProtocolType,
    username: &str,
    password: &secrecy::SecretString,
    conn_id: uuid::Uuid,
) {
    save_password_then(
        settings,
        groups,
        conn,
        conn_name,
        conn_host,
        protocol,
        username,
        password,
        conn_id,
        || {},
    );
}
#[expect(
    clippy::too_many_arguments,
    reason = "shared password save path plus success-only cleanup"
)]
fn save_password_then(
    settings: &rustconn_core::config::AppSettings,
    groups: &[rustconn_core::models::ConnectionGroup],
    conn: Option<&rustconn_core::models::Connection>,
    conn_name: &str,
    conn_host: &str,
    protocol: rustconn_core::models::ProtocolType,
    username: &str,
    password: &secrecy::SecretString,
    conn_id: uuid::Uuid,
    after_primary_write: impl FnOnce() + Send + 'static,
) {
    use secrecy::ExposeSecret;
    // A connection reading an entry the user chose never writes: that entry is
    // the user's, and RustConn's own would never be read.
    if conn.is_some_and(|c| c.chosen_vault_entry().is_some()) {
        tracing::debug!("Not saving: the connection reads a vault entry the user chose");
        return;
    }
    let settings = &*settings_for_profile(
        settings,
        conn.and_then(|c| rustconn_core::secret::resolve_secret_backend(c, groups)),
    );
    let protocol_str = protocol.as_str().to_lowercase();

    // A password is about to exist where the connect path may have recorded that
    // none did, so drop that record before the write is even attempted (#307).
    // Here rather than at the seven call sites: this function is the choke point,
    // so a new caller cannot forget it. In the prologue rather than after the
    // store because the write happens on a worker whose completion this function
    // does not observe, and because a forget that turns out to have been
    // unnecessary costs one vault lookup.
    crate::vault_miss_cache::forget(conn_id);

    if settings.secrets.kdbx_enabled
        && matches!(
            settings.secrets.preferred_backend,
            rustconn_core::config::SecretBackendType::KeePassXc
                | rustconn_core::config::SecretBackendType::KdbxFile
        )
    {
        // KeePass backend — use hierarchical path, in the database the
        // connection resolves to (its own, a group's, or the global one).
        let kdbx_path = match conn {
            Some(c) => kdbx_path_for_connection(settings, c, groups),
            None => settings.secrets.kdbx_path.clone(),
        };
        if let Some(kdbx_path) = kdbx_path {
            // Which of the two KDBX rows the user picked, so a failure can name
            // it. The branch condition guarantees this is `KeePassXc` or
            // `KdbxFile`; it is read rather than hardcoded so the message follows
            // the selection.
            let kdbx_backend = settings.secrets.preferred_backend;
            let key_file = settings.secrets.kdbx_key_file.clone();
            let db_password = settings.secrets.kdbx_password.clone();
            let yubikey_slot = settings.secrets.kdbx_yubikey_slot.clone();
            let read_only = settings.secrets.kdbx_read_only;
            let entry_name = if let Some(c) = conn {
                let entry_path =
                    rustconn_core::secret::KeePassHierarchy::build_entry_path(c, groups);
                let base_path = entry_path.strip_prefix("RustConn/").unwrap_or(&entry_path);
                format!("{base_path} ({protocol_str})")
            } else {
                format!("{conn_name} ({protocol_str})")
            };
            let username = username.to_string();
            let url = format!("{}://{}", protocol_str, conn_host);
            // The closure below is `move` and runs on another thread, so it needs
            // an owned secret. `SecretString` is `SecretBox<str>` and `str` is not
            // `Clone`, so the secret cannot simply be cloned into it; an `Arc`
            // shares it without a second plaintext copy, which is the same shape
            // `db_password` already uses in the bulk-transfer path below. Cloning
            // the `SecretString` instead would duplicate the `Box<str>`, i.e. make
            // exactly the second plaintext this avoids.
            //
            // The argument has to stay a `to_string()` of a `&str`. That path is
            // `Vec::with_capacity(len)`, so capacity equals length and the
            // `into_boxed_str()` inside `SecretString::from` cannot reallocate.
            // Build the `String` any other way — `format!`, or pushing — and the
            // shrink-to-fit realloc becomes live, freeing the original buffer
            // *unzeroed* and making this weaker than the `Zeroizing<String>` it
            // replaced.
            let pwd = std::sync::Arc::new(secrecy::SecretString::from(
                password.expose_secret().to_string(),
            ));

            crate::utils::spawn_blocking_with_callback(
                move || {
                    let kdbx = std::path::Path::new(&kdbx_path);
                    let key = key_file.as_ref().map(std::path::Path::new);
                    rustconn_core::secret::KeePassStatus::save_password_to_kdbx(
                        kdbx,
                        db_password.as_ref(),
                        key,
                        &entry_name,
                        &username,
                        &pwd,
                        Some(&url),
                        yubikey_slot.as_deref(),
                        read_only,
                    )
                    .inspect(|()| after_primary_write())
                },
                move |result| {
                    if let Err(e) = result {
                        tracing::error!(%conn_id, error = %e, "KDBX refused the password");
                        // No fallback offer here. The KDBX database is a file the
                        // user chose and manages, and a write that failed against
                        // it is a problem with that file — silently or otherwise
                        // putting the password somewhere else would split their
                        // database, which is the opposite of what picking a
                        // database backend asks for.
                        show_vault_store_failed_dialog(kdbx_backend, &e, None);
                    } else {
                        tracing::info!(%conn_id, "Password saved to the KDBX database");
                    }
                },
            );
        }
    } else {
        // Generic backend — dispatch via consolidated helper.
        // Use the same key format that the resolver expects for each backend,
        // so that store and resolve are consistent.
        let backend_type = select_backend_for_load(&settings.secrets);
        // For LibSecret, include group path to prevent name collisions (issue #264).
        // A connection always gets the "RustConn/" prefix, grouped or not, which is
        // what `generate_store_key_for_connection` is for; quick-connect has no
        // connection to take a group from, so it keeps the flat legacy format.
        let lookup_key = match conn {
            Some(c) => generate_store_key_for_connection(
                conn_name,
                conn_host,
                &protocol_str,
                backend_type,
                c.group_id,
                groups,
            ),
            None => generate_store_key(conn_name, conn_host, &protocol_str, backend_type),
        };
        tracing::debug!(
            %lookup_key,
            ?backend_type,
            conn_name,
            conn_host,
            protocol_str,
            "save_password_to_vault: storing with key"
        );
        // One `Arc<Credentials>` shared by the write and by the possible second
        // write after the dialog, so asking the user where the password should go
        // costs no additional plaintext copy. The one copy is `password.clone()`,
        // which the previous version made too; what is new is that it is not made
        // twice when a retry happens.
        let creds = std::sync::Arc::new(rustconn_core::models::Credentials {
            username: Some(username.to_string()),
            password: Some(password.clone()),
            domain: None,
        });
        let secret_settings = settings.secrets.clone();
        let creds_worker = std::sync::Arc::clone(&creds);
        let settings_worker = secret_settings.clone();
        let key_worker = lookup_key.clone();

        crate::utils::spawn_blocking_with_callback(
            move || {
                store_primary_blocking(&settings_worker, &key_worker, &creds_worker)
                    .inspect(|()| after_primary_write())
            },
            move |result: Result<(), rustconn_core::error::SecretError>| match result {
                Ok(()) => {
                    tracing::info!(
                        ?backend_type,
                        %conn_id,
                        "Password saved to the selected vault backend"
                    );
                }
                Err(e) => {
                    // `warn`, not `error`: the write did not happen, but the user
                    // is about to be asked what to do about it, so this is not the
                    // end of the story.
                    tracing::warn!(
                        ?backend_type,
                        %conn_id,
                        error = %e,
                        "Selected vault backend refused the password"
                    );
                    let on_fallback = encrypted_file_fallback_enabled(&secret_settings).then(|| {
                        let settings_retry = secret_settings.clone();
                        let key_retry = lookup_key.clone();
                        let creds_retry = std::sync::Arc::clone(&creds);
                        Box::new(move || {
                            crate::utils::spawn_blocking_with_callback(
                                move || {
                                    store_in_encrypted_file_blocking(
                                        &settings_retry,
                                        &key_retry,
                                        &creds_retry,
                                    )
                                },
                                move |retry: Result<(), String>| match retry {
                                    Ok(()) => {
                                        tracing::info!(
                                            %conn_id,
                                            "Password saved to the encrypted file at the user's request"
                                        );
                                        show_saved_to_fallback_toast(
                                            rustconn_core::config::SecretBackendType::EncryptedFile,
                                        );
                                    }
                                    Err(msg) => {
                                        tracing::error!(
                                            %conn_id,
                                            error = %msg,
                                            "Encrypted-file write refused after the user chose it"
                                        );
                                        show_vault_store_failed_dialog(
                                            rustconn_core::config::SecretBackendType::EncryptedFile,
                                            &rustconn_core::error::SecretError::StoreFailed(msg),
                                            None,
                                        );
                                    }
                                },
                            );
                        }) as Box<dyn FnOnce()>
                    });
                    show_vault_store_failed_dialog(backend_type, &e, on_fallback);
                }
            },
        );
    }
}

/// Saves a group password to the configured vault backend.
///
/// Password is taken as `&SecretString` so plaintext copies do not leak
/// via call-site `String`s.
pub fn save_group_password_to_vault(
    settings: &rustconn_core::config::AppSettings,
    groups: &[rustconn_core::models::ConnectionGroup],
    group_id: uuid::Uuid,
    group_path: &str,
    lookup_key: &str,
    username: &str,
    password: &secrecy::SecretString,
) {
    use secrecy::ExposeSecret;
    let settings = &*settings_for_profile(
        settings,
        rustconn_core::secret::resolve_group_secret_backend(Some(group_id), groups),
    );

    if settings.secrets.kdbx_enabled
        && matches!(
            settings.secrets.preferred_backend,
            rustconn_core::config::SecretBackendType::KeePassXc
                | rustconn_core::config::SecretBackendType::KdbxFile
        )
    {
        // The group's own database, else an ancestor's, else the global one —
        // the file an Inherit connection under this group reads (issue #411).
        if let Some(kdbx_path) = kdbx_path_for_group(settings, group_id, groups) {
            // See the connection path: read rather than hardcoded so a failure
            // names the row the user actually picked.
            let kdbx_backend = settings.secrets.preferred_backend;
            let key_file = settings.secrets.kdbx_key_file.clone();
            let db_password = settings.secrets.kdbx_password.clone();
            let yubikey_slot = settings.secrets.kdbx_yubikey_slot.clone();
            let read_only = settings.secrets.kdbx_read_only;
            let entry_name = group_path
                .strip_prefix("RustConn/")
                .unwrap_or(group_path)
                .to_string();
            let username_val = username.to_string();
            // Owned for the `move` closure, shared rather than copied — see the
            // note in `save_password_to_vault` above.
            let password_val = std::sync::Arc::new(secrecy::SecretString::from(
                password.expose_secret().to_string(),
            ));

            crate::utils::spawn_blocking_with_callback(
                move || {
                    let kdbx = std::path::Path::new(&kdbx_path);
                    let key = key_file.as_ref().map(std::path::Path::new);
                    rustconn_core::secret::KeePassStatus::save_password_to_kdbx(
                        kdbx,
                        db_password.as_ref(),
                        key,
                        &entry_name,
                        &username_val,
                        &password_val,
                        None,
                        yubikey_slot.as_deref(),
                        read_only,
                    )
                },
                move |result| {
                    if let Err(e) = result {
                        tracing::error!(error = %e, "KDBX refused the group password");
                        show_vault_store_failed_dialog(kdbx_backend, &e, None);
                    } else {
                        tracing::info!("Group password saved to the KDBX database");
                    }
                },
            );
        }
    } else {
        // Same shape as the connection path above: the selected backend alone is
        // written to, and a refusal asks the user where the password should go
        // rather than relocating it silently.
        let backend_type = select_backend_for_load(&settings.secrets);
        let lookup_key = lookup_key.to_string();
        let creds = std::sync::Arc::new(rustconn_core::models::Credentials {
            username: Some(username.to_string()),
            password: Some(password.clone()),
            domain: None,
        });
        let secret_settings = settings.secrets.clone();
        let creds_worker = std::sync::Arc::clone(&creds);
        let settings_worker = secret_settings.clone();
        let key_worker = lookup_key.clone();

        crate::utils::spawn_blocking_with_callback(
            move || store_primary_blocking(&settings_worker, &key_worker, &creds_worker),
            move |result: Result<(), rustconn_core::error::SecretError>| match result {
                Ok(()) => {
                    tracing::info!(
                        ?backend_type,
                        "Group password saved to the selected backend"
                    );
                }
                Err(e) => {
                    tracing::warn!(
                        ?backend_type,
                        error = %e,
                        "Selected vault backend refused the group password"
                    );
                    let on_fallback = encrypted_file_fallback_enabled(&secret_settings).then(|| {
                        let settings_retry = secret_settings.clone();
                        let key_retry = lookup_key.clone();
                        let creds_retry = std::sync::Arc::clone(&creds);
                        Box::new(move || {
                            crate::utils::spawn_blocking_with_callback(
                                move || {
                                    store_in_encrypted_file_blocking(
                                        &settings_retry,
                                        &key_retry,
                                        &creds_retry,
                                    )
                                },
                                move |retry: Result<(), String>| match retry {
                                    Ok(()) => {
                                        tracing::info!(
                                            "Group password saved to the encrypted file at the user's request"
                                        );
                                        show_saved_to_fallback_toast(
                                            rustconn_core::config::SecretBackendType::EncryptedFile,
                                        );
                                    }
                                    Err(msg) => {
                                        tracing::error!(
                                            error = %msg,
                                            "Encrypted-file write refused after the user chose it"
                                        );
                                        show_vault_store_failed_dialog(
                                            rustconn_core::config::SecretBackendType::EncryptedFile,
                                            &rustconn_core::error::SecretError::StoreFailed(msg),
                                            None,
                                        );
                                    }
                                },
                            );
                        }) as Box<dyn FnOnce()>
                    });
                    show_vault_store_failed_dialog(backend_type, &e, on_fallback);
                }
            },
        );
    }
}

/// Renames a credential in the configured vault backend when a connection
/// is renamed.
///
/// Thin wrapper over [`migrate_vault_credential_for_edit`]; `protocol_str` is
/// accepted for call-site compatibility but the protocol is derived from
/// `updated_conn` so that a caller cannot pass one that disagrees with it.
/// `settings` are the application's, not narrowed to a profile: the
/// migration narrows them itself, and a second narrowing finds no profile in
/// the first one's result.
///
/// # Errors
///
/// Returns a human-readable error string if the backend rejects the migration.
pub fn rename_vault_credential(
    settings: &rustconn_core::config::AppSettings,
    groups: &[rustconn_core::models::ConnectionGroup],
    updated_conn: &rustconn_core::models::Connection,
    old_name: &str,
    _protocol_str: &str,
    live: &[rustconn_core::models::Connection],
) -> Result<(), String> {
    let mut old_conn = updated_conn.clone();
    old_conn.name = old_name.to_string();
    migrate_vault_credential_for_edit(settings, groups, groups, &old_conn, updated_conn, live)
}

pub use rustconn_core::secret::{
    CredentialTransferItem, import_store_key, plan_credential_transfer, plan_vault_key_migration,
    select_backend_for_load, transfer_key_for_group, transfer_keys_for_connection,
};

/// A connection's backend and its physical database, resolved before narrowing.
fn connection_store<'a>(
    settings: &'a rustconn_core::config::AppSettings,
    groups: &[rustconn_core::models::ConnectionGroup],
    conn: &rustconn_core::models::Connection,
) -> std::borrow::Cow<'a, rustconn_core::config::AppSettings> {
    let mut store = settings_for_profile(
        settings,
        rustconn_core::secret::resolve_secret_backend(conn, groups),
    );
    let db = kdbx_path_for_connection(settings, conn, groups);
    if store.secrets.kdbx_path != db {
        store.to_mut().secrets.kdbx_path = db;
    }
    store
}

/// Save the typed password first. A failed write (including fallback) leaves the old key alone.
///
/// `live` is every connection after the edit; an old key another of them
/// still resolves to is left in place.
pub fn save_edited_password(
    settings: &rustconn_core::config::AppSettings,
    groups: &[rustconn_core::models::ConnectionGroup],
    old: &rustconn_core::models::Connection,
    new: &rustconn_core::models::Connection,
    password: &secrecy::SecretString,
    live: &[rustconn_core::models::Connection],
) {
    let cleanup = previous_password(settings, groups, old, new, live);
    save_password_then(
        settings,
        groups,
        Some(new),
        &new.name,
        &new.host,
        new.protocol,
        new.username.as_deref().unwrap_or_default(),
        password,
        new.id,
        move || {
            if let Some((source, backend, key)) = cleanup {
                let result = crate::async_utils::with_runtime(|rt| {
                    TransferPort::open(&source, backend, rt)?.remove(&key, rt)
                });
                if !matches!(result, Ok(Ok(()))) {
                    tracing::warn!("Could not remove the previous password after an edit");
                }
            }
        },
    );
}
fn previous_password(
    settings: &rustconn_core::config::AppSettings,
    groups: &[rustconn_core::models::ConnectionGroup],
    old: &rustconn_core::models::Connection,
    new: &rustconn_core::models::Connection,
    live: &[rustconn_core::models::Connection],
) -> Option<(
    rustconn_core::config::AppSettings,
    rustconn_core::config::SecretBackendType,
    String,
)> {
    let source = connection_store(settings, groups, old);
    let dest = connection_store(settings, groups, new);
    let source_backend = select_backend_for_load(&source.secrets);
    let old_key = import_store_key(groups, old, source_backend);
    let new_key = import_store_key(groups, new, select_backend_for_load(&dest.secrets));
    let others = other_password_addresses(settings, groups, live, new.id);
    let cleanup = old_key.filter(|key| {
        old.password_source == rustconn_core::models::PasswordSource::Vault
            && edit_moves_own_password(old, new)
            && new_key.as_ref().is_some_and(|new_key| {
                new_key != key || same_profile_store(&source.secrets, &dest.secrets) == Some(false)
            })
            && key_is_exclusive(settings, &source.secrets, key, &others)
    });
    cleanup.map(|key| (source.into_owned(), source_backend, key))
}
/// Whether an edit from `old_conn` to `new_conn` can move a password RustConn
/// keeps for the connection.
///
/// Not when the connection reads an existing vault entry, before or after the
/// edit: that entry is the user's and stays where it is, and there is no
/// password of RustConn's own to follow the connection.
fn edit_moves_own_password(
    old_conn: &rustconn_core::models::Connection,
    new_conn: &rustconn_core::models::Connection,
) -> bool {
    old_conn.chosen_vault_entry().is_none() && new_conn.chosen_vault_entry().is_none()
}

/// Whether `a` and `b` keep their password in the same place: the same
/// password source and chosen vault entry, and the same backend profile,
/// database and vault keys. A change anywhere else, such as a connect
/// stamping `last_connected`, does not move a password.
#[must_use]
pub fn same_password_address(
    settings: &rustconn_core::config::AppSettings,
    groups: &[rustconn_core::models::ConnectionGroup],
    a: &rustconn_core::models::Connection,
    b: &rustconn_core::models::Connection,
) -> bool {
    let (x, y) = (
        PasswordOwner::Connection(a).address(settings, groups),
        PasswordOwner::Connection(b).address(settings, groups),
    );
    a.password_source == b.password_source
        && a.chosen_vault_entry() == b.chosen_vault_entry()
        && x.profile == y.profile
        && x.database == y.database
        && x.keys == y.keys
}

/// Migrates a connection's vault credential after an edit that changed its
/// lookup key.
///
/// Covers a rename, a move to another group, a protocol change, or any
/// combination of the three in a single save — the connection edit dialog can
/// change all three at once, and until 0.19.19 that path performed no migration
/// at all, so editing the name in the configuration panel silently stranded the
/// credential under the old key (issue #263).
///
/// `old_groups` and `new_groups` are separate so a group rename, which changes
/// the path without changing the connection, can reuse this. Pass the same slice
/// twice when the hierarchy is unchanged.
///
/// The `SecretBackend` trait has no rename operation, so for every backend
/// except KeePass the move is retrieve → store under the new key → delete the
/// old. The delete only runs once the store has succeeded, so a failure leaves
/// the credential readable under the old key rather than losing it. It does
/// not run while another connection in `live` (every connection after the
/// edit; `new_conn` itself is skipped) or a group still resolves to the old
/// key: two same-named connections in different groups share one key on the
/// flat backends, and renaming one must not take the other's password.
///
/// # Errors
///
/// Returns a human-readable error string if the backend rejects the migration.
pub fn migrate_vault_credential_for_edit(
    settings: &rustconn_core::config::AppSettings,
    old_groups: &[rustconn_core::models::ConnectionGroup],
    new_groups: &[rustconn_core::models::ConnectionGroup],
    old_conn: &rustconn_core::models::Connection,
    new_conn: &rustconn_core::models::Connection,
    live: &[rustconn_core::models::Connection],
) -> Result<(), String> {
    if !edit_moves_own_password(old_conn, new_conn) {
        return Ok(());
    }
    let old_profile = rustconn_core::secret::resolve_secret_backend(old_conn, old_groups);
    let new_profile = rustconn_core::secret::resolve_secret_backend(new_conn, new_groups);
    if old_profile != new_profile {
        // The edit (or the move) changed which backend profile holds the
        // password: copy it across, then remove the old copy.
        return copy_connection_password(
            settings, old_groups, new_groups, old_conn, new_conn, None,
        )?
        .and_then(|copy| copy.finish(false))
        .map_or(Ok(()), Err);
    }
    let app = settings;
    let settings = &*settings_for_profile(settings, old_profile);
    let Some(plan) = plan_vault_key_migration(settings, old_groups, new_groups, old_conn, new_conn)
    else {
        return Ok(());
    };

    // The credential is moving to a new key, so any recorded "no entry here" for
    // this connection was about the old one and must not be trusted (#307).
    crate::vault_miss_cache::forget(new_conn.id);

    if plan.is_keepass {
        let old_db = kdbx_path_for_connection(settings, old_conn, old_groups);
        let new_db = kdbx_path_for_connection(settings, new_conn, new_groups);
        let Some(kdbx_path) = old_db.as_ref() else {
            return Ok(());
        };
        let old_key = plan.old_keys.first().map_or("", String::as_str);
        if new_db.as_ref() != Some(kdbx_path) {
            // The edit moved the connection to another `.kdbx` (issue #411):
            // copy the entry there, deleting the old one only once the copy
            // exists, as the CLI does.
            let Some(new_db) = new_db else {
                tracing::warn!(%old_key, "KeePass entry left in place: the connection has no database now");
                return Ok(());
            };
            let url = format!(
                "{}://{}",
                new_conn
                    .protocol_config
                    .protocol_type()
                    .as_str()
                    .to_lowercase(),
                new_conn.host
            );
            let store = rustconn_core::secret::KdbxEntryStore::new(
                &settings.secrets,
                new_conn.username.as_deref().unwrap_or_default(),
                Some(url),
            );
            return move_kdbx_entry_between(
                &store,
                kdbx_path,
                &new_db,
                old_key,
                &plan.new_key,
                settings.secrets.kdbx_read_only,
            );
        }
        tracing::info!(%old_key, new_key = %plan.new_key, "Migrating KeePass entry after edit");
        let key_file = settings.secrets.kdbx_key_file.clone();
        return rustconn_core::secret::KeePassStatus::rename_entry_in_kdbx(
            std::path::Path::new(kdbx_path),
            settings.secrets.kdbx_password.as_ref(),
            key_file.as_ref().map(std::path::Path::new),
            old_key,
            &plan.new_key,
            settings.secrets.kdbx_yubikey_slot.as_deref(),
            settings.secrets.kdbx_read_only,
        )
        .map_err(|e| format!("{e}"));
    }

    tracing::info!(new_key = %plan.new_key, "Migrating vault entry after edit");
    let secret_settings = settings.secrets.clone();
    let others = other_password_addresses(app, new_groups, live, new_conn.id);
    let remove_old = |old_key: &str| {
        if key_is_exclusive(app, &secret_settings, old_key, &others) {
            let _ = dispatch_vault_op(&secret_settings, old_key, VaultOp::Delete);
        } else {
            tracing::info!(%old_key, "Old vault key is still used by another connection; keeping it");
        }
    };
    for old_key in &plan.old_keys {
        if *old_key == plan.new_key {
            continue;
        }
        if let Ok(Some(creds)) = dispatch_vault_op(&secret_settings, old_key, VaultOp::Retrieve) {
            // The vault lock is taken per operation, not across this triple, so
            // a save under the new key can land between the retrieve and the
            // store (a Group Sync migration runs after the new tree is already
            // live). A credential already under the new key is the newer one:
            // keep it and only drop the stale copy.
            if matches!(
                dispatch_vault_op(&secret_settings, &plan.new_key, VaultOp::Retrieve),
                Ok(Some(_))
            ) {
                tracing::info!(%old_key, new_key = %plan.new_key, "New vault key already holds a credential; keeping it");
                remove_old(old_key);
                return Ok(());
            }
            dispatch_vault_op(&secret_settings, &plan.new_key, VaultOp::Store(&creds))?;
            remove_old(old_key);
            return Ok(());
        }
    }
    Ok(())
}

/// Renames a vault credential when a connection is moved to a different group.
///
/// For KeePass backends, the entry path includes the group hierarchy, so moving
/// a connection changes the lookup key. This function renames the old entry to
/// the new path so the password remains accessible.
///
/// LibSecret and the macOS Keychain also embed the group path in their key
/// (since 0.19.18, issue #264), so they are migrated the same way — via
/// retrieve/store/delete, since the backend trait has no rename. Bitwarden,
/// 1Password, Passbolt, pass and the encrypted file use `rustconn/{name}`,
/// which a group move does not change, so they need no migration.
///
/// Thin wrapper over [`migrate_vault_credential_for_edit`]; `protocol_str` is
/// accepted for call-site compatibility but the protocol is derived from the
/// connections themselves.
///
/// # Errors
///
/// Returns a human-readable error string if the backend rejects the migration.
pub fn rename_vault_credential_for_move(
    settings: &rustconn_core::config::AppSettings,
    groups: &[rustconn_core::models::ConnectionGroup],
    old_conn: &rustconn_core::models::Connection,
    new_conn: &rustconn_core::models::Connection,
    _protocol_str: &str,
    live: &[rustconn_core::models::Connection],
) -> Result<(), String> {
    migrate_vault_credential_for_edit(settings, groups, groups, old_conn, new_conn, live)
}

/// Tells the user which passwords stayed in their old backend after a group
/// changed backend: a failed move leaves the source untouched, so they are
/// not lost, but those connections will not find them until moved by hand.
pub fn report_unmoved_passwords(names: &[String]) {
    use gtk4::prelude::*;
    let Some(window) = gtk4::gio::Application::default()
        .and_then(|app| app.downcast::<gtk4::Application>().ok())
        .and_then(|app| app.active_window())
    else {
        tracing::warn!(?names, "No window to report passwords that were not moved");
        return;
    };
    let count = u32::try_from(names.len()).unwrap_or(u32::MAX);
    let body = crate::i18n::ni18n_f(
        "The password of {} could not be moved to the group's new backend. It is still in the previous backend; save it again in the connection's dialog.",
        "The passwords of {} could not be moved to the group's new backend. They are still in the previous backend; save them again in each connection's dialog.",
        count,
        &[&names.join(", ")],
    );
    crate::alert::show_error(&window, &crate::i18n::i18n("Passwords Not Moved"), &body);
}

/// Migrates all KeePass vault entries affected by a group rename or move.
///
/// When a group is renamed or moved to a different parent, the hierarchical
/// KeePass entry paths change for:
/// 1. The group's own credential (if `password_source == Vault`)
/// 2. All connections in the group (and descendant groups) with `password_source == Vault`
///
/// LibSecret and the macOS Keychain embed the group path in the connection key
/// too (since 0.19.18, issue #264), so their connection entries are migrated as
/// well. Their group credentials are keyed by group UUID, which a rename does
/// not change. Bitwarden, 1Password, Passbolt, pass and the encrypted file use
/// flat `rustconn/{name}` keys and need no migration.
pub fn migrate_vault_entries_on_group_change(
    settings: &rustconn_core::config::AppSettings,
    old_groups: &[rustconn_core::models::ConnectionGroup],
    new_groups: &[rustconn_core::models::ConnectionGroup],
    connections: &[rustconn_core::models::Connection],
    changed_group_id: uuid::Uuid,
) {
    use rustconn_core::secret::resolve_secret_backend;

    // A change of backend profile moves no password: that is an explicit
    // action of its own (`move_group_passwords`). Each password stays in the
    // backend it was in, and only its key there follows the rename or move.
    // Within a backend, a rename or a move changes the key the password is
    // under: migrate each backend's connections with its own settings.
    let mut profiles: Vec<Option<uuid::Uuid>> = vec![None];
    for profile in connections
        .iter()
        .map(|c| resolve_secret_backend(c, old_groups))
        .chain(
            old_groups
                .iter()
                .filter(|g| g.password_source == Some(rustconn_core::models::PasswordSource::Vault))
                .map(|g| {
                    rustconn_core::secret::resolve_group_secret_backend(Some(g.id), old_groups)
                }),
        )
    {
        if !profiles.contains(&profile) {
            profiles.push(profile);
        }
    }
    for profile in profiles {
        let staying: Vec<rustconn_core::models::Connection> = connections
            .iter()
            .filter(|c| resolve_secret_backend(c, old_groups) == profile)
            .cloned()
            .collect();
        migrate_group_change_in_backend(
            settings,
            old_groups,
            new_groups,
            &staying,
            changed_group_id,
            profile,
        );
    }
}

/// The saved passwords [`move_group_passwords`] would move into the backend
/// group `group_id` uses now, out of the backend `from`.
///
/// They are the Vault passwords of the group itself and of the connections
/// that follow its backend: not those that choose their own, or that sit in
/// a subgroup choosing another. `from_groups` is `groups` as they were with
/// `from` in use, which is where the old copies are found and removed.
pub struct GroupPasswordMove {
    pub connections: Vec<rustconn_core::models::Connection>,
    password_groups: Vec<rustconn_core::models::ConnectionGroup>,
    other_connections: Vec<rustconn_core::models::Connection>,
    from_groups: Vec<rustconn_core::models::ConnectionGroup>,
    groups: Vec<rustconn_core::models::ConnectionGroup>,
}

impl GroupPasswordMove {
    /// How many passwords might move: those not found in `from` are skipped.
    #[must_use]
    pub fn len(&self) -> usize {
        self.connections.len() + self.password_groups.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// Works out a [`GroupPasswordMove`]. Empty when `from` is the backend the
/// group already uses: a move onto itself would read, write and then delete
/// the same entry.
#[must_use]
pub fn group_password_move(
    groups: &[rustconn_core::models::ConnectionGroup],
    connections: &[rustconn_core::models::Connection],
    group_id: uuid::Uuid,
    from: Option<uuid::Uuid>,
) -> GroupPasswordMove {
    use rustconn_core::models::PasswordSource;
    use rustconn_core::secret::{resolve_group_secret_backend, resolve_secret_backend};

    let to = resolve_group_secret_backend(Some(group_id), groups);
    let from_groups = groups_with_backend(groups, group_id, from);
    let mut plan = GroupPasswordMove {
        connections: Vec::new(),
        password_groups: Vec::new(),
        other_connections: Vec::new(),
        from_groups,
        groups: groups.to_vec(),
    };
    if from == to {
        return plan;
    }
    let in_group = |mut current: Option<uuid::Uuid>| {
        let mut seen = std::collections::HashSet::new();
        while let Some(id) = current {
            if id == group_id {
                return true;
            }
            if !seen.insert(id) {
                return false;
            }
            current = groups.iter().find(|g| g.id == id).and_then(|g| g.parent_id);
        }
        false
    };
    plan.connections = connections
        .iter()
        .filter(|c| c.password_source == PasswordSource::Vault && in_group(c.group_id))
        // A chosen vault entry is the user's own: there is nothing to move.
        .filter(|c| c.chosen_vault_entry().is_none())
        .filter(|c| {
            resolve_secret_backend(c, groups) == to
                && resolve_secret_backend(c, &plan.from_groups) == from
        })
        .cloned()
        .collect();
    plan.password_groups = groups
        .iter()
        .filter(|g| {
            g.password_source == Some(PasswordSource::Vault)
                && in_group(Some(g.id))
                && resolve_group_secret_backend(Some(g.id), groups) == to
                && resolve_group_secret_backend(Some(g.id), &plan.from_groups) == from
        })
        .cloned()
        .collect();
    let moving: std::collections::HashSet<_> = plan.connections.iter().map(|c| c.id).collect();
    plan.other_connections = connections
        .iter()
        .filter(|c| c.password_source == PasswordSource::Vault && !moving.contains(&c.id))
        .cloned()
        .collect();
    plan
}

/// `groups` with group `group_id` resolving to `profile`: its own choice set
/// to it, and for the default backend every choice up its chain cleared.
/// Backend choices are no part of a password's key, so keys are unchanged.
fn groups_with_backend(
    groups: &[rustconn_core::models::ConnectionGroup],
    group_id: uuid::Uuid,
    profile: Option<uuid::Uuid>,
) -> Vec<rustconn_core::models::ConnectionGroup> {
    let mut out = groups.to_vec();
    let mut current = Some(group_id);
    let mut seen = std::collections::HashSet::new();
    while let Some(id) = current {
        if !seen.insert(id) {
            break;
        }
        let Some(group) = out.iter_mut().find(|g| g.id == id) else {
            break;
        };
        group.secret_backend = profile;
        group.secret_backend_off = false;
        if profile.is_some() {
            break;
        }
        current = group.parent_id;
    }
    out
}

/// The source can have legacy lookup keys. The destination uses only the first key.
struct GroupMoveAddress {
    profile: Option<uuid::Uuid>,
    database: Option<std::path::PathBuf>,
    keys: Vec<String>,
}
impl GroupMoveAddress {
    fn settings<'a>(
        &self,
        app: &'a rustconn_core::config::AppSettings,
    ) -> std::borrow::Cow<'a, rustconn_core::config::AppSettings> {
        let mut view = settings_for_profile(app, self.profile);
        if view.secrets.kdbx_path != self.database {
            view.to_mut().secrets.kdbx_path.clone_from(&self.database);
        }
        view
    }
    fn same_store(&self, other: &Self, app: &rustconn_core::config::AppSettings) -> Option<bool> {
        same_profile_store(&self.settings(app).secrets, &other.settings(app).secrets)
    }
    fn open(
        &self,
        app: &rustconn_core::config::AppSettings,
        rt: &tokio::runtime::Runtime,
    ) -> Result<TransferPort, String> {
        let view = self.settings(app);
        TransferPort::open(&view, select_backend_for_load(&view.secrets), rt)
    }
}
#[derive(Clone, Copy)]
enum PasswordOwner<'a> {
    Connection(&'a rustconn_core::models::Connection),
    Group(&'a rustconn_core::models::ConnectionGroup),
}
impl PasswordOwner<'_> {
    fn address(
        self,
        app: &rustconn_core::config::AppSettings,
        groups: &[rustconn_core::models::ConnectionGroup],
    ) -> GroupMoveAddress {
        use rustconn_core::secret::{resolve_group_secret_backend, resolve_secret_backend};
        let (profile, database) = match self {
            Self::Connection(c) => (
                resolve_secret_backend(c, groups),
                kdbx_path_for_connection(app, c, groups),
            ),
            Self::Group(g) => (
                resolve_group_secret_backend(Some(g.id), groups),
                kdbx_path_for_group(app, g.id, groups),
            ),
        };
        let mut address = GroupMoveAddress {
            profile,
            database,
            keys: Vec::new(),
        };
        let kind = select_backend_for_load(&address.settings(app).secrets);
        address.keys = match self {
            Self::Connection(c) => transfer_keys_for_connection(
                groups,
                c,
                &c.protocol_config.protocol_type().as_str().to_lowercase(),
                kind,
            ),
            Self::Group(g) => vec![transfer_key_for_group(groups, g, kind)],
        };
        address
    }
    fn label(self, groups: &[rustconn_core::models::ConnectionGroup]) -> String {
        use rustconn_core::secret::KeePassHierarchy;
        match self {
            Self::Connection(c) => KeePassHierarchy::build_entry_path(c, groups),
            Self::Group(g) => KeePassHierarchy::build_group_entry_path(g, groups),
        }
    }
}
struct GroupCopy {
    source: GroupMoveAddress,
    dest: GroupMoveAddress,
    item: CredentialTransferItem,
}
impl GroupCopy {
    fn new(
        owner: PasswordOwner<'_>,
        settings: &rustconn_core::config::AppSettings,
        plan: &GroupPasswordMove,
    ) -> Self {
        let source = owner.address(settings, &plan.from_groups);
        let dest = owner.address(settings, &plan.groups);
        let item = CredentialTransferItem {
            label: owner.label(&plan.groups),
            source_keys: source.keys.clone(),
            destination_key: dest.keys[0].clone(),
            username: match owner {
                PasswordOwner::Connection(c) => c.username.clone(),
                PasswordOwner::Group(g) => g.username.clone(),
            },
        };
        Self { source, dest, item }
    }
}
enum CopyCheck<'a> {
    Skip,
    Occupied,
    Ready(Box<ReadyCopy<'a>>),
}
struct ReadyCopy<'a> {
    source: Option<(TransferPort, &'a str)>,
    to: TransferPort,
    creds: rustconn_core::models::Credentials,
}
impl GroupCopy {
    fn warning(&self, settings: &rustconn_core::config::AppSettings) -> String {
        crate::i18n::i18n_f(
            "Copied {} to {}. Removal from {} was not confirmed.",
            &[
                &self.item.label,
                &profile_label(&settings.secrets, self.dest.profile),
                &profile_label(&settings.secrets, self.source.profile),
            ],
        )
    }
    fn prepare<'a>(
        &'a self,
        settings: &rustconn_core::config::AppSettings,
        password: Option<&secrecy::SecretString>,
        read_source: bool,
        rt: &tokio::runtime::Runtime,
    ) -> Result<CopyCheck<'a>, String> {
        let same = self.source.same_store(&self.dest, settings);
        let same_key =
            read_source && self.source.keys[0] == self.dest.keys[0] && same == Some(true);
        if same_key && password.is_none() {
            return Ok(CopyCheck::Skip);
        }
        let from = read_source
            .then(|| self.source.open(settings, rt))
            .transpose()?;
        let found = match &from {
            Some(port) => port.retrieve(&self.item, rt)?,
            None => None,
        };
        let key = found.as_ref().map(|(k, _)| *k);
        let same_record =
            same_key || (same == Some(true) && key == Some(self.item.destination_key.as_str()));
        if same_record && password.is_none() {
            return Ok(CopyCheck::Skip);
        }
        let to = self.dest.open(settings, rt)?;
        if !same_record && to.occupied(&self.item.destination_key, rt)? {
            return Ok(CopyCheck::Occupied);
        }
        let mut creds = match found {
            Some((_, creds)) => creds,
            None if password.is_some() => rustconn_core::models::Credentials::default(),
            None => return Ok(CopyCheck::Skip),
        };
        if let Some(pwd) = password {
            creds.password = Some(pwd.clone());
            creds.username.clone_from(&self.item.username);
        }
        Ok(CopyCheck::Ready(Box::new(ReadyCopy {
            source: from.zip(key.filter(|_| !same_record)),
            to,
            creds,
        })))
    }
}
type GroupMoveResult = Result<(Vec<String>, Vec<String>), Vec<String>>;
fn perform_group_move(
    settings: &rustconn_core::config::AppSettings,
    plan: &GroupPasswordMove,
    rt: &tokio::runtime::Runtime,
) -> GroupMoveResult {
    let _guard = COPY_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let copies: Vec<_> = plan
        .connections
        .iter()
        .map(PasswordOwner::Connection)
        .chain(plan.password_groups.iter().map(PasswordOwner::Group))
        .map(|owner| GroupCopy::new(owner, settings, plan))
        .collect();
    let mut conflicts = std::collections::BTreeSet::new();
    for (i, a) in copies.iter().enumerate() {
        for b in &copies[i + 1..] {
            if a.dest.keys[0] == b.dest.keys[0]
                && a.dest.same_store(&b.dest, settings) != Some(false)
                && (a.source.keys[0] != b.source.keys[0]
                    || a.source.same_store(&b.source, settings) != Some(true))
            {
                conflicts.extend([a.item.label.clone(), b.item.label.clone()]);
            }
        }
    }
    if !conflicts.is_empty() {
        return Err(conflicts.into_iter().collect());
    }
    let mut ready = Vec::new();
    let mut failed = Vec::new();
    for copy in &copies {
        match copy.prepare(settings, None, true, rt) {
            Ok(CopyCheck::Occupied) => {
                conflicts.insert(copy.item.label.clone());
                for other in &plan.other_connections {
                    let owner = PasswordOwner::Connection(other);
                    let addr = owner.address(settings, &plan.groups);
                    if addr.keys.contains(&copy.item.destination_key)
                        && addr.same_store(&copy.dest, settings) != Some(false)
                    {
                        conflicts.insert(owner.label(&plan.groups));
                    }
                }
            }
            Ok(CopyCheck::Ready(row)) => {
                if let Some((from, key)) = row.source {
                    ready.push((copy, from, row.to, key, row.creds));
                }
            }
            Ok(CopyCheck::Skip) => {}
            Err(_) => failed.push(copy.item.label.clone()),
        }
    }
    // Equal primary keys need not have held the values we found: distinct
    // legacy UUID entries can feed one flat destination. Check the actual reads.
    for (i, (a, _, _, _, first)) in ready.iter().enumerate() {
        for (b, _, _, _, second) in &ready[i + 1..] {
            if a.item.destination_key == b.item.destination_key
                && first != second
                && a.dest.same_store(&b.dest, settings) != Some(false)
            {
                conflicts.extend([a.item.label.clone(), b.item.label.clone()]);
            }
        }
    }
    if !conflicts.is_empty() {
        return Err(conflicts.into_iter().collect());
    }
    if !failed.is_empty() {
        return Ok((
            copies.iter().map(|c| c.item.label.clone()).collect(),
            Vec::new(),
        ));
    }
    let mut written = Vec::new();
    for (copy, from, to, key, creds) in ready {
        match to.store(&copy.item, &creds, rt) {
            Ok(dropped) => written.push((copy, from, key, dropped.is_empty())),
            Err(_) => failed.push(copy.item.label.clone()),
        }
    }
    let live = password_addresses(
        settings,
        &plan.groups,
        plan.other_connections.iter().chain(&plan.connections),
    );
    let complete_batch = failed.is_empty() && written.iter().all(|(_, _, _, complete)| *complete);
    let mut cleaned: Vec<(&GroupMoveAddress, &str)> = Vec::new();
    let mut partial = Vec::new();
    for (copy, from, key, _) in written {
        if cleaned
            .iter()
            .any(|(addr, k)| *k == key && addr.same_store(&copy.source, settings) == Some(true))
        {
            continue;
        }
        let receipt = PasswordCopy {
            from,
            key: key.to_owned(),
            source: copy.source.settings(settings).secrets.clone(),
            complete: complete_batch,
            warning: copy.warning(settings),
        };
        let exclusive = receipt.is_exclusive(settings, &live);
        if let Some(warning) = receipt.finish_with_runtime(exclusive, rt) {
            partial.push(warning);
        } else {
            cleaned.push((&copy.source, key));
        }
    }
    Ok((failed, partial))
}
/// Check all destinations, copy all entries, then clean up unshared sources.
pub fn move_group_passwords(
    settings: &rustconn_core::config::AppSettings,
    plan: GroupPasswordMove,
    done: impl FnOnce(GroupMoveResult) + 'static,
) {
    for c in &plan.connections {
        crate::vault_miss_cache::forget(c.id);
    }
    let settings = settings.clone();
    crate::utils::spawn_blocking_with_callback(
        move || {
            crate::async_utils::with_runtime(|rt| perform_group_move(&settings, &plan, rt))
                .unwrap_or_else(|_| {
                    Ok((
                        plan.connections
                            .iter()
                            .map(|c| c.name.clone())
                            .chain(plan.password_groups.iter().map(|g| g.name.clone()))
                            .collect(),
                        Vec::new(),
                    ))
                })
        },
        done,
    );
}
/// [`migrate_vault_entries_on_group_change`] within one backend: `settings`
/// already narrowed to it, `connections` only those it holds.
fn migrate_group_change_in_backend(
    settings: &rustconn_core::config::AppSettings,
    old_groups: &[rustconn_core::models::ConnectionGroup],
    new_groups: &[rustconn_core::models::ConnectionGroup],
    connections: &[rustconn_core::models::Connection],
    changed_group_id: uuid::Uuid,
    profile: Option<uuid::Uuid>,
) {
    use rustconn_core::config::SecretBackendType;

    let store = settings_for_profile(settings, profile);
    let is_keepass = store.secrets.kdbx_enabled
        && matches!(
            store.secrets.preferred_backend,
            SecretBackendType::KeePassXc | SecretBackendType::KdbxFile
        );

    if is_keepass {
        migrate_keepass_entries_on_group_change(
            settings,
            old_groups,
            new_groups,
            connections,
            changed_group_id,
            profile,
        );
        return;
    }

    let backend_type = select_backend_for_load(&store.secrets);
    if matches!(
        backend_type,
        SecretBackendType::LibSecret | SecretBackendType::MacOsKeychain
    ) {
        migrate_keyring_entries_on_group_change(
            &store,
            old_groups,
            new_groups,
            connections,
            changed_group_id,
            backend_type,
        );
    }
}

/// One KeePass entry a group change moved to another database.
struct KdbxCrossMove {
    from: std::path::PathBuf,
    to: std::path::PathBuf,
    old_key: String,
    new_key: String,
    username: String,
    url: Option<String>,
}

/// The cross-database counterpart of [`group_rename`]: the group's own entry
/// when the change moved it to another `.kdbx`.
fn group_cross_move(
    settings: &rustconn_core::config::AppSettings,
    old_groups: &[rustconn_core::models::ConnectionGroup],
    new_groups: &[rustconn_core::models::ConnectionGroup],
    new: &rustconn_core::models::ConnectionGroup,
) -> Option<KdbxCrossMove> {
    use rustconn_core::config::SecretBackendType as B;
    use rustconn_core::secret::KeePassHierarchy;
    let old = old_groups.iter().find(|g| g.id == new.id)?;
    let profile = rustconn_core::secret::resolve_group_secret_backend(Some(old.id), old_groups);
    let store = settings_for_profile(settings, profile);
    if new.password_source != Some(rustconn_core::models::PasswordSource::Vault)
        || !store.secrets.kdbx_enabled
        || !matches!(store.secrets.preferred_backend, B::KeePassXc | B::KdbxFile)
    {
        return None;
    }
    let from = kdbx_path_for_group(settings, old.id, old_groups)?;
    let to = kdbx_path_for_group(settings, new.id, new_groups)?;
    if from == to {
        return None;
    }
    Some(KdbxCrossMove {
        from,
        to,
        old_key: KeePassHierarchy::build_group_entry_path(old, old_groups),
        new_key: KeePassHierarchy::build_group_entry_path(new, new_groups),
        username: new.username.clone().unwrap_or_default(),
        url: None,
    })
}

fn group_rename(
    settings: &rustconn_core::config::AppSettings,
    old_groups: &[rustconn_core::models::ConnectionGroup],
    new_groups: &[rustconn_core::models::ConnectionGroup],
    new: &rustconn_core::models::ConnectionGroup,
) -> Option<(std::path::PathBuf, String, String)> {
    use rustconn_core::config::SecretBackendType as B;
    use rustconn_core::secret::KeePassHierarchy;
    let old = old_groups.iter().find(|g| g.id == new.id)?;
    let profile = rustconn_core::secret::resolve_group_secret_backend(Some(old.id), old_groups);
    let store = settings_for_profile(settings, profile);
    if new.password_source != Some(rustconn_core::models::PasswordSource::Vault)
        || !store.secrets.kdbx_enabled
        || !matches!(store.secrets.preferred_backend, B::KeePassXc | B::KdbxFile)
    {
        return None;
    }
    let old_key = KeePassHierarchy::build_group_entry_path(old, old_groups);
    let new_key = KeePassHierarchy::build_group_entry_path(new, new_groups);
    if old_key == new_key {
        return None;
    }
    let db = kdbx_path_for_group(settings, old.id, old_groups)?;
    if kdbx_path_for_group(settings, new.id, new_groups).as_ref() != Some(&db) {
        tracing::warn!(old_db = %db.display(), "KeePass group entry left in its old database");
        return None;
    }
    Some((db, old_key, new_key))
}
fn sync_moves_password(
    settings: &rustconn_core::config::AppSettings,
    old_groups: &[rustconn_core::models::ConnectionGroup],
    new_groups: &[rustconn_core::models::ConnectionGroup],
    old: &rustconn_core::models::Connection,
    new: &rustconn_core::models::Connection,
) -> bool {
    use rustconn_core::secret::resolve_secret_backend;
    new.password_source == rustconn_core::models::PasswordSource::Vault
        && edit_moves_own_password(old, new)
        && (resolve_secret_backend(old, old_groups) != resolve_secret_backend(new, new_groups)
            || plan_vault_key_migration(
                &connection_store(settings, old_groups, old),
                old_groups,
                new_groups,
                old,
                new,
            )
            .is_some())
}
/// Migrates every vault entry a Group Sync import moved, on one background
/// thread, one entry after another.
///
/// A sync can rename and move groups and connections in a single pass, so the
/// old keys come from `old_groups` and the pre-sync connections and the new
/// keys from `new_groups` and the applied connections — the split
/// [`migrate_vault_credential_for_edit`] makes for an edit. Each pair in
/// `connections` is `(before, after)`; a pair whose key did not move is
/// dropped before anything is spawned. For KeePass, the group credentials of
/// `changed_group_ids` and their descendants are renamed as well, as
/// [`migrate_vault_entries_on_group_change`] does for an edit.
///
/// One thread rather than one per entry: the KDBX writers rewrite the whole
/// database, and two running at once would lose one of the renames. A failed
/// migration — a read-only database included — is logged; it never undoes the
/// sync, and the credential stays readable under its old key. `live` is every
/// connection after the sync; an old key another of them still resolves to
/// is kept.
pub fn migrate_vault_entries_after_group_sync(
    settings: &rustconn_core::config::AppSettings,
    old_groups: Vec<rustconn_core::models::ConnectionGroup>,
    new_groups: Vec<rustconn_core::models::ConnectionGroup>,
    connections: Vec<(
        rustconn_core::models::Connection,
        rustconn_core::models::Connection,
    )>,
    live: Vec<rustconn_core::models::Connection>,
    changed_group_ids: &[uuid::Uuid],
) {
    let connections: Vec<_> = connections
        .into_iter()
        .filter(|(old, new)| sync_moves_password(settings, &old_groups, &new_groups, old, new))
        .collect();
    let mut group_renames = Vec::new();
    {
        let mut affected: std::collections::HashSet<uuid::Uuid> = std::collections::HashSet::new();
        for gid in changed_group_ids {
            affected.extend(rustconn_core::models::collect_descendant_group_ids(
                *gid,
                &new_groups,
            ));
        }
        for new_group in new_groups.iter().filter(|g| affected.contains(&g.id)) {
            let profile = rustconn_core::secret::resolve_group_secret_backend(
                Some(new_group.id),
                &old_groups,
            );
            if let Some((db, old, new)) =
                group_rename(settings, &old_groups, &new_groups, new_group)
            {
                group_renames.push((profile, db, old, new));
            }
        }
    }
    if connections.is_empty() && group_renames.is_empty() {
        return;
    }

    let settings = settings.clone();
    crate::utils::spawn_blocking_with_callback(
        move || {
            let mut errors: Vec<String> = Vec::new();
            for (old_conn, new_conn) in &connections {
                if let Err(e) = migrate_vault_credential_for_edit(
                    &settings,
                    &old_groups,
                    &new_groups,
                    old_conn,
                    new_conn,
                    &live,
                ) {
                    errors.push(format!("{}: {e}", new_conn.name));
                }
            }
            for (profile, kdbx_path, old_key, new_key) in &group_renames {
                let store = settings_for_profile(&settings, *profile);
                tracing::info!(%old_key, %new_key, "Migrating KeePass group entry after Group Sync");
                if let Err(e) =
                    rename_kdbx_entry_if_present(&store.secrets, kdbx_path, old_key, new_key)
                {
                    errors.push(format!("{old_key} → {new_key}: {e}"));
                }
            }
            if errors.is_empty() {
                Ok(())
            } else {
                Err(errors.join("; "))
            }
        },
        |result: Result<(), String>| {
            if let Err(e) = result {
                tracing::warn!(
                    error = %e,
                    "Group Sync: some vault entries could not follow a rename or move"
                );
            }
        },
    );
}

/// Renames a KeePass entry in place, doing nothing when it does not exist.
///
/// A Vault-sourced connection or group without a stored password is normal, and
/// `keepassxc-cli mv` of a missing entry fails, which used to be logged as an
/// error for every such entry after a group rename.
///
/// # Errors
///
/// The database could not be read or the rename failed.
fn rename_kdbx_entry_if_present(
    secrets: &rustconn_core::config::SecretSettings,
    database: &std::path::Path,
    old_path: &str,
    new_path: &str,
) -> Result<(), rustconn_core::error::SecretError> {
    let key_file = secrets.kdbx_key_file.as_deref().map(std::path::Path::new);
    let present = rustconn_core::secret::KeePassStatus::get_password_from_kdbx_exact(
        database,
        secrets.kdbx_password.as_ref(),
        key_file,
        old_path,
        secrets.kdbx_yubikey_slot.as_deref(),
    )?
    .is_some();
    if !present {
        return Ok(());
    }
    rustconn_core::secret::KeePassStatus::rename_entry_in_kdbx(
        database,
        secrets.kdbx_password.as_ref(),
        key_file,
        old_path,
        new_path,
        secrets.kdbx_yubikey_slot.as_deref(),
        secrets.kdbx_read_only,
    )
}

/// Moves a KeePass entry from database `from` to database `to` through the
/// shared [`rustconn_core::secret::apply_kdbx_move`], which deletes the old
/// entry only once the new one exists.
///
/// `old_path` and `new_path` are full `RustConn/...` paths. Every outcome that
/// leaves a password where the connection no longer looks comes back as an
/// `Err` with a translated message, so the caller can show it: until 0.31.0
/// the GUI only logged it and the password seemed to vanish.
///
/// # Errors
///
/// A translated, user-facing message naming the database the entry stays in.
fn move_kdbx_entry_between(
    store: &dyn rustconn_core::secret::EntryStore,
    from: &std::path::Path,
    to: &std::path::Path,
    old_path: &str,
    new_path: &str,
    read_only: bool,
) -> Result<(), String> {
    use rustconn_core::secret::KdbxMoveReport;
    let strip = |p: &str| p.strip_prefix("RustConn/").unwrap_or(p).to_string();
    let (old, new) = (strip(old_path), strip(new_path));
    let from_s = from.display().to_string();
    let to_s = to.display().to_string();
    match rustconn_core::secret::apply_kdbx_move(store, from, to, &old, &new, read_only) {
        Ok(KdbxMoveReport::Renamed | KdbxMoveReport::Moved | KdbxMoveReport::NothingToMove) => {
            tracing::info!(%old, %new, from = %from_s, to = %to_s, "KeePass entry moved");
            Ok(())
        }
        Ok(KdbxMoveReport::ReadOnlyKept) => Err(crate::i18n::i18n_f(
            "The KeePass database {} is read-only, so the saved password stays in {}",
            &[&to_s, &from_s],
        )),
        Ok(KdbxMoveReport::DifferentKept) => Err(crate::i18n::i18n_f(
            "{} already holds a different password for this entry; the old one was kept in {}",
            &[&to_s, &from_s],
        )),
        Ok(KdbxMoveReport::CopiedOldKept(e)) => {
            tracing::warn!(error = %e, from = %from_s, "Old KeePass entry not removed after copy");
            Err(crate::i18n::i18n_f(
                "The password was copied to {} but could not be removed from {}",
                &[&to_s, &from_s],
            ))
        }
        Err(e) => {
            tracing::warn!(error = %e, from = %from_s, to = %to_s, "KeePass entry not moved");
            Err(crate::i18n::i18n_f(
                "The saved password could not be moved to {} and stays in {}",
                &[&to_s, &from_s],
            ))
        }
    }
}

/// Whether two stored credentials hold the same user name, password and domain.
fn same_stored_credentials(
    a: &rustconn_core::models::Credentials,
    b: &rustconn_core::models::Credentials,
) -> bool {
    a.username == b.username && a.domain == b.domain && a.expose_password() == b.expose_password()
}

/// The members of `old_keys` that appear in the key list of any other
/// connection, which therefore must not be deleted after a move.
fn keys_used_by_others(old_keys: &[String], others: &[Vec<String>]) -> Vec<String> {
    old_keys
        .iter()
        .filter(|key| others.iter().any(|keys| keys.contains(key)))
        .cloned()
        .collect()
}

/// Migrates keyring connection entries whose key embeds a renamed group path.
///
/// The `SecretBackend` trait has no rename, so each entry is moved by
/// retrieve → store under the new key → delete the old key. Group credentials
/// are keyed by group UUID and are deliberately left alone.
fn migrate_keyring_entries_on_group_change(
    settings: &rustconn_core::config::AppSettings,
    old_groups: &[rustconn_core::models::ConnectionGroup],
    new_groups: &[rustconn_core::models::ConnectionGroup],
    connections: &[rustconn_core::models::Connection],
    changed_group_id: uuid::Uuid,
    backend_type: rustconn_core::config::SecretBackendType,
) {
    let affected_group_ids =
        rustconn_core::models::collect_descendant_group_ids(changed_group_id, new_groups);

    let mut moves: Vec<(Vec<String>, String, Vec<String>)> = Vec::new();
    let mut moved_ids: Vec<uuid::Uuid> = Vec::new();
    for conn in connections {
        if conn.password_source != rustconn_core::models::PasswordSource::Vault {
            continue;
        }
        let Some(group_id) = conn.group_id else {
            continue;
        };
        if !affected_group_ids.contains(&group_id) {
            continue;
        }

        let protocol_str = conn.protocol_config.protocol_type().as_str().to_lowercase();
        let old_keys = vault_keys_for_connection(old_groups, conn, &protocol_str, backend_type);
        let new_keys = vault_keys_for_connection(new_groups, conn, &protocol_str, backend_type);
        let Some(new_key) = new_keys.first().cloned() else {
            continue;
        };
        if old_keys.first() == Some(&new_key) {
            continue;
        }
        // Another vault connection that resolves to an old key needs it: the
        // flat `rustconn/{name}` shape carries no group, so same-named
        // connections share one entry, and deleting it would strand them. Every
        // key the other connection reads counts, its legacy keys included.
        let other_keys: Vec<Vec<String>> = connections
            .iter()
            .filter(|other| {
                other.id != conn.id
                    && other.password_source == rustconn_core::models::PasswordSource::Vault
            })
            .map(|other| {
                vault_keys_for_connection(
                    new_groups,
                    other,
                    &other
                        .protocol_config
                        .protocol_type()
                        .as_str()
                        .to_lowercase(),
                    backend_type,
                )
            })
            .collect();
        let old_key_in_use = keys_used_by_others(&old_keys, &other_keys);
        moves.push((old_keys, new_key, old_key_in_use));
        moved_ids.push(conn.id);
    }

    if moves.is_empty() {
        return;
    }

    // Each of these credentials is about to live under a different key, so a
    // recorded "no entry" was about the old one (#307). Done before the spawn
    // rather than inside it because the ids are already gathered here and the
    // closure would have to carry them for no reason; the cache itself is
    // thread-safe either way.
    for id in moved_ids {
        crate::vault_miss_cache::forget(id);
    }

    let secret_settings = settings.secrets.clone();
    crate::utils::spawn_blocking_with_callback(
        move || {
            for (old_keys, new_key, old_key_in_use) in &moves {
                tracing::info!(%new_key, "Migrating keyring entry after group change");
                for old_key in old_keys {
                    if old_key == new_key {
                        continue;
                    }
                    let Ok(Some(creds)) =
                        dispatch_vault_op(&secret_settings, old_key, VaultOp::Retrieve)
                    else {
                        continue;
                    };
                    // Never overwrite what is already under the new key: a
                    // different credential there stays, and so does the old
                    // one, so the user can pick.
                    match dispatch_vault_op(&secret_settings, new_key, VaultOp::Retrieve) {
                        Ok(Some(existing)) if !same_stored_credentials(&existing, &creds) => {
                            tracing::warn!(
                                %new_key,
                                %old_key,
                                "Keyring entry not moved: the new key already holds a different credential"
                            );
                            break;
                        }
                        Ok(Some(_)) => {}
                        Ok(None) => {
                            if let Err(e) =
                                dispatch_vault_op(&secret_settings, new_key, VaultOp::Store(&creds))
                            {
                                tracing::error!(
                                    %new_key,
                                    error = %e,
                                    "Failed to store keyring entry under new group path"
                                );
                                break;
                            }
                        }
                        Err(e) => {
                            tracing::error!(
                                %new_key,
                                error = %e,
                                "Keyring entry not moved: the new key could not be read"
                            );
                            break;
                        }
                    }
                    if !old_key_in_use.contains(old_key) {
                        let _ = dispatch_vault_op(&secret_settings, old_key, VaultOp::Delete);
                    }
                    break;
                }
            }
            Ok::<(), String>(())
        },
        |result: Result<(), String>| {
            if let Err(e) = result {
                tracing::error!(error = %e, "Failed to migrate keyring entries after group change");
            }
        },
    );
}

/// Migrates KDBX entry paths for a renamed or re-parented group.
fn migrate_keepass_entries_on_group_change(
    settings: &rustconn_core::config::AppSettings,
    old_groups: &[rustconn_core::models::ConnectionGroup],
    new_groups: &[rustconn_core::models::ConnectionGroup],
    connections: &[rustconn_core::models::Connection],
    changed_group_id: uuid::Uuid,
    profile: Option<uuid::Uuid>,
) {
    // Collect all group IDs in the subtree rooted at changed_group_id
    let affected_group_ids =
        rustconn_core::models::collect_descendant_group_ids(changed_group_id, new_groups);

    // Build rename jobs: (database, old_key, new_key). Each entry is renamed
    // inside the database it lives in (issue #411); an entry whose database
    // the move changed is copied across instead — see `push_rename`.
    let mut rename_pairs: Vec<(std::path::PathBuf, String, String)> = Vec::new();
    // Entries whose database the change moved, copied across like an edit
    // does (`move_kdbx_entry_between`).
    let mut cross_moves: Vec<KdbxCrossMove> = Vec::new();
    // Each group owns its profile, even if no connection uses that profile.
    for group in new_groups {
        if affected_group_ids.contains(&group.id)
            && rustconn_core::secret::resolve_group_secret_backend(Some(group.id), old_groups)
                == profile
        {
            if let Some(job) = group_cross_move(settings, old_groups, new_groups, group) {
                cross_moves.push(job);
            } else if let Some(job) = group_rename(settings, old_groups, new_groups, group) {
                rename_pairs.push(job);
            }
        }
    }
    let mut push_rename = |old_db: Option<std::path::PathBuf>,
                           new_db: Option<std::path::PathBuf>,
                           old_key: String,
                           new_key: String,
                           username: String,
                           url: Option<String>| {
        let Some(db) = old_db else {
            return;
        };
        if new_db.as_ref() != Some(&db) {
            if let Some(to) = new_db {
                cross_moves.push(KdbxCrossMove {
                    from: db,
                    to,
                    old_key,
                    new_key,
                    username,
                    url,
                });
            } else {
                tracing::warn!(%old_key, "KeePass entry left in place: no database after the group change");
            }
            return;
        }
        rename_pairs.push((db, old_key, new_key));
    };

    // 2. Migrate connection credentials
    for conn in connections {
        if conn.password_source != rustconn_core::models::PasswordSource::Vault {
            continue;
        }
        let Some(group_id) = conn.group_id else {
            continue;
        };
        if !affected_group_ids.contains(&group_id) {
            continue;
        }

        let old_path = rustconn_core::secret::KeePassHierarchy::build_entry_path(conn, old_groups);
        let new_path = rustconn_core::secret::KeePassHierarchy::build_entry_path(conn, new_groups);

        if old_path != new_path {
            let protocol_str = conn.protocol_config.protocol_type().as_str().to_lowercase();
            let old_key = format!("{old_path} ({protocol_str})");
            let new_key = format!("{new_path} ({protocol_str})");
            let url = format!("{protocol_str}://{}", conn.host);
            push_rename(
                kdbx_path_for_connection(settings, conn, old_groups),
                kdbx_path_for_connection(settings, conn, new_groups),
                old_key,
                new_key,
                conn.username.clone().unwrap_or_default(),
                Some(url),
            );
        }
    }

    if rename_pairs.is_empty() && cross_moves.is_empty() {
        return;
    }

    let secrets = settings_for_profile(settings, profile).secrets.clone();

    crate::utils::spawn_blocking_with_callback(
        move || {
            let mut errors = Vec::new();

            for (kdbx, old_key, new_key) in &rename_pairs {
                tracing::info!(%old_key, %new_key, "Migrating KeePass entry after group change");
                if let Err(e) = rename_kdbx_entry_if_present(&secrets, kdbx, old_key, new_key) {
                    errors.push(format!("{old_key} → {new_key}: {e}"));
                }
            }
            // Shown to the user: a password left in a database the connection
            // no longer reads must not disappear silently.
            let mut shown = Vec::new();
            for m in &cross_moves {
                let store = rustconn_core::secret::KdbxEntryStore::new(
                    &secrets,
                    &m.username,
                    m.url.clone(),
                );
                if let Err(e) = move_kdbx_entry_between(
                    &store,
                    &m.from,
                    &m.to,
                    &m.old_key,
                    &m.new_key,
                    secrets.kdbx_read_only,
                ) {
                    shown.push(e);
                }
            }

            (errors, shown)
        },
        |(errors, shown): (Vec<String>, Vec<String>)| {
            if !errors.is_empty() {
                tracing::error!(error = %errors.join("; "), "Failed to migrate vault entries after group change");
            }
            if let Some(first) = shown.first() {
                crate::toast::show_warning_toast_on_active_window(first);
            }
        },
    );
}

/// Saves a secret variable value to the configured vault backend.
///
/// Respects `preferred_backend` from secret settings, using the same
/// backend selection logic as connection passwords. Password is taken
/// as `&SecretString` so plaintext copies do not leak via call-site
/// `String`s.
///
/// # Errors
///
/// Returns an error string if the configured backend is unreachable, the
/// KeePass database cannot be written to, or no fallback backend is
/// available when the primary backend fails.
pub fn save_variable_to_vault(
    settings: &rustconn_core::config::SecretSettings,
    var_name: &str,
    password: &secrecy::SecretString,
) -> Result<(), String> {
    save_secret_by_key(
        settings,
        &rustconn_core::variable_secret_key(var_name),
        var_name,
        password,
    )
}

/// Saves one secret under a flat vault key, in the backend the settings prefer.
///
/// The body of [`save_variable_to_vault`], shared with the SPA keys (F-08):
/// KDBX gets the key as an entry name, every other backend as its flat lookup
/// key. `label` is only for logs and must not be the secret.
///
/// # Errors
///
/// Returns an error string if the configured backend is unreachable, the
/// KeePass database cannot be written to, or no fallback backend is
/// available when the primary backend fails.
fn save_secret_by_key(
    settings: &rustconn_core::config::SecretSettings,
    lookup_key: &str,
    var_name: &str,
    password: &secrecy::SecretString,
) -> Result<(), String> {
    use rustconn_core::config::SecretBackendType;

    let backend_type = select_backend_for_load(settings);

    tracing::debug!(?backend_type, var_name, "Saving secret variable to vault");

    let creds = rustconn_core::models::Credentials {
        username: None,
        password: Some(password.clone()),
        domain: None,
    };

    match backend_type {
        SecretBackendType::KdbxFile | SecretBackendType::KeePassXc => {
            if let Some(kdbx_path) = settings.kdbx_path.as_ref() {
                let key_file = settings.kdbx_key_file.clone();
                let kdbx = std::path::Path::new(kdbx_path);
                let key = key_file.as_ref().map(std::path::Path::new);
                // No intermediate plaintext at all now that the callee takes a
                // `&SecretString`: this call is synchronous, so the caller's secret
                // can simply be borrowed. It used to copy into a `Zeroizing<String>`
                // because the signature asked for `&str`.
                let result = rustconn_core::secret::KeePassStatus::save_password_to_kdbx(
                    kdbx,
                    settings.kdbx_password.as_ref(),
                    key,
                    lookup_key,
                    "",
                    password,
                    None,
                    settings.kdbx_yubikey_slot.as_deref(),
                    settings.kdbx_read_only,
                );

                match result {
                    Ok(()) => Ok(()),
                    // Read-only is the user's refusal, not an outage: writing the
                    // keyring instead would violate it and leave a copy that
                    // shadows the database's own value.
                    Err(e @ rustconn_core::error::SecretError::ReadOnly(_)) => Err(format!("{e}")),
                    // If KeePass save failed and fallback is enabled, try LibSecret
                    Err(_) if settings.enable_fallback => {
                        tracing::info!(var_name, "KeePass save failed, falling back to LibSecret");
                        dispatch_vault_op(settings, lookup_key, VaultOp::Store(&creds))?;
                        Ok(())
                    }
                    Err(e) => Err(format!("{e}")),
                }
            } else if settings.enable_fallback {
                tracing::info!(
                    var_name,
                    "KeePass not configured, falling back to LibSecret"
                );
                dispatch_vault_op(settings, lookup_key, VaultOp::Store(&creds))?;
                Ok(())
            } else {
                Err("KeePass enabled but no database file configured".to_string())
            }
        }
        _ => {
            dispatch_vault_op(settings, lookup_key, VaultOp::Store(&creds))?;
            Ok(())
        }
    }
}

/// Loads a secret variable value from the configured vault backend,
/// optionally using a custom KeePass entry path or vault entry name.
///
/// When `kdbx_entry_path` is `Some(path)`, the KeePass backend looks up
/// the entry at that exact path (the function prepends `RustConn/` prefix
/// is NOT added — the path is used as-is for direct entry lookup).
/// This allows referencing existing entries in the user's KeePass database.
///
/// When `vault_entry_name` is `Some(name)`, non-KeePass backends
/// (Bitwarden, 1Password, Passbolt, Pass) search for an existing entry
/// by exact name instead of the default `rustconn/var/{name}` key.
/// This allows reusing credentials already stored in the vault.
pub fn load_variable_from_vault_with_path(
    settings: &rustconn_core::config::SecretSettings,
    var_name: &str,
    kdbx_entry_path: Option<&str>,
    vault_entry_name: Option<&str>,
) -> Result<Option<zeroize::Zeroizing<String>>, String> {
    load_secret_with_key(
        settings,
        var_name,
        &rustconn_core::variable_secret_key(var_name),
        kdbx_entry_path,
        vault_entry_name,
    )
}

/// The body of [`load_variable_from_vault_with_path`] for any default flat key;
/// the SPA keys (F-08) call it with no custom entry path or name.
fn load_secret_with_key(
    settings: &rustconn_core::config::SecretSettings,
    var_name: &str,
    default_key: &str,
    kdbx_entry_path: Option<&str>,
    vault_entry_name: Option<&str>,
) -> Result<Option<zeroize::Zeroizing<String>>, String> {
    use rustconn_core::config::SecretBackendType;
    use secrecy::ExposeSecret;

    // Filter out empty/whitespace-only custom paths — treat them as "no custom path".
    let effective_custom_path = kdbx_entry_path.filter(|p| !p.trim().is_empty());
    let lookup_key = effective_custom_path.unwrap_or(default_key);
    let backend_type = select_backend_for_load(settings);

    tracing::debug!(
        ?backend_type,
        var_name,
        lookup_key,
        "Loading secret variable from vault"
    );

    match backend_type {
        SecretBackendType::KdbxFile | SecretBackendType::KeePassXc => {
            if let Some(kdbx_path) = settings.kdbx_path.as_ref() {
                let key_file = settings.kdbx_key_file.clone();
                let kdbx = std::path::Path::new(kdbx_path);
                let key = key_file.as_ref().map(std::path::Path::new);

                // Custom path → exact lookup (no RustConn/ prefix, no fallbacks)
                // Default path → standard lookup with RustConn/ prefix and fallbacks
                let kdbx_result = if effective_custom_path.is_some() {
                    rustconn_core::secret::KeePassStatus::get_password_from_kdbx_exact(
                        kdbx,
                        settings.kdbx_password.as_ref(),
                        key,
                        lookup_key,
                        settings.kdbx_yubikey_slot.as_deref(),
                    )
                } else {
                    rustconn_core::secret::KeePassStatus::get_password_from_kdbx_with_key(
                        kdbx,
                        settings.kdbx_password.as_ref(),
                        key,
                        lookup_key,
                        None,
                        settings.kdbx_yubikey_slot.as_deref(),
                    )
                }
                .map(|opt| opt.map(|s| zeroize::Zeroizing::new(s.expose_secret().to_string())))
                .map_err(|e| format!("{e}"));

                // If KeePass returned Ok(None) or Err and fallback is enabled,
                // try LibSecret as a fallback (the variable may have been saved
                // there via the "Variable Not Configured" dialog).
                match &kdbx_result {
                    Ok(Some(_)) => kdbx_result,
                    Ok(None) | Err(_) if settings.enable_fallback => {
                        tracing::debug!(
                            var_name,
                            "KeePass lookup returned nothing, trying LibSecret fallback"
                        );
                        let fallback = dispatch_vault_op(settings, default_key, VaultOp::Retrieve);
                        match fallback {
                            Ok(Some(creds)) if creds.expose_password().is_some() => Ok(creds
                                .expose_password()
                                .map(|p| zeroize::Zeroizing::new(p.to_string()))),
                            _ => kdbx_result,
                        }
                    }
                    _ => kdbx_result,
                }
            } else {
                Err("KeePass enabled but no database file configured".to_string())
            }
        }
        _ => {
            // For non-KeePass backends: if vault_entry_name is set, search by
            // exact name in the vault (Bitwarden, 1Password, etc.) instead of
            // the default rustconn/var/{name} key.
            let effective_entry_name = vault_entry_name.filter(|n| !n.trim().is_empty());

            if let Some(entry_name) = effective_entry_name {
                // Direct lookup by exact vault entry name
                retrieve_by_vault_entry_name(settings, entry_name)
            } else {
                let creds = dispatch_vault_op(settings, default_key, VaultOp::Retrieve)?;
                Ok(creds.and_then(|c| {
                    c.expose_password()
                        .map(|p| zeroize::Zeroizing::new(p.to_string()))
                }))
            }
        }
    }
}

/// Retrieves a password from a vault entry matched by exact name.
///
/// Used when a variable has a custom `vault_entry_name` — searches
/// for an existing entry in Bitwarden/1Password/Passbolt/Pass by
/// its exact name (without `RustConn:` prefix or `rustconn/var/` key).
///
/// # Errors
/// Returns an error string if vault operations fail or time out.
fn retrieve_by_vault_entry_name(
    settings: &rustconn_core::config::SecretSettings,
    entry_name: &str,
) -> Result<Option<zeroize::Zeroizing<String>>, String> {
    use rustconn_core::config::SecretBackendType;
    use rustconn_core::secret::SecretBackend;
    use secrecy::ExposeSecret;

    let backend_type = select_backend_for_load(settings);
    // The Bitwarden arm below opens with `auto_unlock`, which is itself allowed
    // 30 s elsewhere in this module, and then runs a `bw list items` on top of it.
    // Ten seconds could not cover the first step alone.
    let budget = vault_op_timeout(backend_type);

    crate::async_utils::with_runtime(|rt| {
        rt.block_on(async {
            tokio::time::timeout(budget, async {
                match backend_type {
                    SecretBackendType::Bitwarden => {
                        let bw = rustconn_core::secret::auto_unlock(settings)
                            .await
                            .map_err(|e| format!("{e}"))?;
                        let password = bw
                            .find_password_by_exact_name(entry_name)
                            .await
                            .map_err(|e| format!("{e}"))?;
                        Ok(
                            password
                                .map(|p| zeroize::Zeroizing::new(p.expose_secret().to_string())),
                        )
                    }
                    SecretBackendType::OnePassword => {
                        // 1Password: use `op item get "{name}" --fields password`
                        let backend =
                            rustconn_core::secret::OnePasswordBackend::from_secret_settings(
                                settings,
                            );
                        let creds = backend
                            .retrieve(entry_name)
                            .await
                            .map_err(|e| format!("{e}"))?;
                        Ok(creds.and_then(|c| {
                            c.expose_password()
                                .map(|p| zeroize::Zeroizing::new(p.to_string()))
                        }))
                    }
                    SecretBackendType::Pass => {
                        // Pass: entry_name is the pass path (e.g. "work/ad-creds")
                        let backend =
                            rustconn_core::secret::PassBackend::from_secret_settings(settings);
                        let creds = backend
                            .retrieve(entry_name)
                            .await
                            .map_err(|e| format!("{e}"))?;
                        Ok(creds.and_then(|c| {
                            c.expose_password()
                                .map(|p| zeroize::Zeroizing::new(p.to_string()))
                        }))
                    }
                    SecretBackendType::Passbolt => {
                        let backend =
                            rustconn_core::secret::PassboltBackend::from_secret_settings(settings);
                        let creds = backend
                            .retrieve(entry_name)
                            .await
                            .map_err(|e| format!("{e}"))?;
                        Ok(creds.and_then(|c| {
                            c.expose_password()
                                .map(|p| zeroize::Zeroizing::new(p.to_string()))
                        }))
                    }
                    SecretBackendType::ProtonPass => {
                        // Proton Pass: entry_name is the item title in the
                        // RustConn vault (or any vault, with root search on).
                        let backend =
                            rustconn_core::secret::ProtonPassBackend::from_secret_settings(
                                settings,
                            );
                        let creds = backend
                            .retrieve(entry_name)
                            .await
                            .map_err(|e| format!("{e}"))?;
                        Ok(creds.and_then(|c| {
                            c.expose_password()
                                .map(|p| zeroize::Zeroizing::new(p.to_string()))
                        }))
                    }
                    #[cfg(target_os = "macos")]
                    SecretBackendType::MacOsKeychain => {
                        let backend = rustconn_core::secret::MacOsKeychainBackend::new();
                        let creds = backend
                            .retrieve(entry_name)
                            .await
                            .map_err(|e| format!("{e}"))?;
                        Ok(creds.and_then(|c| {
                            c.expose_password()
                                .map(|p| zeroize::Zeroizing::new(p.to_string()))
                        }))
                    }
                    SecretBackendType::EncryptedFile => {
                        // Application-managed encrypted file: retrieve by the
                        // flat entry name (same key scheme as the other
                        // app-managed backends).
                        let backend = rustconn_core::secret::EncryptedFileBackend::new();
                        let creds = backend
                            .retrieve(entry_name)
                            .await
                            .map_err(|e| format!("{e}"))?;
                        Ok(creds.and_then(|c| {
                            c.expose_password()
                                .map(|p| zeroize::Zeroizing::new(p.to_string()))
                        }))
                    }
                    SecretBackendType::PortableEncryptedFile => {
                        // Passphrase-based portable file: needs the session
                        // passphrase from settings to unlock.
                        let backend = portable_backend_from_settings(settings);
                        let creds = backend
                            .retrieve(entry_name)
                            .await
                            .map_err(|e| format!("{e}"))?;
                        Ok(creds.and_then(|c| {
                            c.expose_password()
                                .map(|p| zeroize::Zeroizing::new(p.to_string()))
                        }))
                    }
                    _ => {
                        // System keyring — lookup by entry_name as attribute.
                        // macOS uses the Keychain; LibSecretBackend (oo7) is
                        // not compiled there (R10.1, R10.2).
                        #[cfg(target_os = "macos")]
                        let backend = rustconn_core::secret::MacOsKeychainBackend::new();
                        #[cfg(not(target_os = "macos"))]
                        let backend = rustconn_core::secret::LibSecretBackend::new("rustconn");
                        let creds = backend
                            .retrieve(entry_name)
                            .await
                            .map_err(|e| format!("{e}"))?;
                        Ok(creds.and_then(|c| {
                            c.expose_password()
                                .map(|p| zeroize::Zeroizing::new(p.to_string()))
                        }))
                    }
                }
            })
            .await
            .map_err(|_| vault_op_timed_out("retrieve by entry name", budget))?
        })
    })?
}

/// Session cache of resolved secret global variables, keyed by variable name.
///
/// A secret global variable's value lives in the vault, so every connect that
/// substitutes one used to pay a full vault read for it — and a single SSH
/// connect reads the globals two to three times (the ASK scan, the launch
/// substitution, and the reconnect path), each a fresh blocking lookup on the
/// GTK main thread (issue, P1). This caches the resolved `Zeroizing` value
/// for [`GLOBAL_SECRET_TTL`] so the second and third reads of one connect, and
/// a reconnect within the window, cost nothing.
///
/// It mirrors the per-connection credential cache in `crate::state`: same 300 s
/// window, same `Instant` clock, same "a secret in memory for the session is
/// the accepted cost of not asking the vault every time". A miss is not a
/// value here; it is remembered separately and for a minute only
/// ([`GLOBAL_SECRET_MISSES`]). The entry is wiped on drop (`Zeroizing`), and
/// [`invalidate_global_secret_cache`] clears it whenever the variables are
/// saved, so an edited secret is never served stale.
static GLOBAL_SECRET_CACHE: std::sync::OnceLock<
    std::sync::Mutex<
        std::collections::HashMap<String, (zeroize::Zeroizing<String>, std::time::Instant)>,
    >,
> = std::sync::OnceLock::new();

/// How long a resolved secret global variable is trusted before re-reading it
/// from the vault.
///
/// 300 s, the same window as the per-connection credential cache — long enough
/// that the two-to-three reads of one connect and a quick reconnect are served
/// from memory, short enough that a secret rotated in the vault is picked up
/// within five minutes without a restart.
const GLOBAL_SECRET_TTL: std::time::Duration = std::time::Duration::from_secs(300);

fn global_secret_cache() -> &'static std::sync::Mutex<
    std::collections::HashMap<String, (zeroize::Zeroizing<String>, std::time::Instant)>,
> {
    GLOBAL_SECRET_CACHE.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

/// Names a vault read came back empty or failed for, with the time of that
/// read.
///
/// A miss is not a cache entry (the next connect may find a secret that was
/// added meanwhile), but a connect that reads its secrets on a worker thread
/// first (issue #516, [`prefetch_global_secrets`]) must not find the same
/// secret missing again when it re-enters, or it would prefetch forever, and
/// the synchronous read behind it must not go back to the vault on the main
/// thread for a secret that was just found absent. So a miss is remembered for
/// [`GLOBAL_SECRET_MISS_TTL`] and read as "tried, nothing". It is cleared with
/// the cache by [`invalidate_global_secret_cache`], and on its own by
/// [`forget_global_secret_misses`] when the vault may answer differently.
static GLOBAL_SECRET_MISSES: std::sync::OnceLock<
    std::sync::Mutex<std::collections::HashMap<String, std::time::Instant>>,
> = std::sync::OnceLock::new();

/// How long a missing or unreadable secret is not looked up again.
///
/// 60 s: long enough to cover the prefetch and the connect that follows it,
/// and a cluster started together; short enough that a secret added to the
/// vault by hand is found by the next connect a minute later. It also stops a
/// failing vault (a locked database, a YubiKey that was not touched) from
/// being asked once per connect.
const GLOBAL_SECRET_MISS_TTL: std::time::Duration = std::time::Duration::from_mins(1);

fn global_secret_misses()
-> &'static std::sync::Mutex<std::collections::HashMap<String, std::time::Instant>> {
    GLOBAL_SECRET_MISSES.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

fn recently_missed_global_secret(var_name: &str) -> bool {
    let guard = global_secret_misses()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    guard
        .get(var_name)
        .is_some_and(|at| at.elapsed() < GLOBAL_SECRET_MISS_TTL)
}

fn note_global_secret_miss(var_name: &str) {
    let mut guard = global_secret_misses()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    guard.insert(var_name.to_string(), std::time::Instant::now());
}

/// Reads a fresh (unexpired) cached secret for `var_name`, if any.
fn cached_global_secret(var_name: &str) -> Option<zeroize::Zeroizing<String>> {
    let guard = global_secret_cache()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    guard.get(var_name).and_then(|(value, at)| {
        if at.elapsed() < GLOBAL_SECRET_TTL {
            Some(value.clone())
        } else {
            None
        }
    })
}

/// Stores a freshly resolved secret for `var_name`.
fn store_global_secret(var_name: &str, value: &zeroize::Zeroizing<String>) {
    let mut guard = global_secret_cache()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    guard.insert(
        var_name.to_string(),
        (value.clone(), std::time::Instant::now()),
    );
}

/// Clears the resolved-secret cache for every global variable.
///
/// Call this whenever the global variables are saved: a secret value may have
/// changed in the vault, so a cached copy must not be served afterwards. Clears
/// the whole map rather than one name because a save rewrites the whole set and
/// the cost of re-reading on the next connect is one vault lookup.
pub fn invalidate_global_secret_cache() {
    let mut guard = global_secret_cache()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    guard.clear();
    forget_global_secret_misses();
}

/// Forgets every remembered miss ([`GLOBAL_SECRET_MISSES`]) and keeps the
/// cached values.
///
/// Call it when the vault may now answer what it could not a minute ago: it
/// was unlocked (a KeePass password or a portable passphrase entered for a
/// connect, the KeePass password read from the keyring at startup, Bitwarden
/// unlocked at startup) or Settings were saved (a KeePass password or key file,
/// a Bitwarden unlock in Settings, another backend). A miss recorded while the
/// vault was locked would otherwise leave the next connect with an empty secret
/// for up to [`GLOBAL_SECRET_MISS_TTL`].
pub fn forget_global_secret_misses() {
    global_secret_misses()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clear();
}

/// Reads one secret global variable: from the session cache, else from the
/// vault (and then into the cache). `None` for a miss or a failed read, which
/// is remembered briefly ([`GLOBAL_SECRET_MISSES`]) but not cached as a value.
fn read_secret_variable(
    secrets: &rustconn_core::config::SecretSettings,
    var: &rustconn_core::Variable,
) -> Option<zeroize::Zeroizing<String>> {
    // Serve from the session cache first: the repeated reads of one connect,
    // and a reconnect within the TTL, must not re-hit the vault (P1).
    if let Some(cached) = cached_global_secret(&var.name) {
        return Some(cached);
    }
    if recently_missed_global_secret(&var.name) {
        return None;
    }
    match load_variable_from_vault_with_path(
        secrets,
        &var.name,
        var.kdbx_entry_path.as_deref(),
        var.vault_entry_name.as_deref(),
    ) {
        Ok(Some(pwd)) => {
            store_global_secret(&var.name, &pwd);
            Some(pwd)
        }
        Ok(None) => {
            tracing::debug!(var_name = %var.name, "No secret found in vault for variable");
            note_global_secret_miss(&var.name);
            None
        }
        Err(e) => {
            tracing::warn!(var_name = %var.name, error = %e, "Failed to load secret variable from vault");
            note_global_secret_miss(&var.name);
            None
        }
    }
}

/// Returns the global variables, with the secrets that `wanted` names restored
/// from the vault.
///
/// Non-secret variables are returned as-is. A secret variable with an empty
/// value is read from the configured vault backend, through the session cache
/// ([`GLOBAL_SECRET_CACHE`]), only when its name is in `wanted`; every other
/// secret keeps its empty value and costs no vault read (issue #516: with
/// KeePass each read is a `keepassxc-cli` run that pays the database's key
/// derivation). Vault load failures are logged but do not prevent other
/// variables from being returned.
///
/// A secret that was read can itself reference another variable
/// (`${OTHER}`), which `VariableManager` expands. Those names are added to
/// `wanted` and read as well, until no new secret is reached; each variable is
/// read once, so a cycle ends.
///
/// When a variable has a custom `kdbx_entry_path`, that path is used
/// for KeePass lookup instead of the default `rustconn/var/{name}`.
pub fn resolve_global_variables_for(
    settings: &rustconn_core::config::AppSettings,
    wanted: &std::collections::BTreeSet<String>,
) -> Vec<rustconn_core::Variable> {
    resolve_variables_for(
        &settings.secrets,
        settings.global_variables.clone(),
        wanted.clone(),
    )
}

fn resolve_variables_for(
    secrets: &rustconn_core::config::SecretSettings,
    mut vars: Vec<rustconn_core::Variable>,
    mut wanted: std::collections::BTreeSet<String>,
) -> Vec<rustconn_core::Variable> {
    use zeroize::Zeroize;

    let mut read = vec![false; vars.len()];
    loop {
        let mut progressed = false;
        for (index, var) in vars.iter_mut().enumerate() {
            if read[index]
                || !(var.is_secret && var.value.is_empty())
                || !wanted.contains(&var.name)
            {
                continue;
            }
            read[index] = true;
            progressed = true;
            if let Some(pwd) = read_secret_variable(secrets, var) {
                wanted.extend(rustconn_core::variables::extract_variable_names(&pwd));
                // Zeroize the previous value before overwriting — clone_from
                // frees the old buffer via the allocator (no zeroize), so a
                // stale secret could linger in freed heap memory.
                var.value.zeroize();
                var.value.clone_from(&pwd);
            }
        }
        if !progressed {
            break;
        }
    }
    vars
}

/// The secret global variables in `wanted` that a synchronous
/// [`resolve_global_variables_for`] would still have to read from the vault:
/// secret, empty, neither cached nor recently found missing.
///
/// Only the names `wanted` lists are checked. A name a secret's value adds is
/// read by the same prefetch and cached with it, so it is not missing once
/// its parent is cached.
#[must_use]
pub fn missing_global_secrets(
    settings: &rustconn_core::config::AppSettings,
    wanted: &std::collections::BTreeSet<String>,
) -> std::collections::BTreeSet<String> {
    settings
        .global_variables
        .iter()
        .filter(|v| v.is_secret && v.value.is_empty() && wanted.contains(&v.name))
        .filter(|v| {
            cached_global_secret(&v.name).is_none() && !recently_missed_global_secret(&v.name)
        })
        .map(|v| v.name.clone())
        .collect()
}

/// A snapshot of what [`prefetch_global_secrets`] reads, owned so it can move
/// to a worker thread.
pub struct GlobalSecretPrefetch {
    secrets: rustconn_core::config::SecretSettings,
    variables: Vec<rustconn_core::Variable>,
    wanted: std::collections::BTreeSet<String>,
}

impl GlobalSecretPrefetch {
    /// Captures the settings the read needs: the vault settings and the
    /// variable definitions (a secret's value is empty until it is read).
    #[must_use]
    pub fn new(
        settings: &rustconn_core::config::AppSettings,
        missing: std::collections::BTreeSet<String>,
    ) -> Self {
        Self {
            secrets: settings.secrets.clone(),
            variables: settings.global_variables.clone(),
            wanted: missing,
        }
    }

    /// The same read limited to `names`: the part no prefetch already in
    /// flight reads, so a shared secret is read once.
    #[must_use]
    pub fn restricted_to(mut self, names: &std::collections::BTreeSet<String>) -> Self {
        self.wanted.retain(|name| names.contains(name));
        self
    }
}

/// Reads the secrets of `job` from the vault into the session cache, so the
/// synchronous [`resolve_global_variables_for`] that follows is answered from
/// memory. Blocking: run it on a worker thread. The values stay in the cache
/// (`Zeroizing`) and are not returned.
pub fn prefetch_global_secrets(job: GlobalSecretPrefetch) {
    let GlobalSecretPrefetch {
        secrets,
        variables,
        wanted,
    } = job;
    drop(resolve_variables_for(&secrets, variables, wanted));
}

/// Deletes a connection's vault credentials from the configured backend.
///
/// For KeePass backends, deletes the hierarchical entry. For flat backends,
/// every key format from [`vault_keys_for_connection`] is deleted so that
/// entries written by earlier releases do not survive the connection.
///
/// This runs on permanent deletion — either when the undo window for a deleted
/// connection closes, or when the trash is emptied — never on the soft-delete
/// itself, so that Undo restores a connection with its password intact.
fn delete_vault_credential(
    settings: &rustconn_core::config::AppSettings,
    groups: &[rustconn_core::models::ConnectionGroup],
    connection: &rustconn_core::models::Connection,
) -> Result<(), String> {
    use rustconn_core::config::SecretBackendType;
    let settings = connection_store(settings, groups, connection);
    let protocol_str = connection
        .protocol_config
        .protocol_type()
        .as_str()
        .to_lowercase();
    let backend_type = select_backend_for_load(&settings.secrets);

    tracing::debug!(
        ?backend_type,
        connection_name = %connection.name,
        protocol = %protocol_str,
        "Deleting vault credential for connection"
    );

    match backend_type {
        SecretBackendType::KdbxFile | SecretBackendType::KeePassXc => {
            if let Some(kdbx_path) = settings.secrets.kdbx_path.as_ref() {
                // Built by the same helper the Trash guard compares with.
                let full_entry_path = kdbx_connection_entry(groups, connection, &protocol_str);
                let key_file = settings.secrets.kdbx_key_file.clone();
                let kdbx = std::path::Path::new(kdbx_path);
                let key = key_file.as_ref().map(std::path::Path::new);
                // Actually remove the entry via keepassxc-cli (previously this
                // only overwrote it with an empty password as a best-effort,
                // leaving the entry behind in the database).
                rustconn_core::secret::KeePassStatus::delete_entry_from_kdbx(
                    kdbx,
                    settings.secrets.kdbx_password.as_ref(),
                    key,
                    &full_entry_path,
                    settings.secrets.kdbx_yubikey_slot.as_deref(),
                    settings.secrets.kdbx_read_only,
                )
                .map_err(|e| format!("{e}"))
            } else {
                Ok(()) // No KDBX configured, nothing to clean
            }
        }
        _ => {
            // Delete every key format this connection may have been stored
            // under. Best-effort per key: a backend that does not hold one of
            // the legacy keys must not abort cleanup of the others, but a
            // failure on the primary key is still reported.
            let keys = vault_keys_for_connection(groups, connection, &protocol_str, backend_type);
            let mut primary_result = Ok(());
            for (index, key) in keys.iter().enumerate() {
                let result = dispatch_vault_op(&settings.secrets, key, VaultOp::Delete).map(|_| ());
                if let Err(ref e) = result {
                    tracing::debug!(
                        lookup_key = %key,
                        error = %e,
                        "Vault credential delete failed for one key format"
                    );
                }
                if index == 0 {
                    primary_result = result;
                }
            }
            primary_result
        }
    }
}

/// The vault side of the SPA keys (F-08): one entry per key, flat key
/// `rustconn/spa/{id}/{kind}` (see [`rustconn_core::connection::spa_vault`]).
///
/// KDBX takes the key as an entry name like a secret variable does, in the
/// global database: the per-connection database override is not consulted.
pub struct VaultSpaKeyStore<'a>(pub &'a rustconn_core::config::SecretSettings);

impl rustconn_core::connection::spa_vault::SpaKeyStore for VaultSpaKeyStore<'_> {
    fn store(&self, key: &str, value: &secrecy::SecretString) -> Result<(), String> {
        save_secret_by_key(self.0, key, "spa-key", value)
    }

    fn load(&self, key: &str) -> Result<Option<secrecy::SecretString>, String> {
        load_secret_with_key(self.0, "spa-key", key, None, None)
            .map(|found| found.map(|z| secrecy::SecretString::from(z.as_str().to_owned())))
    }

    fn delete(&self, key: &str) -> Result<(), String> {
        use rustconn_core::config::SecretBackendType;

        match select_backend_for_load(self.0) {
            SecretBackendType::KdbxFile | SecretBackendType::KeePassXc => {
                self.0.kdbx_path.as_ref().map_or(Ok(()), |kdbx_path| {
                    rustconn_core::secret::KeePassStatus::delete_entry_from_kdbx(
                        std::path::Path::new(kdbx_path),
                        self.0.kdbx_password.as_ref(),
                        self.0.kdbx_key_file.as_deref().map(std::path::Path::new),
                        &format!("RustConn/{key}"),
                        self.0.kdbx_yubikey_slot.as_deref(),
                        self.0.kdbx_read_only,
                    )
                    .map_err(|e| format!("{e}"))
                })
            }
            _ => dispatch_vault_op(self.0, key, VaultOp::Delete).map(|_| ()),
        }
    }
}

/// Moves plaintext SPA keys of all connections into the vault (F-08).
///
/// Runs a moment later on the main loop (so the caller may still hold a state
/// borrow), reads the vault on a worker thread, then clears the file copies
/// that were confirmed. A key the vault refused (locked, missing, read-only)
/// stays in the file and a warning toast says so; the next start or save
/// retries. One run at a time.
pub fn schedule_spa_key_move(state: &crate::state::SharedAppState) {
    static RUNNING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    let state = state.clone();
    gtk4::glib::idle_add_local_once(move || {
        let (pending, secrets) = {
            let Ok(mut st) = state.try_borrow_mut() else {
                return;
            };
            (
                st.connection_manager()
                    .connections_with_plaintext_spa_keys(),
                st.settings().secrets.clone(),
            )
        };
        if pending.is_empty() || RUNNING.swap(true, std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        crate::utils::spawn_blocking_with_callback(
            move || {
                rustconn_core::connection::spa_vault::move_keys_to_vault(
                    &pending,
                    &VaultSpaKeyStore(&secrets),
                )
            },
            move |report| {
                RUNNING.store(false, std::sync::atomic::Ordering::SeqCst);
                for (id, why) in &report.failed {
                    tracing::warn!(connection_id = %id, reason = %why, "SPA key stays in connections.toml");
                }
                if let Ok(mut st) = state.try_borrow_mut() {
                    match st.connection_manager().apply_spa_vault_move(&report.moved) {
                        Ok(0) => {}
                        Ok(n) => {
                            tracing::info!(connections = n, "SPA keys moved to the vault");
                            crate::toast::show_info_toast_on_active_window(&crate::i18n::i18n(
                                "SPA keys moved to the secret store. connections.toml.pre-spa-vault.bak still holds them. It is deleted after the first successful SPA connection",
                            ));
                        }
                        Err(e) => tracing::error!(error = %e, "SPA keys stay in connections.toml"),
                    }
                }
                if !report.failed.is_empty() {
                    crate::toast::show_error_toast_on_active_window(&crate::i18n::i18n(
                        "SPA keys could not be moved to the vault and stay in the connection file",
                    ));
                }
            },
        );
    });
}

/// Removes the SPA key entries of a permanently deleted connection.
///
/// Only runs for a connection whose file says a key is in the vault, so a
/// connection without SPA costs no vault call. Best effort: a failure is logged.
fn delete_spa_keys(
    settings: &rustconn_core::config::AppSettings,
    connection: &rustconn_core::models::Connection,
) {
    use rustconn_core::connection::spa_vault::{VaultFlags, remove_spa_keys};

    let flags = VaultFlags::of(connection.spa_config.as_ref());
    if flags.is_empty() {
        return;
    }
    for error in remove_spa_keys(connection.id, flags, &VaultSpaKeyStore(&settings.secrets)) {
        tracing::warn!(
            connection_id = %connection.id,
            %error,
            "Could not delete an SPA key from the vault"
        );
    }
}

/// Removes the SPA entries an edit left behind (SPA switched off), after the
/// dialog saved. Runs on a worker thread; a failure is a toast, because the
/// entries stay in the vault with no flag pointing at them.
pub fn remove_orphaned_spa_keys(
    settings: &rustconn_core::config::AppSettings,
    old: &rustconn_core::models::Connection,
    new: &rustconn_core::models::Connection,
) {
    use rustconn_core::connection::spa_vault::{orphaned_after_edit, remove_spa_keys};

    let orphans = orphaned_after_edit(old, new);
    if orphans.is_empty() {
        return;
    }
    let secrets = settings.secrets.clone();
    let id = old.id;
    crate::utils::spawn_blocking_with_callback(
        move || remove_spa_keys(id, orphans, &VaultSpaKeyStore(&secrets)),
        move |errors| {
            for error in &errors {
                tracing::warn!(connection_id = %id, %error, "Could not remove an unused SPA key from the vault");
            }
            if !errors.is_empty() {
                crate::toast::show_error_toast_on_active_window(&crate::i18n::i18n(
                    "Unused SPA keys could not be removed from the vault",
                ));
            }
        },
    );
}

/// Copies the SPA vault entries of each `(original, copy)` pair to the copy's
/// id, after the copies exist (duplicate, group duplicate, paste).
///
/// Runs on a worker thread. A pair whose copy did not fully arrive has its
/// `*_key_in_vault` flags cleared again and a toast says so, so no connection
/// claims a key the vault lacks. Pairs without a vaulted SPA key cost nothing.
pub fn schedule_spa_key_copy(
    state: &crate::state::SharedAppState,
    pairs: Vec<(
        rustconn_core::models::Connection,
        rustconn_core::models::Connection,
    )>,
) {
    use rustconn_core::connection::spa_vault::{VaultFlags, copy_spa_keys};

    let pairs: Vec<_> = pairs
        .into_iter()
        .filter(|(from, _)| !VaultFlags::of(from.spa_config.as_ref()).is_empty())
        .collect();
    if pairs.is_empty() {
        return;
    }
    let state = state.clone();
    gtk4::glib::idle_add_local_once(move || {
        let Ok(st) = state.try_borrow() else {
            return;
        };
        let secrets = st.settings().secrets.clone();
        drop(st);
        crate::utils::spawn_blocking_with_callback(
            move || {
                let store = VaultSpaKeyStore(&secrets);
                pairs
                    .iter()
                    .filter_map(|(from, to)| {
                        let cfg = from.spa_config.as_ref()?;
                        let report = copy_spa_keys(from.id, cfg, to.id, &store);
                        (!report.missing.is_empty()).then_some((to.id, report))
                    })
                    .collect::<Vec<_>>()
            },
            move |failed| {
                if failed.is_empty() {
                    return;
                }
                for (id, report) in &failed {
                    for error in &report.failed {
                        tracing::warn!(connection_id = %id, %error, "SPA keys were not copied to the duplicate");
                    }
                    if let Ok(mut st) = state.try_borrow_mut()
                        && let Err(e) = st
                            .connection_manager()
                            .clear_spa_vault_flags(*id, report.missing)
                    {
                        tracing::error!(connection_id = %id, error = %e, "Could not clear the SPA key flags");
                    }
                }
                crate::toast::show_error_toast_on_active_window(&crate::i18n::i18n(
                    "SPA keys were not copied to the new connection; open it and enter them again",
                ));
            },
        );
    });
}

/// The KDBX entry `delete_vault_credential` removes for `connection`: the
/// full hierarchical path, `RustConn/` prefix included, plus the protocol
/// suffix — e.g. `"RustConn/Group/Name (rdp)"`, the format
/// `delete_entry_from_kdbx` (and the CLI) expect.
fn kdbx_connection_entry(
    groups: &[rustconn_core::models::ConnectionGroup],
    connection: &rustconn_core::models::Connection,
    protocol_str: &str,
) -> String {
    let entry_path = rustconn_core::secret::KeePassHierarchy::build_entry_path(connection, groups);
    format!("{entry_path} ({protocol_str})")
}

/// Every key `delete_vault_credential` removes for `connection` on
/// `backend_type`, the key the credential is stored under today first.
fn vault_keys_deleted_for(
    groups: &[rustconn_core::models::ConnectionGroup],
    connection: &rustconn_core::models::Connection,
    backend_type: rustconn_core::config::SecretBackendType,
) -> Vec<String> {
    use rustconn_core::config::SecretBackendType;

    let protocol_str = connection
        .protocol_config
        .protocol_type()
        .as_str()
        .to_lowercase();
    if matches!(
        backend_type,
        SecretBackendType::KeePassXc | SecretBackendType::KdbxFile
    ) {
        return vec![kdbx_connection_entry(groups, connection, &protocol_str)];
    }
    vault_keys_for_connection(groups, connection, &protocol_str, backend_type)
}

/// The key `connection`'s credential is stored under today: the first of the
/// keys `delete_vault_credential` would remove for it.
fn current_vault_key(
    groups: &[rustconn_core::models::ConnectionGroup],
    connection: &rustconn_core::models::Connection,
    backend_type: rustconn_core::config::SecretBackendType,
) -> Option<String> {
    vault_keys_deleted_for(groups, connection, backend_type)
        .into_iter()
        .next()
}

/// Finds a live connection whose credential would go with `trashed`'s if the
/// latter were deleted now.
///
/// A vault key is built from a connection's name, group path and protocol —
/// never from its id — so a trashed connection and a live one that agree on
/// those three resolve to the same entry. Group Sync produces exactly that
/// pair whenever it recreates a connection: the old copy goes to the Trash,
/// and the new one keeps the name and lands in the same group. Emptying the
/// Trash then deleted the live copy's password together with the old one's.
///
/// Each live connection's current key is compared with every key deleting
/// `trashed` removes, using the builders `delete_vault_credential` uses, so
/// `groups` must be the hierarchy that delete is called with. Any live
/// connection counts, whatever its password source: keeping a shared entry
/// costs an orphan at worst, deleting it costs a password.
///
/// A live vault connection that reads an entry chosen in the vault counts as
/// well when that entry may be in the trashed one's store: the entry is
/// named by an opaque backend id, which may be RustConn's own entry for
/// `trashed`, and names cannot disprove it (the rule `password_addresses`
/// applies to an edit).
#[must_use]
pub fn live_connection_sharing_vault_key<'a>(
    settings: &rustconn_core::config::AppSettings,
    groups: &[rustconn_core::models::ConnectionGroup],
    trashed: &rustconn_core::models::Connection,
    live: &'a [rustconn_core::models::Connection],
) -> Option<&'a rustconn_core::models::Connection> {
    let removed = connection_store(settings, groups, trashed);
    let backend_type = select_backend_for_load(&removed.secrets);
    let doomed = vault_keys_deleted_for(groups, trashed, backend_type);
    // ponytail: rebuilds every live key for each trashed connection, so a purge
    // is O(trashed × live); fine for a Trash of dozens against hundreds of
    // connections — collect the live keys into a HashSet once per purge if a
    // profile ever shows it.
    live.iter()
        .filter(|candidate| candidate.id != trashed.id)
        .find(|candidate| {
            let store = connection_store(settings, groups, candidate);
            let reads_chosen_entry = candidate.password_source
                == rustconn_core::models::PasswordSource::Vault
                && candidate.chosen_vault_entry().is_some();
            same_profile_store(&removed.secrets, &store.secrets) != Some(false)
                && (reads_chosen_entry
                    || current_vault_key(
                        groups,
                        candidate,
                        select_backend_for_load(&store.secrets),
                    )
                    .is_some_and(|key| doomed.contains(&key)))
        })
}

/// Deletes a trashed connection's vault credential, unless a live connection
/// still resolves to the same entry (see [`live_connection_sharing_vault_key`]).
///
/// Used by every permanent delete — the Undo window closing and emptying the
/// Trash — in place of a bare `delete_vault_credential`.
///
/// # Errors
///
/// Returns the error of `delete_vault_credential`. Keeping a shared entry is
/// not an error.
pub fn delete_trashed_vault_credential(
    settings: &rustconn_core::config::AppSettings,
    groups: &[rustconn_core::models::ConnectionGroup],
    trashed: &rustconn_core::models::Connection,
    live: &[rustconn_core::models::Connection],
) -> Result<(), String> {
    delete_spa_keys(settings, trashed);
    if trashed.password_source != rustconn_core::models::PasswordSource::Vault {
        return Ok(());
    }
    if let Some(twin) = live_connection_sharing_vault_key(settings, groups, trashed, live) {
        tracing::debug!(
            connection_id = %trashed.id,
            connection_name = %trashed.name,
            live_connection_id = %twin.id,
            "Kept a trashed connection's vault credential: a live connection uses the same key"
        );
        return Ok(());
    }
    delete_vault_credential(settings, groups, trashed)
}

/// Deletes a group's vault credentials from the configured backend.
///
/// Similar to `delete_vault_credential` but for group-level passwords.
pub fn delete_group_vault_credential(
    settings: &rustconn_core::config::AppSettings,
    groups: &[rustconn_core::models::ConnectionGroup],
    group: &rustconn_core::models::ConnectionGroup,
) -> Result<(), String> {
    use rustconn_core::config::SecretBackendType;
    let profile = group
        .secret_backend
        .filter(|_| !group.secret_backend_off)
        .or_else(|| rustconn_core::secret::resolve_group_secret_backend(group.parent_id, groups));
    let settings = &*settings_for_profile(settings, profile);
    let backend_type = select_backend_for_load(&settings.secrets);

    tracing::debug!(
        ?backend_type,
        group_name = %group.name,
        "Deleting vault credential for group"
    );

    match backend_type {
        SecretBackendType::KdbxFile | SecretBackendType::KeePassXc => {
            // From the group value itself, not only its id: the group may
            // already be gone from `groups` when its credential is purged.
            let local = group.kdbx_path_override.clone().or_else(|| {
                rustconn_core::secret::resolve_group_kdbx_path_override(group.parent_id, groups)
            });
            if let Some(kdbx_path) = settings.secrets.database_for(profile, local.as_deref()) {
                let group_path =
                    rustconn_core::secret::KeePassHierarchy::build_group_entry_path(group, groups);
                let key_file = settings.secrets.kdbx_key_file.clone();
                let kdbx = std::path::Path::new(kdbx_path);
                let key = key_file.as_ref().map(std::path::Path::new);
                // Actually remove the entry. Overwriting it with an empty
                // username/password (the previous behaviour) left a visible
                // orphan entry in the user's database after the group was gone.
                rustconn_core::secret::KeePassStatus::delete_entry_from_kdbx(
                    kdbx,
                    settings.secrets.kdbx_password.as_ref(),
                    key,
                    &group_path,
                    settings.secrets.kdbx_yubikey_slot.as_deref(),
                    settings.secrets.kdbx_read_only,
                )
                .map_err(|e| format!("{e}"))
            } else {
                Ok(())
            }
        }
        _ => {
            let lookup_key = group.id.to_string();
            dispatch_vault_op(&settings.secrets, &lookup_key, VaultOp::Delete)?;
            Ok(())
        }
    }
}

/// Copies vault credentials from one connection to another.
///
/// Retrieves credentials under the old connection's key and stores them
/// under the new connection's key. Used during clipboard paste to duplicate
/// credentials for the copied connection.
pub fn copy_vault_credential(
    settings: &rustconn_core::config::AppSettings,
    groups: &[rustconn_core::models::ConnectionGroup],
    old_conn: &rustconn_core::models::Connection,
    new_conn: &rustconn_core::models::Connection,
) -> Result<(), String> {
    if !edit_moves_own_password(old_conn, new_conn) {
        return Ok(());
    }
    copy_connection_password(settings, groups, groups, old_conn, new_conn, None).map(|_| ())
}

// The vault-key functions live in core so the CLI builds the same keys as the
// GUI (issue #353). Re-exported here so `crate::state::` and `vault_ops::`
// paths keep working.
use rustconn_core::secret::vault_keys_for_connection;
pub use rustconn_core::secret::{generate_store_key, generate_store_key_for_connection};

/// Operation to perform on a vault backend.
///
/// Used by [`dispatch_vault_op`] to consolidate the repeated
/// `match backend_type { … }` dispatch blocks throughout this module.
pub enum VaultOp<'a> {
    /// Store credentials under the given key.
    Store(&'a rustconn_core::models::Credentials),
    /// Retrieve credentials for the given key.
    Retrieve,
    /// Retrieve a *connection's* credentials: the key, plus the connection's
    /// name and host for a backend searching from the vault root to match an
    /// entry titled by either (issue #353). A backend not searching from root
    /// ignores them, so this reads exactly like [`Self::Retrieve`] there.
    ///
    /// [`Self::Retrieve`] passes no aliases, which left root search on
    /// Bitwarden, 1Password, Passbolt and `pass` matching nothing but the
    /// internal `rustconn/{name}` key — an entry title no user writes.
    RetrieveFor {
        /// The connection's display name.
        name: &'a str,
        /// The connection's host.
        host: &'a str,
    },
    /// Delete credentials for the given key.
    Delete,
}

/// The identity a retrieve hands its backend: `lookup_key`, plus the name and
/// host when `op` is [`VaultOp::RetrieveFor`]. Blank values become `None`, so
/// a connection with no host contributes no empty candidate.
fn lookup_identity<'a>(
    lookup_key: &'a str,
    op: &VaultOp<'a>,
) -> rustconn_core::secret::LookupIdentity<'a> {
    let non_blank = |s: &'a str| Some(s).filter(|s| !s.trim().is_empty());
    let (name, host) = match *op {
        VaultOp::RetrieveFor { name, host } => (non_blank(name), non_blank(host)),
        _ => (None, None),
    };
    rustconn_core::secret::LookupIdentity {
        key: lookup_key,
        name,
        host,
    }
}

/// Reads a connection's credentials for the editor's load and test buttons
/// the way a connect does: under `current_key`, then under `legacy_key`.
///
/// A connect has always tried the legacy flat key second, but the buttons read
/// only the current one, so a password a connect found was reported missing.
/// Import used to write that flat key. An entry with an empty password
/// is no hit, as for a connect; an error on the current key is returned
/// without trying the legacy one, as a connect reports it too.
///
/// # Errors
/// Returns the backend's error as [`dispatch_vault_op`] does.
pub fn retrieve_with_legacy_key(
    secret_settings: &rustconn_core::config::SecretSettings,
    current_key: &str,
    legacy_key: &str,
    name: &str,
    host: &str,
) -> Result<Option<rustconn_core::models::Credentials>, String> {
    use secrecy::ExposeSecret;

    let mut keys = vec![current_key];
    if legacy_key != current_key {
        keys.push(legacy_key);
    }
    let mut last = Ok(None);
    for key in keys {
        let found = dispatch_vault_op(secret_settings, key, VaultOp::RetrieveFor { name, host })?;
        let has_password = found
            .as_ref()
            .and_then(|creds| creds.password.as_ref())
            .is_some_and(|password| !password.expose_secret().is_empty());
        if has_password {
            return Ok(found);
        }
        if last.as_ref().is_ok_and(Option::is_none) {
            last = Ok(found);
        }
    }
    last
}

/// Whether a password is saved for a connection, found without reading it,
/// under `current_key` and then `legacy_key` as a connect looks.
///
/// Only the system keyring (libsecret, the macOS Keychain) can say so without
/// unlocking anything; for every other backend, and for a KeePass database,
/// this returns `Ok(None)` and nothing is opened. The connection editor uses
/// it when it opens, so it must never ask the user for anything.
///
/// # Errors
/// Returns the backend's error as a string.
pub fn saved_password_state(
    secret_settings: &rustconn_core::config::SecretSettings,
    current_key: &str,
    legacy_key: &str,
) -> Result<Option<bool>, String> {
    use rustconn_core::config::SecretBackendType;

    let backend_type = select_backend_for_load(secret_settings);
    if !matches!(
        backend_type,
        SecretBackendType::LibSecret | SecretBackendType::MacOsKeychain
    ) {
        return Ok(None);
    }
    let budget = vault_op_timeout(backend_type);
    let _serial = VAULT_OP_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    crate::async_utils::with_runtime(|rt| {
        let backend = build_single_backend(secret_settings, backend_type, rt)?;
        let mut keys = vec![current_key];
        if legacy_key != current_key {
            keys.push(legacy_key);
        }
        let mut answer = None;
        for key in keys {
            let found = rt.block_on(async {
                tokio::time::timeout(budget, backend.has_password(key))
                    .await
                    .map_err(|_| vault_op_timed_out("look up", budget))?
                    .map_err(|e| format!("{e}"))
            })?;
            match found {
                Some(true) => return Ok(Some(true)),
                Some(false) => answer = Some(false),
                None => return Ok(None),
            }
        }
        Ok(answer)
    })
    .and_then(|r| r)
}

/// Dispatches a single vault operation to the configured non-KeePass backend.
///
/// This helper eliminates the repeated `match backend_type` blocks that were
/// duplicated across `save_password_to_vault`, `save_group_password_to_vault`,
/// `rename_vault_credential`, `resolve_credentials_blocking` (Inherit branch),
/// and credential cleanup on delete.
///
/// For KeePass backends, callers must handle KDBX operations directly because
/// they use a different API (`save_password_to_kdbx` / `get_password_from_kdbx`).
///
/// # Errors
///
/// Returns a human-readable error string if the backend is unavailable or the
/// operation fails.
///
/// # See also
///
/// - `CredentialResolver::resolve_inherited_credentials` — async equivalent
///   in `rustconn-core`
pub fn dispatch_vault_op(
    secret_settings: &rustconn_core::config::SecretSettings,
    lookup_key: &str,
    op: VaultOp<'_>,
) -> Result<Option<rustconn_core::models::Credentials>, String> {
    dispatch_vault_op_for(
        secret_settings,
        select_backend_for_load(secret_settings),
        lookup_key,
        op,
    )
}

/// Whether the connection dialog can offer entries of the vault that
/// `secret_settings` describe (see `Connection::vault_entry`): the external
/// vaults can; the stores `RustConn` keeps for itself hold nothing else.
#[must_use]
pub fn lists_vault_entries(secret_settings: &rustconn_core::config::SecretSettings) -> bool {
    use rustconn_core::config::SecretBackendType;
    match secret_settings.preferred_backend {
        SecretBackendType::Bitwarden
        | SecretBackendType::OnePassword
        | SecretBackendType::Passbolt
        | SecretBackendType::Pass
        | SecretBackendType::ProtonPass => true,
        SecretBackendType::KdbxFile | SecretBackendType::KeePassXc => {
            secret_settings.kdbx_enabled && secret_settings.kdbx_path.is_some()
        }
        _ => false,
    }
}

/// Whether any backend this computer has, the default or a profile, can
/// offer vault entries: the condition for "New Connection from Vault Entry…"
/// to be in the menus. A user with only the system keyring never sees it.
#[must_use]
pub fn vault_entries_available(secret_settings: &rustconn_core::config::SecretSettings) -> bool {
    lists_vault_entries(secret_settings)
        || secret_settings
            .backend_profiles
            .iter()
            .any(|profile| lists_vault_entries(&profile.settings))
}

/// "New Connection from Vault Entry…" for the app and sidebar menus. A menu
/// drops the item while its action is disabled (`hidden-when`), so a user
/// whose backends cannot list entries sees the menu as it was before.
#[must_use]
pub fn vault_entry_menu_item() -> gtk4::gio::MenuItem {
    use gtk4::prelude::ToVariant;
    let item = gtk4::gio::MenuItem::new(
        Some(&crate::i18n::i18n("New Connection from Vault Entry…")),
        Some("win.new-connection-from-vault"),
    );
    item.set_attribute_value("hidden-when", Some(&"action-disabled".to_variant()));
    item
}

/// Enables `win.new-connection-from-vault` on `window` when
/// [`vault_entries_available`] for `secret_settings`, and disables it, which
/// hides the menu item, when not.
pub fn refresh_vault_entry_action(
    window: &impl gtk4::prelude::IsA<gtk4::gio::ActionMap>,
    secret_settings: &rustconn_core::config::SecretSettings,
) {
    use gtk4::prelude::{ActionMapExt, Cast};
    if let Some(action) = window
        .lookup_action("new-connection-from-vault")
        .and_then(|action| action.downcast::<gtk4::gio::SimpleAction>().ok())
    {
        action.set_enabled(vault_entries_available(secret_settings));
    }
}

/// The backend whose entries [`lists_vault_entries`] offers, built from
/// `secret_settings`. A `KeePass` database is opened as a file, through
/// `keepassxc-cli`, whichever of the two `KeePass` types is chosen.
fn entry_backend(
    secret_settings: &rustconn_core::config::SecretSettings,
    rt: &tokio::runtime::Runtime,
) -> Result<std::sync::Arc<dyn rustconn_core::secret::SecretBackend>, String> {
    use rustconn_core::config::SecretBackendType;
    match secret_settings.preferred_backend {
        SecretBackendType::KdbxFile | SecretBackendType::KeePassXc => {
            let Some(path) = secret_settings.kdbx_path.clone() else {
                return Err("no KeePass database is configured".to_owned());
            };
            let mut backend = rustconn_core::secret::KdbxBackend::new(path)
                .with_read_only(true)
                .with_root_search(secret_settings.kdbx_root_search);
            if let Some(password) = secret_settings.kdbx_password.clone() {
                backend = backend.with_db_password(password);
            }
            if secret_settings.kdbx_use_key_file
                && let Some(key_file) = secret_settings.kdbx_key_file.clone()
            {
                backend = backend.with_key_file(key_file);
            }
            if let Some(slot) = secret_settings.kdbx_yubikey_slot.clone() {
                backend = backend.with_yubikey_slot(slot);
            }
            Ok(std::sync::Arc::new(backend))
        }
        backend_type => build_single_backend(secret_settings, backend_type, rt),
    }
}

/// Runs `op` against the vault `secret_settings` describe, on the calling
/// (worker) thread, serialised with every other vault op. A Bitwarden vault is
/// unlocked first and refreshed in the background after.
fn with_entry_backend<T>(
    secret_settings: &rustconn_core::config::SecretSettings,
    op: impl AsyncFnOnce(
        &dyn rustconn_core::secret::SecretBackend,
    ) -> rustconn_core::error::SecretResult<T>,
) -> Result<T, String> {
    if !lists_vault_entries(secret_settings) {
        return Err("this password store does not list its entries".to_owned());
    }
    let bitwarden =
        secret_settings.preferred_backend == rustconn_core::config::SecretBackendType::Bitwarden;
    let budget = vault_op_timeout(secret_settings.preferred_backend);
    let _serial = VAULT_OP_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let account =
        bitwarden.then(|| bitwarden_account_lock(secret_settings.bitwarden_data_dir.as_deref()));
    let _account = account.as_ref().map(|account| {
        account
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    });
    crate::async_utils::with_runtime(|rt| {
        let backend = entry_backend(secret_settings, rt)?;
        rt.block_on(async {
            let result = tokio::time::timeout(budget, op(backend.as_ref()))
                .await
                .map_err(|_| vault_op_timed_out("list", budget))?
                .map_err(|e| format!("{e}"));
            if bitwarden {
                refresh_in_background(secret_settings);
            }
            result
        })
    })?
}

/// Runs `op` against the unlocked Bitwarden vault `secret_settings` describe,
/// on the calling (worker) thread, serialised with every other vault op.
fn with_bitwarden<T>(
    secret_settings: &rustconn_core::config::SecretSettings,
    op: impl AsyncFnOnce(
        &rustconn_core::secret::BitwardenBackend,
    ) -> rustconn_core::error::SecretResult<T>,
) -> Result<T, String> {
    if secret_settings.preferred_backend != rustconn_core::config::SecretBackendType::Bitwarden {
        return Err("only a Bitwarden vault has organizations".to_owned());
    }
    let budget = vault_op_timeout(secret_settings.preferred_backend);
    let _serial = VAULT_OP_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let account = bitwarden_account_lock(secret_settings.bitwarden_data_dir.as_deref());
    let _account = account
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    crate::async_utils::with_runtime(|rt| {
        rt.block_on(async {
            let backend = tokio::time::timeout(
                std::time::Duration::from_secs(30),
                rustconn_core::secret::auto_unlock(secret_settings),
            )
            .await
            .map_err(|_| "Bitwarden auto-unlock timed out after 30s".to_string())?
            .map_err(|e| format!("{e}"))?;
            let result = tokio::time::timeout(budget, op(&backend))
                .await
                .map_err(|_| vault_op_timed_out("list", budget))?
                .map_err(|e| format!("{e}"));
            refresh_in_background(secret_settings);
            result
        })
    })?
}

type AccountKey = Option<std::path::PathBuf>;

/// One lock per Bitwarden account (its `bw` data directory, `None` for `bw`'s
/// own): every `bw` command of an account runs under it.
///
/// Vault ops take it after [`VAULT_OP_LOCK`]; a background `bw sync` takes it
/// alone. So a sync never runs alongside another `bw` of its account, whose
/// local copy it rewrites, and only that account's ops wait for it. (While
/// one of them waits it holds the global lock, so the ops queued behind it
/// wait too: the price of keeping one op at a time.)
/// The order (global lock, then account lock; never the reverse) leaves no
/// room for a deadlock.
static BITWARDEN_ACCOUNTS: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<AccountKey, std::sync::Arc<std::sync::Mutex<()>>>>,
> = std::sync::LazyLock::new(Default::default);

/// The lock of the Bitwarden account in `dir` (see [`BITWARDEN_ACCOUNTS`]).
fn bitwarden_account_lock(dir: Option<&std::path::Path>) -> std::sync::Arc<std::sync::Mutex<()>> {
    BITWARDEN_ACCOUNTS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .entry(dir.map(std::path::Path::to_path_buf))
        .or_default()
        .clone()
}

/// The accounts whose background `bw sync` is running, so reads in a row
/// start one per account only.
static REFRESHING: std::sync::LazyLock<std::sync::Mutex<std::collections::HashSet<AccountKey>>> =
    std::sync::LazyLock::new(Default::default);

/// Marks `dir`'s refresh as started; `false` when one already runs.
fn start_refresh(dir: Option<&std::path::Path>) -> bool {
    REFRESHING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(dir.map(std::path::Path::to_path_buf))
}

/// Marks `dir`'s refresh as over.
fn end_refresh(dir: Option<&std::path::Path>) {
    REFRESHING
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .remove(&dir.map(std::path::Path::to_path_buf));
}

/// Brings the Bitwarden account's local copy up to date after a read, when
/// [`rustconn_core::secret::refresh_due_in`] says it is old, on a thread of its
/// own: reads answer from the local copy and never wait for the download of
/// the whole vault that `bw sync` is.
///
/// The thread holds the account's lock only ([`BITWARDEN_ACCOUNTS`]): a read
/// of the same account waits for the sync, nothing else does.
fn refresh_in_background(secret_settings: &rustconn_core::config::SecretSettings) {
    let dir = secret_settings.bitwarden_data_dir.clone();
    if !rustconn_core::secret::refresh_due_in(dir.as_deref()) || !start_refresh(dir.as_deref()) {
        return;
    }
    let settings = secret_settings.clone();
    let thread_dir = dir.clone();
    let spawned = std::thread::Builder::new()
        .name("bw-refresh".to_owned())
        .spawn(move || {
            let account = bitwarden_account_lock(thread_dir.as_deref());
            let started = std::time::Instant::now();
            let outcome = {
                let _account = account
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                crate::async_utils::with_runtime(|rt| {
                    rt.block_on(async {
                        let backend = rustconn_core::secret::auto_unlock(&settings).await?;
                        backend.sync_if_due().await
                    })
                })
            };
            let ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
            match outcome {
                Ok(Ok(())) => tracing::debug!(ms, "Bitwarden: background sync done"),
                Ok(Err(e)) => tracing::debug!(error = %e, "Bitwarden: background sync failed"),
                Err(e) => tracing::debug!(error = %e, "Bitwarden: no runtime for the sync"),
            }
            end_refresh(thread_dir.as_deref());
        });
    if spawned.is_err() {
        end_refresh(dir.as_deref());
    }
}

/// Every login entry of the vault `secret_settings` describe, for the
/// connection dialog to choose from. Blocking: call from a worker thread.
///
/// # Errors
/// A message for the user when the vault cannot be unlocked or read.
pub fn list_vault_entries(
    secret_settings: &rustconn_core::config::SecretSettings,
) -> Result<Vec<rustconn_core::secret::VaultEntrySummary>, String> {
    with_entry_backend(secret_settings, async |backend| {
        backend.list_login_entries().await
    })
}

/// Whether the Bitwarden account `secret_settings` describe belongs to an
/// organization, for showing "Save In" only to those who can use it.
/// Blocking: call from a worker thread.
///
/// `None` when that cannot be told without unlocking the vault: only a vault
/// RustConn already holds a session for is asked, so opening Settings never
/// unlocks one.
#[must_use]
pub fn bitwarden_has_organizations(
    secret_settings: &rustconn_core::config::SecretSettings,
) -> Option<bool> {
    if !rustconn_core::secret::has_session_key_in(secret_settings.bitwarden_data_dir.as_deref()) {
        return None;
    }
    with_bitwarden(secret_settings, async |backend| backend.has_organizations().await)
        .inspect_err(|e| tracing::debug!(error = %e, "Could not tell whether the Bitwarden account has organizations"))
        .ok()
}

/// The username and URL of `entry`, for filling a new connection in.
/// Blocking: call from a worker thread.
///
/// # Errors
/// A message for the user when the vault cannot be read.
pub fn vault_entry_details(
    secret_settings: &rustconn_core::config::SecretSettings,
    entry: &rustconn_core::secret::VaultEntrySummary,
) -> Result<rustconn_core::secret::EntryDetails, String> {
    with_entry_backend(secret_settings, async |backend| {
        backend.entry_details(entry).await
    })
}

/// The organization collections the Bitwarden account `secret_settings`
/// describe can save to. Blocking: call from a worker thread.
///
/// # Errors
/// A message for the user when the vault cannot be unlocked or read.
pub fn list_save_locations(
    secret_settings: &rustconn_core::config::SecretSettings,
) -> Result<Vec<rustconn_core::secret::SaveLocation>, String> {
    with_bitwarden(secret_settings, async |backend| {
        backend.list_save_locations().await
    })
}

/// The credentials of the vault entry `id` the user chose for a connection;
/// `None` when it no longer exists. Blocking: call from a worker thread.
///
/// # Errors
/// A message for the user when the vault cannot be unlocked or read.
pub fn retrieve_vault_entry(
    secret_settings: &rustconn_core::config::SecretSettings,
    id: &str,
) -> Result<Option<rustconn_core::models::Credentials>, String> {
    with_entry_backend(secret_settings, async |backend| {
        backend.retrieve_entry(id).await
    })
}

/// Constructs one backend of the named type from `secret_settings`.
///
/// Split out of [`dispatch_vault_op_for`] so a caller that performs many
/// operations against the same backend can build it **once**. That is not a
/// micro-optimisation for the portable file: its `store` derives the data key
/// from the passphrase with Argon2id, and the derivation is cached *per backend
/// instance*, so a fresh instance per credential means a full ~0.5 s KDF pass
/// each time. Its `write_lock` is per instance too, so separate instances
/// serialise nothing against each other.
///
/// `KeePassXc` / `KdbxFile` deliberately resolve to the system keyring here,
/// because KDBX proper is not a [`rustconn_core::SecretBackend`] — it goes through
/// `KeePassStatus` and the `keepassxc-cli` binary. Callers that mean the database
/// itself must intercept those two variants before calling this.
///
/// # Errors
///
/// Returns a human-readable error when the backend cannot be constructed, which
/// today only happens for Bitwarden, whose construction includes an unlock.
fn build_single_backend(
    secret_settings: &rustconn_core::config::SecretSettings,
    backend_type: rustconn_core::config::SecretBackendType,
    rt: &tokio::runtime::Runtime,
) -> Result<std::sync::Arc<dyn rustconn_core::secret::SecretBackend>, String> {
    use rustconn_core::config::SecretBackendType;

    // Bitwarden's construction includes an unlock (with a timeout); every other
    // backend comes from the one core factory, which carries the read-only and
    // root-search toggles.
    if backend_type == SecretBackendType::Bitwarden {
        let backend = rt.block_on(async {
            tokio::time::timeout(
                std::time::Duration::from_secs(30),
                rustconn_core::secret::auto_unlock(secret_settings),
            )
            .await
            .map_err(|_| "Bitwarden auto-unlock timed out after 30s".to_string())?
            .map_err(|e| format!("{e}"))
        })?;
        return Ok(std::sync::Arc::new(backend));
    }
    rustconn_core::secret::build_backend(secret_settings, backend_type)
        .ok_or_else(|| "System keyring support is not compiled in".to_string())
}

/// Serialises every vault backend operation across the process.
///
/// The connect path resolves credentials on a background thread
/// ([`crate::utils::spawn_blocking_with_callback`]), so opening several RDP connections in
/// quick succession fires several `dispatch_vault_op_for` calls at once. Without
/// a lock they collide on the one backend underneath — a CLI backend runs
/// `bw`/`op`/`pass` twice, a `keepassxc-cli` database opens twice, Secret Service
/// gets two concurrent D-Bus round trips — and the loser stalls long enough to
/// hit [`vault_op_timeout`]. A timed-out or empty resolve then collapses to
/// [`rustconn_core::sync::CredentialResolutionResult::NotNeeded`] and the connection falls through to
/// the password prompt, which is exactly the "asks for a password even though it
/// is saved" race the RDP reporter hit.
///
/// A plain [`std::sync::Mutex`]: these calls never run on the GTK thread, so
/// blocking one background resolve behind another is a short serial wait, not a
/// frozen window. It does not dedupe identical requests — the app-level
/// `password_cache` is what keeps the second connect from looking up at all once
/// the first has warmed it — it only stops two lookups from running *at the same
/// time*. A poisoned lock (a panic mid-operation) must not wedge every future
/// vault call, so the guard is recovered with `into_inner()`.
static VAULT_OP_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Dispatches a single vault operation to an explicitly named backend.
///
/// [`dispatch_vault_op`] always addresses whichever backend the settings prefer,
/// which is right for saving and deleting a credential. A credential *transfer*
/// has to address two backends in one operation, neither of which need be the
/// preferred one, so the type is a parameter here.
///
/// `secret_settings` is still needed in full: it carries the per-backend
/// configuration (Bitwarden unlock, the 1Password token, the Passbolt server and
/// passphrase, the `pass` store directory, the portable file's path and
/// passphrase) that constructing the backend requires.
///
/// `KeePassXc` / `KdbxFile` are **not** handled here. They resolve to the system
/// keyring, which is correct for `dispatch_vault_op`'s callers — KDBX proper goes
/// through `KeePassStatus` — but would be a silent substitution for a transfer
/// that names KeePass explicitly. [`TransferPort`] intercepts those two variants
/// for that reason.
///
/// # Errors
///
/// Returns a human-readable error string if the backend is unavailable or the
/// operation fails.
pub fn dispatch_vault_op_for(
    secret_settings: &rustconn_core::config::SecretSettings,
    backend_type: rustconn_core::config::SecretBackendType,
    lookup_key: &str,
    op: VaultOp<'_>,
) -> Result<Option<rustconn_core::models::Credentials>, String> {
    // Times every vault retrieve/store/delete, labelled by operation and by the
    // backend transport it ran against. The 0.24 retrieve/store targets are read
    // from these lines. Off unless `RUST_LOG=rustconn::perf=info`.
    let _perf = rustconn_core::tracing::perf::PerfSpan::new(
        match op {
            VaultOp::Store(_) => "vault.store",
            VaultOp::Retrieve | VaultOp::RetrieveFor { .. } => "vault.retrieve",
            VaultOp::Delete => "vault.delete",
        },
        perf_transport_label(backend_type),
    );

    // One budget for whichever operation follows, derived from the backend that
    // was named rather than assumed to be a local one.
    let budget = vault_op_timeout(backend_type);

    // Serialise against any other in-flight vault op — see VAULT_OP_LOCK. Held
    // for the whole build-plus-operation so a concurrent call cannot slip its
    // backend construction (a Bitwarden unlock, an Argon2id derivation) between
    // this one's lock and its work. Recover a poisoned guard rather than
    // propagating the panic and wedging the backend for the session.
    let _serial = VAULT_OP_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    // A Bitwarden op also waits for a background `bw sync` of its account.
    let account = (backend_type == rustconn_core::config::SecretBackendType::Bitwarden)
        .then(|| bitwarden_account_lock(secret_settings.bitwarden_data_dir.as_deref()));
    let _account = account.as_ref().map(|lock| {
        lock.lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    });

    crate::async_utils::with_runtime(|rt| {
        let backend = build_single_backend(secret_settings, backend_type, rt)?;

        match op {
            VaultOp::Store(creds) => {
                tracing::debug!(
                    %lookup_key,
                    ?backend_type,
                    "dispatch_vault_op: storing credentials"
                );
                rt.block_on(async {
                    tokio::time::timeout(budget, backend.store(lookup_key, creds))
                        .await
                        .map_err(|_| vault_op_timed_out("store", budget))?
                        .map_err(|e| format!("{e}"))
                })?;
                tracing::debug!(%lookup_key, "dispatch_vault_op: store succeeded");
                Ok(None)
            }
            VaultOp::Retrieve | VaultOp::RetrieveFor { .. } => {
                let identity = lookup_identity(lookup_key, &op);
                tracing::debug!(
                    %lookup_key,
                    ?backend_type,
                    aliases = ?identity.aliases(),
                    "dispatch_vault_op: retrieving credentials"
                );
                let result = rt.block_on(async {
                    tokio::time::timeout(budget, backend.retrieve_identity(identity))
                        .await
                        .map_err(|_| vault_op_timed_out("retrieve", budget))?
                        .map_err(|e| format!("{e}"))
                })?;
                tracing::debug!(
                    %lookup_key,
                    found = result.is_some(),
                    "dispatch_vault_op: retrieve completed"
                );
                if backend_type == rustconn_core::config::SecretBackendType::Bitwarden {
                    refresh_in_background(secret_settings);
                }
                Ok(result)
            }
            VaultOp::Delete => {
                rt.block_on(async {
                    tokio::time::timeout(budget, backend.delete(lookup_key))
                        .await
                        .map_err(|_| vault_op_timed_out("delete", budget))?
                        .map_err(|e| format!("{e}"))
                })?;
                Ok(None)
            }
        }
    })
    .and_then(|r| r)
}

// ─────────────────────────────────────────────────────────────────────────────
// Credential transfer between backends
// ─────────────────────────────────────────────────────────────────────────────

/// How long one entry's read or write may take before the transfer moves on.
///
/// Ten seconds, matching what the rest of this module allows a single vault
/// operation. It is per entry rather than per batch: forty entries are allowed
/// forty of these, because the alternative — one budget for the whole run — makes
/// the last entries fail for the first entries' slowness.
const TRANSFER_OP_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// The message for an operation that ran out of time.
///
/// One function so the two arms of each operation cannot drift into reporting
/// different wordings, and so the duration is stated once.
fn timed_out(operation: &str) -> String {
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
enum TransferPort {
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
    fn open(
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
    fn retrieve<'a>(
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
    fn occupied(&self, key: &str, rt: &tokio::runtime::Runtime) -> Result<bool, String> {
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
    fn remove(&self, key: &str, rt: &tokio::runtime::Runtime) -> Result<(), String> {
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
    fn store(
        &self,
        item: &CredentialTransferItem,
        creds: &rustconn_core::models::Credentials,
        rt: &tokio::runtime::Runtime,
    ) -> Result<Vec<&'static str>, String> {
        self.store_with_url(item, creds, None, rt)
    }
    fn store_with_url(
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

pub use rustconn_core::secret::portable_backend_from_settings;

#[cfg(test)]
mod kdbx_cross_move_tests {
    use std::cell::RefCell;
    use std::path::Path;

    use rustconn_core::secret::EntryStore;
    use secrecy::{ExposeSecret, SecretString};

    const OLD: &str = "/vault/old.kdbx";
    const NEW: &str = "/vault/new.kdbx";

    /// Two in-memory databases, keyed `(db, name)`.
    #[derive(Default)]
    struct Fake {
        entries: RefCell<Vec<(String, String, String)>>,
        fail_save: bool,
    }

    impl Fake {
        fn has(&self, db: &str, name: &str) -> Option<String> {
            self.entries
                .borrow()
                .iter()
                .find(|(d, n, _)| d == db && n == name)
                .map(|(_, _, p)| p.clone())
        }
    }

    impl EntryStore for Fake {
        fn read(&self, db: &Path, name: &str) -> Result<Option<SecretString>, String> {
            Ok(self
                .has(&db.to_string_lossy(), name)
                .map(SecretString::from))
        }
        fn save(&self, db: &Path, name: &str, password: &SecretString) -> Result<(), String> {
            if self.fail_save {
                return Err("disk full".into());
            }
            self.entries.borrow_mut().push((
                db.to_string_lossy().into_owned(),
                name.into(),
                password.expose_secret().to_string(),
            ));
            Ok(())
        }
        fn delete(&self, db: &Path, name: &str) -> Result<(), String> {
            let db = db.to_string_lossy();
            self.entries
                .borrow_mut()
                .retain(|(d, n, _)| !(d == db.as_ref() && n == name));
            Ok(())
        }
        fn rename(&self, _db: &Path, _old: &str, _new: &str) -> Result<(), String> {
            Err("not used".into())
        }
    }

    fn with_old() -> Fake {
        let fake = Fake::default();
        fake.entries
            .borrow_mut()
            .push((OLD.into(), "A/db (ssh)".into(), "pw".into()));
        fake
    }

    fn mv(fake: &Fake, read_only: bool) -> Result<(), String> {
        super::move_kdbx_entry_between(
            fake,
            Path::new(OLD),
            Path::new(NEW),
            "RustConn/A/db (ssh)",
            "RustConn/B/db (ssh)",
            read_only,
        )
    }

    /// D4-08: an edit that moves a connection to another `.kdbx` carries its
    /// password there instead of leaving it behind.
    #[test]
    fn a_connection_moved_to_another_database_takes_its_password() {
        let fake = with_old();
        assert_eq!(mv(&fake, false), Ok(()));
        assert_eq!(fake.has(NEW, "B/db (ssh)").as_deref(), Some("pw"));
        assert_eq!(fake.has(OLD, "A/db (ssh)"), None);
    }

    /// A failed copy keeps the only copy and tells the user where it is.
    #[test]
    fn a_failed_copy_keeps_the_password_and_reports_it() {
        let mut fake = with_old();
        fake.fail_save = true;
        let err = mv(&fake, false).unwrap_err();
        assert!(err.contains(OLD) && err.contains(NEW), "{err}");
        assert_eq!(fake.has(OLD, "A/db (ssh)").as_deref(), Some("pw"));
    }

    /// A read-only target is never written and the user is told.
    #[test]
    fn a_read_only_target_keeps_the_password_and_reports_it() {
        let fake = with_old();
        assert!(mv(&fake, true).is_err());
        assert_eq!(fake.has(OLD, "A/db (ssh)").as_deref(), Some("pw"));
        assert_eq!(fake.has(NEW, "B/db (ssh)"), None);
    }
}

#[cfg(test)]
mod tests {
    /// Only the system keyring can say without reading; every other backend
    /// answers `None` before it touches a vault or the lock.
    #[test]
    fn saved_password_state_is_unknown_for_backends_that_must_read() {
        for backend in [
            SecretBackendType::Bitwarden,
            SecretBackendType::OnePassword,
            SecretBackendType::Passbolt,
            SecretBackendType::Pass,
            SecretBackendType::ProtonPass,
            SecretBackendType::EncryptedFile,
        ] {
            let settings = default_secret_settings(backend);
            assert_eq!(saved_password_state(&settings, "k", "k-old"), Ok(None));
        }
    }

    use rustconn_core::config::{SecretBackendType, SecretSettings};
    use rustconn_core::models::{Connection, ConnectionGroup};
    use rustconn_core::secret::generate_store_key_with_group;

    use super::*;

    #[test]
    fn a_group_move_takes_only_the_passwords_that_follow_the_group() {
        use rustconn_core::models::PasswordSource;
        let work = uuid::Uuid::new_v4();
        let own = uuid::Uuid::new_v4();
        let mut group = ConnectionGroup::new("Servers".into());
        group.secret_backend = Some(work);
        group.password_source = Some(PasswordSource::Vault);
        let mut follows = Connection::new_ssh("a".into(), "a.example".into(), 22);
        follows.group_id = Some(group.id);
        follows.password_source = PasswordSource::Vault;
        let mut chooses = follows.clone();
        chooses.id = uuid::Uuid::new_v4();
        chooses.secret_backend = Some(own);
        let mut outside = follows.clone();
        outside.id = uuid::Uuid::new_v4();
        outside.group_id = None;
        let groups = vec![group.clone()];
        let connections = vec![follows.clone(), chooses, outside];

        let plan = group_password_move(&groups, &connections, group.id, None);
        assert_eq!(
            rustconn_core::secret::resolve_group_secret_backend(Some(group.id), &plan.groups),
            Some(work)
        );
        assert_eq!(
            plan.connections.iter().map(|c| c.id).collect::<Vec<_>>(),
            vec![follows.id]
        );
        assert_eq!(plan.password_groups.len(), 1);
        assert_eq!(
            rustconn_core::secret::resolve_secret_backend(&follows, &plan.from_groups),
            None
        );

        // Onto the backend it already uses: nothing, or the same entry would
        // be written and then deleted.
        assert!(group_password_move(&groups, &connections, group.id, Some(work)).is_empty());
    }

    #[test]
    fn a_group_collision_refuses_every_write_and_removal() {
        use rustconn_core::config::SecretBackendProfile;
        let mut settings = keepass_app_settings();
        let destination = SecretBackendProfile::new(
            "flat".into(),
            SecretBackendType::EncryptedFile,
            std::path::Path::new("/unused"),
        );
        let mut root = ConnectionGroup::new("Servers".into());
        root.secret_backend = Some(destination.id);
        settings.secrets.backend_profiles.push(destination);
        let mut prod = ConnectionGroup::new("Prod".into());
        prod.parent_id = Some(root.id);
        let mut test = ConnectionGroup::new("Test".into());
        test.parent_id = Some(root.id);
        let connections = [
            vault_connection("unrelated", Some(root.id)),
            vault_connection("web", Some(prod.id)),
            vault_connection("web", Some(test.id)),
        ];
        let id = root.id;
        let plan = group_password_move(&[root, prod, test], &connections, id, None);
        assert_eq!(plan.len(), 3);
        let result =
            crate::async_utils::with_runtime(|rt| perform_group_move(&settings, &plan, rt))
                .unwrap();
        assert_eq!(
            result.unwrap_err(),
            ["RustConn/Servers/Prod/web", "RustConn/Servers/Test/web"]
        );
    }

    #[test]
    fn occupied_destination_outside_the_group_prevents_every_write() {
        use rustconn_core::config::SecretBackendProfile;
        let dir = tempfile::tempdir().unwrap();
        let kind = SecretBackendType::PortableEncryptedFile;
        let mut settings = app_settings(kind);
        settings.secrets.portable_file_path = Some(dir.path().join("source"));
        settings.secrets.portable_passphrase = Some("synthetic".into());
        let mut profile = SecretBackendProfile::new("target".into(), kind, dir.path());
        profile.settings.portable_file_path = Some(dir.path().join("dest"));
        profile.settings.portable_passphrase = Some("synthetic".into());
        let mut group = ConnectionGroup::new("Prod".into());
        group.secret_backend = Some(profile.id);
        let mut nested = ConnectionGroup::new("DB".into());
        nested.parent_id = Some(group.id);
        nested.password_source = Some(rustconn_core::models::PasswordSource::Vault);
        let nested_key = nested.id.to_string();
        let mut outside = vault_connection("web", None);
        outside.secret_backend = Some(profile.id);
        let id = group.id;
        settings.secrets.backend_profiles.push(profile);
        let stores = [
            &settings.secrets,
            &settings.secrets.backend_profiles[0].settings,
        ];
        let plan = group_password_move(
            &[group, nested],
            &[vault_connection("web", Some(id)), outside],
            id,
            None,
        );
        assert_eq!(plan.len(), 2);
        let write = |i: usize, key: &str, v: &'static str| {
            let creds = rustconn_core::models::Credentials {
                username: None,
                domain: None,
                password: Some(v.into()),
            };
            dispatch_vault_op(stores[i], key, VaultOp::Store(&creds)).unwrap();
        };
        let web = import_store_key(&plan.groups, &plan.connections[0], kind).unwrap();
        write(0, &web, "source");
        write(1, &web, "outside");
        write(0, &nested_key, "nested");
        let check = |i: usize, key: &str, value: Option<&str>| {
            let got = dispatch_vault_op(stores[i], key, VaultOp::Retrieve).unwrap();
            let matches = got
                .as_ref()
                .and_then(rustconn_core::models::Credentials::expose_password)
                == value;
            assert!(matches, "unexpected credential in the test store");
        };
        let result =
            crate::async_utils::with_runtime(|rt| perform_group_move(&settings, &plan, rt))
                .unwrap();
        assert_eq!(result.unwrap_err(), ["RustConn/Prod/web", "RustConn/web"]);
        check(0, &web, Some("source"));
        check(1, &web, Some("outside"));
        check(0, &nested_key, Some("nested"));
        check(1, &nested_key, None);
        // The outside connection now uses the source. Its copy must survive cleanup.
        dispatch_vault_op(stores[1], &web, VaultOp::Delete).unwrap();
        let mut plan = plan;
        plan.other_connections[0].secret_backend = None;
        let (failed, partial) =
            crate::async_utils::with_runtime(|rt| perform_group_move(&settings, &plan, rt))
                .unwrap()
                .unwrap();
        assert!(failed.is_empty());
        assert_eq!(partial.len(), 1);
        check(0, &web, Some("source"));
        check(1, &web, Some("source"));
        check(0, &nested_key, None);
        check(1, &nested_key, Some("nested"));
    }
    #[test]
    fn editor_and_paste_refuse_occupied_destination_before_publishing() {
        use rustconn_core::config::SecretBackendProfile;
        use rustconn_core::models::Credentials;
        let dir = tempfile::tempdir().unwrap();
        let kind = SecretBackendType::PortableEncryptedFile;
        let mut settings = app_settings(kind);
        settings.secrets.portable_file_path = Some(dir.path().join("source"));
        settings.secrets.portable_passphrase = Some("synthetic".into());
        let mut profile = SecretBackendProfile::new("new".into(), kind, dir.path());
        profile.settings.portable_file_path = Some(dir.path().join("destination"));
        profile.settings.portable_passphrase = Some("synthetic".into());
        let old = vault_connection("web", None);
        let mut new = old.clone();
        new.secret_backend = Some(profile.id);
        let key = import_store_key(&[], &old, kind).unwrap();
        let source = Credentials::with_password("test", "source");
        let destination = Credentials::with_password("test", "destination");
        dispatch_vault_op(&settings.secrets, &key, VaultOp::Store(&source)).unwrap();
        dispatch_vault_op(&profile.settings, &key, VaultOp::Store(&destination)).unwrap();
        settings.secrets.backend_profiles.push(profile);
        assert!(copy_connection_password(&settings, &[], &[], &old, &new, None).is_err());
        assert!(copy_vault_credential(&settings, &[], &old, &new).is_err());
        assert_eq!(
            dispatch_vault_op(&settings.secrets, &key, VaultOp::Retrieve).unwrap(),
            Some(source)
        );
        assert_eq!(
            dispatch_vault_op(
                &settings.secrets.backend_profiles[0].settings,
                &key,
                VaultOp::Retrieve
            )
            .unwrap(),
            Some(destination)
        );
    }
    #[test]
    fn flat_source_stays_when_one_owner_moves_to_keepass() {
        use rustconn_core::config::SecretBackendProfile;
        use rustconn_core::models::Credentials;
        let dir = tempfile::tempdir().unwrap();
        let kind = SecretBackendType::PortableEncryptedFile;
        let mut settings = app_settings(kind);
        settings.secrets.portable_file_path = Some(dir.path().join("source"));
        settings.secrets.portable_passphrase = Some("synthetic".into());
        let groups = [
            ConnectionGroup::new("Prod".into()),
            ConnectionGroup::new("Test".into()),
        ];
        let old = vault_connection("web", Some(groups[0].id));
        let other = vault_connection("web", Some(groups[1].id));
        let key = import_store_key(&groups, &old, kind).unwrap();
        let creds = Credentials::with_password("test", "shared");
        dispatch_vault_op(&settings.secrets, &key, VaultOp::Store(&creds)).unwrap();
        let mut new = old.clone();
        let mut profile =
            SecretBackendProfile::new("work".into(), SecretBackendType::KdbxFile, dir.path());
        profile.settings.kdbx_enabled = true;
        let db = dir.path().join("work.kdbx");
        let key_file = dir.path().join("key");
        profile.settings.kdbx_path = Some(db.clone());
        profile.settings.kdbx_key_file = Some(key_file.clone());
        profile.settings.kdbx_use_password = false;
        new.secret_backend = Some(profile.id);
        settings.secrets.backend_profiles.push(profile);
        // Exercise the file format too when the optional viewer is installed.
        // Without it, the ownership and real flat-file removal checks still run.
        let copy = if let Some(cli) = rustconn_core::secret::KeePassStatus::detect().keepassxc_path
        {
            assert!(
                std::process::Command::new(cli)
                    .args(["db-create", "--set-key-file"])
                    .arg(&key_file)
                    .arg(&db)
                    .output()
                    .unwrap()
                    .status
                    .success()
            );
            let receipt = copy_connection_password(&settings, &groups, &groups, &old, &new, None)
                .unwrap()
                .unwrap();
            let value = rustconn_core::secret::KeePassStatus::get_password_from_kdbx_with_key(
                &db,
                None,
                Some(&key_file),
                "Prod/web (ssh)",
                None,
                None,
            )
            .unwrap()
            .unwrap();
            let copied = secrecy::ExposeSecret::expose_secret(&value) == "shared";
            assert!(copied, "unexpected password at destination");
            receipt
        } else {
            let source =
                crate::async_utils::with_runtime(|rt| TransferPort::open(&settings, kind, rt))
                    .unwrap()
                    .unwrap();
            PasswordCopy {
                from: source,
                source: settings.secrets.clone(),
                key: key.clone(),
                complete: true,
                warning: "partial copy".into(),
            }
        };
        let live = password_addresses(&settings, &groups, [&new, &other].into_iter());
        assert!(live[0].keys.iter().any(|k| k == "Prod/web (ssh)"));
        assert!(copy.is_exclusive(&settings, &live[..1]));
        let exclusive = copy.is_exclusive(&settings, &live);
        assert!(!exclusive);
        assert!(copy.finish(exclusive).is_some());
        assert_eq!(
            dispatch_vault_op(&settings.secrets, &key, VaultOp::Retrieve).unwrap(),
            Some(creds)
        );
    }
    #[test]
    fn editor_and_trash_compare_both_database_files() {
        use rustconn_core::config::SecretBackendProfile;
        let dir = tempfile::tempdir().unwrap();
        let mut settings = keepass_app_settings();
        let old_file = dir.path().join("old.kdbx");
        std::fs::write(&old_file, []).unwrap();
        settings.secrets.kdbx_path = Some(old_file.clone());
        let old = vault_connection("web", None);
        let mut new = old.clone();
        new.id = uuid::Uuid::new_v4();
        let mut p =
            SecretBackendProfile::new("work".into(), SecretBackendType::KdbxFile, dir.path());
        let other = dir.path().join("other.kdbx");
        std::fs::write(&other, []).unwrap();
        p.settings.kdbx_enabled = true;
        p.settings.kdbx_path = Some(other);
        new.secret_backend = Some(p.id);
        settings.secrets.backend_profiles.push(p);
        assert!(previous_password(&settings, &[], &old, &new, &[]).is_some());
        assert!(
            live_connection_sharing_vault_key(&settings, &[], &old, std::slice::from_ref(&new))
                .is_none()
        );
        let alias = dir.path().join("alias.kdbx");
        std::fs::hard_link(old_file, &alias).unwrap();
        settings.secrets.backend_profiles[0].settings.kdbx_path = Some(alias);
        assert!(previous_password(&settings, &[], &old, &new, &[]).is_none());
        assert!(
            live_connection_sharing_vault_key(&settings, &[], &old, std::slice::from_ref(&new))
                .is_some()
        );
    }

    #[test]
    fn group_password_and_sync_use_the_groups_own_keepass_profile() {
        use rustconn_core::config::SecretBackendProfile;
        let mut settings = app_settings(SecretBackendType::EncryptedFile);
        let mut p = SecretBackendProfile::new(
            "group".into(),
            SecretBackendType::KdbxFile,
            std::path::Path::new("/unused"),
        );
        let db = std::path::PathBuf::from("group.kdbx");
        p.settings.kdbx_enabled = true;
        p.settings.kdbx_path = Some(db.clone());
        let mut old = ConnectionGroup::new("Before".into());
        old.secret_backend = Some(p.id);
        old.password_source = Some(rustconn_core::models::PasswordSource::Vault);
        settings.secrets.backend_profiles.push(p);
        let mut new = old.clone();
        new.name = "After".into();
        let before = std::slice::from_ref(&old);
        let after = std::slice::from_ref(&new);
        assert_eq!(
            group_rename(&settings, before, after, &new),
            Some((
                db,
                "RustConn/Groups/Before".into(),
                "RustConn/Groups/After".into()
            ))
        );
        let conn = vault_connection("web", Some(old.id));
        assert!(sync_moves_password(&settings, before, after, &conn, &conn));
        assert!(!sync_moves_password(
            &settings, before, before, &conn, &conn
        ));
    }

    #[test]
    fn trash_removes_spa_from_default_and_password_from_profile() {
        use rustconn_core::config::SecretBackendProfile;
        use rustconn_core::connection::spa_vault::{SpaKeyKind, spa_secret_key};
        let dir = tempfile::tempdir().unwrap();
        let kind = SecretBackendType::PortableEncryptedFile;
        let mut settings = app_settings(kind);
        settings.secrets.portable_file_path = Some(dir.path().join("default"));
        settings.secrets.portable_passphrase =
            Some(secrecy::SecretString::from("synthetic default"));
        let mut profile = SecretBackendProfile::new("separate".into(), kind, dir.path());
        profile.settings.portable_file_path = Some(dir.path().join("profile"));
        profile.settings.portable_passphrase =
            Some(secrecy::SecretString::from("synthetic profile"));
        let mut conn = vault_connection("web", None);
        conn.secret_backend = Some(profile.id);
        conn.spa_config = Some(rustconn_core::connection::SpaConfig {
            hmac_key_in_vault: true,
            ..Default::default()
        });
        settings.secrets.backend_profiles.push(profile);
        let password = import_store_key(&[], &conn, kind).unwrap();
        let spa = spa_secret_key(conn.id, SpaKeyKind::Hmac);
        let stores = [
            &settings.secrets,
            &settings.secrets.backend_profiles[0].settings,
        ];
        let creds = rustconn_core::models::Credentials {
            username: None,
            password: Some(secrecy::SecretString::from("synthetic value")),
            domain: None,
        };
        for store in stores {
            for key in [&password, &spa] {
                dispatch_vault_op(store, key, VaultOp::Store(&creds)).unwrap();
            }
        }
        delete_trashed_vault_credential(&settings, &[], &conn, &[]).unwrap();
        for (i, store) in stores.into_iter().enumerate() {
            assert_eq!(
                dispatch_vault_op(store, &spa, VaultOp::Retrieve)
                    .unwrap()
                    .is_some(),
                i == 1
            );
            assert_eq!(
                dispatch_vault_op(store, &password, VaultOp::Retrieve)
                    .unwrap()
                    .is_some(),
                i == 0
            );
        }
    }

    #[test]
    fn profile_move_skips_the_same_keepass_record_for_connections_and_groups() {
        use rustconn_core::config::{AppSettings, SecretBackendProfile};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("db.kdbx");
        let alias = dir.path().join("alias.kdbx");
        std::fs::write(&path, b"not a real database").unwrap();
        std::fs::hard_link(&path, &alias).unwrap();
        let mut settings = AppSettings::default();
        let mut group = ConnectionGroup::new("group".into());
        let conn = Connection::new_ssh("host".into(), "host.example".into(), 22);
        let mut sides = Vec::new();
        for db in [path, alias] {
            let mut p =
                SecretBackendProfile::new("vault".into(), SecretBackendType::KdbxFile, dir.path());
            p.settings.kdbx_enabled = true;
            p.settings.kdbx_path = Some(db);
            group.secret_backend = Some(p.id);
            sides.push(group.clone());
            settings.secrets.backend_profiles.push(p);
        }
        let [old, new] = sides.as_slice() else {
            unreachable!()
        };
        let mut conn = conn;
        conn.password_source = rustconn_core::models::PasswordSource::Vault;
        conn.group_id = Some(group.id);
        let before = std::slice::from_ref(old);
        let after = std::slice::from_ref(new);
        assert_eq!(
            crate::async_utils::with_runtime(|rt| {
                let mut groups = after.to_vec();
                groups[0].password_source = Some(rustconn_core::models::PasswordSource::Vault);
                let plan = group_password_move(&groups, &[], group.id, old.secret_backend);
                perform_group_move(&settings, &plan, rt)
            })
            .unwrap(),
            Ok((Vec::new(), Vec::new()))
        );
        assert!(
            copy_connection_password(&settings, before, after, &conn, &conn, None)
                .unwrap()
                .is_none()
        );
    }
    #[test]
    fn copy_survives_a_failed_source_removal() {
        let warning = finish_profile_copy(
            true,
            true,
            || Err("synthetic private detail".into()),
            "partial copy".into(),
        );
        assert_eq!(warning.as_deref(), Some("partial copy"));
    }
    #[test]
    fn ambiguous_remote_record_is_copied_without_calling_delete() {
        use rustconn_core::config::SecretBackendProfile;
        let profile = |name: &str| {
            SecretBackendProfile::new(
                name.into(),
                SecretBackendType::Bitwarden,
                std::path::Path::new("/data"),
            )
        };
        let old = profile("one");
        let new = profile("two");
        let same = same_profile_store(&old.settings, &new.settings);
        assert!(same.is_none());
        assert!(
            finish_profile_copy(
                same == Some(false),
                true,
                || panic!("ambiguous source removed"),
                "partial copy".into()
            )
            .is_some()
        );
    }
    #[test]
    fn settings_for_profile_narrows_to_the_profile() {
        let profile = rustconn_core::config::SecretBackendProfile::new(
            "Work".into(),
            SecretBackendType::Bitwarden,
            std::path::Path::new("/data"),
        );
        let id = profile.id;
        let mut settings = rustconn_core::config::AppSettings::default();
        settings.secrets.preferred_backend = SecretBackendType::LibSecret;
        settings.secrets.backend_profiles.push(profile);

        let narrowed = settings_for_profile(&settings, Some(id));
        assert_eq!(
            narrowed.secrets.preferred_backend,
            SecretBackendType::Bitwarden
        );
        assert!(matches!(narrowed, std::borrow::Cow::Owned(_)));
        // Narrowing again changes nothing: a profile lists no profiles.
        let twice = settings_for_profile(&narrowed, Some(id));
        assert_eq!(
            twice.secrets.preferred_backend,
            SecretBackendType::Bitwarden
        );

        assert!(matches!(
            settings_for_profile(&settings, None),
            std::borrow::Cow::Borrowed(_)
        ));
        assert_eq!(
            settings_for_profile(&settings, Some(uuid::Uuid::new_v4()))
                .secrets
                .preferred_backend,
            SecretBackendType::LibSecret
        );
    }

    #[test]
    fn vault_entries_are_offered_when_the_default_or_a_profile_lists_them() {
        let mut secrets = rustconn_core::config::SecretSettings {
            preferred_backend: SecretBackendType::LibSecret,
            ..Default::default()
        };
        // One backend, the keyring: nothing to choose from, no menu item.
        assert!(!vault_entries_available(&secrets));
        let profile = rustconn_core::config::SecretBackendProfile::new(
            "Work".into(),
            SecretBackendType::Bitwarden,
            std::path::Path::new("/data"),
        );
        secrets.backend_profiles.push(profile);
        assert!(vault_entries_available(&secrets));
        secrets.preferred_backend = SecretBackendType::Pass;
        secrets.backend_profiles.clear();
        assert!(vault_entries_available(&secrets));
    }

    #[test]
    fn a_missing_profile_always_means_the_default_backend() {
        let profile = rustconn_core::config::SecretBackendProfile::new(
            "Work".into(),
            SecretBackendType::Bitwarden,
            std::path::Path::new("/data"),
        );
        let id = profile.id;
        let mut settings = rustconn_core::config::AppSettings::default();
        settings.secrets.preferred_backend = SecretBackendType::LibSecret;
        settings.secrets.backend_profiles.push(profile);

        let backend = |profile| {
            settings_for_profile(&settings, profile)
                .secrets
                .preferred_backend
        };
        assert_eq!(backend(Some(id)), SecretBackendType::Bitwarden);
        assert_eq!(backend(None), SecretBackendType::LibSecret);
        // Removed, or chosen on another computer: the default backend, for a
        // read, a write and a delete alike (they all start here).
        assert_eq!(
            backend(Some(uuid::Uuid::new_v4())),
            SecretBackendType::LibSecret
        );
    }

    fn default_secret_settings(backend: SecretBackendType) -> SecretSettings {
        SecretSettings {
            preferred_backend: backend,
            kdbx_enabled: false,
            kdbx_path: None,
            kdbx_key_file: None,
            kdbx_password: None,
            enable_fallback: false,
            ..Default::default()
        }
    }

    // ── resolve_global_variables_for (issue #516) ────────────────────

    /// The cache answers every read in these tests, so none reaches a vault.
    /// The cache is process-wide and `invalidate_global_secret_cache` clears all
    /// of it, so every test that touches it holds this lock.
    static CACHE_TESTS: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn cache_lock() -> std::sync::MutexGuard<'static, ()> {
        CACHE_TESTS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn settings_with(vars: Vec<rustconn_core::Variable>) -> rustconn_core::config::AppSettings {
        rustconn_core::config::AppSettings {
            global_variables: vars,
            ..Default::default()
        }
    }

    fn seed(name: &str, value: &str) {
        store_global_secret(name, &zeroize::Zeroizing::new(value.to_string()));
    }

    fn value_of(vars: &[rustconn_core::Variable], name: &str) -> String {
        vars.iter()
            .find(|v| v.name == name)
            .map(|v| v.value.clone())
            .unwrap_or_default()
    }

    #[test]
    fn only_the_wanted_secret_is_read() {
        let _guard = cache_lock();
        seed("t516_used", "u");
        seed("t516_unused", "x");
        let settings = settings_with(vec![
            rustconn_core::Variable::new_secret("t516_used", ""),
            rustconn_core::Variable::new_secret("t516_unused", ""),
        ]);
        let wanted = std::collections::BTreeSet::from(["t516_used".to_string()]);
        let vars = resolve_global_variables_for(&settings, &wanted);
        assert_eq!(value_of(&vars, "t516_used"), "u");
        assert_eq!(value_of(&vars, "t516_unused"), "");
    }

    #[test]
    fn nothing_wanted_reads_no_secret() {
        let _guard = cache_lock();
        seed("t516_none", "x");
        let settings = settings_with(vec![rustconn_core::Variable::new_secret("t516_none", "")]);
        let vars = resolve_global_variables_for(&settings, &std::collections::BTreeSet::new());
        assert_eq!(value_of(&vars, "t516_none"), "");
    }

    /// A secret whose value references another secret pulls that one in too,
    /// because `VariableManager` expands the value; a cycle between two secrets
    /// ends after one read each.
    #[test]
    fn a_reference_inside_a_secret_value_is_followed() {
        let _guard = cache_lock();
        seed("t516_outer", "pre-${t516_inner}");
        seed("t516_inner", "in");
        seed("t516_loop_a", "${t516_loop_b}");
        seed("t516_loop_b", "${t516_loop_a}");
        let settings = settings_with(vec![
            rustconn_core::Variable::new_secret("t516_outer", ""),
            rustconn_core::Variable::new_secret("t516_inner", ""),
            rustconn_core::Variable::new_secret("t516_loop_a", ""),
            rustconn_core::Variable::new_secret("t516_loop_b", ""),
        ]);
        let wanted =
            std::collections::BTreeSet::from(["t516_outer".to_string(), "t516_loop_a".to_string()]);
        let vars = resolve_global_variables_for(&settings, &wanted);
        assert_eq!(value_of(&vars, "t516_inner"), "in");
        assert_eq!(value_of(&vars, "t516_loop_b"), "${t516_loop_a}");
    }

    /// What a connect still has to read before it starts: a secret that is
    /// wanted, empty, not cached and not just found missing. Once a read came
    /// back empty the secret is not missing any more, so a start that waited for
    /// the read does not wait again, and a second read does not reach the vault.
    #[test]
    fn missing_secrets_are_the_wanted_ones_nobody_has_tried() {
        let _guard = cache_lock();
        invalidate_global_secret_cache();
        let settings = settings_with(vec![
            rustconn_core::Variable::new_secret("t516_cold", ""),
            rustconn_core::Variable::new_secret("t516_warm", ""),
            rustconn_core::Variable::new_secret("t516_absent", ""),
            rustconn_core::Variable::new_secret("t516_idle", ""),
            rustconn_core::Variable::new("t516_plain", "v"),
        ]);
        seed("t516_warm", "w");
        note_global_secret_miss("t516_absent");
        let wanted: std::collections::BTreeSet<String> =
            ["t516_cold", "t516_warm", "t516_absent", "t516_plain"]
                .map(String::from)
                .into();
        let missing = missing_global_secrets(&settings, &wanted);
        assert_eq!(
            missing,
            std::collections::BTreeSet::from(["t516_cold".to_string()])
        );

        // A saved variable set forgets the miss, so the next connect asks again.
        invalidate_global_secret_cache();
        assert!(missing_global_secrets(&settings, &wanted).contains("t516_absent"));
    }

    /// Unlocking the vault forgets the misses recorded while it was locked, so
    /// the next connect asks again, and keeps the values already read.
    #[test]
    fn forgetting_misses_keeps_cached_values() {
        let _guard = cache_lock();
        invalidate_global_secret_cache();
        let settings = settings_with(vec![
            rustconn_core::Variable::new_secret("t516_locked", ""),
            rustconn_core::Variable::new_secret("t516_read", ""),
        ]);
        seed("t516_read", "r");
        note_global_secret_miss("t516_locked");
        let wanted: std::collections::BTreeSet<String> =
            ["t516_locked", "t516_read"].map(String::from).into();
        assert!(missing_global_secrets(&settings, &wanted).is_empty());

        forget_global_secret_misses();
        assert_eq!(
            missing_global_secrets(&settings, &wanted),
            std::collections::BTreeSet::from(["t516_locked".to_string()])
        );
        assert_eq!(
            cached_global_secret("t516_read")
                .as_deref()
                .map(String::as_str),
            Some("r")
        );
    }

    /// A prefetch limited to the names nobody reads yet keeps only those.
    #[test]
    fn a_restricted_prefetch_reads_only_the_given_names() {
        let settings = settings_with(Vec::new());
        let job =
            GlobalSecretPrefetch::new(&settings, ["t516_a", "t516_b"].map(String::from).into())
                .restricted_to(&std::collections::BTreeSet::from(["t516_b".to_string()]));
        assert_eq!(
            job.wanted,
            std::collections::BTreeSet::from(["t516_b".to_string()])
        );
    }

    /// A secret found missing is not read from the vault again: the resolve
    /// leaves it empty without a lookup.
    #[test]
    fn a_secret_found_missing_is_not_looked_up_again() {
        let _guard = cache_lock();
        invalidate_global_secret_cache();
        note_global_secret_miss("t516_gone");
        let settings = settings_with(vec![rustconn_core::Variable::new_secret("t516_gone", "")]);
        let wanted = std::collections::BTreeSet::from(["t516_gone".to_string()]);
        let vars = resolve_global_variables_for(&settings, &wanted);
        assert_eq!(value_of(&vars, "t516_gone"), "");
    }

    // ── lookup_identity (issue #353) ─────────────────────────────────

    /// The reporter's Bitwarden case: the only root-search candidate used to be
    /// `rustconn/hanfile03`, because the connect path and both editor buttons
    /// went through a retrieve that carried no name or host. A `RetrieveFor`
    /// must reach the backend with both, so an entry titled `hanfile03` matches.
    #[test]
    fn retrieve_for_hands_the_backend_the_connections_name_and_host() {
        let op = VaultOp::RetrieveFor {
            name: "hanfile03",
            host: "hanfile03.aag.local",
        };
        let identity = lookup_identity("rustconn/hanfile03", &op);
        assert_eq!(identity.key, "rustconn/hanfile03");
        assert_eq!(identity.aliases(), vec!["hanfile03.aag.local", "hanfile03"]);
    }

    /// Every other retrieve — variables, renames, group keys — keeps reading by
    /// its key alone.
    #[test]
    fn plain_retrieve_still_passes_no_aliases() {
        let identity = lookup_identity("rustconn/var/token", &VaultOp::Retrieve);
        assert_eq!(identity.key, "rustconn/var/token");
        assert!(identity.aliases().is_empty());
    }

    #[test]
    fn retrieve_for_drops_a_blank_host() {
        let op = VaultOp::RetrieveFor {
            name: "web",
            host: "  ",
        };
        assert_eq!(lookup_identity("rustconn/web", &op).aliases(), vec!["web"]);
    }

    // ── vault_op_timeout ─────────────────────────────────────────────

    /// The two tiers exist because a CLI-backed backend is child processes and a
    /// network round trip while the rest answer from this machine. Asserted as a
    /// relation rather than as two literals, so retuning either number does not
    /// break the test — only collapsing them back into one would.
    #[test]
    fn a_cli_backed_backend_gets_a_longer_budget_than_a_local_one() {
        let cli = [
            SecretBackendType::Bitwarden,
            SecretBackendType::OnePassword,
            SecretBackendType::Passbolt,
            SecretBackendType::Pass,
            SecretBackendType::ProtonPass,
        ];
        let local = [
            SecretBackendType::LibSecret,
            SecretBackendType::MacOsKeychain,
            SecretBackendType::KeePassXc,
            SecretBackendType::KdbxFile,
            SecretBackendType::EncryptedFile,
            SecretBackendType::PortableEncryptedFile,
        ];

        for remote in cli {
            for near in local {
                assert!(
                    vault_op_timeout(remote) > vault_op_timeout(near),
                    "{remote:?} must outlast {near:?}"
                );
            }
        }
    }

    /// The measurement the budget was chosen from: one Bitwarden store was three
    /// `bw` invocations totalling over ten seconds on the reporter's machine in
    /// issue #312, and the old ten-second budget expired mid-write while `bw`
    /// carried on and completed it. Anything at or below that measurement
    /// reintroduces the bug where a successful store is reported as refused.
    #[test]
    fn the_bitwarden_budget_clears_the_measured_worst_case() {
        let budget = vault_op_timeout(SecretBackendType::Bitwarden);
        assert!(
            budget > std::time::Duration::from_secs(10),
            "10s is the budget that expired mid-write; got {budget:?}"
        );
    }

    /// The message has to state the budget that was applied. It used to say "10s"
    /// as a literal, which would start lying the moment the budget was no longer
    /// ten seconds — which is exactly what this release did.
    #[test]
    fn the_timeout_message_names_the_budget_that_was_applied() {
        let budget = vault_op_timeout(SecretBackendType::Bitwarden);
        let message = vault_op_timed_out("store", budget);

        assert!(message.contains("store"), "operation missing: {message}");
        assert!(
            message.contains(&budget.as_secs().to_string()),
            "budget missing: {message}"
        );
        assert!(
            !message.contains("10s"),
            "still reporting the old hardcoded budget: {message}"
        );
    }

    // ── read-only toggle ─────────────────────────────────────────────

    /// The direct-dispatch path (migrations, deletes, copies, transfers) must
    /// build CLI backends with the persisted read-only toggle, or those writes
    /// ignore read-only mode while the main save path honours it.
    #[test]
    fn single_backend_carries_the_read_only_toggle() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        for (backend_type, settings) in [
            (
                SecretBackendType::OnePassword,
                SecretSettings {
                    onepassword_read_only: true,
                    ..default_secret_settings(SecretBackendType::OnePassword)
                },
            ),
            (
                SecretBackendType::Passbolt,
                SecretSettings {
                    passbolt_read_only: true,
                    ..default_secret_settings(SecretBackendType::Passbolt)
                },
            ),
            (
                SecretBackendType::Pass,
                SecretSettings {
                    pass_read_only: true,
                    ..default_secret_settings(SecretBackendType::Pass)
                },
            ),
            (
                SecretBackendType::ProtonPass,
                SecretSettings {
                    proton_pass_read_only: true,
                    ..default_secret_settings(SecretBackendType::ProtonPass)
                },
            ),
        ] {
            let backend = build_single_backend(&settings, backend_type, &rt).unwrap();
            assert!(
                backend.is_read_only(),
                "{backend_type:?} lost its read-only toggle"
            );
        }
    }

    // ── generate_store_key ───────────────────────────────────────────

    #[test]
    fn store_key_libsecret_format() {
        let key = generate_store_key("My Server", "10.0.0.1", "ssh", SecretBackendType::LibSecret);
        assert_eq!(key, "My Server (ssh)");
    }

    #[test]
    fn store_key_libsecret_strips_slashes() {
        let key = generate_store_key(
            "Prod/Web-01",
            "10.0.0.1",
            "ssh",
            SecretBackendType::LibSecret,
        );
        assert_eq!(key, "Prod-Web-01 (ssh)");
    }

    #[test]
    fn store_key_bitwarden_format() {
        let key = generate_store_key("My Server", "10.0.0.1", "ssh", SecretBackendType::Bitwarden);
        assert_eq!(key, "rustconn/My Server");
    }

    #[test]
    fn store_key_empty_name_falls_back_to_host() {
        let key = generate_store_key("", "10.0.0.1", "rdp", SecretBackendType::Bitwarden);
        assert_eq!(key, "rustconn/10.0.0.1");
    }

    #[test]
    fn store_key_whitespace_name_falls_back_to_host() {
        let key = generate_store_key("   ", "10.0.0.1", "rdp", SecretBackendType::OnePassword);
        assert_eq!(key, "rustconn/10.0.0.1");
    }

    #[test]
    fn store_key_pass_format() {
        let key = generate_store_key("DB Server", "db.local", "ssh", SecretBackendType::Pass);
        assert_eq!(key, "rustconn/DB Server");
    }

    /// Issue #316, as the invariant that was missing.
    ///
    /// Nothing compared the key the GUI writes against the key the resolver
    /// reads, so the two drifted apart for exactly one case — a connection in no
    /// group — and every existing test used a grouped one. This asserts they are
    /// the same string, which is the only thing the Secret Service cares about:
    /// it matches attributes exactly, so a one-character difference is a miss.
    #[test]
    fn an_ungrouped_connection_is_stored_where_the_resolver_looks() {
        let conn = ssh_connection("admin", None);
        let ours = generate_store_key_for_connection(
            &conn.name,
            &conn.host,
            "ssh",
            SecretBackendType::LibSecret,
            conn.group_id,
            &[],
        );
        assert_eq!(ours, "RustConn/admin (ssh)");
        assert_eq!(
            ours,
            rustconn_core::secret::CredentialResolver::generate_keyring_key_with_hierarchy(
                &conn,
                &[]
            ),
            "the store key and the resolver's lookup key must be one string"
        );
    }

    #[test]
    fn a_grouped_connection_still_is() {
        // The case that worked, so the fix cannot have been a swap.
        let group = ConnectionGroup::new("oracle".to_string());
        let conn = ssh_connection("admin", Some(group.id));
        let groups = std::slice::from_ref(&group);
        let ours = generate_store_key_for_connection(
            &conn.name,
            &conn.host,
            "ssh",
            SecretBackendType::LibSecret,
            conn.group_id,
            groups,
        );
        assert_eq!(ours, "RustConn/oracle/admin (ssh)");
        assert_eq!(
            ours,
            rustconn_core::secret::CredentialResolver::generate_keyring_key_with_hierarchy(
                &conn, groups
            )
        );
    }

    /// The distinction the bug turned on, pinned so it cannot be "simplified".
    ///
    /// `Some("")` is an ungrouped connection and keeps the prefix; `None` is the
    /// pre-0.19.18 flat key and belongs to no connection. They are not
    /// interchangeable, and reading them as if they were is issue #316.
    #[test]
    fn an_empty_group_path_is_not_the_same_as_no_group_path() {
        let with_prefix = generate_store_key_with_group(
            "admin",
            "10.0.0.1",
            "ssh",
            SecretBackendType::LibSecret,
            Some(""),
        );
        let legacy = generate_store_key_with_group(
            "admin",
            "10.0.0.1",
            "ssh",
            SecretBackendType::LibSecret,
            None,
        );
        assert_eq!(with_prefix, "RustConn/admin (ssh)");
        assert_eq!(legacy, "admin (ssh)");
        assert_ne!(with_prefix, legacy);
    }

    /// Quick-connect keeps the flat key: it has no connection, so it has no group
    /// and no entry under a prefixed key either.
    #[test]
    fn a_connectionless_save_still_uses_the_flat_key() {
        let key = generate_store_key("admin", "10.0.0.1", "ssh", SecretBackendType::LibSecret);
        assert_eq!(key, "admin (ssh)");
    }

    /// On macOS the libsecret choice, a KeePass setting the vault falls back
    /// from and the Keychain itself all resolve to the Keychain backend.
    /// Building it opens no Keychain item.
    #[cfg(target_os = "macos")]
    #[test]
    fn keyring_shaped_backends_are_the_keychain_on_macos() {
        let rt = tokio::runtime::Runtime::new().expect("runtime");
        for backend in [
            SecretBackendType::MacOsKeychain,
            SecretBackendType::LibSecret,
            SecretBackendType::KeePassXc,
            SecretBackendType::KdbxFile,
        ] {
            let settings = default_secret_settings(backend);
            let built = build_single_backend(&settings, backend, &rt)
                .expect("the Keychain backend needs no unlock to build");
            assert_eq!(built.backend_id(), "macos_keychain", "{backend:?}");
        }
    }

    #[test]
    fn store_key_macos_keychain_is_hierarchical_like_libsecret() {
        // The resolver reads the Keychain through the hierarchical keyring path,
        // so the store key must match it rather than the flat "rustconn/{name}".
        let key = generate_store_key_with_group(
            "admin",
            "10.0.0.1",
            "ssh",
            SecretBackendType::MacOsKeychain,
            Some("oracle"),
        );
        assert_eq!(key, "RustConn/oracle/admin (ssh)");
    }

    // ── vault_keys_for_connection ────────────────────────────────────

    fn ssh_connection(name: &str, group_id: Option<uuid::Uuid>) -> Connection {
        let mut conn = Connection::new(
            name.to_string(),
            "10.0.0.1".to_string(),
            22,
            rustconn_core::models::ProtocolConfig::Ssh(rustconn_core::models::SshConfig::default()),
        );
        conn.group_id = group_id;
        conn
    }

    #[test]
    fn keyring_keys_lead_with_the_group_scoped_key() {
        // Deleting by the flat key alone left the keyring item behind (#263),
        // because the item is stored under the group-scoped key (#264).
        let group = ConnectionGroup::new("oracle".to_string());
        let conn = ssh_connection("admin", Some(group.id));
        let keys = vault_keys_for_connection(
            std::slice::from_ref(&group),
            &conn,
            "ssh",
            SecretBackendType::LibSecret,
        );

        assert_eq!(
            keys.first().map(String::as_str),
            Some("RustConn/oracle/admin (ssh)")
        );
        assert!(
            keys.iter().any(|k| k == "admin (ssh)"),
            "legacy flat key must stay in the cleanup set: {keys:?}"
        );
        assert!(
            keys.iter().any(|k| *k == conn.id.to_string()),
            "UUID key must stay in the cleanup set: {keys:?}"
        );
    }

    #[test]
    fn keyring_keys_differ_between_groups_for_the_same_name() {
        // The collision from issue #264: two "admin" connections in different
        // groups must never share a primary key.
        let oracle = ConnectionGroup::new("oracle".to_string());
        let pve = ConnectionGroup::new("pve".to_string());
        let groups = vec![oracle.clone(), pve.clone()];

        let in_oracle = ssh_connection("admin", Some(oracle.id));
        let in_pve = ssh_connection("admin", Some(pve.id));

        let oracle_key =
            vault_keys_for_connection(&groups, &in_oracle, "ssh", SecretBackendType::LibSecret);
        let pve_key =
            vault_keys_for_connection(&groups, &in_pve, "ssh", SecretBackendType::LibSecret);

        assert_eq!(
            oracle_key.first().map(String::as_str),
            Some("RustConn/oracle/admin (ssh)")
        );
        assert_eq!(
            pve_key.first().map(String::as_str),
            Some("RustConn/pve/admin (ssh)")
        );
        assert_ne!(oracle_key.first(), pve_key.first());
    }

    #[test]
    fn flat_backend_keys_use_the_rustconn_prefix() {
        let conn = ssh_connection("admin", None);
        let keys = vault_keys_for_connection(&[], &conn, "ssh", SecretBackendType::Bitwarden);
        assert_eq!(keys.first().map(String::as_str), Some("rustconn/admin"));
    }

    #[test]
    fn stored_credentials_are_the_same_only_when_every_field_agrees() {
        use rustconn_core::models::Credentials;
        let base = Credentials::with_password("admin", "secret");
        assert!(same_stored_credentials(
            &base,
            &Credentials::with_password("admin", "secret")
        ));
        assert!(!same_stored_credentials(
            &base,
            &Credentials::with_password("admin", "other")
        ));
        assert!(!same_stored_credentials(
            &base,
            &Credentials::with_password("root", "secret")
        ));
    }

    // ── settings fixtures ────────────────────────────────────────────

    fn app_settings(backend: SecretBackendType) -> rustconn_core::config::AppSettings {
        rustconn_core::config::AppSettings {
            secrets: default_secret_settings(backend),
            ..Default::default()
        }
    }

    fn keepass_app_settings() -> rustconn_core::config::AppSettings {
        rustconn_core::config::AppSettings {
            secrets: SecretSettings {
                preferred_backend: SecretBackendType::KeePassXc,
                kdbx_enabled: true,
                kdbx_path: Some("/tmp/does-not-need-to-exist.kdbx".into()),
                ..Default::default()
            },
            ..Default::default()
        }
    }

    // ── credential transfer ──────────────────────────────────────────
    //
    // The transfer's correctness is entirely a claim about *agreement*: the key it
    // writes has to be the key the save path would have written and the resolver
    // will later look for. Nothing in the type system enforces that, so these
    // tests pin it per backend shape.

    /// A vault-backed connection, since the plan only includes those.
    fn vault_connection(name: &str, group_id: Option<uuid::Uuid>) -> Connection {
        let mut conn = ssh_connection(name, group_id);
        conn.password_source = rustconn_core::models::PasswordSource::Vault;
        conn
    }

    #[test]
    fn an_old_key_is_in_use_when_any_key_of_another_connection_matches() {
        let old = vec!["rustconn/web".to_string(), "rustconn/legacy".to_string()];
        let others = vec![vec![
            "rustconn/db".to_string(),
            "rustconn/legacy".to_string(),
        ]];
        assert_eq!(keys_used_by_others(&old, &others), vec!["rustconn/legacy"]);
        assert!(keys_used_by_others(&old, &[]).is_empty());
        assert!(keys_used_by_others(&old, &[vec!["rustconn/x".to_string()]]).is_empty());
    }

    // ── Trash guard: a live twin keeps the shared entry ──────────────
    //
    // Group Sync recreates a connection it cannot match and trashes the old
    // copy, so the Trash can hold a predecessor with the name, the group and
    // the protocol of a live connection — everything a vault key is built
    // from. Deleting the predecessor's credential deleted the live password.

    #[test]
    fn a_trashed_twin_of_a_live_connection_keeps_its_keyring_entry() {
        let settings = app_settings(SecretBackendType::LibSecret);
        let group = ConnectionGroup::new("production-servers".to_string());
        let groups = std::slice::from_ref(&group);
        let trashed = vault_connection("bastion", Some(group.id));
        let live = vec![vault_connection("bastion", Some(group.id))];

        let twin = live_connection_sharing_vault_key(&settings, groups, &trashed, &live);
        assert_eq!(twin.map(|c| c.id), Some(live[0].id));
    }

    #[test]
    fn a_trashed_connection_with_a_key_of_its_own_is_deleted() {
        let settings = app_settings(SecretBackendType::LibSecret);
        let prod = ConnectionGroup::new("Prod".to_string());
        let staging = ConnectionGroup::new("Staging".to_string());
        let groups = vec![prod.clone(), staging.clone()];
        let trashed = vault_connection("web", Some(prod.id));
        // The same name in another group, another name in the same group:
        // neither shares the group-scoped keyring key.
        let live = vec![
            vault_connection("web", Some(staging.id)),
            vault_connection("db", Some(prod.id)),
        ];

        let twin = live_connection_sharing_vault_key(&settings, &groups, &trashed, &live);
        assert!(twin.is_none());
    }

    #[test]
    fn a_trashed_twin_keeps_its_keepass_entry() {
        let settings = keepass_app_settings();
        let group = ConnectionGroup::new("production-servers".to_string());
        let groups = std::slice::from_ref(&group);
        let trashed = vault_connection("bastion", Some(group.id));
        let twin = vault_connection("bastion", Some(group.id));
        let mut over_rdp = vault_connection("bastion", Some(group.id));
        over_rdp.protocol_config =
            rustconn_core::models::ProtocolConfig::Rdp(rustconn_core::models::RdpConfig::default());

        // The entry the delete removes is the one the twin resolves to.
        assert_eq!(
            kdbx_connection_entry(groups, &trashed, "ssh"),
            "RustConn/production-servers/bastion (ssh)"
        );
        let live = std::slice::from_ref(&twin);
        assert!(live_connection_sharing_vault_key(&settings, groups, &trashed, live).is_some());

        // Another protocol is another entry ("… (rdp)"), so nothing is kept.
        let live = std::slice::from_ref(&over_rdp);
        assert!(live_connection_sharing_vault_key(&settings, groups, &trashed, live).is_none());
    }

    /// Bitwarden and the other flat backends key on the name alone, so a
    /// same-named live connection in any group resolves to the trashed one's
    /// entry.
    #[test]
    fn a_flat_key_is_shared_across_groups() {
        let settings = app_settings(SecretBackendType::Bitwarden);
        let prod = ConnectionGroup::new("Prod".to_string());
        let staging = ConnectionGroup::new("Staging".to_string());
        let groups = vec![prod.clone(), staging.clone()];
        let trashed = vault_connection("web", Some(prod.id));
        let live = vec![vault_connection("web", Some(staging.id))];

        let twin = live_connection_sharing_vault_key(&settings, &groups, &trashed, &live);
        assert!(twin.is_some());
    }

    /// A live connection reading an entry chosen in the vault may be reading
    /// the trashed one's own entry (its id is opaque), so the Trash keeps it,
    /// unless the chosen entry is provably in another store.
    #[test]
    fn a_chosen_entry_in_the_same_store_keeps_the_trashed_entry() {
        use rustconn_core::config::SecretBackendProfile;
        let mut settings = app_settings(SecretBackendType::Bitwarden);
        let trashed = vault_connection("web", None);
        let mut chooser = vault_connection("db", None);
        chooser.vault_entry = Some(rustconn_core::models::VaultEntryRef {
            id: "0f1e2d3c".into(),
            name: "RustConn: rustconn/web".into(),
        });
        let live = std::slice::from_ref(&chooser);
        let twin = live_connection_sharing_vault_key(&settings, &[], &trashed, live);
        assert_eq!(twin.map(|c| c.id), Some(chooser.id));

        // The switch off: the connection reads RustConn's own entry again.
        let mut own = chooser.clone();
        own.vault_entry_off = true;
        let live = std::slice::from_ref(&own);
        assert!(live_connection_sharing_vault_key(&settings, &[], &trashed, live).is_none());

        // A chosen entry in a backend of another type is another store.
        let profile = SecretBackendProfile::new(
            "keyring".into(),
            SecretBackendType::LibSecret,
            std::path::Path::new("/unused"),
        );
        chooser.secret_backend = Some(profile.id);
        settings.secrets.backend_profiles.push(profile);
        let live = std::slice::from_ref(&chooser);
        assert!(live_connection_sharing_vault_key(&settings, &[], &trashed, live).is_none());
    }

    /// Two `web` connections in different groups share `rustconn/web` on a
    /// flat backend. Renaming one copies the password to its new key and
    /// leaves the shared key to the other; with no other owner it moves.
    #[test]
    fn a_rename_keeps_a_flat_key_another_connection_uses() {
        use rustconn_core::models::Credentials;
        let dir = tempfile::tempdir().unwrap();
        let kind = SecretBackendType::PortableEncryptedFile;
        let mut settings = app_settings(kind);
        settings.secrets.portable_file_path = Some(dir.path().join("store"));
        settings.secrets.portable_passphrase = Some("synthetic".into());
        let groups = [
            ConnectionGroup::new("Prod".into()),
            ConnectionGroup::new("Test".into()),
        ];
        let prod = vault_connection("web", Some(groups[0].id));
        let test = vault_connection("web", Some(groups[1].id));
        let shared = import_store_key(&groups, &prod, kind).unwrap();
        assert_eq!(import_store_key(&groups, &test, kind), Some(shared.clone()));
        let creds = Credentials::with_password("test", "shared");
        dispatch_vault_op(&settings.secrets, &shared, VaultOp::Store(&creds)).unwrap();
        let mut renamed = prod.clone();
        renamed.name = "web2".into();
        let new_key = import_store_key(&groups, &renamed, kind).unwrap();
        let read =
            |key: &str| dispatch_vault_op(&settings.secrets, key, VaultOp::Retrieve).unwrap();

        // The editor's cleanup after a typed password checks the same thing.
        let live = [renamed.clone(), test.clone()];
        assert!(previous_password(&settings, &groups, &prod, &renamed, &live).is_none());
        assert!(previous_password(&settings, &groups, &prod, &renamed, &live[..1]).is_some());

        rename_vault_credential(&settings, &groups, &renamed, "web", "ssh", &live).unwrap();
        assert_eq!(read(&new_key), Some(creds.clone()));
        assert_eq!(read(&shared), Some(creds.clone()), "the other web keeps it");

        dispatch_vault_op(&settings.secrets, &new_key, VaultOp::Delete).unwrap();
        rename_vault_credential(&settings, &groups, &renamed, "web", "ssh", &live[..1]).unwrap();
        assert_eq!(read(&new_key), Some(creds));
        assert_eq!(read(&shared), None, "no other owner: the password moved");
    }

    /// A rename of a connection with a backend profile of its own migrates
    /// inside that profile (Simple Sync passes the merged copy, A1-F1), from
    /// the application's settings as they are (not narrowed twice).
    #[test]
    fn a_rename_moves_the_password_inside_the_connections_profile() {
        use rustconn_core::config::SecretBackendProfile;
        use rustconn_core::models::Credentials;
        let dir = tempfile::tempdir().unwrap();
        let kind = SecretBackendType::PortableEncryptedFile;
        let mut settings = app_settings(kind);
        settings.secrets.portable_file_path = Some(dir.path().join("default"));
        settings.secrets.portable_passphrase = Some("synthetic".into());
        let mut profile = SecretBackendProfile::new("work".into(), kind, dir.path());
        profile.settings.portable_file_path = Some(dir.path().join("work"));
        profile.settings.portable_passphrase = Some("synthetic".into());
        let mut conn = vault_connection("web", None);
        conn.secret_backend = Some(profile.id);
        let store = profile.settings.clone();
        settings.secrets.backend_profiles.push(profile);
        let old_key = import_store_key(&[], &conn, kind).unwrap();
        let creds = Credentials::with_password("test", "work");
        dispatch_vault_op(&store, &old_key, VaultOp::Store(&creds)).unwrap();
        let mut renamed = conn.clone();
        renamed.name = "web2".into();
        let new_key = import_store_key(&[], &renamed, kind).unwrap();

        let live = std::slice::from_ref(&renamed);
        rename_vault_credential(&settings, &[], &renamed, "web", "ssh", live).unwrap();
        let read = |key: &str| dispatch_vault_op(&store, key, VaultOp::Retrieve).unwrap();
        assert_eq!(read(&new_key), Some(creds));
        assert_eq!(read(&old_key), None);
        assert_eq!(
            dispatch_vault_op(&settings.secrets, &new_key, VaultOp::Retrieve).unwrap(),
            None,
            "nothing lands in the default backend"
        );
    }

    /// The editor drops a cross-profile copy only when the connection's
    /// password moved meanwhile, not for any change to it.
    #[test]
    fn only_a_moved_password_changes_the_password_address() {
        let settings = app_settings(SecretBackendType::Bitwarden);
        let old = vault_connection("web", None);
        let mut connected = old.clone();
        connected.last_connected = Some(chrono::Utc::now());
        assert!(same_password_address(&settings, &[], &connected, &old));
        let mut renamed = old.clone();
        renamed.name = "web2".into();
        assert!(!same_password_address(&settings, &[], &renamed, &old));
        let mut prompted = old.clone();
        prompted.password_source = rustconn_core::models::PasswordSource::Prompt;
        assert!(!same_password_address(&settings, &[], &prompted, &old));
        let mut other_profile = old.clone();
        other_profile.secret_backend = Some(uuid::Uuid::new_v4());
        assert!(!same_password_address(&settings, &[], &other_profile, &old));
    }

    /// A connection never protects itself: a caller that passes every
    /// connection, the trashed one included, still gets the entry deleted.
    #[test]
    fn a_trashed_connection_is_not_its_own_twin() {
        let settings = app_settings(SecretBackendType::LibSecret);
        let trashed = vault_connection("web", None);
        let live = std::slice::from_ref(&trashed);
        assert!(live_connection_sharing_vault_key(&settings, &[], &trashed, live).is_none());
    }

    // ── P1: global secret cache ───────────────────────────────────────────

    #[test]
    fn an_unknown_global_secret_is_a_miss() {
        // SHALL CONTINUE TO: a name never resolved (a vault miss is not cached)
        // reads as absent, so the next connect re-queries the vault.
        assert!(cached_global_secret("p1_never_stored_var_xyz").is_none());
    }

    /// Store → hit → invalidate → miss, as one serial test because the cache is
    /// a process-global static: splitting these across parallel tests would let
    /// one test's `invalidate_global_secret_cache` (which clears the whole map)
    /// race another's stored key.
    #[test]
    fn store_hit_then_invalidate_is_a_miss() {
        let _guard = cache_lock();
        let name = "p1_cache_lifecycle_var";
        let secret = zeroize::Zeroizing::new("top-secret-value".to_string());

        store_global_secret(name, &secret);
        let got = cached_global_secret(name).expect("a freshly stored secret is a cache hit");
        assert_eq!(*got, *secret);

        invalidate_global_secret_cache();
        assert!(
            cached_global_secret(name).is_none(),
            "invalidation must clear the cached secret so an edited value is not served stale"
        );
    }

    // ── R1.0 golden keys (`.agents/tasks/0.28.0/r1-vault-planners-plan.md`) ──
    //
    // `rustconn-cli/src/commands/secret.rs` holds the same fixture and the same
    // expected lines in `vault_key_golden_tests`; when one side changes, the
    // other must change with it, byte for byte.

    fn golden_fixture() -> (Vec<ConnectionGroup>, Vec<Connection>) {
        let fixed = uuid::Uuid::from_u128;
        let mut prod = ConnectionGroup::new("Prod".to_string());
        prod.id = fixed(1);
        let mut db_group = ConnectionGroup::with_parent("DB".to_string(), prod.id);
        db_group.id = fixed(2);
        let mut db = Connection::new_ssh("db".to_string(), "10.0.0.5".to_string(), 22);
        db.id = fixed(3);
        db.group_id = Some(db_group.id);
        let mut web = Connection::new_rdp("web".to_string(), "10.0.0.6".to_string(), 3389);
        web.id = fixed(4);
        (vec![prod, db_group], vec![db, web])
    }

    fn golden_settings(backend: SecretBackendType) -> rustconn_core::config::AppSettings {
        if backend == SecretBackendType::KdbxFile {
            rustconn_core::config::AppSettings {
                secrets: SecretSettings {
                    preferred_backend: backend,
                    kdbx_enabled: true,
                    kdbx_path: Some("/tmp/does-not-need-to-exist.kdbx".into()),
                    ..Default::default()
                },
                ..Default::default()
            }
        } else {
            app_settings(backend)
        }
    }

    /// The key a connection is stored under, the way the save path derives it.
    fn golden_key(
        settings: &rustconn_core::config::AppSettings,
        conn: &Connection,
        groups: &[ConnectionGroup],
    ) -> String {
        let protocol = conn.protocol_config.protocol_type().as_str().to_lowercase();
        if settings.secrets.kdbx_enabled {
            let base = rustconn_core::secret::KeePassHierarchy::build_entry_path(conn, groups);
            format!("{base} ({protocol})")
        } else {
            let backend = select_backend_for_load(&settings.secrets);
            vault_keys_for_connection(groups, conn, &protocol, backend)
                .into_iter()
                .next()
                .unwrap()
        }
    }

    fn golden_lines() -> Vec<String> {
        let (groups, conns) = golden_fixture();
        let mut out = Vec::new();
        for backend in [
            SecretBackendType::LibSecret,
            SecretBackendType::MacOsKeychain,
            SecretBackendType::Bitwarden,
            SecretBackendType::KdbxFile,
        ] {
            let settings = golden_settings(backend);
            for conn in &conns {
                out.push(format!(
                    "{backend:?} {}: {}",
                    conn.name,
                    golden_key(&settings, conn, &groups)
                ));
            }
            let mut renamed_group = groups.clone();
            renamed_group[1].name = "Data".to_string();
            let mut moved = conns[0].clone();
            moved.group_id = Some(groups[0].id);
            let mut renamed = conns[0].clone();
            renamed.name = "dba".to_string();
            let edits = [
                ("group renamed", renamed_group, conns[0].clone()),
                ("connection moved", groups.clone(), moved),
                ("connection renamed", groups.clone(), renamed),
            ];
            for (label, new_groups, new_conn) in edits {
                let line = match plan_vault_key_migration(
                    &settings,
                    &groups,
                    &new_groups,
                    &conns[0],
                    &new_conn,
                ) {
                    Some(plan) => format!(
                        "{backend:?} {label}: {} -> {}",
                        plan.old_keys[0], plan.new_key
                    ),
                    None => format!("{backend:?} {label}: unchanged"),
                };
                out.push(line);
            }
        }
        out
    }

    const PINNED: [&str; 20] = [
        "LibSecret db: RustConn/Prod/DB/db (ssh)",
        "LibSecret web: RustConn/web (rdp)",
        "LibSecret group renamed: RustConn/Prod/DB/db (ssh) -> RustConn/Prod/Data/db (ssh)",
        "LibSecret connection moved: RustConn/Prod/DB/db (ssh) -> RustConn/Prod/db (ssh)",
        "LibSecret connection renamed: RustConn/Prod/DB/db (ssh) -> RustConn/Prod/DB/dba (ssh)",
        "MacOsKeychain db: RustConn/Prod/DB/db (ssh)",
        "MacOsKeychain web: RustConn/web (rdp)",
        "MacOsKeychain group renamed: RustConn/Prod/DB/db (ssh) -> RustConn/Prod/Data/db (ssh)",
        "MacOsKeychain connection moved: RustConn/Prod/DB/db (ssh) -> RustConn/Prod/db (ssh)",
        "MacOsKeychain connection renamed: RustConn/Prod/DB/db (ssh) -> RustConn/Prod/DB/dba (ssh)",
        "Bitwarden db: rustconn/db",
        "Bitwarden web: rustconn/web",
        "Bitwarden group renamed: unchanged",
        "Bitwarden connection moved: unchanged",
        "Bitwarden connection renamed: rustconn/db -> rustconn/dba",
        "KdbxFile db: RustConn/Prod/DB/db (ssh)",
        "KdbxFile web: RustConn/web (rdp)",
        "KdbxFile group renamed: RustConn/Prod/DB/db (ssh) -> RustConn/Prod/Data/db (ssh)",
        "KdbxFile connection moved: RustConn/Prod/DB/db (ssh) -> RustConn/Prod/db (ssh)",
        "KdbxFile connection renamed: RustConn/Prod/DB/db (ssh) -> RustConn/Prod/DB/dba (ssh)",
    ];

    #[test]
    fn vault_key_planners_match_the_pinned_fixture() {
        assert_eq!(golden_lines(), PINNED);
    }

    /// A background sync is tracked per account: a second read of the same
    /// account starts none, another account's read starts its own. Each
    /// account has its own lock, so one's sync holds up no other.
    #[test]
    fn background_syncs_are_per_account() {
        let home = std::path::Path::new("/nonexistent/rustconn-test/refresh-home");
        let work = std::path::Path::new("/nonexistent/rustconn-test/refresh-work");
        assert!(super::start_refresh(Some(home)));
        assert!(!super::start_refresh(Some(home)), "one sync per account");
        assert!(
            super::start_refresh(Some(work)),
            "another account starts its own"
        );
        super::end_refresh(Some(home));
        assert!(
            super::start_refresh(Some(home)),
            "a finished sync can run again"
        );
        super::end_refresh(Some(home));
        super::end_refresh(Some(work));

        let home_lock = super::bitwarden_account_lock(Some(home));
        let _held = home_lock.lock().expect("home lock");
        assert!(
            super::bitwarden_account_lock(Some(work)).try_lock().is_ok(),
            "a held account lock leaves the other accounts free"
        );
        assert!(
            std::sync::Arc::ptr_eq(&home_lock, &super::bitwarden_account_lock(Some(home))),
            "an account always gets the same lock"
        );
    }

    #[test]
    fn an_edit_to_or_from_an_existing_entry_moves_no_password() {
        let own = Connection::new_ssh("pve".to_string(), "10.0.0.2".to_string(), 22);
        let mut entry = own.clone();
        entry.vault_entry = Some(rustconn_core::models::VaultEntryRef {
            id: "a34d".to_string(),
            name: "Login".to_string(),
        });
        assert!(edit_moves_own_password(&own, &own));
        assert!(!edit_moves_own_password(&own, &entry));
        assert!(!edit_moves_own_password(&entry, &own));
        assert!(!edit_moves_own_password(&entry, &entry));
    }
}
