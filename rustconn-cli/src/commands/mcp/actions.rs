//! The actions the MCP server can take when the user allows them: run a
//! command on SSH hosts, and open a connection in the RustConn window.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use rustconn_core::config::{AppSettings, ConfigManager};
use rustconn_core::models::{Connection, ConnectionGroup};
use rustconn_core::remote_script::{self, OutputStream, ScriptEvent, ScriptKind, ScriptOutcome};
use rustconn_core::ssh_tunnel::HopHostKeys;
use uuid::Uuid;

use super::super::group::find_group;
use super::super::run_script::{RunLimits, leave_out_ask_hosts, outcome_text, start_run};
use crate::util::find_connection;

/// Seconds a command may run on each host when the call gives no limit.
pub(super) const DEFAULT_RUN_TIMEOUT_SECS: u64 = 60;
/// The longest limit a call may ask for.
pub(super) const MAX_RUN_TIMEOUT_SECS: u64 = 600;
/// Output kept per host and stream for the answer; the rest is dropped.
const MAX_OUTPUT_PER_STREAM: usize = 32 * 1024;
/// The longest command accepted.
const MAX_COMMAND_BYTES: usize = 16 * 1024;

/// A run that passed every check and waits for the user's confirmation.
pub(super) struct RunPlan {
    pub hosts: Vec<Connection>,
    /// Hosts left out because a variable in them asks for its value at
    /// connect, which nobody can answer here.
    pub left_out: usize,
    connections: Vec<Connection>,
    groups: Vec<ConnectionGroup>,
    settings: AppSettings,
}

impl RunPlan {
    /// What the user confirms: the command and the hosts, by id.
    pub(super) fn fingerprint(&self, command: &str) -> String {
        let mut ids: Vec<String> = self.hosts.iter().map(|c| c.id.to_string()).collect();
        ids.sort_unstable();
        format!("run\u{0}{command}\u{0}{}", ids.join(","))
    }

    pub(super) fn host_names(&self) -> Vec<&str> {
        self.hosts.iter().map(|c| c.name.as_str()).collect()
    }
}

/// Resolves the call's targets to SSH hosts and checks every one is in the
/// set the user allowed with `--allow-run`.
///
/// # Errors
///
/// A message for the assistant: an empty or oversized command, an unknown
/// target, no SSH host selected, or a host outside the allowed set.
pub(super) fn plan_run(
    config: &ConfigManager,
    allowed: &[String],
    command: &str,
    connection_names: &[String],
    group_names: &[String],
) -> Result<RunPlan, String> {
    if command.trim().is_empty() {
        return Err("The command is empty".to_string());
    }
    if command.len() > MAX_COMMAND_BYTES {
        return Err(format!(
            "The command is longer than {MAX_COMMAND_BYTES} bytes"
        ));
    }
    if connection_names.is_empty() && group_names.is_empty() {
        return Err("Name at least one connection or group to run on".to_string());
    }
    let connections = config
        .load_connections()
        .map_err(|e| format!("Failed to load connections: {e}"))?;
    let groups = config
        .load_groups()
        .map_err(|e| format!("Failed to load groups: {e}"))?;
    let settings = config.load_settings().unwrap_or_default();

    let mut selected = Vec::new();
    for name in connection_names {
        selected.push(
            find_connection(&connections, name)
                .map_err(|e| e.to_string())?
                .id,
        );
    }
    for name in group_names {
        selected.push(find_group(&groups, name).map_err(|e| e.to_string())?.id);
    }
    let targets = remote_script::script_targets(&selected, &connections, &groups, ScriptKind::Bash);
    if targets.hosts.is_empty() {
        return Err("The selection holds no SSH connection".to_string());
    }

    let permitted = allowed_hosts(allowed, &connections, &groups);
    let refused: Vec<&str> = targets
        .hosts
        .iter()
        .filter(|c| !permitted.contains(&c.id))
        .map(|c| c.name.as_str())
        .collect();
    if !refused.is_empty() {
        return Err(format!(
            "Not allowed to run commands on: {}. The user chooses the connections and \
             groups this server may run on with --allow-run.",
            refused.join(", ")
        ));
    }

    let (hosts, left_out) = leave_out_ask_hosts(&targets.hosts, &settings.global_variables);
    if hosts.is_empty() {
        return Err(
            "Every selected host has a variable that asks for its value at connect".to_string(),
        );
    }
    Ok(RunPlan {
        hosts,
        left_out,
        connections,
        groups,
        settings,
    })
}

