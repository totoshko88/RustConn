//! Add connection command.

use std::path::Path;

use rustconn_core::config::ConfigManager;
use rustconn_core::models::{
    AwsSsmConfig, AzureBastionConfig, AzureSshConfig, BoundaryConfig, CloudflareAccessConfig,
    Connection, GcpIapConfig, GenericZeroTrustConfig, HoopDevConfig, OciBastionConfig, PortForward,
    PortForwardDirection, ProtocolConfig, ProtocolType, RdpGateway, Resolution, SharedFolder,
    SshAuthMethod, TailscaleSshConfig, TeleportConfig, ZeroTrustConfig, ZeroTrustProvider,
    ZeroTrustProviderConfig,
};

use crate::error::CliError;
use crate::util::{
    create_config_manager, default_port_for_protocol, find_connection, parse_protocol_type,
};

/// Parameters for the `add` command
#[expect(
    clippy::struct_excessive_bools,
    reason = "AddParams/UpdateParams mirror Clap-derived flags 1:1; bundling related \
              booleans into enums would force callers to convert and obscure CLI mapping"
)]
pub(super) struct AddParams<'a> {
    pub name: &'a str,
    pub host: &'a str,
    pub port: Option<u16>,
    pub protocol: &'a str,
    pub user: Option<&'a str>,
    /// Read a password from stdin and store it in the secret backend.
    pub password_stdin: bool,
    /// Print only the new connection's UUID on stdout; every other message
    /// goes to stderr.
    pub print_id: bool,
    pub key: Option<&'a Path>,
    pub auth_method: Option<&'a str>,
    pub device: Option<&'a str>,
    pub baud_rate: Option<u32>,
    pub icon: Option<&'a str>,
    pub ssh_agent_socket: Option<&'a str>,
    pub kdbx_path: Option<&'a Path>,
    pub provider: Option<&'a str>,
    pub hoop_connection_name: Option<&'a str>,
    pub hoop_gateway_url: Option<&'a str>,
    pub hoop_grpc_url: Option<&'a str>,
    pub aws_profile: Option<&'a str>,
    pub aws_region: Option<&'a str>,
    pub gcp_zone: Option<&'a str>,
    pub gcp_project: Option<&'a str>,
    pub resource_group: Option<&'a str>,
    pub bastion_name: Option<&'a str>,
    pub vm_name: Option<&'a str>,
    pub bastion_id: Option<&'a str>,
    pub target_resource_id: Option<&'a str>,
    pub target_private_ip: Option<&'a str>,
    pub teleport_cluster: Option<&'a str>,
    pub boundary_target: Option<&'a str>,
    pub boundary_addr: Option<&'a str>,
    pub custom_command: Option<&'a str>,
    pub keep_shell: Option<bool>,
    pub jump_host: Option<&'a str>,
    pub fallback_jump_hosts: &'a [String],
    pub keep_alive_interval: Option<u32>,
    pub keep_alive_count: Option<u32>,
    pub ssh_verbose: bool,
    pub mptcp: bool,
    pub ignore_certificate: bool,
    pub tags: Option<&'a str>,
    pub description: Option<&'a str>,
    pub group: Option<&'a str>,
    pub domain: Option<&'a str>,
    pub window_mode: Option<&'a str>,
    pub skip_port_check: bool,
    pub x11_forwarding: bool,
    pub agent_forwarding: bool,
    pub compression: bool,
    pub startup_command: Option<&'a str>,
    pub proxy_command: Option<&'a str>,
    pub network_mode: Option<&'a str>,
    pub ssh_option: &'a [(String, String)],
    pub local_forward: &'a [String],
    pub remote_forward: &'a [String],
    pub dynamic_forward: &'a [String],
    pub gateway: Option<&'a str>,
    pub gateway_port: Option<u16>,
    pub gateway_username: Option<&'a str>,
    pub remote_app_program: Option<&'a str>,
    pub remote_app_args: Option<&'a str>,
    pub remote_app_name: Option<&'a str>,
    pub resolution: Option<&'a str>,
    pub color_depth: Option<u8>,
    pub disable_nla: bool,
    pub kerberos: bool,
    pub kdc_address: Option<&'a str>,
    pub rdp_no_dynamic_resolution: bool,
    pub rdp_smart_sizing: bool,
    pub rdp_view_only: bool,
    pub keyboard_layout: Option<u32>,
    pub audio_redirect: bool,
    pub audio_mode: Option<&'a str>,
    pub printer: bool,
    pub shared_folder: &'a [String],
    // VNC
    pub vnc_client_mode: Option<&'a str>,
    pub vnc_performance: Option<&'a str>,
    pub vnc_encoding: Option<&'a str>,
    pub vnc_compression: Option<u8>,
    pub vnc_quality: Option<u8>,
    pub vnc_view_only: bool,
    pub vnc_no_scaling: bool,
    pub vnc_no_clipboard: bool,
    pub vnc_toolbar: Option<bool>,
    pub vnc_custom_arg: &'a [String],
    pub vnc_viewer: Option<&'a str>,
    pub vnc_desktop_size: Option<&'a str>,
    pub vnc_resolution: Option<&'a str>,
    // SPICE
    pub spice_tls: bool,
    pub spice_ca_cert: Option<&'a str>,
    pub spice_skip_cert_verify: bool,
    pub spice_usb_redirection: bool,
    pub spice_no_clipboard: bool,
    pub spice_image_compression: Option<&'a str>,
    pub spice_proxy: Option<&'a str>,
    pub spice_shared_folder: &'a [String],
    // MOSH
    pub mosh_ssh_port: Option<u16>,
    pub mosh_port_range: Option<&'a str>,
    pub mosh_server_binary: Option<&'a str>,
    pub mosh_predict: Option<&'a str>,
    pub mosh_custom_arg: &'a [String],
    // Serial wave-2
    pub serial_data_bits: Option<&'a str>,
    pub serial_stop_bits: Option<&'a str>,
    pub serial_parity: Option<&'a str>,
    pub serial_flow_control: Option<&'a str>,
    pub serial_custom_arg: &'a [String],
    /// `--backspace-sends`, `--delete-sends`, `--offer-as-jump-host`
    pub terminal: crate::commands::add::TerminalOptions<'a>,
    // RDP
    pub rdp_display_mode: Option<&'a str>,
    pub rdp_resolution: Option<&'a str>,
    pub rdp_freerdp_client: Option<&'a str>,
    // Web
    pub browser_mode: Option<&'a str>,
    pub javascript: Option<bool>,
    pub user_agent: Option<&'a str>,
    pub accept_invalid_certs: Option<bool>,
    pub web_toolbar: Option<bool>,
    pub private_mode: bool,
    pub zoom_level: Option<f64>,
    pub tunnel_via: Option<&'a str>,
    pub socks_proxy: Option<&'a str>,
    pub socks_proxy_user: Option<&'a str>,
    pub socks_proxy_password_var: Option<&'a str>,
    pub browser: Option<&'a str>,
    // WinRM
    pub winrm_ssl: bool,
    pub winrm_accept_invalid_certs: bool,
    // Kubernetes
    pub kubernetes: KubernetesArgs<'a>,
}

/// The Kubernetes flags of `add` and `update`, applied by
/// [`apply_kubernetes_fields`].
pub(super) struct KubernetesArgs<'a> {
    pub kubeconfig: Option<&'a str>,
    pub context: Option<&'a str>,
    pub namespace: Option<&'a str>,
    pub pod: Option<&'a str>,
    pub container: Option<&'a str>,
    pub shell: Option<&'a str>,
    /// `Some(true)` for busybox mode, `Some(false)` (update only) for exec.
    pub busybox: Option<bool>,
    pub busybox_image: Option<&'a str>,
    pub custom_args: &'a [String],
}

impl KubernetesArgs<'_> {
    /// The first Kubernetes flag given, for the error a non-Kubernetes
    /// connection gets; `None` when no Kubernetes flag was given.
    pub(super) fn first_flag(&self) -> Option<&'static str> {
        [
            (self.kubeconfig.is_some(), "--kubeconfig"),
            (self.context.is_some(), "--context"),
            (self.namespace.is_some(), "--namespace"),
            (self.pod.is_some(), "--pod"),
            (self.container.is_some(), "--container"),
            (self.shell.is_some(), "--shell"),
            (self.busybox.is_some(), "--busybox"),
            (self.busybox_image.is_some(), "--busybox-image"),
            (!self.custom_args.is_empty(), "--k8s-custom-arg"),
        ]
        .into_iter()
        .find_map(|(given, flag)| given.then_some(flag))
    }
}

