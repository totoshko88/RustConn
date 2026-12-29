//! Integration tests for rustconn-cli
//!
//! These tests verify the CLI commands work correctly end-to-end,
//! including list, add, export, import, and error handling.

#![allow(
    clippy::uninlined_format_args,
    reason = "module-wide override for legacy code; refactored case by case"
)]

use std::process::{Command, Output};

use tempfile::TempDir;

/// Helper to run the CLI with given arguments
///
/// Without `config_dir` the run gets an empty configuration directory of its
/// own, so it reads nothing of the user's either.
fn run_cli(args: &[&str], config_dir: Option<&std::path::Path>) -> Output {
    let output = if let Some(dir) = config_dir {
        cli_command(args, dir).output()
    } else {
        let scratch = TempDir::new().expect("Failed to create temp dir");
        cli_command(args, scratch.path()).output()
    };
    output.expect("Failed to execute CLI")
}

/// Runs the CLI with `input` on its stdin.
fn run_cli_with_stdin(args: &[&str], config_dir: &std::path::Path, input: &str) -> Output {
    use std::io::Write;
    use std::process::Stdio;

    let mut child = cli_command(args, config_dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn CLI");
    child
        .stdin
        .take()
        .expect("stdin")
        .write_all(input.as_bytes())
        .expect("write stdin");
    child.wait_with_output().expect("CLI output")
}

/// The CLI with `args`, kept away from the user's keyring and RustConn data.
///
/// Every test starts the CLI through here, which
/// `the_cli_is_started_only_through_cli_command` holds. `config_dir` is the
/// configuration directory, and the process gets a home of its own under it,
/// so what the CLI writes outside the configuration (the encrypted credential
/// file and its machine key) stays in the test's temporary directory too.
///
/// A configuration that names no secret backend gets the platform default, the
/// system keyring. On macOS that is the user's login Keychain: the
/// `add --password-stdin` test stored a real item there, and the Keychain asks
/// again for every newly built binary, so a later run waited at a permission
/// dialog until someone answered it. So a configuration that selects the
/// keyring is switched to the encrypted file before the CLI starts, and a
/// `--backend` naming the keyring fails the test. The session bus address names
/// a socket that does not exist, which keeps the Secret Service out of reach on
/// Linux whatever the CLI selects.
fn cli_command(args: &[&str], config_dir: &std::path::Path) -> Command {
    assert!(
        !names_the_keyring(args),
        "{args:?}: a test must not use the system keyring backend"
    );
    keep_secrets_off_the_keyring(config_dir);

    let home = isolated_home(config_dir);
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_rustconn-cli"));
    cmd.args(args)
        .env("RUSTCONN_CONFIG_DIR", config_dir)
        .env("HOME", &home)
        .env("XDG_DATA_HOME", home.join(".local").join("share"))
        .env(
            "DBUS_SESSION_BUS_ADDRESS",
            format!("unix:path={}", home.join("no-session-bus").display()),
        )
        // A `RUST_LOG` left in the developer's shell overrides `-v`/`-q` and
        // turns on log lines the tests assert are absent (a release run in a
        // terminal that had `RUST_LOG=rustconn=debug` exported failed
        // `export_sums_up_what_it_skipped`).
        .env_remove("RUST_LOG");
    cmd
}

/// Switches the settings in `config_dir` to the encrypted file when they
/// select the system keyring, as the platform default does.
fn keep_secrets_off_the_keyring(config_dir: &std::path::Path) {
    use rustconn_core::config::{ConfigManager, SecretBackendType};

    let manager = ConfigManager::with_config_dir(config_dir.to_path_buf());
    let mut settings = manager.load_settings().expect("load the test's settings");
    if matches!(
        settings.secrets.preferred_backend,
        SecretBackendType::LibSecret | SecretBackendType::MacOsKeychain
    ) {
        settings.secrets.preferred_backend = SecretBackendType::EncryptedFile;
        manager
            .save_settings(&settings)
            .expect("save the test's settings");
    }
}

/// Whether `args` select the system keyring with `--backend` or `-b`.
fn names_the_keyring(args: &[&str]) -> bool {
    let keyring = |value: &str| {
        value.eq_ignore_ascii_case("keyring") || value.eq_ignore_ascii_case("libsecret")
    };
    args.iter().enumerate().any(|(i, arg)| match *arg {
        "--backend" | "-b" => args.get(i + 1).copied().is_some_and(keyring),
        _ => arg.strip_prefix("--backend=").is_some_and(keyring),
    })
}

/// The home directory `cli_command` gives the CLI.
fn isolated_home(config_dir: &std::path::Path) -> std::path::PathBuf {
    config_dir.join("home")
}

/// The CLI's data directory under [`isolated_home`], where the encrypted
/// credential file lives: `dirs::data_dir()` of that home.
fn isolated_data_dir(config_dir: &std::path::Path) -> std::path::PathBuf {
    let home = isolated_home(config_dir);
    if cfg!(target_os = "macos") {
        home.join("Library").join("Application Support")
    } else {
        home.join(".local").join("share")
    }
}

/// Helper to get stdout as string
fn stdout_str(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).to_string()
}

/// Helper to get stderr as string
fn stderr_str(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).to_string()
}

/// The binary is named in one place, `cli_command`. A test that started it any
/// other way would get the platform's secret backend, the system keyring, and
/// on macOS wait at a Keychain dialog instead of failing.
#[test]
fn the_cli_is_started_only_through_cli_command() {
    let source = include_str!("integration_tests.rs");
    let binary = concat!("CARGO_BIN_EXE", "_rustconn-cli");
    assert_eq!(
        source.matches(binary).count(),
        1,
        "start the CLI with cli_command(), which keeps it off the system keyring"
    );
}

// ============================================================================
// Help Command Tests
// ============================================================================

#[test]
fn test_help_command() {
    let output = run_cli(&["--help"], None);

    assert!(output.status.success(), "Help command should succeed");

    let stdout = stdout_str(&output);
    assert!(
        stdout.contains("rustconn-cli"),
        "Help should mention program name"
    );
    assert!(stdout.contains("list"), "Help should mention list command");
    assert!(stdout.contains("add"), "Help should mention add command");
    assert!(
        stdout.contains("export"),
        "Help should mention export command"
    );
    assert!(
        stdout.contains("import"),
        "Help should mention import command"
    );
    assert!(stdout.contains("test"), "Help should mention test command");
}

#[test]
fn test_list_help() {
    let output = run_cli(&["list", "--help"], None);

    assert!(output.status.success(), "List help should succeed");

    let stdout = stdout_str(&output);
    assert!(
        stdout.contains("format"),
        "List help should mention format option"
    );
    assert!(
        stdout.contains("protocol"),
        "List help should mention protocol filter"
    );
}

#[test]
fn test_add_help() {
    let output = run_cli(&["add", "--help"], None);

    assert!(output.status.success(), "Add help should succeed");

    let stdout = stdout_str(&output);
    assert!(
        stdout.contains("name"),
        "Add help should mention name option"
    );
    assert!(
        stdout.contains("host"),
        "Add help should mention host option"
    );
    assert!(
        stdout.contains("port"),
        "Add help should mention port option"
    );
    assert!(
        stdout.contains("protocol"),
        "Add help should mention protocol option"
    );
}

#[test]
fn test_export_help() {
    let output = run_cli(&["export", "--help"], None);

    assert!(output.status.success(), "Export help should succeed");

    let stdout = stdout_str(&output);
    assert!(
        stdout.contains("format"),
        "Export help should mention format option"
    );
    assert!(
        stdout.contains("output"),
        "Export help should mention output option"
    );
}

#[test]
fn test_import_help() {
    let output = run_cli(&["import", "--help"], None);

    assert!(output.status.success(), "Import help should succeed");

    let stdout = stdout_str(&output);
    assert!(
        stdout.contains("format"),
        "Import help should mention format option"
    );
}

// ============================================================================
// List Command Tests
// ============================================================================

#[test]
fn test_list_empty() {
    let temp_dir = TempDir::new().expect("Failed to create temp dir");

    let output = run_cli(&["list"], Some(temp_dir.path()));

    // Should succeed even with no connections
    assert!(
        output.status.success(),
        "List should succeed with empty config"
    );

    let stdout = stdout_str(&output);
    // When stdout is not a terminal, effective format falls back to JSON,
    // so an empty list may render as "[]".
    assert!(
        stdout.contains("No connections found")
            || stdout.is_empty()
            || stdout.contains("NAME")
            || stdout.trim() == "[]",
        "Should show empty message or header. Got: {stdout}"
    );
}

#[test]
fn test_list_json_format() {
    let temp_dir = TempDir::new().expect("Failed to create temp dir");

    let output = run_cli(&["list", "--format", "json"], Some(temp_dir.path()));

    assert!(output.status.success(), "List JSON should succeed");

    let stdout = stdout_str(&output);
    // Empty list should be valid JSON (empty array)
    assert!(
        stdout.trim().is_empty() || stdout.contains('['),
        "JSON output should be valid. Got: {stdout}"
    );
}

#[test]
fn test_list_csv_format() {
    let temp_dir = TempDir::new().expect("Failed to create temp dir");

    let output = run_cli(&["list", "--format", "csv"], Some(temp_dir.path()));

    assert!(output.status.success(), "List CSV should succeed");

    let stdout = stdout_str(&output);
    // CSV should have header even if empty
    if !stdout.is_empty() {
        assert!(
            stdout.contains("name,host,port,protocol") || stdout.contains("No connections"),
            "CSV should have header or empty message. Got: {stdout}"
        );
    }
}

// ============================================================================
// Feature-gated command tests
// ============================================================================

#[cfg(feature = "client-launch")]
#[test]
fn test_connect_present_in_help() {
    let output = run_cli(&["--help"], None);
    assert!(output.status.success());
    let stdout = stdout_str(&output);
    assert!(
        stdout.contains("connect"),
        "Help should mention connect command when client-launch is enabled"
    );
}

#[cfg(feature = "client-launch")]
#[test]
fn test_connect_nonexistent() {
    let temp_dir = TempDir::new().expect("Failed to create temp dir");

    let output = run_cli(&["connect", "nonexistent"], Some(temp_dir.path()));

    assert!(
        !output.status.success(),
        "Connect to nonexistent should fail"
    );

    let exit_code = output.status.code().unwrap_or(-1);
    assert!(
        exit_code == 1 || exit_code == 2,
        "Exit code should be 1 or 2 for connection error. Got: {exit_code}"
    );

    let stderr = stderr_str(&output);
    assert!(
        stderr.contains("not found")
            || stderr.contains("Error")
            || stderr.contains("No connections"),
        "Should show error message. Got: {stderr}"
    );
}

#[cfg(not(feature = "client-launch"))]
#[test]
fn test_connect_absent_from_help() {
    let output = run_cli(&["--help"], None);
    assert!(output.status.success());
    let stdout = stdout_str(&output);
    // Check that "connect" does not appear as a standalone subcommand name.
    // It may appear inside other descriptions (e.g. "Test connectivity").
    let has_connect_subcommand = stdout.lines().any(|line| {
        let trimmed = line.trim_start();
        trimmed.starts_with("connect ") || trimmed == "connect"
    });
    assert!(
        !has_connect_subcommand,
        "Help should NOT list connect as a subcommand when client-launch is disabled"
    );
}

#[cfg(any(feature = "secret-management", feature = "keepass-verify"))]
#[test]
fn test_secret_present_in_help() {
    let output = run_cli(&["--help"], None);
    assert!(output.status.success());
    let stdout = stdout_str(&output);
    assert!(
        stdout.contains("secret"),
        "Help should mention secret command when secret-management or keepass-verify is enabled"
    );
}

#[cfg(not(any(feature = "secret-management", feature = "keepass-verify")))]
#[test]
fn test_secret_absent_from_help() {
    let output = run_cli(&["--help"], None);
    assert!(output.status.success());
    let stdout = stdout_str(&output);
    assert!(
        !stdout.contains("secret"),
        "Help should NOT mention secret command when neither secret-management nor keepass-verify is enabled. Got: {stdout}"
    );
}

// ============================================================================
// Error Handling Tests
// ============================================================================

#[test]
fn test_import_nonexistent_file() {
    let temp_dir = TempDir::new().expect("Failed to create temp dir");

    let output = run_cli(
        &["import", "--format", "ssh-config", "/nonexistent/file"],
        Some(temp_dir.path()),
    );

    // Should fail with exit code 1 (general error)
    assert!(
        !output.status.success(),
        "Import nonexistent file should fail"
    );

    let exit_code = output.status.code().unwrap_or(-1);
    assert_eq!(exit_code, 1, "Exit code should be 1 for import error");

    let stderr = stderr_str(&output);
    assert!(
        stderr.contains("not found") || stderr.contains("Error") || stderr.contains("No such file"),
        "Should show file not found error. Got: {stderr}"
    );
}

#[test]
fn test_export_invalid_format() {
    let temp_dir = TempDir::new().expect("Failed to create temp dir");
    let output_path = temp_dir.path().join("output.txt");

    let output = run_cli(
        &[
            "export",
            "--format",
            "invalid",
            "--output",
            output_path.to_str().unwrap(),
        ],
        Some(temp_dir.path()),
    );

    // Should fail due to invalid format
    assert!(
        !output.status.success(),
        "Export with invalid format should fail"
    );

    let stderr = stderr_str(&output);
    assert!(
        stderr.contains("invalid") || stderr.contains("error") || stderr.contains("Invalid"),
        "Should show invalid format error. Got: {}",
        stderr
    );
}

// ============================================================================
// Native export data-preservation (templates / clusters / variables / snippets)
// ============================================================================

/// Regression guard: `export --format native` used to pass empty vecs for
/// templates, clusters, variables and snippets, so a CLI native export silently
/// dropped all four even though the format (and the GUI export) preserve them.
/// Seed a config with one of each, export through the real binary, read the
/// `.rcn` back, and assert every collection survived.
#[test]
fn native_export_preserves_templates_clusters_variables_snippets() {
    use rustconn_core::cluster::Cluster;
    use rustconn_core::config::ConfigManager;
    use rustconn_core::export::NativeExport;
    use rustconn_core::models::{ConnectionTemplate, Snippet};
    use rustconn_core::variables::Variable;

    let temp_dir = TempDir::new().expect("Failed to create temp dir");
    let config_dir = temp_dir.path();

    // Seed the config dir the CLI will read via RUSTCONN_CONFIG_DIR.
    let manager = ConfigManager::with_config_dir(config_dir.to_path_buf());
    manager
        .save_templates(&[ConnectionTemplate::new_ssh("Edge Router".to_string())])
        .expect("save templates");
    manager
        .save_clusters(&[Cluster::new("DC Fleet".to_string())])
        .expect("save clusters");
    manager
        .save_variables(&[Variable::new("region", "eu-central-1")])
        .expect("save variables");
    manager
        .save_snippets(&[Snippet::new(
            "Tail syslog".to_string(),
            "tail -f /var/log/syslog".to_string(),
        )])
        .expect("save snippets");

    let output_path = config_dir.join("export.rcn");
    let out = run_cli(
        &[
            "export",
            "--format",
            "native",
            "--output",
            output_path.to_str().unwrap(),
        ],
        Some(config_dir),
    );
    assert!(
        out.status.success(),
        "native export should succeed. stderr: {}",
        stderr_str(&out)
    );

    // Read the archive back and assert the four collections survived.
    let export = NativeExport::from_file(&output_path).expect("parse exported .rcn");
    assert_eq!(
        export.templates.len(),
        1,
        "templates must survive native CLI export"
    );
    assert_eq!(export.templates[0].name, "Edge Router");
    assert_eq!(
        export.clusters.len(),
        1,
        "clusters must survive native CLI export"
    );
    assert_eq!(export.clusters[0].name, "DC Fleet");
    assert_eq!(
        export.variables.len(),
        1,
        "variables must survive native CLI export"
    );
    assert_eq!(export.variables[0].name, "region");
    assert_eq!(
        export.snippets.len(),
        1,
        "snippets must survive native CLI export"
    );
    assert_eq!(export.snippets[0].name, "Tail syslog");
}

// ============================================================================
// Add Command Tests
// ============================================================================
#[test]
fn test_add_missing_required_args() {
    let temp_dir = TempDir::new().expect("Failed to create temp dir");

    // Missing --host
    let output = run_cli(&["add", "--name", "test"], Some(temp_dir.path()));

    assert!(!output.status.success(), "Add without host should fail");

    let stderr = stderr_str(&output);
    assert!(
        stderr.contains("host") || stderr.contains("required") || stderr.contains("error"),
        "Should mention missing host. Got: {}",
        stderr
    );
}

#[test]
fn test_add_invalid_protocol() {
    let temp_dir = TempDir::new().expect("Failed to create temp dir");

    let output = run_cli(
        &[
            "add",
            "--name",
            "test",
            "--host",
            "example.com",
            "--protocol",
            "invalid",
        ],
        Some(temp_dir.path()),
    );

    assert!(
        !output.status.success(),
        "Add with invalid protocol should fail"
    );

    let stderr = stderr_str(&output);
    assert!(
        stderr.contains("invalid") || stderr.contains("protocol") || stderr.contains("error"),
        "Should mention invalid protocol. Got: {}",
        stderr
    );
}

// ============================================================================
// Test Command Tests
// ============================================================================

#[test]
fn test_test_nonexistent_connection() {
    let temp_dir = TempDir::new().expect("Failed to create temp dir");

    let output = run_cli(&["test", "nonexistent"], Some(temp_dir.path()));

    // Should fail with exit code 2 (connection failure)
    assert!(!output.status.success(), "Test nonexistent should fail");

    let exit_code = output.status.code().unwrap_or(-1);
    assert!(
        exit_code == 1 || exit_code == 2,
        "Exit code should be 1 or 2 for test error. Got: {}",
        exit_code
    );
}

// ============================================================================
// Version Test
// ============================================================================

#[test]
fn test_version() {
    let output = run_cli(&["--version"], None);

    assert!(output.status.success(), "Version command should succeed");

    let stdout = stdout_str(&output);
    assert!(
        stdout.contains("rustconn-cli") || stdout.contains(env!("CARGO_PKG_VERSION")),
        "Version output should contain program name or version. Got: {}",
        stdout
    );
}

// ============================================================================
// Kerberos (RDP NLA) flags — issue #351
// ============================================================================

/// Loads the single saved RDP connection's config from a CLI config dir.
#[cfg(test)]
fn load_only_rdp(config_dir: &std::path::Path) -> rustconn_core::models::RdpConfig {
    use rustconn_core::config::ConfigManager;
    use rustconn_core::models::ProtocolConfig;
    let manager = ConfigManager::with_config_dir(config_dir.to_path_buf());
    let connections = manager.load_connections().expect("load connections");
    let conn = connections.first().expect("one connection was added");
    match &conn.protocol_config {
        ProtocolConfig::Rdp(cfg) => cfg.clone(),
        other => panic!("expected an RDP connection, got {other:?}"),
    }
}

