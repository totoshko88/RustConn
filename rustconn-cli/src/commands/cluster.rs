//! Cluster management commands.

use std::path::Path;

use rustconn_core::cluster::Cluster;
use rustconn_core::models::Connection;

use crate::cli::{ClusterCommands, OutputFormat};
use crate::error::CliError;
use crate::format::escape_csv_field;
use crate::util::{create_config_manager, find_connection};

/// Cluster command handler
///
/// # Errors
///
/// Returns:
/// - [`CliError::Config`] when configuration cannot be read or written
/// - [`CliError::ConnectionNotFound`] when a referenced connection does not exist
/// - [`CliError::Cluster`] when a cluster operation fails (duplicate name, missing cluster)
pub(super) fn cmd_cluster(
    config_path: Option<&Path>,
    subcmd: ClusterCommands,
) -> Result<(), CliError> {
    match subcmd {
        ClusterCommands::List { format } => {
            cmd_cluster_list(config_path, OutputFormat::effective(format))
        }
        ClusterCommands::Show { name } => cmd_cluster_show(config_path, &name),
        ClusterCommands::Create {
            name,
            connections,
            broadcast,
        } => cmd_cluster_create(config_path, &name, connections.as_deref(), broadcast),
        ClusterCommands::Edit {
            name,
            new_name,
            broadcast,
        } => cmd_cluster_edit(config_path, &name, new_name.as_deref(), broadcast),
        ClusterCommands::Delete { name } => cmd_cluster_delete(config_path, &name),
        ClusterCommands::AddConnection {
            cluster,
            connection,
        } => cmd_cluster_add_connection(config_path, &cluster, &connection),
        ClusterCommands::RemoveConnection {
            cluster,
            connection,
        } => cmd_cluster_remove_connection(config_path, &cluster, &connection),
    }
}

fn cmd_cluster_list(config_path: Option<&Path>, format: OutputFormat) -> Result<(), CliError> {
    let config_manager = create_config_manager(config_path)?;

    let clusters = config_manager
        .load_clusters()
        .map_err(|e| CliError::Cluster(format!("Failed to load clusters: {e}")))?;

    // The count is the resolved membership — explicit members plus whatever the
    // auto-membership pattern matches — so a pattern-only cluster does not read
    // as "0 connections" while it opens a dozen. JSON stays the raw cluster
    // records (connection_ids + auto_membership) for scripts.
    let connections = config_manager
        .load_connections()
        .map_err(|e| CliError::Config(format!("Failed to load connections: {e}")))?;

    match format {
        OutputFormat::Table => print_cluster_table(&clusters, &connections),
        OutputFormat::Json => print_cluster_json(&clusters)?,
        OutputFormat::Csv => print_cluster_csv(&clusters, &connections),
    }

    Ok(())
}

fn print_cluster_table(clusters: &[Cluster], connections: &[Connection]) {
    if clusters.is_empty() {
        println!("No clusters found.");
        return;
    }

    let name_width = clusters
        .iter()
        .map(|c| c.name.len())
        .max()
        .unwrap_or(4)
        .max(4);

    println!("{:<name_width$}  CONNECTIONS", "NAME");
    println!("{:-<name_width$}  {:-<11}", "", "");

    for cluster in clusters {
        println!(
            "{:<name_width$}  {:<11}",
            cluster.name,
            cluster.resolve_members(connections).len()
        );
    }
}

fn print_cluster_json(clusters: &[Cluster]) -> Result<(), CliError> {
    let json = serde_json::to_string_pretty(clusters)
        .map_err(|e| CliError::Cluster(format!("Failed to serialize: {e}")))?;
    println!("{json}");
    Ok(())
}

fn print_cluster_csv(clusters: &[Cluster], connections: &[Connection]) {
    println!("name,connection_count");
    for cluster in clusters {
        let name = escape_csv_field(&cluster.name);
        println!("{name},{}", cluster.resolve_members(connections).len());
    }
}

