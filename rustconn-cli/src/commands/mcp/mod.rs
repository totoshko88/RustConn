//! `rustconn-cli mcp`: a Model Context Protocol server on stdio.
//!
//! An AI assistant starts it as a local MCP server and calls its tools to read
//! the connection list. The read tools return the JSON the matching CLI
//! command prints with `--format json`, so the two never drift apart. Nothing
//! returned carries a secret: passwords live in the secret backends and a
//! connection only names where its password comes from.
//!
//! Two actions exist only when the user starts the server with them:
//! `run_command` with `--allow-run` (on the connections and groups named
//! there) and `open_connection` with `--allow-open`. Each asks the user
//! through the client first (see [`confirm`]) unless `--no-confirm` is given.
//!
//! stdout is the protocol channel. Nothing here may print to it; logging goes
//! to stderr, as `main` sets it up.

use std::path::{Path, PathBuf};
use std::time::Duration;

mod actions;
mod confirm;
mod wait;

use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::tool::{InputResponses as Answers, RequestState};
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{
    CallToolResponse, CallToolResult, ContentBlock, Implementation, ServerCapabilities,
    ServerConfig,
};
use rmcp::service::{RequestContext, RoleServer};
use rmcp::{ErrorData, ServerHandler, ServiceExt, tool, tool_handler, tool_router};
use rustconn_core::config::ConfigManager;
use rustconn_core::models::{Connection, ConnectionGroup};
use rustconn_core::terminal_share;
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

/// Arguments of `read_terminal`.
#[derive(Debug, Deserialize, JsonSchema)]
struct ReadTerminalArgs {
    /// The shared terminal's id, or its tab name.
    session: String,
    /// How many of its last lines, 200 if left out, at most 5000.
    lines: Option<u32>,
}

/// Arguments of `send_input`.
#[derive(Debug, Deserialize, JsonSchema)]
struct SendInputArgs {
    /// The shared terminal's id, or its tab name.
    session: String,
    /// What to type. Control characters are typed as they are: "\u0003" is
    /// Ctrl+C, "\u0004" Ctrl+D, "\u001b" Escape.
    text: String,
    /// Press Enter after the text; true if left out.
    enter: Option<bool>,
    /// The longest wait, in milliseconds, for the command to finish before
    /// reading the terminal back: 10000 if left out, at most 60000. It returns
    /// sooner when the prompt is back, when a program asks something, or after
    /// 2 seconds without output. 0 returns at once without reading.
    wait_ms: Option<u32>,
}

/// Lines `send_input` reads back after typing.
const SEND_READ_BACK_LINES: u32 = 40;

/// Arguments of `run_command`.
#[derive(Debug, Deserialize, JsonSchema)]
struct RunArgs {
    /// The shell command, run with bash on each host.
    command: String,
    /// Connections to run it on, by name or UUID.
    #[serde(default)]
    connections: Vec<String>,
    /// Groups to run it on: every SSH connection in them and their sub-groups.
    #[serde(default)]
    groups: Vec<String>,
    /// Seconds the command may run on each host, 60 if left out, at most 600.
    timeout_secs: Option<u64>,
}

/// What the user allowed when starting the server.
#[derive(Clone, Debug, Default)]
pub(super) struct McpOptions {
    /// `--allow-run`: connections and groups `run_command` may run on.
    pub allow_run: Vec<String>,
    /// `--allow-open`: `open_connection` is offered.
    pub allow_open: bool,
    /// `--allow-terminals`: `list_shared_terminals` and `read_terminal` are
    /// offered. They see only the tabs the user shared in the window.
    pub allow_terminals: bool,
    /// `--no-confirm`: act without asking; the client's own approval of each
    /// tool call is then the only check.
    pub no_confirm: bool,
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
    options: McpOptions,
    pending: confirm::Pending,
    tool_router: ToolRouter<Self>,
}

/// A tool's answer: compact JSON, or the error the CLI would print.
type ToolResult = Result<String, String>;

fn json_text(value: &serde_json::Value) -> ToolResult {
    serde_json::to_string(value).map_err(|e| format!("JSON serialization failed: {e}"))
}

