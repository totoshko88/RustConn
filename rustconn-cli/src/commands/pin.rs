//! Pin/Unpin connection commands.

use std::path::Path;

use crate::color;
use crate::error::CliError;
use crate::util::{connections_to_edit, create_config_manager, find_connection};

/// Pin a connection to favorites
///
/// # Errors
///
/// Returns:
/// - [`CliError::Config`] when connections cannot be loaded or saved
/// - [`CliError::ConnectionNotFound`] when no connection matches `name`
pub(super) fn cmd_pin(config_path: Option<&Path>, name: &str) -> Result<(), CliError> {
    let config_manager = create_config_manager(config_path)?;

    let (mut connections, loaded) = connections_to_edit(&config_manager)?;

    let conn = find_connection(&connections, name)?;
    let conn_id = conn.id;
    let conn_name = conn.name.clone();

    if conn.is_pinned {
        println!("Connection '{}' is already pinned.", conn_name);
        return Ok(());
    }

    // Find the highest pin_order to place this one after
    let max_order = connections
        .iter()
        .filter(|c| c.is_pinned)
        .map(|c| c.pin_order)
        .max()
        .unwrap_or(0);

    let target = connections
        .iter_mut()
        .find(|c| c.id == conn_id)
        .ok_or_else(|| CliError::ConnectionNotFound(name.to_string()))?;

    target.set_pinned(true, max_order + 1);

    loaded.save(&config_manager, &connections)?;

    println!(
        "{}Pinned{} connection '{}'.",
        color::green(),
        color::reset(),
        conn_name
    );
    Ok(())
}

/// Unpin a connection from favorites
///
/// # Errors
///
/// Returns:
/// - [`CliError::Config`] when connections cannot be loaded or saved
/// - [`CliError::ConnectionNotFound`] when no connection matches `name`
pub(super) fn cmd_unpin(config_path: Option<&Path>, name: &str) -> Result<(), CliError> {
    let config_manager = create_config_manager(config_path)?;

    let (mut connections, loaded) = connections_to_edit(&config_manager)?;

    let conn = find_connection(&connections, name)?;
    let conn_id = conn.id;
    let conn_name = conn.name.clone();

    if !conn.is_pinned {
        println!("Connection '{}' is not pinned.", conn_name);
        return Ok(());
    }

    let target = connections
        .iter_mut()
        .find(|c| c.id == conn_id)
        .ok_or_else(|| CliError::ConnectionNotFound(name.to_string()))?;

    target.set_pinned(false, 0);

    loaded.save(&config_manager, &connections)?;

    println!(
        "{}Unpinned{} connection '{}'.",
        color::yellow(),
        color::reset(),
        conn_name
    );
    Ok(())
}
