//! Updating a saved connection from an import instead of adding a copy.
//!
//! [`ImportPreview`](super::ImportPreview) alone says which saved connection an
//! imported one matches. An exact duplicate can be updated as it is. A potential one
//! only once the user has confirmed that it is the same, and only then do its host
//! and port replace the saved ones.

use serde_json::{Map, Value};
use uuid::Uuid;

use super::csv_import::default_protocol_config;
use super::preview::{PreviewConnection, PreviewKind};
use crate::models::{Connection, ProtocolConfig, ProtocolType};
use crate::protocol::{is_sensitive_arg, mask_sensitive_args};

/// Settings that hold a command or options the user wrote, which may contain a
/// password in any form. Their values are never shown.
const HIDDEN_KEYS: [&str; 5] = [
    "custom_options",
    "startup_command",
    "proxy_command",
    "command_template",
    "remote_app_args",
];

/// Settings that are maps of named options, not structs. The import adds to them key by
/// key and keeps the saved options it does not name.
const MAP_KEYS: [&str; 1] = ["custom_options"];

/// What stands for a value that is not shown.
const MASK: &str = "****";

/// Settings that name a login. A stored password belongs to the saved one.
const LOGIN_KEYS: [&str; 3] = [
    "username",
    "socks_proxy_username",
    "socks_proxy_password_variable",
];

/// A saved connection with the settings of an import, and what changes in it.
#[derive(Debug, Clone)]
pub struct ConnectionUpdate {
    /// The connection to save in the place of the saved one.
    pub connection: Connection,
    /// What differs from the saved one; never empty.
    pub changes: Vec<FieldChange>,
}

/// One setting an import changes, for display.
///
/// The values are quoted where they are text, so that each fits on one line. A value
/// that is or may contain a password is masked, whole or in part. The two can then
/// look the same although the setting changes; see [`Self::is_hidden`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldChange {
    /// Name of the setting, as in the saved file.
    pub field: String,
    /// Value before the import, `None` if it was not set.
    pub before: Option<String>,
    /// Value after the import.
    pub after: Option<String>,
}

impl FieldChange {
    /// Whether the change is only in what is masked, so that the values shown do not
    /// tell them apart.
    #[must_use]
    pub fn is_hidden(&self) -> bool {
        self.before == self.after
    }
}

/// Why an import leaves a saved connection as it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum NotUpdated {
    /// The entry does not match this saved connection.
    #[error("it matches no saved connection")]
    NoMatch,
    /// Only the name, or only the address, is the same.
    #[error("only its name or its address is the same")]
    NotConfirmed,
    /// The settings of one protocol mean nothing to another.
    #[error("the saved one uses another protocol")]
    OtherProtocol,
    /// A dynamic folder or Group Sync supplies the saved connection, and would undo
    /// the change.
    #[error("a dynamic folder or Group Sync manages the saved one")]
    Managed,
    /// The saved connection already has these settings.
    #[error("nothing differs")]
    Unchanged,
    /// The settings cannot be combined.
    #[error("the settings cannot be combined")]
    Incompatible,
}