#[tool_router]
impl RustConnMcp {
    fn new(config_path: Option<PathBuf>, options: McpOptions) -> Self {
        let mut tool_router = Self::tool_router();
        // An action the user did not allow is not offered at all, so it costs
        // the assistant no context and cannot be called.
        if options.allow_run.is_empty() {
            tool_router.remove_route("run_command");
        }
        if !options.allow_open {
            tool_router.remove_route("open_connection");
        }
        if !options.allow_terminals {
            tool_router.remove_route("list_shared_terminals");
            tool_router.remove_route("read_terminal");
            tool_router.remove_route("send_input");
        }
        Self {
            config_path,
            options,
            pending: confirm::Pending::default(),
            tool_router,
        }
    }

    /// Asks the user, unless `--no-confirm`; `None` means go ahead.
    ///
    /// The RustConn window asks first, in a dialog of its own, so it does not
    /// depend on the MCP client showing a question. Only when no window runs
    /// does the client ask, if it can.
    async fn confirm(
        &self,
        context: &RequestContext<RoleServer>,
        state: Option<String>,
        answers: Option<&rmcp::model::InputResponses>,
        question: String,
        what: String,
        action: terminal_share::ConfirmAction,
    ) -> Option<CallToolResponse> {
        if self.options.no_confirm {
            return None;
        }
        // A client already answering a question of its own goes on with it.
        if answers.is_none() {
            match self
                .window_answer(terminal_share::Request::Confirm { action })
                .await
            {
                Ok(terminal_share::Response::Answer { allowed: true }) => return None,
                Ok(terminal_share::Response::Answer { allowed: false }) => {
                    return Some(failure(
                        "The user did not allow it in the RustConn window".to_string(),
                    ));
                }
                Ok(other) => {
                    return Some(failure(format!(
                        "RustConn answered something unexpected: {other:?}"
                    )));
                }
                Err(WindowError::NotRunning) => {}
                Err(WindowError::Failed(e)) => {
                    return Some(failure(format!("Could not ask the user in RustConn: {e}")));
                }
            }
        }
        match confirm::decide(&self.pending, context, state, answers, question, what).await {
            confirm::Decision::Go => None,
            confirm::Decision::Ask(input) => Some(input.into()),
            confirm::Decision::Refused(why) => Some(failure(why)),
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

    /// Runs a command on SSH hosts the user allowed.
    #[tool(
        description = "Run a shell command (bash) on SSH connections or groups the user \
                       allowed, after the user confirms. Returns each host's stdout, \
                       stderr and outcome. Host keys must already be known.",
        annotations(
            read_only_hint = false,
            destructive_hint = true,
            idempotent_hint = false,
            open_world_hint = true
        )
    )]
    async fn run_command(
        &self,
        Parameters(args): Parameters<RunArgs>,
        RequestState(state): RequestState,
        Answers(answers): Answers,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let config = match self.config() {
            Ok(config) => config,
            Err(e) => return Ok(failure(e)),
        };
        let plan = match actions::plan_run(
            &config,
            &self.options.allow_run,
            &args.command,
            &args.connections,
            &args.groups,
        ) {
            Ok(plan) => plan,
            Err(e) => return Ok(failure(e)),
        };
        let question = format!(
            "Run this command on {}?\n\n{}",
            plan.host_names().join(", "),
            args.command
        );
        let what = plan.fingerprint(&args.command);
        let action = terminal_share::ConfirmAction::Run {
            command: args.command.clone(),
            hosts: plan.host_names().into_iter().map(str::to_string).collect(),
        };
        if let Some(stop) = self
            .confirm(&context, state, answers.as_ref(), question, what, action)
            .await
        {
            return Ok(stop);
        }
        let timeout = Duration::from_secs(
            args.timeout_secs
                .unwrap_or(actions::DEFAULT_RUN_TIMEOUT_SECS)
                .clamp(1, actions::MAX_RUN_TIMEOUT_SECS),
        );
        let command = args.command;
        let result =
            tokio::task::spawn_blocking(move || actions::execute(&plan, &command, timeout)).await;
        Ok(match result {
            Ok(json) => success(json.to_string()),
            Err(e) => failure(format!("The run did not finish: {e}")),
        })
    }