#[test]
fn show_prints_the_winrm_jump_host_and_options() {
    let temp_dir = TempDir::new().expect("Failed to create temp dir");
    let config_dir = temp_dir.path();

    let bastion = run_cli(
        &[
            "add",
            "--name",
            "bastion",
            "--protocol",
            "ssh",
            "--host",
            "bastion.example.com",
        ],
        Some(config_dir),
    );
    assert!(bastion.status.success(), "{}", stderr_str(&bastion));
    let win = run_cli(
        &[
            "add",
            "--name",
            "win1",
            "--protocol",
            "winrm",
            "--host",
            "win1.example.com",
            "--jump-host",
            "bastion",
            "--winrm-accept-invalid-certs",
        ],
        Some(config_dir),
    );
    assert!(win.status.success(), "{}", stderr_str(&win));

    // A secret option can reach the stored arguments only by editing the
    // configuration by hand; the client never gets it, so `show` must not print it.
    {
        use rustconn_core::config::ConfigManager;
        use rustconn_core::models::ProtocolConfig;
        let manager = ConfigManager::with_config_dir(config_dir.to_path_buf());
        let mut connections = manager.load_connections().expect("load connections");
        let win1 = connections
            .iter_mut()
            .find(|c| c.name == "win1")
            .expect("win1 was added");
        let ProtocolConfig::WinRm(config) = &mut win1.protocol_config else {
            panic!("win1 is a WinRM connection");
        };
        config.custom_args = ["-n", "-p", "hunter2", "--spn", "HTTP"]
            .map(String::from)
            .to_vec();
        manager
            .save_connections(&connections)
            .expect("save connections");
    }

    let json = run_cli(&["show", "win1", "--format", "json"], Some(config_dir));
    assert!(json.status.success(), "{}", stderr_str(&json));
    let json_text = stdout_str(&json);
    let value: serde_json::Value = serde_json::from_str(&json_text).expect("show prints JSON");
    assert_eq!(value["jump_host"], "bastion");
    assert_eq!(value["accept_invalid_certs"], true);
    assert_eq!(
        value["custom_args"],
        serde_json::json!(["-n", "--spn", "HTTP"])
    );
    assert!(!json_text.contains("hunter2"), "{json_text}");

    let table = run_cli(&["show", "win1", "--format", "table"], Some(config_dir));
    let text = stdout_str(&table);
    assert!(text.contains("Jump Host: bastion"), "{text}");
    assert!(text.contains("Accept Invalid TLS: yes"), "{text}");
    assert!(text.contains("Custom Args: -n --spn HTTP"), "{text}");
    assert!(!text.contains("hunter2"), "{text}");
    assert!(!text.contains(" -p "), "{text}");
}

#[test]
fn show_prints_the_socks_login_of_a_web_connection() {
    use rustconn_core::config::ConfigManager;
    use rustconn_core::variables::Variable;

    let temp_dir = TempDir::new().expect("Failed to create temp dir");
    let config_dir = temp_dir.path();
    ConfigManager::with_config_dir(config_dir.to_path_buf())
        .save_variables(&[Variable::new_secret("proxy_pw", "hunter2")])
        .expect("save variables");

    let web = run_cli(
        &[
            "add",
            "--name",
            "intranet",
            "--protocol",
            "web",
            "--host",
            "https://example.com",
            "--socks-proxy",
            "127.0.0.1:1080",
            "--socks-proxy-user",
            "alice",
            "--socks-proxy-password-var",
            "proxy_pw",
        ],
        Some(config_dir),
    );
    assert!(web.status.success(), "{}", stderr_str(&web));

    let json = run_cli(&["show", "intranet", "--format", "json"], Some(config_dir));
    assert!(json.status.success(), "{}", stderr_str(&json));
    let json_text = stdout_str(&json);
    let value: serde_json::Value = serde_json::from_str(&json_text).expect("show prints JSON");
    assert_eq!(value["socks_proxy_username"], "alice");
    assert_eq!(value["socks_proxy_password_variable"], "proxy_pw");
    assert!(!json_text.contains("hunter2"), "{json_text}");

    let table = run_cli(&["show", "intranet", "--format", "table"], Some(config_dir));
    let text = stdout_str(&table);
    assert!(text.contains("SOCKS User:   alice"), "{text}");
    assert!(text.contains("SOCKS Password Var: proxy_pw"), "{text}");
    assert!(!text.contains("hunter2"), "{text}");
}

/// Saves `variables` as the global variables of the config dir.
fn save_variables(config_dir: &std::path::Path, variables: &[rustconn_core::variables::Variable]) {
    rustconn_core::config::ConfigManager::with_config_dir(config_dir.to_path_buf())
        .save_variables(variables)
        .expect("save variables");
}

/// The names of the saved connections.
fn saved_connection_names(config_dir: &std::path::Path) -> Vec<String> {
    rustconn_core::config::ConfigManager::with_config_dir(config_dir.to_path_buf())
        .load_connections()
        .expect("load connections")
        .into_iter()
        .map(|c| c.name)
        .collect()
}

/// `add` of a Web connection through a SOCKS proxy, with `extra` arguments.
fn add_socks_web(config_dir: &std::path::Path, extra: &[&str]) -> Output {
    let mut args = vec![
        "add",
        "--name",
        "intranet",
        "--protocol",
        "web",
        "--host",
        "https://example.com",
        "--socks-proxy",
        "127.0.0.1:1080",
    ];
    args.extend_from_slice(extra);
    run_cli(&args, Some(config_dir))
}

/// Asserts that `out` failed with `expected` on stderr and saved no `intranet`.
fn assert_socks_refused(config_dir: &std::path::Path, out: &Output, expected: &str) {
    assert!(!out.status.success(), "must be refused");
    let stderr = stderr_str(out);
    assert!(stderr.contains(expected), "{stderr}");
    assert!(!stderr.contains("hunter2"), "{stderr}");
    assert!(
        !saved_connection_names(config_dir).contains(&"intranet".to_string()),
        "a refused connection must not be saved"
    );
}

/// Adds an SSH connection named `bastion` for `--tunnel-via`.
fn add_tunnel_bastion(config_dir: &std::path::Path) {
    let bastion = run_cli(
        &[
            "add",
            "--name",
            "bastion",
            "--protocol",
            "ssh",
            "--host",
            "bastion.lan",
        ],
        Some(config_dir),
    );
    assert!(bastion.status.success(), "{}", stderr_str(&bastion));
}

/// On `add` the argument parser refuses the pair before `check_web_socks_settings`.
#[test]
fn add_refuses_a_socks_proxy_with_a_tunnel() {
    let temp_dir = TempDir::new().expect("Failed to create temp dir");
    let config_dir = temp_dir.path();
    add_tunnel_bastion(config_dir);

    let out = add_socks_web(config_dir, &["--tunnel-via", "bastion"]);
    assert_socks_refused(
        config_dir,
        &out,
        "'--socks-proxy <HOST:PORT>' cannot be used with '--tunnel-via <NAME|UUID>'",
    );
}

/// A proxy added by `update` to a connection that already tunnels is refused by
/// `check_web_socks_settings`.
#[test]
fn update_refuses_a_socks_proxy_beside_a_saved_tunnel() {
    use rustconn_core::models::ProtocolConfig;

    let temp_dir = TempDir::new().expect("Failed to create temp dir");
    let config_dir = temp_dir.path();
    add_tunnel_bastion(config_dir);
    let add = run_cli(
        &[
            "add",
            "--name",
            "intranet",
            "--protocol",
            "web",
            "--host",
            "https://example.com",
            "--tunnel-via",
            "bastion",
        ],
        Some(config_dir),
    );
    assert!(add.status.success(), "{}", stderr_str(&add));

    let out = run_cli(
        &["update", "intranet", "--socks-proxy", "127.0.0.1:1080"],
        Some(config_dir),
    );
    assert!(
        !out.status.success(),
        "a proxy beside a tunnel must be refused"
    );
    let stderr = stderr_str(&out);
    assert!(
        stderr.contains("Choose either an SSH tunnel or a SOCKS proxy, not both"),
        "{stderr}"
    );
    let connections =
        rustconn_core::config::ConfigManager::with_config_dir(config_dir.to_path_buf())
            .load_connections()
            .expect("load connections");
    let web = connections
        .iter()
        .find(|c| c.name == "intranet")
        .expect("the Web connection is still saved");
    let ProtocolConfig::Web(cfg) = &web.protocol_config else {
        panic!("the saved connection is a Web connection");
    };
    assert_eq!(cfg.socks_proxy, None, "a refused update must not be saved");
}

#[test]
fn add_refuses_a_socks_login_without_a_password_variable() {
    let temp_dir = TempDir::new().expect("Failed to create temp dir");
    let config_dir = temp_dir.path();

    let out = add_socks_web(config_dir, &["--socks-proxy-user", "alice"]);
    assert_socks_refused(
        config_dir,
        &out,
        "A SOCKS proxy login needs a proxy, a username and a password variable",
    );
}

#[test]
fn add_refuses_a_missing_socks_password_variable() {
    let temp_dir = TempDir::new().expect("Failed to create temp dir");
    let config_dir = temp_dir.path();

    let out = add_socks_web(
        config_dir,
        &[
            "--socks-proxy-user",
            "alice",
            "--socks-proxy-password-var",
            "absent_pw",
        ],
    );
    assert_socks_refused(config_dir, &out, "no global variable is named 'absent_pw'");
}

#[test]
fn add_refuses_a_plain_socks_password_variable() {
    use rustconn_core::variables::Variable;

    let temp_dir = TempDir::new().expect("Failed to create temp dir");
    let config_dir = temp_dir.path();
    save_variables(config_dir, &[Variable::new("plain_pw", "hunter2")]);

    let out = add_socks_web(
        config_dir,
        &[
            "--socks-proxy-user",
            "alice",
            "--socks-proxy-password-var",
            "plain_pw",
        ],
    );
    assert_socks_refused(config_dir, &out, "the variable 'plain_pw' is not secret");
}

#[test]
fn add_accepts_a_secret_socks_password_variable() {
    use rustconn_core::variables::Variable;

    let temp_dir = TempDir::new().expect("Failed to create temp dir");
    let config_dir = temp_dir.path();
    save_variables(config_dir, &[Variable::new_secret("proxy_pw", "hunter2")]);

    let out = add_socks_web(
        config_dir,
        &[
            "--socks-proxy-user",
            "alice",
            "--socks-proxy-password-var",
            "proxy_pw",
        ],
    );
    assert!(out.status.success(), "{}", stderr_str(&out));
    assert!(!stdout_str(&out).contains("hunter2"));
    assert_eq!(saved_connection_names(config_dir), ["intranet"]);
}

#[test]
fn update_refuses_a_plain_socks_password_variable() {
    use rustconn_core::models::ProtocolConfig;
    use rustconn_core::variables::Variable;

    let temp_dir = TempDir::new().expect("Failed to create temp dir");
    let config_dir = temp_dir.path();
    save_variables(
        config_dir,
        &[
            Variable::new_secret("proxy_pw", "hunter2"),
            Variable::new("plain_pw", "hunter2"),
        ],
    );
    let add = add_socks_web(
        config_dir,
        &[
            "--socks-proxy-user",
            "alice",
            "--socks-proxy-password-var",
            "proxy_pw",
        ],
    );
    assert!(add.status.success(), "{}", stderr_str(&add));

    let out = run_cli(
        &[
            "update",
            "intranet",
            "--socks-proxy-password-var",
            "plain_pw",
        ],
        Some(config_dir),
    );
    assert!(!out.status.success(), "a plain variable must be refused");
    let stderr = stderr_str(&out);
    assert!(
        stderr.contains("the variable 'plain_pw' is not secret"),
        "{stderr}"
    );
    assert!(!stderr.contains("hunter2"), "{stderr}");

    let connections =
        rustconn_core::config::ConfigManager::with_config_dir(config_dir.to_path_buf())
            .load_connections()
            .expect("load connections");
    let ProtocolConfig::Web(cfg) = &connections[0].protocol_config else {
        panic!("the saved connection is a Web connection");
    };
    assert_eq!(
        cfg.socks_proxy_password_variable.as_deref(),
        Some("proxy_pw"),
        "a refused update must leave the saved variable alone"
    );
}

#[test]
fn add_kerberos_stores_and_normalizes_the_kdc_address() {
    let temp_dir = TempDir::new().expect("Failed to create temp dir");
    let config_dir = temp_dir.path();

    let out = run_cli(
        &[
            "add",
            "--name",
            "win-dc",
            "--protocol",
            "rdp",
            "--host",
            "rdp1.example.com",
            "--kerberos",
            "--kdc-address",
            "dc1.example.com",
        ],
        Some(config_dir),
    );
    assert!(
        out.status.success(),
        "add with --kerberos should succeed. stderr: {}",
        stderr_str(&out)
    );

    let cfg = load_only_rdp(config_dir);
    assert!(cfg.kerberos_enabled, "kerberos should be enabled");
    assert_eq!(
        cfg.kdc_proxy_url.as_deref(),
        Some("tcp://dc1.example.com:88"),
        "the KDC address must be stored in normalized form"
    );
}

#[test]
fn add_rejects_a_malformed_kdc_address() {
    let temp_dir = TempDir::new().expect("Failed to create temp dir");
    let config_dir = temp_dir.path();

    let out = run_cli(
        &[
            "add",
            "--name",
            "win-dc",
            "--protocol",
            "rdp",
            "--host",
            "rdp1.example.com",
            "--kerberos",
            "--kdc-address",
            "ldap://dc1.example.com",
        ],
        Some(config_dir),
    );
    assert!(
        !out.status.success(),
        "a malformed KDC address must fail the add rather than store a dropped value"
    );
    assert!(
        stderr_str(&out).contains("invalid KDC address"),
        "the error should name the problem. stderr: {}",
        stderr_str(&out)
    );
}

#[test]
fn update_can_disable_kerberos_and_clear_the_kdc_address() {
    let temp_dir = TempDir::new().expect("Failed to create temp dir");
    let config_dir = temp_dir.path();

    let add = run_cli(
        &[
            "add",
            "--name",
            "win-dc",
            "--protocol",
            "rdp",
            "--host",
            "rdp1.example.com",
            "--kerberos",
            "--kdc-address",
            "dc1.example.com",
        ],
        Some(config_dir),
    );
    assert!(add.status.success(), "seed add should succeed");

    // Turn Kerberos off and clear the KDC address in one update.
    let upd = run_cli(
        &[
            "update",
            "win-dc",
            "--kerberos",
            "false",
            "--kdc-address",
            "",
        ],
        Some(config_dir),
    );
    assert!(
        upd.status.success(),
        "update should succeed. stderr: {}",
        stderr_str(&upd)
    );

    let cfg = load_only_rdp(config_dir);
    assert!(!cfg.kerberos_enabled, "kerberos should be disabled");
    assert_eq!(
        cfg.kdc_proxy_url, None,
        "an empty --kdc-address must clear the stored value"
    );
}

#[cfg(feature = "client-launch")]
#[test]
fn connect_warns_about_kerberos_with_an_ip_host() {
    let temp_dir = TempDir::new().expect("Failed to create temp dir");
    let config_dir = temp_dir.path();

    // Kerberos on, but the host is an IP address — the service principal is
    // TERMSRV/<dns-name>, which the domain does not know for a bare IP, so
    // sign-in would fail. The connect preflight must say so.
    let add = run_cli(
        &[
            "add",
            "--name",
            "win-dc",
            "--protocol",
            "rdp",
            "--host",
            "10.0.0.5",
            "--domain",
            "example.com",
            "--kerberos",
        ],
        Some(config_dir),
    );
    assert!(add.status.success(), "seed add should succeed");

    // --dry-run reaches the preflight (which runs before the dry-run short
    // circuit) without launching a real client.
    let out = run_cli(&["connect", "win-dc", "--dry-run"], Some(config_dir));
    assert!(
        out.status.success(),
        "dry-run connect should succeed. stderr: {}",
        stderr_str(&out)
    );
    assert!(
        stderr_str(&out).contains("Kerberos needs the server's DNS name"),
        "the preflight should warn about the IP host. stderr: {}",
        stderr_str(&out)
    );
}

/// `connect` does not fail over, so a deleted primary jump host is reported
/// even when a fallback jump host still exists.
#[cfg(feature = "client-launch")]
#[test]
fn connect_warns_about_a_deleted_jump_host_even_with_a_fallback() {
    use rustconn_core::config::ConfigManager;
    use rustconn_core::models::Connection;

    let temp_dir = TempDir::new().expect("Failed to create temp dir");
    let config_dir = temp_dir.path();

    let bastion = Connection::new_ssh("bastion".to_string(), "bastion.lan".to_string(), 22);
    let mut target = Connection::new_ssh("web".to_string(), "web.lan".to_string(), 22);
    let deleted = uuid::Uuid::new_v4();
    target.set_jump_host_id(deleted);
    target.fallback_jump_host_ids = vec![bastion.id];
    ConfigManager::with_config_dir(config_dir.to_path_buf())
        .save_connections(&[bastion, target])
        .expect("save connections");

    let out = run_cli(&["connect", "web", "--dry-run"], Some(config_dir));
    assert!(
        out.status.success(),
        "dry-run connect should succeed. stderr: {}",
        stderr_str(&out)
    );
    let stderr = stderr_str(&out);
    assert!(
        stderr.contains(&format!(
            "jump host {deleted} (referenced by its own Jump Host setting) no longer exists; \
             this hop is skipped"
        )),
        "{stderr}"
    );
}

// ============================================================================
// CLI usability (0.24.3): explicit --format, group feedback, aws_ssm validation,
// bulk --from-file, --password-stdin
// ============================================================================

/// #2 — an explicit `--format table` is honoured even when stdout is piped.
/// The test harness runs the CLI with a non-terminal stdout, so the bare
/// default downgrades to JSON while an explicit `--format table` must still
/// print a table.
#[test]
fn explicit_format_table_is_honored_when_piped() {
    let temp_dir = TempDir::new().expect("Failed to create temp dir");
    let config_dir = temp_dir.path();

    let add = run_cli(
        &[
            "add",
            "--name",
            "web1",
            "--host",
            "web1.example.com",
            "--protocol",
            "ssh",
        ],
        Some(config_dir),
    );
    assert!(add.status.success(), "seed add should succeed");

    // No --format: piped stdout downgrades to JSON (clig.dev default).
    let defaulted = run_cli(&["list"], Some(config_dir));
    assert!(defaulted.status.success());
    let defaulted_out = stdout_str(&defaulted);
    assert!(
        defaulted_out.contains('[') || defaulted_out.contains('{'),
        "a bare piped `list` must default to JSON. Got: {defaulted_out}"
    );

    // Explicit --format table: honoured verbatim even though stdout is piped.
    let explicit = run_cli(&["list", "--format", "table"], Some(config_dir));
    assert!(explicit.status.success());
    let explicit_out = stdout_str(&explicit);
    assert!(
        explicit_out.contains("NAME") && !explicit_out.trim_start().starts_with('['),
        "an explicit --format table must stay a table when piped. Got: {explicit_out}"
    );
}

