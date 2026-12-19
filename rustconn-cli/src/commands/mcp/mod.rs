//! `rustconn-cli mcp`: a Model Context Protocol server on stdio.
//!
//! An AI assistant starts it as a local MCP server and calls its tools to read
//! the connection list. Every tool only reads, and each returns the JSON the
//! matching CLI command prints with `--format json`, so the two never drift
//! apart. Nothing returned carries a secret: passwords live in the secret
//! backends and a connection only names where its password comes from.
//!
//! stdout is the protocol channel. Nothing here may print to it; logging goes
//! to stderr, as `main` sets it up.

use std::path::{Path, PathBuf};
use std::time::Duration;

use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{Implementation, ServerCapabilities, ServerConfig};
use rmcp::{ServerHandler, ServiceExt, tool, tool_handler, tool_router};
use rustconn_core::config::ConfigManager;
use rustconn_core::models::{Connection, ConnectionGroup};
use rustconn_core::testing::{ConnectionTester, TestContext};
use schemars::JsonSchema;
use serde::Deserialize;

use crate::error::CliError;
use crate::util::{create_config_manager, find_connection};

/// The longest probe a caller may ask `test_connection` for, in seconds.
const MAX_TEST_TIMEOUT_SECS: u64 = 60;
/// The probe timeout when the caller gives none, as `rustconn-cli test`.
const DEFAULT_TEST_TIMEOUT_SECS: u64 = 10;

/// What the server tells the assistant about itself when it connects.
const INSTRUCTIONS: &str = "Read-only access to the user's RustConn connections \
    (SSH, RDP, VNC, SPICE, Telnet, serial, Kubernetes, Zero Trust, web…). \
    A connection or group is named by its name or UUID. Nothing returned \
    carries a password.";

/// Arguments of `list_connections`.
#[derive(Debug, Default, Deserialize, JsonSchema)]
struct ListArgs {
    /// Only connections of this protocol, e.g. "ssh", "rdp" or "vnc".
    protocol: Option<String>,
    /// Only connections in the group with this name.
    group: Option<String>,
    /// With `group`, also the connections of its sub-groups.
    #[serde(default)]
    recursive: bool,
    /// Only connections with this tag.
    tag: Option<String>,
}

/// Arguments of the tools that take one connection.
#[derive(Debug, Deserialize, JsonSchema)]
struct ConnectionArg {
    /// The connection's name (a unique prefix will do) or UUID.
    name: String,
}

/// Arguments of `test_connection`.
#[derive(Debug, Default, Deserialize, JsonSchema)]
struct TestArgs {
    /// The connection to test, by name or UUID, or "all" for every one.
    name: Option<String>,
    /// Test the connections of the group with this name instead.
    group: Option<String>,
    /// With `group`, also the connections of its sub-groups.
    #[serde(default)]
    recursive: bool,
    /// Seconds to wait for each host, 10 if left out, at most 60.
    timeout_secs: Option<u64>,
}

/// The MCP server. It keeps only where the configuration lives and reads the
/// files again on every call, so it always answers with what the GUI or
/// another `rustconn-cli` saved last.
#[derive(Clone)]
pub struct RustConnMcp {
    config_path: Option<PathBuf>,
    tool_router: ToolRouter<Self>,
}

/// A tool's answer: compact JSON, or the error the CLI would print.
type ToolResult = Result<String, String>;

fn json_text(value: &serde_json::Value) -> ToolResult {
    serde_json::to_string(value).map_err(|e| format!("JSON serialization failed: {e}"))
}

#[tool_router]
impl RustConnMcp {
    fn new(config_path: Option<PathBuf>) -> Self {
        Self {
            config_path,
            tool_router: Self::tool_router(),
        }
    }

    fn config(&self) -> Result<ConfigManager, String> {
        create_config_manager(self.config_path.as_deref()).map_err(|e| e.to_string())
    }

    fn load(config: &ConfigManager) -> Result<(Vec<Connection>, Vec<ConnectionGroup>), String> {
        let connections = config
            .load_connections()
            .map_err(|e| format!("Failed to load connections: {e}"))?;
        let groups = config
            .load_groups()
            .map_err(|e| format!("Failed to load groups: {e}"))?;
        Ok((connections, groups))
    }