    /// Opens a connection in the RustConn window.
    #[tool(
        description = "Open a connection in the RustConn window, as double-clicking it \
                       would, after the user confirms. RustConn fetches the credentials \
                       itself; nothing about the session comes back.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = false,
            open_world_hint = true
        )
    )]
    async fn open_connection(
        &self,
        Parameters(args): Parameters<ConnectionArg>,
        RequestState(state): RequestState,
        Answers(answers): Answers,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let connections = match self.config().and_then(|config| Self::load(&config)) {
            Ok((connections, _)) => connections,
            Err(e) => return Ok(failure(e)),
        };
        let connection = match find_connection(&connections, &args.name) {
            Ok(connection) => connection,
            Err(e) => return Ok(failure(e.to_string())),
        };
        let question = format!(
            "Open \u{201c}{}\u{201d} ({} {}) in RustConn?",
            connection.name,
            connection.protocol.as_str(),
            connection.host
        );
        let what = format!("open\u{0}{}", connection.id);
        let action = terminal_share::ConfirmAction::Open {
            name: connection.name.clone(),
            detail: format!("{} {}", connection.protocol.as_str(), connection.host),
        };
        if let Some(stop) = self
            .confirm(&context, state, answers.as_ref(), question, what, action)
            .await
        {
            return Ok(stop);
        }
        Ok(
            match actions::open_in_gui(connection, self.config_path.as_deref()) {
                Ok(()) => success(format!("Asked RustConn to open {}", connection.name)),
                Err(e) => failure(e),
            },
        )
    }

    /// Lists the terminal tabs the user shared.
    #[tool(
        description = "List the terminal tabs the user shared with AI assistants in the \
                       RustConn window (tab menu \u{2192} Share with AI Assistant): id, \
                       name and protocol. Other tabs are never visible.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn list_shared_terminals(&self) -> ToolResult {
        self.ask_window(terminal_share::Request::List).await
    }

    /// Reads the last lines of a shared terminal.
    #[tool(
        description = "Read the last lines (scrollback included) of a terminal tab the \
                       user shared with AI assistants, by its id or tab name.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn read_terminal(&self, Parameters(args): Parameters<ReadTerminalArgs>) -> ToolResult {
        self.ask_window(terminal_share::Request::Read {
            session: args.session,
            lines: args.lines,
        })
        .await
    }

    /// Types into a terminal the user shared with Read and Write.
    #[tool(
        description = "Type text into a terminal tab the user shared with AI assistants \
                       with Read and Write, as if the user typed it, then wait for the \
                       command and return the terminal's last lines with state: finished \
                       (the prompt is back), waiting_for_input (a program asks something) \
                       or running (still going after wait_ms, or silent for 2 seconds; \
                       it is never waited on longer). Enter is pressed after the text \
                       unless enter is false. Whatever runs in the tab gets the \
                       keystrokes: a shell runs the command, an editor or a prompt takes \
                       them as input. Read the terminal first to see what is running. The \
                       first time, RustConn asks the user. A tab shared read-only refuses.",
        annotations(
            read_only_hint = false,
            destructive_hint = true,
            idempotent_hint = false,
            open_world_hint = true
        )
    )]
    async fn send_input(&self, Parameters(args): Parameters<SendInputArgs>) -> ToolResult {
        let mut text = args.text;
        if args.enter.unwrap_or(true) {
            text.push('\r');
        }
        let limit = args
            .wait_ms
            .map_or(wait::DEFAULT_WAIT, |ms| {
                Duration::from_millis(u64::from(ms))
            })
            .min(wait::MAX_WAIT);
        let read_back = || terminal_share::Request::Read {
            session: args.session.clone(),
            lines: Some(SEND_READ_BACK_LINES),
        };
        // What the screen showed before, to tell the command's output from it.
        let before = match self.window_answer(read_back()).await {
            Ok(terminal_share::Response::Text { text, .. }) => Some(text),
            _ => None,
        };
        let sent = self
            .ask_window(terminal_share::Request::Send {
                session: args.session.clone(),
                text,
            })
            .await?;
        if limit.is_zero() {
            return Ok(sent);
        }

        // The user may take a while to allow typing; the wait starts now.
        let started = tokio::time::Instant::now();
        let mut last = before;
        let mut changed = false;
        let mut last_change = started;
        loop {
            tokio::time::sleep(wait::POLL).await;
            let answer = self
                .window_answer(read_back())
                .await
                .map_err(|e| e.to_string())?;
            let terminal_share::Response::Text {
                terminal,
                text,
                lines,
            } = answer
            else {
                return Err(window_error(answer));
            };
            if last.as_deref() != Some(text.as_str()) {
                changed = true;
                last_change = tokio::time::Instant::now();
                last = Some(text.clone());
            }
            if let Some(progress) = wait::verdict(
                &text,
                changed,
                last_change.elapsed(),
                started.elapsed(),
                limit,
            ) {
                let mut answer = serde_json::json!({
                    "terminal": terminal,
                    "state": progress,
                    "waited_ms": u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
                    "lines": lines,
                    "text": text,
                });
                if let Some(hint) = progress.hint() {
                    answer["hint"] = serde_json::Value::from(hint);
                }
                return json_text(&answer);
            }
        }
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
            .with_instructions(self.instructions())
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

impl RustConnMcp {
    /// Sends `request` to the RustConn window of this configuration and
    /// returns its answer.
    async fn window_answer(
        &self,
        request: terminal_share::Request,
    ) -> Result<terminal_share::Response, WindowError> {
        let config_dir = self
            .config_path
            .clone()
            .or_else(rustconn_core::config::config_dir_override);
        tokio::task::spawn_blocking(move || {
            let path = terminal_share::socket_path(config_dir.as_deref())?;
            terminal_share::request(&path, &request)
        })
        .await
        .map_err(|e| WindowError::Failed(format!("The request did not finish: {e}")))?
        .map_err(|e| match e {
            terminal_share::ShareError::NotServing => WindowError::NotRunning,
            other => WindowError::Failed(other.to_string()),
        })
    }

    /// Sends `request` to the RustConn window of this configuration and
    /// returns its answer as JSON, or its error.
    async fn ask_window(&self, request: terminal_share::Request) -> ToolResult {
        match self
            .window_answer(request)
            .await
            .map_err(|e| e.to_string())?
        {
            terminal_share::Response::Error { message } => Err(message),
            other => {
                serde_json::to_string(&other).map_err(|e| format!("JSON serialization failed: {e}"))
            }
        }
    }

    /// The server's instructions, with the actions the user allowed.
    fn instructions(&self) -> String {
        let mut text = INSTRUCTIONS.to_string();
        if !self.options.allow_run.is_empty() {
            text.push_str(" run_command may run on: ");
            text.push_str(&self.options.allow_run.join(", "));
            text.push('.');
        }
        if self.options.allow_terminals {
            text.push_str(
                " read_terminal sees only the terminal tabs the user shared in the RustConn \
                 window; send_input types only into the ones shared with Read and Write \
                 (writable in list_shared_terminals), and the first time RustConn asks the \
                 user. The user sees what is typed, as it is typed, and RustConn keeps a \
                 record of it.",
            );
        }
        if !self.options.no_confirm
            && (self.options.allow_open || !self.options.allow_run.is_empty())
        {
            text.push_str(
                " Every action asks the user to confirm it first, in the RustConn window \
                 when it runs.",
            );
        }
        text
    }
}

/// Why the RustConn window gave no answer.
#[derive(Debug)]
enum WindowError {
    /// No RustConn window runs for this configuration.
    NotRunning,
    /// It runs, but the request failed.
    Failed(String),
}

impl std::fmt::Display for WindowError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotRunning => f.write_str(&terminal_share::ShareError::NotServing.to_string()),
            Self::Failed(message) => f.write_str(message),
        }
    }
}

