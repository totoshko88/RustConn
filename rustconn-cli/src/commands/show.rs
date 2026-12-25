//! Show connection details command.

use std::path::Path;

use rustconn_core::models::{Connection, ProtocolConfig, SshAuthMethod};

use crate::cli::OutputFormat;
use crate::error::CliError;
use crate::util::{create_config_manager, find_connection};

/// Show connection details command handler
///
/// # Errors
///
/// Returns:
/// - [`CliError::Config`] when connections or groups cannot be loaded
/// - [`CliError::ConnectionNotFound`] when no connection matches `name`
pub(super) fn cmd_show(
    config_path: Option<&Path>,
    name: &str,
    format: OutputFormat,
) -> Result<(), CliError> {
    let config_manager = create_config_manager(config_path)?;

    let connections = config_manager
        .load_connections()
        .map_err(|e| CliError::Config(format!("Failed to load connections: {e}")))?;

    let groups = config_manager
        .load_groups()
        .map_err(|e| CliError::Config(format!("Failed to load groups: {e}")))?;

    let connection = find_connection(&connections, name)?;

    let backend = crate::util::backend_profile_label(&config_manager, chosen_backend(connection));
    match format {
        OutputFormat::Json => {
            let json = connection_json(connection, &connections, &groups, backend.as_deref())?;
            let text = serde_json::to_string_pretty(&json)
                .map_err(|e| CliError::Config(format!("JSON serialization failed: {e}")))?;
            println!("{text}");
            Ok(())
        }
        OutputFormat::Csv => print_csv(connection),
        OutputFormat::Table => print_table(connection, &connections, backend.as_deref()),
    }
}

/// The connection's protocol settings in the shape the connections file stores
/// them (`{"type": "Vnc", "view_only": true, …}`), for every protocol.
///
/// `ProtocolConfig` holds no credential — passwords live in the secret backend
/// and only `password_source` is on the connection — so the one value removed
/// here is what a hand-edited WinRM argument list may carry: the client is
/// never given a secret option from it, so `show` does not print it either.
///
/// # Errors
/// Returns [`CliError::Config`] if the settings cannot be serialized.
fn protocol_settings(connection: &Connection) -> Result<serde_json::Value, CliError> {
    let mut value = serde_json::to_value(&connection.protocol_config)
        .map_err(|e| CliError::Config(format!("JSON serialization failed: {e}")))?;
    if let ProtocolConfig::WinRm(config) = &connection.protocol_config
        && let Some(map) = value.as_object_mut()
    {
        let custom_args = rustconn_core::protocol::launch_custom_args(config);
        map.insert("custom_args".to_string(), serde_json::json!(custom_args));
    }
    Ok(value)
}

/// Flattens the protocol settings into `(key, value)` rows for the table and
/// CSV outputs: nested objects become dotted keys, a list of plain values is
/// joined with `", "`, a list of objects is printed as compact JSON. The `type`
/// tag is left out (it repeats the protocol) and so are unset values, so a row
/// appears for every setting the connection actually has.
fn protocol_setting_rows(settings: &serde_json::Value) -> Vec<(String, String)> {
    fn walk(prefix: &str, value: &serde_json::Value, rows: &mut Vec<(String, String)>) {
        match value {
            serde_json::Value::Null => {}
            serde_json::Value::Object(map) => {
                for (key, inner) in map {
                    if prefix.is_empty() && key == "type" {
                        continue;
                    }
                    let path = if prefix.is_empty() {
                        key.clone()
                    } else {
                        format!("{prefix}.{key}")
                    };
                    walk(&path, inner, rows);
                }
            }
            serde_json::Value::Array(items) => {
                if items.is_empty() {
                    return;
                }
                let text = if items
                    .iter()
                    .all(|item| !item.is_object() && !item.is_array())
                {
                    items.iter().map(scalar_text).collect::<Vec<_>>().join(", ")
                } else {
                    value.to_string()
                };
                rows.push((prefix.to_string(), text));
            }
            other => rows.push((prefix.to_string(), scalar_text(other))),
        }
    }

    fn scalar_text(value: &serde_json::Value) -> String {
        match value {
            serde_json::Value::String(text) => text.clone(),
            other => other.to_string(),
        }
    }

    let mut rows = Vec::new();
    walk("", settings, &mut rows);
    rows
}