impl PreviewConnection {
    /// Returns `saved` with the settings this entry brings.
    ///
    /// Updated are the description, the protocol settings and, if `confirmed`, the
    /// host and port. A setting at its default in the import replaces nothing, and
    /// the tags are added to the saved ones. Everything else is kept, the user name
    /// always, because a stored password belongs to it.
    ///
    /// `confirmed` says that the user picked this very entry. An exact duplicate does
    /// not need it, unless its protocol keeps the address in the protocol settings.
    ///
    /// `jump_host` gives the saved id for the jump host id of the import; the saved
    /// jump host stays if there is none.
    ///
    /// # Errors
    ///
    /// Returns why `saved` stays as it is.
    pub fn update(
        &self,
        saved: &Connection,
        confirmed: bool,
        jump_host: impl Fn(Uuid) -> Option<Uuid>,
    ) -> Result<ConnectionUpdate, NotUpdated> {
        if self.existing_id != Some(saved.id) {
            return Err(NotUpdated::NoMatch);
        }
        if saved.protocol != self.connection.protocol {
            return Err(NotUpdated::OtherProtocol);
        }
        if saved.is_dynamic || saved.sync_origin_id.is_some() {
            return Err(NotUpdated::Managed);
        }
        let same_address = self.kind == PreviewKind::ExactDuplicate && has_address(saved);
        if !confirmed && !same_address {
            return Err(NotUpdated::NotConfirmed);
        }

        // Every field is named, so that one added to `Connection` does not compile
        // until it is put on one of the two lists.
        let Connection {
            // Updated.
            host,
            port,
            protocol_config,
            description,
            tags,
            // Kept.
            id: _,
            name: _,
            protocol: _,
            username: _,
            group_id: _,
            environment: _,
            created_at: _,
            updated_at: _,
            automation: _,
            sort_order: _,
            last_connected: _,
            password_source: _,
            kdbx_path_override: _,
            secret_backend: _,
            secret_backend_off: _,
            vault_entry: _,
            vault_entry_off: _,
            network_mode: _,
            fallback_jump_host_ids: _,
            offer_as_jump_host: _,
            domain: _,
            custom_properties: _,
            pre_connect_task: _,
            post_disconnect_task: _,
            wol_config: _,
            local_variables: _,
            log_config: _,
            key_sequence: _,
            window_mode: _,
            remember_window_position: _,
            window_geometry: _,
            skip_port_check: _,
            is_pinned: _,
            pin_order: _,
            icon: _,
            monitoring_config: _,
            activity_monitor_config: _,
            theme_override: _,
            session_recording_enabled: _,
            highlight_rules: _,
            is_dynamic: _,
            retry_config: _,
            knock_sequence: _,
            spa_config: _,
            postpend: _,
            sync_origin_id: _,
        } = &self.connection;

        let mut updated = saved.clone();
        if confirmed {
            updated.host = super::sanitize_imported_value(host);
            updated.port = *port;
        }
        if description.as_ref().is_some_and(|text| !text.is_empty()) {
            updated.description.clone_from(description);
        }
        for tag in tags {
            // The Remmina importer hands the group over as a tag.
            if !tag.starts_with("remmina:") && !updated.tags.contains(tag) {
                updated.tags.push(tag.clone());
            }
        }
        updated.protocol_config =
            merge_protocol(&saved.protocol_config, protocol_config, saved.protocol)
                .ok_or(NotUpdated::Incompatible)?;
        if let Some(id) = self.connection.jump_host_id().and_then(jump_host) {
            updated.set_jump_host_id(id);
        }

        let changes = changes(saved, &updated).ok_or(NotUpdated::Incompatible)?;
        if changes.is_empty() {
            return Err(NotUpdated::Unchanged);
        }
        updated.touch();
        Ok(ConnectionUpdate {
            connection: updated,
            changes,
        })
    }
}

/// Whether the host and port say where `saved` connects to. For the other protocols
/// the protocol settings do, so two with the same name can have different targets.
fn has_address(saved: &Connection) -> bool {
    !saved.host.is_empty()
        && !matches!(
            saved.protocol,
            ProtocolType::ZeroTrust | ProtocolType::Kubernetes | ProtocolType::Serial
        )
}

/// Returns `saved` with every setting of `file` that is not at its default, except
/// the logins and the jump host.
fn merge_protocol(
    saved: &ProtocolConfig,
    file: &ProtocolConfig,
    protocol: ProtocolType,
) -> Option<ProtocolConfig> {
    let mut merged = object(saved)?;
    let unset = object(&default_protocol_config(protocol))?;
    for (key, mut value) in object(file)? {
        if unset.get(&key) == Some(&value)
            || key == "jump_host_id"
            || LOGIN_KEYS.contains(&key.as_str())
        {
            continue;
        }
        if MAP_KEYS.contains(&key.as_str()) {
            if let (Value::Object(file), Some(Value::Object(own))) = (&value, merged.get(&key)) {
                let mut both = own.clone();
                both.extend(file.clone());
                value = Value::Object(both);
            }
        // Any other nested object is one setting: half of each would make no sense.
        } else if let Value::Object(value) = &mut value {
            for login in LOGIN_KEYS {
                match merged.get(&key).and_then(|saved| saved.get(login)) {
                    Some(own) => value.insert(login.to_owned(), own.clone()),
                    None => value.remove(login),
                };
            }
        }
        merged.insert(key, value);
    }
    serde_json::from_value(Value::Object(merged)).ok()
}

fn object(value: &impl serde::Serialize) -> Option<Map<String, Value>> {
    match serde_json::to_value(value) {
        Ok(Value::Object(map)) => Some(map),
        _ => None,
    }
}