/// #1/#6 — `add --group` reports whether the group was created or already
/// existed, and prints the group's ID.
#[test]
fn add_group_reports_created_then_existing_with_id() {
    let temp_dir = TempDir::new().expect("Failed to create temp dir");
    let config_dir = temp_dir.path();

    let first = run_cli(
        &[
            "add",
            "--name",
            "a1",
            "--host",
            "a1.example.com",
            "--group",
            "Ops",
        ],
        Some(config_dir),
    );
    assert!(first.status.success(), "first add should succeed");
    let first_out = stdout_str(&first);
    assert!(
        first_out.contains("(created, ID "),
        "the first --group use must report the group as created with its ID. Got: {first_out}"
    );

    let second = run_cli(
        &[
            "add",
            "--name",
            "a2",
            "--host",
            "a2.example.com",
            "--group",
            "Ops",
        ],
        Some(config_dir),
    );
    assert!(second.status.success(), "second add should succeed");
    let second_out = stdout_str(&second);
    assert!(
        second_out.contains("(existing group, ID "),
        "reusing the group must report it as existing with its ID. Got: {second_out}"
    );
}

/// `add --print-id` puts the new connection's UUID, and nothing else, on
/// stdout; the group feedback and the sentence go to stderr.
#[test]
fn add_print_id_prints_only_the_id_that_show_reports() {
    let temp_dir = TempDir::new().expect("Failed to create temp dir");
    let dir = temp_dir.path();
    let out = run_cli(
        &[
            "add",
            "--name",
            "scripted",
            "--host",
            "scripted.example.com",
            "--group",
            "Fresh",
            "--print-id",
        ],
        Some(dir),
    );
    assert!(out.status.success(), "{}", stderr_str(&out));
    let stdout = stdout_str(&out);
    assert_eq!(stdout.lines().count(), 1, "stdout: {stdout:?}");
    assert!(stdout.ends_with('\n'), "stdout: {stdout:?}");
    let id = stdout.trim_end();
    uuid::Uuid::parse_str(id).expect("stdout is a UUID");
    assert_eq!(show_json(dir, "scripted")["id"], id);
    let stderr = stderr_str(&out);
    assert!(stderr.contains("Created group 'Fresh'"), "{stderr}");
    assert!(stderr.contains("Added connection 'scripted'"), "{stderr}");

    let both = run_cli(&["add", "--from-file", "-", "--print-id"], Some(dir));
    assert!(
        !both.status.success(),
        "--print-id with --from-file was accepted"
    );
}

/// #5 — `add --provider aws_ssm` accepts an EC2 instance ID in --host and
/// rejects a plain hostname before the connection is written.
#[test]
fn add_aws_ssm_requires_an_instance_id_in_host() {
    let temp_dir = TempDir::new().expect("Failed to create temp dir");
    let config_dir = temp_dir.path();

    let ok = run_cli(
        &[
            "add",
            "--name",
            "ec2a",
            "--protocol",
            "zt",
            "--provider",
            "aws_ssm",
            "--host",
            "i-0123456789abcdef0",
        ],
        Some(config_dir),
    );
    assert!(
        ok.status.success(),
        "a valid i-… instance ID must be accepted. stderr: {}",
        stderr_str(&ok)
    );

    let bad = run_cli(
        &[
            "add",
            "--name",
            "ec2b",
            "--protocol",
            "zt",
            "--provider",
            "aws_ssm",
            "--host",
            "ec2.example.com",
        ],
        Some(config_dir),
    );
    assert!(
        !bad.status.success(),
        "a plain hostname must be rejected for aws_ssm"
    );
    assert_eq!(
        bad.status.code().unwrap_or(-1),
        1,
        "aws_ssm validation failure uses the general error exit code"
    );
    assert!(
        stderr_str(&bad).contains("EC2 instance ID"),
        "the error should name the expected form. stderr: {}",
        stderr_str(&bad)
    );
}

/// #4 — `add --from-file` bulk-adds every connection in a JSON document and
/// reports the count. Uses the serde shape of `Connection` the CLI already
/// reads, built through the public API so the fixture stays valid as the model
/// evolves.
#[test]
fn add_from_file_adds_every_connection() {
    use rustconn_core::models::Connection;

    let temp_dir = TempDir::new().expect("Failed to create temp dir");
    let config_dir = temp_dir.path();

    let conns = vec![
        Connection::new_ssh("bulk1".to_string(), "h1.example.com".to_string(), 22),
        Connection::new_ssh("bulk2".to_string(), "h2.example.com".to_string(), 22),
        Connection::new_rdp("bulk3".to_string(), "h3.example.com".to_string(), 3389),
    ];
    let doc = serde_json::json!({ "connections": conns });
    let file = config_dir.join("bulk.json");
    std::fs::write(&file, serde_json::to_string_pretty(&doc).unwrap()).expect("write fixture");

    let out = run_cli(
        &["add", "--from-file", file.to_str().unwrap()],
        Some(config_dir),
    );
    assert!(
        out.status.success(),
        "bulk add should succeed. stderr: {}",
        stderr_str(&out)
    );
    assert!(
        stdout_str(&out).contains("Added 3 connection(s)"),
        "it should report three added. Got: {}",
        stdout_str(&out)
    );

    // All three are now listed.
    let listed = run_cli(&["list", "--format", "json"], Some(config_dir));
    let listed_out = stdout_str(&listed);
    for name in ["bulk1", "bulk2", "bulk3"] {
        assert!(
            listed_out.contains(name),
            "'{name}' should be in the list. Got: {listed_out}"
        );
    }
}

/// #4 — a duplicate name in the bulk file is skipped with a reason, the rest
/// still added.
#[test]
fn add_from_file_skips_duplicates_with_a_reason() {
    use rustconn_core::models::Connection;

    let temp_dir = TempDir::new().expect("Failed to create temp dir");
    let config_dir = temp_dir.path();

    // Seed an existing connection whose name collides with one in the file.
    let seed = run_cli(
        &["add", "--name", "dup", "--host", "existing.example.com"],
        Some(config_dir),
    );
    assert!(seed.status.success(), "seed add should succeed");

    let conns = vec![
        Connection::new_ssh("dup".to_string(), "h.example.com".to_string(), 22),
        Connection::new_ssh("fresh".to_string(), "h2.example.com".to_string(), 22),
    ];
    let doc = serde_json::json!({ "connections": conns });
    let file = config_dir.join("bulk.json");
    std::fs::write(&file, serde_json::to_string(&doc).unwrap()).expect("write fixture");

    let out = run_cli(
        &["add", "--from-file", file.to_str().unwrap()],
        Some(config_dir),
    );
    assert!(out.status.success(), "bulk add should succeed overall");
    let out_s = stdout_str(&out);
    assert!(
        out_s.contains("Added 1 connection(s)"),
        "only the fresh one is added. Got: {out_s}"
    );
    assert!(
        out_s.contains("Skipped") && out_s.contains("'dup'"),
        "the duplicate must be reported as skipped. Got: {out_s}"
    );
}

/// `docs/CLI_REFERENCE.md`, read at compile time so the bulk-add examples
/// tested below are the ones the reference shows.
const CLI_REFERENCE: &str = include_str!("../../docs/CLI_REFERENCE.md");

/// The fenced block after `<!-- bulk-add-example:{kind} -->` in the reference.
fn bulk_add_doc_example(kind: &str) -> String {
    let marker = format!("<!-- bulk-add-example:{kind} -->");
    let after = CLI_REFERENCE
        .split_once(marker.as_str())
        .unwrap_or_else(|| panic!("marker {marker} missing from CLI_REFERENCE.md"))
        .1;
    let fence = format!("```{kind}\n");
    let body = after
        .split_once(fence.as_str())
        .unwrap_or_else(|| panic!("no ```{kind} block after {marker}"))
        .1;
    body.split_once("\n```")
        .unwrap_or_else(|| panic!("unterminated ```{kind} block"))
        .0
        .to_string()
}

/// Runs `add --from-file -` with `input` on stdin.
fn run_add_from_stdin(input: &str, config_dir: &std::path::Path) -> Output {
    run_cli_with_stdin(&["add", "--from-file", "-"], config_dir, input)
}

/// The documented examples add all four connections: no ids or timestamps,
/// a group by name, an RDP jump host by name, a Kubernetes pod.
fn assert_doc_example_added(out: &Output, config_dir: &std::path::Path) {
    assert!(
        out.status.success(),
        "the documented example must be accepted. stderr: {}",
        stderr_str(out)
    );
    let out_s = stdout_str(out);
    assert!(out_s.contains("Added 4 connection(s)"), "Got: {out_s}");
    assert!(out_s.contains("Created 1 group(s)"), "Got: {out_s}");
    assert!(!out_s.contains("Skipped"), "Got: {out_s}");

    let bastion = show_json(config_dir, "bastion");
    let rdp = show_json(config_dir, "win-desktop");
    assert_eq!(rdp["protocol"], "rdp");
    assert_eq!(rdp["port"], 3389);
    assert_eq!(
        rdp["protocol_config"]["jump_host_id"], bastion["id"],
        "the RDP jump host must resolve to the bastion by name"
    );

    let web = show_json(config_dir, "web1");
    assert_eq!(web["group_name"], "Web");
    assert_eq!(web["port"], 2222);

    let pod = show_json(config_dir, "api-pod");
    assert_eq!(pod["protocol"], "kubernetes");
    assert_eq!(pod["protocol_config"]["pod"], "api-0");
    assert_eq!(pod["protocol_config"]["namespace"], "prod");
    assert_eq!(pod["protocol_config"]["container"], "app");
}

#[test]
fn add_from_file_accepts_the_documented_json_example() {
    let temp_dir = TempDir::new().expect("Failed to create temp dir");
    let config_dir = temp_dir.path();
    let file = config_dir.join("servers.json");
    std::fs::write(&file, bulk_add_doc_example("json")).expect("write example");

    let out = run_cli(
        &["add", "--from-file", file.to_str().unwrap()],
        Some(config_dir),
    );
    assert_doc_example_added(&out, config_dir);
}

#[test]
fn add_from_file_accepts_the_documented_yaml_example_on_stdin() {
    let temp_dir = TempDir::new().expect("Failed to create temp dir");
    let config_dir = temp_dir.path();

    let out = run_add_from_stdin(&bulk_add_doc_example("yaml"), config_dir);
    assert_doc_example_added(&out, config_dir);
}

/// A failing document with a `connections` key reports the object-shape error
/// and the field path, not the bare-list error; a failing list reports the
/// list error. Nothing is written in either case.
#[test]
fn add_from_file_reports_the_error_of_the_documents_own_shape() {
    let temp_dir = TempDir::new().expect("Failed to create temp dir");
    let config_dir = temp_dir.path();

    let object = run_add_from_stdin(
        r#"{"connections": [{"name": "a", "host": "h", "protocol_config": {"Ssh": {}}}]}"#,
        config_dir,
    );
    assert!(!object.status.success());
    let err = stderr_str(&object);
    assert!(
        err.contains("connections[0].protocol_config") && err.contains("missing field `type`"),
        "the object-shape error must name the field path. stderr: {err}"
    );
    assert!(!err.contains("expected a sequence"), "stderr: {err}");

    let list = run_add_from_stdin(
        r#"[{"name": "a", "host": "h", "protocol_config": {"Ssh": {}}}]"#,
        config_dir,
    );
    assert!(!list.status.success());
    let err = stderr_str(&list);
    assert!(
        err.contains("a list of connections") && err.contains("[0].protocol_config"),
        "stderr: {err}"
    );

    let listed = run_cli(&["list", "--format", "json"], Some(config_dir));
    assert!(
        !stdout_str(&listed).contains("\"a\""),
        "a rejected document must not write anything"
    );
}

/// A provided id that is already in use is replaced and reported, and the
/// entry is still added.
#[test]
fn add_from_file_reassigns_a_colliding_id() {
    let temp_dir = TempDir::new().expect("Failed to create temp dir");
    let config_dir = temp_dir.path();

    let seed = run_cli(
        &["add", "--name", "first", "--host", "first.example.com"],
        Some(config_dir),
    );
    assert!(seed.status.success(), "seed add should succeed");
    let taken = show_json(config_dir, "first")["id"]
        .as_str()
        .expect("id")
        .to_string();

    let doc = format!(
        "- id: {taken}\n  name: second\n  host: second.example.com\n  protocol_config:\n    type: Ssh\n"
    );
    let out = run_add_from_stdin(&doc, config_dir);
    assert!(out.status.success(), "stderr: {}", stderr_str(&out));
    let out_s = stdout_str(&out);
    assert!(out_s.contains("Added 1 connection(s)"), "Got: {out_s}");
    assert!(
        out_s.contains("Reassigned 1 id(s)") && out_s.contains(&taken),
        "Got: {out_s}"
    );
    assert_ne!(show_json(config_dir, "second")["id"], taken.as_str());
}

/// #3 — `--password-stdin` never echoes the password, regardless of build. On a
/// build without `secret-management` it fails before writing anything and names
/// the feature; on a build with it, the password is stored and still never
/// appears in the output. It is stored in the encrypted file that `cli_command`
/// puts in place of the system keyring, under the test's own home.
#[test]
fn add_password_stdin_never_echoes_the_secret() {
    let temp_dir = TempDir::new().expect("Failed to create temp dir");
    let config_dir = temp_dir.path();

    let secret = "sup3r-s3cret-value";
    let output = run_cli_with_stdin(
        &[
            "add",
            "--name",
            "pw1",
            "--host",
            "pw.example.com",
            "--password-stdin",
        ],
        config_dir,
        &format!("{secret}\n"),
    );

    let combined = format!("{}{}", stdout_str(&output), stderr_str(&output));
    assert!(
        !combined.contains(secret),
        "the password must never appear in stdout or stderr. Got: {combined}"
    );

    if cfg!(feature = "secret-management") {
        assert!(
            output.status.success(),
            "the password must be stored. stderr: {}",
            stderr_str(&output)
        );
        let store = isolated_data_dir(config_dir)
            .join("rustconn")
            .join("credentials.enc");
        let stored = std::fs::read_to_string(&store)
            .unwrap_or_else(|e| panic!("no credential file at {}: {e}", store.display()));
        assert!(
            !stored.contains(secret),
            "the file must hold ciphertext only"
        );

        let get = run_cli(&["secret", "get", "pw1"], Some(config_dir));
        let get_out = format!("{}{}", stdout_str(&get), stderr_str(&get));
        assert!(
            get.status.success(),
            "secret get must find it. Got: {get_out}"
        );
        assert!(get_out.contains("********"), "Got: {get_out}");
        assert!(
            !get_out.contains(secret),
            "secret get must not print the password. Got: {get_out}"
        );
    } else {
        assert!(
            !output.status.success(),
            "without secret-management, --password-stdin must fail rather than drop the password"
        );
        assert!(
            stderr_str(&output).contains("secret-management"),
            "the error should name the required feature. stderr: {}",
            stderr_str(&output)
        );
    }
}

#[cfg(feature = "client-launch")]
#[test]
fn connect_is_quiet_about_kerberos_when_settings_are_fine() {
    let temp_dir = TempDir::new().expect("Failed to create temp dir");
    let config_dir = temp_dir.path();

    let add = run_cli(
        &[
            "add",
            "--name",
            "win-dc",
            "--protocol",
            "rdp",
            "--host",
            "rdp1.example.com",
            "--domain",
            "example.com",
            "--kerberos",
        ],
        Some(config_dir),
    );
    assert!(add.status.success(), "seed add should succeed");

    let out = run_cli(&["connect", "win-dc", "--dry-run"], Some(config_dir));
    assert!(out.status.success(), "dry-run connect should succeed");
    assert!(
        !stderr_str(&out).contains("Kerberos needs"),
        "a DNS host + DNS domain must produce no Kerberos warning. stderr: {}",
        stderr_str(&out)
    );
}

// ============================================================================
// Completions, man page, PuTTY / mRemoteNG import
// ============================================================================

#[test]
fn test_completions_and_man_page_generate() {
    for args in [
        &["completions", "bash"][..],
        &["completions", "zsh"],
        &["completions", "fish"],
        &["man-page"],
    ] {
        let output = run_cli(args, None);
        assert!(
            output.status.success(),
            "{args:?} should exit 0. stderr: {}",
            stderr_str(&output)
        );
        assert!(!output.stdout.is_empty(), "{args:?} should print output");
    }
}

#[test]
fn test_snippet_list_category_has_no_short_flag() {
    let temp_dir = TempDir::new().expect("Failed to create temp dir");
    let output = run_cli(
        &["snippet", "list", "--category", "x"],
        Some(temp_dir.path()),
    );
    assert!(
        output.status.success(),
        "snippet list --category should work. stderr: {}",
        stderr_str(&output)
    );
}

#[test]
fn test_import_putty_reg() {
    let temp_dir = TempDir::new().expect("Failed to create temp dir");
    let reg = temp_dir.path().join("putty.reg");
    std::fs::write(
        &reg,
        "Windows Registry Editor Version 5.00\r\n\r\n\
         [HKEY_CURRENT_USER\\Software\\SimonTatham\\PuTTY\\Sessions\\My%20Server]\r\n\
         \"HostName\"=\"example.com\"\r\n\
         \"Protocol\"=\"ssh\"\r\n\
         \"PortNumber\"=dword:00000016\r\n\
         \"UserName\"=\"alice\"\r\n",
    )
    .expect("write reg");

    let output = run_cli(
        &[
            "import",
            "-f",
            "putty",
            "--dry-run",
            reg.to_str().expect("utf8"),
        ],
        Some(temp_dir.path()),
    );
    assert!(output.status.success(), "stderr: {}", stderr_str(&output));
    assert!(
        stdout_str(&output).contains("Connections imported: 1"),
        "Got: {}",
        stdout_str(&output)
    );
}

#[test]
fn test_import_mremoteng_xml() {
    let temp_dir = TempDir::new().expect("Failed to create temp dir");
    let xml = temp_dir.path().join("confCons.xml");
    std::fs::write(
        &xml,
        r#"<?xml version="1.0" encoding="utf-8"?>
<mrng:Connections xmlns:mrng="http://mremoteng.org" Name="Connections" Export="false" EncryptionEngine="AES" BlockCipherMode="GCM" KdfIterations="1000" FullFileEncryption="false" Protected="x" ConfVersion="2.6">
  <Node Name="web" Type="Connection" Descr="" Icon="" Panel="General" Id="11111111-1111-1111-1111-111111111111" Username="bob" Domain="" Password="" Hostname="web.example.com" Protocol="SSH2" Port="22" />
</mrng:Connections>"#,
    )
    .expect("write xml");

    let output = run_cli(
        &[
            "import",
            "-f",
            "mremoteng",
            "--dry-run",
            xml.to_str().expect("utf8"),
        ],
        Some(temp_dir.path()),
    );
    assert!(output.status.success(), "stderr: {}", stderr_str(&output));
    assert!(
        stdout_str(&output).contains("Connections imported: 1"),
        "Got: {}",
        stdout_str(&output)
    );
}

