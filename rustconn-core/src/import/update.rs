//! Updating saved connections from an import instead of adding copies.

use std::collections::HashSet;

use serde_json::Value;
use uuid::Uuid;

use super::csv_import::default_protocol_config;
use super::normalize::sanitize_imported_value;
use super::traits::ImportResult;
use crate::models::Connection;

/// An imported connection that updates a saved one.
#[derive(Debug, Clone)]
pub struct ImportUpdate {
    /// The imported connection, under the id of the saved one it updates.
    pub connection: Connection,
    /// Whether the file already held it under that id. Only a RustConn export
    /// does, and it holds every setting, so an empty one there is a real value.
    pub same_id: bool,
}

impl ImportUpdate {
    /// Returns `saved` with the settings of the file.
    ///
    /// The host, the port and every setting the file holds replace the saved
    /// ones. A file without the saved id names only some settings, so what it
    /// leaves at its default is kept, and its tags are added to the saved ones.
    ///
    /// What belongs to this copy stays in both cases: its name and group, which
    /// are part of the key its password is stored under, the choices of where
    /// that password is, its SPA keys, and its place and history in the list.
    ///
    /// Returns `None` if the settings cannot be combined.
    #[must_use]
    pub fn apply_to(&self, saved: &Connection) -> Option<Connection> {
        let mut updated = if self.same_id {
            self.connection.clone()
        } else {
            overlay_supplied(saved, &self.connection)?
        };
        let kept = saved.clone();
        updated.id = kept.id;
        updated.name = kept.name;
        updated.group_id = kept.group_id;
        updated.created_at = kept.created_at;
        updated.sort_order = kept.sort_order;
        updated.last_connected = kept.last_connected;
        updated.password_source = kept.password_source;
        updated.kdbx_path_override = kept.kdbx_path_override;
        updated.secret_backend = kept.secret_backend;
        updated.secret_backend_off = kept.secret_backend_off;
        updated.vault_entry = kept.vault_entry;
        updated.vault_entry_off = kept.vault_entry_off;
        updated.window_geometry = kept.window_geometry;
        updated.is_pinned = kept.is_pinned;
        updated.pin_order = kept.pin_order;
        updated.is_dynamic = kept.is_dynamic;
        updated.sync_origin_id = kept.sync_origin_id;
        if kept.spa_config.is_some() {
            updated.spa_config = kept.spa_config;
        }
        updated.touch();
        Some(updated)
    }
}

/// Returns `saved` with every setting of `file` that is not at its default.
fn overlay_supplied(saved: &Connection, file: &Connection) -> Option<Connection> {
    let unset = Connection::new(
        file.name.clone(),
        file.host.clone(),
        file.port,
        default_protocol_config(file.protocol),
    );
    let mut merged = serde_json::to_value(saved).ok()?;
    let mut supplied = serde_json::to_value(file).ok()?;
    let unset = serde_json::to_value(unset).ok()?;
    // The protocol settings are the one nested object merged key by key: any
    // other object is a single setting, and half of two would make no sense.
    if let (Some(into), Some(from)) = (
        merged.get_mut("protocol_config"),
        supplied
            .as_object_mut()
            .and_then(|s| s.remove("protocol_config")),
    ) {
        copy_supplied(into, &from, unset.get("protocol_config"));
    }
    copy_supplied(&mut merged, &supplied, Some(&unset));

    let mut merged: Connection = serde_json::from_value(merged).ok()?;
    merged.host.clone_from(&file.host);
    merged.port = file.port;
    for tag in &saved.tags {
        if !merged.tags.contains(tag) {
            merged.tags.push(tag.clone());
        }
    }
    Some(merged)
}

/// Copies the values of the object `from` that differ from `unset`.
fn copy_supplied(into: &mut Value, from: &Value, unset: Option<&Value>) {
    let (Some(into), Some(from)) = (into.as_object_mut(), from.as_object()) else {
        return;
    };
    for (key, value) in from {
        if unset.and_then(|u| u.get(key)) != Some(value) {
            into.insert(key.clone(), value.clone());
        }
    }
}

