//! Export and import connection commands.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use rustconn_core::config::BackupStatus;
use rustconn_core::import::{
    ImportPreview, ImportResult, MergeStrategy, NotUpdated, PreviewConnection, PreviewKind,
};
use rustconn_core::models::{Connection, ConnectionGroup};
use uuid::Uuid;

use crate::cli::{ExportFormatArg, ImportFormatArg};
use crate::error::CliError;
use crate::util::{connections_to_edit, create_config_manager, groups_to_edit};

/// Which connections `export` writes: all of them, or those in a group (with
/// its subgroups) and/or with a tag. Both given means both must hold.
pub(super) struct ExportSelection<'a> {
    pub group: Option<&'a str>,
    pub tag: Option<&'a str>,
}

impl ExportSelection<'_> {
    /// The selected connections, in their stored order.
    ///
    /// # Errors
    ///
    /// Returns [`CliError::Group`] for an unknown or ambiguous group.
    fn apply(
        &self,
        connections: Vec<Connection>,
        groups: &[ConnectionGroup],
    ) -> Result<Vec<Connection>, CliError> {
        let group_ids = self
            .group
            .map(|reference| {
                let root = super::group::find_group(groups, reference)?;
                Ok::<_, CliError>(rustconn_core::models::collect_descendant_group_ids(
                    root.id, groups,
                ))
            })
            .transpose()?;
        let tag = self.tag.map(str::to_lowercase);
        Ok(connections
            .into_iter()
            .filter(|c| {
                group_ids
                    .as_ref()
                    .is_none_or(|ids| c.group_id.is_some_and(|id| ids.contains(&id)))
            })
            .filter(|c| {
                tag.as_ref()
                    .is_none_or(|tag| c.tags.iter().any(|t| t.to_lowercase() == *tag))
            })
            .collect())
    }
}

/// Whether an exporter warning is the per-connection note of a connection the
/// format cannot hold. Every exporter words it "Skipped …"; the CLI folds
/// them into one count and keeps the rest (write failures) as warnings.
// ponytail: matches the exporters' wording; a typed skip list on
// `ExportResult` would replace it if the GUI ever needs the split too.
fn is_skip_note(warning: &str) -> bool {
    warning.starts_with("Skipped ")
}

/// Export connections command handler
///
/// # Errors
///
/// Returns:
/// - [`CliError::Config`] when connections, groups, or settings cannot be loaded
/// - [`CliError::Group`] when `--group` names no group, or more than one
/// - [`CliError::Export`] when `--group`/`--tag` select no connection, the
///   requested format does not support the
///   selected options (`--csv-delimiter` / `--csv-fields` outside CSV) or the
///   underlying exporter fails to write the output file
pub(super) fn cmd_export(
    config_path: Option<&Path>,
    format: ExportFormatArg,
    output: &Path,
    csv_delimiter: Option<&str>,
    csv_fields: Option<&str>,
    selection: &ExportSelection<'_>,
) -> Result<(), CliError> {
    let config_manager = create_config_manager(config_path)?;

    let connections = config_manager
        .load_connections()
        .map_err(|e| CliError::Config(format!("Failed to load connections: {e}")))?;

    let groups = config_manager
        .load_groups()
        .map_err(|e| CliError::Config(format!("Failed to load groups: {e}")))?;

    // Native export preserves all five data types (templates, clusters,
    // variables, snippets) the way the GUI export does; a CLI `--format native`
    // used to pass empty vecs for them and silently drop them from the archive.
    let templates = config_manager
        .load_templates()
        .map_err(|e| CliError::Config(format!("Failed to load templates: {e}")))?;

    let clusters = config_manager
        .load_clusters()
        .map_err(|e| CliError::Config(format!("Failed to load clusters: {e}")))?;

    let variables = config_manager
        .load_variables()
        .map_err(|e| CliError::Config(format!("Failed to load variables: {e}")))?;

    let snippets = config_manager
        .load_snippets()
        .map_err(|e| CliError::Config(format!("Failed to load snippets: {e}")))?;

    let smart_folders = config_manager
        .load_settings()
        .map(|s| s.smart_folders)
        .unwrap_or_default();

    if (csv_delimiter.is_some() || csv_fields.is_some()) && !matches!(format, ExportFormatArg::Csv)
    {
        return Err(CliError::Export(
            "--csv-delimiter and --csv-fields are only valid with --format csv".to_string(),
        ));
    }

    let export_format = match format {
        ExportFormatArg::Ansible => rustconn_core::export::ExportFormat::Ansible,
        ExportFormatArg::SshConfig => rustconn_core::export::ExportFormat::SshConfig,
        ExportFormatArg::Remmina => rustconn_core::export::ExportFormat::Remmina,
        ExportFormatArg::Asbru => rustconn_core::export::ExportFormat::Asbru,
        ExportFormatArg::Native => rustconn_core::export::ExportFormat::Native,
        ExportFormatArg::RoyalTs => rustconn_core::export::ExportFormat::RoyalTs,
        ExportFormatArg::MobaXterm => rustconn_core::export::ExportFormat::MobaXterm,
        ExportFormatArg::Csv => rustconn_core::export::ExportFormat::Csv,
        ExportFormatArg::SecureCrt => rustconn_core::export::ExportFormat::SecureCrt,
        ExportFormatArg::RdpFile => rustconn_core::export::ExportFormat::RdpFile,
    };

    let mut options =
        rustconn_core::export::ExportOptions::new(export_format, output.to_path_buf());

    if let Some(delimiter) = csv_delimiter {
        let delim_char = match delimiter {
            "semicolon" => ';',
            "tab" => '\t',
            _ => ',',
        };
        options.csv_delimiter = Some(delim_char);
    }

    if let Some(fields) = csv_fields {
        options.csv_fields = Some(fields.split(',').map(|s| s.trim().to_string()).collect());
    }

    let connections = selection.apply(connections, &groups)?;
    // A mistyped tag must not overwrite the output with an empty export.
    if connections.is_empty() && (selection.group.is_some() || selection.tag.is_some()) {
        return Err(CliError::Export(
            "No connections match --group/--tag; nothing exported".to_string(),
        ));
    }

    let result = export_connections(
        &connections,
        &groups,
        &smart_folders,
        &templates,
        &clusters,
        &variables,
        &snippets,
        &options,
    )?;

    println!(
        "Export complete: {} connections exported, {} skipped",
        result.exported_count, result.skipped_count
    );

    if result.skipped_count > 0 {
        tracing::warn!(
            "Skipped {} connection(s) not supported by {}",
            result.skipped_count,
            options.format
        );
    }
    for warning in &result.warnings {
        if is_skip_note(warning) {
            tracing::info!("Export: {warning}");
        } else {
            tracing::warn!("Export: {warning}");
        }
    }

    if !result.output_files.is_empty() {
        println!("\nOutput files:");
        for file in &result.output_files {
            println!("  - {}", file.display());
        }
    }

    Ok(())
}