/// SecureCRT names each group after its folder alone, so `SiteA/Routers` and
/// `SiteB/Routers` are two groups called `Routers`. Both must be saved, each
/// session in its own one; a second import of the same tree adds no group.
#[test]
fn import_secure_crt_keeps_same_named_folders_apart() {
    let temp_dir = TempDir::new().expect("Failed to create temp dir");
    let config_dir = temp_dir.path().join("config");
    std::fs::create_dir_all(&config_dir).expect("config dir");
    let sessions = temp_dir.path().join("Sessions");
    for (site, host) in [("SiteA", "r1"), ("SiteB", "r2")] {
        let folder = sessions.join(site).join("Routers");
        std::fs::create_dir_all(&folder).expect("session folder");
        std::fs::write(
            folder.join(format!("{host}.ini")),
            format!(
                "S:\"Protocol Name\"=SSH2\nS:\"Hostname\"={host}.example.com\n\
                 D:\"[SSH2] Port\"=00000016\n"
            ),
        )
        .expect("write session");
    }
    let import = || {
        let output = run_cli(
            &[
                "import",
                "-f",
                "secure-crt",
                sessions.to_str().expect("utf8"),
            ],
            Some(config_dir.as_path()),
        );
        assert!(output.status.success(), "stderr: {}", stderr_str(&output));
        stdout_str(&output)
    };

    let first = import();
    assert!(first.contains("New groups added: 4"), "Got: {first}");
    let manager = rustconn_core::config::ConfigManager::with_config_dir(config_dir.clone());
    let groups = manager.load_groups().expect("load groups");
    let connections = manager.load_connections().expect("load connections");
    assert_eq!(groups.len(), 4, "{groups:?}");
    for (host, site) in [("r1", "SiteA"), ("r2", "SiteB")] {
        let conn = connections
            .iter()
            .find(|c| c.name == host)
            .unwrap_or_else(|| panic!("{host} was imported"));
        let group = groups
            .iter()
            .find(|g| Some(g.id) == conn.group_id)
            .unwrap_or_else(|| panic!("{host} is in a saved group"));
        assert_eq!(group.name, "Routers");
        let parent = groups
            .iter()
            .find(|g| Some(g.id) == group.parent_id)
            .unwrap_or_else(|| panic!("{host}'s group has a saved parent"));
        assert_eq!(parent.name, site, "{host}");
    }

    let second = import();
    assert!(second.contains("New groups added: 0"), "Got: {second}");
    assert_eq!(manager.load_groups().expect("load groups").len(), 4);
}

/// An imported folder with the name and place of a saved group goes into
/// that group, which the import does not change, so its settings, its jump
/// host included, apply to the sessions it takes in. The summary names each
/// such group with the number of connections it received, also through a
/// subgroup the import added. A dry run names the same groups and writes
/// nothing. Imported again, the file adds nothing, so no group is named and
/// neither file is written.
#[test]
fn import_names_the_saved_groups_that_received_connections() {
    let temp_dir = TempDir::new().expect("Failed to create temp dir");
    let config_dir = temp_dir.path().join("config");
    std::fs::create_dir_all(&config_dir).expect("config dir");
    let setup: [&[&str]; 2] = [
        &["group", "create", "--name", "SiteA"],
        &[
            "group",
            "edit",
            "SiteA",
            "--ssh-proxy-jump",
            "bastion.example.com",
        ],
    ];
    for args in setup {
        let output = run_cli(args, Some(config_dir.as_path()));
        assert!(output.status.success(), "{args:?}: {}", stderr_str(&output));
    }
    let sessions = temp_dir.path().join("Sessions");
    for (folder, host) in [("SiteA", "a1"), ("SiteA/Routers", "r1"), ("SiteB", "b1")] {
        let folder = sessions.join(folder);
        std::fs::create_dir_all(&folder).expect("session folder");
        std::fs::write(
            folder.join(format!("{host}.ini")),
            format!(
                "S:\"Protocol Name\"=SSH2\nS:\"Hostname\"={host}.example.com\n\
                 D:\"[SSH2] Port\"=00000016\n"
            ),
        )
        .expect("write session");
    }
    let import = |extra: &[&str]| {
        let mut args = vec!["import", "-f", "secure-crt"];
        args.extend_from_slice(extra);
        args.push(sessions.to_str().expect("utf8"));
        let output = run_cli(&args, Some(config_dir.as_path()));
        assert!(output.status.success(), "stderr: {}", stderr_str(&output));
        stdout_str(&output)
    };
    let received =
        "Saved groups that received imported connections: 1\n    - SiteA: 2 connections\n";

    // a1 would land in SiteA, r1 in the Routers group the import adds inside
    // it; SiteB is new.
    let files = || {
        ["connections.toml", "groups.toml"].map(|file| std::fs::read(config_dir.join(file)).ok())
    };
    let on_disk = files();
    let preview = import(&["--dry-run"]);
    assert!(preview.contains(received), "Got: {preview}");
    assert!(preview.contains("its jump host included"), "Got: {preview}");
    assert_eq!(files(), on_disk, "a dry run wrote a file");

    let first = import(&[]);
    assert!(first.contains("New groups added: 2"), "Got: {first}");
    assert!(first.contains(received), "Got: {first}");
    assert!(first.contains("its jump host included"), "Got: {first}");
    let site = rustconn_core::config::ConfigManager::with_config_dir(config_dir.clone())
        .load_groups()
        .expect("load groups")
        .into_iter()
        .find(|g| g.name == "SiteA" && g.parent_id.is_none())
        .expect("SiteA is saved");
    assert_eq!(site.ssh_proxy_jump.as_deref(), Some("bastion.example.com"));
    assert_eq!(load_connection(&config_dir, "a1").group_id, Some(site.id));

    // Every save replaces its file through a rename, which gives the file a
    // new inode: the same inodes mean that nothing was written.
    #[cfg(unix)]
    let inodes = || {
        use std::os::unix::fs::MetadataExt;
        ["connections.toml", "groups.toml"].map(|file| {
            std::fs::metadata(config_dir.join(file))
                .expect("saved")
                .ino()
        })
    };
    #[cfg(unix)]
    let before = inodes();
    let second = import(&[]);
    assert!(second.contains("New connections added: 0"), "Got: {second}");
    assert!(second.contains("New groups added: 0"), "Got: {second}");
    assert!(
        second.contains("Saved groups that received imported connections: 0\n"),
        "Got: {second}"
    );
    assert!(!second.contains("its jump host included"), "Got: {second}");
    #[cfg(unix)]
    assert_eq!(
        inodes(),
        before,
        "an import that added nothing rewrote a file"
    );
}

/// `import --auto` takes a connection once, from the first source that
/// supplies it. Remmina, probed before the SSH config, supplies `web` in
/// `Lab/Routers`; the SSH config supplies `web` again and `gw`. The dry run
/// marks the SSH config's `web` as a duplicate, names the saved group Lab,
/// which `web` would reach through the Routers group the import adds inside
/// it, and writes neither file. The import then saves Remmina's `web` in
/// that new group and `gw` in none.
///
/// The sources are Asbru-CM in `dirs::config_dir()`, Remmina in
/// `dirs::data_local_dir()`, which is [`isolated_data_dir`] on Linux and
/// macOS, and the SSH config in `~/.ssh`, all under the home `cli_command`
/// gives the CLI. On Linux `dirs::config_dir()` is `XDG_CONFIG_HOME` when
/// that is set, and `cli_command` passes it through, so the test points it
/// into the home; otherwise a developer's own Asbru-CM configuration would be
/// detected. No source reads an absolute system path except the
/// `/.flatpak-info` probe, and with or without that file every path they scan
/// is under the home, so nothing below depends on it. Remmina's password
/// lookup, which runs `secret-tool`, reaches no keyring: the session bus
/// `cli_command` names does not exist.
#[test]
fn import_auto_takes_a_connection_from_the_first_source_that_supplies_it() {
    let temp_dir = TempDir::new().expect("Failed to create temp dir");
    let config_dir = temp_dir.path().join("config");
    std::fs::create_dir_all(&config_dir).expect("config dir");
    let output = run_cli(
        &["group", "create", "--name", "Lab"],
        Some(config_dir.as_path()),
    );
    assert!(output.status.success(), "stderr: {}", stderr_str(&output));
    let manager = rustconn_core::config::ConfigManager::with_config_dir(config_dir.clone());
    let lab = manager
        .load_groups()
        .expect("load groups")
        .into_iter()
        .find(|g| g.name == "Lab")
        .expect("Lab is saved")
        .id;

    let home = isolated_home(&config_dir);
    let profiles = isolated_data_dir(&config_dir).join("remmina");
    std::fs::create_dir_all(&profiles).expect("Remmina dir");
    std::fs::write(
        profiles.join("web.remmina"),
        "[remmina]\nname=web\nserver=web.example.com\nprotocol=SSH\ngroup=Lab/Routers\n",
    )
    .expect("write Remmina profile");
    let ssh_dir = home.join(".ssh");
    std::fs::create_dir_all(&ssh_dir).expect("ssh dir");
    std::fs::write(
        ssh_dir.join("config"),
        "Host web\n  HostName web.example.com\n\
         Host gw\n  HostName gw.example.com\n  Port 2222\n",
    )
    .expect("write SSH config");

    let import = |extra: &[&str]| {
        // `-f` is required, and `--auto` does not use it.
        let mut args = vec!["import", "-f", "ssh-config", "--auto"];
        args.extend_from_slice(extra);
        let output = cli_command(&args, &config_dir)
            .env("XDG_CONFIG_HOME", home.join(".config"))
            .output()
            .expect("Failed to execute CLI");
        assert!(output.status.success(), "stderr: {}", stderr_str(&output));
        stdout_str(&output)
    };
    let detected = "Detected import sources:\n  ✓ Remmina\n  ✓ SSH Config\n";
    let received = "Saved groups that received imported connections: 1\n    - Lab: 1 connection\n";
    let files = || {
        ["connections.toml", "groups.toml"].map(|file| std::fs::read(config_dir.join(file)).ok())
    };

    let on_disk = files();
    let preview = import(&["--dry-run"]);
    assert!(preview.contains(detected), "Got: {preview}");
    let (from_remmina, from_ssh_config) = preview
        .split_once("Importing from SSH Config...")
        .unwrap_or_else(|| panic!("Got: {preview}"));
    assert!(
        from_remmina.contains("    - web (ssh://web.example.com:22)\n"),
        "Got: {preview}"
    );
    assert!(
        from_ssh_config.contains("    - web (ssh://web.example.com:22) (duplicate, skip)\n"),
        "Got: {preview}"
    );
    assert!(
        from_ssh_config.contains("    - gw (ssh://gw.example.com:2222)\n"),
        "Got: {preview}"
    );
    assert!(preview.contains(received), "Got: {preview}");
    assert_eq!(files(), on_disk, "a dry run wrote a file");

    let imported = import(&[]);
    let summary = "New connections added: 2\n  New groups added: 1\n";
    assert!(imported.contains(summary), "Got: {imported}");
    assert!(imported.contains(received), "Got: {imported}");
    let groups = manager.load_groups().expect("load groups");
    assert_eq!(groups.len(), 2, "{groups:?}");
    let routers = groups
        .iter()
        .find(|g| g.name == "Routers")
        .unwrap_or_else(|| panic!("Routers is saved: {groups:?}"));
    assert_eq!(routers.parent_id, Some(lab), "{groups:?}");
    let connections = manager.load_connections().expect("load connections");
    let mut saved: Vec<_> = connections
        .iter()
        .map(|c| (c.name.as_str(), c.host.as_str(), c.port, c.group_id))
        .collect();
    saved.sort_unstable();
    assert_eq!(
        saved,
        [
            ("gw", "gw.example.com", 2222, None),
            ("web", "web.example.com", 22, Some(routers.id)),
        ]
    );
}

// ============================================================================
// Kubernetes flags, complete `show`, switches that turn off (0.26.5)
// ============================================================================

/// Loads the saved connection called `name` from a CLI config dir.
fn load_connection(config_dir: &std::path::Path, name: &str) -> rustconn_core::models::Connection {
    let manager = rustconn_core::config::ConfigManager::with_config_dir(config_dir.to_path_buf());
    manager
        .load_connections()
        .expect("load connections")
        .into_iter()
        .find(|c| c.name == name)
        .unwrap_or_else(|| panic!("connection {name} was saved"))
}

fn load_k8s(config_dir: &std::path::Path, name: &str) -> rustconn_core::models::KubernetesConfig {
    match load_connection(config_dir, name).protocol_config {
        rustconn_core::models::ProtocolConfig::Kubernetes(cfg) => cfg,
        other => panic!("expected a Kubernetes connection, got {other:?}"),
    }
}

fn show_json(config_dir: &std::path::Path, name: &str) -> serde_json::Value {
    let out = run_cli(&["show", name, "--format", "json"], Some(config_dir));
    assert!(out.status.success(), "{}", stderr_str(&out));
    serde_json::from_str(&stdout_str(&out)).expect("show prints JSON")
}

#[test]
fn kubernetes_flags_round_trip_through_add_update_and_show() {
    let temp_dir = TempDir::new().expect("Failed to create temp dir");
    let dir = temp_dir.path();

    // -H names the pod of a Kubernetes connection instead of being dropped.
    let add = run_cli(
        &[
            "add",
            "-n",
            "k3s pod",
            "-H",
            "rc-demo",
            "-P",
            "k8s",
            "--kubeconfig",
            "/etc/kube/test.yaml",
            "--context",
            "k3s",
            "--namespace",
            "demo",
            "--container",
            "app",
            "--shell",
            "/bin/bash",
            "--k8s-custom-arg",
            "--request-timeout=30s",
        ],
        Some(dir),
    );
    assert!(add.status.success(), "{}", stderr_str(&add));
    let cfg = load_k8s(dir, "k3s pod");
    assert_eq!(cfg.pod.as_deref(), Some("rc-demo"));
    assert_eq!(
        cfg.kubeconfig.as_deref(),
        Some(std::path::Path::new("/etc/kube/test.yaml"))
    );
    assert_eq!(cfg.context.as_deref(), Some("k3s"));
    assert_eq!(cfg.namespace.as_deref(), Some("demo"));
    assert_eq!(cfg.container.as_deref(), Some("app"));
    assert_eq!(cfg.shell, "/bin/bash");
    assert!(!cfg.use_busybox);
    assert_eq!(cfg.custom_args, ["--request-timeout=30s"]);

    let value = show_json(dir, "k3s pod");
    let settings = &value["protocol_config"];
    assert_eq!(settings["type"], "Kubernetes");
    assert_eq!(settings["pod"], "rc-demo");
    assert_eq!(settings["namespace"], "demo");
    assert_eq!(settings["shell"], "/bin/bash");
    assert_eq!(settings["use_busybox"], false);

    // Busybox mode excludes a pod or container in the same call.
    let both = run_cli(
        &["update", "k3s pod", "--busybox", "--pod", "other"],
        Some(dir),
    );
    assert!(!both.status.success());
    assert!(
        stderr_str(&both).contains("--busybox"),
        "{}",
        stderr_str(&both)
    );

    let busybox = run_cli(
        &[
            "update",
            "k3s pod",
            "--busybox",
            "--busybox-image",
            "alpine:3",
        ],
        Some(dir),
    );
    assert!(busybox.status.success(), "{}", stderr_str(&busybox));
    let cfg = load_k8s(dir, "k3s pod");
    assert!(cfg.use_busybox);
    assert_eq!(cfg.busybox_image, "alpine:3");
    // As in the GUI editor, the stored pod survives the mode switch.
    assert_eq!(cfg.pod.as_deref(), Some("rc-demo"));

    let exec = run_cli(
        &[
            "update",
            "k3s pod",
            "--busybox",
            "false",
            "-H",
            "web-0",
            "--container",
            "",
        ],
        Some(dir),
    );
    assert!(exec.status.success(), "{}", stderr_str(&exec));
    let cfg = load_k8s(dir, "k3s pod");
    assert!(!cfg.use_busybox);
    assert_eq!(cfg.pod.as_deref(), Some("web-0"));
    assert_eq!(cfg.container, None);
    assert_eq!(load_connection(dir, "k3s pod").host, "");
}

#[test]
fn kubernetes_add_refuses_what_the_editor_refuses() {
    let temp_dir = TempDir::new().expect("Failed to create temp dir");
    let dir = temp_dir.path();

    let refused: [&[&str]; 4] = [
        // No pod and no busybox mode.
        &["add", "-n", "a", "-P", "k8s", "--namespace", "demo"],
        // Busybox with a pod named through -H.
        &["add", "-n", "b", "-P", "k8s", "-H", "web-0", "--busybox"],
        // -H and --pod naming different pods.
        &[
            "add", "-n", "c", "-P", "k8s", "-H", "web-0", "--pod", "web-1",
        ],
        // A Kubernetes flag on another protocol.
        &["add", "-n", "d", "-H", "example.com", "--namespace", "demo"],
    ];
    for args in refused {
        let out = run_cli(args, Some(dir));
        assert!(!out.status.success(), "{args:?} should fail");
    }
    assert!(saved_connection_names(dir).is_empty());

    let busybox = run_cli(
        &["add", "-n", "k3s busybox pod", "-P", "k8s", "--busybox"],
        Some(dir),
    );
    assert!(busybox.status.success(), "{}", stderr_str(&busybox));
    let cfg = load_k8s(dir, "k3s busybox pod");
    assert!(cfg.use_busybox);
    assert_eq!(cfg.pod, None);
}

#[test]
fn update_turns_a_switch_off_and_show_reports_it() {
    let temp_dir = TempDir::new().expect("Failed to create temp dir");
    let dir = temp_dir.path();

    let add = run_cli(
        &[
            "add",
            "-n",
            "Linux VNC",
            "-H",
            "vnc.example.com",
            "-P",
            "vnc",
        ],
        Some(dir),
    );
    assert!(add.status.success(), "{}", stderr_str(&add));

    let on = run_cli(
        &[
            "update",
            "Linux VNC",
            "--vnc-view-only",
            "--vnc-no-clipboard",
        ],
        Some(dir),
    );
    assert!(on.status.success(), "{}", stderr_str(&on));
    let value = show_json(dir, "Linux VNC");
    assert_eq!(value["protocol_config"]["view_only"], true);
    assert_eq!(value["protocol_config"]["clipboard_enabled"], false);
    let table = run_cli(&["show", "Linux VNC", "--format", "table"], Some(dir));
    assert!(
        stdout_str(&table).contains("    view_only: true"),
        "{}",
        stdout_str(&table)
    );

    let off = run_cli(
        &[
            "update",
            "Linux VNC",
            "--vnc-view-only",
            "false",
            "--vnc-no-clipboard=false",
        ],
        Some(dir),
    );
    assert!(off.status.success(), "{}", stderr_str(&off));
    let value = show_json(dir, "Linux VNC");
    assert_eq!(value["protocol_config"]["view_only"], false);
    assert_eq!(value["protocol_config"]["clipboard_enabled"], true);

    let csv = run_cli(&["show", "Linux VNC", "--format", "csv"], Some(dir));
    let text = stdout_str(&csv);
    assert!(text.contains("protocol_config.view_only,false"), "{text}");
    assert!(text.contains("password_source,"), "{text}");
}