/// The settings that differ, the protocol's own one by one.
fn changes(before: &Connection, after: &Connection) -> Option<Vec<FieldChange>> {
    let flat = |connection: &Connection| {
        let mut fields = object(connection)?;
        if let Some(Value::Object(protocol)) = fields.remove("protocol_config") {
            fields.extend(protocol);
        }
        Some(fields)
    };
    let (before, after) = (flat(before)?, flat(after)?);
    let added = after.keys().filter(|key| !before.contains_key(*key));
    Some(
        before
            .keys()
            .chain(added)
            .filter(|key| before.get(*key) != after.get(*key))
            .map(|key| FieldChange {
                field: key.clone(),
                before: shown(key, before.get(key)),
                after: shown(key, after.get(key)),
            })
            .collect(),
    )
}

/// `value` of the setting `key` as text, with passwords masked; `None` if not set.
fn shown(key: &str, value: Option<&Value>) -> Option<String> {
    value
        .filter(|value| !value.is_null())
        .map(|value| masked(key, value).to_string())
}

fn masked(key: &str, value: &Value) -> Value {
    let hidden = HIDDEN_KEYS.contains(&key);
    match value {
        // Of the options, their names tell what changes.
        Value::Object(map) => map
            .iter()
            .map(|(name, value)| {
                let value = if hidden {
                    Value::from(MASK)
                } else {
                    masked(name, value)
                };
                (name.clone(), value)
            })
            .collect(),
        _ if hidden => Value::from(MASK),
        Value::Array(items) => {
            let args: Option<Vec<String>> = items
                .iter()
                .map(|item| item.as_str().map(str::to_owned))
                .collect();
            match args {
                Some(args) => mask_sensitive_args(&args)
                    .into_iter()
                    .map(|arg| if holds_login(&arg) { MASK.into() } else { arg })
                    .collect(),
                None => items.iter().map(|item| masked(key, item)).collect(),
            }
        }
        Value::String(text) if is_sensitive_arg(text) || holds_login(text) => Value::from(MASK),
        _ => value.clone(),
    }
}