fn cmd_cluster_show(config_path: Option<&Path>, name: &str) -> Result<(), CliError> {
    let config_manager = create_config_manager(config_path)?;

    let clusters = config_manager
        .load_clusters()
        .map_err(|e| CliError::Cluster(format!("Failed to load clusters: {e}")))?;

    let connections = config_manager
        .load_connections()
        .map_err(|e| CliError::Config(format!("Failed to load connections: {e}")))?;

    let cluster = find_cluster(&clusters, name)?;

    println!("Cluster Details:");
    println!("  ID:        {}", cluster.id);
    println!("  Name:      {}", cluster.name);

    if let Some(pattern) = cluster.auto_membership.as_deref() {
        println!("  Auto-membership: {pattern}");
    }

    // Resolved membership: explicit members first, then the pattern's matches,
    // which are marked so the two kinds of member stay distinguishable.
    let members = cluster.resolve_members(&connections);
    println!("\nConnections ({}):", members.len());
    for conn_id in &members {
        let auto = if cluster.contains_connection(*conn_id) {
            ""
        } else {
            " (auto)"
        };
        if let Some(conn) = connections.iter().find(|c| c.id == *conn_id) {
            println!(
                "  - {} ({} {}){auto}",
                conn.name,
                conn.protocol,
                crate::util::display_endpoint(conn)
            );
        } else {
            println!("  - {conn_id} (not found){auto}");
        }
    }

    Ok(())
}

fn cmd_cluster_create(
    config_path: Option<&Path>,
    name: &str,
    connections: Option<&str>,
    broadcast: bool,
) -> Result<(), CliError> {
    let config_manager = create_config_manager(config_path)?;

    let mut clusters = config_manager
        .load_clusters()
        .map_err(|e| CliError::Cluster(format!("Failed to load clusters: {e}")))?;
    let base = rustconn_core::config::merge::shared_base(clusters.clone());

    let all_connections = config_manager
        .load_connections()
        .map_err(|e| CliError::Config(format!("Failed to load connections: {e}")))?;

    if broadcast {
        eprintln!(
            "Warning: --broadcast is no-op since 0.14.8. Cluster broadcast was \
             replaced by the split-view Broadcast toggle in the GUI header bar."
        );
    }

    let mut cluster = Cluster::new(name.to_string());
    // broadcast_enabled is intentionally not set — see warning above.

    if let Some(conn_list) = connections {
        for conn_name in conn_list.split(',').map(str::trim) {
            let conn = find_connection(&all_connections, conn_name)?;
            cluster.add_connection(conn.id);
        }
    }

    let id = cluster.id;
    clusters.push(cluster);

    config_manager
        .save_clusters_merged(&base, || Some(clusters))
        .map_err(|e| CliError::Cluster(format!("Failed to save clusters: {e}")))?;

    println!("Created cluster '{name}' with ID {id}");

    Ok(())
}

fn cmd_cluster_edit(
    config_path: Option<&Path>,
    name: &str,
    new_name: Option<&str>,
    broadcast: Option<bool>,
) -> Result<(), CliError> {
    let config_manager = create_config_manager(config_path)?;

    let mut clusters = config_manager
        .load_clusters()
        .map_err(|e| CliError::Cluster(format!("Failed to load clusters: {e}")))?;
    let base = rustconn_core::config::merge::shared_base(clusters.clone());

    let cluster = clusters
        .iter_mut()
        .find(|c| c.name.eq_ignore_ascii_case(name) || c.id.to_string() == name)
        .ok_or_else(|| CliError::Cluster(format!("Cluster not found: {name}")))?;

    let id = cluster.id;

    if let Some(n) = new_name {
        cluster.name = n.to_string();
        cluster.touch();
    }
    if broadcast.is_some() {
        eprintln!(
            "Warning: --broadcast is no-op since 0.14.8. Cluster broadcast was \
             replaced by the split-view Broadcast toggle in the GUI header bar."
        );
    }

    config_manager
        .save_clusters_merged(&base, || Some(clusters))
        .map_err(|e| CliError::Cluster(format!("Failed to save clusters: {e}")))?;

    println!("Updated cluster '{name}' (ID: {id})");

    Ok(())
}

fn cmd_cluster_delete(config_path: Option<&Path>, name: &str) -> Result<(), CliError> {
    let config_manager = create_config_manager(config_path)?;

    let mut clusters = config_manager
        .load_clusters()
        .map_err(|e| CliError::Cluster(format!("Failed to load clusters: {e}")))?;
    let base = rustconn_core::config::merge::shared_base(clusters.clone());

    let cluster = find_cluster(&clusters, name)?;
    let id = cluster.id;
    let cluster_name = cluster.name.clone();

    clusters.retain(|c| c.id != id);

    config_manager
        .save_clusters_merged(&base, || Some(clusters))
        .map_err(|e| CliError::Cluster(format!("Failed to save clusters: {e}")))?;

    println!("Deleted cluster '{cluster_name}' (ID: {id})");

    Ok(())
}