/// Applies the Kubernetes flags to a `KubernetesConfig`, shared by `add` and
/// `update`.
///
/// `host` is `-H/--host`: a Kubernetes connection has no network host, so the
/// value names the pod, the same as `--pod` (giving both with different names
/// is refused rather than one silently winning). An empty value clears an
/// optional field. The rules are the GUI editor's: busybox mode runs a
/// temporary pod, so it excludes a pod and a container in the same call, and
/// without it a pod is required. The editor keeps a stored pod while busybox
/// mode is on (the field is only greyed out), so switching modes here keeps it
/// as well. The shell is limited by clap to the editor's four choices.
///
/// # Errors
/// Returns [`CliError::Config`] for a conflicting pod, busybox mode combined
/// with a pod or container, `--busybox-image` outside busybox mode, a result
/// with neither a pod nor busybox mode, or a kubeconfig path that cannot be
/// made absolute.
pub(super) fn apply_kubernetes_fields(
    cfg: &mut rustconn_core::models::KubernetesConfig,
    host: Option<&str>,
    args: &KubernetesArgs<'_>,
) -> Result<(), CliError> {
    let host = host.map(str::trim).filter(|h| !h.is_empty());
    let pod = match (host, args.pod) {
        (Some(host), Some(pod)) if host != pod.trim() => {
            return Err(CliError::Config(format!(
                "-H/--host and --pod both name the pod of a Kubernetes connection \
                 ('{host}' and '{}'); give one of them",
                pod.trim()
            )));
        }
        (Some(host), _) => Some(host),
        (None, pod) => pod,
    };
    let named = |value: Option<&str>| value.is_some_and(|v| !v.trim().is_empty());
    if args.busybox == Some(true) && (named(pod) || named(args.container)) {
        return Err(CliError::Config(
            "--busybox runs a temporary pod and cannot be combined with --pod, -H/--host \
             or --container"
                .into(),
        ));
    }

    let value = |text: &str| (!text.trim().is_empty()).then(|| text.trim().to_string());
    if let Some(path) = args.kubeconfig {
        cfg.kubeconfig = crate::util::kdbx_path_arg(path)?;
    }
    if let Some(context) = args.context {
        cfg.context = value(context);
    }
    if let Some(namespace) = args.namespace {
        cfg.namespace = value(namespace);
    }
    if let Some(pod) = pod {
        cfg.pod = value(pod);
    }
    if let Some(container) = args.container {
        cfg.container = value(container);
    }
    if let Some(shell) = args.shell {
        cfg.shell = shell.to_string();
    }
    if let Some(busybox) = args.busybox {
        cfg.use_busybox = busybox;
    }
    if let Some(image) = args.busybox_image {
        if !cfg.use_busybox {
            return Err(CliError::Config(
                "--busybox-image applies only in busybox mode; add --busybox".into(),
            ));
        }
        cfg.busybox_image = value(image)
            .unwrap_or_else(|| rustconn_core::models::KubernetesConfig::default().busybox_image);
    }
    cfg.custom_args.extend(args.custom_args.iter().cloned());

    if !cfg.use_busybox && cfg.pod.is_none() {
        return Err(CliError::Config(
            "A Kubernetes connection needs a pod: pass it with -H/--host or --pod, \
             or use --busybox for a temporary pod"
                .into(),
        ));
    }
    Ok(())
}