/// The ids of the SSH connections `--allow-run` covers: those named, and every
/// connection of a named group and its sub-groups. A name that matches
/// nothing (yet) covers nothing.
fn allowed_hosts(
    allowed: &[String],
    connections: &[Connection],
    groups: &[ConnectionGroup],
) -> HashSet<Uuid> {
    let mut ids = Vec::new();
    for name in allowed {
        if let Ok(connection) = find_connection(connections, name)
            && (connection.name.eq_ignore_ascii_case(name) || connection.id.to_string() == *name)
        {
            ids.push(connection.id);
        }
        if let Ok(group) = find_group(groups, name) {
            ids.push(group.id);
        }
    }
    remote_script::script_targets(&ids, connections, groups, ScriptKind::Bash)
        .hosts
        .into_iter()
        .map(|c| c.id)
        .collect()
}

/// One host's part of the answer.
#[derive(Debug, Default, serde::Serialize)]
struct HostOutput {
    name: String,
    outcome: String,
    succeeded: bool,
    stdout: String,
    stderr: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    truncated: bool,
}

impl HostOutput {
    fn push(&mut self, stream: OutputStream, line: &str) {
        let text = match stream {
            OutputStream::Stdout => &mut self.stdout,
            OutputStream::Stderr => &mut self.stderr,
        };
        if text.len() + line.len() + 1 > MAX_OUTPUT_PER_STREAM {
            self.truncated = true;
            return;
        }
        text.push_str(line);
        text.push('\n');
    }
}

/// Runs `command` on the plan's hosts and waits for all of them. Blocking:
/// call it from a blocking thread. Host keys must already be known, and a
/// password reaches `ssh` only through the askpass helper, as in `run-script`.
pub(super) fn execute(plan: &RunPlan, command: &str, timeout: Duration) -> serde_json::Value {
    let mut script = command.as_bytes().to_vec();
    script.push(b'\n');
    let started = start_run(
        &plan.hosts,
        &plan.connections,
        &plan.groups,
        &plan.settings,
        script,
        &RunLimits {
            parallel: remote_script::DEFAULT_PARALLEL,
            timeout,
            same_password: false,
            host_keys: HopHostKeys::KnownOnly,
        },
    );
    let mut outputs: Vec<HostOutput> = started
        .names
        .iter()
        .map(|name| HostOutput {
            name: name.clone(),
            ..HostOutput::default()
        })
        .collect();
    let mut finished = 0;
    while finished < outputs.len() {
        let Ok(event) = started.receiver.recv() else {
            break;
        };
        match event {
            ScriptEvent::Started { .. } => {}
            ScriptEvent::Output { host, stream, line } => outputs[host].push(stream, &line),
            ScriptEvent::OutputTruncated { host } => outputs[host].truncated = true,
            ScriptEvent::NotStarted { host, reason } => {
                outputs[host].push(OutputStream::Stderr, &reason.to_string());
            }
            ScriptEvent::Finished { host, outcome } => {
                finished += 1;
                outputs[host].succeeded = outcome == ScriptOutcome::Succeeded;
                outputs[host].outcome = outcome_text(outcome);
            }
        }
    }
    let _ = started.worker.join();
    let succeeded = outputs.iter().filter(|o| o.succeeded).count();
    serde_json::json!({
        "succeeded": succeeded,
        "total": outputs.len() + plan.left_out,
        "left_out": plan.left_out,
        "hosts": outputs,
    })
}

