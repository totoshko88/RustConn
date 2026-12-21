//! Dynamic folder management commands.

use std::path::Path;

use rustconn_core::config::ConfigManager;
use rustconn_core::connection::ConnectionManager;
use rustconn_core::dynamic_folder;

use crate::cli::{DynamicFolderCommands, OutputFormat};
use crate::error::CliError;
use crate::util::create_config_manager;

/// Dynamic folder command handler
///
/// # Errors
///
/// Returns:
/// - [`CliError::Config`] when configuration cannot be read or written
/// - [`CliError::DynamicFolder`] when a dynamic folder operation fails
///   (duplicate name, missing folder, invalid filter expression)
pub(super) fn cmd_dynamic_folder(
    config_path: Option<&Path>,
    subcmd: DynamicFolderCommands,
) -> Result<(), CliError> {
    match subcmd {
        DynamicFolderCommands::List { format } => {
            cmd_dynamic_folder_list(config_path, OutputFormat::effective(format))
        }
        DynamicFolderCommands::Show { name } => cmd_dynamic_folder_show(config_path, &name),
        DynamicFolderCommands::Refresh { name } => cmd_dynamic_folder_refresh(config_path, &name),
        DynamicFolderCommands::Set {
            name,
            script,
            proxmox_host,
            proxmox_port,
            proxmox_user,
            proxmox_no_jump,
            proxmox_no_serial,
            workdir,
            timeout,
            refresh_interval,
        } => cmd_dynamic_folder_set(
            config_path,
            &name,
            &FolderSource {
                script: script.unwrap_or_default(),
                proxmox: proxmox_host.map(|host| rustconn_core::models::ProxmoxSource {
                    ssh_through_host: !proxmox_no_jump,
                    serial_fallback: !proxmox_no_serial,
                    ..rustconn_core::models::ProxmoxSource::new(
                        host,
                        proxmox_port,
                        Some(proxmox_user),
                    )
                }),
            },
            workdir.as_deref(),
            timeout,
            refresh_interval,
        ),
        DynamicFolderCommands::Remove { name } => cmd_dynamic_folder_remove(config_path, &name),
    }
}

fn cmd_dynamic_folder_list(
    config_path: Option<&Path>,
    format: OutputFormat,
) -> Result<(), CliError> {
    let config_manager = create_config_manager(config_path)?;
    let rt = command_runtime()?;
    let _enter = rt.enter();
    let conn_manager = load_connection_manager(&config_manager)?;

    let groups: Vec<_> = conn_manager
        .list_groups()
        .into_iter()
        .filter(|g| g.dynamic_folder.is_some())
        .collect();

    if groups.is_empty() && !matches!(format, OutputFormat::Json) {
        println!("No dynamic folders configured.");
        return Ok(());
    }

    match format {
        OutputFormat::Table => {
            let name_width = groups
                .iter()
                .map(|g| g.name.len())
                .max()
                .unwrap_or(4)
                .max(4);
            println!(
                "{:<name_width$}  {:>10}  {:>7}  LAST REFRESHED",
                "GROUP", "TIMEOUT", "REFRESH"
            );
            println!("{:-<name_width$}  {:-<10}  {:-<7}  {:-<20}", "", "", "", "");

            for group in &groups {
                // `groups` was filtered on `dynamic_folder.is_some()` above.
                let df = group
                    .dynamic_folder
                    .as_ref()
                    .unwrap_or_else(|| unreachable!("groups pre-filtered to dynamic folders"));
                let refresh = df
                    .refresh_interval_secs
                    .map_or_else(|| "manual".to_string(), |s| format!("{s}s"));
                let last = df.last_refreshed_at.map_or_else(
                    || "never".to_string(),
                    |t| t.format("%Y-%m-%d %H:%M").to_string(),
                );
                println!(
                    "{:<name_width$}  {:>8}s  {:>7}  {last}",
                    group.name, df.timeout_secs, refresh
                );
            }
        }
        OutputFormat::Json => {
            let json_groups: Vec<_> = groups
                .iter()
                .map(|g| {
                    // `groups` was filtered on `dynamic_folder.is_some()` above.
                    let df = g
                        .dynamic_folder
                        .as_ref()
                        .unwrap_or_else(|| unreachable!("groups pre-filtered to dynamic folders"));
                    dynamic_folder_json(g, df)
                })
                .collect();
            println!(
                "{}",
                serde_json::to_string_pretty(&json_groups)
                    .map_err(|e| CliError::DynamicFolder(e.to_string()))?
            );
        }
        OutputFormat::Csv => {
            println!("group,script,timeout_secs,refresh_interval_secs,last_refreshed_at");
            for group in &groups {
                // `groups` was filtered on `dynamic_folder.is_some()` above.
                let df = group
                    .dynamic_folder
                    .as_ref()
                    .unwrap_or_else(|| unreachable!("groups pre-filtered to dynamic folders"));
                let refresh = df
                    .refresh_interval_secs
                    .map_or_else(String::new, |s| s.to_string());
                let last = df
                    .last_refreshed_at
                    .map_or_else(String::new, |t| t.to_rfc3339());
                println!(
                    "{},{},{},{},{}",
                    crate::format::escape_csv_field(&group.name),
                    crate::format::escape_csv_field(&script_column(df)),
                    df.timeout_secs,
                    refresh,
                    last
                );
            }
        }
    }

    Ok(())
}