/// A full JSON representation of a connection (without secrets), as `show
/// --format json` prints.
///
/// # Errors
/// Returns [`CliError::Config`] if the protocol settings cannot be serialized.
#[expect(
    clippy::too_many_lines,
    reason = "JSON output documents every persisted Connection field; \
              splitting wouldn't reduce surface area"
)]
pub(super) fn connection_json(
    connection: &Connection,
    connections: &[Connection],
    groups: &[rustconn_core::models::ConnectionGroup],
    backend: Option<&str>,
) -> Result<serde_json::Value, CliError> {
    let group_name = connection
        .group_id
        .and_then(|gid| groups.iter().find(|g| g.id == gid).map(|g| g.name.clone()));

    let resolve_jump = |jump_id: uuid::Uuid| -> String {
        connections
            .iter()
            .find(|c| c.id == jump_id)
            .map_or_else(|| jump_id.to_string(), |c| c.name.clone())
    };

    let mut obj = serde_json::json!({
        "id": connection.id.to_string(),
        "name": connection.name,
        "host": connection.host,
        "port": crate::util::effective_port(connection),
        "protocol": connection.protocol.as_str(),
        "username": connection.username,
        "description": connection.description,
        "group_id": connection.group_id.map(|id| id.to_string()),
        "group_name": group_name,
        "tags": connection.tags,
        "environment": connection.environment.display(),
        "icon": connection.icon,
        "is_pinned": connection.is_pinned,
        "created_at": connection.created_at.to_rfc3339(),
        "updated_at": connection.updated_at.to_rfc3339(),
        "last_connected": connection.last_connected.map(|t| t.to_rfc3339()),
        "password_source": format!("{:?}", connection.password_source),
        "kdbx_path": connection.kdbx_path_override.as_ref().map(|p| p.display().to_string()),
        "secret_backend": chosen_backend(connection).map(|id| serde_json::json!({
            "id": id.to_string(),
            "name": backend,
        })),
        "vault_entry": connection.chosen_vault_entry().map(|entry| serde_json::json!({
            "id": entry.id,
            "name": entry.name,
        })),
        "domain": connection.domain,
        "window_mode": format!("{:?}", connection.window_mode),
        "skip_port_check": connection.skip_port_check,
        "offer_as_jump_host": connection.offer_as_jump_host,
        "session_recording_enabled": connection.session_recording_enabled,
        "is_dynamic": connection.is_dynamic,
    });

    // Add protocol-specific config
    let Some(map) = obj.as_object_mut() else {
        return Err(CliError::Config("Failed to build JSON object".to_string()));
    };
    if !connection.fallback_jump_host_ids.is_empty() {
        let names: Vec<String> = connection
            .fallback_jump_host_ids
            .iter()
            .map(|id| resolve_jump(*id))
            .collect();
        map.insert(
            "fallback_jump_hosts".to_string(),
            serde_json::Value::from(names),
        );
    }

    match &connection.protocol_config {
        ProtocolConfig::Ssh(config) => {
            let method = match config.auth_method {
                SshAuthMethod::Password => "password",
                SshAuthMethod::PublicKey => "publickey",
                SshAuthMethod::KeyboardInteractive => "keyboard-interactive",
                SshAuthMethod::Agent => "agent",
                SshAuthMethod::SecurityKey => "security-key",
            };
            map.insert(
                "auth_method".to_string(),
                serde_json::Value::String(method.to_string()),
            );
            if let Some(ref key) = config.key_path {
                map.insert(
                    "key_path".to_string(),
                    serde_json::Value::String(key.display().to_string()),
                );
            }
            if let Some(ref jump) = config.proxy_jump {
                map.insert(
                    "proxy_jump".to_string(),
                    serde_json::Value::String(jump.clone()),
                );
            }
            if let Some(jump_id) = config.jump_host_id {
                map.insert(
                    "jump_host".to_string(),
                    serde_json::Value::String(resolve_jump(jump_id)),
                );
            }
            if let Some(ref socket) = config.ssh_agent_socket {
                map.insert(
                    "ssh_agent_socket".to_string(),
                    serde_json::Value::String(socket.clone()),
                );
            }
            if !config.port_forwards.is_empty() {
                let fwds: Vec<String> = config
                    .port_forwards
                    .iter()
                    .map(rustconn_core::PortForward::display_summary)
                    .collect();
                map.insert("port_forwards".to_string(), serde_json::json!(fwds));
            }
            if config.mptcp {
                map.insert("mptcp".to_string(), serde_json::Value::Bool(true));
            }
        }
        ProtocolConfig::Rdp(config) => {
            map.insert(
                "external_display_mode".to_string(),
                serde_json::Value::String(config.external_display_mode.cli_name().to_string()),
            );
            if let Some(ref res) = config.resolution {
                map.insert(
                    "resolution".to_string(),
                    serde_json::Value::String(format!("{}x{}", res.width, res.height)),
                );
            }
            map.insert(
                "clipboard_enabled".to_string(),
                serde_json::Value::Bool(config.clipboard_enabled),
            );
            map.insert(
                "clipboard_direction".to_string(),
                serde_json::Value::String(
                    config
                        .effective_clipboard_direction()
                        .as_cli_str()
                        .to_string(),
                ),
            );
            if config.audio_redirect {
                map.insert("audio_redirect".to_string(), serde_json::Value::Bool(true));
            }
            map.insert(
                "audio_mode".to_string(),
                serde_json::Value::String(config.effective_audio_mode().as_cli_str().to_string()),
            );
            if config.printer_enabled {
                map.insert("printer_enabled".to_string(), serde_json::Value::Bool(true));
            }
            if config.hide_floating_toolbar {
                map.insert(
                    "hide_floating_toolbar".to_string(),
                    serde_json::Value::Bool(true),
                );
            }
            if config.disable_nla {
                map.insert("nla_disabled".to_string(), serde_json::Value::Bool(true));
            }
            if config.ignore_certificate {
                map.insert(
                    "ignore_certificate".to_string(),
                    serde_json::Value::Bool(true),
                );
            }
            map.insert(
                "dynamic_resolution".to_string(),
                serde_json::Value::Bool(config.dynamic_resolution),
            );
            map.insert(
                "smart_sizing".to_string(),
                serde_json::Value::Bool(config.smart_sizing),
            );
            if let Some(ref client) = config.freerdp_client_override {
                map.insert(
                    "freerdp_client_override".to_string(),
                    serde_json::Value::String(client.clone()),
                );
            }
            if let Some(jump_id) = config.jump_host_id {
                map.insert(
                    "jump_host".to_string(),
                    serde_json::Value::String(resolve_jump(jump_id)),
                );
            }
            if config.mptcp {
                map.insert("mptcp".to_string(), serde_json::Value::Bool(true));
            }
        }
        ProtocolConfig::Vnc(config) => {
            if let Some(jump_id) = config.jump_host_id {
                map.insert(
                    "jump_host".to_string(),
                    serde_json::Value::String(resolve_jump(jump_id)),
                );
            }
            if config.hide_floating_toolbar {
                map.insert(
                    "hide_floating_toolbar".to_string(),
                    serde_json::Value::Bool(true),
                );
            }
            if config.mptcp {
                map.insert("mptcp".to_string(), serde_json::Value::Bool(true));
            }
            if let Some(ref viewer) = config.vnc_viewer_override {
                map.insert(
                    "vnc_viewer_override".to_string(),
                    serde_json::Value::String(viewer.clone()),
                );
            }
        }
        ProtocolConfig::Spice(config) => {
            if let Some(jump_id) = config.jump_host_id {
                map.insert(
                    "jump_host".to_string(),
                    serde_json::Value::String(resolve_jump(jump_id)),
                );
            }
        }
        ProtocolConfig::Serial(config) => {
            map.insert(
                "device".to_string(),
                serde_json::Value::String(config.device.clone()),
            );
            map.insert(
                "baud_rate".to_string(),
                serde_json::Value::String(config.baud_rate.display_name().to_string()),
            );
            map.insert(
                "data_bits".to_string(),
                serde_json::Value::String(config.data_bits.display_name().to_string()),
            );
            map.insert(
                "parity".to_string(),
                serde_json::Value::String(format!("{:?}", config.parity)),
            );
            map.insert(
                "stop_bits".to_string(),
                serde_json::Value::String(config.stop_bits.display_name().to_string()),
            );
            map.insert(
                "flow_control".to_string(),
                serde_json::Value::String(config.flow_control.display_name().to_string()),
            );
        }
        ProtocolConfig::ZeroTrust(zt_config) => {
            map.insert(
                "provider".to_string(),
                serde_json::Value::String(zt_config.provider.display_name().to_string()),
            );
            if let rustconn_core::models::ZeroTrustProviderConfig::AwsSsm(ref cfg) =
                zt_config.provider_config
            {
                map.insert("aws_profile".to_string(), serde_json::json!(cfg.profile));
                if let Some(ref region) = cfg.region {
                    map.insert("aws_region".to_string(), serde_json::json!(region));
                }
            }
            if !zt_config.custom_args.is_empty() {
                map.insert(
                    "custom_args".to_string(),
                    serde_json::json!(zt_config.custom_args),
                );
            }
        }
        ProtocolConfig::Sftp(config) => {
            if let Some(jump_id) = config.jump_host_id {
                map.insert(
                    "jump_host".to_string(),
                    serde_json::Value::String(resolve_jump(jump_id)),
                );
            }
        }
        ProtocolConfig::Web(config) => {
            map.insert(
                "browser_mode".to_string(),
                serde_json::Value::String(format!("{:?}", config.browser_mode)),
            );
            map.insert(
                "javascript_enabled".to_string(),
                serde_json::Value::Bool(config.javascript_enabled),
            );
            if let Some(ref browser) = config.browser {
                map.insert(
                    "browser_command".to_string(),
                    serde_json::Value::String(browser.clone()),
                );
            }
            if let Some(ref ua) = config.user_agent {
                map.insert(
                    "user_agent".to_string(),
                    serde_json::Value::String(ua.clone()),
                );
            }
            if config.accept_invalid_certs {
                map.insert(
                    "accept_invalid_certs".to_string(),
                    serde_json::Value::Bool(true),
                );
            }
            if config.hide_floating_toolbar {
                map.insert(
                    "hide_floating_toolbar".to_string(),
                    serde_json::Value::Bool(true),
                );
            }
            if config.private_mode {
                map.insert("private_mode".to_string(), serde_json::Value::Bool(true));
            }
            if (config.zoom_level - 1.0).abs() > f64::EPSILON {
                map.insert(
                    "zoom_level".to_string(),
                    serde_json::json!(config.zoom_level),
                );
            }
            if let Some(proxy) = &config.socks_proxy {
                map.insert("socks_proxy".to_string(), serde_json::json!(proxy));
            }
            if let Some(user) = &config.socks_proxy_username {
                map.insert("socks_proxy_username".to_string(), serde_json::json!(user));
            }
            // The variable's name, not its value.
            if let Some(variable) = &config.socks_proxy_password_variable {
                map.insert(
                    "socks_proxy_password_variable".to_string(),
                    serde_json::json!(variable),
                );
            }
        }
        ProtocolConfig::WinRm(config) => {
            map.insert(
                "use_ssl".to_string(),
                serde_json::Value::Bool(config.use_ssl),
            );
            if config.accept_invalid_certs {
                map.insert(
                    "accept_invalid_certs".to_string(),
                    serde_json::Value::Bool(true),
                );
            }
            if let Some(jump_id) = config.jump_host_id {
                map.insert(
                    "jump_host".to_string(),
                    serde_json::Value::String(resolve_jump(jump_id)),
                );
            }
            // What the client is given: a secret option a hand-edited config
            // may hold is dropped at launch, so it is not printed either.
            let custom_args = rustconn_core::protocol::launch_custom_args(config);
            if !custom_args.is_empty() {
                map.insert("custom_args".to_string(), serde_json::json!(custom_args));
            }
        }
        _ => {}
    }

    // Every protocol setting, in the connections-file shape. The flat keys
    // above stay for existing scripts; this one is complete.
    map.insert(
        "protocol_config".to_string(),
        protocol_settings(connection)?,
    );

    // Monitoring config
    if let Some(ref mon) = connection.monitoring_config {
        map.insert(
            "monitoring_enabled".to_string(),
            serde_json::json!(mon.enabled),
        );
        if let Some(interval) = mon.interval_secs {
            map.insert(
                "monitoring_interval_secs".to_string(),
                serde_json::json!(interval),
            );
        }
    }

    Ok(obj)
}