#[test]
fn rdp_view_only_is_set_by_add_and_turned_off_by_update() {
    let temp_dir = TempDir::new().expect("Failed to create temp dir");
    let dir = temp_dir.path();

    let add = run_cli(
        &[
            "add",
            "-n",
            "Desk",
            "-H",
            "rdp.example.com",
            "-P",
            "rdp",
            "--rdp-view-only",
        ],
        Some(dir),
    );
    assert!(add.status.success(), "{}", stderr_str(&add));
    let value = show_json(dir, "Desk");
    assert_eq!(value["protocol_config"]["view_only"], true);

    let off = run_cli(&["update", "Desk", "--rdp-view-only", "false"], Some(dir));
    assert!(off.status.success(), "{}", stderr_str(&off));
    let value = show_json(dir, "Desk");
    assert_eq!(value["protocol_config"]["view_only"], false);

    let on = run_cli(&["update", "Desk", "--rdp-view-only"], Some(dir));
    assert!(on.status.success(), "{}", stderr_str(&on));
    let value = show_json(dir, "Desk");
    assert_eq!(value["protocol_config"]["view_only"], true);
}

#[test]
fn update_turns_ssh_switches_off() {
    let temp_dir = TempDir::new().expect("Failed to create temp dir");
    let dir = temp_dir.path();

    let add = run_cli(
        &[
            "add",
            "-n",
            "web",
            "-H",
            "web.example.com",
            "--x11-forwarding",
            "--compression",
            "--ssh-verbose",
        ],
        Some(dir),
    );
    assert!(add.status.success(), "{}", stderr_str(&add));

    let off = run_cli(
        &[
            "update",
            "web",
            "--x11-forwarding",
            "false",
            "--compression",
            "false",
            "--ssh-verbose",
            "false",
            "--agent-forwarding",
        ],
        Some(dir),
    );
    assert!(off.status.success(), "{}", stderr_str(&off));
    let rustconn_core::models::ProtocolConfig::Ssh(cfg) =
        load_connection(dir, "web").protocol_config
    else {
        panic!("web is an SSH connection");
    };
    assert!(!cfg.x11_forwarding);
    assert!(!cfg.compression);
    assert!(!cfg.verbose);
    assert!(cfg.agent_forwarding);
}

// ============================================================================
// Small CLI fixes (0.26.5): Web/Zero Trust ports, flags, export selection, icons
// ============================================================================

fn add_ok(args: &[&str], dir: &std::path::Path) -> String {
    let out = run_cli(args, Some(dir));
    assert!(out.status.success(), "{args:?}: {}", stderr_str(&out));
    stdout_str(&out)
}

/// I4: the port of a Web connection is its URL's, in storage and in output.
#[test]
fn a_web_connection_takes_its_port_from_the_url() {
    let temp_dir = TempDir::new().expect("Failed to create temp dir");
    let dir = temp_dir.path();
    let stdout = add_ok(
        &[
            "add",
            "--name",
            "cockpit",
            "-H",
            "https://203.0.113.10:9090",
            "-P",
            "web",
        ],
        dir,
    );
    assert!(stdout.contains(" https://203.0.113.10:9090)"), "{stdout}");
    assert!(!stdout.contains(":9090:"), "{stdout}");
    assert_eq!(load_connection(dir, "cockpit").port, 9090);
    assert_eq!(show_json(dir, "cockpit")["port"], 9090);

    add_ok(
        &[
            "add",
            "--name",
            "plain",
            "-H",
            "http://intranet.lan",
            "-P",
            "web",
        ],
        dir,
    );
    assert_eq!(load_connection(dir, "plain").port, 80);

    add_ok(
        &["update", "plain", "-H", "https://intranet.lan:8443/app"],
        dir,
    );
    assert_eq!(load_connection(dir, "plain").port, 8443);
}

/// M1: a Zero Trust connection stores no placeholder port and prints none.
#[test]
fn a_zero_trust_connection_has_no_port() {
    let temp_dir = TempDir::new().expect("Failed to create temp dir");
    let dir = temp_dir.path();
    let stdout = add_ok(
        &[
            "add",
            "--name",
            "ssm",
            "-P",
            "zt",
            "--provider",
            "aws_ssm",
            "-H",
            "i-0123456789abcdef0",
            "--group",
            "cloud",
        ],
        dir,
    );
    assert!(stdout.contains("i-0123456789abcdef0)"), "{stdout}");
    assert!(!stdout.contains(":22"), "{stdout}");
    assert_eq!(load_connection(dir, "ssm").port, 0);
    assert!(show_json(dir, "ssm")["port"].is_null());

    let list = run_cli(&["list", "--format", "json"], Some(dir));
    let list: serde_json::Value = serde_json::from_str(&stdout_str(&list)).expect("JSON");
    assert!(list[0]["port"].is_null(), "{list}");
    let csv = stdout_str(&run_cli(&["list", "--format", "csv"], Some(dir)));
    assert!(csv.contains("ssm,i-0123456789abcdef0,,zerotrust"), "{csv}");

    let group = run_cli(&["group", "show", "cloud", "--format", "json"], Some(dir));
    let group: serde_json::Value = serde_json::from_str(&stdout_str(&group)).expect("JSON");
    assert!(group["connections"][0]["port"].is_null(), "{group}");
}

/// M3: `duplicate --name`, a positional connection for `tag add/remove`, and
/// a pointer to `--new-name` when `update` is given `--name`.
#[test]
fn rename_and_tag_flags_match_the_other_commands() {
    let temp_dir = TempDir::new().expect("Failed to create temp dir");
    let dir = temp_dir.path();
    add_ok(&["add", "--name", "web", "-H", "web.lan"], dir);

    add_ok(&["duplicate", "web", "--name", "web-2"], dir);
    load_connection(dir, "web-2");
    add_ok(&["duplicate", "web"], dir);
    load_connection(dir, "web (copy)");

    add_ok(&["tag", "add", "web", "--tag", "prod"], dir);
    add_ok(
        &["tag", "add", "--connection", "web", "--tag", "linux"],
        dir,
    );
    assert_eq!(load_connection(dir, "web").tags, ["prod", "linux"]);
    add_ok(&["tag", "remove", "web", "-t", "prod"], dir);
    assert_eq!(load_connection(dir, "web").tags, ["linux"]);
    let both = run_cli(
        &["tag", "add", "web", "--connection", "web", "--tag", "x"],
        Some(dir),
    );
    assert!(!both.status.success());

    let out = run_cli(&["update", "web", "--name", "web-1"], Some(dir));
    assert_eq!(
        out.status.code(),
        Some(2),
        "a usage error keeps clap's status"
    );
    let stderr = stderr_str(&out);
    assert!(stderr.contains("unexpected argument '--name'"), "{stderr}");
    assert!(stderr.contains("--new-name"), "{stderr}");
    // No tip where `--new-name` does not exist.
    let out = run_cli(&["show", "web", "--name", "x"], Some(dir));
    assert!(
        !stderr_str(&out).contains("--new-name"),
        "{}",
        stderr_str(&out)
    );
}

/// Two groups, `prod` and its subgroup `eu`, with SSH and VNC connections.
fn export_fixture(dir: &std::path::Path) {
    add_ok(&["group", "create", "--name", "prod"], dir);
    add_ok(
        &["group", "create", "--name", "eu", "--parent", "prod"],
        dir,
    );
    add_ok(
        &[
            "add", "--name", "a", "-H", "a.lan", "--group", "prod", "--tags", "db",
        ],
        dir,
    );
    add_ok(&["add", "--name", "b", "-H", "b.lan", "--group", "eu"], dir);
    add_ok(&["add", "--name", "c", "-H", "c.lan", "--tags", "db"], dir);
    add_ok(
        &[
            "add", "--name", "v1", "-H", "v1.lan", "-P", "vnc", "--group", "prod",
        ],
        dir,
    );
    add_ok(
        &[
            "add", "--name", "v2", "-H", "v2.lan", "-P", "vnc", "--group", "eu",
        ],
        dir,
    );
}

/// M4: one summary line for the connections the format cannot hold, the
/// details under `-v`; `--group` takes the subgroups along.
#[test]
fn export_sums_up_what_it_skipped() {
    let temp_dir = TempDir::new().expect("Failed to create temp dir");
    let dir = temp_dir.path();
    export_fixture(dir);
    let file = dir.join("prod.conf");
    let file_arg = file.to_str().expect("utf-8 path");
    let out = run_cli(
        &[
            "export",
            "-f",
            "ssh-config",
            "-o",
            file_arg,
            "--group",
            "prod",
        ],
        Some(dir),
    );
    assert!(out.status.success(), "{}", stderr_str(&out));
    let written = std::fs::read_to_string(&file).expect("export written");
    assert!(
        written.contains("a.lan") && written.contains("b.lan"),
        "{written}"
    );
    assert!(!written.contains("c.lan"), "{written}");
    let stderr = stderr_str(&out);
    assert_eq!(
        stderr
            .matches("Skipped 2 connection(s) not supported by")
            .count(),
        1,
        "{stderr}"
    );
    assert!(!stderr.contains("'v1'"), "details only under -v: {stderr}");

    let out = run_cli(
        &[
            "-v",
            "export",
            "-f",
            "ssh-config",
            "-o",
            file_arg,
            "--group",
            "prod",
        ],
        Some(dir),
    );
    assert!(stderr_str(&out).contains("'v1'"), "{}", stderr_str(&out));
}

/// M4: `export --tag`, both selections together, and a selection of nothing.
#[test]
fn export_selects_by_tag() {
    let temp_dir = TempDir::new().expect("Failed to create temp dir");
    let dir = temp_dir.path();
    export_fixture(dir);
    let file = dir.join("db.conf");
    let file_arg = file.to_str().expect("utf-8 path");
    let out = run_cli(
        &["export", "-f", "ssh-config", "-o", file_arg, "--tag", "DB"],
        Some(dir),
    );
    assert!(out.status.success(), "{}", stderr_str(&out));
    let written = std::fs::read_to_string(&file).expect("export written");
    assert!(
        written.contains("a.lan") && written.contains("c.lan"),
        "{written}"
    );
    assert!(!written.contains("b.lan"), "{written}");

    let out = run_cli(
        &[
            "export",
            "-f",
            "ssh-config",
            "-o",
            file_arg,
            "--group",
            "eu",
            "--tag",
            "db",
        ],
        Some(dir),
    );
    assert!(!out.status.success(), "an empty selection is an error");
    let out = run_cli(
        &[
            "export",
            "-f",
            "ssh-config",
            "-o",
            file_arg,
            "--group",
            "nope",
        ],
        Some(dir),
    );
    assert!(
        stderr_str(&out).contains("Group not found"),
        "{}",
        stderr_str(&out)
    );
}

/// M5: an emoji icon keeps its variation selector (U+FE0F), which asks for
/// the colour presentation on tabs.
#[test]
fn an_icon_keeps_its_emoji_variation_selector() {
    let temp_dir = TempDir::new().expect("Failed to create temp dir");
    let dir = temp_dir.path();
    add_ok(
        &[
            "add",
            "--name",
            "k",
            "-H",
            "k.lan",
            "--icon",
            "\u{2638}\u{FE0F}",
        ],
        dir,
    );
    assert_eq!(
        load_connection(dir, "k").icon.as_deref(),
        Some("\u{2638}\u{FE0F}")
    );
    add_ok(&["update", "k", "--icon", "\u{26A0}\u{FE0F}"], dir);
    assert_eq!(
        load_connection(dir, "k").icon.as_deref(),
        Some("\u{26A0}\u{FE0F}")
    );
    assert_eq!(show_json(dir, "k")["icon"], "\u{26A0}\u{FE0F}");
}

/// Issues #464 and #465: the erase keys of a Serial console and the Jump Host
/// opt-out can be set from the CLI, changed by `update`, and read by `show`.
#[test]
fn add_and_update_set_erase_keys_and_the_jump_host_opt_out() {
    use rustconn_core::config::ConfigManager;
    use rustconn_core::models::{BackspaceSends, DeleteSends, ProtocolConfig};

    let temp_dir = TempDir::new().expect("Failed to create temp dir");
    let config_dir = temp_dir.path();
    let console = run_cli(
        &[
            "add",
            "--name",
            "switch",
            "--protocol",
            "serial",
            "--host",
            "localhost",
            "--device",
            "/dev/ttyUSB0",
            "--backspace-sends",
            "backspace",
        ],
        Some(config_dir),
    );
    assert!(console.status.success(), "{}", stderr_str(&console));
    let gateway = run_cli(
        &[
            "add",
            "--name",
            "db-1",
            "--protocol",
            "ssh",
            "--host",
            "db-1.example.com",
            "--offer-as-jump-host",
            "false",
        ],
        Some(config_dir),
    );
    assert!(gateway.status.success(), "{}", stderr_str(&gateway));

    let manager = ConfigManager::with_config_dir(config_dir.to_path_buf());
    let connections = manager.load_connections().expect("load connections");
    let switch = connections
        .iter()
        .find(|c| c.name == "switch")
        .expect("switch");
    let ProtocolConfig::Serial(serial) = &switch.protocol_config else {
        panic!("switch is a Serial connection");
    };
    assert_eq!(serial.backspace_sends, BackspaceSends::Backspace);
    assert_eq!(serial.delete_sends, DeleteSends::Automatic);
    let db = connections.iter().find(|c| c.name == "db-1").expect("db-1");
    assert!(!db.offer_as_jump_host);

    let json = run_cli(&["show", "db-1", "--format", "json"], Some(config_dir));
    assert!(json.status.success(), "{}", stderr_str(&json));
    let value: serde_json::Value =
        serde_json::from_str(&stdout_str(&json)).expect("show prints JSON");
    assert_eq!(value["offer_as_jump_host"], false);

    let update = run_cli(
        &["update", "switch", "--delete-sends", "delete"],
        Some(config_dir),
    );
    assert!(update.status.success(), "{}", stderr_str(&update));
    let reopen = run_cli(
        &["update", "db-1", "--offer-as-jump-host", "true"],
        Some(config_dir),
    );
    assert!(reopen.status.success(), "{}", stderr_str(&reopen));

    let connections = manager.load_connections().expect("load connections");
    let switch = connections
        .iter()
        .find(|c| c.name == "switch")
        .expect("switch");
    let ProtocolConfig::Serial(serial) = &switch.protocol_config else {
        panic!("switch is a Serial connection");
    };
    // `update` changes the key it was given and keeps the other.
    assert_eq!(serial.backspace_sends, BackspaceSends::Backspace);
    assert_eq!(serial.delete_sends, DeleteSends::Delete);
    let db = connections.iter().find(|c| c.name == "db-1").expect("db-1");
    assert!(db.offer_as_jump_host);
}
/// Issue #465: a group's Jump Host choice is set by `group create` and
/// `group edit`, read by `group show`, and `inherit` clears it.
#[test]
fn group_create_edit_and_show_carry_the_jump_host_choice() {
    use rustconn_core::config::ConfigManager;
    let temp_dir = TempDir::new().expect("Failed to create temp dir");
    let dir = temp_dir.path();
    let load = |name: &str| {
        ConfigManager::with_config_dir(dir.to_path_buf())
            .load_groups()
            .expect("load groups")
            .into_iter()
            .find(|g| g.name == name)
            .expect("group exists")
            .offer_as_jump_host
    };
    let show = |name: &str| {
        let out = add_ok(&["group", "show", name, "--format", "json"], dir);
        serde_json::from_str::<serde_json::Value>(&out).expect("group show prints JSON")
            ["offer_as_jump_host"]
            .clone()
    };

    add_ok(&["group", "create", "--name", "plain"], dir);
    assert_eq!(load("plain"), None);
    assert_eq!(show("plain"), serde_json::Value::Null);

    add_ok(
        &[
            "group",
            "create",
            "--name",
            "prod",
            "--offer-as-jump-host",
            "false",
        ],
        dir,
    );
    assert_eq!(load("prod"), Some(false));
    assert_eq!(show("prod"), false);

    add_ok(
        &["group", "edit", "prod", "--offer-as-jump-host", "true"],
        dir,
    );
    assert_eq!(load("prod"), Some(true));
    assert_eq!(show("prod"), true);

    add_ok(
        &["group", "edit", "prod", "--offer-as-jump-host", "inherit"],
        dir,
    );
    assert_eq!(load("prod"), None);
    assert_eq!(show("prod"), serde_json::Value::Null);

    let bad = run_cli(
        &["group", "edit", "prod", "--offer-as-jump-host", "maybe"],
        Some(dir),
    );
    assert!(!bad.status.success());
}

/// `group add-connection`, `group remove-connection` and `group edit` bump
/// the `updated_at` of what they change. The merged save gives a connection
/// or group that another process changed meanwhile to the newer stamp, so
/// without the bump the command would lose its change to that edit and still
/// report success.
#[test]
fn group_commands_bump_the_updated_at_of_what_they_change() {
    use rustconn_core::config::ConfigManager;
    let temp_dir = TempDir::new().expect("Failed to create temp dir");
    let dir = temp_dir.path();
    let group_stamp = || {
        ConfigManager::with_config_dir(dir.to_path_buf())
            .load_groups()
            .expect("load groups")
            .into_iter()
            .find(|g| g.name == "prod")
            .expect("prod is saved")
            .updated_at
    };
    let membership = |command: &str| {
        add_ok(
            &["group", command, "--group", "prod", "--connection", "web"],
            dir,
        );
    };
    add_ok(&["group", "create", "--name", "prod"], dir);
    add_ok(&["add", "--name", "web", "--host", "web.example.com"], dir);

    let created = load_connection(dir, "web").updated_at;
    membership("add-connection");
    let added = load_connection(dir, "web");
    assert!(added.group_id.is_some(), "web was not added to prod");
    assert!(added.updated_at > created, "add-connection kept {created}");

    membership("remove-connection");
    let removed = load_connection(dir, "web");
    assert_eq!(removed.group_id, None);
    assert!(
        removed.updated_at > added.updated_at,
        "remove-connection kept {}",
        added.updated_at
    );

    let before = group_stamp();
    add_ok(&["group", "edit", "prod", "--description", "web tier"], dir);
    assert!(group_stamp() > before, "group edit kept {before}");
}

/// `group edit --parent` refuses a move that would make the hierarchy loop:
/// the group itself or one of its subgroups as the new parent.
#[test]
fn group_edit_parent_rejects_a_cycle() {
    let temp_dir = TempDir::new().expect("Failed to create temp dir");
    let dir = temp_dir.path();
    add_ok(&["group", "create", "--name", "prod"], dir);
    add_ok(
        &["group", "create", "--name", "eu", "--parent", "prod"],
        dir,
    );
    for parent in ["prod", "eu"] {
        let out = run_cli(&["group", "edit", "prod", "--parent", parent], Some(dir));
        assert!(!out.status.success(), "--parent {parent} was accepted");
        assert!(
            stderr_str(&out).contains("Cannot move group"),
            "{}",
            stderr_str(&out)
        );
    }
    let out = add_ok(&["group", "show", "prod", "--format", "json"], dir);
    let shown: serde_json::Value = serde_json::from_str(&out).expect("group show prints JSON");
    assert_eq!(shown["parent_id"], serde_json::Value::Null, "{out}");
}

/// A group tree for the `group delete` tests: `prod` with the sub-group `eu`,
/// a separate `other`, and a connection in each plus one ungrouped.
fn group_delete_fixture(dir: &std::path::Path) {
    add_ok(&["group", "create", "--name", "prod"], dir);
    add_ok(
        &["group", "create", "--name", "eu", "--parent", "prod"],
        dir,
    );
    add_ok(&["group", "create", "--name", "other"], dir);
    for (name, group) in [("web", "prod"), ("db", "eu"), ("keep", "other")] {
        add_ok(
            &[
                "add",
                "--name",
                name,
                "--host",
                "h.example.com",
                "--group",
                group,
            ],
            dir,
        );
    }
    add_ok(&["add", "--name", "loose", "--host", "h.example.com"], dir);
}