    /// Lists connections, optionally filtered.
    #[tool(
        description = "List the user's connections: id, name, host, port, protocol, \
                       username, group_id and tags. Filter by protocol, group or tag.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn list_connections(&self, Parameters(args): Parameters<ListArgs>) -> ToolResult {
        let config = self.config()?;
        let (connections, groups) = Self::load(&config)?;
        let selected = super::list::filter_connections(
            &connections,
            &groups,
            args.protocol.as_deref(),
            args.group.as_deref(),
            args.recursive,
            args.tag.as_deref(),
        )
        .map_err(|e| e.to_string())?;
        let rows: Vec<super::list::ConnectionOutput> =
            selected.into_iter().map(Into::into).collect();
        serde_json::to_string(&rows).map_err(|e| format!("JSON serialization failed: {e}"))
    }

    /// Shows every setting of one connection.
    #[tool(
        description = "Show every setting of one connection: host, port, protocol settings, \
                       group, jump hosts, where its password comes from (never the password).",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn show_connection(&self, Parameters(args): Parameters<ConnectionArg>) -> ToolResult {
        let config = self.config()?;
        let (connections, groups) = Self::load(&config)?;
        let connection = find_connection(&connections, &args.name).map_err(|e| e.to_string())?;
        let json = super::show::connection_json(connection, &connections, &groups)
            .map_err(|e| e.to_string())?;
        json_text(&json)
    }

    /// Lists the groups as a tree.
    #[tool(
        description = "List the connection groups: id, name, parent group and how many \
                       connections each holds directly.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn list_groups(&self) -> ToolResult {
        let config = self.config()?;
        let (connections, groups) = Self::load(&config)?;
        json_text(&groups_json(&groups, &connections))
    }

    /// Probes whether connections are reachable.
    #[tool(
        description = "Test whether connections are reachable (a TCP probe of the host and \
                       port, through the jump host when there is one). Give a connection \
                       name, \"all\", or a group.",
        annotations(read_only_hint = true, open_world_hint = true)
    )]
    async fn test_connection(&self, Parameters(args): Parameters<TestArgs>) -> ToolResult {
        // The tester's futures are not `Send`, which a tool's must be, so the
        // probes run on a blocking thread that drives them on this runtime.
        let config = self.config()?;
        let handle = tokio::runtime::Handle::current();
        tokio::task::spawn_blocking(move || run_test(&config, &args, &handle))
            .await
            .map_err(|e| format!("The test did not finish: {e}"))?
    }

    /// Shows a connection's monitoring settings.
    #[tool(
        description = "Show whether the remote-host monitoring bar is on for a connection, \
                       its polling interval and whether that comes from the connection or \
                       from the global setting.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn monitoring_settings(&self, Parameters(args): Parameters<ConnectionArg>) -> ToolResult {
        let config = self.config()?;
        let connections = config
            .load_connections()
            .map_err(|e| format!("Failed to load connections: {e}"))?;
        let connection = find_connection(&connections, &args.name).map_err(|e| e.to_string())?;
        let settings = config
            .load_settings()
            .map_err(|e| format!("Failed to load settings: {e}"))?;
        json_text(&super::monitor::metrics_json(
            connection,
            &settings.monitoring,
        ))
    }
}

#[expect(
    clippy::unused_async_trait_impl,
    reason = "rmcp's tool_handler macro generates the async trait methods"
)]
#[tool_handler(router = self.tool_router)]
impl ServerHandler for RustConnMcp {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("rustconn", env!("CARGO_PKG_VERSION")))
            .with_instructions(INSTRUCTIONS)
    }
}

/// `test_connection`, run on a blocking thread with `handle` driving the
/// probes.
fn run_test(
    config: &ConfigManager,
    args: &TestArgs,
    handle: &tokio::runtime::Handle,
) -> ToolResult {
    let (connections, groups) = RustConnMcp::load(config)?;
    let settings = config.load_settings().unwrap_or_default();
    let ctx = TestContext {
        connections: &connections,
        groups: &groups,
        network: &settings.network,
    };
    let timeout = args
        .timeout_secs
        .unwrap_or(DEFAULT_TEST_TIMEOUT_SECS)
        .clamp(1, MAX_TEST_TIMEOUT_SECS);
    let tester = ConnectionTester::with_timeout(Duration::from_secs(timeout));

    match (args.name.as_deref(), args.group.as_deref()) {
        (Some(_), Some(_)) => Err("Give either name or group, not both".to_string()),
        (None, None) => Err("Give a connection name, \"all\", or a group".to_string()),
        (None, Some(group)) => {
            let members = super::test::group_members(&connections, &groups, group, args.recursive)
                .map_err(|e| e.to_string())?;
            let summary = handle.block_on(tester.test_batch_in(&members, &ctx));
            json_text(&super::test::batch_json(&summary))
        }
        (Some(name), None) if name.eq_ignore_ascii_case("all") => {
            let summary = handle.block_on(tester.test_batch_in(&connections, &ctx));
            json_text(&super::test::batch_json(&summary))
        }
        (Some(name), None) => {
            let connection = find_connection(&connections, name).map_err(|e| e.to_string())?;
            let result = handle.block_on(tester.test_connection_in(connection, &ctx));
            serde_json::to_string(&result).map_err(|e| format!("JSON serialization failed: {e}"))
        }
    }
}

