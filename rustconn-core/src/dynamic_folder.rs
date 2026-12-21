//! Dynamic folder executor for script-generated connections.
//!
//! Executes a user-defined script and parses the JSON output into
//! [`DynamicConnectionEntry`] objects that become read-only connections
//! inside a group.

use std::process::Stdio;
use std::time::Instant;

use thiserror::Error;
use uuid::Uuid;

use crate::models::{
    Connection, DynamicConnectionEntry, DynamicFolderConfig, DynamicFolderResult, ProtocolType,
};

/// Errors from dynamic folder operations
#[derive(Debug, Error)]
pub enum DynamicFolderError {
    /// Script execution failed
    #[error("Script execution failed: {0}")]
    ExecutionFailed(String),

    /// Script timed out
    #[error("Script timed out after {0} seconds")]
    Timeout(u64),

    /// Script returned non-zero exit code
    #[error("Script exited with code {code}: {stderr}")]
    NonZeroExit {
        /// Exit code
        code: i32,
        /// Stderr output
        stderr: String,
    },

    /// Failed to parse script output as JSON
    #[error("Failed to parse script output: {0}")]
    ParseError(String),

    /// Script produced empty output
    #[error("Script produced no output")]
    EmptyOutput,

    /// I/O error
    #[error("I/O error: {0}")]
    Io(String),

    /// Listing the guests of a Proxmox VE host failed; the message says why
    /// and what to do
    #[error("{0}")]
    Proxmox(String),

    /// The key of the Proxmox VE host, or of a jump host on the way to it,
    /// differs from the one in `known_hosts`. `change` names the entry, so
    /// the GUI can offer to remove it once the user confirms.
    #[error("{message}")]
    ProxmoxHostKeyChanged {
        /// The host and `known_hosts` file `ssh` reported.
        change: Box<crate::ssh_host_key::ChangedHostKey>,
        /// The same text [`DynamicFolderError::Proxmox`] would carry.
        message: String,
    },
}

/// Result type for dynamic folder operations
pub type DynamicFolderResult2 = Result<DynamicFolderResult, DynamicFolderError>;

/// Executes a dynamic folder script and parses the output.
///
/// The script is run via `sh -c` and must output a JSON array of
/// [`DynamicConnectionEntry`] objects to stdout.
///
/// # Errors
///
/// Returns an error if the script fails, times out, or produces invalid output.
pub async fn execute_script(config: &DynamicFolderConfig) -> DynamicFolderResult2 {
    let start = Instant::now();

    let mut cmd = tokio::process::Command::new("sh");
    cmd.arg("-c").arg(&config.script);
    cmd.stdout(Stdio::piped());
    cmd.stderr(Stdio::piped());
    // Prevent the script from inheriting stdin
    cmd.stdin(Stdio::null());

    if let Some(ref dir) = config.working_directory {
        cmd.current_dir(dir);
    }

    let child = cmd
        .spawn()
        .map_err(|e| DynamicFolderError::Io(e.to_string()))?;

    let output = tokio::time::timeout(config.timeout(), child.wait_with_output())
        .await
        .map_err(|_| DynamicFolderError::Timeout(config.timeout_secs))?
        .map_err(|e| DynamicFolderError::ExecutionFailed(e.to_string()))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).to_string();
        let code = output.status.code().unwrap_or(-1);
        return Err(DynamicFolderError::NonZeroExit { code, stderr });
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stdout = stdout.trim();

    if stdout.is_empty() {
        return Err(DynamicFolderError::EmptyOutput);
    }

    let (entries, warnings) = parse_entries(stdout)?;
    let duration = start.elapsed();

    Ok(DynamicFolderResult {
        entries,
        warnings,
        duration,
        keep_unlisted_standalone: false,
    })
}

/// Refreshes a dynamic folder from its source: the Proxmox host when one is
/// set, the script otherwise.
///
/// `login` is only used for a Proxmox source; a script brings its own
/// credentials.
///
/// # Errors
///
/// Returns an error if the script or the discovery fails, times out, or
/// produces invalid output.
pub async fn execute(
    config: &DynamicFolderConfig,
    login: &crate::proxmox::SshLogin,
) -> DynamicFolderResult2 {
    match config.proxmox {
        Some(ref source) => crate::proxmox::discover(source, login, config.timeout()).await,
        None => execute_script(config).await,
    }
}

/// Parses JSON output into connection entries with validation warnings.
fn parse_entries(
    json: &str,
) -> Result<(Vec<DynamicConnectionEntry>, Vec<String>), DynamicFolderError> {
    let raw_entries: Vec<DynamicConnectionEntry> =
        serde_json::from_str(json).map_err(|e| DynamicFolderError::ParseError(e.to_string()))?;

    let mut entries = Vec::with_capacity(raw_entries.len());
    let mut warnings = Vec::new();

    for (i, entry) in raw_entries.into_iter().enumerate() {
        if entry.name.trim().is_empty() {
            warnings.push(format!("Entry {i}: skipped — empty name"));
            continue;
        }
        if entry.host.trim().is_empty() {
            warnings.push(format!("Entry {i} ({}): skipped — empty host", entry.name));
            continue;
        }
        entries.push(entry);
    }

    Ok((entries, warnings))
}

/// Converts a [`DynamicConnectionEntry`] into a [`Connection`] assigned to the given group.
///
/// The connection gets a deterministic UUID derived from the group ID and entry content,
/// so repeated refreshes produce stable IDs for the same entries.
#[must_use]
pub fn entry_to_connection(entry: &DynamicConnectionEntry, group_id: Uuid) -> Connection {
    let id = stable_connection_id(group_id, entry);

    // When the entry carries a full protocol_config its tag is authoritative
    // for the protocol; the `protocol` string is only used to warn on a
    // mismatch. Otherwise the protocol comes from the string as before.
    let protocol_type = entry.protocol_config.as_ref().map_or_else(
        || protocol_type_from_str(&entry.protocol),
        super::models::ProtocolConfig::protocol_type,
    );

    if let Some(ref cfg) = entry.protocol_config {
        // Compared by name, not through `protocol_type_from_str`: that table only
        // knows the protocols a plain entry can create, so a matching
        // `"protocol": "sftp"` with `{"type": "Sftp"}` would warn spuriously.
        let declared = entry.protocol.trim();
        if !declared.is_empty() && !declared.eq_ignore_ascii_case(cfg.protocol_type().as_str()) {
            tracing::warn!(
                entry = %entry.name,
                protocol = %entry.protocol,
                config_protocol = ?cfg.protocol_type(),
                "dynamic entry's protocol string disagrees with protocol_config; using protocol_config"
            );
        }
    }

    let port = entry
        .port
        .unwrap_or_else(|| default_port_for(protocol_type));

    // Build the base connection. With a protocol_config, start from that exact
    // configuration so the script's startup_command, auth_method, display
    // options etc. are preserved; otherwise use the protocol's default config.
    let mut conn = if let Some(ref cfg) = entry.protocol_config {
        Connection::new(entry.name.clone(), entry.host.clone(), port, cfg.clone())
    } else {
        match protocol_type {
            ProtocolType::Ssh => Connection::new_ssh(entry.name.clone(), entry.host.clone(), port),
            ProtocolType::Rdp => Connection::new_rdp(entry.name.clone(), entry.host.clone(), port),
            ProtocolType::Vnc => Connection::new_vnc(entry.name.clone(), entry.host.clone(), port),
            ProtocolType::Spice => {
                Connection::new_spice(entry.name.clone(), entry.host.clone(), port)
            }
            ProtocolType::Telnet => {
                Connection::new_telnet(entry.name.clone(), entry.host.clone(), port)
            }
            ProtocolType::Mosh => {
                Connection::new_mosh(entry.name.clone(), entry.host.clone(), port)
            }
            _ => Connection::new_ssh(entry.name.clone(), entry.host.clone(), port),
        }
    };

    conn.id = id;
    conn.group_id = Some(group_id);
    conn.username = entry.username.clone();
    conn.tags = entry.tags.clone();
    conn.description = entry.description.clone();
    conn.icon = entry.icon.clone().filter(|icon| !icon.trim().is_empty());
    conn.is_dynamic = !entry.standalone;
    if let Some(offer) = entry.offer_as_jump_host {
        conn.offer_as_jump_host = offer;
    }
    if let Some(ref automation) = entry.automation {
        conn.automation = automation.clone();
    }

    if entry.inherit_credentials {
        conn.password_source = crate::models::PasswordSource::Inherit;
        if let crate::models::ProtocolConfig::Ssh(ref mut ssh) = conn.protocol_config
            && ssh.key_source == crate::models::SshKeySource::Default
        {
            ssh.key_source = crate::models::SshKeySource::Inherit;
        }
    }

    conn
}