/// The message of an answer that is not the one asked for.
fn window_error(answer: terminal_share::Response) -> String {
    match answer {
        terminal_share::Response::Error { message } => message,
        other => format!("RustConn answered something unexpected: {other:?}"),
    }
}

fn success(text: String) -> CallToolResponse {
    CallToolResult::success(vec![ContentBlock::text(text)]).into()
}

fn failure(text: String) -> CallToolResponse {
    CallToolResult::error(vec![ContentBlock::text(text)]).into()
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
pub(super) fn cmd_mcp(config_path: Option<&Path>, options: McpOptions) -> Result<(), CliError> {
    let server = RustConnMcp::new(config_path.map(Path::to_path_buf), options);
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
        let server = RustConnMcp::new(None, McpOptions::default());
        let tools = server.tool_router.list_all();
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
    fn allow_terminals_offers_reading_and_typing() {
        let options = McpOptions {
            allow_terminals: true,
            ..McpOptions::default()
        };
        let server = RustConnMcp::new(None, options);
        let names: Vec<String> = server
            .tool_router
            .list_all()
            .iter()
            .map(|t| t.name.to_string())
            .collect();
        for tool in ["list_shared_terminals", "read_terminal", "send_input"] {
            assert!(names.iter().any(|n| n == tool), "{tool} missing");
        }
        let send = server
            .tool_router
            .list_all()
            .into_iter()
            .find(|t| t.name == "send_input")
            .expect("send_input");
        let hints = send.annotations.expect("annotations");
        assert_eq!(hints.read_only_hint, Some(false));
        assert_eq!(hints.destructive_hint, Some(true));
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