/// Add connection command handler
///
/// # Errors
///
/// Returns:
/// - [`CliError::Config`] when connections cannot be loaded or saved, or when
///   the requested protocol / auth method / port combination is invalid
/// - [`CliError::Group`] when `--group` is set and the group cannot be created
#[expect(
    clippy::needless_pass_by_value,
    clippy::too_many_lines,
    reason = "AddParams is consumed by value to take ownership of borrowed flag values \
              from Clap; the long body builds every protocol's connection inline"
)]
pub(super) fn cmd_add(config_path: Option<&Path>, params: AddParams<'_>) -> Result<(), CliError> {
    // Reject --password-stdin on a build without a secret backend before writing
    // anything, rather than saving the connection and then failing on the store.
    #[cfg(not(feature = "secret-management"))]
    if params.password_stdin {
        return Err(CliError::Secret(
            "--password-stdin requires a build with the 'secret-management' feature".into(),
        ));
    }

    let (protocol_type, default_port) = parse_protocol(params.protocol)?;
    let port = params.port.unwrap_or(default_port);
    // A Web connection's port is its URL's (or the scheme default); `--port`
    // only fills in for a URL that names neither.
    let port = if protocol_type == ProtocolType::Web {
        crate::util::web_port(params.host, port)
    } else {
        port
    };

    let ssh_auth = params.auth_method.map(parse_auth_method).transpose()?;

    // For serial, use --device if provided, otherwise use --host as device
    let effective_host = if protocol_type == ProtocolType::Serial {
        params.device.unwrap_or(params.host)
    } else {
        params.host
    };

    let mut connection = if protocol_type == ProtocolType::ZeroTrust {
        create_zerotrust_connection(params.name, &params)?
    } else {
        create_connection(
            params.name,
            effective_host,
            port,
            protocol_type,
            params.key,
            ssh_auth,
        )?
    };

    // Apply serial-specific settings
    if protocol_type == ProtocolType::Serial
        && let rustconn_core::models::ProtocolConfig::Serial(ref mut config) =
            connection.protocol_config
        && let Some(baud) = params.baud_rate
    {
        config.baud_rate = crate::util::parse_baud_rate(baud)?;
    }

    // Kubernetes: -H names the pod (the connection has no network host), and
    // a Kubernetes flag on any other protocol is a mistake, not a no-op.
    if let rustconn_core::models::ProtocolConfig::Kubernetes(ref mut config) =
        connection.protocol_config
    {
        apply_kubernetes_fields(config, Some(params.host), &params.kubernetes)?;
    } else if let Some(flag) = params.kubernetes.first_flag() {
        return Err(CliError::Config(format!(
            "{flag} is only valid for Kubernetes connections, not {protocol_type:?}"
        )));
    }

    if let Some(username) = params.user {
        connection.username = Some(username.to_string());
    }

    if let Some(icon) = params.icon {
        crate::util::check_icon(icon)?;
        connection.icon = Some(icon.to_string());
    }

    if let Some(path) = params.kdbx_path {
        connection.kdbx_path_override = Some(crate::util::absolute_kdbx_path(path)?);
        // The GUI keeps the override only for a Vault password source.
        connection.password_source = rustconn_core::models::PasswordSource::Vault;
    }

    // Apply SSH agent socket for SSH/SFTP connections
    if let Some(socket) = params.ssh_agent_socket {
        match connection.protocol_config {
            rustconn_core::models::ProtocolConfig::Ssh(ref mut cfg) => {
                cfg.ssh_agent_socket = Some(socket.to_string());
            }
            rustconn_core::models::ProtocolConfig::Sftp(ref mut cfg) => {
                cfg.ssh_agent_socket = Some(socket.to_string());
            }
            _ => {
                tracing::warn!("--ssh-agent-socket is only applicable to SSH/SFTP connections");
            }
        }
    }

    // Apply SSH keep-alive and verbose settings
    if params.keep_alive_interval.is_some()
        || params.keep_alive_count.is_some()
        || params.ssh_verbose
    {
        match connection.protocol_config {
            rustconn_core::models::ProtocolConfig::Ssh(ref mut cfg) => {
                if let Some(interval) = params.keep_alive_interval {
                    cfg.keep_alive_interval = Some(interval);
                }
                if let Some(count) = params.keep_alive_count {
                    cfg.keep_alive_count_max = Some(count);
                }
                if params.ssh_verbose {
                    cfg.verbose = true;
                }
            }
            rustconn_core::models::ProtocolConfig::Sftp(ref mut cfg) => {
                if let Some(interval) = params.keep_alive_interval {
                    cfg.keep_alive_interval = Some(interval);
                }
                if let Some(count) = params.keep_alive_count {
                    cfg.keep_alive_count_max = Some(count);
                }
                if params.ssh_verbose {
                    cfg.verbose = true;
                }
            }
            _ => {
                if params.keep_alive_interval.is_some() || params.keep_alive_count.is_some() {
                    tracing::warn!(
                        "--keep-alive-interval/--keep-alive-count are only applicable to SSH/SFTP connections"
                    );
                }
                if params.ssh_verbose {
                    tracing::warn!("--ssh-verbose is only applicable to SSH/SFTP connections");
                }
            }
        }
    }

    // Apply RDP/VNC ignore-certificate setting
    if params.ignore_certificate {
        match connection.protocol_config {
            rustconn_core::models::ProtocolConfig::Rdp(ref mut cfg) => {
                cfg.ignore_certificate = true;
            }
            rustconn_core::models::ProtocolConfig::Vnc(ref mut cfg) => {
                cfg.accept_certificate = true;
            }
            _ => {
                tracing::warn!(
                    "--ignore-certificate is only applicable to RDP and VNC connections"
                );
            }
        }
    }

    // Apply MPTCP setting (SSH, RDP, VNC)
    if params.mptcp {
        match connection.protocol_config {
            rustconn_core::models::ProtocolConfig::Ssh(ref mut cfg) => {
                cfg.mptcp = true;
            }
            rustconn_core::models::ProtocolConfig::Sftp(ref mut cfg) => {
                cfg.mptcp = true;
            }
            rustconn_core::models::ProtocolConfig::Rdp(ref mut cfg) => {
                cfg.mptcp = true;
            }
            rustconn_core::models::ProtocolConfig::Vnc(ref mut cfg) => {
                cfg.mptcp = true;
            }
            _ => {
                tracing::warn!("--mptcp is only applicable to SSH, SFTP, RDP, and VNC connections");
            }
        }
    }

    // Apply SSH wave-2 fields: x11, agent forwarding, compression, startup/proxy command,
    // custom options, port forwards
    if params.x11_forwarding
        || params.agent_forwarding
        || params.compression
        || params.startup_command.is_some()
        || params.proxy_command.is_some()
        || !params.ssh_option.is_empty()
        || !params.local_forward.is_empty()
        || !params.remote_forward.is_empty()
        || !params.dynamic_forward.is_empty()
    {
        match connection.protocol_config {
            rustconn_core::models::ProtocolConfig::Ssh(ref mut cfg) => {
                apply_ssh_wave2_fields(
                    cfg,
                    params.x11_forwarding.then_some(true),
                    params.agent_forwarding.then_some(true),
                    params.compression.then_some(true),
                    params.startup_command,
                    params.proxy_command,
                    params.ssh_option,
                    params.local_forward,
                    params.remote_forward,
                    params.dynamic_forward,
                )?;
            }
            rustconn_core::models::ProtocolConfig::Sftp(ref mut cfg) => {
                apply_ssh_wave2_fields(
                    cfg,
                    params.x11_forwarding.then_some(true),
                    params.agent_forwarding.then_some(true),
                    params.compression.then_some(true),
                    params.startup_command,
                    params.proxy_command,
                    params.ssh_option,
                    params.local_forward,
                    params.remote_forward,
                    params.dynamic_forward,
                )?;
            }
            _ => {
                tracing::warn!(
                    "SSH-specific options (--x11-forwarding, --agent-forwarding, --compression, \
                     --startup-command, --proxy-command, --ssh-option, --local-forward, \
                     --remote-forward, --dynamic-forward) are only applicable to SSH/SFTP connections"
                );
            }
        }
    }

    // Apply common metadata: tags, description, domain, window_mode, skip_port_check
    if let Some(tags_str) = params.tags {
        connection.tags = tags_str
            .split(',')
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty())
            .collect();
    }

    // Apply RDP-specific fields (gateway, RemoteApp, resolution, etc.)
    if params.gateway.is_some()
        || params.gateway_port.is_some()
        || params.gateway_username.is_some()
        || params.remote_app_program.is_some()
        || params.remote_app_args.is_some()
        || params.remote_app_name.is_some()
        || params.resolution.is_some()
        || params.color_depth.is_some()
        || params.disable_nla
        || params.kerberos
        || params.kdc_address.is_some()
        || params.rdp_no_dynamic_resolution
        || params.rdp_smart_sizing
        || params.rdp_view_only
        || params.rdp_freerdp_client.is_some()
        || params.keyboard_layout.is_some()
        || params.audio_redirect
        || params.audio_mode.is_some()
        || params.printer
        || !params.shared_folder.is_empty()
    {
        if let rustconn_core::models::ProtocolConfig::Rdp(ref mut cfg) = connection.protocol_config
        {
            apply_rdp_fields(cfg, &params)?;
        } else {
            tracing::warn!(
                "RDP-specific options (--gateway, --remote-app-*, --resolution, --color-depth, \
                 --disable-nla, --keyboard-layout, --audio-redirect, --printer, --shared-folder) \
                 are only applicable to RDP connections"
            );
        }
    }

    // Apply VNC-specific fields
    if params.vnc_client_mode.is_some()
        || params.vnc_performance.is_some()
        || params.vnc_encoding.is_some()
        || params.vnc_compression.is_some()
        || params.vnc_quality.is_some()
        || params.vnc_view_only
        || params.vnc_no_scaling
        || params.vnc_no_clipboard
        || params.vnc_toolbar.is_some()
        || !params.vnc_custom_arg.is_empty()
        || params.vnc_viewer.is_some()
    {
        if let rustconn_core::models::ProtocolConfig::Vnc(ref mut cfg) = connection.protocol_config
        {
            apply_vnc_fields(cfg, &params)?;
        } else {
            tracing::warn!("VNC-specific options (--vnc-*) are only applicable to VNC connections");
        }
    }

    // Apply SPICE-specific fields
    if params.spice_tls
        || params.spice_ca_cert.is_some()
        || params.spice_skip_cert_verify
        || params.spice_usb_redirection
        || params.spice_no_clipboard
        || params.spice_image_compression.is_some()
        || params.spice_proxy.is_some()
        || !params.spice_shared_folder.is_empty()
    {
        if let rustconn_core::models::ProtocolConfig::Spice(ref mut cfg) =
            connection.protocol_config
        {
            apply_spice_fields(cfg, &params)?;
        } else {
            tracing::warn!(
                "SPICE-specific options (--spice-*) are only applicable to SPICE connections"
            );
        }
    }

    // Apply MOSH-specific fields
    if params.mosh_ssh_port.is_some()
        || params.mosh_port_range.is_some()
        || params.mosh_server_binary.is_some()
        || params.mosh_predict.is_some()
        || !params.mosh_custom_arg.is_empty()
    {
        if let rustconn_core::models::ProtocolConfig::Mosh(ref mut cfg) = connection.protocol_config
        {
            apply_mosh_fields(cfg, &params)?;
        } else {
            tracing::warn!(
                "MOSH-specific options (--mosh-*) are only applicable to MOSH connections"
            );
        }
    }

    // Apply Serial wave-2 fields (data-bits, stop-bits, parity, flow-control, custom-arg)
    if params.serial_data_bits.is_some()
        || params.serial_stop_bits.is_some()
        || params.serial_parity.is_some()
        || params.serial_flow_control.is_some()
        || !params.serial_custom_arg.is_empty()
    {
        if let rustconn_core::models::ProtocolConfig::Serial(ref mut cfg) =
            connection.protocol_config
        {
            apply_serial_wave2_fields(cfg, &params)?;
        } else {
            tracing::warn!(
                "Serial-specific options (--serial-data-bits, --serial-stop-bits, \
                 --serial-parity, --serial-flow-control, --serial-custom-arg) \
                 are only applicable to Serial connections"
            );
        }
    }

    apply_terminal_options(&mut connection, params.terminal);
    // Apply RDP-specific settings
    apply_rdp_display_options(
        &mut connection,
        params.rdp_display_mode,
        params.rdp_resolution,
    )?;
    apply_vnc_size_options(
        &mut connection,
        params.vnc_desktop_size,
        params.vnc_resolution,
    )?;

    // Apply Web-specific settings
    if params.browser_mode.is_some()
        || params.javascript.is_some()
        || params.user_agent.is_some()
        || params.accept_invalid_certs.is_some()
        || params.web_toolbar.is_some()
        || params.private_mode
        || params.zoom_level.is_some()
    {
        if let rustconn_core::models::ProtocolConfig::Web(ref mut cfg) = connection.protocol_config
        {
            if let Some(mode) = params.browser_mode {
                // Clap's `value_parser` already restricts this to the three
                // names, so the catch-all is unreachable in practice. "embedded"
                // is stored as asked even though the CLI never opens a WebView —
                // see the same spot in `update.rs`.
                cfg.browser_mode = match mode {
                    "embedded" => rustconn_core::models::WebBrowserMode::Embedded,
                    "custom" => rustconn_core::models::WebBrowserMode::Custom,
                    _ => rustconn_core::models::WebBrowserMode::System,
                };
            }
            if let Some(js) = params.javascript {
                cfg.javascript_enabled = js;
            }
            if let Some(ua) = params.user_agent {
                if ua.chars().count() > 512 {
                    return Err(CliError::Config(
                        "--user-agent exceeds maximum allowed length of 512 characters".to_string(),
                    ));
                }
                cfg.user_agent = Some(ua.to_string());
            }
            if let Some(certs) = params.accept_invalid_certs {
                cfg.accept_invalid_certs = certs;
            }
            // Inverted: the flag offers the toolbar, the field hides it.
            if let Some(toolbar) = params.web_toolbar {
                cfg.hide_floating_toolbar = !toolbar;
            }
            if params.private_mode {
                cfg.private_mode = true;
            }
            if let Some(zoom) = params.zoom_level {
                if !(0.3..=3.0).contains(&zoom) {
                    return Err(CliError::Config(
                        "--zoom-level must be between 0.3 and 3.0".to_string(),
                    ));
                }
                cfg.zoom_level = zoom;
            }
        } else {
            tracing::warn!(
                "Web-specific options (--browser-mode, --javascript, --user-agent, \
                 --accept-invalid-certs, --private-mode, --zoom-level) are only applicable to Web connections"
            );
        }
    }

    if let Some(desc) = params.description {
        connection.description = Some(desc.to_string());
    }

    if let Some(domain) = params.domain {
        connection.domain = Some(domain.to_string());
    }

    if let Some(mode_str) = params.network_mode {
        // `value_parser` restricts this to the two known values, so the wildcard
        // is unreachable rather than a silent fallback.
        connection.network_mode = match mode_str {
            "direct" => rustconn_core::models::NetworkMode::Direct,
            _ => rustconn_core::models::NetworkMode::Inherit,
        };
    }

    if let Some(mode_str) = params.window_mode {
        connection.window_mode = match mode_str {
            "external" => rustconn_core::models::WindowMode::External,
            "fullscreen" => rustconn_core::models::WindowMode::Fullscreen,
            _ => rustconn_core::models::WindowMode::Embedded,
        };
        if !connection.supports_window_mode() {
            tracing::warn!(
                "--window-mode is currently honoured only for RDP and VNC connections; \
                 ignored for {:?}",
                connection.protocol
            );
        }
    }

    if params.skip_port_check {
        connection.skip_port_check = true;
    }

    let config_manager = create_config_manager(config_path)?;

    // Resolve --group: find or create the group, then assign group_id. Report
    // whether the group already existed or was created, with its resolved name
    // and ID, so a typo in the group name does not silently spawn a second
    // group under a near-identical name (issue: CLI group feedback). The
    // resolved name is read back from the group list rather than echoing the
    // argument, so a case-insensitive match to an existing group shows the
    // group's real spelling.
    let group_feedback: Option<String> = if let Some(group_name) = params.group {
        let (mut groups, loaded_groups) = crate::util::groups_to_edit(&config_manager)?;
        let groups_before = groups.len();
        let group_id = crate::util::find_or_create_group_id(&mut groups, group_name)?;
        let created = groups.len() > groups_before;
        // The resolved group is the one just found or appended; its stored name
        // may differ in case from the argument.
        let resolved_name = groups
            .iter()
            .find(|g| g.id == group_id)
            .map_or_else(|| group_name.to_string(), |g| g.name.clone());
        if created {
            loaded_groups.save(&config_manager, &groups)?;
            inform(
                params.print_id,
                &format!("Created group '{resolved_name}' with ID {group_id}"),
            );
        }
        connection.group_id = Some(group_id);
        let state = if created { "created" } else { "existing group" };
        Some(format!(
            " to group '{resolved_name}' ({state}, ID {group_id})"
        ))
    } else {
        None
    };

    let (mut connections, loaded) = crate::util::connections_to_edit(&config_manager)?;

    // Resolve --jump-host to a UUID by looking up existing connections
    if let Some(jump_host_ref) = params.jump_host {
        let jump_conn = find_connection(&connections, jump_host_ref)?;
        let jump_id = jump_conn.id;
        apply_jump_host_id(&mut connection, jump_id)?;
    }

    if !params.fallback_jump_hosts.is_empty() && params.jump_host.is_none() {
        return Err(CliError::Config(
            "--fallback-jump-host requires --jump-host".into(),
        ));
    }
    connection.fallback_jump_host_ids =
        resolve_fallback_jump_hosts(&connections, params.fallback_jump_hosts, connection.id)?;

    // Resolve --tunnel-via to a UUID (Web connections only): browse through the
    // referenced SSH connection's host via an auto-raised dynamic SOCKS proxy.
    if let Some(tunnel_ref) = params.tunnel_via {
        let tunnel_conn = find_connection(&connections, tunnel_ref)?;
        let tunnel_id = tunnel_conn.id;
        if let rustconn_core::models::ProtocolConfig::Web(ref mut cfg) = connection.protocol_config
        {
            cfg.tunnel_via = Some(tunnel_id);
        } else {
            return Err(CliError::Config(
                "--tunnel-via is only valid for Web connections".into(),
            ));
        }
    }

    if let Some(proxy) = params.socks_proxy {
        let rustconn_core::models::ProtocolConfig::Web(ref mut cfg) = connection.protocol_config
        else {
            return Err(CliError::Config(
                "--socks-proxy is only valid for Web connections".into(),
            ));
        };
        cfg.socks_proxy = Some(
            rustconn_core::protocol::normalize_socks_proxy(proxy)
                .map_err(|e| CliError::Config(format!("--socks-proxy: {e}")))?,
        );
    }

    if params.socks_proxy_user.is_some()
        || params.socks_proxy_password_var.is_some()
        || params.browser.is_some()
    {
        let rustconn_core::models::ProtocolConfig::Web(ref mut cfg) = connection.protocol_config
        else {
            return Err(CliError::Config(
                "--socks-proxy-user, --socks-proxy-password-var and --browser are only valid \
                 for Web connections"
                    .into(),
            ));
        };
        cfg.socks_proxy_username = params.socks_proxy_user.map(str::to_string);
        cfg.socks_proxy_password_variable = params.socks_proxy_password_var.map(str::to_string);
        if let Some(browser) = params.browser {
            cfg.browser = Some(browser.to_string());
        }
    }
    if params.socks_proxy_password_var.is_some() {
        check_socks_password_variable(&config_manager, &connection)?;
    }

    if params.winrm_ssl || params.winrm_accept_invalid_certs {
        let rustconn_core::models::ProtocolConfig::WinRm(ref mut cfg) = connection.protocol_config
        else {
            return Err(CliError::Config(
                "--winrm-ssl and --winrm-accept-invalid-certs are only valid for WinRM \
                 connections"
                    .into(),
            ));
        };
        cfg.use_ssl = params.winrm_ssl;
        cfg.accept_invalid_certs = params.winrm_accept_invalid_certs;
    }

    check_web_socks_settings(&connection)?;
    ConfigManager::validate_connection(&connection)
        .map_err(|e| CliError::Config(format!("Invalid connection: {e}")))?;

    if connections.iter().any(|c| c.name == connection.name) {
        return Err(CliError::Config(format!(
            "Connection '{}' already exists. Use a different name or 'update' to modify it.",
            connection.name
        )));
    }

    connections.push(connection.clone());

    loaded.save(&config_manager, &connections)?;

    // --password-stdin: read one line from stdin and store it in the secret
    // backend (the same vault path the GUI uses), then promote the connection's
    // password source to Vault. The password never touches the connections file
    // or argv. Done after the connection is saved so the backend keys and the
    // source promotion resolve against a persisted connection.
    if params.password_stdin {
        store_password_from_stdin(config_path, &connection, params.print_id)?;
    }

    let endpoint = match &connection.protocol_config {
        rustconn_core::models::ProtocolConfig::Kubernetes(cfg) => {
            if cfg.use_busybox {
                format!("temporary pod {}", cfg.busybox_image)
            } else {
                format!("pod {}", cfg.pod.as_deref().unwrap_or_default())
            }
        }
        _ => crate::util::display_endpoint(&connection),
    };
    let added = format!(
        "Added connection '{}' ({} {endpoint}) with ID {}{}",
        connection.name,
        connection.protocol,
        connection.id,
        group_feedback.as_deref().unwrap_or("")
    );
    inform(params.print_id, &added);
    if params.print_id {
        println!("{}", connection.id);
    }

    Ok(())
}