/// Whether `value` is nothing but one `${name}` variable reference: a default
/// an entry offers, which the user may replace with a value of their own.
fn is_variable_reference(value: &str) -> bool {
    value
        .trim()
        .strip_prefix("${")
        .and_then(|rest| rest.strip_suffix('}'))
        .is_some_and(|name| {
            !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        })
}

/// Keeps the credentials the user set on the connections a refresh replaces.
///
/// A refresh deletes the folder's connections and creates them again from the
/// entries, under the same ids (see [`stable_connection_id`]). For each
/// planned connection whose id is among `existing`, every credential its entry
/// leaves unset is taken from the existing connection: the username (when the
/// entry names none, or only a variable such as `${vm_user}` that the user
/// replaced with a name), the password source (unless the entry inherits the
/// folder's credentials), the domain, the SSH key and authentication (when the
/// entry leaves the key source at its default) and the connection's own
/// variables (those the entry does not set). What the entry sets still wins.
///
/// No credential is carried over when the planned connection no longer points
/// where the old one did (another host, port or protocol): a script, or a host
/// that answers for the folder, could otherwise send the saved credentials to a
/// machine they were not set for by returning a known id with a new host. Only
/// the connection's variables that are not secret still follow it there.
///
/// The password itself is in the vault under a key made from the folder path,
/// the name and the protocol, so it stays found as long as those do.
pub fn keep_user_credentials(
    plan: &mut DynamicRefreshPlan,
    entries: &[DynamicConnectionEntry],
    existing: &[Connection],
) {
    use crate::models::{ProtocolConfig, SshKeySource};

    debug_assert_eq!(plan.connections.len(), entries.len());
    for (planned, entry) in plan.connections.iter_mut().zip(entries) {
        let Some(old) = existing.iter().find(|c| c.id == planned.id) else {
            continue;
        };
        if old.host != planned.host || old.port != planned.port || old.protocol != planned.protocol
        {
            // A Proxmox VM moves between SSH to its own address and the serial
            // console on its node with every stop and start; its user lives in
            // a plain variable on both routes (`vm_user`). Plain variables are
            // not credentials, so they follow the connection; secret ones stay.
            for (name, variable) in old.local_variables.iter().filter(|(_, v)| !v.is_secret) {
                planned
                    .local_variables
                    .entry(name.clone())
                    .or_insert_with(|| variable.clone());
            }
            continue;
        }
        let entry_user = entry.username.as_deref();
        if entry_user.is_none_or(is_variable_reference)
            && old
                .username
                .as_deref()
                .is_some_and(|user| !user.trim().is_empty())
        {
            planned.username.clone_from(&old.username);
        }
        if !entry.inherit_credentials {
            planned.password_source = old.password_source.clone();
            planned.secret_backend = old.secret_backend;
            planned.secret_backend_off = old.secret_backend_off;
            planned.vault_entry.clone_from(&old.vault_entry);
            planned.vault_entry_off = old.vault_entry_off;
            planned
                .kdbx_path_override
                .clone_from(&old.kdbx_path_override);
        }
        if planned.domain.is_none() {
            planned.domain.clone_from(&old.domain);
        }
        if let (ProtocolConfig::Ssh(new), ProtocolConfig::Ssh(old_ssh)) =
            (&mut planned.protocol_config, &old.protocol_config)
            && new.key_source == SshKeySource::Default
        {
            new.auth_method = old_ssh.auth_method.clone();
            new.key_source = old_ssh.key_source.clone();
            new.key_path.clone_from(&old_ssh.key_path);
            new.agent_key_fingerprint
                .clone_from(&old_ssh.agent_key_fingerprint);
            new.identities_only = old_ssh.identities_only;
        }
        for (name, variable) in &old.local_variables {
            planned
                .local_variables
                .entry(name.clone())
                .or_insert_with(|| variable.clone());
        }
    }
}

/// Points each SSH connection whose entry names a `jump_host` at the connection
/// of the entry with that name. `connections` is parallel to `entries`.
fn resolve_jump_hosts(entries: &[DynamicConnectionEntry], connections: &mut [Connection]) {
    for index in 0..entries.len() {
        let Some(wanted) = entries[index].jump_host.as_deref().map(str::trim) else {
            continue;
        };
        if wanted.is_empty() {
            continue;
        }
        let target = entries
            .iter()
            .position(|e| e.name == wanted)
            .filter(|&target| target != index)
            .map(|target| connections[target].id);
        if let (Some(id), crate::models::ProtocolConfig::Ssh(ssh)) =
            (target, &mut connections[index].protocol_config)
        {
            ssh.jump_host_id = Some(id);
        } else {
            tracing::warn!(
                entry = %entries[index].name,
                jump_host = %wanted,
                "dynamic entry's jump_host names no other SSH entry; ignored"
            );
        }
    }
}

/// Maps a protocol name string to a [`ProtocolType`], defaulting to SSH for an
/// unknown or empty value (the same lenient default the entry schema uses).
fn protocol_type_from_str(protocol: &str) -> ProtocolType {
    match protocol.to_lowercase().as_str() {
        "rdp" => ProtocolType::Rdp,
        "vnc" => ProtocolType::Vnc,
        "spice" => ProtocolType::Spice,
        "telnet" => ProtocolType::Telnet,
        "mosh" => ProtocolType::Mosh,
        "winrm" => ProtocolType::WinRm,
        _ => ProtocolType::Ssh,
    }
}