/// The `script` column of `dynamic-folder list --format csv`: the script, or
/// `proxmox:<host>:<port>` for a Proxmox VE folder, whose script is empty.
fn script_column(df: &rustconn_core::models::DynamicFolderConfig) -> String {
    df.proxmox.as_ref().map_or_else(
        || df.script.clone(),
        |pve| format!("proxmox:{}:{}", pve.host, pve.port),
    )
}

/// One entry of `dynamic-folder list --format json`.
///
/// `proxmox` carries `host`, `port`, `ssh_through_host` and `serial_fallback`
/// and is `null` for a script folder. The login name is left out, as in
/// `show`: this output may end up in logs, and the folder's Dynamic tab
/// shows it.
fn dynamic_folder_json(
    group: &rustconn_core::models::ConnectionGroup,
    df: &rustconn_core::models::DynamicFolderConfig,
) -> serde_json::Value {
    let proxmox = df.proxmox.as_ref().map(|pve| {
        serde_json::json!({
            "host": pve.host,
            "port": pve.port,
            "ssh_through_host": pve.ssh_through_host,
            "serial_fallback": pve.serial_fallback,
        })
    });
    serde_json::json!({
        "id": group.id.to_string(),
        "name": group.name,
        "script": df.script,
        "proxmox": proxmox,
        "working_directory": df.working_directory,
        "timeout_secs": df.timeout_secs,
        "refresh_interval_secs": df.refresh_interval_secs,
        "last_refreshed_at": df.last_refreshed_at,
        "last_error": df.last_error,
    })
}

fn cmd_dynamic_folder_show(config_path: Option<&Path>, name: &str) -> Result<(), CliError> {
    let config_manager = create_config_manager(config_path)?;
    let rt = command_runtime()?;
    let _enter = rt.enter();
    let conn_manager = load_connection_manager(&config_manager)?;

    let group = find_group_with_dynamic_folder(&conn_manager, name)?;
    let df = group
        .dynamic_folder
        .as_ref()
        .ok_or_else(|| CliError::DynamicFolder("Group has no dynamic folder".to_string()))?;

    println!("Group:             {}", group.name);
    println!("ID:                {}", group.id);
    if let Some(ref pve) = df.proxmox {
        // The login name is left out: this output may end up in logs, and
        // the folder's Dynamic tab shows it.
        println!("Proxmox Host:      {}:{}", pve.host, pve.port);
        let on_off = |on: bool| if on { "on" } else { "off" };
        println!("SSH Through Host:  {}", on_off(pve.ssh_through_host));
        println!("Serial Fallback:   {}", on_off(pve.serial_fallback));
    } else {
        println!("Script:            {}", df.script);
    }
    if let Some(ref dir) = df.working_directory {
        println!("Working Directory: {}", dir.display());
    }
    println!("Timeout:           {}s", df.timeout_secs);
    println!(
        "Refresh Interval:  {}",
        df.refresh_interval_secs
            .map_or_else(|| "manual".to_string(), |s| format!("{s}s"))
    );
    println!(
        "Last Refreshed:    {}",
        df.last_refreshed_at.map_or_else(
            || "never".to_string(),
            |t| t.format("%Y-%m-%d %H:%M:%S").to_string()
        )
    );
    if let Some(ref err) = df.last_error {
        println!("Last Error:        {err}");
    }

    // Show generated connections
    // A refresh may put connections in sub-folders (a script's `group`
    // paths, a Proxmox cluster's nodes), so the whole subtree is listed.
    let subtree = dynamic_folder::descendant_group_ids(group.id, &conn_manager.list_groups_owned());
    let connections: Vec<_> = conn_manager
        .list_connections()
        .into_iter()
        .filter(|c| c.is_dynamic && c.group_id.is_some_and(|g| subtree.contains(&g)))
        .collect();

    if connections.is_empty() {
        println!("\nNo generated connections (run `dynamic-folder refresh` first).");
    } else {
        println!("\nGenerated Connections ({}):", connections.len());
        let name_w = connections
            .iter()
            .map(|c| c.name.len())
            .max()
            .unwrap_or(4)
            .max(4);
        println!("  {:<name_w$}  HOST", "NAME");
        for conn in &connections {
            println!("  {:<name_w$}  {}", conn.name, conn.host);
        }
    }

    Ok(())
}