/// Print connection details as CSV (key,value pairs).
fn print_csv(connection: &Connection) -> Result<(), CliError> {
    println!("field,value");
    println!("id,{}", connection.id);
    println!("name,{}", crate::format::escape_csv_field(&connection.name));
    println!("host,{}", crate::format::escape_csv_field(&connection.host));
    println!("port,{}", crate::util::display_port(connection));
    println!("protocol,{}", connection.protocol.as_str());
    if let Some(ref user) = connection.username {
        println!("username,{}", crate::format::escape_csv_field(user));
    }
    if let Some(env) = connection.environment.display() {
        println!("environment,{}", crate::format::escape_csv_field(env));
    }
    if !connection.tags.is_empty() {
        println!(
            "tags,{}",
            crate::format::escape_csv_field(&connection.tags.join(";"))
        );
    }
    if let Some(ref desc) = connection.description {
        println!("description,{}", crate::format::escape_csv_field(desc));
    }
    println!("created_at,{}", connection.created_at.to_rfc3339());
    println!("updated_at,{}", connection.updated_at.to_rfc3339());
    if let Some(last) = connection.last_connected {
        println!("last_connected,{}", last.to_rfc3339());
    }
    println!(
        "password_source,{}",
        crate::format::escape_csv_field(&format!("{:?}", connection.password_source))
    );
    println!("offer_as_jump_host,{}", connection.offer_as_jump_host);
    for (key, value) in protocol_setting_rows(&protocol_settings(connection)?) {
        println!(
            "{},{}",
            crate::format::escape_csv_field(&format!("protocol_config.{key}")),
            crate::format::escape_csv_field(&value)
        );
    }
    Ok(())
}