/// Prints an informational line of `add`: on stdout, or on stderr under
/// `--print-id`, where stdout carries nothing but the new connection's UUID.
fn inform(print_id: bool, message: &str) {
    if print_id {
        eprintln!("{message}");
    } else {
        println!("{message}");
    }
}

/// Refuses the SOCKS proxy settings of a Web connection that the GUI editor
/// would refuse: a proxy together with `--tunnel-via`, or a login without a
/// proxy or a password variable. `ConfigManager::validate_connection` does not
/// run the protocol's own checks, so without this they were saved and failed
/// only at connect.
pub(super) fn check_web_socks_settings(connection: &Connection) -> Result<(), CliError> {
    match &connection.protocol_config {
        rustconn_core::models::ProtocolConfig::Web(cfg) => {
            rustconn_core::protocol::validate_socks_settings(cfg)
                .map_err(|e| CliError::Config(format!("Invalid connection: {e}")))
        }
        _ => Ok(()),
    }
}

/// Refuses a Web connection's SOCKS password variable unless it names a secret
/// global variable: a plain one keeps the proxy password in the configuration
/// file as plain text.
pub(super) fn check_socks_password_variable(
    config_manager: &ConfigManager,
    connection: &Connection,
) -> Result<(), CliError> {
    let rustconn_core::models::ProtocolConfig::Web(cfg) = &connection.protocol_config else {
        return Ok(());
    };
    let Some(name) = cfg.socks_proxy_password_variable.as_deref() else {
        return Ok(());
    };
    let variables = config_manager
        .load_variables()
        .map_err(|e| CliError::Variable(format!("Failed to load variables: {e}")))?;
    rustconn_core::protocol::socks_password_variable(&variables, name)
        .map(|_| ())
        .map_err(|e| {
            CliError::Config(format!(
                "--socks-proxy-password-var: {e}; it must name a secret global variable \
                 ('var list' shows them)"
            ))
        })
}

/// Reads a password from stdin (one line) and stores it in the configured
/// secret backend for `connection`, then promotes the connection's password
/// source to `Vault`.
///
/// The password is wrapped in `Zeroizing`/`SecretString` on the way through and
/// is never printed, logged, or placed in argv — it reaches the backend via the
/// shared store path used by `secret set` and the GUI.
///
/// Only compiled with the `secret-management` feature; without it the CLI has no
/// keyring backends to store into.
#[cfg(feature = "secret-management")]
fn store_password_from_stdin(
    config_path: Option<&Path>,
    connection: &Connection,
    print_id: bool,
) -> Result<(), CliError> {
    use std::io::BufRead;

    use zeroize::Zeroizing;

    let config_manager = create_config_manager(config_path)?;
    let groups = config_manager
        .load_groups()
        .map_err(|e| CliError::Config(format!("Failed to load groups: {e}")))?;
    let settings = config_manager
        .load_settings()
        .map_err(|e| CliError::Config(format!("Failed to load settings: {e}")))?;

    let settings =
        crate::commands::secret::settings_for_connection(&settings, connection, &groups)?;
    let backend_type = crate::commands::secret::resolve_backend_type(None, &settings)?;
    let (keys, keepass) =
        crate::commands::secret::vault_keys_and_keepass_key(connection, &groups, backend_type);

    let line = {
        let stdin = std::io::stdin();
        let first = stdin
            .lock()
            .lines()
            .next()
            .ok_or_else(|| CliError::Secret("No password on stdin for --password-stdin".into()))?
            .map_err(|e| CliError::Secret(format!("Failed to read stdin: {e}")))?;
        Zeroizing::new(first)
    };
    let password_value = secrecy::SecretString::from(line.as_str());

    let username_value = connection.username.clone().unwrap_or_default();

    let stored = crate::commands::secret::store_connection_credentials_in_backend(
        &settings,
        backend_type,
        &keys,
        &keepass,
        connection,
        &username_value,
        password_value,
    )?;
    inform(print_id, &stored);

    if crate::commands::secret::promote_password_source_to_vault(&config_manager, connection.id)? {
        inform(
            print_id,
            "Set password source to Vault for this connection.",
        );
    }

    Ok(())
}

/// Stub for builds without the `secret-management` feature: there is no keyring
/// backend to store into, so `--password-stdin` cannot do its job. Fail clearly
/// rather than silently dropping the password.
#[cfg(not(feature = "secret-management"))]
fn store_password_from_stdin(
    _config_path: Option<&Path>,
    _connection: &Connection,
    _print_id: bool,
) -> Result<(), CliError> {
    Err(CliError::Secret(
        "--password-stdin requires a build with the 'secret-management' feature".into(),
    ))
}

/// Parse auth method string into `SshAuthMethod`
pub(super) fn parse_auth_method(s: &str) -> Result<SshAuthMethod, CliError> {
    match s.to_lowercase().as_str() {
        "password" => Ok(SshAuthMethod::Password),
        "publickey" | "public-key" => Ok(SshAuthMethod::PublicKey),
        "keyboard-interactive" | "keyboard_interactive" => Ok(SshAuthMethod::KeyboardInteractive),
        "agent" => Ok(SshAuthMethod::Agent),
        "security-key" | "security_key" | "securitykey" | "fido2" => Ok(SshAuthMethod::SecurityKey),
        _ => Err(CliError::Config(format!(
            "Unknown auth method '{s}'. Valid: password, publickey, \
             keyboard-interactive, agent, security-key"
        ))),
    }
}

/// Parse protocol string and return protocol type with default port
pub(super) fn parse_protocol(protocol: &str) -> Result<(ProtocolType, u16), CliError> {
    let proto = parse_protocol_type(protocol)?;
    let port = default_port_for_protocol(proto);
    Ok((proto, port))
}