fn cmd_dynamic_folder_refresh(config_path: Option<&Path>, name: &str) -> Result<(), CliError> {
    let config_manager = create_config_manager(config_path)?;
    let rt = command_runtime()?;
    let _enter = rt.enter();
    let mut conn_manager = load_connection_manager(&config_manager)?;

    let group = find_group_with_dynamic_folder(&conn_manager, name)?;
    let group_id = group.id;
    let group_name = group.name.clone();
    let config = group
        .dynamic_folder
        .ok_or_else(|| CliError::DynamicFolder("Group has no dynamic folder".to_string()))?;

    println!("Refreshing dynamic folder '{group_name}'...");

    // Run the script, or list the guests of the folder's Proxmox host with
    // the folder's credentials.
    let login = match config.proxmox {
        Some(ref source) => proxmox_login(&config_manager, &conn_manager, source, group_id),
        None => rustconn_core::proxmox::SshLogin::default(),
    };
    let result = rt
        .block_on(dynamic_folder::execute(&config, &login))
        .map_err(|e| CliError::DynamicFolder(e.to_string()))?;

    // Print warnings
    for warning in &result.warnings {
        eprintln!("  Warning: {warning}");
    }

    // Remove old dynamic connections across the folder's whole subtree —
    // entries may have been placed in sub-groups by a previous refresh, not
    // only directly under the base group.
    let subtree = dynamic_folder::descendant_group_ids(group_id, &conn_manager.list_groups_owned());
    let old_dynamic: Vec<rustconn_core::models::Connection> = conn_manager
        .list_connections()
        .into_iter()
        .filter(|c| c.is_dynamic && c.group_id.is_some_and(|g| subtree.contains(&g)))
        .cloned()
        .collect();

    for conn in &old_dynamic {
        let _ = conn_manager.delete_connection(conn.id);
    }

    // Materialise the refresh: create any sub-groups the entries' `group` paths
    // ask for (idempotent, stable ids, skip existing), then the connections,
    // with the credentials the user set on the ones they replace.
    let mut plan = dynamic_folder::plan_dynamic_refresh(group_id, &result.entries);
    dynamic_folder::keep_user_credentials(&mut plan, &result.entries, &old_dynamic);
    // A node of a Proxmox cluster is an ordinary connection: made once, then
    // left as the user edits it, and removed when the node is gone.
    let previous_standalone = conn_manager
        .get_group(group_id)
        .and_then(|g| g.dynamic_folder.as_ref())
        .map(|df| df.standalone_connections.clone())
        .unwrap_or_default();
    let standalone = dynamic_folder::settle_standalone(
        &mut plan,
        &previous_standalone,
        &conn_manager.list_connections_owned(),
        &subtree,
        result.keep_unlisted_standalone,
    );
    for conn_id in &standalone.delete {
        let _ = conn_manager.delete_connection(*conn_id);
    }
    let existing_group_ids: std::collections::HashSet<uuid::Uuid> =
        conn_manager.list_groups().iter().map(|g| g.id).collect();
    for subgroup in plan.subgroups {
        if !existing_group_ids.contains(&subgroup.id) {
            let _ = conn_manager.create_group_from(subgroup);
        } else if let Some(updated) = conn_manager
            .get_group(subgroup.id)
            .and_then(|existing| dynamic_folder::subgroup_icon_update(existing, &subgroup))
        {
            let _ = conn_manager.update_group(updated.id, updated);
        }
    }
    for conn in plan.connections {
        let _ = conn_manager.create_connection_from(conn);
    }

    // Sweep sub-groups a previous refresh created that no entry lands in any
    // more, so an upstream reorganisation does not leave dead folders behind.
    // Only refresh-created folders are candidates — a folder the user made by
    // hand inside the dynamic folder is never removed.
    let stale_subgroups = dynamic_folder::empty_dynamic_subgroup_ids(
        group_id,
        &conn_manager.list_groups_owned(),
        &conn_manager.list_connections_owned(),
    );
    for subgroup_id in stale_subgroups {
        let _ = conn_manager.delete_group(subgroup_id);
    }

    // Update group's last_refreshed_at
    if let Some(mut group) = conn_manager.get_group(group_id).cloned() {
        if let Some(ref mut df) = group.dynamic_folder {
            df.last_refreshed_at = Some(chrono::Utc::now());
            df.last_error = None;
            df.standalone_connections = standalone.ids;
        }
        let _ = conn_manager.update_group(group_id, group);
    }

    flush(&rt, &conn_manager)?;

    println!(
        "Done: {} connections generated in {:.1}s",
        result.entries.len(),
        result.duration.as_secs_f64()
    );

    Ok(())
}