/// The groups as `list_groups` returns them: a flat list whose `parent` names
/// the parent group, with the number of connections directly in each.
fn groups_json(groups: &[ConnectionGroup], connections: &[Connection]) -> serde_json::Value {
    let rows: Vec<serde_json::Value> = groups
        .iter()
        .map(|group| {
            let parent = group
                .parent_id
                .and_then(|id| groups.iter().find(|g| g.id == id))
                .map(|g| g.name.clone());
            let count = connections
                .iter()
                .filter(|c| c.group_id == Some(group.id))
                .count();
            serde_json::json!({
                "id": group.id.to_string(),
                "name": group.name,
                "parent_id": group.parent_id.map(|id| id.to_string()),
                "parent": parent,
                "description": group.description,
                "connections": count,
            })
        })
        .collect();
    serde_json::Value::Array(rows)
}

/// `rustconn-cli mcp`: serves the tools on stdin/stdout until the client
/// closes the stream.
///
/// # Errors
///
/// [`CliError::Io`] when the runtime cannot start or the transport fails.
pub(super) fn cmd_mcp(config_path: Option<&Path>) -> Result<(), CliError> {
    let server = RustConnMcp::new(config_path.map(Path::to_path_buf));
    let runtime = tokio::runtime::Runtime::new()?;
    runtime.block_on(async move {
        server
            .serve(rmcp::transport::stdio())
            .await
            .map_err(|e| CliError::Io(std::io::Error::other(e.to_string())))?
            .waiting()
            .await
            .map_err(|e| CliError::Io(std::io::Error::other(e.to_string())))?;
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn group(name: &str, parent: Option<uuid::Uuid>) -> ConnectionGroup {
        let mut group = ConnectionGroup::new(name.to_string());
        group.parent_id = parent;
        group
    }

    #[test]
    fn every_tool_only_reads() {
        let tools = RustConnMcp::tool_router().list_all();
        let mut names: Vec<&str> = tools.iter().map(|t| t.name.as_ref()).collect();
        names.sort_unstable();
        assert_eq!(
            names,
            [
                "list_connections",
                "list_groups",
                "monitoring_settings",
                "show_connection",
                "test_connection"
            ]
        );
        for tool in &tools {
            let read_only = tool.annotations.as_ref().and_then(|a| a.read_only_hint);
            assert_eq!(read_only, Some(true), "{} must be read-only", tool.name);
        }
    }

    #[test]
    fn groups_name_their_parent_and_count_their_own_connections() {
        let lab = group("Lab", None);
        let web = group("Web", Some(lab.id));
        let mut in_web = Connection::new_ssh("web".to_string(), "192.0.2.1".to_string(), 22);
        in_web.group_id = Some(web.id);
        let json = groups_json(&[lab, web], &[in_web]);
        assert_eq!(json[0]["parent"], serde_json::Value::Null);
        assert_eq!(json[0]["connections"], 0);
        assert_eq!(json[1]["parent"], "Lab");
        assert_eq!(json[1]["connections"], 1);
    }

    #[test]
    fn test_connection_wants_exactly_one_target() {
        let dir = tempfile::tempdir().expect("temp dir");
        let config = ConfigManager::with_config_dir(dir.path().to_path_buf());
        let runtime = tokio::runtime::Runtime::new().expect("runtime");
        let handle = runtime.handle().clone();
        let neither = TestArgs::default();
        assert!(run_test(&config, &neither, &handle).is_err());
        let both = TestArgs {
            name: Some("a".to_string()),
            group: Some("b".to_string()),
            ..TestArgs::default()
        };
        assert!(run_test(&config, &both, &handle).is_err());
        let all = TestArgs {
            name: Some("all".to_string()),
            ..TestArgs::default()
        };
        let summary = run_test(&config, &all, &handle).expect("empty config tests fine");
        assert!(summary.contains("\"total\":0"), "{summary}");
    }
}