/// Create a connection with the specified parameters
fn create_connection(
    name: &str,
    host: &str,
    port: u16,
    protocol_type: ProtocolType,
    key: Option<&Path>,
    auth_method: Option<SshAuthMethod>,
) -> Result<Connection, CliError> {
    // Only SSH and SFTP carry an SSH key / auth method. Passing --key or
    // --auth-method to any other protocol used to be silently dropped with a
    // warning, which meant a typo (e.g. -P vnc -k id_rsa) produced a connection
    // that quietly ignored the flag. Reject it instead so the mistake surfaces.
    if !matches!(protocol_type, ProtocolType::Ssh | ProtocolType::Sftp) {
        if key.is_some() {
            return Err(CliError::Config(format!(
                "--key is only valid for SSH and SFTP connections, not {protocol_type:?}"
            )));
        }
        if auth_method.is_some() {
            return Err(CliError::Config(format!(
                "--auth-method is only valid for SSH and SFTP connections, not {protocol_type:?}"
            )));
        }
    }

    let conn = match protocol_type {
        ProtocolType::Ssh => {
            let mut conn = Connection::new_ssh(name.to_string(), host.to_string(), port);
            if let rustconn_core::models::ProtocolConfig::Ssh(ref mut ssh_config) =
                conn.protocol_config
            {
                if let Some(key_path) = key {
                    ssh_config.key_path = Some(key_path.to_path_buf());
                }
                if let Some(method) = auth_method {
                    ssh_config.auth_method = method;
                } else if key.is_some() {
                    ssh_config.auth_method = SshAuthMethod::PublicKey;
                }
            }
            conn
        }
        ProtocolType::Rdp => Connection::new_rdp(name.to_string(), host.to_string(), port),
        ProtocolType::Vnc => Connection::new_vnc(name.to_string(), host.to_string(), port),
        ProtocolType::Spice => Connection::new_spice(name.to_string(), host.to_string(), port),
        ProtocolType::ZeroTrust => {
            // ZeroTrust connections are handled by create_zerotrust_connection()
            // before this function is called
            return Err(CliError::Config(
                "Zero Trust connections require --provider. Use --protocol zt --provider hoop_dev"
                    .into(),
            ));
        }
        ProtocolType::Telnet => Connection::new_telnet(name.to_string(), host.to_string(), port),
        ProtocolType::WinRm => Connection::new(
            name.to_string(),
            host.to_string(),
            port,
            rustconn_core::models::ProtocolConfig::WinRm(
                rustconn_core::models::WinRmConfig::default(),
            ),
        ),
        ProtocolType::Serial => Connection::new_serial(name.to_string(), host.to_string()),
        ProtocolType::Sftp => {
            let mut conn = Connection::new_sftp(name.to_string(), host.to_string(), port);
            if let rustconn_core::models::ProtocolConfig::Sftp(ref mut ssh_config) =
                conn.protocol_config
            {
                if let Some(key_path) = key {
                    ssh_config.key_path = Some(key_path.to_path_buf());
                }
                if let Some(method) = auth_method {
                    ssh_config.auth_method = method;
                } else if key.is_some() {
                    ssh_config.auth_method = SshAuthMethod::PublicKey;
                }
            }
            conn
        }
        ProtocolType::Kubernetes => Connection::new_kubernetes(name.to_string()),
        ProtocolType::Mosh => Connection::new_mosh(name.to_string(), host.to_string(), port),
        ProtocolType::Web => Connection::new(
            name.to_string(),
            host.to_string(),
            port,
            rustconn_core::models::ProtocolConfig::Web(rustconn_core::models::WebConfig::default()),
        ),
    };
    Ok(conn)
}

/// Helper to build a `Connection` from a `ZeroTrustConfig`.
fn zt_connection(name: &str, params: &AddParams<'_>, zt_config: ZeroTrustConfig) -> Connection {
    Connection::new(
        name.to_string(),
        params.host.to_string(),
        // The provider CLI never reads a port, so none is made up (0, as
        // `ProtocolType::ZeroTrust.default_port()`).
        params.port.unwrap_or(0),
        ProtocolConfig::ZeroTrust(zt_config),
    )
}

/// Shorthand for building a [`ZeroTrustConfig`].
fn zt_cfg(
    provider: ZeroTrustProvider,
    provider_config: ZeroTrustProviderConfig,
) -> ZeroTrustConfig {
    ZeroTrustConfig {
        provider,
        provider_config,
        custom_args: Vec::new(),
    }
}

/// Require a CLI option or return a descriptive error.
fn require<'a>(value: Option<&'a str>, flag: &str, provider: &str) -> Result<&'a str, CliError> {
    value.ok_or_else(|| CliError::Config(format!("{flag} is required for --provider {provider}")))
}

/// Validates the `aws_ssm` target (taken from `--host`) is an EC2 instance ID.
///
/// AWS SSM Session Manager addresses an instance by its ID (`i-` followed by
/// hex), not a hostname or DNS name — a plain hostname fails only at connect
/// time, deep inside the AWS CLI, long after the connection was saved. Reject
/// it here, at `add`, so the mistake surfaces before anything is written.
///
/// Accepts the historical 8-hex-digit form (`i-0123abcd`) and the 17-hex-digit
/// form (`i-0123456789abcdef0`) alike, by matching `^i-[0-9a-f]+$` rather than a
/// fixed length — AWS has lengthened the ID once already and may again.
fn validate_aws_ssm_target(target: &str) -> Result<(), CliError> {
    let rest = target.strip_prefix("i-").filter(|rest| !rest.is_empty());
    let valid = rest.is_some_and(|rest| {
        rest.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    });
    if valid {
        Ok(())
    } else {
        Err(CliError::ZeroTrust(format!(
            "--host must be an EC2 instance ID for --provider aws_ssm \
             (expected 'i-' followed by hex, e.g. i-0123456789abcdef0), got '{target}'"
        )))
    }
}

/// Create a Zero Trust connection from CLI parameters
#[expect(
    clippy::too_many_lines,
    reason = "Zero Trust create dispatches across every supported provider; \
              per-provider helpers would duplicate the require/parse boilerplate"
)]
fn create_zerotrust_connection(name: &str, params: &AddParams<'_>) -> Result<Connection, CliError> {
    let provider_str = params.provider.ok_or_else(|| {
        CliError::Config(
            "Zero Trust connections require --provider. Use --provider hoop_dev".into(),
        )
    })?;

    match provider_str {
        "hoop_dev" => {
            let connection_name = require(
                params.hoop_connection_name,
                "--hoop-connection-name",
                "hoop_dev",
            )?;
            let cfg = zt_cfg(
                ZeroTrustProvider::HoopDev,
                ZeroTrustProviderConfig::HoopDev(HoopDevConfig {
                    connection_name: connection_name.to_string(),
                    gateway_url: params.hoop_gateway_url.map(String::from),
                    grpc_url: params.hoop_grpc_url.map(String::from),
                }),
            );
            Ok(zt_connection(name, params, cfg))
        }
        "aws_ssm" => {
            validate_aws_ssm_target(params.host)?;
            let cfg = zt_cfg(
                ZeroTrustProvider::AwsSsm,
                ZeroTrustProviderConfig::AwsSsm(AwsSsmConfig {
                    target: params.host.to_string(),
                    profile: params.aws_profile.unwrap_or("default").to_string(),
                    region: params.aws_region.map(String::from),
                }),
            );
            Ok(zt_connection(name, params, cfg))
        }
        "gcp_iap" => {
            let zone = require(params.gcp_zone, "--gcp-zone", "gcp_iap")?;
            let cfg = zt_cfg(
                ZeroTrustProvider::GcpIap,
                ZeroTrustProviderConfig::GcpIap(GcpIapConfig {
                    instance: params.host.to_string(),
                    zone: zone.to_string(),
                    project: params.gcp_project.map(String::from),
                }),
            );
            Ok(zt_connection(name, params, cfg))
        }
        "azure_bastion" => {
            let rg = require(params.resource_group, "--resource-group", "azure_bastion")?;
            let bn = require(params.bastion_name, "--bastion-name", "azure_bastion")?;
            let cfg = zt_cfg(
                ZeroTrustProvider::AzureBastion,
                ZeroTrustProviderConfig::AzureBastion(AzureBastionConfig {
                    target_resource_id: params.host.to_string(),
                    resource_group: rg.to_string(),
                    bastion_name: bn.to_string(),
                }),
            );
            Ok(zt_connection(name, params, cfg))
        }
        "azure_ssh" => {
            let vm = require(params.vm_name, "--vm-name", "azure_ssh")?;
            let rg = require(params.resource_group, "--resource-group", "azure_ssh")?;
            let cfg = zt_cfg(
                ZeroTrustProvider::AzureSsh,
                ZeroTrustProviderConfig::AzureSsh(AzureSshConfig {
                    vm_name: vm.to_string(),
                    resource_group: rg.to_string(),
                }),
            );
            Ok(zt_connection(name, params, cfg))
        }
        "oci_bastion" => {
            let bid = require(params.bastion_id, "--bastion-id", "oci_bastion")?;
            let trid = require(
                params.target_resource_id,
                "--target-resource-id",
                "oci_bastion",
            )?;
            let tip = require(
                params.target_private_ip,
                "--target-private-ip",
                "oci_bastion",
            )?;
            let cfg = zt_cfg(
                ZeroTrustProvider::OciBastion,
                ZeroTrustProviderConfig::OciBastion(OciBastionConfig {
                    bastion_id: bid.to_string(),
                    target_resource_id: trid.to_string(),
                    target_private_ip: tip.to_string(),
                    ..OciBastionConfig::default()
                }),
            );
            Ok(zt_connection(name, params, cfg))
        }
        "cloudflare_access" => {
            let cfg = zt_cfg(
                ZeroTrustProvider::CloudflareAccess,
                ZeroTrustProviderConfig::CloudflareAccess(CloudflareAccessConfig {
                    hostname: params.host.to_string(),
                    username: params.user.map(String::from),
                }),
            );
            Ok(zt_connection(name, params, cfg))
        }
        "teleport" => {
            let cfg = zt_cfg(
                ZeroTrustProvider::Teleport,
                ZeroTrustProviderConfig::Teleport(TeleportConfig {
                    host: params.host.to_string(),
                    username: params.user.map(String::from),
                    cluster: params.teleport_cluster.map(String::from),
                }),
            );
            Ok(zt_connection(name, params, cfg))
        }
        "tailscale_ssh" => {
            let cfg = zt_cfg(
                ZeroTrustProvider::TailscaleSsh,
                ZeroTrustProviderConfig::TailscaleSsh(TailscaleSshConfig {
                    host: params.host.to_string(),
                    username: params.user.map(String::from),
                }),
            );
            Ok(zt_connection(name, params, cfg))
        }
        "boundary" => {
            let target = require(params.boundary_target, "--boundary-target", "boundary")?;
            let cfg = zt_cfg(
                ZeroTrustProvider::Boundary,
                ZeroTrustProviderConfig::Boundary(BoundaryConfig {
                    target: target.to_string(),
                    addr: params.boundary_addr.map(String::from),
                }),
            );
            Ok(zt_connection(name, params, cfg))
        }
        "generic" => {
            let cmd = require(params.custom_command, "--custom-command", "generic")?;
            let cfg = zt_cfg(
                ZeroTrustProvider::Generic,
                ZeroTrustProviderConfig::Generic(GenericZeroTrustConfig {
                    command_template: cmd.to_string(),
                    keep_shell_open: params.keep_shell.unwrap_or(false),
                }),
            );
            Ok(zt_connection(name, params, cfg))
        }
        other => Err(CliError::Config(format!(
            "Unknown provider '{other}'. Valid: aws_ssm, gcp_iap, azure_bastion, azure_ssh, \
             oci_bastion, cloudflare_access, teleport, tailscale_ssh, boundary, hoop_dev, generic"
        ))),
    }
}