/// Exports connections using the appropriate exporter based on format
#[expect(
    clippy::too_many_arguments,
    reason = "native export carries five independent data collections (connections, groups, templates, clusters, variables, snippets) plus smart folders and options; bundling them only restates the list"
)]
fn export_connections(
    connections: &[Connection],
    groups: &[ConnectionGroup],
    smart_folders: &[rustconn_core::models::SmartFolder],
    templates: &[rustconn_core::models::ConnectionTemplate],
    clusters: &[rustconn_core::cluster::Cluster],
    variables: &[rustconn_core::variables::Variable],
    snippets: &[rustconn_core::models::Snippet],
    options: &rustconn_core::export::ExportOptions,
) -> Result<rustconn_core::export::ExportResult, CliError> {
    use rustconn_core::export::{
        AnsibleExporter, AsbruExporter, CsvExporter, ExportFormat, ExportTarget, MobaXtermExporter,
        NativeExport, RdpFileExporter, RemminaExporter, RoyalTsExporter, SecureCrtExporter,
        SshConfigExporter,
    };

    let result = match options.format {
        ExportFormat::Ansible => {
            let exporter = AnsibleExporter::new();
            exporter
                .export(connections, groups, options)
                .map_err(|e| CliError::Export(e.to_string()))?
        }
        ExportFormat::SshConfig => {
            let exporter = SshConfigExporter::new();
            exporter
                .export(connections, groups, options)
                .map_err(|e| CliError::Export(e.to_string()))?
        }
        ExportFormat::Remmina => {
            let exporter = RemminaExporter::new();
            exporter
                .export(connections, groups, options)
                .map_err(|e| CliError::Export(e.to_string()))?
        }
        ExportFormat::Asbru => {
            let exporter = AsbruExporter::new();
            exporter
                .export(connections, groups, options)
                .map_err(|e| CliError::Export(e.to_string()))?
        }
        ExportFormat::Native => {
            let mut native_export = NativeExport::with_data(
                connections.to_vec(),
                groups.to_vec(),
                templates.to_vec(),
                clusters.to_vec(),
                variables.to_vec(),
                snippets.to_vec(),
            );
            native_export.smart_folders = smart_folders.to_vec();

            native_export
                .to_file(&options.output_path)
                .map_err(|e| CliError::Export(e.to_string()))?;
            rustconn_core::export::ExportResult {
                exported_count: connections.len(),
                skipped_count: 0,
                warnings: Vec::new(),
                output_files: vec![options.output_path.clone()],
            }
        }
        ExportFormat::RoyalTs => {
            let exporter = RoyalTsExporter::new();
            exporter
                .export(connections, groups, options)
                .map_err(|e| CliError::Export(e.to_string()))?
        }
        ExportFormat::MobaXterm => {
            let exporter = MobaXtermExporter::new();
            exporter
                .export(connections, groups, options)
                .map_err(|e| CliError::Export(e.to_string()))?
        }
        ExportFormat::Csv => {
            let exporter = CsvExporter::new();
            exporter
                .export(connections, groups, options)
                .map_err(|e| CliError::Export(e.to_string()))?
        }
        ExportFormat::SecureCrt => {
            let exporter = SecureCrtExporter::new();
            exporter
                .export(connections, groups, options)
                .map_err(|e| CliError::Export(e.to_string()))?
        }
        ExportFormat::RdpFile => {
            let exporter = RdpFileExporter::new();
            exporter
                .export(connections, groups, options)
                .map_err(|e| CliError::Export(e.to_string()))?
        }
    };

    Ok(result)
}