impl ImportResult {
    /// Moves the connections that are already in `saved` to
    /// [`Self::updates`], and points the jump host references at the saved
    /// ones.
    ///
    /// A saved connection of the same protocol is the same one when it has the
    /// same id, else the same name and host, else the same name as long as no
    /// other connection, saved or imported, shares it. Names compare without
    /// case. The passwords of an updated connection are left out: an import
    /// never replaces a stored password.
    pub fn take_updates(&mut self, saved: &[&Connection]) {
        let name_of = |c: &Connection| sanitize_imported_value(&c.name).to_lowercase();
        // Imported connection -> saved one, and the saved ones already taken.
        let mut matched: Vec<Option<(Uuid, bool)>> = vec![None; self.connections.len()];
        let mut taken: HashSet<Uuid> = HashSet::new();

        // ponytail: linear scans of `saved` per imported connection, fine for a
        // few thousand of each; index by id and name if imports grow.
        for (conn, slot) in self.connections.iter().zip(&mut matched) {
            if saved
                .iter()
                .any(|s| s.id == conn.id && s.protocol == conn.protocol)
                && taken.insert(conn.id)
            {
                *slot = Some((conn.id, true));
            }
        }
        for (conn, slot) in self.connections.iter().zip(&mut matched) {
            if slot.is_some() {
                continue;
            }
            let (name, host) = (name_of(conn), sanitize_imported_value(&conn.host));
            if let Some(same) = saved.iter().find(|s| {
                s.protocol == conn.protocol
                    && s.name.to_lowercase() == name
                    && s.host.eq_ignore_ascii_case(&host)
                    && !taken.contains(&s.id)
            }) {
                taken.insert(same.id);
                *slot = Some((same.id, false));
            }
        }
        for i in 0..self.connections.len() {
            if matched[i].is_some() {
                continue;
            }
            let conn = &self.connections[i];
            let name = name_of(conn);
            let shared = self.connections.iter().zip(&matched).any(|(c, m)| {
                m.is_none() && c.id != conn.id && c.protocol == conn.protocol && name_of(c) == name
            });
            let mut same = saved.iter().filter(|s| {
                s.protocol == conn.protocol
                    && s.name.to_lowercase() == name
                    && !taken.contains(&s.id)
            });
            if let (false, Some(only), None) = (shared, same.next(), same.next()) {
                taken.insert(only.id);
                matched[i] = Some((only.id, false));
            }
        }

        let mut remap = std::collections::HashMap::new();
        for (mut connection, slot) in std::mem::take(&mut self.connections)
            .into_iter()
            .zip(matched)
        {
            let Some((id, same_id)) = slot else {
                self.connections.push(connection);
                continue;
            };
            self.credentials.remove(&connection.id);
            remap.insert(connection.id, id);
            connection.id = id;
            connection.host = sanitize_imported_value(&connection.host);
            connection.username = connection
                .username
                .map(|u| sanitize_imported_value(&u))
                .filter(|u| !u.is_empty());
            // The Remmina importer hands the group over as a tag.
            connection.tags.retain(|t| !t.starts_with("remmina:"));
            self.updates.push(ImportUpdate {
                connection,
                same_id,
            });
        }
        self.remap_jump_hosts(&remap);
    }