/// Print connection details as human-readable table (original behavior).
#[expect(
    clippy::too_many_lines,
    reason = "table output enumerates every persisted Connection field with a label; \
              splitting per protocol only fragments the linear render"
)]
fn print_table(
    connection: &Connection,
    connections: &[Connection],
    backend: Option<&str>,
) -> Result<(), CliError> {
    let resolve_jump = |jump_id: uuid::Uuid| -> String {
        connections
            .iter()
            .find(|c| c.id == jump_id)
            .map_or_else(|| jump_id.to_string(), |c| c.name.clone())
    };

    println!("Connection Details:");
    println!("  ID:       {}", connection.id);
    println!("  Name:     {}", connection.name);
    println!("  Host:     {}", connection.host);
    println!("  Port:     {}", crate::util::display_port(connection));
    println!("  Protocol: {}", connection.protocol);

    if let Some(ref desc) = connection.description {
        println!("  Description: {desc}");
    }
    if let Some(ref icon) = connection.icon {
        println!("  Icon:     {icon}");
    }
    if connection.is_pinned {
        println!("  Pinned:   yes");
    }

    if let Some(ref user) = connection.username {
        println!("  Username: {user}");
    }
    if let Some(ref kdbx) = connection.kdbx_path_override {
        println!("  KeePass:  {}", kdbx.display());
    }
    if let Some(backend) = backend {
        println!("  Backend:  {backend}");
    }
    if let Some(entry) = connection.chosen_vault_entry() {
        println!("  Vault entry: {} (read by RustConn only)", entry.name);
    }

    if let Some(env) = connection.environment.display() {
        println!("  Environment: {env}");
    }
    if !connection.tags.is_empty() {
        println!("  Tags:     {}", connection.tags.join(", "));
    }

    if !connection.fallback_jump_host_ids.is_empty() {
        let names: Vec<String> = connection
            .fallback_jump_host_ids
            .iter()
            .map(|id| resolve_jump(*id))
            .collect();
        println!("  Fallback Jump Hosts: {}", names.join(", "));
    }

    if let Some(last) = connection.last_connected {
        println!("  Last used: {}", last.format("%Y-%m-%d %H:%M:%S"));
    }

    match connection.protocol_config {
        ProtocolConfig::Ssh(ref config) => {
            let method = match config.auth_method {
                SshAuthMethod::Password => "password",
                SshAuthMethod::PublicKey => "publickey",
                SshAuthMethod::KeyboardInteractive => "keyboard-interactive",
                SshAuthMethod::Agent => "agent",
                SshAuthMethod::SecurityKey => "security-key",
            };
            println!("  Auth:     {method}");
            if let Some(ref key) = config.key_path {
                println!("  Key Path: {}", key.display());
            }
            if let Some(ref jump) = config.proxy_jump {
                println!("  Proxy Jump: {jump}");
            }
            if let Some(jump_id) = config.jump_host_id {
                println!("  Jump Host: {}", resolve_jump(jump_id));
            }
            if let Some(ref socket) = config.ssh_agent_socket {
                println!("  SSH Agent Socket: {socket}");
            }
            if config.mptcp {
                println!("  MPTCP:    enabled");
            }
        }
        ProtocolConfig::Rdp(ref config) => {
            if let Some(ref domain) = connection.domain {
                println!("  Domain:   {domain}");
            }
            println!(
                "  External Window: {}",
                config.external_display_mode.display_name()
            );
            if let Some(ref res) = config.resolution {
                println!("  Resolution: {}x{}", res.width, res.height);
            }
            if config.disable_nla {
                println!("  NLA:      disabled");
            }
            if config.ignore_certificate {
                println!("  Certificate: not verified");
            }
            if !config.dynamic_resolution {
                println!("  Dynamic Resolution: disabled");
            }
            if config.smart_sizing {
                println!("  Smart Sizing: enabled");
            }
            if let Some(ref client) = config.freerdp_client_override {
                println!("  FreeRDP Client: {client}");
            }
            if !matches!(
                config.security_layer,
                rustconn_core::models::RdpSecurityLayer::Negotiate
            ) {
                println!("  Security: {}", config.security_layer.display_name());
            }
            if let Some(level) = config.tls_security_level {
                println!("  TLS Level: {level}");
            }
            println!(
                "  Clipboard: {}",
                config.effective_clipboard_direction().as_cli_str()
            );
            println!("  Audio:    {}", config.effective_audio_mode().as_cli_str());
            if config.printer_enabled {
                println!("  Printer:  enabled");
            }
            if config.hide_floating_toolbar {
                println!("  Session Toolbar: hidden");
            }
            if let Some(jump_id) = config.jump_host_id {
                println!("  Jump Host: {}", resolve_jump(jump_id));
            }
            if config.autotype_delay_ms != 20 {
                println!("  Autotype Delay: {}ms", config.autotype_delay_ms);
            }
            if config.autotype_initial_delay_ms != 0 {
                println!(
                    "  Autotype Initial Delay: {}ms",
                    config.autotype_initial_delay_ms
                );
            }
            if config.mptcp {
                println!("  MPTCP:    enabled");
            }
        }
        ProtocolConfig::Serial(ref config) => {
            println!("  Device:   {}", config.device);
            println!("  Baud:     {}", config.baud_rate.display_name());
            println!(
                "  Config:   {}{}{} flow={}",
                config.data_bits.display_name(),
                match config.parity {
                    rustconn_core::models::SerialParity::None => "N",
                    rustconn_core::models::SerialParity::Odd => "O",
                    rustconn_core::models::SerialParity::Even => "E",
                },
                match config.stop_bits {
                    rustconn_core::models::SerialStopBits::One => "1",
                    rustconn_core::models::SerialStopBits::Two => "2",
                },
                config.flow_control.display_name(),
            );
        }
        ProtocolConfig::Sftp(ref config) => {
            if let Some(ref socket) = config.ssh_agent_socket {
                println!("  SSH Agent Socket: {socket}");
            }
            if let Some(jump_id) = config.jump_host_id {
                println!("  Jump Host: {}", resolve_jump(jump_id));
            }
        }
        ProtocolConfig::ZeroTrust(ref zt_config) => {
            println!("  Provider: {}", zt_config.provider);
            if let rustconn_core::models::ZeroTrustProviderConfig::AwsSsm(ref cfg) =
                zt_config.provider_config
            {
                println!("  AWS Profile: {}", cfg.profile);
                if let Some(ref region) = cfg.region {
                    println!("  AWS Region: {region}");
                }
            }
            if let rustconn_core::models::ZeroTrustProviderConfig::HoopDev(ref cfg) =
                zt_config.provider_config
            {
                println!("  Connection Name: {}", cfg.connection_name);
                if let Some(ref url) = cfg.gateway_url {
                    println!("  Gateway URL: {url}");
                }
                if let Some(ref url) = cfg.grpc_url {
                    println!("  gRPC URL: {url}");
                }
            }
            if !zt_config.custom_args.is_empty() {
                println!("  Custom Args: {}", zt_config.custom_args.join(" "));
            }
        }
        ProtocolConfig::Vnc(ref config) => {
            if let Some(jump_id) = config.jump_host_id {
                println!("  Jump Host: {}", resolve_jump(jump_id));
            }
            if config.hide_floating_toolbar {
                println!("  Session Toolbar: hidden");
            }
            if config.mptcp {
                println!("  MPTCP:    enabled");
            }
            if let Some(ref viewer) = config.vnc_viewer_override {
                println!("  VNC Viewer: {viewer}");
            }
        }
        ProtocolConfig::Spice(ref config) => {
            if let Some(jump_id) = config.jump_host_id {
                println!("  Jump Host: {}", resolve_jump(jump_id));
            }
        }
        ProtocolConfig::Web(ref config) => {
            println!("  Browser Mode: {:?}", config.browser_mode);
            println!(
                "  JavaScript:   {}",
                if config.javascript_enabled {
                    "enabled"
                } else {
                    "disabled"
                }
            );
            if let Some(ref browser) = config.browser {
                println!("  Browser Cmd:  {browser}");
            }
            if let Some(ref ua) = config.user_agent {
                println!("  User Agent:   {ua}");
            }
            if config.accept_invalid_certs {
                println!("  Accept Invalid TLS: yes");
            }
            if config.hide_floating_toolbar {
                println!("  Navigation Toolbar: hidden");
            }
            if config.private_mode {
                println!("  Private Mode: yes");
            }
            if (config.zoom_level - 1.0).abs() > f64::EPSILON {
                println!("  Zoom Level:   {:.0}%", config.zoom_level * 100.0);
            }
            if let Some(proxy) = &config.socks_proxy {
                println!("  SOCKS Proxy:  {proxy}");
            }
            if let Some(user) = &config.socks_proxy_username {
                println!("  SOCKS User:   {user}");
            }
            if let Some(variable) = &config.socks_proxy_password_variable {
                println!("  SOCKS Password Var: {variable}");
            }
        }
        ProtocolConfig::WinRm(ref config) => {
            println!(
                "  HTTPS:        {}",
                if config.use_ssl { "yes" } else { "no" }
            );
            if config.accept_invalid_certs {
                println!("  Accept Invalid TLS: yes");
            }
            if let Some(jump_id) = config.jump_host_id {
                println!("  Jump Host: {}", resolve_jump(jump_id));
            }
            let custom_args = rustconn_core::protocol::launch_custom_args(config);
            if !custom_args.is_empty() {
                println!("  Custom Args: {}", custom_args.join(" "));
            }
        }
        _ => {}
    }

    if let Some(ref mon) = connection.monitoring_config {
        let enabled = mon
            .enabled
            .map_or("global", |e| if e { "yes" } else { "no" });
        println!("  Monitoring: {enabled}");
        if let Some(interval) = mon.interval_secs {
            println!("  Mon. interval: {interval}s");
        }
    }

    println!("  Password Source: {:?}", connection.password_source);
    // Only an SSH connection can be a gateway, and on is the default, so the
    // line appears only for the opt-out (issue #465).
    if connection.protocol == rustconn_core::models::ProtocolType::Ssh
        && !connection.offer_as_jump_host
    {
        println!("  Offered as Jump Host: no");
    }
    let rows = protocol_setting_rows(&protocol_settings(connection)?);
    if !rows.is_empty() {
        println!("  Protocol Settings:");
        for (key, value) in rows {
            println!("    {key}: {value}");
        }
    }

    Ok(())
}