/// Import connections command handler
///
/// # Errors
///
/// Returns:
/// - [`CliError::Import`] when no file is provided (and `--auto` is off), the
///   file does not exist, the format cannot be parsed, or no source files are
///   found in `--auto` mode
/// - [`CliError::Config`] when imported connections cannot be saved
#[expect(
    clippy::too_many_lines,
    reason = "import dispatches across every supported source format with format-specific \
              parsing; per-format helpers would duplicate connection persistence"
)]
pub(super) fn cmd_import(
    config_path: Option<&Path>,
    format: ImportFormatArg,
    file: Option<&Path>,
    auto: bool,
    update: bool,
    dry_run: bool,
) -> Result<(), CliError> {
    if auto {
        return cmd_import_auto(config_path, update, dry_run);
    }

    let file = file.ok_or_else(|| {
        CliError::Import("Either provide a file path or use --auto for auto-detection.".to_string())
    })?;

    if !file.exists() {
        return Err(CliError::Import(format!(
            "File not found: {}",
            file.display()
        )));
    }

    let config_manager = create_config_manager(config_path)?;

    let (mut existing_connections, loaded_connections) = connections_to_edit(&config_manager)?;
    let (mut existing_groups, loaded_groups) = groups_to_edit(&config_manager)?;

    let mut import_result = import_connections(format, file)?;

    println!("Import Summary:");
    println!(
        "  Connections imported: {}",
        import_result.connections.len()
    );
    println!("  Groups imported: {}", import_result.groups.len());
    println!("  Snippets imported: {}", import_result.snippets.len());
    println!("  Entries skipped: {}", import_result.skipped.len());
    println!("  Errors: {}", import_result.errors.len());

    if !import_result.skipped.is_empty() {
        for skipped in &import_result.skipped {
            if let Some(ref location) = skipped.location {
                tracing::warn!(
                    "Import skipped: {} ({}): {}",
                    skipped.identifier,
                    location,
                    skipped.reason
                );
            } else {
                tracing::warn!("Import skipped: {}: {}", skipped.identifier, skipped.reason);
            }
        }
    }

    // Warnings are logged by `with_validation_warnings`; print them for the user.
    for warning in &import_result.warnings {
        println!("  Warning: {warning}");
    }

    if !import_result.errors.is_empty() {
        for error in &import_result.errors {
            tracing::error!("Import error: {error}");
        }
    }

    let matches = matches_to_update(&import_result, &existing_connections, update);
    if dry_run {
        println!("\n[dry-run] No changes saved.");
        if !import_result.connections.is_empty() {
            println!("\nConnections that would be imported:");
            print_would_import(
                &import_result.connections,
                &existing_connections,
                &matches,
                "  ",
            );
        }
    }

    // A dry run merges too, so that it names the saved groups, and with them
    // the jump hosts, that the sessions would join. The lists are this
    // command's copies, and a dry run returns before anything is saved.
    let initial_count = existing_connections.len();
    let initial_group_count = existing_groups.len();
    let saved_groups: HashSet<Uuid> = existing_groups.iter().map(|g| g.id).collect();

    let ids = separate_from_saved(&mut import_result, &existing_connections, &matches);
    if update {
        println!("\nSaved connections:");
    }
    let added = &import_result.connections;
    let updated = update_saved(&mut existing_connections, &matches, added, &ids, "  ");
    let mut connections = import_result.connections;
    let mut credentials = import_result.credentials;
    merge_imported_groups(&mut existing_groups, import_result.groups, &mut connections);

    for conn in connections {
        let is_duplicate = existing_connections
            .iter()
            .any(|c| c.name == conn.name && c.host == conn.host);

        if !is_duplicate {
            existing_connections.push(conn);
        }
    }
    let with_passwords = count_with_password(&existing_connections[initial_count..], &credentials);

    let new_connections = existing_connections.len() - initial_count;
    let new_groups = existing_groups.len() - initial_group_count;
    let received = saved_groups_receiving(
        &existing_connections[initial_count..],
        &existing_groups,
        &saved_groups,
    );

    if dry_run {
        println!();
        print_saved_groups_receiving(&received, &existing_groups);
        if with_passwords > 0 {
            println!("  Saved passwords that would go to the secret backend: {with_passwords}");
        }
        return Ok(());
    }

    ask_until_stored(&mut existing_connections[initial_count..], &credentials);

    // Before anything is written, snippets included.
    back_up_before_update(&config_manager, updated)?;

    // Merge snippets (native format only)
    let mut new_snippets = 0;
    if !import_result.snippets.is_empty() {
        let mut existing_snippets = config_manager
            .load_snippets()
            .map_err(|e| CliError::Config(format!("Failed to load existing snippets: {e}")))?;
        let initial_snippet_count = existing_snippets.len();
        let snippets_base = rustconn_core::config::merge::shared_base(existing_snippets.clone());

        for snippet in import_result.snippets {
            // By id too: the old copy of a renamed snippet would replace it.
            let is_duplicate = existing_snippets
                .iter()
                .any(|s| s.id == snippet.id || s.name == snippet.name);
            if !is_duplicate {
                existing_snippets.push(snippet);
            }
        }

        new_snippets = existing_snippets.len() - initial_snippet_count;
        config_manager
            .save_snippets_merged(&snippets_base, || Some(existing_snippets))
            .map_err(|e| CliError::Config(format!("Failed to save snippets: {e}")))
            .map(|_| ())?;
    }

    let loaded_connections =
        loaded_connections.save_and_keep(&config_manager, &existing_connections)?;
    loaded_groups.save(&config_manager, &existing_groups)?;
    let stored = store_imported_passwords(
        &config_manager,
        &mut existing_connections,
        initial_count,
        &existing_groups,
        &mut credentials,
    )?;
    if stored > 0 {
        loaded_connections.save(&config_manager, &existing_connections)?;
    }

    println!("\nMerge results:");
    println!("  New connections added: {new_connections}");
    if update {
        println!("  Saved connections updated: {updated}");
    }
    println!("  New groups added: {new_groups}");
    println!("  New snippets added: {new_snippets}");
    println!("  Total connections: {}", existing_connections.len());
    println!("  Total groups: {}", existing_groups.len());
    print_saved_groups_receiving(&received, &existing_groups);

    Ok(())
}

/// The imported connections that match one of `saved`, for `--update`; none without
/// it. The import preview decides, as in the GUI.
fn matches_to_update(
    result: &ImportResult,
    saved: &[Connection],
    update: bool,
) -> Vec<PreviewConnection> {
    if !update {
        return Vec::new();
    }
    let strategy = MergeStrategy::UpdateExisting;
    let mut matches =
        ImportPreview::from_result(result, saved, &[], strategy, "cli", "").connections;
    matches.retain(|entry| entry.is_duplicate);
    matches
}

/// Prints each connection of a dry run, and what the import would do with it.
fn print_would_import(
    connections: &[Connection],
    saved: &[Connection],
    matches: &[PreviewConnection],
    indent: &str,
) {
    for conn in connections {
        let status = if exact_match(matches, conn.id).is_some() {
            " (already saved, see below)"
        } else if saved
            .iter()
            .any(|c| c.name == conn.name && c.host == conn.host)
        {
            " (duplicate, skip)"
        } else {
            ""
        };
        println!("{indent}- {} ({}){status}", conn.name, address(conn));
    }
}

