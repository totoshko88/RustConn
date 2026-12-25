//! Diagnose command: why a connection will not work, step by step.
//!
//! `test` is the quick probe, one line per connection and fit for a batch.
//! `diagnose` takes one connection through the five steps of
//! [`rustconn_core::diagnostics`] and says which one breaks and what to do. It
//! changes nothing and sends no password. The report is safe to paste by
//! default; `--detailed` adds host names and key file names.

use std::path::Path;
use std::time::Duration;

use rustconn_core::diagnostics::{
    CheckStatus, DiagnosticsOptions, DiagnosticsRequest, Identity, SystemEnv, model::Detail, run,
    sanitize::redacted,
};
use rustconn_core::secret::CancellationToken;
use rustconn_core::testing::TestContext;

use crate::cli::OutputFormat;
use crate::error::CliError;
use crate::util::{create_config_manager, find_connection};

/// Runs the checks for one connection and prints the report.
///
/// Ctrl+C cancels the run; what finished is still printed.
///
/// # Errors
///
/// - [`CliError::Config`] when the configuration cannot be loaded, or for CSV
///   output, which a report does not have.
/// - [`CliError::ConnectionNotFound`] when no connection matches `name`.
/// - [`CliError::TestFailed`] when a check failed or the run was cancelled.
///   A warning is not a failure.
pub(super) fn cmd_diagnose(
    config_path: Option<&Path>,
    name: &str,
    timeout: u64,
    detailed: bool,
    format: OutputFormat,
) -> Result<(), CliError> {
    if matches!(format, OutputFormat::Csv) {
        return Err(CliError::Config(
            "diagnose prints a table or JSON, not CSV".to_string(),
        ));
    }
    let config_manager = create_config_manager(config_path)?;
    let connections = config_manager
        .load_connections()
        .map_err(|e| CliError::Config(format!("Failed to load connections: {e}")))?;
    // Groups are mandatory: a group's inherited jump host and credential source
    // would be lost, and the report would describe a route nobody uses.
    let groups = config_manager
        .load_groups()
        .map_err(|e| CliError::Config(format!("Failed to load groups: {e}")))?;
    let settings = config_manager.load_settings().unwrap_or_default();
    let connection = find_connection(&connections, name)?;

    let options = DiagnosticsOptions {
        check_timeout: Duration::from_secs(timeout.max(1)),
        defined_variables: settings
            .global_variables
            .iter()
            .map(|v| v.name.clone())
            .collect(),
        ..DiagnosticsOptions::default()
    };
    let request = DiagnosticsRequest {
        connection,
        ctx: TestContext {
            connections: &connections,
            groups: &groups,
            network: &settings.network,
        },
        options: &options,
    };

    let runtime = tokio::runtime::Runtime::new()
        .map_err(|e| CliError::TestFailed(format!("Failed to create async runtime: {e}")))?;
    let cancel = CancellationToken::new();
    let report = runtime.block_on(async {
        let on_ctrl_c = cancel.clone();
        tokio::spawn(async move {
            if tokio::signal::ctrl_c().await.is_ok() {
                on_ctrl_c.cancel();
            }
        });
        run(request, &SystemEnv::new(), &cancel, &|_| {}).await
    });
    // Dropping the runtime would wait for blocking work the run abandoned
    // (a slow lookup, the agent probe), with Ctrl+C already consumed. The
    // report is complete, so do not wait for it.
    runtime.shutdown_background();

    let detail = if detailed {
        Detail::Detailed
    } else {
        Detail::Safe
    };
    let who = Identity::current();
    match format {
        OutputFormat::Json => {
            let json = serde_json::to_string_pretty(&redacted(&report, detail, &who))
                .map_err(|e| CliError::Config(format!("Failed to write the report: {e}")))?;
            println!("{json}");
        }
        _ => print!(
            "{}",
            rustconn_core::diagnostics::render(&report, detail, &who)
        ),
    }

    if report.cancelled {
        return Err(CliError::TestFailed("Diagnostics cancelled".to_string()));
    }
    let failed = report.count(CheckStatus::Failed);
    if failed > 0 {
        return Err(CliError::TestFailed(format!(
            "{failed} diagnostic check(s) failed"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_is_refused_before_anything_is_loaded() {
        let err = cmd_diagnose(None, "x", 1, false, OutputFormat::Csv).unwrap_err();
        assert!(matches!(err, CliError::Config(_)));
    }

    #[test]
    fn an_unknown_connection_is_not_found() {
        let dir = tempfile::tempdir().unwrap();
        let err =
            cmd_diagnose(Some(dir.path()), "nope", 1, false, OutputFormat::Table).unwrap_err();
        assert!(matches!(err, CliError::ConnectionNotFound(_)), "{err:?}");
    }
}