/// The backend profile the connection chooses: none while its "Use a
/// Different Backend" switch is off, when the choice is kept but not used.
fn chosen_backend(connection: &rustconn_core::models::Connection) -> Option<uuid::Uuid> {
    connection
        .secret_backend
        .filter(|_| !connection.secret_backend_off)
}

#[cfg(test)]
mod schema_tests {
    use rustconn_core::models::Connection;

    use super::connection_json;

    fn keys(value: &serde_json::Value) -> Vec<&str> {
        let mut keys: Vec<&str> = value
            .as_object()
            .expect("an object")
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        keys
    }

    /// The documented `show --format json` schema (docs/CLI_REFERENCE.md,
    /// "JSON schema"): these keys are always present, and unset values are
    /// `null`. A change here is a change to what wrappers rely on.
    #[test]
    fn show_json_always_has_the_documented_base_keys() {
        let conn = Connection::new_ssh("web1".into(), "192.0.2.5".into(), 22);
        let json = connection_json(&conn, std::slice::from_ref(&conn), &[], None).expect("json");
        let expected = [
            "created_at",
            "description",
            "domain",
            "environment",
            "group_id",
            "group_name",
            "host",
            "icon",
            "id",
            "is_dynamic",
            "is_pinned",
            "kdbx_path",
            "last_connected",
            "name",
            "offer_as_jump_host",
            "password_source",
            "port",
            "protocol",
            "protocol_config",
            "secret_backend",
            "session_recording_enabled",
            "skip_port_check",
            "tags",
            "updated_at",
            "username",
            "vault_entry",
            "window_mode",
        ];
        let got = keys(&json);
        // SSH adds `auth_method` (and, when set, key_path, proxy_jump, ...).
        for key in expected {
            assert!(got.contains(&key), "missing {key}: {got:?}");
        }
        assert_eq!(got.len(), expected.len() + 1, "{got:?}");
        assert!(got.contains(&"auth_method"));
        assert_eq!(json["protocol"], "ssh");
        assert_eq!(json["port"], 22);
        assert!(json["username"].is_null());
        assert!(json["tags"].is_array());
        assert!(json["is_pinned"].is_boolean());
        assert!(json["secret_backend"].is_null());
        assert!(json["vault_entry"].is_null());
    }