fn address(conn: &Connection) -> String {
    format!("{}://{}:{}", conn.protocol.as_str(), conn.host, conn.port)
}

/// The saved connection that the imported one with `id` is an exact duplicate of.
fn exact_match(matches: &[PreviewConnection], id: Uuid) -> Option<Uuid> {
    matches
        .iter()
        .find(|entry| entry.connection.id == id && entry.kind == PreviewKind::ExactDuplicate)
        .and_then(|entry| entry.existing_id)
}

/// Keeps a copy of `connections.toml` before an `--update` rewrites it, so a wrong
/// update can be undone by hand. A copy that already exists is the older state and
/// is kept as it is; the message says which of the two this run has.
fn back_up_before_update(
    config_manager: &rustconn_core::config::ConfigManager,
    updated: usize,
) -> Result<(), CliError> {
    if updated == 0 {
        return Ok(());
    }
    let (backup, status) = config_manager
        .backup_connections_file_status("pre-import-update")
        .map_err(|e| CliError::Config(format!("Failed to back up the connections: {e}")))?;
    match status {
        BackupStatus::Created => println!(
            "  Copy of the connections before the update: {}",
            backup.display()
        ),
        BackupStatus::KeptOlder => println!(
            "  Kept the older copy of the connections, from before an earlier update: {}",
            backup.display()
        ),
        BackupStatus::NothingToBackUp => {}
    }
    Ok(())
}

/// Updates the connections of `saved` that `matches` holds, prints each change and
/// each match left alone, and returns how many were updated.
///
/// `added` holds the connections the import adds, and `ids` where the others of the
/// import went, for the jump hosts.
fn update_saved(
    saved: &mut [Connection],
    matches: &[PreviewConnection],
    added: &[Connection],
    ids: &HashMap<Uuid, Uuid>,
    indent: &str,
) -> usize {
    let known: HashSet<Uuid> = saved.iter().chain(added).map(|c| c.id).collect();
    let jump_host = |id: Uuid| {
        ids.get(&id)
            .copied()
            .or_else(|| known.contains(&id).then_some(id))
    };
    // A jump host reads better by its name.
    let names: HashMap<String, String> = saved
        .iter()
        .chain(added)
        .map(|c| (format!("\"{}\"", c.id), format!("{:?}", c.name)))
        .collect();
    let shown = |value: &Option<String>| {
        let value = value.as_deref().unwrap_or("(not set)");
        names.get(value).map_or(value, String::as_str).to_owned()
    };
    let mut updated = HashSet::new();
    let mut unchanged = 0;
    for entry in matches {
        let Some(own) = saved.iter_mut().find(|c| Some(c.id) == entry.existing_id) else {
            continue;
        };
        if updated.contains(&own.id) {
            println!(
                "{indent}- {}: not updated again, the import holds it twice",
                own.name
            );
            continue;
        }
        // Nobody can confirm a potential duplicate here.
        match entry.update(own, false, jump_host) {
            Ok(update) => {
                println!("{indent}- {} ({}): update", own.name, address(own));
                for change in &update.changes {
                    if change.is_hidden() {
                        println!("{indent}    {}: changed, value hidden", change.field);
                        continue;
                    }
                    println!(
                        "{indent}    {}: {} → {}",
                        change.field,
                        shown(&change.before),
                        shown(&change.after),
                    );
                }
                *own = update.connection;
                updated.insert(own.id);
            }
            Err(NotUpdated::Unchanged) => unchanged += 1,
            Err(reason) => {
                // Such an import is not a saved connection's twin, so it is added as
                // a new one unless it is a duplicate by name and host.
                let reason = if reason == NotUpdated::NotConfirmed {
                    "only its name or its address is the same; the saved one is left as it is, and the import is handled as a separate connection".to_owned()
                } else {
                    reason.to_string()
                };
                println!(
                    "{indent}- {} ({}): not updated from '{}' ({}), {reason}",
                    own.name,
                    address(own),
                    entry.connection.name,
                    address(&entry.connection),
                );
            }
        }
    }
    if unchanged > 0 {
        println!("{indent}- {unchanged} already up to date");
    }
    updated.len()
}

/// Drops the imported connections that are already saved (same name and host, or an
/// exact one of `matches`), so that what jumped through one of them uses the saved
/// one, and gives the rest ids of their own: a native export carries the ids of its
/// originals, and two connections with one id end up as one.
///
/// Returns the id that now stands for each imported one that was dropped or renewed.
fn separate_from_saved(
    result: &mut ImportResult,
    saved: &[Connection],
    matches: &[PreviewConnection],
) -> HashMap<Uuid, Uuid> {
    let mut ids = result.skip_saved(|conn| {
        exact_match(matches, conn.id).or_else(|| {
            saved
                .iter()
                .find(|c| c.name == conn.name && c.host == conn.host)
                .map(|c| c.id)
        })
    });
    ids.extend(result.renew_used_ids(|id| saved.iter().any(|c| c.id == id)));
    ids
}