/// Whether `text` has a password that [`is_sensitive_arg`] does not look for: in a
/// URL (`http://user:password@proxy`), right after a `-p`, in a `--pass=`, `--pwd=`,
/// `/pwd:` or `/assistance:` option, after `sshpass`, or in one of those inside a
/// text of several words.
fn holds_login(text: &str) -> bool {
    const PREFIXES: [&str; 4] = ["--pass=", "--pwd=", "/pwd:", "/assistance:"];
    let in_url = text.split_once("://").is_some_and(|(_, rest)| {
        let authority = rest.split(['/', '?', '#']).next().unwrap_or(rest);
        authority.contains('@')
    });
    let word = |word: &str| {
        let lower = word.to_ascii_lowercase();
        PREFIXES.iter().any(|prefix| lower.starts_with(prefix))
            || is_sensitive_arg(word)
            || word
                .strip_prefix("-p")
                .is_some_and(|value| !value.is_empty())
    };
    in_url
        || text.split_whitespace().any(word)
        || text
            .split_whitespace()
            .next()
            .is_some_and(|first| first.rsplit('/').next() == Some("sshpass"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::import::{ImportPreview, ImportResult, MergeStrategy};
    use crate::models::{
        Environment, PasswordSource, RdpConfig, RdpGateway, SshAuthMethod, SshConfig,
    };

    fn ssh(name: &str, host: &str) -> Connection {
        Connection::new_ssh(name.into(), host.into(), 22)
    }

    /// The preview entry of `file` against the one saved connection.
    fn entry(file: Connection, saved: &Connection) -> PreviewConnection {
        let mut result = ImportResult::new();
        result.add_connection(file);
        let saved = std::slice::from_ref(saved);
        ImportPreview::from_result(&result, saved, &[], MergeStrategy::SkipExisting, "", "")
            .connections
            .remove(0)
    }

    fn update(
        file: Connection,
        saved: &Connection,
        confirmed: bool,
    ) -> Result<ConnectionUpdate, NotUpdated> {
        entry(file, saved).update(saved, confirmed, |_| None)
    }

    fn ssh_config(conn: &Connection) -> &SshConfig {
        match &conn.protocol_config {
            ProtocolConfig::Ssh(config) => config,
            other => panic!("not SSH: {other:?}"),
        }
    }

    fn with_key(mut conn: Connection, key: &str) -> Connection {
        if let ProtocolConfig::Ssh(config) = &mut conn.protocol_config {
            config.auth_method = SshAuthMethod::PublicKey;
            config.key_path = Some(key.into());
        }
        conn
    }

    #[test]
    fn map_settings_merge_by_key_and_keep_the_saved_only_keys() {
        let options = |pairs: &[(&str, &str)]| {
            pairs
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect::<std::collections::HashMap<_, _>>()
        };
        let mut saved = ssh("Web", "web.example.com");
        let mut file = ssh("web", "web.example.com");
        if let ProtocolConfig::Ssh(config) = &mut saved.protocol_config {
            config.custom_options =
                options(&[("ServerAliveInterval", "30"), ("Compression", "no")]);
        }
        if let ProtocolConfig::Ssh(config) = &mut file.protocol_config {
            config.custom_options = options(&[("Compression", "yes"), ("username", "x")]);
        }

        let update = update(file, &saved, false).unwrap();

        assert_eq!(
            ssh_config(&update.connection).custom_options,
            options(&[
                ("ServerAliveInterval", "30"),
                ("Compression", "yes"),
                ("username", "x")
            ])
        );
    }

    #[test]
    fn an_exact_duplicate_brings_only_what_it_holds() {
        let mut saved = ssh("Web", "web.example.com");
        saved.description = Some("mine".into());
        saved.tags = vec!["prod".into()];
        saved.environment = Environment::Production;
        saved.password_source = PasswordSource::Vault;
        saved.group_id = Some(Uuid::new_v4());
        if let ProtocolConfig::Ssh(config) = &mut saved.protocol_config {
            config.x11_forwarding = true;
        }
        let mut file = with_key(ssh("web", "WEB.example.com"), "/k");
        file.tags = vec!["remmina:Servers".into(), "linux".into(), "prod".into()];

        let update = update(file, &saved, false).unwrap();

        let config = ssh_config(&update.connection);
        assert_eq!(config.key_path.as_deref(), Some("/k".as_ref()));
        assert!(
            config.x11_forwarding,
            "a default in the file replaces nothing"
        );
        let mut fields: Vec<&str> = update.changes.iter().map(|c| c.field.as_str()).collect();
        fields.sort_unstable();
        assert_eq!(fields, ["auth_method", "key_path", "tags"]);
        assert_eq!(update.connection.tags, ["prod", "linux"]);

        // Nothing but those settings and the time of the change.
        let mut same = update.connection;
        same.tags.clone_from(&saved.tags);
        same.protocol_config = saved.protocol_config.clone();
        same.updated_at = saved.updated_at;
        assert_eq!(same, saved);
    }

    /// The same name, or the same id in a RustConn export, does not make it the same
    /// server: its address changes only when the user says so.
    #[test]
    fn a_potential_duplicate_needs_a_confirmation() {
        let saved = ssh("web", "old.example.com");
        let mut file = saved.clone();
        file.host = "new.example.com".into();
        file.port = 2222;

        let refused = update(file.clone(), &saved, false);
        assert_eq!(refused.unwrap_err(), NotUpdated::NotConfirmed);

        let update = update(file, &saved, true).unwrap();
        assert_eq!(update.connection.host, "new.example.com");
        assert_eq!(update.connection.port, 2222);
        let host = update.changes.iter().find(|c| c.field == "host").unwrap();
        assert_eq!(host.before.as_deref(), Some("\"old.example.com\""));
        assert_eq!(host.after.as_deref(), Some("\"new.example.com\""));
    }

    /// The address of these is in the protocol settings, so the same name and an
    /// empty host say nothing about the target.
    #[test]
    fn a_protocol_without_a_host_needs_a_confirmation() {
        let config = default_protocol_config(ProtocolType::Kubernetes);
        let saved = Connection::new("pod".into(), String::new(), 0, config);
        let mut file = saved.clone();
        if let ProtocolConfig::Kubernetes(config) = &mut file.protocol_config {
            config.pod = Some("other".into());
        }
        assert_eq!(
            update(file.clone(), &saved, false).unwrap_err(),
            NotUpdated::NotConfirmed
        );
        assert!(update(file, &saved, true).is_ok());
    }

    /// Not even when the user confirms: the stored password is for the saved login.
    #[test]
    fn a_login_is_never_replaced() {
        let rdp = |user: Option<&str>, gateway: &str| {
            let config = RdpConfig {
                gateway: Some(RdpGateway {
                    hostname: gateway.into(),
                    port: 443,
                    username: user.map(Into::into),
                }),
                ..RdpConfig::default()
            };
            let mut conn =
                Connection::new("d".into(), "h".into(), 3389, ProtocolConfig::Rdp(config));
            conn.username = user.map(Into::into);
            conn
        };
        for own in [Some("me"), None] {
            let saved = rdp(own, "old");
            let updated = update(rdp(Some("them"), "new"), &saved, true)
                .unwrap()
                .connection;
            assert_eq!(updated.username.as_deref(), own);
            let ProtocolConfig::Rdp(config) = &updated.protocol_config else {
                panic!("not RDP");
            };
            let gateway = config.gateway.as_ref().unwrap();
            assert_eq!(gateway.hostname, "new");
            assert_eq!(gateway.username.as_deref(), own);
        }
    }

    #[test]
    fn a_connection_that_a_sync_or_folder_supplies_is_left_alone() {
        let file = with_key(ssh("web", "h"), "/k");
        let mut synced = ssh("web", "h");
        synced.sync_origin_id = Some(Uuid::new_v4());
        let mut dynamic = ssh("web", "h");
        dynamic.is_dynamic = true;
        for saved in [synced, dynamic] {
            assert_eq!(
                update(file.clone(), &saved, true).unwrap_err(),
                NotUpdated::Managed
            );
        }
    }

    #[test]
    fn nothing_to_update_is_not_an_update() {
        let saved = with_key(ssh("web", "h"), "/k");
        assert_eq!(
            update(ssh("web", "h"), &saved, false).unwrap_err(),
            NotUpdated::Unchanged
        );
        let mut other = ssh("web", "h");
        other.protocol_config = ProtocolConfig::Rdp(RdpConfig::default());
        other.protocol = ProtocolType::Rdp;
        assert_eq!(
            update(other, &saved, true).unwrap_err(),
            NotUpdated::OtherProtocol
        );
        let stranger = entry(ssh("db", "d"), &saved);
        assert_eq!(
            stranger.update(&saved, true, |_| None).unwrap_err(),
            NotUpdated::NoMatch
        );
    }

    /// Every way a password gets into a setting, before and after: none is shown, and
    /// each change still is.
    #[test]
    fn a_password_in_a_setting_is_not_shown() {
        let conn = |secret: &str, args: &[&str]| {
            let mut conn = ssh("web", "h");
            conn.protocol_config = ProtocolConfig::Vnc(crate::models::VncConfig {
                custom_args: args.iter().map(|arg| arg.replace('$', secret)).collect(),
                ..Default::default()
            });
            conn.protocol = ProtocolType::Vnc;
            conn
        };
        for args in [
            &["/p:$"][..],
            &["/gateway:g:host,gp:$"],
            &["--password", "$"],
            &["--password=$"],
            &["-p", "$"],
            &["-p$"],
            &["--token", "$"],
            &["--proxy", "http://me:$@proxy:3128/x"],
            &["--pass=$"],
            &["--pwd=$"],
            &["/pwd:$"],
            &["/assistance:$"],
            &["/u:me /p:$"],
            &["sshpass -p $ ssh gate"],
        ] {
            let args = [&["-quiet"][..], args].concat();
            let update = update(conn("new-pw", &args), &conn("old-pw", &args), false).unwrap();
            let [change] = &update.changes[..] else {
                panic!("one change: {:?}", update.changes);
            };
            assert!(change.is_hidden(), "{change:?}");
            let text = format!("{change:?}");
            assert!(!text.contains("-pw"), "{text}");
            assert!(text.contains("-quiet"), "the rest is shown: {text}");
        }

        let conn = |secret: &str| {
            let mut conn = ssh("web", "h");
            conn.description = Some(format!("password={secret}"));
            if let ProtocolConfig::Ssh(config) = &mut conn.protocol_config {
                config.startup_command = Some(format!("mysql -u me -p{secret}"));
                config.proxy_command = Some(format!("sshpass -p {secret} ssh gate"));
                let option = ("SetEnv".to_owned(), format!("KEY={secret}"));
                config.custom_options = [option].into();
            }
            conn
        };
        let changes = update(conn("new-pw"), &conn("old-pw"), false)
            .unwrap()
            .changes;
        assert_eq!(changes.len(), 4);
        assert!(changes.iter().all(FieldChange::is_hidden));
        let text = format!("{changes:?}");
        assert!(!text.contains("-pw"), "{text}");
        assert!(text.contains("SetEnv"), "{text}");
    }

    /// A jump host the import left out does not break the saved route.
    #[test]
    fn the_jump_host_is_the_saved_one_it_stands_for() {
        let (own, imported, known) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
        let mut saved = ssh("web", "h");
        saved.set_jump_host_id(own);
        let mut file = with_key(ssh("web", "h"), "/k");
        file.set_jump_host_id(imported);
        let entry = entry(file, &saved);
        for (found, expected) in [(Some(known), known), (None, own)] {
            let update = entry.update(&saved, false, |id| found.filter(|_| id == imported));
            assert_eq!(update.unwrap().connection.jump_host_id(), Some(expected));
        }
    }
}