/// Finds a group by name or UUID that has a dynamic folder configured.
fn find_group_with_dynamic_folder(
    conn_manager: &ConnectionManager,
    name: &str,
) -> Result<rustconn_core::ConnectionGroup, CliError> {
    // Try UUID first
    if let Ok(id) = uuid::Uuid::parse_str(name)
        && let Some(group) = conn_manager.get_group(id)
    {
        if group.dynamic_folder.is_some() {
            return Ok(group.clone());
        }
        return Err(CliError::DynamicFolder(format!(
            "Group '{}' has no dynamic folder configured",
            group.name
        )));
    }

    // Search by name (case-insensitive)
    let name_lower = name.to_lowercase();
    let matches: Vec<_> = conn_manager
        .list_groups()
        .into_iter()
        .filter(|g| g.name.to_lowercase() == name_lower && g.dynamic_folder.is_some())
        .collect();

    match matches.len() {
        0 => Err(CliError::DynamicFolder(format!(
            "No dynamic folder group found matching '{name}'"
        ))),
        1 => Ok(matches[0].clone()),
        _ => Err(CliError::DynamicFolder(format!(
            "Multiple groups match '{name}'. Use the group UUID instead."
        ))),
    }
}

/// A runtime for the command's duration.
///
/// `ConnectionManager::new` spawns the debounced persistence tasks, so it
/// panics outside a Tokio runtime even though the CLI is synchronous. Every
/// subcommand enters one before it loads the manager.
fn command_runtime() -> Result<tokio::runtime::Runtime, CliError> {
    tokio::runtime::Runtime::new()
        .map_err(|e| CliError::DynamicFolder(format!("Failed to create runtime: {e}")))
}

/// Writes pending changes: the manager saves on a debounce timer that a
/// short-lived command would not wait for.
fn flush(rt: &tokio::runtime::Runtime, conn_manager: &ConnectionManager) -> Result<(), CliError> {
    rt.block_on(conn_manager.flush_persistence())
        .map_err(|e| CliError::DynamicFolder(format!("Failed to persist changes: {e}")))
}

/// Loads a ConnectionManager from the config.
fn load_connection_manager(config_manager: &ConfigManager) -> Result<ConnectionManager, CliError> {
    ConnectionManager::new(config_manager.clone())
        .map_err(|e| CliError::DynamicFolder(format!("Failed to load connections: {e}")))
}

/// Where a dynamic folder's connections come from.
struct FolderSource {
    script: String,
    proxmox: Option<rustconn_core::models::ProxmoxSource>,
}

fn cmd_dynamic_folder_set(
    config_path: Option<&Path>,
    name: &str,
    source: &FolderSource,
    workdir: Option<&str>,
    timeout: u64,
    refresh_interval: u64,
) -> Result<(), CliError> {
    let config_manager = create_config_manager(config_path)?;
    let rt = command_runtime()?;
    let _enter = rt.enter();
    let mut conn_manager = load_connection_manager(&config_manager)?;

    let group = find_group_by_name(&conn_manager, name)?;
    let group_id = group.id;
    let group_name = group.name.clone();

    if let Some(pve) = &source.proxmox {
        pve.validate()
            .map_err(|e| CliError::DynamicFolder(e.to_string()))?;
    }

    let mut config = rustconn_core::DynamicFolderConfig::new(source.script.clone());
    config.proxmox.clone_from(&source.proxmox);
    if let Some(dir) = workdir {
        config.working_directory = Some(std::path::PathBuf::from(dir));
    }
    config.timeout_secs = timeout;
    config.refresh_interval_secs = if refresh_interval > 0 {
        Some(refresh_interval)
    } else {
        None
    };

    // Preserve existing last_refreshed_at if updating
    if let Some(ref existing) = group.dynamic_folder {
        config.last_refreshed_at = existing.last_refreshed_at;
    }

    let mut updated = group.clone();
    updated.dynamic_folder = Some(config);
    conn_manager
        .update_group(group_id, updated)
        .map_err(|e| CliError::DynamicFolder(format!("Failed to update group: {e}")))?;

    let action = if group.dynamic_folder.is_some() {
        "Updated"
    } else {
        "Created"
    };
    flush(&rt, &conn_manager)?;
    println!("{action} dynamic folder on group '{group_name}'.");
    Ok(())
}