/// The saved groups that imported connections went to, each with how many,
/// in the order they first appear.
///
/// `saved` holds the ids of the groups there were before the import. A
/// connection counts for the first saved group up its chain of groups: its
/// own group, or the saved group that a group the import added sits in. That
/// group's settings, a jump host included, apply to the connection, since
/// [`merge_imported_groups`] changes no saved group.
// ponytail: a linear search of `received` per connection, fine for the few
// groups an import reaches; a map if that ever grows.
fn saved_groups_receiving(
    added: &[Connection],
    groups: &[ConnectionGroup],
    saved: &HashSet<Uuid>,
) -> Vec<(Uuid, usize)> {
    let parents: HashMap<Uuid, Option<Uuid>> = groups.iter().map(|g| (g.id, g.parent_id)).collect();
    let mut received: Vec<(Uuid, usize)> = Vec::new();
    for conn in added {
        // Up to the first saved group. A missing group or a parent loop ends
        // the walk.
        let mut seen = HashSet::new();
        let mut current = conn.group_id;
        let target = loop {
            match current {
                Some(id) if saved.contains(&id) => break Some(id),
                Some(id) if seen.insert(id) => current = parents.get(&id).copied().flatten(),
                _ => break None,
            }
        };
        let Some(target) = target else {
            continue;
        };
        match received.iter_mut().find(|(id, _)| *id == target) {
            Some((_, count)) => *count += 1,
            None => received.push((target, 1)),
        }
    }
    received
}

/// Prints the result of [`saved_groups_receiving`], each group by its path.
fn print_saved_groups_receiving(received: &[(Uuid, usize)], groups: &[ConnectionGroup]) {
    println!(
        "  Saved groups that received imported connections: {}",
        received.len()
    );
    for (id, count) in received {
        let noun = if *count == 1 {
            "connection"
        } else {
            "connections"
        };
        println!(
            "    - {}: {count} {noun}",
            rustconn_core::sync::compute_group_path(*id, groups)
        );
    }
    if !received.is_empty() {
        println!(
            "  A saved group's settings, its jump host included, apply to the connections it received."
        );
    }
}

/// The saved passwords an import read (Ásbrú-CM, Remote Desktop Manager), by
/// connection id, as [`rustconn_core::import::ImportResult::credentials`] holds
/// them.
type ImportedCredentials = HashMap<Uuid, rustconn_core::models::Credentials>;

/// How many of the `added` connections come with a saved password.
fn count_with_password(added: &[Connection], credentials: &ImportedCredentials) -> usize {
    added
        .iter()
        .filter(|c| {
            credentials
                .get(&c.id)
                .is_some_and(|cr| cr.password.is_some())
        })
        .count()
}

/// Points the `added` connections that came with a saved password at a
/// password prompt, until [`store_imported_passwords`] has stored it.
///
/// So the connections are saved before any password is written: a save that
/// fails leaves no password in the vault for a connection that does not exist,
/// and a store that fails, or a second save that does, leaves a connection that
/// asks, never one pointing at a vault entry that is not there.
fn ask_until_stored(added: &mut [Connection], credentials: &ImportedCredentials) {
    for conn in added {
        if credentials
            .get(&conn.id)
            .is_some_and(|cr| cr.password.is_some())
        {
            conn.password_source = rustconn_core::models::PasswordSource::Prompt;
        }
    }
}

/// Puts the saved passwords of the connections from `first_added` on in the
/// secret backend, as the GUI's import does, so that the connections can read
/// them from there (password source Vault), and returns how many it stored.
/// The backend is the one of each connection's backend profile, as for
/// `secret set`. A password that cannot be stored is reported and its
/// connection asks for one instead: an import must not leave a connection
/// pointing at a vault entry that does not exist.
///
/// Nor may it replace a password it did not bring. A connection whose vault
/// key already belongs to an earlier one in `connections`, saved or imported
/// (see [`rustconn_core::secret::vault_key_owner`]), gets no password stored
/// and asks for one, and a warning names both. The duplicate check is name and
/// host, so a re-imported `Prod/db` whose host changed is added, and its key on
/// the keyring is the saved `Prod/db`'s.
///
/// Runs with the merged `groups`, so the vault keys are those of the saved
/// connections.
///
/// # Errors
///
/// Returns [`CliError::Config`] when the settings cannot be loaded.
#[cfg(feature = "secret-management")]
fn store_imported_passwords(
    config_manager: &rustconn_core::config::ConfigManager,
    connections: &mut [Connection],
    first_added: usize,
    groups: &[ConnectionGroup],
    credentials: &mut ImportedCredentials,
) -> Result<usize, CliError> {
    use rustconn_core::models::PasswordSource;
    if count_with_password(&connections[first_added..], credentials) == 0 {
        return Ok(0);
    }
    let settings = config_manager
        .load_settings()
        .map_err(|e| CliError::Config(format!("Failed to load settings: {e}")))?;
    let mut stored = 0_usize;
    for i in first_added..connections.len() {
        let (earlier, rest) = connections.split_at_mut(i);
        let conn = &mut rest[0];
        let Some(creds) = credentials.remove(&conn.id) else {
            continue;
        };
        let Some(password) = creds.password else {
            continue;
        };
        let settings = match super::secret::settings_for_connection(&settings, conn, groups) {
            Ok(settings) => settings,
            Err(e) => {
                eprintln!(
                    "Warning: the saved password of '{}' was not stored: {e}. \
                     The connection asks for a password on connect.",
                    conn.name
                );
                conn.password_source = PasswordSource::Prompt;
                continue;
            }
        };
        let backend = settings.secrets.preferred_backend;
        if let Some(owner) = rustconn_core::secret::vault_key_owner(conn, earlier, groups, backend)
        {
            eprintln!(
                "Warning: the saved password of '{}' ({}) was not stored: its vault key \
                 belongs to '{}' ({}), whose password it would replace. The connection \
                 asks for a password on connect.",
                conn.name, conn.host, owner.name, owner.host
            );
            conn.password_source = PasswordSource::Prompt;
            continue;
        }
        let username = creds
            .username
            .or_else(|| conn.username.clone())
            .unwrap_or_default();
        let (keys, keepass) = super::secret::vault_keys_and_keepass_key(conn, groups, backend);
        match super::secret::store_connection_credentials_in_backend(
            &settings, backend, &keys, &keepass, conn, &username, password,
        ) {
            Ok(_) => {
                conn.password_source = PasswordSource::Vault;
                stored += 1;
            }
            Err(e) => {
                eprintln!(
                    "Warning: the saved password of '{}' was not stored: {e}. \
                     The connection asks for a password on connect.",
                    conn.name
                );
                conn.password_source = PasswordSource::Prompt;
            }
        }
    }
    println!("  Saved passwords stored in the secret backend: {stored}");
    Ok(stored)
}