    /// Drops the groups that hold none of the connections left to add.
    pub fn drop_unused_groups(&mut self) {
        let mut used: HashSet<Uuid> = HashSet::new();
        for conn in &self.connections {
            let mut current = conn.group_id;
            while let Some(id) = current {
                if !used.insert(id) {
                    break;
                }
                current = self
                    .groups
                    .iter()
                    .find(|g| g.id == id)
                    .and_then(|g| g.parent_id);
            }
        }
        self.groups.retain(|g| used.contains(&g.id));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{
        ConnectionGroup, Credentials, PasswordSource, ProtocolConfig, SshAuthMethod,
    };

    fn ssh(name: &str, host: &str) -> Connection {
        Connection::new_ssh(name.into(), host.into(), 22)
    }

    fn result_with(connections: Vec<Connection>) -> ImportResult {
        ImportResult {
            connections,
            ..ImportResult::default()
        }
    }

    fn only_update(result: &ImportResult, saved: &Connection) -> Connection {
        assert_eq!(result.updates.len(), 1);
        result.updates[0].apply_to(saved).expect("settings combine")
    }

    #[test]
    fn a_file_without_ids_replaces_only_what_it_holds() {
        let mut saved = ssh("Web", "old.example.com");
        saved.description = Some("mine".into());
        saved.username = Some("root".into());
        saved.tags = vec!["prod".into()];
        saved.group_id = Some(Uuid::new_v4());
        saved.password_source = PasswordSource::Vault;
        if let ProtocolConfig::Ssh(cfg) = &mut saved.protocol_config {
            cfg.x11_forwarding = true;
        }
        let mut file = ssh("web", "new.example.com");
        file.port = 2222;
        file.username = Some("admin".into());
        file.tags = vec!["remmina:Servers".into(), "linux".into()];
        if let ProtocolConfig::Ssh(cfg) = &mut file.protocol_config {
            cfg.auth_method = SshAuthMethod::PublicKey;
            cfg.key_path = Some("/k".into());
        }
        let mut result = result_with(vec![file]);
        result.add_credentials(result.connections[0].id, Credentials::default());

        result.take_updates(&[&saved]);

        assert!(result.connections.is_empty());
        assert!(
            !result.has_credentials(),
            "a stored password is not replaced"
        );
        let updated = only_update(&result, &saved);
        assert_eq!(updated.id, saved.id);
        assert_eq!(updated.host, "new.example.com");
        assert_eq!(updated.port, 2222);
        assert_eq!(updated.username.as_deref(), Some("admin"));
        assert_eq!(updated.name, "Web");
        assert_eq!(updated.description.as_deref(), Some("mine"));
        assert_eq!(updated.tags, ["linux", "prod"]);
        assert_eq!(updated.group_id, saved.group_id);
        assert_eq!(updated.password_source, PasswordSource::Vault);
        let ProtocolConfig::Ssh(cfg) = &updated.protocol_config else {
            panic!("still SSH");
        };
        assert!(cfg.x11_forwarding);
        assert_eq!(cfg.auth_method, SshAuthMethod::PublicKey);
        assert_eq!(cfg.key_path.as_deref(), Some(std::path::Path::new("/k")));
    }

    /// A RustConn export holds every setting, so one that is empty in the file
    /// is emptied, even after the saved connection was renamed.
    #[test]
    fn a_file_with_the_saved_id_restores_every_setting() {
        let file = ssh("web", "10.0.0.1");
        let mut saved = file.clone();
        saved.name = "Front".into();
        saved.host = "10.0.0.9".into();
        saved.description = Some("added since".into());
        saved.is_pinned = true;
        let mut result = result_with(vec![file]);

        result.take_updates(&[&saved]);

        let updated = only_update(&result, &saved);
        assert_eq!(updated.host, "10.0.0.1");
        assert_eq!(updated.description, None);
        assert_eq!(updated.name, "Front");
        assert!(updated.is_pinned);
    }

    #[test]
    fn a_connection_that_is_not_clearly_the_same_is_added() {
        let mut rdp = ssh("other", "h");
        rdp.protocol = crate::models::ProtocolType::Rdp;
        rdp.protocol_config = ProtocolConfig::Rdp(crate::models::RdpConfig::default());
        let (a, b) = (ssh("twin", "a"), ssh("twin", "b"));
        let saved = [&rdp, &a, &b];
        // Another protocol; a name two saved connections share; the same name
        // and host as one of them.
        let mut result = result_with(vec![ssh("other", "h"), ssh("twin", "c"), ssh("Twin", "b")]);

        result.take_updates(&saved);

        // "b" is taken by its host, which leaves "a" as the only "twin".
        let updated: Vec<Uuid> = result.updates.iter().map(|u| u.connection.id).collect();
        assert_eq!(updated, [a.id, b.id]);
        assert_eq!(result.connections.len(), 1);
        assert_eq!(result.connections[0].name, "other");

        let mut two_in_the_file = result_with(vec![ssh("solo", "x"), ssh("solo", "y")]);
        two_in_the_file.take_updates(&[&ssh("solo", "z")]);
        assert!(two_in_the_file.updates.is_empty());
    }

    /// Jump hosts are followed in both directions: a new connection through an
    /// updated bastion, and an updated one through a bastion that is new or
    /// that got a new id.
    #[test]
    fn jump_hosts_follow_updated_and_renewed_connections() {
        let saved_bastion = ssh("bastion", "b");
        let bastion = ssh("bastion", "b");
        let gate = ssh("gate", "g");
        let mut added = ssh("added", "n");
        added.set_jump_host_id(bastion.id);
        let saved_web = ssh("web", "w");
        let mut web = ssh("web", "w");
        web.set_jump_host_id(gate.id);
        let gate_id = gate.id;
        let mut result = result_with(vec![bastion, gate, added, web]);

        result.take_updates(&[&saved_bastion, &saved_web]);
        result.renew_used_ids(|id| id == gate_id);

        assert_eq!(result.connections.len(), 2);
        assert_eq!(result.connections[1].jump_host_id(), Some(saved_bastion.id));
        assert_ne!(result.connections[0].id, gate_id);
        assert_eq!(
            result.updates[1].connection.jump_host_id(),
            Some(result.connections[0].id)
        );
    }

    #[test]
    fn groups_left_without_a_connection_are_dropped() {
        let top = ConnectionGroup::new("Top".into());
        let sub = ConnectionGroup::with_parent("Sub".into(), top.id);
        let empty = ConnectionGroup::new("Empty".into());
        let mut conn = ssh("c", "h");
        conn.group_id = Some(sub.id);
        let mut result = result_with(vec![conn]);
        result.groups = vec![top, sub, empty];

        result.drop_unused_groups();

        let names: Vec<&str> = result.groups.iter().map(|g| g.name.as_str()).collect();
        assert_eq!(names, ["Top", "Sub"]);
    }
}