fn cmd_dynamic_folder_remove(config_path: Option<&Path>, name: &str) -> Result<(), CliError> {
    let config_manager = create_config_manager(config_path)?;
    let rt = command_runtime()?;
    let _enter = rt.enter();
    let mut conn_manager = load_connection_manager(&config_manager)?;

    let group = find_group_with_dynamic_folder(&conn_manager, name)?;
    let group_id = group.id;
    let group_name = group.name.clone();

    // Remove dynamic connections across the folder's subtree, then the
    // sub-folders a refresh created and that are now empty. A folder the user
    // made by hand is kept.
    let subtree = dynamic_folder::descendant_group_ids(group_id, &conn_manager.list_groups_owned());
    let dynamic_conns: Vec<uuid::Uuid> = conn_manager
        .list_connections()
        .into_iter()
        .filter(|c| c.is_dynamic && c.group_id.is_some_and(|g| subtree.contains(&g)))
        .map(|c| c.id)
        .collect();

    for conn_id in dynamic_conns {
        let _ = conn_manager.delete_connection(conn_id);
    }
    let empty_subgroups = dynamic_folder::empty_dynamic_subgroup_ids(
        group_id,
        &conn_manager.list_groups_owned(),
        &conn_manager.list_connections_owned(),
    );
    for subgroup_id in empty_subgroups {
        let _ = conn_manager.delete_group(subgroup_id);
    }

    // Clear dynamic folder config
    let mut updated = group;
    updated.dynamic_folder = None;
    conn_manager
        .update_group(group_id, updated)
        .map_err(|e| CliError::DynamicFolder(format!("Failed to update group: {e}")))?;

    flush(&rt, &conn_manager)?;
    println!("Removed dynamic folder from group '{group_name}'.");
    Ok(())
}

/// Finds a group by name or UUID (does not require dynamic folder).
fn find_group_by_name(
    conn_manager: &ConnectionManager,
    name: &str,
) -> Result<rustconn_core::ConnectionGroup, CliError> {
    // Try UUID first
    if let Ok(id) = uuid::Uuid::parse_str(name)
        && let Some(group) = conn_manager.get_group(id)
    {
        return Ok(group.clone());
    }

    // Search by name (case-insensitive)
    let name_lower = name.to_lowercase();
    let matches: Vec<_> = conn_manager
        .list_groups()
        .into_iter()
        .filter(|g| g.name.to_lowercase() == name_lower)
        .collect();

    match matches.len() {
        0 => Err(CliError::DynamicFolder(format!(
            "No group found matching '{name}'"
        ))),
        1 => Ok(matches[0].clone()),
        _ => Err(CliError::DynamicFolder(format!(
            "Multiple groups match '{name}'. Use the group UUID instead."
        ))),
    }
}

fn folder_password_settings(
    all: &rustconn_core::config::SecretSettings,
    probe: &rustconn_core::models::Connection,
    groups: &[rustconn_core::models::ConnectionGroup],
) -> Result<rustconn_core::config::SecretSettings, CliError> {
    let (profile, local) = rustconn_core::secret::password_route(probe, groups);
    let mut selected =
        super::backend_profile::profile_secrets(all, profile, &probe.name)?.into_owned();
    selected.kdbx_path = all
        .database_for(profile, local.as_deref())
        .map(Path::to_owned);
    Ok(selected)
}