/// Builds without `secret-management` have no backend to store into: the
/// connections that came with a saved password ask for one instead, and a
/// warning says how many.
#[cfg(not(feature = "secret-management"))]
fn store_imported_passwords(
    _config_manager: &rustconn_core::config::ConfigManager,
    connections: &mut [Connection],
    first_added: usize,
    _groups: &[ConnectionGroup],
    credentials: &mut ImportedCredentials,
) -> Result<usize, CliError> {
    let mut left_out = 0_usize;
    for conn in &mut connections[first_added..] {
        if credentials
            .remove(&conn.id)
            .is_some_and(|cr| cr.password.is_some())
        {
            conn.password_source = rustconn_core::models::PasswordSource::Prompt;
            left_out += 1;
        }
    }
    if left_out > 0 {
        eprintln!(
            "Warning: {left_out} saved password(s) were not imported: this build of rustconn-cli \
             has no secret backend support (the 'secret-management' feature). Those connections \
             ask for a password on connect."
        );
    }
    Ok(0)
}

/// Adds the imported groups to the saved ones and points the imported
/// connections at the group each of theirs became. Shared by `import` and
/// `import --auto`.
///
/// An imported group is a saved group when it has the same id, the identity
/// RustConn gave it, which only a native export carries. Otherwise it is the
/// saved group with the same name under the same parent, that parent being
/// the group the imported parent became: two top-level groups match by name,
/// two subgroups only inside the same group. Anything else is added. So a
/// file imported twice adds no group the second time, and folders that share
/// only a name stay apart. SecureCRT names a group after its folder alone, so
/// `SiteA/Routers` and `SiteB/Routers` are two groups called `Routers`;
/// matching on the name alone kept the first, dropped the second and left its
/// sessions and subfolders pointing at a group that was never saved.
///
/// Saved groups are not changed. An imported group whose parent is not in the
/// import keeps that parent, and one caught in a parent loop is added as a
/// top-level group.
// ponytail: linear scans of `saved` per imported group, fine for a few
// thousand groups; index `saved` by id and by (parent, name) if imports grow.
fn merge_imported_groups(
    saved: &mut Vec<ConnectionGroup>,
    imported: Vec<ConnectionGroup>,
    connections: &mut [Connection],
) {
    let imported_ids: HashSet<Uuid> = imported.iter().map(|g| g.id).collect();
    // Imported group id -> id of the saved group it became.
    let mut placed: HashMap<Uuid, Uuid> = HashMap::with_capacity(imported.len());
    let mut pending = imported;
    while !pending.is_empty() {
        let before = pending.len();
        let mut waiting = Vec::new();
        for mut group in pending {
            // Parents first: the name match needs the group the parent became.
            let parent = match group.parent_id {
                Some(id) if imported_ids.contains(&id) => {
                    let Some(&placed_id) = placed.get(&id) else {
                        waiting.push(group);
                        continue;
                    };
                    Some(placed_id)
                }
                other => other,
            };
            let same = saved
                .iter()
                .find(|g| g.id == group.id)
                .or_else(|| {
                    saved
                        .iter()
                        .find(|g| g.parent_id == parent && g.name == group.name)
                })
                .map(|g| g.id);
            if let Some(id) = same {
                placed.insert(group.id, id);
            } else {
                placed.insert(group.id, group.id);
                group.parent_id = parent;
                saved.push(group);
            }
        }
        // A whole pass placed nothing: what is left waits on itself in a loop.
        if waiting.len() == before
            && let Some(first) = waiting.first_mut()
        {
            first.parent_id = None;
        }
        pending = waiting;
    }
    for conn in connections {
        if let Some(&group) = conn.group_id.and_then(|id| placed.get(&id)) {
            conn.group_id = Some(group);
        }
    }
}

/// Imports connections using the appropriate importer based on format
fn import_connections(
    format: ImportFormatArg,
    file: &Path,
) -> Result<rustconn_core::import::ImportResult, CliError> {
    use rustconn_core::import::{
        AnsibleInventoryImporter, AsbruImporter, CsvImporter, ImportSource, LibvirtXmlImporter,
        MRemoteNgImporter, MobaXtermImporter, PuttyImporter, RdmImporter, RdpFileImporter,
        RemminaImporter, RoyalTsImporter, SecureCrtImporter, SshConfigImporter, VirtViewerImporter,
    };

    let importer: Box<dyn ImportSource> = match format {
        ImportFormatArg::Native => {
            let native = rustconn_core::export::NativeExport::from_file(file)
                .map_err(|e| CliError::Import(e.to_string()))?;

            return Ok(rustconn_core::import::ImportResult {
                connections: native.connections,
                groups: native.groups,
                skipped: Vec::new(),
                errors: Vec::new(),
                credentials: std::collections::HashMap::new(),
                snippets: native.snippets,
                smart_folders: native.smart_folders,
                warnings: Vec::new(),
            }
            .with_validation_warnings());
        }
        ImportFormatArg::Ansible => Box::new(AnsibleInventoryImporter::new()),
        ImportFormatArg::SshConfig => Box::new(SshConfigImporter::new()),
        ImportFormatArg::Remmina => Box::new(RemminaImporter::new()),
        ImportFormatArg::Asbru => Box::new(AsbruImporter::new().with_password_import(true)),
        ImportFormatArg::RoyalTs => Box::new(RoyalTsImporter::new()),
        ImportFormatArg::MobaXterm => Box::new(MobaXtermImporter::with_path(file.to_path_buf())),
        ImportFormatArg::Rdp => Box::new(RdpFileImporter::new()),
        ImportFormatArg::Rdm => Box::new(RdmImporter::new()),
        ImportFormatArg::VirtViewer => Box::new(VirtViewerImporter::new()),
        ImportFormatArg::Libvirt => Box::new(LibvirtXmlImporter::new()),
        ImportFormatArg::Csv => Box::new(CsvImporter::new()),
        ImportFormatArg::Putty => Box::new(PuttyImporter::new()),
        ImportFormatArg::MRemoteNg => Box::new(MRemoteNgImporter::new()),
        ImportFormatArg::SecureCrt => Box::new(SecureCrtImporter::new()),
    };

    importer
        .import_from_path(file)
        .map(rustconn_core::import::ImportResult::with_validation_warnings)
        .map_err(|e| CliError::Import(e.to_string()))
}