/// The default TCP port for a protocol when the entry does not name one.
const fn default_port_for(protocol_type: ProtocolType) -> u16 {
    match protocol_type {
        ProtocolType::Rdp => 3389,
        ProtocolType::Vnc | ProtocolType::Spice => 5900,
        ProtocolType::Telnet => 23,
        ProtocolType::WinRm => 5985,
        _ => 22,
    }
}

/// Generates a stable UUID for a dynamic connection entry.
///
/// The UUID is deterministic based on group_id + name + host + protocol,
/// so repeated refreshes produce stable IDs for the same entries.
#[must_use]
pub fn stable_connection_id(group_id: Uuid, entry: &DynamicConnectionEntry) -> Uuid {
    if let Some(stable_id) = entry.stable_id.as_deref().map(str::trim)
        && !stable_id.is_empty()
    {
        // The leading NUL keeps this key apart from every name/host/protocol
        // key below, whose first field is the (never empty) name.
        let key = format!("\u{0}stable\u{0}{stable_id}");
        return Uuid::new_v5(&group_id, key.as_bytes());
    }
    // UUID v5 (SHA-1, namespaced) is spec-defined and stable across Rust
    // versions and toolchains — unlike DefaultHasher, whose output may change
    // between releases. The group acts as the namespace; the entry's
    // identity-defining fields form the name. NUL separators keep fields from
    // bleeding into each other (e.g. "ab"+"c" vs "a"+"bc").
    let key = format!("{}\u{0}{}\u{0}{}", entry.name, entry.host, entry.protocol);
    Uuid::new_v5(&group_id, key.as_bytes())
}

/// Generates a stable UUID for a dynamic sub-group.
///
/// Derived from the parent group's id (as the namespace) and the segment name,
/// so the same `group` path in a dynamic entry resolves to the same sub-group
/// across refreshes. This is what lets the refresh be idempotent: it never
/// creates a second "web-servers" folder next to the one it made last time.
#[must_use]
pub fn stable_subgroup_id(parent_id: Uuid, segment: &str) -> Uuid {
    Uuid::new_v5(&parent_id, segment.as_bytes())
}

/// The connections and sub-groups a dynamic-folder refresh should materialise.
///
/// A refresh is "delete the folder's old dynamic content, then apply this plan".
/// Producing it in core keeps the sub-group-path logic in one place instead of
/// duplicated across the GUI and CLI refresh paths.
#[derive(Debug, Default)]
pub struct DynamicRefreshPlan {
    /// Sub-groups that must exist before the connections are created, ordered
    /// parent-before-child so a caller can create them in sequence. Already
    /// deduplicated; a caller still skips any that already exist by id.
    pub subgroups: Vec<crate::models::ConnectionGroup>,
    /// The dynamic connections, each already assigned to its target group
    /// (the base folder, or a sub-group when the entry carried a `group` path).
    pub connections: Vec<Connection>,
}

/// Builds the [`DynamicRefreshPlan`] for a dynamic folder.
///
/// Each entry's optional `group` field is a `/`-separated path *relative to the
/// base folder* (e.g. `web-servers/production`). Empty path segments are
/// ignored, so `a//b`, a leading or trailing `/`, and a blank string all behave
/// sensibly. Sub-group ids are derived deterministically with
/// [`stable_subgroup_id`], so the plan is idempotent across refreshes.
///
/// The connections keep the stable id scheme of [`entry_to_connection`], namespaced
/// by their *target* group, so moving an entry between sub-groups changes its id
/// (it is a different connection in a different folder) but re-listing it in the
/// same place does not.
#[must_use]
pub fn plan_dynamic_refresh(
    base_group_id: Uuid,
    entries: &[DynamicConnectionEntry],
) -> DynamicRefreshPlan {
    use std::collections::HashSet;

    let mut subgroups: Vec<crate::models::ConnectionGroup> = Vec::new();
    let mut seen_subgroups: HashSet<Uuid> = HashSet::new();
    let mut connections = Vec::with_capacity(entries.len());

    let group_icon = |entry: &DynamicConnectionEntry| {
        entry
            .group_icon
            .clone()
            .filter(|icon| !icon.trim().is_empty())
    };
    for entry in entries {
        // Resolve the target group, creating each path segment's sub-group.
        let mut parent_id = base_group_id;
        if let Some(ref path) = entry.group {
            let segments: Vec<&str> = path
                .split('/')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .collect();
            for (index, segment) in segments.iter().enumerate() {
                let sub_id = stable_subgroup_id(parent_id, segment);
                let last = index + 1 == segments.len();
                if seen_subgroups.insert(sub_id) {
                    let mut group = crate::models::ConnectionGroup::with_parent(
                        (*segment).to_string(),
                        parent_id,
                    );
                    group.id = sub_id;
                    if last {
                        group.icon = group_icon(entry);
                    }
                    subgroups.push(group);
                } else if last
                    && let Some(group) = subgroups.iter_mut().find(|g| g.id == sub_id)
                    && group.icon.is_none()
                {
                    // The first entry to name an icon for this sub-folder sets it.
                    group.icon = group_icon(entry);
                }
                parent_id = sub_id;
            }
        }
        let mut conn = entry_to_connection(entry, parent_id);
        if entry
            .stable_id
            .as_deref()
            .is_some_and(|id| !id.trim().is_empty())
        {
            // Namespaced by the folder, not the sub-folder: an entry that moves
            // to another sub-folder (a guest migrated to another node) keeps
            // its id.
            conn.id = stable_connection_id(base_group_id, entry);
        }
        connections.push(conn);
    }
    resolve_jump_hosts(entries, &mut connections);

    DynamicRefreshPlan {
        subgroups,
        connections,
    }
}

/// What a refresh does with the ordinary connections of `standalone` entries.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct StandaloneChanges {
    /// Connections made by an earlier refresh whose entry is gone, to delete.
    pub delete: Vec<Uuid>,
    /// Every connection the refresh now keeps for a `standalone` entry, to
    /// store as [`DynamicFolderConfig::standalone_connections`].
    ///
    /// [`DynamicFolderConfig::standalone_connections`]: crate::models::DynamicFolderConfig::standalone_connections
    pub ids: Vec<Uuid>,
}

