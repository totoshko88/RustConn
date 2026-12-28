//! Moving vault entries when a connection or group changes.

use super::*;

pub(super) fn previous_password(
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
pub(super) fn edit_moves_own_password(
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
    pub(super) password_groups: Vec<rustconn_core::models::ConnectionGroup>,
    pub(super) other_connections: Vec<rustconn_core::models::Connection>,
    pub(super) from_groups: Vec<rustconn_core::models::ConnectionGroup>,
    pub(super) groups: Vec<rustconn_core::models::ConnectionGroup>,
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
pub(super) fn groups_with_backend(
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
pub(super) struct GroupMoveAddress {
    pub(super) profile: Option<uuid::Uuid>,
    pub(super) database: Option<std::path::PathBuf>,
    pub(super) keys: Vec<String>,
}
impl GroupMoveAddress {
    pub(super) fn settings<'a>(
        &self,
        app: &'a rustconn_core::config::AppSettings,
    ) -> std::borrow::Cow<'a, rustconn_core::config::AppSettings> {
        let mut view = settings_for_profile(app, self.profile);
        if view.secrets.kdbx_path != self.database {
            view.to_mut().secrets.kdbx_path.clone_from(&self.database);
        }
        view
    }
    pub(super) fn same_store(
        &self,
        other: &Self,
        app: &rustconn_core::config::AppSettings,
    ) -> Option<bool> {
        same_profile_store(&self.settings(app).secrets, &other.settings(app).secrets)
    }
    pub(super) fn open(
        &self,
        app: &rustconn_core::config::AppSettings,
        rt: &tokio::runtime::Runtime,
    ) -> Result<TransferPort, String> {
        let view = self.settings(app);
        TransferPort::open(&view, select_backend_for_load(&view.secrets), rt)
    }
}
#[derive(Clone, Copy)]
pub(super) enum PasswordOwner<'a> {
    Connection(&'a rustconn_core::models::Connection),
    Group(&'a rustconn_core::models::ConnectionGroup),
}
impl PasswordOwner<'_> {
    pub(super) fn address(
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
    pub(super) fn label(self, groups: &[rustconn_core::models::ConnectionGroup]) -> String {
        use rustconn_core::secret::KeePassHierarchy;
        match self {
            Self::Connection(c) => KeePassHierarchy::build_entry_path(c, groups),
            Self::Group(g) => KeePassHierarchy::build_group_entry_path(g, groups),
        }
    }
}
pub(super) struct GroupCopy {
    pub(super) source: GroupMoveAddress,
    pub(super) dest: GroupMoveAddress,
    pub(super) item: CredentialTransferItem,
}
impl GroupCopy {
    pub(super) fn new(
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
pub(super) enum CopyCheck<'a> {
    Skip,
    Occupied,
    Ready(Box<ReadyCopy<'a>>),
}
pub(super) struct ReadyCopy<'a> {
    pub(super) source: Option<(TransferPort, &'a str)>,
    pub(super) to: TransferPort,
    pub(super) creds: rustconn_core::models::Credentials,
}
impl GroupCopy {
    pub(super) fn warning(&self, settings: &rustconn_core::config::AppSettings) -> String {
        crate::i18n::i18n_f(
            "Copied {} to {}. Removal from {} was not confirmed.",
            &[
                &self.item.label,
                &profile_label(&settings.secrets, self.dest.profile),
                &profile_label(&settings.secrets, self.source.profile),
            ],
        )
    }
    pub(super) fn prepare<'a>(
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
pub(super) type GroupMoveResult = Result<(Vec<String>, Vec<String>), Vec<String>>;
pub(super) fn perform_group_move(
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
pub(super) fn migrate_group_change_in_backend(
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
pub(super) struct KdbxCrossMove {
    pub(super) from: std::path::PathBuf,
    pub(super) to: std::path::PathBuf,
    pub(super) old_key: String,
    pub(super) new_key: String,
    pub(super) username: String,
    pub(super) url: Option<String>,
}

/// The cross-database counterpart of [`group_rename`]: the group's own entry
/// when the change moved it to another `.kdbx`.
pub(super) fn group_cross_move(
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

pub(super) fn group_rename(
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
pub(super) fn sync_moves_password(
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
pub(super) fn rename_kdbx_entry_if_present(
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
pub(super) fn move_kdbx_entry_between(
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
pub(super) fn same_stored_credentials(
    a: &rustconn_core::models::Credentials,
    b: &rustconn_core::models::Credentials,
) -> bool {
    a.username == b.username && a.domain == b.domain && a.expose_password() == b.expose_password()
}

/// The members of `old_keys` that appear in the key list of any other
/// connection, which therefore must not be deleted after a move.
pub(super) fn keys_used_by_others(old_keys: &[String], others: &[Vec<String>]) -> Vec<String> {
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
pub(super) fn migrate_keyring_entries_on_group_change(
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
pub(super) fn migrate_keepass_entries_on_group_change(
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