fn saved_group_names(dir: &std::path::Path) -> Vec<String> {
    let mut names: Vec<String> =
        rustconn_core::config::ConfigManager::with_config_dir(dir.to_path_buf())
            .load_groups()
            .expect("load groups")
            .into_iter()
            .map(|g| g.name)
            .collect();
    names.sort();
    names
}

/// `group delete --cascade --force` takes the group, its sub-group and their
/// connections, and leaves other groups and their connections alone.
#[test]
fn group_delete_cascade_removes_the_subtree_only() {
    let temp_dir = TempDir::new().expect("Failed to create temp dir");
    let dir = temp_dir.path();
    group_delete_fixture(dir);

    let out = add_ok(&["group", "delete", "prod", "--cascade", "--force"], dir);
    assert!(
        out.contains("1 sub-group(s) and 2 connection(s)"),
        "the summary must count what goes: {out}"
    );
    assert_eq!(saved_group_names(dir), ["other"]);
    let mut left = saved_connection_names(dir);
    left.sort();
    assert_eq!(left, ["keep", "loose"]);
    assert!(load_connection(dir, "keep").group_id.is_some());
}

/// Without a terminal and without `--force`, `--cascade` refuses and deletes
/// nothing; `--force` alone is a usage error.
#[test]
fn group_delete_cascade_refuses_without_a_terminal() {
    let temp_dir = TempDir::new().expect("Failed to create temp dir");
    let dir = temp_dir.path();
    group_delete_fixture(dir);

    let out = run_cli(&["group", "delete", "prod", "--cascade"], Some(dir));
    assert!(!out.status.success(), "a cascade without a terminal ran");
    assert!(stderr_str(&out).contains("--force"), "{}", stderr_str(&out));
    assert_eq!(saved_group_names(dir), ["eu", "other", "prod"]);
    assert_eq!(saved_connection_names(dir).len(), 4);

    let out = run_cli(&["group", "delete", "prod", "--force"], Some(dir));
    assert!(
        !out.status.success(),
        "--force without --cascade was accepted"
    );
    assert_eq!(saved_group_names(dir), ["eu", "other", "prod"]);
}

/// Plain `group delete` keeps its behaviour: the connections become ungrouped,
/// the child group moves to the deleted group's parent, nothing else goes.
#[test]
fn group_delete_without_cascade_keeps_connections_and_children() {
    let temp_dir = TempDir::new().expect("Failed to create temp dir");
    let dir = temp_dir.path();
    group_delete_fixture(dir);

    add_ok(&["group", "delete", "prod"], dir);
    assert_eq!(saved_group_names(dir), ["eu", "other"]);
    assert_eq!(saved_connection_names(dir).len(), 4);
    assert_eq!(load_connection(dir, "web").group_id, None);
    let eu = rustconn_core::config::ConfigManager::with_config_dir(dir.to_path_buf())
        .load_groups()
        .expect("load groups")
        .into_iter()
        .find(|g| g.name == "eu")
        .expect("eu is kept");
    assert_eq!(eu.parent_id, None);
    assert_eq!(load_connection(dir, "db").group_id, Some(eu.id));
}

/// `group delete --help` states what a plain delete does with the group's
/// connections and child groups.
#[test]
fn group_delete_help_states_plain_delete_semantics() {
    let out = run_cli(&["group", "delete", "--help"], None);
    assert!(out.status.success(), "group delete --help failed");
    let stdout = stdout_str(&out);
    assert!(stdout.contains("connections become ungrouped"), "{stdout}");
    assert!(
        stdout.contains("child groups move to its parent"),
        "{stdout}"
    );
}

/// `test --group`: the group's own connections, as `list --group` picks them.
/// `up` listens, `down` is a closed port, `nested` sits in a sub-group and
/// `outside` in no group, so neither of those two may appear.
#[test]
fn test_group_tests_the_connections_list_group_shows() {
    let temp_dir = TempDir::new().expect("Failed to create temp dir");
    let dir = temp_dir.path();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind a listener");
    let open = listener
        .local_addr()
        .expect("listener address")
        .port()
        .to_string();
    let closed = {
        let probe = std::net::TcpListener::bind("127.0.0.1:0").expect("bind a probe");
        probe
            .local_addr()
            .expect("probe address")
            .port()
            .to_string()
    };
    add_ok(&["group", "create", "--name", "lab"], dir);
    add_ok(
        &["group", "create", "--name", "lab-sub", "--parent", "lab"],
        dir,
    );
    for (name, port, group) in [
        ("up", &open, Some("lab")),
        ("down", &closed, Some("lab")),
        ("nested", &open, Some("lab-sub")),
        ("outside", &closed, None),
    ] {
        let mut args = vec![
            "add",
            "-n",
            name,
            "-H",
            "127.0.0.1",
            "-P",
            "telnet",
            "-p",
            port.as_str(),
        ];
        if let Some(group) = group {
            args.extend(["--group", group]);
        }
        add_ok(&args, dir);
    }

    let out = run_cli(
        &["test", "--group", "LAB", "-t", "3", "-f", "json"],
        Some(dir),
    );
    assert_eq!(out.status.code(), Some(2), "{}", stderr_str(&out));
    let summary: serde_json::Value =
        serde_json::from_str(&stdout_str(&out)).expect("test --group prints JSON");
    assert_eq!(summary["total"], 2, "{summary}");
    assert_eq!(summary["passed"], 1, "{summary}");
    assert_eq!(summary["failed"], 1, "{summary}");
    let mut rows: Vec<(String, String)> = summary["results"]
        .as_array()
        .expect("results")
        .iter()
        .map(|r| {
            (
                r["connection_name"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
                r["status"].as_str().unwrap_or_default().to_string(),
            )
        })
        .collect();
    rows.sort();
    assert_eq!(
        rows,
        [
            ("down".to_string(), "failed".to_string()),
            ("up".to_string(), "ok".to_string())
        ]
    );

    let out = run_cli(&["test", "--group", "lab-sub", "-f", "csv"], Some(dir));
    assert!(out.status.success(), "{}", stderr_str(&out));
    let csv = stdout_str(&out);
    assert_eq!(csv.lines().count(), 2, "{csv}");
    assert!(
        csv.lines()
            .nth(1)
            .is_some_and(|row| row.starts_with("nested,true,")),
        "{csv}"
    );

    drop(listener);
}

/// `test --group` with an unknown or an empty group fails with exit code 2,
/// like an unknown connection; clap wants exactly one of a name or `--group`.
#[test]
fn test_group_refuses_what_it_cannot_test() {
    let temp_dir = TempDir::new().expect("Failed to create temp dir");
    let dir = temp_dir.path();
    add_ok(&["group", "create", "--name", "lab"], dir);
    add_ok(&["group", "create", "--name", "empty"], dir);
    add_ok(
        &["add", "-n", "up", "-H", "127.0.0.1", "--group", "lab"],
        dir,
    );

    for (group, expected) in [
        ("nope", "Group not found: nope"),
        ("empty", "no connections"),
    ] {
        let out = run_cli(&["test", "--group", group], Some(dir));
        assert_eq!(out.status.code(), Some(2), "--group {group}");
        assert!(stderr_str(&out).contains(expected), "{}", stderr_str(&out));
    }

    let both = run_cli(&["test", "up", "--group", "lab"], Some(dir));
    assert!(
        !both.status.success(),
        "a name and --group were both accepted"
    );
    let neither = run_cli(&["test"], Some(dir));
    assert!(!neither.status.success(), "test ran with no target");
}

/// Subcommands that had no test at all: on an empty configuration each list
/// command succeeds, and each lookup of a missing entry fails with a message
/// that names it, never with a panic.
#[test]
fn untested_subcommands_answer_on_an_empty_configuration() {
    let scratch = TempDir::new().expect("temp dir");
    let dir = scratch.path();

    for args in [
        &["template", "list"][..],
        &["cluster", "list"],
        &["var", "list"],
        &["smart-folder", "list"],
        &["history", "list"],
        &["stats"],
        &["codec", "--help"],
    ] {
        let out = run_cli(args, Some(dir));
        assert!(out.status.success(), "{args:?}: {}", stderr_str(&out));
    }

    for (args, expected) in [
        (&["template", "show", "nope"][..], "not found"),
        (&["cluster", "show", "nope"], "not found"),
        (&["var", "show", "nope"], "not found"),
        (&["smart-folder", "show", "nope"], "not found"),
        (&["history", "show", "nope"], "Invalid UUID"),
        (&["wol", "nope"], "not found"),
    ] {
        let out = run_cli(args, Some(dir));
        let stderr = stderr_str(&out);
        assert!(!out.status.success(), "{args:?} succeeded");
        assert!(stderr.contains(expected), "{args:?}: {stderr}");
        assert!(!stderr.contains("panicked"), "{args:?} panicked: {stderr}");
    }
}

/// Round trips through the subcommands that had no test: each step must
/// succeed, and the state it changes must be visible to the next command.
#[test]
fn cluster_template_and_var_round_trip_through_the_cli() {
    let scratch = TempDir::new().expect("temp dir");
    let dir = Some(scratch.path());
    let ok = |args: &[&str]| {
        let out = run_cli(args, dir);
        assert!(out.status.success(), "{args:?}: {}", stderr_str(&out));
        stdout_str(&out)
    };

    ok(&["var", "set", "region", "eu-west"]);
    assert!(ok(&["var", "show", "region"]).contains("eu-west"));
    assert!(ok(&["var", "list"]).contains("region"));
    ok(&["var", "delete", "region"]);
    assert!(!run_cli(&["var", "show", "region"], dir).status.success());

    ok(&[
        "template",
        "create",
        "--name",
        "edge",
        "--host",
        "edge.test",
    ]);
    assert!(ok(&["template", "list"]).contains("edge"));
    assert!(ok(&["template", "show", "edge"]).contains("edge.test"));
    ok(&["template", "delete", "edge"]);
    assert!(!run_cli(&["template", "show", "edge"], dir).status.success());

    ok(&[
        "add",
        "--name",
        "node1",
        "--host",
        "10.0.0.1",
        "--protocol",
        "rdp",
    ]);
    ok(&[
        "cluster",
        "create",
        "--name",
        "pool",
        "--connections",
        "node1",
    ]);
    assert!(ok(&["cluster", "list"]).contains("pool"));
    assert!(ok(&["cluster", "show", "pool"]).contains("node1"));
    ok(&["cluster", "delete", "pool"]);
    assert!(!run_cli(&["cluster", "show", "pool"], dir).status.success());
}

/// `pin`, `unpin` and `move` change one connection and leave the rest alone.
#[test]
fn pin_unpin_and_move_change_a_saved_connection() {
    let scratch = TempDir::new().expect("temp dir");
    let dir = Some(scratch.path());
    let ok = |args: &[&str]| {
        let out = run_cli(args, dir);
        assert!(out.status.success(), "{args:?}: {}", stderr_str(&out));
        stdout_str(&out)
    };

    ok(&[
        "add",
        "--name",
        "node1",
        "--host",
        "10.0.0.1",
        "--protocol",
        "rdp",
    ]);
    ok(&["pin", "node1"]);
    ok(&["unpin", "node1"]);
    ok(&["move", "node1", "--group", "lab"]);
    assert!(ok(&["list", "--group", "lab"]).contains("node1"));

    for args in [&["pin", "ghost"][..], &["unpin", "ghost"]] {
        let out = run_cli(args, dir);
        assert!(!out.status.success(), "{args:?} succeeded");
        assert!(!stderr_str(&out).contains("panicked"), "{args:?}");
    }
}

/// `dynamic-folder` used to panic without a Tokio runtime and never saved what
/// `set` and `remove` changed; `recording list` has nothing to set up.
#[test]
fn dynamic_folder_set_and_remove_persist_and_recording_lists() {
    let scratch = TempDir::new().expect("temp dir");
    let dir = Some(scratch.path());
    let ok = |args: &[&str]| {
        let out = run_cli(args, dir);
        assert!(out.status.success(), "{args:?}: {}", stderr_str(&out));
        stdout_str(&out)
    };

    assert!(ok(&["dynamic-folder", "list", "--format", "table"]).contains("No dynamic folders"));
    assert_eq!(ok(&["dynamic-folder", "list"]).trim(), "[]");
    let json = ok(&["dynamic-folder", "list", "--format", "json"]);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&json).unwrap(),
        serde_json::json!([])
    );
    ok(&["group", "create", "--name", "inventory"]);
    ok(&["dynamic-folder", "set", "inventory", "--script", "true"]);
    // A second process sees the saved configuration.
    assert!(ok(&["dynamic-folder", "list"]).contains("inventory"));
    assert!(ok(&["dynamic-folder", "show", "inventory"]).contains("true"));
    ok(&["dynamic-folder", "remove", "inventory"]);
    assert!(ok(&["dynamic-folder", "list", "--format", "table"]).contains("No dynamic folders"));
    ok(&["recording", "list"]);
}

/// The offline paths of `recording import`/`delete`, `codec download-h264` and
/// `wol`: none of them may reach the network, and a bad input is an error that
/// names the problem, never a panic.
#[test]
fn recording_codec_and_wol_work_offline() {
    let scratch = TempDir::new().expect("temp dir");
    let dir = Some(scratch.path());
    let ok = |args: &[&str]| {
        let out = run_cli(args, dir);
        assert!(out.status.success(), "{args:?}: {}", stderr_str(&out));
        stdout_str(&out)
    };

    // Import a scriptreplay pair, see it listed, then delete it by name.
    let data = scratch.path().join("session.data");
    let timing = scratch.path().join("session.timing");
    std::fs::write(&data, "Script started\nhello\n").expect("write data file");
    std::fs::write(&timing, "0.1 6\n0.2 6\n").expect("write timing file");
    let imported = ok(&[
        "recording",
        "import",
        data.to_str().expect("utf-8 path"),
        timing.to_str().expect("utf-8 path"),
    ]);
    let name = imported
        .split('\'')
        .nth(1)
        .unwrap_or_else(|| panic!("no recording name in: {imported}"))
        .to_string();
    assert!(ok(&["recording", "list"]).contains(&name));
    assert!(ok(&["recording", "delete", &name, "--force"]).contains("Deleted"));
    let gone = run_cli(&["recording", "delete", &name, "--force"], dir);
    assert!(
        !gone.status.success(),
        "a deleted recording was found again"
    );
    assert!(stderr_str(&gone).contains("not found"));

    let missing = run_cli(
        &["recording", "import", "/nonexistent/a", "/nonexistent/b"],
        dir,
    );
    assert!(!missing.status.success());
    assert!(!stderr_str(&missing).contains("panicked"));

    // Without the licence flag the download prints what it would do and stops.
    let notice = ok(&["codec", "download-h264"]);
    assert!(
        notice.contains("--accept-cisco-license"),
        "no licence notice: {notice}"
    );

    // A malformed address is rejected before anything is sent.
    let bad = run_cli(&["wol", "not-a-mac"], dir);
    assert!(!bad.status.success());
    assert!(!stderr_str(&bad).contains("panicked"));
}

/// A recording whose timing file claims more bytes than the data file holds is
/// refused, and `delete` without `--force` leaves the recording alone when the
/// answer is not yes.
#[test]
fn recording_import_validates_timing_and_delete_asks_first() {
    let temp = TempDir::new().expect("temp dir");
    let dir = temp.path();
    let data = dir.join("s.data");
    let good = dir.join("good.timing");
    let bad = dir.join("bad.timing");
    std::fs::write(&data, "hello").expect("write data");
    std::fs::write(&good, "0.1 5\n").expect("write timing");
    std::fs::write(&bad, "0.1 50\n").expect("write timing");
    let path = |p: &std::path::Path| p.to_string_lossy().into_owned();

    let refused = run_cli(
        &["recording", "import", &path(&data), &path(&bad)],
        Some(dir),
    );
    assert!(!refused.status.success(), "a timing file past the data");
    assert!(!stderr_str(&refused).contains("panicked"));

    let imported = run_cli(
        &["recording", "import", &path(&data), &path(&good)],
        Some(dir),
    );
    assert!(imported.status.success(), "{}", stderr_str(&imported));

    let declined = run_cli_with_stdin(&["recording", "delete", "imported_s"], dir, "n\n");
    assert!(declined.status.success());
    assert!(stdout_str(&declined).contains("Aborted"));
    let listed = run_cli(&["recording", "list"], Some(dir));
    assert!(stdout_str(&listed).contains("imported_s"), "still listed");

    let confirmed = run_cli_with_stdin(&["recording", "delete", "imported_s"], dir, "y\n");
    assert!(stdout_str(&confirmed).contains("Deleted"));
}

/// A connection with no Wake-on-LAN setup is an error that says so, and
/// nothing is sent.
#[test]
fn wol_for_a_connection_without_wol_config_says_so() {
    let temp = TempDir::new().expect("temp dir");
    let dir = temp.path();
    let added = run_cli(
        &[
            "add",
            "--name",
            "plain",
            "--protocol",
            "ssh",
            "--host",
            "plain.example.com",
        ],
        Some(dir),
    );
    assert!(added.status.success(), "{}", stderr_str(&added));

    let output = run_cli(&["wol", "plain"], Some(dir));
    assert!(!output.status.success());
    let stderr = stderr_str(&output);
    assert!(stderr.contains("Wake-on-LAN"), "stderr: {stderr}");
    assert!(!stdout_str(&output).contains("Sending"), "nothing is sent");
}

/// A MAC address needs no configuration: the packet goes to the broadcast
/// address given, here the loopback, so the test stays on the machine.
#[test]
fn wol_sends_to_the_given_address() {
    let output = run_cli(
        &["wol", "AA:BB:CC:DD:EE:FF", "-b", "127.0.0.1", "-p", "9"],
        None,
    );
    assert!(output.status.success(), "{}", stderr_str(&output));
    let stdout = stdout_str(&output);
    assert!(
        stdout.contains("MAC Address: AA:BB:CC:DD:EE:FF"),
        "{stdout}"
    );
    assert!(stdout.contains("127.0.0.1:9"), "{stdout}");
    assert!(stdout.contains("sent successfully"), "{stdout}");
}

/// `list --group --recursive` takes in the sub-groups' connections; without
/// it only the group's own. `test --group` on a group whose connections are
/// all in sub-groups points at `--recursive`, and `--recursive` needs a group.
#[test]
fn group_filters_reach_subgroups_with_recursive() {
    let temp = TempDir::new().expect("temp dir");
    let dir = temp.path();
    for args in [
        &["group", "create", "--name", "Top"][..],
        &["group", "create", "--name", "Child", "--parent", "Top"][..],
        &[
            "add",
            "--name",
            "deep",
            "--host",
            "deep.example.com",
            "--group",
            "Child",
        ][..],
    ] {
        let out = run_cli(args, Some(dir));
        assert!(out.status.success(), "{args:?}: {}", stderr_str(&out));
    }

    let own = run_cli(&["list", "--group", "Top", "--format", "csv"], Some(dir));
    assert!(own.status.success(), "{}", stderr_str(&own));
    assert!(!stdout_str(&own).contains("deep"), "{}", stdout_str(&own));
    let all = run_cli(
        &["list", "--group", "Top", "--recursive", "--format", "csv"],
        Some(dir),
    );
    assert!(all.status.success(), "{}", stderr_str(&all));
    assert!(stdout_str(&all).contains("deep"), "{}", stdout_str(&all));

    let tested = run_cli(&["test", "--group", "Top"], Some(dir));
    assert!(!tested.status.success());
    assert!(
        stderr_str(&tested).contains("--recursive"),
        "{}",
        stderr_str(&tested)
    );

    let no_group = run_cli(&["list", "--recursive"], Some(dir));
    assert!(!no_group.status.success(), "--recursive alone is refused");
}