fn cmd_cluster_add_connection(
    config_path: Option<&Path>,
    cluster_name: &str,
    connection_name: &str,
) -> Result<(), CliError> {
    let config_manager = create_config_manager(config_path)?;

    let mut clusters = config_manager
        .load_clusters()
        .map_err(|e| CliError::Cluster(format!("Failed to load clusters: {e}")))?;
    let base = rustconn_core::config::merge::shared_base(clusters.clone());

    let connections = config_manager
        .load_connections()
        .map_err(|e| CliError::Config(format!("Failed to load connections: {e}")))?;

    let connection = find_connection(&connections, connection_name)?;
    let conn_id = connection.id;
    let conn_name = connection.name.clone();

    let cluster = clusters
        .iter_mut()
        .find(|c| c.name.eq_ignore_ascii_case(cluster_name) || c.id.to_string() == cluster_name)
        .ok_or_else(|| CliError::Cluster(format!("Cluster not found: {cluster_name}")))?;

    if cluster.contains_connection(conn_id) {
        return Err(CliError::Cluster(format!(
            "Connection '{conn_name}' is already in cluster '{}'",
            cluster.name
        )));
    }

    let clust_name = cluster.name.clone();
    cluster.add_connection(conn_id);

    config_manager
        .save_clusters_merged(&base, || Some(clusters))
        .map_err(|e| CliError::Cluster(format!("Failed to save clusters: {e}")))?;

    println!("Added connection '{conn_name}' to cluster '{clust_name}'");

    Ok(())
}

fn cmd_cluster_remove_connection(
    config_path: Option<&Path>,
    cluster_name: &str,
    connection_name: &str,
) -> Result<(), CliError> {
    let config_manager = create_config_manager(config_path)?;

    let mut clusters = config_manager
        .load_clusters()
        .map_err(|e| CliError::Cluster(format!("Failed to load clusters: {e}")))?;
    let base = rustconn_core::config::merge::shared_base(clusters.clone());

    let connections = config_manager
        .load_connections()
        .map_err(|e| CliError::Config(format!("Failed to load connections: {e}")))?;

    let connection = find_connection(&connections, connection_name)?;
    let conn_id = connection.id;
    let conn_name = connection.name.clone();

    let cluster = clusters
        .iter_mut()
        .find(|c| c.name.eq_ignore_ascii_case(cluster_name) || c.id.to_string() == cluster_name)
        .ok_or_else(|| CliError::Cluster(format!("Cluster not found: {cluster_name}")))?;

    if !cluster.contains_connection(conn_id) {
        return Err(CliError::Cluster(format!(
            "Connection '{conn_name}' is not in cluster '{}'",
            cluster.name
        )));
    }

    let clust_name = cluster.name.clone();
    cluster.remove_connection(conn_id);

    config_manager
        .save_clusters_merged(&base, || Some(clusters))
        .map_err(|e| CliError::Cluster(format!("Failed to save clusters: {e}")))?;

    println!(
        "Removed connection '{conn_name}' from cluster \
         '{clust_name}'"
    );

    Ok(())
}

/// Find a cluster by name or ID
fn find_cluster<'a>(clusters: &'a [Cluster], name_or_id: &str) -> Result<&'a Cluster, CliError> {
    if let Ok(uuid) = uuid::Uuid::parse_str(name_or_id)
        && let Some(cluster) = clusters.iter().find(|c| c.id == uuid)
    {
        return Ok(cluster);
    }

    let matches: Vec<_> = clusters
        .iter()
        .filter(|c| c.name.eq_ignore_ascii_case(name_or_id))
        .collect();

    match matches.len() {
        0 => Err(CliError::Cluster(format!(
            "Cluster not found: {name_or_id}"
        ))),
        1 => Ok(matches[0]),
        _ => Err(CliError::Cluster(format!(
            "Ambiguous cluster name: {name_or_id}"
        ))),
    }
}