/// Auto-detect available import sources and import from all found
#[expect(
    clippy::too_many_lines,
    reason = "auto-import probes every source location and aggregates results inline; \
              extracting per-source probes would only relocate the boilerplate"
)]
fn cmd_import_auto(
    config_path: Option<&Path>,
    update: bool,
    dry_run: bool,
) -> Result<(), CliError> {
    use rustconn_core::import::{AsbruImporter, ImportSource, RemminaImporter, SshConfigImporter};

    let sources: Vec<Box<dyn ImportSource>> = vec![
        Box::new(AsbruImporter::new().with_password_import(true)),
        Box::new(RemminaImporter::new()),
        Box::new(SshConfigImporter::new()),
    ];

    let available: Vec<_> = sources.iter().filter(|s| s.is_available()).collect();

    if available.is_empty() {
        println!("No import sources detected.");
        println!("\nSearched locations:");
        for source in &sources {
            println!("  {} — not found", source.display_name());
            for path in source.default_paths() {
                println!("    {}", path.display());
            }
        }
        return Ok(());
    }

    println!("Detected import sources:");
    for source in &available {
        println!("  ✓ {}", source.display_name());
    }
    println!();

    let config_manager = create_config_manager(config_path)?;

    let (mut existing_connections, loaded_connections) = connections_to_edit(&config_manager)?;
    let (mut existing_groups, loaded_groups) = groups_to_edit(&config_manager)?;

    let initial_count = existing_connections.len();
    let mut credentials = ImportedCredentials::new();
    let mut updated = 0;
    let initial_group_count = existing_groups.len();
    let saved_groups: HashSet<Uuid> = existing_groups.iter().map(|g| g.id).collect();

    for source in &available {
        println!("Importing from {}...", source.display_name());

        match source.import() {
            Ok(result) => {
                let mut result = result.with_validation_warnings();
                println!(
                    "  Found {} connections, {} groups",
                    result.connections.len(),
                    result.groups.len()
                );

                for warning in &result.warnings {
                    println!("  Warning: {warning}");
                }

                // Not one that an earlier source of this run added.
                let saved = &existing_connections[..initial_count];
                let matches = matches_to_update(&result, saved, update);
                if dry_run {
                    print_would_import(
                        &result.connections,
                        &existing_connections,
                        &matches,
                        "    ",
                    );
                }

                // A dry run merges too, into this command's copies (see
                // `cmd_import`), so it marks a connection that an earlier
                // source supplies as a duplicate, as the import skips it.
                let ids = separate_from_saved(&mut result, &existing_connections, &matches);
                if !matches.is_empty() {
                    println!("  Saved connections:");
                }
                let added = &result.connections;
                updated += update_saved(&mut existing_connections, &matches, added, &ids, "    ");
                let mut connections = result.connections;
                credentials.extend(result.credentials);
                merge_imported_groups(&mut existing_groups, result.groups, &mut connections);

                for conn in connections {
                    let is_duplicate = existing_connections
                        .iter()
                        .any(|c| c.name == conn.name && c.host == conn.host);
                    if !is_duplicate {
                        existing_connections.push(conn);
                    }
                }

                if !result.errors.is_empty() {
                    for error in &result.errors {
                        tracing::warn!("  {}: {error}", source.display_name());
                    }
                }
            }
            Err(e) => {
                tracing::warn!("  Failed to import from {}: {e}", source.display_name());
            }
        }
    }

    let received = saved_groups_receiving(
        &existing_connections[initial_count..],
        &existing_groups,
        &saved_groups,
    );

    if dry_run {
        println!("\n[dry-run] No changes saved.");
        print_saved_groups_receiving(&received, &existing_groups);
        let with_passwords =
            count_with_password(&existing_connections[initial_count..], &credentials);
        if with_passwords > 0 {
            println!("  Saved passwords that would go to the secret backend: {with_passwords}");
        }
    } else {
        ask_until_stored(&mut existing_connections[initial_count..], &credentials);
        back_up_before_update(&config_manager, updated)?;
        let loaded_connections =
            loaded_connections.save_and_keep(&config_manager, &existing_connections)?;
        loaded_groups.save(&config_manager, &existing_groups)?;
        let stored = store_imported_passwords(
            &config_manager,
            &mut existing_connections,
            initial_count,
            &existing_groups,
            &mut credentials,
        )?;
        if stored > 0 {
            loaded_connections.save(&config_manager, &existing_connections)?;
        }

        let new_connections = existing_connections.len() - initial_count;
        let new_groups = existing_groups.len() - initial_group_count;

        println!("\nAuto-import results:");
        println!("  New connections added: {new_connections}");
        if update {
            println!("  Saved connections updated: {updated}");
        }
        println!("  New groups added: {new_groups}");
        println!("  Total connections: {}", existing_connections.len());
        println!("  Total groups: {}", existing_groups.len());
        print_saved_groups_receiving(&received, &existing_groups);
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use rustconn_core::models::{Connection, ConnectionGroup};
    use uuid::Uuid;

    use super::{merge_imported_groups, saved_groups_receiving};

    fn conn_in(name: &str, group: &ConnectionGroup) -> Connection {
        let mut conn = Connection::new_ssh(name.to_string(), format!("{name}.example.com"), 22);
        conn.group_id = Some(group.id);
        conn
    }

    fn by_id(groups: &[ConnectionGroup], id: Option<uuid::Uuid>) -> &ConnectionGroup {
        groups
            .iter()
            .find(|g| Some(g.id) == id)
            .unwrap_or_else(|| panic!("group {id:?} is not saved"))
    }

    /// SecureCRT names a group after its folder alone: `SiteA/Routers` and
    /// `SiteB/Routers` are two groups called `Routers`, and both must survive
    /// with their own sessions.
    #[test]
    fn same_named_folders_under_different_parents_stay_apart() {
        let site_a = ConnectionGroup::new("SiteA".into());
        let site_b = ConnectionGroup::new("SiteB".into());
        let routers_a = ConnectionGroup::with_parent("Routers".into(), site_a.id);
        let routers_b = ConnectionGroup::with_parent("Routers".into(), site_b.id);
        let mut conns = vec![conn_in("r1", &routers_a), conn_in("r2", &routers_b)];
        let mut saved = Vec::new();

        merge_imported_groups(
            &mut saved,
            vec![site_a, site_b, routers_a, routers_b],
            &mut conns,
        );

        assert_eq!(saved.len(), 4);
        let r1 = by_id(&saved, conns[0].group_id);
        let r2 = by_id(&saved, conns[1].group_id);
        assert_ne!(r1.id, r2.id);
        assert_eq!(by_id(&saved, r1.parent_id).name, "SiteA");
        assert_eq!(by_id(&saved, r2.parent_id).name, "SiteB");
    }

    /// A group the user already has, with the same name at the same place,
    /// takes in the imported one: its connections and subgroups move to it.
    #[test]
    fn a_saved_group_at_the_same_place_takes_in_the_imported_one() {
        let mine = ConnectionGroup::new("Routers".into());
        let theirs = ConnectionGroup::new("Routers".into());
        let core = ConnectionGroup::with_parent("Core".into(), theirs.id);
        let mut conns = vec![conn_in("edge", &theirs), conn_in("spine", &core)];
        let mut saved = vec![mine.clone()];

        merge_imported_groups(&mut saved, vec![theirs, core.clone()], &mut conns);

        assert_eq!(saved.len(), 2, "only Core is new");
        assert_eq!(conns[0].group_id, Some(mine.id));
        assert_eq!(conns[1].group_id, Some(core.id));
        assert_eq!(by_id(&saved, Some(core.id)).parent_id, Some(mine.id));
    }

    /// The same name somewhere else is a different group.
    #[test]
    fn a_saved_name_at_another_place_is_not_reused() {
        let mine = ConnectionGroup::new("Routers".into());
        let site = ConnectionGroup::new("SiteA".into());
        let routers = ConnectionGroup::with_parent("Routers".into(), site.id);
        let mut conns = vec![conn_in("r1", &routers)];
        let mut saved = vec![mine.clone()];

        merge_imported_groups(&mut saved, vec![site, routers.clone()], &mut conns);

        assert_eq!(saved.len(), 3);
        assert_eq!(conns[0].group_id, Some(routers.id));
        assert_ne!(conns[0].group_id, Some(mine.id));
    }

    /// A native export carries the ids: importing it again adds no group,
    /// even after the saved group was renamed.
    #[test]
    fn a_native_file_imported_twice_adds_no_group() {
        let prod = ConnectionGroup::new("Prod".into());
        let web = ConnectionGroup::with_parent("Web".into(), prod.id);
        let mut renamed = prod.clone();
        renamed.name = "Production".into();
        let mut saved = vec![renamed, web.clone()];
        let mut conns = vec![conn_in("w1", &web), conn_in("p1", &prod)];

        merge_imported_groups(&mut saved, vec![prod.clone(), web.clone()], &mut conns);

        assert_eq!(saved.len(), 2);
        assert_eq!(conns[0].group_id, Some(web.id));
        assert_eq!(conns[1].group_id, Some(prod.id));
    }

    /// The summary names each saved group that took in imported connections,
    /// directly or through a group the import added inside it, since the
    /// group's settings, a jump host included, apply to them.
    #[test]
    fn the_saved_groups_that_received_connections_are_counted() {
        let site = ConnectionGroup::new("SiteA".into());
        let lab = ConnectionGroup::new("Lab".into());
        let imported_site = ConnectionGroup::new("SiteA".into());
        let routers = ConnectionGroup::with_parent("Routers".into(), imported_site.id);
        let new_top = ConnectionGroup::new("Spare".into());
        let mut conns = vec![
            conn_in("a1", &imported_site),
            conn_in("r1", &routers),
            conn_in("s1", &new_top),
            Connection::new_ssh("loose".into(), "loose.example.com".into(), 22),
            // A connection can name a saved group that the file does not carry.
            conn_in("l1", &lab),
        ];
        let mut saved = vec![site.clone(), lab.clone()];
        let before: HashSet<Uuid> = saved.iter().map(|g| g.id).collect();

        merge_imported_groups(
            &mut saved,
            vec![imported_site, routers, new_top],
            &mut conns,
        );

        assert_eq!(
            saved_groups_receiving(&conns, &saved, &before),
            [(site.id, 2), (lab.id, 1)]
        );
    }

    /// Two imported groups that name each other as parent still end.
    #[test]
    fn a_parent_loop_ends_with_one_top_level_group() {
        let mut a = ConnectionGroup::new("A".into());
        let b = ConnectionGroup::with_parent("B".into(), a.id);
        a.parent_id = Some(b.id);
        let mut saved = Vec::new();

        merge_imported_groups(&mut saved, vec![a, b], &mut []);

        assert_eq!(saved.len(), 2);
        assert_eq!(saved.iter().filter(|g| g.parent_id.is_none()).count(), 1);
    }
}