/// Resolves `--fallback-jump-host` values to connection ids, in the given order.
pub(super) fn resolve_fallback_jump_hosts(
    connections: &[Connection],
    references: &[String],
    own_id: uuid::Uuid,
) -> Result<Vec<uuid::Uuid>, CliError> {
    references
        .iter()
        .map(|reference| {
            let id = find_connection(connections, reference)?.id;
            if id == own_id {
                return Err(CliError::Config(
                    "A connection cannot use itself as a jump host".into(),
                ));
            }
            Ok(id)
        })
        .collect()
}

/// Set `jump_host_id` on a connection's protocol config.
///
/// Supported protocols: SSH, SFTP, RDP, VNC, SPICE.
/// Returns an error for protocols that don't support jump hosts.
pub(super) fn apply_jump_host_id(
    connection: &mut Connection,
    jump_id: uuid::Uuid,
) -> Result<(), CliError> {
    match connection.protocol_config {
        ProtocolConfig::Ssh(ref mut cfg) => {
            cfg.jump_host_id = Some(jump_id);
        }
        ProtocolConfig::Sftp(ref mut cfg) => {
            cfg.jump_host_id = Some(jump_id);
        }
        ProtocolConfig::Rdp(ref mut cfg) => {
            cfg.jump_host_id = Some(jump_id);
        }
        rustconn_core::models::ProtocolConfig::Vnc(ref mut cfg) => {
            cfg.jump_host_id = Some(jump_id);
        }
        rustconn_core::models::ProtocolConfig::Spice(ref mut cfg) => {
            cfg.jump_host_id = Some(jump_id);
        }
        rustconn_core::models::ProtocolConfig::WinRm(ref mut cfg) => {
            cfg.jump_host_id = Some(jump_id);
        }
        _ => {
            return Err(CliError::Config(format!(
                "--jump-host is not supported for {} connections",
                connection.protocol
            )));
        }
    }
    Ok(())
}

/// Apply SSH wave-2 fields (x11/agent forwarding, compression, startup/proxy command,
/// custom options, port forwards) to an `SshConfig`.
///
/// Used for both SSH and SFTP protocol configs (they share the same struct).
#[expect(
    clippy::too_many_arguments,
    reason = "wave-2 SSH/SFTP fields are flat in the Clap-derived AddParams; \
              regrouping into a struct would only restate the field list"
)]
pub(super) fn apply_ssh_wave2_fields(
    cfg: &mut rustconn_core::models::SshConfig,
    x11_forwarding: Option<bool>,
    agent_forwarding: Option<bool>,
    compression: Option<bool>,
    startup_command: Option<&str>,
    proxy_command: Option<&str>,
    ssh_option: &[(String, String)],
    local_forward: &[String],
    remote_forward: &[String],
    dynamic_forward: &[String],
) -> Result<(), CliError> {
    if let Some(value) = x11_forwarding {
        cfg.x11_forwarding = value;
    }
    if let Some(value) = agent_forwarding {
        cfg.agent_forwarding = value;
    }
    if let Some(value) = compression {
        cfg.compression = value;
    }
    if let Some(cmd) = startup_command {
        cfg.startup_command = Some(cmd.to_string());
    }
    if let Some(proxy) = proxy_command {
        cfg.proxy_command = Some(proxy.to_string());
    }
    for (key, value) in ssh_option {
        cfg.custom_options.insert(key.clone(), value.clone());
    }
    for spec in local_forward {
        cfg.port_forwards.push(parse_port_forward(
            spec,
            PortForwardDirection::Local,
            "--local-forward",
        )?);
    }
    for spec in remote_forward {
        cfg.port_forwards.push(parse_port_forward(
            spec,
            PortForwardDirection::Remote,
            "--remote-forward",
        )?);
    }
    for spec in dynamic_forward {
        cfg.port_forwards.push(parse_dynamic_forward(spec)?);
    }
    Ok(())
}

/// Parse a local or remote port forward spec: `LOCAL_PORT:HOST:REMOTE_PORT`.
pub(super) fn parse_port_forward(
    spec: &str,
    direction: PortForwardDirection,
    flag: &str,
) -> Result<PortForward, CliError> {
    let parts: Vec<&str> = spec.splitn(3, ':').collect();
    if parts.len() != 3 {
        return Err(CliError::Config(format!(
            "Invalid {flag} format '{spec}'. Expected: PORT:HOST:PORT (e.g. 8080:localhost:80)"
        )));
    }
    let local_port: u16 = parts[0].parse().map_err(|_| {
        CliError::Config(format!(
            "Invalid port number '{}' in {flag} '{spec}'",
            parts[0]
        ))
    })?;
    let remote_host = parts[1].to_string();
    let remote_port: u16 = parts[2].parse().map_err(|_| {
        CliError::Config(format!(
            "Invalid port number '{}' in {flag} '{spec}'",
            parts[2]
        ))
    })?;
    Ok(PortForward {
        direction,
        local_port,
        remote_host,
        remote_port,
    })
}

/// Parse a dynamic (SOCKS) port forward spec: just a port number.
pub(super) fn parse_dynamic_forward(spec: &str) -> Result<PortForward, CliError> {
    let port: u16 = spec.parse().map_err(|_| {
        CliError::Config(format!(
            "Invalid --dynamic-forward port '{spec}'. Expected a port number (e.g. 1080)"
        ))
    })?;
    Ok(PortForward {
        direction: PortForwardDirection::Dynamic,
        local_port: port,
        remote_host: String::new(),
        remote_port: 0,
    })
}

/// Apply RDP-specific fields (gateway, RemoteApp, resolution, etc.) to an `RdpConfig`.
pub(super) fn apply_rdp_fields(
    cfg: &mut rustconn_core::models::RdpConfig,
    params: &AddParams<'_>,
) -> Result<(), CliError> {
    // Gateway
    if let Some(gw_host) = params.gateway {
        let port = params.gateway_port.unwrap_or(443);
        cfg.gateway = Some(RdpGateway {
            hostname: gw_host.to_string(),
            port,
            username: params
                .gateway_username
                .map(std::string::ToString::to_string),
        });
    } else if params.gateway_port.is_some() || params.gateway_username.is_some() {
        tracing::warn!("--gateway-port/--gateway-username require --gateway to be set");
    }

    // RemoteApp
    if let Some(prog) = params.remote_app_program {
        cfg.remote_app_program = Some(prog.to_string());
    }
    if let Some(args) = params.remote_app_args {
        cfg.remote_app_args = Some(args.to_string());
    }
    if let Some(name) = params.remote_app_name {
        cfg.remote_app_name = Some(name.to_string());
    }

    // Resolution
    if let Some(res_str) = params.resolution {
        cfg.resolution = Some(parse_resolution(res_str)?);
    }

    // Color depth
    if let Some(depth) = params.color_depth {
        if !matches!(depth, 8 | 15 | 16 | 24 | 32) {
            return Err(CliError::Config(format!(
                "Invalid --color-depth '{depth}'. Valid: 8, 15, 16, 24, 32"
            )));
        }
        cfg.color_depth = Some(depth);
    }

    // NLA
    if params.disable_nla {
        cfg.disable_nla = true;
    }

    // Kerberos for NLA (issue #351). The KDC address is validated through the
    // same `normalize_kdc_url` the GUI editor uses, so the CLI and GUI accept
    // exactly the same forms; a malformed address is a hard error here (the CLI
    // has no live feedback) rather than a value the connect path would drop.
    if params.kerberos {
        cfg.kerberos_enabled = true;
    }
    if let Some(address) = params.kdc_address {
        cfg.kdc_proxy_url = rustconn_core::rdp_client::normalize_kdc_url(address)
            .map_err(|e| CliError::Config(format!("invalid KDC address: {e}")))?;
    }

    // Dynamic resolution / smart sizing (issue #341). Dynamic resolution
    // defaults on, so only the disable flag is exposed on add.
    if params.rdp_no_dynamic_resolution {
        cfg.dynamic_resolution = false;
    }
    if params.rdp_smart_sizing {
        cfg.smart_sizing = true;
    }
    if params.rdp_view_only {
        cfg.view_only = true;
    }
    if let Some(client) = params.rdp_freerdp_client {
        cfg.freerdp_client_override = Some(client.to_string());
    }

    // Keyboard layout
    if let Some(klid) = params.keyboard_layout {
        cfg.keyboard_layout = Some(klid);
    }

    // Audio. --audio-mode is the full three-state control; --audio-redirect is
    // kept as the shorthand for "local" and loses to an explicit mode.
    if params.audio_redirect {
        cfg.set_audio_mode(rustconn_core::models::RdpAudioMode::Local);
    }
    if let Some(mode) = params.audio_mode {
        // Already validated by clap's value_parser, so an unknown token here
        // would be a bug rather than bad input.
        if let Some(parsed) = rustconn_core::models::RdpAudioMode::from_cli_str(mode) {
            cfg.set_audio_mode(parsed);
        }
    }

    // Printer
    if params.printer {
        cfg.printer_enabled = true;
    }

    // Shared folders
    for spec in params.shared_folder {
        cfg.shared_folders.push(parse_shared_folder(spec)?);
    }

    Ok(())
}