/// `--icon` is checked the way the GUI's Icon field checks it, and a Font
/// Awesome name the GUI does not bundle gets a warning instead of a silent
/// empty icon.
#[test]
fn icons_are_checked_like_the_gui_checks_them() {
    let temp = TempDir::new().expect("temp dir");
    let dir = temp.path();
    let add = |name: &str, icon: &str| {
        run_cli(
            &[
                "add",
                "--name",
                name,
                "--host",
                "icon.example.com",
                "--icon",
                icon,
            ],
            Some(dir),
        )
    };

    let bundled = add("u", "fa-brands-ubuntu-symbolic");
    assert!(bundled.status.success(), "{}", stderr_str(&bundled));
    assert!(!stderr_str(&bundled).contains("Warning"));

    let typo = add("t", "fa-brands-ubunto-symbolic");
    assert!(typo.status.success(), "a warning, not an error");
    assert!(
        stderr_str(&typo).contains("not one of the bundled Font Awesome icons"),
        "{}",
        stderr_str(&typo)
    );

    let emoji = run_cli(
        &["group", "create", "--name", "G", "--icon", "🧪"],
        Some(dir),
    );
    assert!(emoji.status.success(), "{}", stderr_str(&emoji));

    let invalid = run_cli(
        &["group", "create", "--name", "H", "--icon", "not an icon!"],
        Some(dir),
    );
    assert!(!invalid.status.success());
    assert!(
        stderr_str(&invalid).contains("Invalid icon"),
        "{}",
        stderr_str(&invalid)
    );
    assert!(!stderr_str(&invalid).contains("panicked"));
}

/// An Ásbrú-CM file's saved password is read by the import. A build without a
/// secret backend cannot store it, so it says so and the connection asks for
/// its password, rather than pointing at a vault entry that does not exist.
#[cfg(not(feature = "secret-management"))]
#[test]
fn asbru_passwords_without_a_secret_backend_fall_back_to_prompt() {
    let temp = TempDir::new().expect("temp dir");
    let dir = temp.path();
    let file = dir.join("asbru.yml");
    std::fs::write(
        &file,
        "0f1d2c3b-aaaa-bbbb-cccc-000000000001:\n  _is_group: 0\n  name: \"Encrypted\"\n  \
         ip: \"10.0.0.5\"\n  user: \"root\"\n  \
         pass: \"53616c7465645f5f4e61bc00000000003a94b6ce27c57a2a\"\n  method: \"SSH\"\n",
    )
    .expect("write asbru file");
    let path = file.to_string_lossy().into_owned();

    let dry = run_cli(
        &["import", "--format", "asbru", &path, "--dry-run"],
        Some(dir),
    );
    assert!(dry.status.success(), "{}", stderr_str(&dry));
    assert!(
        stdout_str(&dry).contains("Saved passwords that would go to the secret backend: 1"),
        "{}",
        stdout_str(&dry)
    );

    let imported = run_cli(&["import", "--format", "asbru", &path], Some(dir));
    assert!(imported.status.success(), "{}", stderr_str(&imported));
    assert!(
        stderr_str(&imported).contains("1 saved password(s) were not imported"),
        "{}",
        stderr_str(&imported)
    );
    let shown = run_cli(&["show", "Encrypted", "--format", "json"], Some(dir));
    assert!(shown.status.success(), "{}", stderr_str(&shown));
    let json: serde_json::Value = serde_json::from_str(&stdout_str(&shown)).expect("json");
    assert_eq!(json["password_source"], "Prompt", "{json}");
}

/// An Ásbrú-CM connection carrying a saved password, `name` at `ip`, in the
/// group `Prod` when `in_prod`.
#[cfg(feature = "secret-management")]
fn asbru_with_password(name: &str, ip: &str, in_prod: bool) -> String {
    let group = if in_prod {
        "aaaaaaaa-0000-0000-0000-000000000001:\n  _is_group: 1\n  name: \"Prod\"\n  \
         children: {}\n"
    } else {
        ""
    };
    let parent = if in_prod {
        "  parent: \"aaaaaaaa-0000-0000-0000-000000000001\"\n"
    } else {
        ""
    };
    format!(
        "{group}0f1d2c3b-aaaa-bbbb-cccc-000000000001:\n  _is_group: 0\n  name: \"{name}\"\n  \
         ip: \"{ip}\"\n  user: \"root\"\n  \
         pass: \"53616c7465645f5f4e61bc00000000003a94b6ce27c57a2a\"\n  method: \"SSH\"\n{parent}"
    )
}

/// The saved connections of `config_dir`, read directly.
#[cfg(feature = "secret-management")]
fn saved_connections(config_dir: &std::path::Path) -> Vec<rustconn_core::models::Connection> {
    rustconn_core::config::ConfigManager::with_config_dir(config_dir.to_path_buf())
        .load_connections()
        .expect("load connections")
}

/// A re-imported `db` whose host changed is a new connection, but on a flat
/// backend (the encrypted file here; the keyring when the group matches) it
/// keys like the saved `db`. Its password must not replace the saved one: it
/// asks instead, and the warning names both.
#[cfg(feature = "secret-management")]
#[test]
fn import_keeps_the_saved_password_of_a_connection_with_the_same_vault_key() {
    let temp = TempDir::new().expect("temp dir");
    let dir = temp.path();
    let added = run_cli_with_stdin(
        &[
            "add",
            "--name",
            "db",
            "--host",
            "10.0.0.1",
            "--user",
            "alice",
            "--password-stdin",
        ],
        dir,
        "old-secret\n",
    );
    assert!(added.status.success(), "{}", stderr_str(&added));
    let file = dir.join("asbru.yml");
    std::fs::write(&file, asbru_with_password("db", "10.0.0.2", false)).expect("write asbru");
    let path = file.to_string_lossy().into_owned();
    let imported = run_cli(&["import", "--format", "asbru", &path], Some(dir));
    assert!(imported.status.success(), "{}", stderr_str(&imported));
    let stderr = stderr_str(&imported);
    assert!(
        stderr.contains("'db' (10.0.0.2) was not stored") && stderr.contains("'db' (10.0.0.1)"),
        "{stderr}"
    );
    let connections = saved_connections(dir);
    let new = connections
        .iter()
        .find(|c| c.host == "10.0.0.2")
        .expect("the imported connection is added");
    assert_eq!(
        new.password_source,
        rustconn_core::models::PasswordSource::Prompt
    );
    // The saved credential is still alice's, not the imported root's.
    let get = run_cli(&["secret", "get", "db"], Some(dir));
    assert!(get.status.success(), "{}", stderr_str(&get));
    assert!(
        stdout_str(&get).contains("Username:   alice"),
        "{}",
        stdout_str(&get)
    );
}

/// An imported connection goes into a saved group whose passwords live in a
/// backend profile. Its password goes there or nowhere: this profile is one
/// rustconn-cli cannot open, so the connection asks, rather than having its
/// password stored in the default backend, where a connect never looks.
#[cfg(feature = "secret-management")]
#[test]
fn import_stores_a_password_in_the_groups_backend_profile_or_not_at_all() {
    use rustconn_core::config::{ConfigManager, SecretBackendProfile, SecretBackendType};
    use rustconn_core::models::{ConnectionGroup, PasswordSource};

    let temp = TempDir::new().expect("temp dir");
    let dir = temp.path();
    let manager = ConfigManager::with_config_dir(dir.to_path_buf());
    let mut settings = manager.load_settings().expect("load settings");
    settings.secrets.preferred_backend = SecretBackendType::EncryptedFile;
    let profile = SecretBackendProfile::new(
        "Work".to_string(),
        SecretBackendType::Bitwarden,
        &isolated_data_dir(dir),
    );
    let profile_id = profile.id;
    settings.secrets.backend_profiles.push(profile);
    manager.save_settings(&settings).expect("save settings");
    let mut prod = ConnectionGroup::new("Prod".to_string());
    prod.secret_backend = Some(profile_id);
    manager.save_groups(&[prod.clone()]).expect("save groups");

    let file = dir.join("asbru.yml");
    std::fs::write(&file, asbru_with_password("db", "10.0.0.2", true)).expect("write asbru");
    let path = file.to_string_lossy().into_owned();
    let imported = run_cli(&["import", "--format", "asbru", &path], Some(dir));
    assert!(imported.status.success(), "{}", stderr_str(&imported));
    assert!(
        stderr_str(&imported).contains("rustconn-cli cannot open"),
        "{}",
        stderr_str(&imported)
    );
    let connections = saved_connections(dir);
    let new = connections.iter().find(|c| c.name == "db").expect("added");
    assert_eq!(new.group_id, Some(prod.id), "joins the saved group");
    assert_eq!(new.password_source, PasswordSource::Prompt);
}

/// On macOS `secret status` reports the system Keychain as the keyring and
/// calls it available. The probe opens no Keychain item, so this is safe
/// without the login Keychain; the configured backend is still switched to
/// the encrypted file by `cli_command`.
#[cfg(all(feature = "secret-management", target_os = "macos"))]
#[test]
fn secret_status_reports_the_keychain_on_macos() {
    let temp = TempDir::new().expect("temp dir");
    let output = run_cli(&["secret", "status"], Some(temp.path()));
    assert!(output.status.success(), "{}", stderr_str(&output));
    let stdout = stdout_str(&output);
    assert!(
        stdout.contains("Keyring (Keychain):   Available ✓"),
        "{stdout}"
    );
    assert!(!stdout.contains("libsecret"), "{stdout}");
}

#[test]
fn detailed_exit_codes_separate_not_found_and_refused_without_changing_the_defaults() {
    let temp_dir = TempDir::new().expect("Failed to create temp dir");
    let dir = temp_dir.path();
    let added = run_cli(
        &[
            "add",
            "--name",
            "web1",
            "--host",
            "192.0.2.5",
            "--protocol",
            "ssh",
        ],
        Some(dir),
    );
    assert!(added.status.success(), "{}", stderr_str(&added));
    let script = dir.join("s.sh");
    std::fs::write(&script, "true\n").expect("write script");
    let script = script.to_string_lossy().to_string();

    // Not found: 2 as always, 3 with the flag.
    let code = |args: &[&str]| run_cli(args, Some(dir)).status.code();
    assert_eq!(code(&["show", "nope"]), Some(2));
    assert_eq!(code(&["--detailed-exit-codes", "show", "nope"]), Some(3));
    // Refused (no terminal, no --yes): 1 as always, 4 with the flag.
    let run = ["run-script", script.as_str(), "--on", "web1"];
    assert_eq!(code(&run), Some(1));
    let mut detailed = vec!["--detailed-exit-codes"];
    detailed.extend(run);
    assert_eq!(code(&detailed), Some(4));
}

#[test]
fn run_command_refuses_without_yes_and_needs_a_command() {
    let temp_dir = TempDir::new().expect("Failed to create temp dir");
    let dir = temp_dir.path();
    let added = run_cli(
        &[
            "add",
            "--name",
            "web1",
            "--host",
            "192.0.2.5",
            "--protocol",
            "ssh",
        ],
        Some(dir),
    );
    assert!(added.status.success(), "{}", stderr_str(&added));
    let code = |args: &[&str]| run_cli(args, Some(dir)).status.code();

    // No terminal and no --yes: refused before anything is contacted.
    let refused = run_cli(&["run-command", "web1", "--", "uptime"], Some(dir));
    assert_eq!(refused.status.code(), Some(1));
    assert!(stderr_str(&refused).contains("pass --yes"));
    assert_eq!(
        code(&[
            "--detailed-exit-codes",
            "run-command",
            "web1",
            "--",
            "uptime"
        ]),
        Some(4)
    );
    // An unknown connection is not found (2, or 3 with the flag).
    assert_eq!(
        code(&["run-command", "nope", "--yes", "--", "uptime"]),
        Some(2)
    );
    assert_eq!(
        code(&[
            "--detailed-exit-codes",
            "run-command",
            "nope",
            "--yes",
            "--",
            "uptime"
        ]),
        Some(3)
    );
    // The command is required (clap usage error).
    assert_eq!(code(&["run-command", "web1"]), Some(2));
}

#[test]
fn the_exit_code_variable_takes_the_usual_boolean_words() {
    let temp_dir = TempDir::new().expect("Failed to create temp dir");
    let dir = temp_dir.path();
    let code_with = |value: Option<&str>, args: &[&str]| {
        let mut cmd = cli_command(args, dir);
        cmd.env_remove("RUSTCONN_DETAILED_EXIT_CODES");
        if let Some(value) = value {
            cmd.env("RUSTCONN_DETAILED_EXIT_CODES", value);
        }
        cmd.output().expect("run the CLI").status.code()
    };
    // Any command still works with the variable set, `list` included.
    for value in ["1", "0", "true", "false", "yes", "no", "on", "off"] {
        assert_eq!(code_with(Some(value), &["list"]), Some(0), "{value}");
    }
    for value in ["1", "true", "yes", "on"] {
        assert_eq!(
            code_with(Some(value), &["show", "nope"]),
            Some(3),
            "{value}"
        );
    }
    for value in ["0", "false", "no", "off"] {
        assert_eq!(
            code_with(Some(value), &["show", "nope"]),
            Some(2),
            "{value}"
        );
    }
    assert_eq!(code_with(None, &["show", "nope"]), Some(2));
}

#[test]
fn a_dash_leading_host_is_refused_by_run_command_and_run_script() {
    use rustconn_core::config::ConfigManager;
    use rustconn_core::models::Connection;

    let temp_dir = TempDir::new().expect("Failed to create temp dir");
    let dir = temp_dir.path();
    let bad_host = Connection::new_ssh("dashhost".to_string(), "-oProxyCommand=x".to_string(), 22);
    let mut bad_user = Connection::new_ssh("dashuser".to_string(), "192.0.2.5".to_string(), 22);
    bad_user.username = Some("-oProxyCommand=x".to_string());
    ConfigManager::with_config_dir(dir.to_path_buf())
        .save_connections(&[bad_host, bad_user])
        .expect("save connections");
    let script = dir.join("s.sh");
    std::fs::write(&script, "true\n").expect("write script");
    let script = script.to_string_lossy().to_string();
    let code = |args: &[&str]| run_cli(args, Some(dir)).status.code();

    for name in ["dashhost", "dashuser"] {
        // 2 as before; 4 with the flag. Nothing is started either way.
        let cmd = ["run-command", name, "--yes", "--", "uptime"];
        assert_eq!(code(&cmd), Some(2), "{name}");
        let mut detailed = vec!["--detailed-exit-codes"];
        detailed.extend(cmd);
        assert_eq!(code(&detailed), Some(4), "{name}");
        let out = run_cli(&detailed, Some(dir));
        assert!(
            stderr_str(&out).contains("starts with a dash"),
            "{}",
            stderr_str(&out)
        );

        let run = ["run-script", script.as_str(), "--on", name, "--yes"];
        assert_eq!(code(&run), Some(2), "{name}");
        let mut detailed = vec!["--detailed-exit-codes"];
        detailed.extend(run);
        assert_eq!(code(&detailed), Some(4), "{name}");
    }
}

/// Production guardrail of `run-script`: without `--yes` and without a
/// terminal the run is refused before anything starts, for a connection
/// marked Production, for one whose group is, and for a custom label that is
/// an alias of Production (`prod`).
#[test]
fn run_script_on_a_production_host_without_yes_or_terminal_is_refused() {
    use rustconn_core::config::ConfigManager;
    use rustconn_core::models::{Connection, ConnectionGroup, Environment};

    let temp_dir = TempDir::new().expect("Failed to create temp dir");
    let dir = temp_dir.path();
    let mut own = Connection::new_ssh("own".to_string(), "192.0.2.5".to_string(), 22);
    own.environment = Environment::Production;
    let mut alias = Connection::new_ssh("alias".to_string(), "192.0.2.6".to_string(), 22);
    alias.environment = Environment::from_label("prod");
    let mut group = ConnectionGroup::new("prodgroup".to_string());
    group.environment = Environment::Production;
    let mut inherited = Connection::new_ssh("inherited".to_string(), "192.0.2.7".to_string(), 22);
    inherited.group_id = Some(group.id);
    let manager = ConfigManager::with_config_dir(dir.to_path_buf());
    manager
        .save_connections(&[own, alias, inherited])
        .expect("save connections");
    manager.save_groups(&[group]).expect("save groups");
    let script = dir.join("s.sh");
    std::fs::write(&script, "true\n").expect("write script");
    let script = script.to_string_lossy().to_string();

    for name in ["own", "alias", "inherited"] {
        let out = run_cli(&["run-script", script.as_str(), "--on", name], Some(dir));
        assert_eq!(out.status.code(), Some(1), "{name}: {}", stderr_str(&out));
        let err = stderr_str(&out);
        assert!(err.contains(&format!("PRODUCTION hosts: {name}")), "{err}");
        assert!(
            err.contains("Refusing to run without confirmation"),
            "{err}"
        );
    }
}

// ============================================================================
// App Lock
// ============================================================================

/// The CLI without a controlling terminal, as under cron or a service: the App
/// Lock prompt then has nowhere to go. `setsid` gives it a session of its own,
/// so the test cannot stop at a prompt in the developer's terminal.
#[cfg(target_os = "linux")]
fn run_cli_without_terminal(args: &[&str], config_dir: &std::path::Path) -> Output {
    let cli = cli_command(args, config_dir);
    let mut cmd = Command::new("setsid");
    cmd.arg(cli.get_program()).args(cli.get_args());
    for (key, value) in cli.get_envs() {
        match value {
            Some(value) => cmd.env(key, value),
            None => cmd.env_remove(key),
        };
    }
    cmd.stdin(std::process::Stdio::null())
        .output()
        .expect("run the CLI with setsid")
}