/// Settles the ordinary connections of `standalone` entries.
///
/// Call it after [`keep_user_credentials`] and after the folder's generated
/// connections are deleted. The plan keeps a `standalone` entry's connection
/// only when no connection has its id yet, so one the user edited is never
/// replaced. A connection an earlier refresh made (`previous`) whose entry is
/// gone is returned for deletion, as long as it is still an ordinary
/// connection inside the folder (`subtree`); one the user moved out is left.
///
/// With `keep_unlisted` (see
/// [`DynamicFolderResult::keep_unlisted_standalone`]) the entries are not a
/// full list: nothing is deleted, and those connections stay recorded so a
/// later, complete refresh can still remove them.
///
/// [`DynamicFolderResult::keep_unlisted_standalone`]: crate::models::DynamicFolderResult::keep_unlisted_standalone
pub fn settle_standalone(
    plan: &mut DynamicRefreshPlan,
    previous: &[Uuid],
    existing: &[Connection],
    subtree: &[Uuid],
    keep_unlisted: bool,
) -> StandaloneChanges {
    let mut ids: Vec<Uuid> = plan
        .connections
        .iter()
        .filter(|c| !c.is_dynamic)
        .map(|c| c.id)
        .collect();
    plan.connections
        .retain(|c| c.is_dynamic || !existing.iter().any(|e| e.id == c.id));
    let unlisted: Vec<Uuid> = previous
        .iter()
        .filter(|id| !ids.contains(id))
        .filter(|id| {
            existing.iter().any(|c| {
                c.id == **id && !c.is_dynamic && c.group_id.is_some_and(|g| subtree.contains(&g))
            })
        })
        .copied()
        .collect();
    if keep_unlisted {
        ids.extend(unlisted);
        return StandaloneChanges {
            delete: Vec::new(),
            ids,
        };
    }
    StandaloneChanges {
        delete: unlisted,
        ids,
    }
}

/// The update a refresh makes to a sub-group that already exists: the planned
/// icon, when the existing sub-group has none.
///
/// A refresh creates a sub-group only once (stable ids), so without this a
/// folder made before its entries named a `group_icon` would never get one.
/// An icon already set, by the user or a previous refresh, is left alone.
#[must_use]
pub fn subgroup_icon_update(
    existing: &crate::models::ConnectionGroup,
    planned: &crate::models::ConnectionGroup,
) -> Option<crate::models::ConnectionGroup> {
    let has_icon = existing
        .icon
        .as_deref()
        .is_some_and(|icon| !icon.trim().is_empty());
    if has_icon || planned.icon.is_none() {
        return None;
    }
    let mut updated = existing.clone();
    updated.icon.clone_from(&planned.icon);
    Some(updated)
}

/// Returns the ids of refresh-created sub-groups under `base` that are now empty.
///
/// A refresh deletes its old connections and re-creates them from the entries'
/// `group` paths. When an entry stops naming a path, or names a different one,
/// the sub-group it used to live in is left behind empty — so a folder whose
/// upstream reorganises accumulates dead folders forever.
///
/// Only sub-groups the refresh itself created are candidates, identified by the
/// property that makes the refresh idempotent in the first place: their id equals
/// [`stable_subgroup_id`] of their parent and name. A folder the *user* made by
/// hand inside a dynamic folder has a random id, does not match, and is never
/// touched however empty it is — deleting a user's folder to tidy up is not this
/// function's business.
///
/// Results are ordered deepest-first, so deleting them in order empties a parent
/// before it is itself considered — a two-level path (`web/production`) whose
/// entries all disappeared is removed in full by one pass.
#[must_use]
pub fn empty_dynamic_subgroup_ids(
    base: Uuid,
    groups: &[crate::models::ConnectionGroup],
    connections: &[Connection],
) -> Vec<Uuid> {
    // Depth of each descendant, so the sweep can run bottom-up.
    let mut depth: std::collections::HashMap<Uuid, usize> = std::collections::HashMap::new();
    depth.insert(base, 0);
    for id in descendant_group_ids(base, groups) {
        if id == base {
            continue;
        }
        // `descendant_group_ids` is breadth-first, so a parent's depth is already
        // known by the time its child is reached.
        if let Some(group) = groups.iter().find(|g| g.id == id)
            && let Some(parent) = group.parent_id
            && let Some(parent_depth) = depth.get(&parent).copied()
        {
            depth.insert(id, parent_depth + 1);
        }
    }

    let mut candidates: Vec<(usize, Uuid)> = Vec::new();
    for group in groups {
        let Some(&group_depth) = depth.get(&group.id) else {
            continue;
        };
        if group.id == base {
            continue;
        }
        let Some(parent) = group.parent_id else {
            continue;
        };
        // Created by a refresh, not by the user.
        if stable_subgroup_id(parent, &group.name) != group.id {
            continue;
        }
        candidates.push((group_depth, group.id));
    }

    // Deepest first, so a child is considered before the parent it empties.
    candidates.sort_by_key(|(group_depth, _)| std::cmp::Reverse(*group_depth));

    let mut removed: std::collections::HashSet<Uuid> = std::collections::HashSet::new();
    let mut result = Vec::new();
    for (_, id) in candidates {
        let has_connection = connections.iter().any(|c| c.group_id == Some(id));
        let has_live_child = groups
            .iter()
            .any(|g| g.parent_id == Some(id) && !removed.contains(&g.id));
        if !has_connection && !has_live_child {
            removed.insert(id);
            result.push(id);
        }
    }
    result
}