/// The `rustconn` GUI binary: next to this one (a package or the Flatpak
/// installs them together), on `PATH`, or in a macOS app bundle.
fn gui_binary() -> Option<PathBuf> {
    let beside = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join("rustconn")))
        .filter(|path| path.is_file());
    beside
        .or_else(|| rustconn_core::which::find_in_path("rustconn"))
        .or_else(|| {
            rustconn_core::which::find_macos_app(&[
                ("RustConn.app", "rustconn"),
                ("RustConn Dev.app", "rustconn"),
            ])
        })
}

/// Asks the RustConn window to open `connection`, as `rustconn --connect`
/// does: a running instance on the same configuration opens it, otherwise
/// RustConn starts. The GUI fetches the credentials itself; nothing comes
/// back here.
///
/// # Errors
///
/// A message when the GUI binary is not found or cannot start.
pub(super) fn open_in_gui(
    connection: &Connection,
    config_dir: Option<&Path>,
) -> Result<(), String> {
    let gui = gui_binary().ok_or("The RustConn application (rustconn) was not found")?;
    let mut command = Command::new(gui);
    if let Some(dir) = config_dir {
        command.arg("--config-dir").arg(dir);
    }
    command
        .arg("--connect")
        .arg(connection.id.to_string())
        // stdout is the MCP channel: the GUI must never write to it.
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut child = command
        .spawn()
        .map_err(|e| format!("Could not start RustConn: {e}"))?;
    // A first launch keeps running as the window; reap it whenever it ends.
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ssh(name: &str, group: Option<Uuid>) -> Connection {
        let mut connection = Connection::new_ssh(name.to_string(), "192.0.2.1".to_string(), 22);
        connection.group_id = group;
        connection
    }

    #[test]
    fn allow_run_covers_named_connections_and_whole_group_trees() {
        let lab = ConnectionGroup::new("Lab".to_string());
        let mut web = ConnectionGroup::new("Web".to_string());
        web.parent_id = Some(lab.id);
        let other = ConnectionGroup::new("Other".to_string());
        let in_web = ssh("web1", Some(web.id));
        let in_other = ssh("db1", Some(other.id));
        let loose = ssh("loose", None);
        let connections = vec![in_web.clone(), in_other.clone(), loose.clone()];
        let groups = vec![lab, web, other];

        let by_group = allowed_hosts(&["lab".to_string()], &connections, &groups);
        assert!(by_group.contains(&in_web.id));
        assert!(!by_group.contains(&in_other.id));
        assert!(!by_group.contains(&loose.id));

        let by_name = allowed_hosts(&["LOOSE".to_string()], &connections, &groups);
        assert_eq!(by_name.into_iter().collect::<Vec<_>>(), vec![loose.id]);
    }

    #[test]
    fn a_prefix_does_not_allow_a_connection() {
        let db01 = ssh("db01", None);
        let allowed = allowed_hosts(&["db".to_string()], &[db01], &[]);
        assert!(allowed.is_empty());
    }

    #[test]
    fn output_past_the_limit_is_dropped_and_marked() {
        let mut output = HostOutput::default();
        let line = "x".repeat(1024);
        for _ in 0..40 {
            output.push(OutputStream::Stdout, &line);
        }
        assert!(output.truncated);
        assert!(output.stdout.len() <= MAX_OUTPUT_PER_STREAM);
        assert!(output.stderr.is_empty());
    }

    #[test]
    fn the_fingerprint_names_the_command_and_every_host() {
        let a = ssh("a", None);
        let b = ssh("b", None);
        let plan = |hosts: Vec<Connection>| RunPlan {
            hosts,
            left_out: 0,
            connections: Vec::new(),
            groups: Vec::new(),
            settings: AppSettings::default(),
        };
        let ab = plan(vec![a.clone(), b.clone()]);
        let ba = plan(vec![b, a.clone()]);
        let only_a = plan(vec![a]);
        assert_eq!(ab.fingerprint("uptime"), ba.fingerprint("uptime"));
        assert_ne!(ab.fingerprint("uptime"), ab.fingerprint("reboot"));
        assert_ne!(ab.fingerprint("uptime"), only_a.fingerprint("uptime"));
    }
}