/// `main` runs a command only after the App Lock guard let it through: with no
/// terminal to ask on, a command that reads data is refused and shows nothing,
/// and what reads no data still runs.
#[cfg(target_os = "linux")]
#[test]
fn app_lock_refuses_a_command_without_a_terminal_before_it_reads_anything() {
    use rustconn_core::config::ConfigManager;
    use rustconn_core::models::Connection;
    use secrecy::SecretString;

    let temp = TempDir::new().expect("temp dir");
    let dir = temp.path();
    let manager = ConfigManager::with_config_dir(dir.to_path_buf());
    let hidden = Connection::new_ssh("hidden-conn".into(), "hidden.example.com".into(), 22);
    manager.save_connections(&[hidden]).expect("save");
    assert!(stdout_str(&run_cli(&["list"], Some(dir))).contains("hidden-conn"));

    manager
        .set_app_lock(&SecretString::from("rightpass".to_string()), 0, true, false)
        .expect("set the lock");

    let out = run_cli_without_terminal(&["list"], dir);
    assert_eq!(out.status.code(), Some(1), "{}", stderr_str(&out));
    assert!(!stdout_str(&out).contains("hidden-conn"));
    assert!(
        stderr_str(&out).contains("RustConn is locked"),
        "{}",
        stderr_str(&out)
    );
    let out = run_cli_without_terminal(&["--detailed-exit-codes", "show", "hidden-conn"], dir);
    assert_eq!(out.status.code(), Some(4), "{}", stderr_str(&out));
    assert!(!stdout_str(&out).contains("hidden.example.com"));

    for free in [
        &["--help"][..],
        &["--version"],
        &["completions", "bash"],
        &["man-page"],
    ] {
        let out = run_cli_without_terminal(free, dir);
        assert!(out.status.success(), "{free:?}: {}", stderr_str(&out));
    }
}

/// `import --update` updates the saved connection that is the same one, prints each
/// change, and leaves one alone that has only the name in common, as a server whose
/// address changed does. Without the flag the same file changes nothing.
#[test]
fn import_update_changes_only_the_same_connection_and_says_what() {
    let temp_dir = TempDir::new().expect("Failed to create temp dir");
    let config_dir = temp_dir.path().join("config");
    std::fs::create_dir_all(&config_dir).expect("config dir");
    let file = temp_dir.path().join("config-ssh");
    let import = |flags: &[&str]| {
        let path = file.to_str().expect("utf8");
        let args = [&["import", "-f", "ssh-config", path][..], flags].concat();
        let output = run_cli(&args, Some(config_dir.as_path()));
        assert!(output.status.success(), "stderr: {}", stderr_str(&output));
        stdout_str(&output)
    };
    let manager = rustconn_core::config::ConfigManager::with_config_dir(config_dir.clone());
    let load = |name: &str| {
        let mut all = manager.load_connections().expect("load");
        all.retain(|c| c.name == name);
        all
    };

    let moved = "Host moved\n  HostName 10.0.0.8\n  User root\n";
    std::fs::write(
        &file,
        format!("Host web\n  HostName 10.0.0.1\n  User root\n\n{moved}"),
    )
    .expect("write");
    import(&[]);
    let mut saved = manager.load_connections().expect("load");
    for conn in &mut saved {
        conn.description = Some("mine".into());
    }
    manager.save_connections(&saved).expect("save");
    let web = load("web").remove(0);

    std::fs::write(
        &file,
        format!(
            "Host web\n  HostName 10.0.0.1\n  User root\n  ForwardAgent yes\n  ProxyJump db\n\n\
             Host db\n  HostName 10.0.0.3\n\n{}",
            moved.replace("10.0.0.8", "10.0.0.9")
        ),
    )
    .expect("write");

    let plain = import(&["--dry-run"]);
    assert!(!plain.contains("update"), "{plain}");
    let dry = import(&["--update", "--dry-run"]);
    assert!(dry.contains("- web (ssh://10.0.0.1:22): update"), "{dry}");
    assert!(dry.contains("agent_forwarding: false → true"), "{dry}");
    assert!(
        dry.contains("- moved (ssh://10.0.0.8:22): not updated from 'moved' (ssh://10.0.0.9:22)"),
        "{dry}"
    );
    assert_eq!(manager.load_connections().expect("load"), saved);

    let done = import(&["--update"]);
    assert!(done.contains("agent_forwarding: false → true"), "{done}");
    assert!(done.contains("Saved connections updated: 1"), "{done}");
    let updated = load("web");
    assert_eq!(updated.len(), 1);
    assert_eq!(updated[0].id, web.id);
    assert_eq!(updated[0].description.as_deref(), Some("mine"));
    assert_eq!(updated[0].jump_host_id(), Some(load("db")[0].id));
    assert_ne!(updated[0].protocol_config, web.protocol_config);
    let own = saved.iter().find(|c| c.name == "moved").expect("moved");
    assert!(load("moved").contains(own), "the saved one is untouched");

    let again = import(&["--update"]);
    assert!(again.contains("already up to date"), "{again}");
    assert!(again.contains("Saved connections updated: 0"), "{again}");

    // The copy of the first update stays, and a later update says so.
    assert!(
        done.contains("Copy of the connections before the update:"),
        "{done}"
    );
    let backup = config_dir.join("connections.toml.pre-import-update.bak");
    let first_copy = std::fs::read(&backup).expect("copy of the first update");
    std::fs::write(
        &file,
        "Host web\n  HostName 10.0.0.1\n  User root\n  ForwardX11 yes\n",
    )
    .expect("write");
    let later = import(&["--update"]);
    assert!(later.contains("Saved connections updated: 1"), "{later}");
    assert!(later.contains("Kept the older copy"), "{later}");
    assert_eq!(std::fs::read(&backup).expect("copy"), first_copy);
}

/// The list of changes never prints a password that stands in the client arguments,
/// in one part or two, with or without `--dry-run`.
#[test]
fn import_update_hides_passwords_in_arguments() {
    use rustconn_core::config::ConfigManager;
    use rustconn_core::models::{Connection, ProtocolConfig};

    let temp_dir = TempDir::new().expect("Failed to create temp dir");
    let config_dir = temp_dir.path().join("config");
    let manager = ConfigManager::with_config_dir(config_dir.clone());
    let file = temp_dir.path().join("backup.rcn");
    let path = file.to_str().expect("utf8");
    let run = |args: &[&str]| {
        let output = run_cli(args, Some(config_dir.as_path()));
        assert!(output.status.success(), "stderr: {}", stderr_str(&output));
        format!("{}{}", stdout_str(&output), stderr_str(&output))
    };
    let save = |secret: &str| {
        let mut conns = Vec::new();
        for (name, args) in [
            ("one", vec![format!("/p:{secret}")]),
            ("two", vec!["--password".to_owned(), secret.to_owned()]),
        ] {
            let config = rustconn_core::models::RdpConfig {
                custom_args: [args, vec![format!("/log-level:{}", secret.len())]].concat(),
                ..Default::default()
            };
            let host = format!("{name}.example.com");
            conns.push(Connection::new(
                name.to_owned(),
                host,
                3389,
                ProtocolConfig::Rdp(config),
            ));
        }
        manager.save_connections(&conns).expect("save");
    };
    save("new-secret");
    run(&["export", "-f", "native", "-o", path]);
    for (old, flags, shown) in [
        ("old-secret", &["--dry-run"][..], "changed, value hidden"),
        ("old-secret", &[], "changed, value hidden"),
        ("older-secret", &[], "/log-level:12"),
    ] {
        save(old);
        let out = run(&[&["import", "-f", "native", "--update", path][..], flags].concat());
        assert_eq!(out.matches("custom_args").count(), 2, "{out}");
        assert!(out.contains(shown), "{out}");
        assert!(!out.contains("secret"), "{out}");
    }
}

/// A native file holds the snippet under its old name. Added again under the same
/// id, that copy replaced the renamed one at the next load. A snippet that is not
/// saved yet is still added.
#[test]
fn import_keeps_a_snippet_renamed_since_the_export() {
    use rustconn_core::config::ConfigManager;
    use rustconn_core::models::Snippet;

    let temp_dir = TempDir::new().expect("Failed to create temp dir");
    let config_dir = temp_dir.path().join("config");
    let manager = ConfigManager::with_config_dir(config_dir.clone());
    let file = temp_dir.path().join("backup.rcn");
    let path = file.to_str().expect("utf8");
    let run = |args: &[&str]| {
        let output = run_cli(args, Some(config_dir.as_path()));
        assert!(output.status.success(), "stderr: {}", stderr_str(&output));
        stdout_str(&output)
    };
    let saved = || -> Vec<(String, String)> {
        let snippets = manager.load_snippets().expect("load");
        snippets.into_iter().map(|s| (s.name, s.command)).collect()
    };
    let pair = |name: &str, command: &str| (name.to_owned(), command.to_owned());

    let mut snippet = Snippet::new("old".into(), "echo old".into());
    let other = Snippet::new("other".into(), "echo other".into());
    manager
        .save_snippets(&[snippet.clone(), other])
        .expect("save");
    run(&["export", "-f", "native", "-o", path]);
    snippet.name = "new".into();
    snippet.command = "echo new".into();

    // "other" was deleted since, so it is the one the import adds.
    manager.save_snippets(&[snippet]).expect("save");
    let out = run(&["import", "-f", "native", path]);
    assert!(out.contains("New snippets added: 1"), "{out}");
    let expected = [pair("new", "echo new"), pair("other", "echo other")];
    assert_eq!(saved(), expected);

    let out = run(&["import", "-f", "native", path]);
    assert!(out.contains("New snippets added: 0"), "{out}");
    assert_eq!(saved(), expected);
}

/// `var set` dates what it creates or changes, for Simple Sync, and nothing else.
#[test]
fn var_set_dates_only_the_variable_it_changes() {
    let temp_dir = TempDir::new().expect("Failed to create temp dir");
    let config_dir = temp_dir.path().join("config");
    let manager = rustconn_core::config::ConfigManager::with_config_dir(config_dir.clone());
    manager
        .save_variables(&[rustconn_core::variables::Variable::new("old", "1")])
        .expect("save");
    let set = |name: &str, value: &str| {
        let output = run_cli(&["var", "set", name, value], Some(config_dir.as_path()));
        assert!(output.status.success(), "stderr: {}", stderr_str(&output));
    };
    let date = |name: &str| {
        let variables = manager.load_variables().expect("load");
        let variable = variables.iter().find(|v| v.name == name).expect("variable");
        variable.updated_at
    };

    set("new", "1");
    let created = date("new");
    assert!(created.is_some());
    assert_eq!(date("old"), None);
    set("new", "1");
    assert_eq!(date("new"), created);
    set("new", "2");
    assert!(date("new") > created);
}

/// `var delete` and `var set --secret` leave a Simple Sync tombstone for the variable
/// that the other devices must lose, as the GUI does; a secret one is never shared.
#[test]
fn var_delete_and_secret_leave_a_tombstone_when_simple_sync_is_on() {
    use rustconn_core::config::merge::Mergeable;
    use rustconn_core::sync::SyncEntityType;
    use rustconn_core::variables::Variable;

    let temp_dir = TempDir::new().expect("Failed to create temp dir");
    let config_dir = temp_dir.path().join("config");
    let manager = rustconn_core::config::ConfigManager::with_config_dir(config_dir.clone());
    let mut settings = manager.load_settings().expect("settings");
    settings.sync.simple_sync_enabled = true;
    manager.save_settings(&settings).expect("save settings");
    manager
        .save_variables(&[
            Variable::new("gone", "1"),
            Variable::new("hidden", "2"),
            Variable::new_secret("mine", "3"),
        ])
        .expect("save");
    let cli = |args: &[&str]| {
        let output = run_cli(args, Some(config_dir.as_path()));
        assert!(output.status.success(), "stderr: {}", stderr_str(&output));
    };

    cli(&["var", "delete", "gone"]);
    cli(&["var", "set", "hidden", "2", "--secret"]);
    cli(&["var", "delete", "mine"]);

    let ids: Vec<_> = manager
        .load_tombstones()
        .expect("tombstones")
        .into_iter()
        .inspect(|t| assert_eq!(t.entity_type, SyncEntityType::Variable))
        .map(|t| t.id)
        .collect();
    let expected = ["gone", "hidden"].map(|n| Variable::new(n, "").merge_id());
    assert_eq!(ids.len(), 2, "{ids:?}");
    assert!(expected.iter().all(|id| ids.contains(id)));
}

/// With Simple Sync off, `var delete` writes no tombstone.
#[test]
fn var_delete_leaves_no_tombstone_when_simple_sync_is_off() {
    let temp_dir = TempDir::new().expect("Failed to create temp dir");
    let config_dir = temp_dir.path().join("config");
    let manager = rustconn_core::config::ConfigManager::with_config_dir(config_dir.clone());
    manager
        .save_variables(&[rustconn_core::variables::Variable::new("gone", "1")])
        .expect("save");
    let output = run_cli(&["var", "delete", "gone"], Some(config_dir.as_path()));
    assert!(output.status.success(), "stderr: {}", stderr_str(&output));
    assert!(manager.load_tombstones().expect("tombstones").is_empty());
}

// ---- Simple Sync tombstones for `delete`, `group delete` and `--cascade` ----

fn set_simple_sync(dir: &std::path::Path, on: bool) {
    let manager = rustconn_core::config::ConfigManager::with_config_dir(dir.to_path_buf());
    let mut settings = manager.load_settings().expect("settings");
    settings.sync.simple_sync_enabled = on;
    manager.save_settings(&settings).expect("save settings");
}

/// The saved tombstones as sorted `(type, id)` pairs.
fn tombstone_set(dir: &std::path::Path) -> Vec<(String, uuid::Uuid)> {
    let mut set: Vec<_> = rustconn_core::config::ConfigManager::with_config_dir(dir.to_path_buf())
        .load_tombstones()
        .expect("tombstones")
        .into_iter()
        .map(|t| (format!("{:?}", t.entity_type), t.id))
        .collect();
    set.sort();
    set
}

fn group_id_of(dir: &std::path::Path, name: &str) -> uuid::Uuid {
    rustconn_core::config::ConfigManager::with_config_dir(dir.to_path_buf())
        .load_groups()
        .expect("load groups")
        .into_iter()
        .find(|g| g.name == name)
        .unwrap_or_else(|| panic!("group {name}"))
        .id
}

fn expected_tombstones(
    groups: &[uuid::Uuid],
    connections: &[uuid::Uuid],
) -> Vec<(String, uuid::Uuid)> {
    let mut set: Vec<_> = groups
        .iter()
        .map(|id| ("Group".to_string(), *id))
        .chain(connections.iter().map(|id| ("Connection".to_string(), *id)))
        .collect();
    set.sort();
    set
}

/// `delete` leaves exactly one Connection tombstone when Simple Sync is on.
#[test]
fn delete_leaves_one_connection_tombstone_when_simple_sync_is_on() {
    let temp_dir = TempDir::new().expect("temp dir");
    let dir = temp_dir.path();
    group_delete_fixture(dir);
    set_simple_sync(dir, true);
    let web = load_connection(dir, "web").id;

    add_ok(&["delete", "web", "--force"], dir);

    assert_eq!(tombstone_set(dir), expected_tombstones(&[], &[web]));
}

/// A tombstone already on disk (for example from the GUI) survives the CLI one.
#[test]
fn delete_keeps_a_tombstone_that_is_already_on_disk() {
    use rustconn_core::sync::{SyncEntityType, Tombstone};

    let temp_dir = TempDir::new().expect("temp dir");
    let dir = temp_dir.path();
    group_delete_fixture(dir);
    set_simple_sync(dir, true);
    let earlier = uuid::Uuid::new_v4();
    rustconn_core::config::ConfigManager::with_config_dir(dir.to_path_buf())
        .merge_tombstones(&[Tombstone::new(SyncEntityType::Connection, earlier)], 90)
        .expect("seed tombstone");
    let web = load_connection(dir, "web").id;

    add_ok(&["delete", "web", "--force"], dir);

    assert_eq!(
        tombstone_set(dir),
        expected_tombstones(&[], &[earlier, web])
    );
}

/// `group delete` tombstones the group alone: its connections stay (ungrouped)
/// and its sub-group moves up, so neither is tombstoned.
#[test]
fn group_delete_tombstones_only_the_group() {
    let temp_dir = TempDir::new().expect("temp dir");
    let dir = temp_dir.path();
    group_delete_fixture(dir);
    set_simple_sync(dir, true);
    let prod = group_id_of(dir, "prod");

    add_ok(&["group", "delete", "prod"], dir);

    assert_eq!(tombstone_set(dir), expected_tombstones(&[prod], &[]));
    let mut left = saved_connection_names(dir);
    left.sort();
    assert_eq!(left, ["db", "keep", "loose", "web"]);
}

/// `group delete --cascade` tombstones the removed groups and connections, and
/// nothing outside the subtree.
#[test]
fn group_delete_cascade_tombstones_exactly_the_subtree() {
    let temp_dir = TempDir::new().expect("temp dir");
    let dir = temp_dir.path();
    group_delete_fixture(dir);
    set_simple_sync(dir, true);
    let groups = [group_id_of(dir, "prod"), group_id_of(dir, "eu")];
    let connections = [
        load_connection(dir, "web").id,
        load_connection(dir, "db").id,
    ];

    add_ok(&["group", "delete", "prod", "--cascade", "--force"], dir);

    assert_eq!(
        tombstone_set(dir),
        expected_tombstones(&groups, &connections)
    );
}

/// With Simple Sync off none of the three commands writes a tombstone.
#[test]
fn deletes_leave_no_tombstone_when_simple_sync_is_off() {
    let temp_dir = TempDir::new().expect("temp dir");
    let dir = temp_dir.path();
    group_delete_fixture(dir);
    set_simple_sync(dir, false);

    add_ok(&["delete", "loose", "--force"], dir);
    add_ok(&["group", "delete", "other"], dir);
    add_ok(&["group", "delete", "prod", "--cascade", "--force"], dir);

    assert!(tombstone_set(dir).is_empty());
}

/// A refused or failed deletion writes no tombstone.
#[test]
fn a_failed_delete_leaves_no_tombstone() {
    let temp_dir = TempDir::new().expect("temp dir");
    let dir = temp_dir.path();
    group_delete_fixture(dir);
    set_simple_sync(dir, true);

    assert!(
        !run_cli(&["delete", "nope", "--force"], Some(dir))
            .status
            .success()
    );
    assert!(
        !run_cli(&["group", "delete", "nope"], Some(dir))
            .status
            .success()
    );
    // No terminal and no --force: refused.
    assert!(
        !run_cli(&["group", "delete", "prod", "--cascade"], Some(dir))
            .status
            .success()
    );

    assert!(tombstone_set(dir).is_empty());
}

/// A tombstone that cannot be written is a warning: the deletion still happens
/// and the command succeeds.
#[test]
fn a_tombstone_write_failure_is_only_a_warning() {
    for args in [
        &["delete", "loose", "--force"][..],
        &["group", "delete", "other"][..],
        &["group", "delete", "prod", "--cascade", "--force"][..],
    ] {
        let temp_dir = TempDir::new().expect("temp dir");
        let dir = temp_dir.path();
        group_delete_fixture(dir);
        set_simple_sync(dir, true);
        std::fs::write(dir.join("tombstones.toml"), "not [valid toml").expect("corrupt");

        let out = run_cli(args, Some(dir));

        assert!(out.status.success(), "{args:?}: {}", stderr_str(&out));
        assert!(
            stderr_str(&out).contains("Warning: could not record the Simple Sync tombstone"),
            "{args:?}: {}",
            stderr_str(&out)
        );
        let gone = match args[0] {
            "delete" => !saved_connection_names(dir).contains(&"loose".to_string()),
            _ => !saved_group_names(dir).contains(&args[2].to_string()),
        };
        assert!(gone, "{args:?} did not delete");
    }
}