/// Collects `base` and every group descended from it.
///
/// A dynamic refresh removes its old connections before applying the new plan.
/// Once entries can land in sub-groups, "the folder's connections" are no longer
/// only those directly under the base group — they can be under any descendant
/// sub-group the previous refresh created. This returns the whole subtree so the
/// caller deletes stale dynamic connections wherever a refresh may have put them.
#[must_use]
pub fn descendant_group_ids(base: Uuid, groups: &[crate::models::ConnectionGroup]) -> Vec<Uuid> {
    let mut result = vec![base];
    let mut i = 0;
    // Breadth-first over the parent pointers. Bounded by the group count, so a
    // malformed parent cycle cannot loop forever.
    while i < result.len() {
        let current = result[i];
        for g in groups {
            if g.parent_id == Some(current) && !result.contains(&g.id) {
                result.push(g.id);
            }
        }
        i += 1;
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_entries_valid() {
        let json = r#"[
            {"name": "web-01", "host": "10.0.0.1"},
            {"name": "web-02", "host": "10.0.0.2", "port": 2222, "username": "admin"}
        ]"#;

        let (entries, warnings) = parse_entries(json).unwrap();
        assert_eq!(entries.len(), 2);
        assert!(warnings.is_empty());
        assert_eq!(entries[0].name, "web-01");
        assert_eq!(entries[0].protocol, "ssh");
        assert_eq!(entries[1].port, Some(2222));
        assert_eq!(entries[1].username.as_deref(), Some("admin"));
    }

    #[test]
    fn test_parse_entries_skips_invalid() {
        let json = r#"[
            {"name": "", "host": "10.0.0.1"},
            {"name": "valid", "host": ""},
            {"name": "good", "host": "10.0.0.3"}
        ]"#;

        let (entries, warnings) = parse_entries(json).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].name, "good");
        assert_eq!(warnings.len(), 2);
    }

    #[test]
    fn test_parse_entries_invalid_json() {
        let result = parse_entries("not json");
        assert!(result.is_err());
    }

    #[test]
    fn test_stable_id_deterministic() {
        let group_id = Uuid::new_v4();
        let entry = DynamicConnectionEntry {
            name: "test".to_string(),
            host: "10.0.0.1".to_string(),
            port: None,
            protocol: "ssh".to_string(),
            username: None,
            group: None,
            tags: Vec::new(),
            description: None,
            protocol_config: None,
            inherit_credentials: false,
            standalone: false,
            icon: None,
            group_icon: None,
            offer_as_jump_host: None,
            stable_id: None,
            jump_host: None,
            automation: None,
        };

        let id1 = stable_connection_id(group_id, &entry);
        let id2 = stable_connection_id(group_id, &entry);
        assert_eq!(id1, id2);
    }

    #[test]
    fn test_stable_id_differs_for_different_entries() {
        let group_id = Uuid::new_v4();
        let entry1 = DynamicConnectionEntry {
            name: "web-01".to_string(),
            host: "10.0.0.1".to_string(),
            port: None,
            protocol: "ssh".to_string(),
            username: None,
            group: None,
            tags: Vec::new(),
            description: None,
            protocol_config: None,
            inherit_credentials: false,
            standalone: false,
            icon: None,
            group_icon: None,
            offer_as_jump_host: None,
            stable_id: None,
            jump_host: None,
            automation: None,
        };
        let entry2 = DynamicConnectionEntry {
            name: "web-02".to_string(),
            host: "10.0.0.2".to_string(),
            port: None,
            protocol: "ssh".to_string(),
            username: None,
            group: None,
            tags: Vec::new(),
            description: None,
            protocol_config: None,
            inherit_credentials: false,
            standalone: false,
            icon: None,
            group_icon: None,
            offer_as_jump_host: None,
            stable_id: None,
            jump_host: None,
            automation: None,
        };

        let id1 = stable_connection_id(group_id, &entry1);
        let id2 = stable_connection_id(group_id, &entry2);
        assert_ne!(id1, id2);
    }

    fn entry_in(name: &str, host: &str, group: Option<&str>) -> DynamicConnectionEntry {
        DynamicConnectionEntry {
            name: name.to_string(),
            host: host.to_string(),
            port: None,
            protocol: "ssh".to_string(),
            username: None,
            group: group.map(str::to_string),
            tags: Vec::new(),
            description: None,
            protocol_config: None,
            inherit_credentials: false,
            standalone: false,
            icon: None,
            group_icon: None,
            offer_as_jump_host: None,
            stable_id: None,
            jump_host: None,
            automation: None,
        }
    }

    fn standalone_entry(name: &str) -> DynamicConnectionEntry {
        DynamicConnectionEntry {
            standalone: true,
            stable_id: Some(format!("node:{name}")),
            ..entry_in(name, name, None)
        }
    }

    #[test]
    fn a_standalone_entry_is_made_once_then_left_as_edited() {
        let base = Uuid::new_v4();
        let entries = vec![standalone_entry("pve1"), entry_in("ct", "pve1", None)];

        let mut first = plan_dynamic_refresh(base, &entries);
        let changes = settle_standalone(&mut first, &[], &[], &[base], false);
        assert_eq!(first.connections.len(), 2, "made on the first refresh");
        assert!(!first.connections[0].is_dynamic);
        assert!(first.connections[1].is_dynamic);
        assert_eq!(changes.ids, vec![first.connections[0].id]);
        assert!(changes.delete.is_empty());

        // The user edits the node; the next refresh does not replace it.
        let mut edited = first.connections[0].clone();
        edited.username = Some("admin".to_string());
        let mut second = plan_dynamic_refresh(base, &entries);
        let again = settle_standalone(
            &mut second,
            &changes.ids,
            std::slice::from_ref(&edited),
            &[base],
            false,
        );
        assert_eq!(second.connections.len(), 1, "only the generated one");
        assert!(second.connections[0].is_dynamic);
        assert_eq!(again.ids, changes.ids);
        assert!(again.delete.is_empty());
    }

    #[test]
    fn an_incomplete_list_removes_no_standalone_connection() {
        let base = Uuid::new_v4();
        let mut first = plan_dynamic_refresh(base, &[standalone_entry("pve2")]);
        let made = settle_standalone(&mut first, &[], &[], &[base], false);
        let mut node = first.connections[0].clone();
        node.group_id = Some(base);

        // The node list could not be read: no entry for pve2 this time.
        let mut later = plan_dynamic_refresh(base, &[]);
        let kept = settle_standalone(
            &mut later,
            &made.ids,
            std::slice::from_ref(&node),
            &[base],
            true,
        );
        assert!(kept.delete.is_empty());
        assert_eq!(kept.ids, made.ids, "still recorded for a later refresh");

        // A full list without pve2 removes it.
        let mut full = plan_dynamic_refresh(base, &[]);
        let gone = settle_standalone(
            &mut full,
            &kept.ids,
            std::slice::from_ref(&node),
            &[base],
            false,
        );
        assert_eq!(gone.delete, made.ids);
        assert!(gone.ids.is_empty());
    }

    #[test]
    fn a_standalone_connection_goes_when_its_entry_does() {
        let base = Uuid::new_v4();
        let mut first = plan_dynamic_refresh(base, &[standalone_entry("pve2")]);
        let made = settle_standalone(&mut first, &[], &[], &[base], false);
        let node = first.connections[0].clone();

        let mut later = plan_dynamic_refresh(base, &[entry_in("ct", "pve1", None)]);
        let changes = settle_standalone(
            &mut later,
            &made.ids,
            std::slice::from_ref(&node),
            &[base],
            false,
        );
        assert_eq!(changes.delete, vec![node.id]);
        assert!(changes.ids.is_empty());

        // One the user moved out of the folder is left alone.
        let mut moved = node;
        moved.group_id = Some(Uuid::new_v4());
        let mut later = plan_dynamic_refresh(base, &[]);
        let changes = settle_standalone(&mut later, &made.ids, &[moved], &[base], false);
        assert!(changes.delete.is_empty());
    }

    #[test]
    fn plan_places_entries_in_stable_subgroups() {
        let base = Uuid::new_v4();
        let entries = vec![
            entry_in("web-01", "10.0.0.1", Some("web/prod")),
            entry_in("web-02", "10.0.0.2", Some("web/prod")),
            entry_in("db-01", "10.0.1.1", Some("db")),
            entry_in("flat", "10.0.2.1", None),
        ];

        let plan = plan_dynamic_refresh(base, &entries);

        // "web", "web/prod", "db" — three sub-groups, deduplicated.
        assert_eq!(plan.subgroups.len(), 3, "web, web/prod, db");
        let web = stable_subgroup_id(base, "web");
        let web_prod = stable_subgroup_id(web, "prod");
        let db = stable_subgroup_id(base, "db");
        assert!(
            plan.subgroups
                .iter()
                .any(|g| g.id == web && g.parent_id == Some(base))
        );
        assert!(
            plan.subgroups
                .iter()
                .any(|g| g.id == web_prod && g.parent_id == Some(web))
        );
        assert!(
            plan.subgroups
                .iter()
                .any(|g| g.id == db && g.parent_id == Some(base))
        );

        // Connections land in the leaf group; the flat one stays in the base.
        let by_name = |n: &str| {
            plan.connections
                .iter()
                .find(|c| c.name == n)
                .unwrap()
                .group_id
        };
        assert_eq!(by_name("web-01"), Some(web_prod));
        assert_eq!(by_name("db-01"), Some(db));
        assert_eq!(by_name("flat"), Some(base));
    }

    #[test]
    fn plan_is_idempotent_across_refreshes() {
        let base = Uuid::new_v4();
        let entries = vec![entry_in("web-01", "10.0.0.1", Some("web/prod"))];

        let first = plan_dynamic_refresh(base, &entries);
        let second = plan_dynamic_refresh(base, &entries);

        let ids = |p: &DynamicRefreshPlan| {
            let mut v: Vec<Uuid> = p.subgroups.iter().map(|g| g.id).collect();
            v.sort();
            v
        };
        assert_eq!(ids(&first), ids(&second), "sub-group ids are stable");
        assert_eq!(
            first.connections[0].id, second.connections[0].id,
            "connection ids are stable across refreshes"
        );
    }

    #[test]
    fn plan_ignores_blank_path_segments() {
        let base = Uuid::new_v4();
        // Leading, trailing and doubled separators must not create empty groups.
        let entries = vec![entry_in("h", "10.0.0.1", Some("/a//b/"))];

        let plan = plan_dynamic_refresh(base, &entries);

        assert_eq!(plan.subgroups.len(), 2, "only a and a/b");
        let a = stable_subgroup_id(base, "a");
        let a_b = stable_subgroup_id(a, "b");
        assert_eq!(plan.connections[0].group_id, Some(a_b));
    }

    #[test]
    fn descendant_group_ids_walks_the_whole_subtree() {
        use crate::models::ConnectionGroup;
        let base = Uuid::new_v4();

        let mut child = ConnectionGroup::with_parent("child".to_string(), base);
        let child_id = child.id;
        let mut grandchild = ConnectionGroup::with_parent("gc".to_string(), child_id);
        let gc_id = grandchild.id;
        let unrelated = ConnectionGroup::new("other".to_string());

        // Give the two we care about deterministic ids for the assertion.
        child.id = child_id;
        grandchild.id = gc_id;

        let groups = vec![child, grandchild, unrelated.clone()];
        let subtree = descendant_group_ids(base, &groups);

        assert!(subtree.contains(&base));
        assert!(subtree.contains(&child_id));
        assert!(subtree.contains(&gc_id));
        assert!(
            !subtree.contains(&unrelated.id),
            "an unrelated root is excluded"
        );
    }

    /// Builds the sub-group a refresh would create for `segment` under `parent`,
    /// with the deterministic id that marks it as refresh-created.
    fn refresh_made_subgroup(parent: Uuid, segment: &str) -> crate::models::ConnectionGroup {
        let mut group = crate::models::ConnectionGroup::with_parent(segment.to_string(), parent);
        group.id = stable_subgroup_id(parent, segment);
        group
    }

    #[test]
    fn empty_refresh_made_subgroups_are_swept() {
        let base = Uuid::new_v4();
        let web = refresh_made_subgroup(base, "web");
        let db = refresh_made_subgroup(base, "db");

        // `web` still holds a connection; `db` no longer does.
        let mut kept = Connection::new(
            "srv".to_string(),
            "srv.example.com".to_string(),
            22,
            crate::models::ProtocolConfig::Ssh(crate::models::SshConfig::default()),
        );
        kept.group_id = Some(web.id);

        let db_id = db.id;
        let stale = empty_dynamic_subgroup_ids(base, &[web, db], &[kept]);

        assert_eq!(stale, vec![db_id], "only the empty sub-group is swept");
    }

    #[test]
    fn a_user_made_subgroup_is_never_swept() {
        let base = Uuid::new_v4();
        // Random id — the marker of a folder the user created by hand.
        let manual = crate::models::ConnectionGroup::with_parent("mine".to_string(), base);

        let stale = empty_dynamic_subgroup_ids(base, &[manual], &[]);

        assert!(
            stale.is_empty(),
            "an empty folder the user made is theirs to delete, not ours"
        );
    }

    #[test]
    fn a_nested_empty_path_is_swept_deepest_first() {
        let base = Uuid::new_v4();
        let web = refresh_made_subgroup(base, "web");
        let prod = refresh_made_subgroup(web.id, "production");

        let stale = empty_dynamic_subgroup_ids(base, &[web.clone(), prod.clone()], &[]);

        assert_eq!(
            stale,
            vec![prod.id, web.id],
            "the child is reported before the parent, so one pass removes both"
        );
    }

    #[test]
    fn a_subgroup_with_a_live_child_is_kept() {
        let base = Uuid::new_v4();
        let web = refresh_made_subgroup(base, "web");
        let prod = refresh_made_subgroup(web.id, "production");

        let mut kept = Connection::new(
            "srv".to_string(),
            "srv.example.com".to_string(),
            22,
            crate::models::ProtocolConfig::Ssh(crate::models::SshConfig::default()),
        );
        kept.group_id = Some(prod.id);

        let stale = empty_dynamic_subgroup_ids(base, &[web, prod], &[kept]);

        assert!(
            stale.is_empty(),
            "a parent whose child still holds a connection stays"
        );
    }

    #[test]
    fn parses_the_issue_410_full_schema_entry() {
        // The exact shape issue #410 asks for: a connection defined with the
        // native protocol_config, including an SSH startup_command and
        // auth_method.
        let json = r#"[
            {
                "name": "Demo US West 1 Worker 01",
                "description": "Worker node",
                "protocol": "ssh",
                "host": "demo-us-west-1-worker-01",
                "port": 22,
                "username": "adm_user",
                "group": "demo",
                "tags": ["tag:prod", "tag:us-west-1"],
                "protocol_config": {
                    "type": "Ssh",
                    "startup_command": "tmux new-session -A -s my-session",
                    "auth_method": "agent"
                }
            }
        ]"#;

        let (entries, warnings) = parse_entries(json).unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(entries.len(), 1);
        let entry = &entries[0];
        let cfg = entry
            .protocol_config
            .as_ref()
            .expect("protocol_config present");
        match cfg {
            crate::models::ProtocolConfig::Ssh(ssh) => {
                assert_eq!(
                    ssh.startup_command.as_deref(),
                    Some("tmux new-session -A -s my-session")
                );
                assert_eq!(ssh.auth_method, crate::models::SshAuthMethod::Agent);
            }
            other => panic!("expected Ssh config, got {other:?}"),
        }
    }

    #[test]
    fn entry_to_connection_preserves_protocol_config() {
        let json = r#"[
            {
                "name": "worker",
                "host": "10.0.0.9",
                "protocol": "ssh",
                "protocol_config": {
                    "type": "Ssh",
                    "startup_command": "tmux new-session -A -s s",
                    "auth_method": "agent"
                }
            }
        ]"#;
        let (entries, _) = parse_entries(json).unwrap();
        let conn = entry_to_connection(&entries[0], Uuid::new_v4());

        assert!(conn.is_dynamic);
        assert_eq!(conn.port, 22, "SSH default port still applies");
        match &conn.protocol_config {
            crate::models::ProtocolConfig::Ssh(ssh) => {
                assert_eq!(
                    ssh.startup_command.as_deref(),
                    Some("tmux new-session -A -s s")
                );
                assert_eq!(ssh.auth_method, crate::models::SshAuthMethod::Agent);
            }
            other => panic!("expected Ssh config, got {other:?}"),
        }
    }

    #[test]
    fn protocol_config_tag_overrides_the_protocol_string_and_port_default() {
        // The protocol_config tag wins over the `protocol` string, and the
        // protocol's default port is derived from it.
        let json = r#"[
            {
                "name": "desk",
                "host": "10.0.0.5",
                "protocol": "ssh",
                "protocol_config": { "type": "Rdp" }
            }
        ]"#;
        let (entries, _) = parse_entries(json).unwrap();
        let conn = entry_to_connection(&entries[0], Uuid::new_v4());

        assert_eq!(
            conn.protocol_config.protocol_type(),
            crate::models::ProtocolType::Rdp
        );
        assert_eq!(conn.port, 3389, "RDP default port from the config tag");
    }

    #[test]
    fn an_entry_without_protocol_config_is_unchanged() {
        // Backward compatibility: no protocol_config behaves exactly as before.
        let entry = entry_in("plain", "10.0.0.1", None);
        assert!(entry.protocol_config.is_none());
        let conn = entry_to_connection(&entry, Uuid::new_v4());
        assert_eq!(
            conn.protocol_config.protocol_type(),
            crate::models::ProtocolType::Ssh
        );
        assert_eq!(conn.port, 22);
    }

    #[test]
    fn an_entry_can_ask_to_inherit_the_folder_credentials() {
        let json =
            r#"[{"name":"a","host":"h","inherit_credentials":true},{"name":"b","host":"h"}]"#;
        let (entries, _) = parse_entries(json).unwrap();
        let group = Uuid::new_v4();
        let a = entry_to_connection(&entries[0], group);
        let b = entry_to_connection(&entries[1], group);
        assert_eq!(a.password_source, crate::models::PasswordSource::Inherit);
        let crate::models::ProtocolConfig::Ssh(ref ssh) = a.protocol_config else {
            panic!("expected SSH");
        };
        assert_eq!(ssh.key_source, crate::models::SshKeySource::Inherit);
        assert_eq!(b.password_source, crate::models::PasswordSource::None);
    }

    #[test]
    fn entries_set_the_icons_of_their_connection_and_sub_folder() {
        let json = r#"[
            {"name":"a","host":"h","group":"site/rack","icon":"computer-symbolic","group_icon":"network-server-symbolic"},
            {"name":"b","host":"h","group":"site/rack","group_icon":"other-symbolic"},
            {"name":"c","host":"h","icon":"  "}
        ]"#;
        let (entries, _) = parse_entries(json).unwrap();
        let base = Uuid::new_v4();
        let plan = plan_dynamic_refresh(base, &entries);
        let site = plan.subgroups.iter().find(|g| g.name == "site").unwrap();
        let rack = plan.subgroups.iter().find(|g| g.name == "rack").unwrap();
        assert_eq!(site.icon, None, "only the folder the entry lands in");
        assert_eq!(
            rack.icon.as_deref(),
            Some("network-server-symbolic"),
            "the first entry naming an icon wins"
        );
        let icons: Vec<Option<&str>> = plan.connections.iter().map(|c| c.icon.as_deref()).collect();
        assert_eq!(
            icons,
            [Some("computer-symbolic"), None, None],
            "a blank icon is none"
        );
    }

    #[test]
    fn a_stable_id_keeps_the_connection_id_when_host_name_or_sub_folder_change() {
        let base = Uuid::new_v4();
        let before =
            r#"[{"name":"db (100)","host":"10.0.0.5","group":"pve1","stable_id":"vm-100"}]"#;
        let after =
            r#"[{"name":"database (100)","host":"10.0.0.9","group":"pve2","stable_id":"vm-100"}]"#;
        let plain = r#"[{"name":"db (100)","host":"10.0.0.5","group":"pve1"}]"#;
        let id = |json: &str| {
            let (entries, _) = parse_entries(json).unwrap();
            plan_dynamic_refresh(base, &entries).connections[0].id
        };
        assert_eq!(id(before), id(after));
        assert_ne!(id(before), id(plain), "a stable id is its own key");
    }

    #[test]
    fn a_refresh_keeps_the_credentials_the_entry_leaves_unset() {
        use crate::models::{PasswordSource, ProtocolConfig, SshKeySource};
        use crate::variables::Variable;

        let base = Uuid::new_v4();
        let json = r#"[
            {"name":"vm","host":"10.0.0.5","stable_id":"vm-1","username":"${vm_user}"},
            {"name":"ct","host":"pve","username":"root","inherit_credentials":true},
            {"name":"new","host":"h"}
        ]"#;
        let (entries, _) = parse_entries(json).unwrap();
        let mut first = plan_dynamic_refresh(base, &entries);

        // What the user set in the editor after the first refresh.
        let vm = &mut first.connections[0];
        vm.password_source = PasswordSource::Vault;
        vm.local_variables
            .insert("vm_user".into(), Variable::new("vm_user", "admin"));
        if let ProtocolConfig::Ssh(ssh) = &mut vm.protocol_config {
            ssh.key_source = SshKeySource::File {
                path: "/keys/vm".into(),
            };
        }
        let ct = &mut first.connections[1];
        ct.password_source = PasswordSource::Prompt;
        ct.username = Some("admin".into());

        let mut second = plan_dynamic_refresh(base, &entries);
        keep_user_credentials(&mut second, &entries, &first.connections);

        let vm = &second.connections[0];
        assert_eq!(
            vm.username.as_deref(),
            Some("${vm_user}"),
            "the entry's username wins"
        );
        assert_eq!(vm.password_source, PasswordSource::Vault);
        assert_eq!(vm.local_variables["vm_user"].value, "admin");
        let ProtocolConfig::Ssh(ssh) = &vm.protocol_config else {
            panic!("expected SSH");
        };
        assert!(matches!(ssh.key_source, SshKeySource::File { .. }));

        let ct = &second.connections[1];
        assert_eq!(ct.username.as_deref(), Some("root"), "set by the entry");
        assert_eq!(
            ct.password_source,
            PasswordSource::Inherit,
            "the entry inherits the folder's credentials"
        );

        let new = &second.connections[2];
        assert_eq!(
            new.password_source,
            PasswordSource::default(),
            "nothing to keep"
        );
    }

    #[test]
    fn credentials_do_not_follow_an_entry_to_another_host() {
        use crate::models::PasswordSource;

        let base = Uuid::new_v4();
        let before = r#"[{"name":"vm","host":"10.0.0.5","stable_id":"vm-1"},
                          {"name":"web","host":"10.0.0.6","port":22}]"#;
        let (entries, _) = parse_entries(before).unwrap();
        let mut first = plan_dynamic_refresh(base, &entries);
        for c in &mut first.connections {
            c.password_source = PasswordSource::Vault;
            c.secret_backend = Some(base);
            c.vault_entry = Some(crate::models::VaultEntryRef {
                id: "saved".into(),
                name: "Login".into(),
            });
            c.username = Some("admin".into());
        }

        // The same stable id and the same name now point elsewhere.
        let after = r#"[{"name":"vm","host":"203.0.113.9","stable_id":"vm-1"},
                         {"name":"web","host":"10.0.0.6","port":2222}]"#;
        let (entries, _) = parse_entries(after).unwrap();
        let mut second = plan_dynamic_refresh(base, &entries);
        assert_eq!(second.connections[0].id, first.connections[0].id);
        assert_eq!(second.connections[1].id, first.connections[1].id);
        keep_user_credentials(&mut second, &entries, &first.connections);
        for c in &second.connections {
            assert_eq!(c.password_source, PasswordSource::default(), "{}", c.name);
            assert_eq!(c.username, None, "{}", c.name);
            assert!(c.secret_backend.is_none() && c.vault_entry.is_none());
        }

        // Back at the old host, they are kept again.
        let (entries, _) = parse_entries(before).unwrap();
        let mut third = plan_dynamic_refresh(base, &entries);
        keep_user_credentials(&mut third, &entries, &first.connections);
        assert!(third.connections.iter().all(|c| {
            c.password_source == PasswordSource::Vault
                && c.secret_backend == Some(base)
                && c.chosen_vault_entry()
                    .is_some_and(|entry| entry.id == "saved")
        }));
    }

    /// A Proxmox VM alternates between SSH to its address and the serial
    /// console on its node. Its user (`vm_user`) must survive the round trip;
    /// a secret variable must not follow it to the other host.
    #[test]
    fn plain_variables_follow_a_vm_between_ssh_and_serial() {
        use crate::variables::Variable;

        let base = Uuid::new_v4();
        let ssh = r#"[{"name":"vm","host":"10.0.0.5","stable_id":"vm-1"}]"#;
        let serial = r#"[{"name":"vm","host":"pve1","stable_id":"vm-1"}]"#;
        let plan = |json: &str, existing: &[Connection]| {
            let (entries, _) = parse_entries(json).unwrap();
            let mut plan = plan_dynamic_refresh(base, &entries);
            keep_user_credentials(&mut plan, &entries, existing);
            plan.connections
        };

        let mut first = plan(ssh, &[]);
        first[0]
            .local_variables
            .insert("vm_user".into(), Variable::new("vm_user", "admin"));
        first[0]
            .local_variables
            .insert("token".into(), Variable::new_secret("token", "synthetic"));

        let second = plan(serial, &first);
        assert_eq!(second[0].id, first[0].id);
        assert_eq!(second[0].local_variables["vm_user"].value, "admin");
        assert!(!second[0].local_variables.contains_key("token"));

        let third = plan(ssh, &second);
        assert_eq!(third[0].local_variables["vm_user"].value, "admin");
    }

    #[test]
    fn a_name_typed_over_a_variable_username_survives_a_refresh() {
        let base = Uuid::new_v4();
        let json = r#"[
            {"name":"vm","host":"10.0.0.5","stable_id":"vm-1","username":"${vm_user}"},
            {"name":"other","host":"10.0.0.6","stable_id":"vm-2","username":"${vm_user}"}
        ]"#;
        let (entries, _) = parse_entries(json).unwrap();
        let mut first = plan_dynamic_refresh(base, &entries);
        first.connections[0].username = Some("root".into());
        first.connections[1].username = Some("  ".into());

        let mut second = plan_dynamic_refresh(base, &entries);
        keep_user_credentials(&mut second, &entries, &first.connections);
        assert_eq!(second.connections[0].username.as_deref(), Some("root"));
        assert_eq!(
            second.connections[1].username.as_deref(),
            Some("${vm_user}"),
            "a blank username is not a name"
        );
    }

    #[test]
    fn only_a_lone_variable_is_a_username_default() {
        assert!(is_variable_reference("${vm_user}"));
        assert!(is_variable_reference(" ${a1} "));
        assert!(!is_variable_reference("root"));
        assert!(!is_variable_reference("${a}-admin"));
        assert!(!is_variable_reference("${}"));
        assert!(!is_variable_reference("${a b}"));
    }

    #[test]
    fn a_jump_host_names_another_entry_of_the_same_output() {
        let json = r#"[
            {"name":"vm","host":"10.0.0.5","jump_host":"node"},
            {"name":"node","host":"pve1","group":"pve1"},
            {"name":"lost","host":"h","jump_host":"nobody"},
            {"name":"self","host":"h","jump_host":"self"}
        ]"#;
        let (entries, _) = parse_entries(json).unwrap();
        let plan = plan_dynamic_refresh(Uuid::new_v4(), &entries);
        let jump = |index: usize| match &plan.connections[index].protocol_config {
            crate::models::ProtocolConfig::Ssh(ssh) => ssh.jump_host_id,
            _ => panic!("expected SSH"),
        };
        assert_eq!(jump(0), Some(plan.connections[1].id));
        assert_eq!(jump(2), None, "an unknown name is ignored");
        assert_eq!(jump(3), None, "an entry is not its own jump host");
    }

    #[test]
    fn an_entry_can_keep_its_connection_out_of_the_jump_host_pickers() {
        let json = r#"[
            {"name":"a","host":"h","offer_as_jump_host":false},
            {"name":"b","host":"h"}
        ]"#;
        let (entries, _) = parse_entries(json).unwrap();
        let plan = plan_dynamic_refresh(Uuid::new_v4(), &entries);
        let offered: Vec<bool> = plan
            .connections
            .iter()
            .map(|c| c.offer_as_jump_host)
            .collect();
        assert_eq!(offered, [false, true], "unset keeps the default");
    }

    #[test]
    fn a_refresh_gives_an_existing_sub_folder_an_icon_but_never_replaces_one() {
        let parent = Uuid::new_v4();
        let mut planned = crate::models::ConnectionGroup::with_parent("node".to_string(), parent);
        planned.icon = Some("network-server-symbolic".to_string());

        let bare = crate::models::ConnectionGroup::with_parent("node".to_string(), parent);
        let updated = subgroup_icon_update(&bare, &planned).expect("an icon to fill in");
        assert_eq!(updated.id, bare.id);
        assert_eq!(updated.icon.as_deref(), Some("network-server-symbolic"));

        let mut chosen = bare.clone();
        chosen.icon = Some("🖥".to_string());
        assert_eq!(
            subgroup_icon_update(&chosen, &planned),
            None,
            "the user's icon stays"
        );

        planned.icon = None;
        assert_eq!(
            subgroup_icon_update(&bare, &planned),
            None,
            "nothing to fill in"
        );
    }
}