/// The credentials a Proxmox folder's refresh logs in with: the key, agent and
/// jump host the folder's connections inherit, and the folder's saved password.
fn proxmox_login(
    config_manager: &ConfigManager,
    conn_manager: &ConnectionManager,
    source: &rustconn_core::models::ProxmoxSource,
    group_id: uuid::Uuid,
) -> rustconn_core::proxmox::SshLogin {
    use secrecy::ExposeSecret;

    let settings = config_manager.load_settings();
    let groups = conn_manager.list_groups_owned();
    let connections = conn_manager.list_connections_owned();
    let probe = rustconn_core::proxmox::folder_probe(source, group_id);
    let Ok(settings) = settings else {
        eprintln!("  Warning: could not read settings; continuing without the saved password");
        return rustconn_core::proxmox::folder_login(
            &probe,
            &groups,
            &connections,
            &rustconn_core::config::NetworkSettings::default(),
        );
    };
    let mut login =
        rustconn_core::proxmox::folder_login(&probe, &groups, &connections, &settings.network);
    let secrets = match folder_password_settings(&settings.secrets, &probe, &groups) {
        Ok(secrets) => secrets,
        Err(error) => {
            eprintln!("  Warning: continuing without the saved password: {error}");
            return login;
        }
    };
    let manager = std::sync::Arc::new(rustconn_core::secret::SecretManager::build_from_settings(
        &secrets,
    ));
    let resolver = rustconn_core::secret::CredentialResolver::new(manager, secrets);
    let boundary = rustconn_core::secret::inheritance_boundary(&probe, &groups, &settings.secrets);
    let lookup = async {
        tokio::time::timeout(
            std::time::Duration::from_secs(30),
            resolver.resolve_in_store(&probe, &groups, boundary),
        )
        .await
    };
    match tokio::runtime::Handle::current().block_on(lookup) {
        Ok(Ok(credentials)) => {
            login.password = credentials
                .and_then(|c| c.password)
                .filter(|p| !p.expose_secret().is_empty());
        }
        Ok(Err(error)) => eprintln!("  Warning: could not read the folder's password: {error}"),
        Err(_) => eprintln!("  Warning: could not read the folder's password: timed out"),
    }
    login
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustconn_core::models::{ConnectionGroup, DynamicFolderConfig, ProxmoxSource};

    fn proxmox_folder() -> (ConnectionGroup, DynamicFolderConfig) {
        let mut df = DynamicFolderConfig::new(String::new());
        df.proxmox = Some(ProxmoxSource {
            host: "pve.lan".to_string(),
            port: 2222,
            username: Some("admin".to_string()),
            ssh_through_host: true,
            serial_fallback: false,
        });
        (ConnectionGroup::new("PVE".to_string()), df)
    }

    #[test]
    fn folder_password_uses_its_profile_or_skips_an_unsupported_vault() {
        use rustconn_core::config::{SecretBackendProfile, SecretBackendType, SecretSettings};
        let (mut group, folder) = proxmox_folder();
        let mut settings = SecretSettings::default();
        let mut profile = SecretBackendProfile::new(
            "Work".into(),
            SecretBackendType::KdbxFile,
            Path::new("/data"),
        );
        profile.settings.kdbx_path = Some("work.kdbx".into());
        group.secret_backend = Some(profile.id);
        group.kdbx_path_override = Some("other.kdbx".into());
        settings.backend_profiles.push(profile);
        let probe =
            rustconn_core::proxmox::folder_probe(folder.proxmox.as_ref().unwrap(), group.id);
        let groups = [group];
        let used = folder_password_settings(&settings, &probe, &groups).unwrap();
        assert_eq!(used.kdbx_path.as_deref(), Some(Path::new("work.kdbx")));
        settings.backend_profiles[0].settings.preferred_backend = SecretBackendType::Bitwarden;
        assert!(folder_password_settings(&settings, &probe, &groups).is_err());
    }

    #[test]
    fn csv_script_column_names_the_proxmox_host() {
        let (_, mut df) = proxmox_folder();
        assert_eq!(script_column(&df), "proxmox:pve.lan:2222");
        df.proxmox = None;
        df.script = "echo hi".to_string();
        assert_eq!(script_column(&df), "echo hi");
    }

    #[test]
    fn list_json_leaves_the_proxmox_login_out() {
        let (g, df) = proxmox_folder();
        let v = dynamic_folder_json(&g, &df);
        assert!(!v.to_string().contains("admin"));
        let pve = &v["proxmox"];
        assert_eq!(pve["host"], "pve.lan");
        assert_eq!(pve["port"], 2222);
        assert_eq!(pve["ssh_through_host"], true);
        assert_eq!(pve["serial_fallback"], false);
        assert!(pve.get("username").is_none());
    }
}