    /// `secret_backend` and `vault_entry` are `{"id", "name"}` objects when set;
    /// a backend whose switch is off is not reported.
    #[test]
    fn show_json_reports_the_backend_and_the_vault_entry() {
        let mut conn = Connection::new_ssh("web1".into(), "192.0.2.5".into(), 22);
        let profile = uuid::Uuid::new_v4();
        conn.secret_backend = Some(profile);
        conn.vault_entry = Some(rustconn_core::models::VaultEntryRef {
            id: "4f1c2e0a".into(),
            name: "Database".into(),
        });
        let json =
            connection_json(&conn, std::slice::from_ref(&conn), &[], Some("Work")).expect("json");
        assert_eq!(json["secret_backend"]["id"], profile.to_string());
        assert_eq!(json["secret_backend"]["name"], "Work");
        assert_eq!(json["vault_entry"]["id"], "4f1c2e0a");
        assert_eq!(json["vault_entry"]["name"], "Database");

        conn.secret_backend_off = true;
        let json = connection_json(&conn, std::slice::from_ref(&conn), &[], None).expect("json");
        assert!(json["secret_backend"].is_null());
    }

    /// No secret ever appears in the `show` document.
    #[test]
    fn show_json_has_no_password_field() {
        let conn = Connection::new_ssh("web1".into(), "192.0.2.5".into(), 22);
        let json = connection_json(&conn, std::slice::from_ref(&conn), &[], None).expect("json");
        assert!(
            keys(&json)
                .iter()
                .all(|k| !k.contains("password") || *k == "password_source")
        );
    }
}