/// Parse a resolution string like "1920x1080" into a `Resolution`.
pub(super) fn parse_resolution(spec: &str) -> Result<Resolution, CliError> {
    let parts: Vec<&str> = spec.split('x').collect();
    if parts.len() != 2 {
        return Err(CliError::Config(format!(
            "Invalid --resolution format '{spec}'. Expected: WIDTHxHEIGHT (e.g. 1920x1080)"
        )));
    }
    let width: u32 = parts[0].parse().map_err(|_| {
        CliError::Config(format!(
            "Invalid width '{}' in --resolution '{spec}'",
            parts[0]
        ))
    })?;
    let height: u32 = parts[1].parse().map_err(|_| {
        CliError::Config(format!(
            "Invalid height '{}' in --resolution '{spec}'",
            parts[1]
        ))
    })?;
    Ok(Resolution { width, height })
}

/// Parse a shared folder spec: "NAME:PATH" (e.g. "docs:/home/user/Documents").
pub(super) fn parse_shared_folder(spec: &str) -> Result<SharedFolder, CliError> {
    let Some((name, path)) = spec.split_once(':') else {
        return Err(CliError::Config(format!(
            "Invalid --shared-folder format '{spec}'. Expected: NAME:PATH (e.g. docs:/home/user/Documents)"
        )));
    };
    if name.is_empty() || path.is_empty() {
        return Err(CliError::Config(format!(
            "Invalid --shared-folder format '{spec}'. Both NAME and PATH must be non-empty"
        )));
    }
    Ok(SharedFolder {
        share_name: name.to_string(),
        local_path: std::path::PathBuf::from(path),
    })
}

/// Apply VNC-specific fields to a `VncConfig`.
pub(super) fn apply_vnc_fields(
    cfg: &mut rustconn_core::models::VncConfig,
    params: &AddParams<'_>,
) -> Result<(), CliError> {
    if let Some(mode) = params.vnc_client_mode {
        cfg.client_mode = match mode {
            "external" => rustconn_core::models::VncClientMode::External,
            _ => rustconn_core::models::VncClientMode::Embedded,
        };
    }
    if let Some(perf) = params.vnc_performance {
        cfg.performance_mode = match perf {
            "quality" => rustconn_core::models::VncPerformanceMode::Quality,
            "speed" => rustconn_core::models::VncPerformanceMode::Speed,
            _ => rustconn_core::models::VncPerformanceMode::Balanced,
        };
    }
    if let Some(enc) = params.vnc_encoding {
        cfg.encoding = Some(enc.to_string());
    }
    if let Some(comp) = params.vnc_compression {
        cfg.compression = Some(comp);
    }
    if let Some(qual) = params.vnc_quality {
        cfg.quality = Some(qual);
    }
    if params.vnc_view_only {
        cfg.view_only = true;
    }
    if params.vnc_no_scaling {
        cfg.scaling = false;
    }
    if params.vnc_no_clipboard {
        cfg.clipboard_enabled = false;
    }
    // Inverted: the flag offers the toolbar, the field hides it.
    if let Some(toolbar) = params.vnc_toolbar {
        cfg.hide_floating_toolbar = !toolbar;
    }
    for arg in params.vnc_custom_arg {
        cfg.custom_args.push(arg.clone());
    }
    if let Some(viewer) = params.vnc_viewer {
        cfg.vnc_viewer_override = Some(viewer.to_string());
    }
    Ok(())
}

/// Apply SPICE-specific fields to a `SpiceConfig`.
pub(super) fn apply_spice_fields(
    cfg: &mut rustconn_core::models::SpiceConfig,
    params: &AddParams<'_>,
) -> Result<(), CliError> {
    if params.spice_tls {
        cfg.tls_enabled = true;
    }
    if let Some(ca) = params.spice_ca_cert {
        cfg.ca_cert_path = Some(std::path::PathBuf::from(ca));
    }
    if params.spice_skip_cert_verify {
        cfg.skip_cert_verify = true;
    }
    if params.spice_usb_redirection {
        cfg.usb_redirection = true;
    }
    if params.spice_no_clipboard {
        cfg.clipboard_enabled = false;
    }
    if let Some(mode) = params.spice_image_compression {
        cfg.image_compression = Some(parse_spice_image_compression(mode)?);
    }
    if let Some(proxy) = params.spice_proxy {
        cfg.proxy = Some(proxy.to_string());
    }
    for spec in params.spice_shared_folder {
        cfg.shared_folders.push(parse_shared_folder(spec)?);
    }
    Ok(())
}

/// Parse a SPICE image compression mode string.
pub(super) fn parse_spice_image_compression(
    mode: &str,
) -> Result<rustconn_core::models::SpiceImageCompression, CliError> {
    use rustconn_core::models::SpiceImageCompression;
    match mode {
        "auto" => Ok(SpiceImageCompression::Auto),
        "off" => Ok(SpiceImageCompression::Off),
        "glz" => Ok(SpiceImageCompression::Glz),
        "lz" => Ok(SpiceImageCompression::Lz),
        "quic" => Ok(SpiceImageCompression::Quic),
        _ => Err(CliError::Config(format!(
            "Invalid --spice-image-compression '{mode}'. Valid: auto, off, glz, lz, quic"
        ))),
    }
}

/// Apply MOSH-specific fields to a `MoshConfig`.
pub(super) fn apply_mosh_fields(
    cfg: &mut rustconn_core::models::MoshConfig,
    params: &AddParams<'_>,
) -> Result<(), CliError> {
    if let Some(port) = params.mosh_ssh_port {
        cfg.ssh_port = Some(port);
    }
    if let Some(range) = params.mosh_port_range {
        // Validate format: START:END
        let parts: Vec<&str> = range.split(':').collect();
        if parts.len() != 2 {
            return Err(CliError::Config(format!(
                "Invalid --mosh-port-range '{range}'. Expected: START:END (e.g. 60000:60010)"
            )));
        }
        let _start: u16 = parts[0].parse().map_err(|_| {
            CliError::Config(format!(
                "Invalid start port '{}' in --mosh-port-range '{range}'",
                parts[0]
            ))
        })?;
        let _end: u16 = parts[1].parse().map_err(|_| {
            CliError::Config(format!(
                "Invalid end port '{}' in --mosh-port-range '{range}'",
                parts[1]
            ))
        })?;
        cfg.port_range = Some(range.to_string());
    }
    if let Some(bin) = params.mosh_server_binary {
        cfg.server_binary = Some(bin.to_string());
    }
    if let Some(mode) = params.mosh_predict {
        cfg.predict_mode = match mode {
            "always" => rustconn_core::models::MoshPredictMode::Always,
            "never" => rustconn_core::models::MoshPredictMode::Never,
            _ => rustconn_core::models::MoshPredictMode::Adaptive,
        };
    }
    for arg in params.mosh_custom_arg {
        cfg.custom_args.push(arg.clone());
    }
    Ok(())
}

/// Applies `--rdp-display-mode` and `--rdp-resolution` to an RDP connection.
///
/// Shared by `add` and `update` because the two answer the same question. A
/// resolution on its own implies the custom mode: asking for a specific size and
/// then not using it is never what was meant. An explicit mode still wins, so
/// `--rdp-resolution 2560x1440 --rdp-display-mode fullscreen` stores the size
/// without applying it.
///
/// # Errors
/// Returns [`CliError::Config`] if the resolution is not `WIDTHxHEIGHT` with two
/// positive integers, or if either flag is given for a non-RDP connection —
/// silently ignoring them would report success for a setting that was discarded.
pub(super) fn apply_rdp_display_options(
    connection: &mut rustconn_core::models::Connection,
    display_mode: Option<&str>,
    resolution: Option<&str>,
) -> Result<(), CliError> {
    if display_mode.is_none() && resolution.is_none() {
        return Ok(());
    }

    let rustconn_core::models::ProtocolConfig::Rdp(ref mut cfg) = connection.protocol_config else {
        return Err(CliError::Config(
            "--rdp-display-mode and --rdp-resolution apply only to RDP connections".to_string(),
        ));
    };

    if let Some(text) = resolution {
        let parsed = rustconn_core::models::Resolution::parse(text).ok_or_else(|| {
            CliError::Config(format!(
                "--rdp-resolution expects WIDTHxHEIGHT with positive values, got {text:?}"
            ))
        })?;
        cfg.resolution = Some(parsed);
        cfg.external_display_mode = rustconn_core::models::RdpDisplayMode::Custom;
    }

    if let Some(name) = display_mode {
        // Clap's `value_parser` restricts this to the four names, so a failure
        // here means the two lists have drifted apart, not bad user input.
        cfg.external_display_mode = rustconn_core::models::RdpDisplayMode::from_cli_name(name)
            .ok_or_else(|| {
                CliError::Config(format!("unknown --rdp-display-mode value {name:?}"))
            })?;
    }

    if cfg.external_display_mode == rustconn_core::models::RdpDisplayMode::Custom
        && cfg.resolution.is_none()
    {
        return Err(CliError::Config(
            "--rdp-display-mode custom needs --rdp-resolution WIDTHxHEIGHT".to_string(),
        ));
    }

    Ok(())
}

/// Applies `--vnc-desktop-size` and `--vnc-resolution` to a VNC connection.
///
/// Shared by `add` and `update`, like [`apply_rdp_display_options`]. A
/// resolution on its own implies the fixed mode; an explicit mode still wins.
///
/// # Errors
/// Returns [`CliError::Config`] if the resolution is not `WIDTHxHEIGHT` with two
/// positive integers, if `fixed` has no resolution, or if either flag is given
/// for a non-VNC connection.
pub(super) fn apply_vnc_size_options(
    connection: &mut rustconn_core::models::Connection,
    desktop_size: Option<&str>,
    resolution: Option<&str>,
) -> Result<(), CliError> {
    if desktop_size.is_none() && resolution.is_none() {
        return Ok(());
    }

    let rustconn_core::models::ProtocolConfig::Vnc(ref mut cfg) = connection.protocol_config else {
        return Err(CliError::Config(
            "--vnc-desktop-size and --vnc-resolution apply only to VNC connections".to_string(),
        ));
    };

    if let Some(text) = resolution {
        let parsed = rustconn_core::models::Resolution::parse(text).ok_or_else(|| {
            CliError::Config(format!(
                "--vnc-resolution expects WIDTHxHEIGHT with positive values, got {text:?}"
            ))
        })?;
        cfg.resolution = Some(parsed);
        cfg.desktop_size = rustconn_core::models::VncDesktopSize::Fixed;
    }

    if let Some(name) = desktop_size {
        cfg.desktop_size =
            rustconn_core::models::VncDesktopSize::from_cli_name(name).ok_or_else(|| {
                CliError::Config(format!("unknown --vnc-desktop-size value {name:?}"))
            })?;
    }

    if cfg.desktop_size.uses_stored_resolution() && cfg.resolution.is_none() {
        return Err(CliError::Config(
            "--vnc-desktop-size fixed needs --vnc-resolution WIDTHxHEIGHT".to_string(),
        ));
    }
    // A stored size that nothing reads is the "1920x1080 in every profile" trap.
    if !cfg.desktop_size.uses_stored_resolution() {
        cfg.resolution = None;
    }

    Ok(())
}

/// Apply Serial wave-2 fields (data-bits, stop-bits, parity, flow-control, custom-arg).
/// The terminal keyboard and jump host options `add` and `update` share.
///
/// Each is `None` when its flag was not given, so `update` leaves the stored
/// value alone.
#[derive(Debug, Clone, Copy, Default)]
pub struct TerminalOptions<'a> {
    /// `--backspace-sends`: `automatic`, `backspace` or `delete`
    pub backspace_sends: Option<&'a str>,
    /// `--delete-sends`: `automatic`, `backspace` or `delete`
    pub delete_sends: Option<&'a str>,
    /// `--offer-as-jump-host`
    pub offer_as_jump_host: Option<bool>,
    /// `--environment`: a name or alias, `inherit` clears the label
    pub environment: Option<&'a str>,
}

/// Applies [`TerminalOptions`] to `connection`.
///
/// The erase keys exist on the terminal protocols the GUI shows a Keyboard group
/// for: SSH, Telnet, MOSH and Serial (issue #464). Only an SSH connection can be
/// a jump host (issue #465). A flag for a protocol without the setting is
/// reported and ignored, as the other protocol-specific flags are.
pub(super) fn apply_terminal_options(
    connection: &mut rustconn_core::models::Connection,
    options: TerminalOptions<'_>,
) {
    use rustconn_core::models::{BackspaceSends, DeleteSends, Environment};

    if let Some(text) = options.environment {
        connection.environment = Environment::from_alias(text);
    }
    if options.backspace_sends.is_some() || options.delete_sends.is_some() {
        let fields = match &mut connection.protocol_config {
            ProtocolConfig::Ssh(cfg) => Some((&mut cfg.backspace_sends, &mut cfg.delete_sends)),
            ProtocolConfig::Telnet(cfg) => Some((&mut cfg.backspace_sends, &mut cfg.delete_sends)),
            ProtocolConfig::Mosh(cfg) => Some((&mut cfg.backspace_sends, &mut cfg.delete_sends)),
            ProtocolConfig::Serial(cfg) => Some((&mut cfg.backspace_sends, &mut cfg.delete_sends)),
            _ => None,
        };
        if let Some((backspace, delete)) = fields {
            if let Some(mode) = options.backspace_sends {
                *backspace = match mode {
                    "backspace" => BackspaceSends::Backspace,
                    "delete" => BackspaceSends::Delete,
                    _ => BackspaceSends::Automatic,
                };
            }
            if let Some(mode) = options.delete_sends {
                *delete = match mode {
                    "backspace" => DeleteSends::Backspace,
                    "delete" => DeleteSends::Delete,
                    _ => DeleteSends::Automatic,
                };
            }
        } else {
            tracing::warn!(
                "--backspace-sends and --delete-sends are only applicable to SSH, Telnet, \
                 MOSH and Serial connections"
            );
        }
    }
    if let Some(offer) = options.offer_as_jump_host {
        if connection.protocol == ProtocolType::Ssh {
            connection.offer_as_jump_host = offer;
        } else {
            tracing::warn!("--offer-as-jump-host is only applicable to SSH connections");
        }
    }
}

pub(super) fn apply_serial_wave2_fields(
    cfg: &mut rustconn_core::models::SerialConfig,
    params: &AddParams<'_>,
) -> Result<(), CliError> {
    if let Some(bits) = params.serial_data_bits {
        cfg.data_bits = match bits {
            "5" => rustconn_core::models::SerialDataBits::Five,
            "6" => rustconn_core::models::SerialDataBits::Six,
            "7" => rustconn_core::models::SerialDataBits::Seven,
            _ => rustconn_core::models::SerialDataBits::Eight,
        };
    }
    if let Some(bits) = params.serial_stop_bits {
        cfg.stop_bits = match bits {
            "2" => rustconn_core::models::SerialStopBits::Two,
            _ => rustconn_core::models::SerialStopBits::One,
        };
    }
    if let Some(parity) = params.serial_parity {
        cfg.parity = match parity {
            "odd" => rustconn_core::models::SerialParity::Odd,
            "even" => rustconn_core::models::SerialParity::Even,
            _ => rustconn_core::models::SerialParity::None,
        };
    }
    if let Some(fc) = params.serial_flow_control {
        cfg.flow_control = match fc {
            "hardware" => rustconn_core::models::SerialFlowControl::Hardware,
            "software" => rustconn_core::models::SerialFlowControl::Software,
            _ => rustconn_core::models::SerialFlowControl::None,
        };
    }
    for arg in params.serial_custom_arg {
        cfg.custom_args.push(arg.clone());
    }
    Ok(())
}

#[cfg(test)]
mod socks_password_variable_tests {
    use super::check_socks_password_variable;
    use rustconn_core::Variable;
    use rustconn_core::config::ConfigManager;
    use rustconn_core::models::{Connection, ProtocolConfig, ProtocolType, WebConfig};

    fn web_with_variable(variable: &str) -> Connection {
        let mut conn = Connection::new_ssh("web".into(), "https://example.com".into(), 443);
        conn.protocol = ProtocolType::Web;
        conn.protocol_config = ProtocolConfig::Web(WebConfig {
            socks_proxy: Some("socks5://proxy:1080".into()),
            socks_proxy_username: Some("alice".into()),
            socks_proxy_password_variable: Some(variable.into()),
            ..WebConfig::default()
        });
        conn
    }

    #[test]
    fn only_a_secret_global_variable_holds_the_socks_password() {
        let dir = tempfile::tempdir().unwrap();
        let manager = ConfigManager::with_config_dir(dir.path().to_path_buf());
        manager
            .save_variables(&[
                Variable::new("plain_pw", "hunter2"),
                Variable::new_secret("proxy_pw", ""),
            ])
            .unwrap();

        assert!(check_socks_password_variable(&manager, &web_with_variable("proxy_pw")).is_ok());
        let plain = check_socks_password_variable(&manager, &web_with_variable("plain_pw"))
            .unwrap_err()
            .to_string();
        assert!(plain.contains("not secret"), "{plain}");
        assert!(!plain.contains("hunter2"), "{plain}");
        assert!(check_socks_password_variable(&manager, &web_with_variable("absent")).is_err());
    }

    #[test]
    fn socks_settings_the_gui_refuses_are_refused() {
        use super::check_web_socks_settings;

        let mut conn = web_with_variable("proxy_pw");
        assert!(check_web_socks_settings(&conn).is_ok());

        let ProtocolConfig::Web(cfg) = &mut conn.protocol_config else {
            unreachable!("built as a Web connection");
        };
        cfg.tunnel_via = Some(uuid::Uuid::new_v4());
        assert!(check_web_socks_settings(&conn).is_err(), "tunnel and proxy");

        let ProtocolConfig::Web(cfg) = &mut conn.protocol_config else {
            unreachable!("built as a Web connection");
        };
        cfg.tunnel_via = None;
        cfg.socks_proxy_password_variable = None;
        assert!(
            check_web_socks_settings(&conn).is_err(),
            "login without a variable"
        );

        let ProtocolConfig::Web(cfg) = &mut conn.protocol_config else {
            unreachable!("built as a Web connection");
        };
        cfg.socks_proxy_password_variable = Some("proxy_pw".into());
        cfg.socks_proxy = None;
        assert!(
            check_web_socks_settings(&conn).is_err(),
            "login without a proxy"
        );

        let ssh = Connection::new_ssh("ssh".into(), "host".into(), 22);
        assert!(check_web_socks_settings(&ssh).is_ok());
    }
}

#[cfg(test)]
mod aws_ssm_target_tests {
    use super::validate_aws_ssm_target;
    use crate::error::CliError;

    /// The historical 8-hex form and the current 17-hex form are both accepted:
    /// AWS lengthened the instance ID once already, so the check matches the
    /// shape (`i-` + hex) rather than a fixed length.
    #[test]
    fn accepts_both_instance_id_lengths() {
        assert!(validate_aws_ssm_target("i-0123abcd").is_ok());
        assert!(validate_aws_ssm_target("i-0123456789abcdef0").is_ok());
    }

    /// A plain hostname is the mistake this check exists to catch at `add` time
    /// rather than at connect time, and it must fail with the Zero Trust variant
    /// (exit code 1) naming `--host`.
    #[test]
    fn rejects_a_plain_hostname() {
        let err = validate_aws_ssm_target("ec2.example.com").unwrap_err();
        assert!(matches!(err, CliError::ZeroTrust(_)));
        assert!(err.to_string().contains("--host"));
    }

    /// Other malformed targets: a bare prefix, the wrong prefix, uppercase hex
    /// (AWS IDs are lowercase), and non-hex characters.
    #[test]
    fn rejects_other_malformed_targets() {
        for bad in [
            "i-",
            "i-xyz",
            "0123456789abcdef0",
            "I-0123ABCD",
            "i-0123ABCD",
            "",
        ] {
            assert!(
                validate_aws_ssm_target(bad).is_err(),
                "expected '{bad}' to be rejected"
            );
        }
    }
}
