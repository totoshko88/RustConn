//! CLI argument parsing types using `clap`.

use std::io::IsTerminal;
use std::net::SocketAddr;
use std::path::PathBuf;

use clap::{Parser, Subcommand, ValueEnum};
use clap_complete::Shell;

use crate::util::parse_key_val;

/// `RustConn` command-line interface for managing remote connections
#[derive(Parser)]
#[command(name = "rustconn-cli")]
#[command(author, version, about = "RustConn command-line interface")]
#[command(propagate_version = true)]
pub struct Cli {
    /// Path to the configuration directory
    // Long form only: `-c` belongs to the subcommands (`-c <connection>`,
    // `-c <command>`), and a global short clashes with them.
    #[arg(long, global = true)]
    pub config: Option<PathBuf>,

    /// Increase output verbosity (-v, -vv, -vvv)
    #[arg(short, long, action = clap::ArgAction::Count, global = true)]
    pub verbose: u8,

    /// Suppress all output except errors
    #[arg(short, long, global = true)]
    pub quiet: bool,

    /// Disable colored output
    #[arg(long, global = true)]
    pub no_color: bool,

    /// Exit with 3 when a connection is not found, 4 when RustConn refuses to
    /// start a command and 5 when a command ran and failed (default: 2, 1 or 2
    /// and 2). A group that is not found stays 1. Also set by
    /// RUSTCONN_DETAILED_EXIT_CODES=1 (or true, yes, on)
    #[arg(
        long,
        global = true,
        env = "RUSTCONN_DETAILED_EXIT_CODES",
        action = clap::ArgAction::SetTrue,
        value_parser = clap::builder::BoolishValueParser::new()
    )]
    pub detailed_exit_codes: bool,

    #[command(subcommand)]
    pub command: Commands,
}

/// Available CLI commands
#[derive(Subcommand)]
pub enum Commands {
    /// List all connections
    #[command(about = "List all connections in the configuration")]
    List {
        /// Output format for the connection list
        #[arg(short, long, value_enum)]
        format: Option<OutputFormat>,

        /// Filter connections by protocol (ssh, rdp, vnc, spice)
        #[arg(short, long)]
        protocol: Option<String>,

        /// Filter connections by group name (the group's own connections;
        /// add --recursive for its sub-groups' too)
        #[arg(short, long)]
        group: Option<String>,
        /// With --group, also list the connections of every sub-group
        #[arg(short, long, requires = "group")]
        recursive: bool,

        /// Filter connections by tag
        #[arg(short, long)]
        tag: Option<String>,
    },

    /// Connect to a server by name or ID
    #[cfg(feature = "client-launch")]
    #[command(about = "Initiate a connection to a remote server")]
    Connect {
        /// Connection name or UUID
        name: String,

        /// Show the command that would be executed without running it
        #[arg(long)]
        dry_run: bool,
    },

    /// Add a new connection
    #[command(about = "Add a new connection to the configuration")]
    Add {
        /// Name for the new connection (required unless --from-file is used)
        #[arg(short, long, required_unless_present = "from_file")]
        name: Option<String>,

        /// Host address (hostname or IP), device path for serial, or pod name
        /// for kubernetes (required unless --from-file, --pod or --busybox is used)
        #[arg(
            short = 'H',
            long,
            required_unless_present_any = ["from_file", "pod", "busybox"]
        )]
        host: Option<String>,

        /// Port number (defaults to protocol default: SSH=22, RDP=3389,
        /// VNC=5900)
        #[arg(short, long)]
        port: Option<u16>,

        /// Protocol type (ssh, rdp, vnc, spice, sftp, telnet, winrm, serial,
        /// mosh, kubernetes/k8s, zerotrust/zt, web)
        #[arg(short = 'P', long, default_value = "ssh")]
        protocol: String,

        /// Username for authentication
        #[arg(short, long)]
        user: Option<String>,

        /// Read a password from stdin (one line) and store it in the configured
        /// secret backend — the same vault the GUI uses — not in the
        /// connections file. For headless/CI provisioning without an
        /// interactive prompt. The value never appears in argv, output or logs.
        /// Example: echo "s3cret" | rustconn-cli add -n host -H h --password-stdin
        /// Requires a build with the `secret-management` feature.
        #[arg(long)]
        password_stdin: bool,

        /// Path to SSH private key file
        #[arg(short, long)]
        key: Option<PathBuf>,

        /// SSH authentication method (password, publickey,
        /// keyboard-interactive, agent, security-key)
        #[arg(long, value_name = "METHOD")]
        auth_method: Option<String>,

        /// Bulk-add connections from a YAML or JSON file — an object with a
        /// `connections` array (and an optional `groups` array), or a bare
        /// array of connections — or `-` for stdin. Adds every definition in
        /// one invocation and reports how many were added and which were
        /// skipped. Mutually exclusive with the single-connection flags.
        /// Schema and examples: see Bulk add in docs/CLI_REFERENCE.md.
        #[arg(long, value_name = "PATH", conflicts_with_all = ["name", "host"])]
        from_file: Option<String>,
        /// Print only the new connection's UUID on stdout, for scripts:
        /// id=$(rustconn-cli add ... --print-id). The other messages go to
        /// stderr.
        #[arg(long, conflicts_with = "from_file")]
        print_id: bool,

        /// Serial device path (e.g., /dev/ttyUSB0). Alias for --host
        /// with serial protocol
        #[arg(long, value_name = "PATH")]
        device: Option<String>,

        /// Serial baud rate (default: 115200)
        #[arg(long, default_value = "115200")]
        baud_rate: Option<u32>,

        /// Custom icon: an emoji ("🏢"), an icon theme name
        /// ("starred-symbolic") or a bundled Font Awesome brand
        /// ("fa-brands-ubuntu-symbolic", fa-brands-NAME-symbolic)
        #[arg(long)]
        icon: Option<String>,

        /// Custom SSH agent socket path (overrides global and auto-detected socket)
        #[arg(long, value_name = "PATH")]
        ssh_agent_socket: Option<String>,

        /// KeePass database (.kdbx) for this connection's password, instead of
        /// its group's or the global one (local-only, never synced). With
        /// --password-stdin the password is stored in this database
        #[arg(long, value_name = "PATH")]
        kdbx_path: Option<PathBuf>,

        /// Zero Trust provider (for zerotrust/zt protocol)
        #[arg(
            long,
            value_name = "PROVIDER",
            value_parser = ["aws_ssm", "gcp_iap", "azure_bastion", "azure_ssh", "cloudflare_access", "teleport", "tailscale_ssh", "oci_bastion", "boundary", "hoop_dev", "generic"]
        )]
        provider: Option<String>,

        /// Hoop.dev connection name (required for --provider hoop_dev)
        #[arg(long, value_name = "NAME")]
        hoop_connection_name: Option<String>,

        /// Hoop.dev gateway URL (optional, for --provider hoop_dev)
        #[arg(long, value_name = "URL")]
        hoop_gateway_url: Option<String>,

        /// Hoop.dev gRPC URL (optional, for --provider hoop_dev)
        #[arg(long, value_name = "URL")]
        hoop_grpc_url: Option<String>,

        /// AWS profile (for --provider aws_ssm; defaults to "default"). The
        /// instance ID is taken from --host, not this flag.
        #[arg(long, value_name = "PROFILE")]
        aws_profile: Option<String>,

        /// AWS region (for --provider aws_ssm)
        #[arg(long, value_name = "REGION")]
        aws_region: Option<String>,

        /// GCP zone (for --provider gcp_iap)
        #[arg(long, value_name = "ZONE")]
        gcp_zone: Option<String>,

        /// GCP project (for --provider gcp_iap)
        #[arg(long, value_name = "PROJECT")]
        gcp_project: Option<String>,

        /// Azure resource group (for --provider azure_bastion or azure_ssh)
        #[arg(long, value_name = "GROUP")]
        resource_group: Option<String>,

        /// Azure Bastion host name (for --provider azure_bastion)
        #[arg(long, value_name = "NAME")]
        bastion_name: Option<String>,

        /// Azure VM name (for --provider azure_ssh)
        #[arg(long, value_name = "NAME")]
        vm_name: Option<String>,

        /// OCI Bastion OCID (for --provider oci_bastion)
        #[arg(long, value_name = "OCID")]
        bastion_id: Option<String>,

        /// OCI target resource OCID (for --provider oci_bastion)
        #[arg(long, value_name = "OCID")]
        target_resource_id: Option<String>,

        /// OCI target private IP (for --provider oci_bastion)
        #[arg(long, value_name = "IP")]
        target_private_ip: Option<String>,

        /// Teleport cluster (for --provider teleport)
        #[arg(long, value_name = "CLUSTER")]
        teleport_cluster: Option<String>,

        /// Boundary target (for --provider boundary)
        #[arg(long, value_name = "TARGET")]
        boundary_target: Option<String>,

        /// Boundary address (for --provider boundary)
        #[arg(long, value_name = "URL")]
        boundary_addr: Option<String>,

        /// Generic command template (for --provider generic)
        /// Placeholders: {host}, {user}, {port}
        #[arg(long, value_name = "COMMAND")]
        custom_command: Option<String>,

        /// Keep a local shell open after the generic command finishes
        /// (for --provider generic; one-shot commands such as `aws sso login`)
        #[arg(long, value_name = "BOOL")]
        keep_shell: Option<bool>,

        /// Existing SSH connection name or UUID to use as a jump host
        /// (sets jump_host_id for SSH/RDP/VNC/SPICE/SFTP connections)
        #[arg(long, value_name = "NAME|UUID")]
        jump_host: Option<String>,

        /// Saved SSH connection to try if the jump host is unreachable.
        /// Repeat in failover order; requires --jump-host
        #[arg(long, value_name = "NAME|UUID")]
        fallback_jump_host: Vec<String>,

        /// SSH keep-alive interval in seconds (ServerAliveInterval)
        #[arg(long, value_name = "SECONDS")]
        keep_alive_interval: Option<u32>,

        /// SSH keep-alive count max (ServerAliveCountMax)
        #[arg(long, value_name = "COUNT")]
        keep_alive_count: Option<u32>,

        /// Enable SSH verbose/debug output (-v flag)
        #[arg(long)]
        ssh_verbose: bool,

        /// Enable Multipath TCP for SSH/RDP/VNC connections.
        /// SSH: wraps command with mptcpize run (requires mptcpd).
        /// RDP/VNC embedded: uses MPTCP socket (requires Linux 5.6+ kernel).
        /// Falls back to regular TCP transparently when unavailable.
        #[arg(long)]
        mptcp: bool,

        /// Accept untrusted certificate for RDP or VNC (skip verification)
        #[arg(long)]
        ignore_certificate: bool,

        /// Comma-separated tags (e.g. "production,linux,critical")
        #[arg(long, value_name = "TAG[,TAG...]")]
        tags: Option<String>,

        /// Description text for the connection
        #[arg(long, value_name = "TEXT")]
        description: Option<String>,

        /// Group name to assign the connection to (creates the group if missing)
        #[arg(long, value_name = "NAME")]
        group: Option<String>,

        /// Windows domain for RDP/SPICE authentication
        #[arg(long, value_name = "DOMAIN")]
        domain: Option<String>,

        /// Window mode: embedded (default), external, or fullscreen.
        /// Currently honored only for RDP and VNC; ignored for other protocols.
        #[arg(
            long,
            value_name = "MODE",
            value_parser = ["embedded", "external", "fullscreen"]
        )]
        window_mode: Option<String>,

        /// Skip pre-connect TCP port check for this connection
        #[arg(long)]
        skip_port_check: bool,

        /// Enable X11 forwarding (-X flag) for SSH/SFTP connections
        #[arg(long)]
        x11_forwarding: bool,

        /// Enable SSH agent forwarding (-A flag) for SSH/SFTP connections
        #[arg(long)]
        agent_forwarding: bool,

        /// Enable compression (-C flag) for SSH/SFTP connections
        #[arg(long)]
        compression: bool,

        /// Command to execute on SSH connection startup
        #[arg(long, value_name = "TEXT")]
        startup_command: Option<String>,

        /// SSH ProxyCommand for connections that require a proxy
        /// (e.g., "ncat --proxy 127.0.0.1:9050 --proxy-type socks5 %h %p")
        #[arg(long, value_name = "TEXT")]
        proxy_command: Option<String>,

        /// Where the bastion comes from: inherit (group chain, then the global
        /// network settings) or direct (ignore any inherited bastion)
        #[arg(long, value_name = "MODE", value_parser = ["inherit", "direct"])]
        network_mode: Option<String>,

        /// Custom SSH option (repeatable, format: Key=Value)
        #[arg(long, value_name = "K=V", value_parser = parse_key_val)]
        ssh_option: Vec<(String, String)>,

        /// Local port forwarding (repeatable, format: LOCAL_PORT:REMOTE_HOST:REMOTE_PORT)
        #[arg(long, value_name = "L:H:P")]
        local_forward: Vec<String>,

        /// Remote port forwarding (repeatable, format: REMOTE_PORT:LOCAL_HOST:LOCAL_PORT)
        #[arg(long, value_name = "R:H:P")]
        remote_forward: Vec<String>,

        /// Dynamic (SOCKS) port forwarding (repeatable, format: PORT)
        #[arg(long, value_name = "PORT")]
        dynamic_forward: Vec<String>,

        /// RDP gateway hostname (enables gateway tunneling)
        #[arg(long, value_name = "HOST")]
        gateway: Option<String>,

        /// RDP gateway port (default: 443)
        #[arg(long, value_name = "PORT")]
        gateway_port: Option<u16>,

        /// RDP gateway username (if different from connection username)
        #[arg(long, value_name = "USER")]
        gateway_username: Option<String>,

        /// RemoteApp program path or alias (launches single app instead of full desktop)
        #[arg(long, value_name = "PATH")]
        remote_app_program: Option<String>,

        /// RemoteApp command-line arguments
        #[arg(long, value_name = "ARGS")]
        remote_app_args: Option<String>,

        /// RemoteApp display name (shown in taskbar/window title)
        #[arg(long, value_name = "NAME")]
        remote_app_name: Option<String>,

        /// RDP resolution (e.g. "1920x1080")
        #[arg(long, value_name = "WxH")]
        resolution: Option<String>,

        /// RDP color depth (8, 15, 16, 24, or 32)
        #[arg(long, value_name = "BITS")]
        color_depth: Option<u8>,

        /// Disable Network Level Authentication for RDP
        #[arg(long)]
        disable_nla: bool,

        /// Authenticate RDP NLA (CredSSP) with Kerberos instead of NTLM.
        /// Needed for Active Directory "Protected Users" accounts. Requires NLA
        /// and the server's DNS name (not an IP address).
        #[arg(long)]
        kerberos: bool,

        /// KDC address for --kerberos: a domain controller or an MS-KKDCP proxy,
        /// e.g. dc1.example.com, tcp://dc1.example.com:88, or
        /// https://gw.example.com/KdcProxy. Empty leaves the lookup to the KDC
        /// discovery order. Validated on save.
        #[allow(
            rustdoc::bare_urls,
            reason = "clap renders this doc comment as --help text, where <...> would print literally"
        )]
        #[arg(long, value_name = "ADDRESS")]
        kdc_address: Option<String>,

        /// Disable dynamic resolution for external RDP (for legacy servers)
        #[arg(long)]
        rdp_no_dynamic_resolution: bool,

        /// Enable smart sizing for external RDP (scale screen to window; for legacy servers on HiDPI)
        #[arg(long)]
        rdp_smart_sizing: bool,

        /// Start the embedded RDP session in View Only mode (no keyboard/mouse input).
        /// Has no effect on the external client
        #[arg(long)]
        rdp_view_only: bool,

        /// RDP keyboard layout override (Windows KLID, e.g. 0x00000409 for US)
        #[arg(long, value_name = "KLID")]
        keyboard_layout: Option<u32>,

        /// Enable audio redirection for RDP (shorthand for --audio-mode local)
        #[arg(long)]
        audio_redirect: bool,

        /// Where RDP session audio is played: local, remote or none
        #[arg(long, value_name = "MODE", value_parser = ["local", "remote", "none"])]
        audio_mode: Option<String>,

        /// Enable printer redirection for RDP (maps local CUPS printer)
        #[arg(long)]
        printer: bool,

        /// Shared folder for RDP drive redirection (repeatable, format: NAME:PATH)
        #[arg(long, value_name = "NAME:PATH")]
        shared_folder: Vec<String>,

        // --- VNC-specific flags ---
        /// VNC client mode: embedded (default) or external
        #[arg(long, value_name = "MODE", value_parser = ["embedded", "external"])]
        vnc_client_mode: Option<String>,

        /// VNC performance mode: quality, balanced (default), or speed
        #[arg(long, value_name = "MODE", value_parser = ["quality", "balanced", "speed"])]
        vnc_performance: Option<String>,

        /// VNC encoding: tight, zrle, or hextile
        #[arg(long, value_name = "ENC", value_parser = ["tight", "zrle", "hextile"])]
        vnc_encoding: Option<String>,

        /// VNC compression level (0-9)
        #[arg(long, value_name = "N", value_parser = clap::value_parser!(u8).range(0..=9))]
        vnc_compression: Option<u8>,

        /// VNC quality level (0-9)
        #[arg(long, value_name = "N", value_parser = clap::value_parser!(u8).range(0..=9))]
        vnc_quality: Option<u8>,

        /// VNC view-only mode (no keyboard/mouse input)
        #[arg(long)]
        vnc_view_only: bool,

        /// Disable VNC scaling (don't scale display to fit window)
        #[arg(long)]
        vnc_no_scaling: bool,

        /// Disable VNC clipboard sharing
        #[arg(long)]
        vnc_no_clipboard: bool,

        /// Show the floating session toolbar in the embedded VNC viewer [default: true]
        #[arg(long, value_name = "BOOL", num_args = 0..=1, default_missing_value = "false")]
        vnc_toolbar: Option<bool>,

        /// Custom VNC client argument (repeatable)
        #[arg(long, value_name = "ARG")]
        vnc_custom_arg: Vec<String>,

        /// Explicit VNC viewer binary for external mode (e.g. vncviewer, remmina, gvncviewer).
        /// Default: auto-detect. An unavailable choice falls back to auto-detection.
        #[arg(long, value_name = "NAME")]
        vnc_viewer: Option<String>,

        /// How the embedded VNC client sizes the server's desktop: fit-window
        /// (default), fixed (needs --vnc-resolution) or server. Embedded client only
        #[arg(long, value_name = "MODE", value_parser = ["fit-window", "fixed", "server"])]
        vnc_desktop_size: Option<String>,

        /// Fixed VNC desktop size as WIDTHxHEIGHT, e.g. 720x1280 (portrait).
        /// Implies --vnc-desktop-size fixed
        #[arg(long, value_name = "WxH")]
        vnc_resolution: Option<String>,

        // --- SPICE-specific flags ---
        /// Enable SPICE TLS encryption
        #[arg(long)]
        spice_tls: bool,

        /// SPICE CA certificate path for TLS verification
        #[arg(long, value_name = "PATH")]
        spice_ca_cert: Option<String>,

        /// Skip SPICE certificate verification (insecure)
        #[arg(long)]
        spice_skip_cert_verify: bool,

        /// Enable SPICE USB redirection
        #[arg(long)]
        spice_usb_redirection: bool,

        /// Disable SPICE clipboard sharing
        #[arg(long)]
        spice_no_clipboard: bool,

        /// SPICE image compression mode: auto, off, glz, lz, quic
        #[arg(long, value_name = "MODE", value_parser = ["auto", "off", "glz", "lz", "quic"])]
        spice_image_compression: Option<String>,

        /// SPICE proxy URL (e.g. http://proxy:3128)
        #[arg(long, value_name = "URL")]
        spice_proxy: Option<String>,

        /// SPICE shared folder (repeatable, format: NAME:PATH)
        #[arg(long, value_name = "NAME:PATH")]
        spice_shared_folder: Vec<String>,

        // --- MOSH-specific flags ---
        /// SSH port for MOSH initial handshake
        #[arg(long, value_name = "PORT")]
        mosh_ssh_port: Option<u16>,

        /// MOSH UDP port range (e.g. 60000:60010)
        #[arg(long, value_name = "RANGE")]
        mosh_port_range: Option<String>,

        /// Path to remote mosh-server binary
        #[arg(long, value_name = "PATH")]
        mosh_server_binary: Option<String>,

        /// MOSH prediction mode: adaptive (default), always, never
        #[arg(long, value_name = "MODE", value_parser = ["adaptive", "always", "never"])]
        mosh_predict: Option<String>,

        /// Custom MOSH client argument (repeatable)
        #[arg(long, value_name = "ARG")]
        mosh_custom_arg: Vec<String>,

        // --- Serial-specific wave-2 flags ---
        /// Serial data bits: 5, 6, 7, 8 (default)
        #[arg(long, value_name = "N", value_parser = ["5", "6", "7", "8"])]
        serial_data_bits: Option<String>,

        /// Serial stop bits: 1 (default), 2
        #[arg(long, value_name = "N", value_parser = ["1", "2"])]
        serial_stop_bits: Option<String>,

        /// Serial parity: none (default), odd, even
        #[arg(long, value_name = "MODE", value_parser = ["none", "odd", "even"])]
        serial_parity: Option<String>,

        /// Serial flow control: none (default), hardware, software
        #[arg(long, value_name = "MODE", value_parser = ["none", "hardware", "software"])]
        serial_flow_control: Option<String>,

        /// Custom serial client argument (repeatable)
        #[arg(long, value_name = "ARG")]
        serial_custom_arg: Vec<String>,
        // --- Terminal keyboard flags (SSH, Telnet, MOSH, Serial) ---
        /// What Backspace sends: automatic (default), backspace (^H), delete (^?)
        #[arg(long, value_name = "MODE", value_parser = ["automatic", "backspace", "delete"])]
        backspace_sends: Option<String>,
        /// What Delete sends: automatic (default, \e[3~), backspace (^H), delete (^?)
        #[arg(long, value_name = "MODE", value_parser = ["automatic", "backspace", "delete"])]
        delete_sends: Option<String>,
        /// List this SSH connection in the GUI's Jump Host pickers [default: true]
        #[arg(long, value_name = "BOOL")]
        offer_as_jump_host: Option<bool>,

        /// Environment label: production (prod), staging (stage), development
        /// (dev), inherit (take it from the group; clears the label) or any
        /// custom label up to 24 characters
        #[arg(long, value_name = "ENV")]
        environment: Option<String>,

        // --- RDP-specific flags ---
        /// How an external RDP window is sized: fit (default), fullscreen,
        /// custom (needs --rdp-resolution), or multimon
        #[arg(long, value_name = "MODE", value_parser = ["fit", "fullscreen", "custom", "multimon"])]
        rdp_display_mode: Option<String>,

        /// Fixed RDP resolution as WIDTHxHEIGHT, e.g. 2560x1440.
        /// Implies --rdp-display-mode custom
        #[arg(long, value_name = "WxH")]
        rdp_resolution: Option<String>,

        /// Explicit FreeRDP client binary for external RDP (e.g. sdl-freerdp3, xfreerdp3).
        /// Default: auto-detect. An unavailable choice falls back to auto-detection.
        #[arg(long, value_name = "NAME")]
        rdp_freerdp_client: Option<String>,

        // --- Web-specific flags ---
        /// Web browser mode: embedded (default on Linux), system, or custom
        #[arg(long, value_name = "MODE", value_parser = ["embedded", "system", "custom"])]
        browser_mode: Option<String>,

        /// Enable or disable JavaScript in the embedded WebView [default: true]
        #[arg(long, value_name = "BOOL", num_args = 0..=1, default_missing_value = "false")]
        javascript: Option<bool>,

        /// Custom user agent string for the embedded browser (max 512 chars)
        #[arg(long, value_name = "STRING")]
        user_agent: Option<String>,

        /// Accept invalid TLS certificates (self-signed, expired) in embedded browser [true/false]
        #[arg(long, value_name = "BOOL", num_args = 0..=1, default_missing_value = "true")]
        accept_invalid_certs: Option<bool>,

        /// Show the floating navigation toolbar in the embedded browser [default: true]
        #[arg(long, value_name = "BOOL", num_args = 0..=1, default_missing_value = "false")]
        web_toolbar: Option<bool>,

        /// Open in private/incognito mode (custom browser only)
        #[arg(long)]
        private_mode: bool,

        /// Zoom level for the embedded browser (0.3–3.0, default: 1.0)
        #[arg(long, value_name = "FLOAT")]
        zoom_level: Option<f64>,

        /// Browse this Web connection through an SSH connection's host via an
        /// auto-raised dynamic SOCKS proxy (existing SSH connection name or UUID)
        #[arg(long, value_name = "NAME|UUID")]
        tunnel_via: Option<String>,

        /// Browse this Web connection through an existing SOCKS5 proxy (host:port).
        /// A browser that cannot use it is not opened
        #[arg(long, value_name = "HOST:PORT", conflicts_with = "tunnel_via")]
        socks_proxy: Option<String>,

        /// Username for a SOCKS5 proxy that requires a login
        #[arg(long, value_name = "NAME", requires = "socks_proxy")]
        socks_proxy_user: Option<String>,

        /// Secret global variable holding that login's password
        #[arg(long, value_name = "VARIABLE", requires = "socks_proxy_user")]
        socks_proxy_password_var: Option<String>,

        /// Browser command for a Web connection in custom mode
        #[arg(long, value_name = "COMMAND")]
        browser: Option<String>,

        // --- Kubernetes-specific flags ---
        /// Kubeconfig file for a Kubernetes connection (default: $KUBECONFIG,
        /// then ~/.kube/config)
        #[arg(long, value_name = "PATH")]
        kubeconfig: Option<String>,

        /// Kubernetes context (default: the kubeconfig's current-context)
        #[arg(long, value_name = "NAME")]
        context: Option<String>,

        /// Kubernetes namespace (default: the context's namespace)
        #[arg(long, value_name = "NAME")]
        namespace: Option<String>,

        /// Pod to exec into. For -P kubernetes, -H/--host names the pod as
        /// well; give one of the two. Required unless --busybox
        #[arg(long, value_name = "NAME")]
        pod: Option<String>,

        /// Container within the pod (optional for single-container pods)
        #[arg(long, value_name = "NAME")]
        container: Option<String>,

        /// Shell to start inside the container [default: /bin/sh]
        #[arg(long, value_name = "PATH", value_parser = ["/bin/sh", "/bin/bash", "/bin/ash", "/bin/zsh"])]
        shell: Option<String>,

        /// Run a temporary pod (kubectl run --rm) instead of exec into an
        /// existing one. Cannot be combined with --pod, -H or --container
        #[arg(long)]
        busybox: bool,

        /// Image for the temporary pod [default: busybox:latest]; requires --busybox
        #[arg(long, value_name = "IMAGE")]
        busybox_image: Option<String>,

        /// Additional kubectl argument (repeatable), e.g.
        /// --k8s-custom-arg --request-timeout=30s
        #[arg(long, value_name = "ARG", allow_hyphen_values = true)]
        k8s_custom_arg: Vec<String>,

        /// Connect over HTTPS (WinRM connections, usually port 5986)
        #[arg(long)]
        winrm_ssl: bool,

        /// Accept a self-signed HTTPS certificate when running scripts over WinRM
        #[arg(long)]
        winrm_accept_invalid_certs: bool,
    },

    /// Export connections to external format
    #[command(about = "Export connections to various formats")]
    Export {
        /// Export format
        #[arg(short, long, value_enum)]
        format: ExportFormatArg,

        /// Output file or directory path
        #[arg(short, long)]
        output: PathBuf,

        /// CSV delimiter (comma, semicolon, tab) — only for CSV format
        #[arg(long, value_parser = ["comma", "semicolon", "tab"])]
        csv_delimiter: Option<String>,

        /// CSV fields to include (comma-separated list of field names) — only for CSV format
        #[arg(long, value_name = "FIELDS")]
        csv_fields: Option<String>,

        /// Export only the connections in this group and its subgroups
        #[arg(long, value_name = "NAME|UUID")]
        group: Option<String>,

        /// Export only the connections with this tag (case-insensitive)
        #[arg(long, value_name = "TAG")]
        tag: Option<String>,
    },

    /// Import connections from external format
    #[command(about = "Import connections from various formats")]
    Import {
        /// Import format
        #[arg(short, long, value_enum)]
        format: ImportFormatArg,

        /// Input file path
        #[arg(conflicts_with = "auto")]
        file: Option<PathBuf>,

        /// Auto-detect available import sources (Asbru, Remmina, SSH config, etc.)
        #[arg(long, conflicts_with = "file")]
        auto: bool,

        /// Also update the saved connections that the import holds
        ///
        /// Only those with the same name, host, port, protocol and user, and only
        /// their protocol settings, description and tags. A server whose address or
        /// user changed is not updated, only listed. Prints every change.
        #[arg(long)]
        update: bool,

        /// Show what would be imported without saving
        #[arg(long)]
        dry_run: bool,
    },

    /// Test connection connectivity
    #[command(about = "Test connectivity to a connection")]
    Test {
        /// Connection name or ID (use "all" to test all connections)
        #[arg(required_unless_present = "group")]
        name: Option<String>,
        /// Test the connections of this group, chosen as `list --group`
        /// chooses them (the group's own connections; add --recursive for
        /// its sub-groups' too)
        #[arg(short, long, conflicts_with = "name")]
        group: Option<String>,
        /// With --group, also test the connections of every sub-group
        #[arg(short, long, requires = "group")]
        recursive: bool,

        /// Connection timeout in seconds
        #[arg(short, long, default_value = "10")]
        timeout: u64,

        /// Output format (table, json, csv)
        #[arg(short, long, value_enum)]
        format: Option<OutputFormat>,
    },

    /// Find out why a connection does not work
    #[command(about = "Check a connection step by step and say what to fix")]
    Diagnose {
        /// Connection name or UUID
        name: String,

        /// Limit of one network check, in seconds
        #[arg(short, long, default_value = "10")]
        timeout: u64,

        /// Include host names and key file names in the report (never user
        /// names, paths or secrets)
        #[arg(short, long)]
        detailed: bool,

        /// Output format (table, json)
        #[arg(short, long, value_enum)]
        format: Option<OutputFormat>,
    },

    /// Delete a connection
    #[command(about = "Delete a connection")]
    Delete {
        /// Connection name or UUID
        name: String,

        /// Skip confirmation prompt
        #[arg(short, long)]
        force: bool,
    },

    /// Show connection details
    #[command(about = "Show detailed information about a connection")]
    Show {
        /// Connection name or UUID
        name: String,

        /// Output format (table, json, csv)
        #[arg(short, long, value_enum)]
        format: Option<OutputFormat>,
    },

    /// Update a connection
    #[command(about = "Update an existing connection")]
    Update {
        /// Connection name or UUID
        name: String,

        /// New name
        #[arg(short, long)]
        new_name: Option<String>,

        /// New host
        #[arg(short = 'H', long)]
        host: Option<String>,

        /// New port
        #[arg(short, long)]
        port: Option<u16>,

        /// New username
        #[arg(short, long)]
        user: Option<String>,

        /// Path to SSH private key file
        #[arg(short, long)]
        key: Option<PathBuf>,

        /// SSH authentication method (password, publickey,
        /// keyboard-interactive, agent, security-key)
        #[arg(long, value_name = "METHOD")]
        auth_method: Option<String>,

        /// Serial device path
        #[arg(long, value_name = "PATH")]
        device: Option<String>,

        /// Serial baud rate
        #[arg(long)]
        baud_rate: Option<u32>,

        /// Custom icon: an emoji ("🏢"), an icon theme name
        /// ("starred-symbolic") or a bundled Font Awesome brand
        /// ("fa-brands-ubuntu-symbolic", fa-brands-NAME-symbolic)
        #[arg(long)]
        icon: Option<String>,

        /// Custom SSH agent socket path (overrides global and auto-detected socket)
        #[arg(long, value_name = "PATH")]
        ssh_agent_socket: Option<String>,

        /// KeePass database (.kdbx) for this connection's password, instead of
        /// its group's or the global one (local-only, never synced). An empty
        /// string clears it, so the connection inherits again
        #[arg(long, value_name = "PATH")]
        kdbx_path: Option<String>,

        /// Zero Trust provider (for zerotrust/zt protocol)
        #[arg(
            long,
            value_name = "PROVIDER",
            value_parser = ["aws_ssm", "gcp_iap", "azure_bastion", "azure_ssh", "cloudflare_access", "teleport", "tailscale_ssh", "oci_bastion", "boundary", "hoop_dev", "generic"]
        )]
        provider: Option<String>,

        /// Hoop.dev connection name (for --provider hoop_dev)
        #[arg(long, value_name = "NAME")]
        hoop_connection_name: Option<String>,

        /// Hoop.dev gateway URL (optional, for --provider hoop_dev)
        #[arg(long, value_name = "URL")]
        hoop_gateway_url: Option<String>,

        /// Hoop.dev gRPC URL (optional, for --provider hoop_dev)
        #[arg(long, value_name = "URL")]
        hoop_grpc_url: Option<String>,

        /// AWS profile (for --provider aws_ssm)
        #[arg(long, value_name = "PROFILE")]
        aws_profile: Option<String>,

        /// AWS region (for --provider aws_ssm)
        #[arg(long, value_name = "REGION")]
        aws_region: Option<String>,

        /// GCP zone (for --provider gcp_iap)
        #[arg(long, value_name = "ZONE")]
        gcp_zone: Option<String>,

        /// GCP project (for --provider gcp_iap)
        #[arg(long, value_name = "PROJECT")]
        gcp_project: Option<String>,

        /// Azure resource group (for --provider azure_bastion or azure_ssh)
        #[arg(long, value_name = "GROUP")]
        resource_group: Option<String>,

        /// Azure Bastion host name (for --provider azure_bastion)
        #[arg(long, value_name = "NAME")]
        bastion_name: Option<String>,

        /// Azure VM name (for --provider azure_ssh)
        #[arg(long, value_name = "NAME")]
        vm_name: Option<String>,

        /// OCI Bastion OCID (for --provider oci_bastion)
        #[arg(long, value_name = "OCID")]
        bastion_id: Option<String>,

        /// OCI target resource OCID (for --provider oci_bastion)
        #[arg(long, value_name = "OCID")]
        target_resource_id: Option<String>,

        /// OCI target private IP (for --provider oci_bastion)
        #[arg(long, value_name = "IP")]
        target_private_ip: Option<String>,

        /// Teleport cluster (for --provider teleport)
        #[arg(long, value_name = "CLUSTER")]
        teleport_cluster: Option<String>,

        /// Boundary target (for --provider boundary)
        #[arg(long, value_name = "TARGET")]
        boundary_target: Option<String>,

        /// Boundary address (for --provider boundary)
        #[arg(long, value_name = "URL")]
        boundary_addr: Option<String>,

        /// Generic command template (for --provider generic)
        #[arg(long, value_name = "COMMAND")]
        custom_command: Option<String>,

        /// Keep a local shell open after the generic command finishes
        /// (for --provider generic; one-shot commands such as `aws sso login`)
        #[arg(long, value_name = "BOOL")]
        keep_shell: Option<bool>,

        /// Existing SSH connection name or UUID to use as a jump host
        /// (sets jump_host_id for SSH/RDP/VNC/SPICE/SFTP connections)
        #[arg(long, value_name = "NAME|UUID")]
        jump_host: Option<String>,

        /// Saved SSH connection to try if the jump host is unreachable.
        /// Repeat in failover order; replaces the existing list
        #[arg(long, value_name = "NAME|UUID")]
        fallback_jump_host: Vec<String>,

        /// Remove every fallback jump host
        #[arg(long, conflicts_with = "fallback_jump_host")]
        clear_fallback_jump_hosts: bool,

        /// SSH keep-alive interval in seconds (ServerAliveInterval)
        #[arg(long, value_name = "SECONDS")]
        keep_alive_interval: Option<u32>,

        /// SSH keep-alive count max (ServerAliveCountMax)
        #[arg(long, value_name = "COUNT")]
        keep_alive_count: Option<u32>,

        /// SSH verbose/debug output (-v flag). Bare flag enables; `false` disables
        #[arg(long, value_name = "BOOL", num_args = 0..=1, default_missing_value = "true")]
        ssh_verbose: Option<bool>,

        /// Enable or disable Multipath TCP for SSH/RDP/VNC connections.
        /// SSH: wraps command with mptcpize run (requires mptcpd).
        /// RDP/VNC embedded: uses MPTCP socket (requires Linux 5.6+ kernel).
        /// Falls back to regular TCP transparently when unavailable.
        /// Bare --mptcp enables; --mptcp false disables.
        #[arg(long, value_name = "BOOL", num_args = 0..=1, default_missing_value = "true")]
        mptcp: Option<bool>,

        /// Accept an untrusted certificate for RDP or VNC (skip verification).
        /// Bare flag enables; `false` verifies again
        #[arg(long, value_name = "BOOL", num_args = 0..=1, default_missing_value = "true")]
        ignore_certificate: Option<bool>,

        /// Comma-separated tags (replaces existing tags; use --add-tag/--remove-tag for incremental edits)
        #[arg(long, value_name = "TAG[,TAG...]")]
        tags: Option<String>,

        /// Add a single tag (repeatable; preserves existing tags)
        #[arg(long, value_name = "TAG")]
        add_tag: Vec<String>,

        /// Remove a single tag (repeatable; no error if missing)
        #[arg(long, value_name = "TAG")]
        remove_tag: Vec<String>,

        /// New description text
        #[arg(long, value_name = "TEXT")]
        description: Option<String>,

        /// Move connection to a different group (creates the group if missing)
        #[arg(long, value_name = "NAME")]
        group: Option<String>,

        /// Windows domain for RDP/SPICE authentication
        #[arg(long, value_name = "DOMAIN")]
        domain: Option<String>,

        /// Window mode: embedded, external, or fullscreen.
        /// Currently honored only for RDP and VNC; ignored for other protocols.
        #[arg(
            long,
            value_name = "MODE",
            value_parser = ["embedded", "external", "fullscreen"]
        )]
        window_mode: Option<String>,

        /// Set skip-port-check flag (use --skip-port-check=false to clear)
        #[arg(long, num_args = 0..=1, default_missing_value = "true")]
        skip_port_check: Option<bool>,

        /// X11 forwarding (-X flag) for SSH/SFTP connections. Bare flag
        /// enables; `false` disables
        #[arg(long, value_name = "BOOL", num_args = 0..=1, default_missing_value = "true")]
        x11_forwarding: Option<bool>,

        /// SSH agent forwarding (-A flag) for SSH/SFTP connections. Bare flag
        /// enables; `false` disables
        #[arg(long, value_name = "BOOL", num_args = 0..=1, default_missing_value = "true")]
        agent_forwarding: Option<bool>,

        /// Compression (-C flag) for SSH/SFTP connections. Bare flag enables;
        /// `false` disables
        #[arg(long, value_name = "BOOL", num_args = 0..=1, default_missing_value = "true")]
        compression: Option<bool>,

        /// Command to execute on SSH connection startup
        #[arg(long, value_name = "TEXT")]
        startup_command: Option<String>,

        /// SSH ProxyCommand for connections that require a proxy
        /// (e.g., "ncat --proxy 127.0.0.1:9050 --proxy-type socks5 %h %p")
        #[arg(long, value_name = "TEXT")]
        proxy_command: Option<String>,

        /// Where the bastion comes from: inherit (group chain, then the global
        /// network settings) or direct (ignore any inherited bastion)
        #[arg(long, value_name = "MODE", value_parser = ["inherit", "direct"])]
        network_mode: Option<String>,

        /// Custom SSH option (repeatable, format: Key=Value)
        #[arg(long, value_name = "K=V", value_parser = parse_key_val)]
        ssh_option: Vec<(String, String)>,

        /// Local port forwarding (repeatable, format: LOCAL_PORT:REMOTE_HOST:REMOTE_PORT)
        #[arg(long, value_name = "L:H:P")]
        local_forward: Vec<String>,

        /// Remote port forwarding (repeatable, format: REMOTE_PORT:LOCAL_HOST:LOCAL_PORT)
        #[arg(long, value_name = "R:H:P")]
        remote_forward: Vec<String>,

        /// Dynamic (SOCKS) port forwarding (repeatable, format: PORT)
        #[arg(long, value_name = "PORT")]
        dynamic_forward: Vec<String>,

        /// RDP gateway hostname (enables gateway tunneling)
        #[arg(long, value_name = "HOST")]
        gateway: Option<String>,

        /// RDP gateway port (default: 443)
        #[arg(long, value_name = "PORT")]
        gateway_port: Option<u16>,

        /// RDP gateway username (if different from connection username)
        #[arg(long, value_name = "USER")]
        gateway_username: Option<String>,

        /// RemoteApp program path or alias (launches single app instead of full desktop)
        #[arg(long, value_name = "PATH")]
        remote_app_program: Option<String>,

        /// RemoteApp command-line arguments
        #[arg(long, value_name = "ARGS")]
        remote_app_args: Option<String>,

        /// RemoteApp display name (shown in taskbar/window title)
        #[arg(long, value_name = "NAME")]
        remote_app_name: Option<String>,

        /// RDP resolution (e.g. "1920x1080")
        #[arg(long, value_name = "WxH")]
        resolution: Option<String>,

        /// RDP color depth (8, 15, 16, 24, or 32)
        #[arg(long, value_name = "BITS")]
        color_depth: Option<u8>,

        /// Disable Network Level Authentication for RDP. Bare flag disables
        /// NLA; `false` turns NLA back on
        #[arg(long, value_name = "BOOL", num_args = 0..=1, default_missing_value = "true")]
        disable_nla: Option<bool>,

        /// Kerberos for RDP NLA (CredSSP). Bare flag enables; `false` disables.
        /// Needed for Active Directory "Protected Users" accounts.
        #[arg(long, value_name = "BOOL", num_args = 0..=1, default_missing_value = "true")]
        kerberos: Option<bool>,

        /// KDC address for Kerberos: a domain controller or an MS-KKDCP proxy
        /// (e.g. dc1.example.com or https://gw.example.com/KdcProxy). Pass an
        /// empty value to clear it. Validated on save.
        #[allow(
            rustdoc::bare_urls,
            reason = "clap renders this doc comment as --help text, where <...> would print literally"
        )]
        #[arg(long, value_name = "ADDRESS")]
        kdc_address: Option<String>,

        /// Dynamic resolution for external RDP. Bare flag enables; `false` disables.
        #[arg(long, value_name = "BOOL", num_args = 0..=1, default_missing_value = "true")]
        rdp_dynamic_resolution: Option<bool>,

        /// Smart sizing for external RDP (scale screen to window). Bare flag enables; `false` disables.
        #[arg(long, value_name = "BOOL", num_args = 0..=1, default_missing_value = "true")]
        rdp_smart_sizing: Option<bool>,

        /// RDP View Only mode for the embedded client (no keyboard/mouse input). Bare flag
        /// enables; `false` gives input back. Has no effect on the external client
        #[arg(long, value_name = "BOOL", num_args = 0..=1, default_missing_value = "true")]
        rdp_view_only: Option<bool>,

        /// RDP keyboard layout override (Windows KLID, e.g. 0x00000409 for US)
        #[arg(long, value_name = "KLID")]
        keyboard_layout: Option<u32>,

        /// Audio redirection for RDP: bare flag is shorthand for --audio-mode
        /// local; `false` turns local playback off (--audio-mode none)
        #[arg(long, value_name = "BOOL", num_args = 0..=1, default_missing_value = "true")]
        audio_redirect: Option<bool>,

        /// Where RDP session audio is played: local, remote or none
        #[arg(long, value_name = "MODE", value_parser = ["local", "remote", "none"])]
        audio_mode: Option<String>,

        /// Printer redirection for RDP (maps local CUPS printer). Bare flag
        /// enables; `false` disables
        #[arg(long, value_name = "BOOL", num_args = 0..=1, default_missing_value = "true")]
        printer: Option<bool>,

        /// Shared folder for RDP drive redirection (repeatable, format: NAME:PATH)
        #[arg(long, value_name = "NAME:PATH")]
        shared_folder: Vec<String>,

        // --- VNC-specific flags ---
        /// VNC client mode: embedded (default) or external
        #[arg(long, value_name = "MODE", value_parser = ["embedded", "external"])]
        vnc_client_mode: Option<String>,

        /// VNC performance mode: quality, balanced (default), or speed
        #[arg(long, value_name = "MODE", value_parser = ["quality", "balanced", "speed"])]
        vnc_performance: Option<String>,

        /// VNC encoding: tight, zrle, or hextile
        #[arg(long, value_name = "ENC", value_parser = ["tight", "zrle", "hextile"])]
        vnc_encoding: Option<String>,

        /// VNC compression level (0-9)
        #[arg(long, value_name = "N", value_parser = clap::value_parser!(u8).range(0..=9))]
        vnc_compression: Option<u8>,

        /// VNC quality level (0-9)
        #[arg(long, value_name = "N", value_parser = clap::value_parser!(u8).range(0..=9))]
        vnc_quality: Option<u8>,

        /// VNC view-only mode (no keyboard/mouse input). Bare flag enables;
        /// `false` gives input back
        #[arg(long, value_name = "BOOL", num_args = 0..=1, default_missing_value = "true")]
        vnc_view_only: Option<bool>,

        /// Disable VNC scaling. Bare flag disables scaling; `false` scales the
        /// display to fit the window again
        #[arg(long, value_name = "BOOL", num_args = 0..=1, default_missing_value = "true")]
        vnc_no_scaling: Option<bool>,

        /// Disable VNC clipboard sharing. Bare flag disables it; `false`
        /// shares the clipboard again
        #[arg(long, value_name = "BOOL", num_args = 0..=1, default_missing_value = "true")]
        vnc_no_clipboard: Option<bool>,

        /// Show the floating session toolbar in the embedded VNC viewer [default: true]
        #[arg(long, value_name = "BOOL", num_args = 0..=1, default_missing_value = "false")]
        vnc_toolbar: Option<bool>,

        /// Custom VNC client argument (repeatable)
        #[arg(long, value_name = "ARG")]
        vnc_custom_arg: Vec<String>,

        /// Explicit VNC viewer binary for external mode (e.g. vncviewer, remmina, gvncviewer).
        /// Default: auto-detect. An unavailable choice falls back to auto-detection.
        #[arg(long, value_name = "NAME")]
        vnc_viewer: Option<String>,

        /// How the embedded VNC client sizes the server's desktop: fit-window
        /// (default), fixed (needs --vnc-resolution) or server. Embedded client only
        #[arg(long, value_name = "MODE", value_parser = ["fit-window", "fixed", "server"])]
        vnc_desktop_size: Option<String>,

        /// Fixed VNC desktop size as WIDTHxHEIGHT, e.g. 720x1280 (portrait).
        /// Implies --vnc-desktop-size fixed
        #[arg(long, value_name = "WxH")]
        vnc_resolution: Option<String>,

        // --- SPICE-specific flags ---
        /// SPICE TLS encryption. Bare flag enables; `false` disables
        #[arg(long, value_name = "BOOL", num_args = 0..=1, default_missing_value = "true")]
        spice_tls: Option<bool>,

        /// SPICE CA certificate path for TLS verification
        #[arg(long, value_name = "PATH")]
        spice_ca_cert: Option<String>,

        /// Skip SPICE certificate verification (insecure). Bare flag skips;
        /// `false` verifies again
        #[arg(long, value_name = "BOOL", num_args = 0..=1, default_missing_value = "true")]
        spice_skip_cert_verify: Option<bool>,

        /// SPICE USB redirection. Bare flag enables; `false` disables
        #[arg(long, value_name = "BOOL", num_args = 0..=1, default_missing_value = "true")]
        spice_usb_redirection: Option<bool>,

        /// Disable SPICE clipboard sharing. Bare flag disables it; `false`
        /// shares the clipboard again
        #[arg(long, value_name = "BOOL", num_args = 0..=1, default_missing_value = "true")]
        spice_no_clipboard: Option<bool>,

        /// SPICE image compression mode: auto, off, glz, lz, quic
        #[arg(long, value_name = "MODE", value_parser = ["auto", "off", "glz", "lz", "quic"])]
        spice_image_compression: Option<String>,

        /// SPICE proxy URL (e.g. http://proxy:3128)
        #[arg(long, value_name = "URL")]
        spice_proxy: Option<String>,

        /// SPICE shared folder (repeatable, format: NAME:PATH)
        #[arg(long, value_name = "NAME:PATH")]
        spice_shared_folder: Vec<String>,

        // --- MOSH-specific flags ---
        /// SSH port for MOSH initial handshake
        #[arg(long, value_name = "PORT")]
        mosh_ssh_port: Option<u16>,

        /// MOSH UDP port range (e.g. 60000:60010)
        #[arg(long, value_name = "RANGE")]
        mosh_port_range: Option<String>,

        /// Path to remote mosh-server binary
        #[arg(long, value_name = "PATH")]
        mosh_server_binary: Option<String>,

        /// MOSH prediction mode: adaptive (default), always, never
        #[arg(long, value_name = "MODE", value_parser = ["adaptive", "always", "never"])]
        mosh_predict: Option<String>,

        /// Custom MOSH client argument (repeatable)
        #[arg(long, value_name = "ARG")]
        mosh_custom_arg: Vec<String>,

        // --- Serial-specific wave-2 flags ---
        /// Serial data bits: 5, 6, 7, 8 (default)
        #[arg(long, value_name = "N", value_parser = ["5", "6", "7", "8"])]
        serial_data_bits: Option<String>,

        /// Serial stop bits: 1 (default), 2
        #[arg(long, value_name = "N", value_parser = ["1", "2"])]
        serial_stop_bits: Option<String>,

        /// Serial parity: none (default), odd, even
        #[arg(long, value_name = "MODE", value_parser = ["none", "odd", "even"])]
        serial_parity: Option<String>,

        /// Serial flow control: none (default), hardware, software
        #[arg(long, value_name = "MODE", value_parser = ["none", "hardware", "software"])]
        serial_flow_control: Option<String>,

        /// Custom serial client argument (repeatable)
        #[arg(long, value_name = "ARG")]
        serial_custom_arg: Vec<String>,
        // --- Terminal keyboard flags (SSH, Telnet, MOSH, Serial) ---
        /// What Backspace sends: automatic (default), backspace (^H), delete (^?)
        #[arg(long, value_name = "MODE", value_parser = ["automatic", "backspace", "delete"])]
        backspace_sends: Option<String>,
        /// What Delete sends: automatic (default, \e[3~), backspace (^H), delete (^?)
        #[arg(long, value_name = "MODE", value_parser = ["automatic", "backspace", "delete"])]
        delete_sends: Option<String>,
        /// List this SSH connection in the GUI's Jump Host pickers [default: true]
        #[arg(long, value_name = "BOOL")]
        offer_as_jump_host: Option<bool>,

        /// Environment label: production (prod), staging (stage), development
        /// (dev), inherit (take it from the group; clears the label) or any
        /// custom label up to 24 characters
        #[arg(long, value_name = "ENV")]
        environment: Option<String>,

        // --- RDP-specific flags ---
        /// How an external RDP window is sized: fit (default), fullscreen,
        /// custom (needs --rdp-resolution), or multimon
        #[arg(long, value_name = "MODE", value_parser = ["fit", "fullscreen", "custom", "multimon"])]
        rdp_display_mode: Option<String>,

        /// Fixed RDP resolution as WIDTHxHEIGHT, e.g. 2560x1440.
        /// Implies --rdp-display-mode custom
        #[arg(long, value_name = "WxH")]
        rdp_resolution: Option<String>,

        /// Explicit FreeRDP client binary for external RDP (e.g. sdl-freerdp3, xfreerdp3).
        /// Default: auto-detect. An unavailable choice falls back to auto-detection.
        #[arg(long, value_name = "NAME")]
        rdp_freerdp_client: Option<String>,

        // --- Web-specific flags ---
        /// Web browser mode: embedded (default on Linux), system, or custom
        #[arg(long, value_name = "MODE", value_parser = ["embedded", "system", "custom"])]
        browser_mode: Option<String>,

        /// Enable or disable JavaScript in the embedded WebView [default: true]
        #[arg(long, value_name = "BOOL", num_args = 0..=1, default_missing_value = "false")]
        javascript: Option<bool>,

        /// Custom user agent string for the embedded browser (max 512 chars)
        #[arg(long, value_name = "STRING")]
        user_agent: Option<String>,

        /// Accept invalid TLS certificates (self-signed, expired) in embedded browser [true/false]
        #[arg(long, value_name = "BOOL", num_args = 0..=1, default_missing_value = "true")]
        accept_invalid_certs: Option<bool>,

        /// Show the floating navigation toolbar in the embedded browser [default: true]
        #[arg(long, value_name = "BOOL", num_args = 0..=1, default_missing_value = "false")]
        web_toolbar: Option<bool>,

        /// Private/incognito mode (custom browser only). Bare flag enables;
        /// `false` disables
        #[arg(long, value_name = "BOOL", num_args = 0..=1, default_missing_value = "true")]
        private_mode: Option<bool>,

        /// Zoom level for the embedded browser (0.3–3.0, default: 1.0)
        #[arg(long, value_name = "FLOAT")]
        zoom_level: Option<f64>,

        /// Existing SOCKS5 proxy for a Web connection (host:port); an empty value
        /// removes it
        #[arg(long, value_name = "HOST:PORT")]
        socks_proxy: Option<String>,

        /// Username for a SOCKS5 proxy login; an empty value removes the login
        #[arg(long, value_name = "NAME")]
        socks_proxy_user: Option<String>,

        /// Secret global variable holding the SOCKS5 proxy password
        #[arg(long, value_name = "VARIABLE")]
        socks_proxy_password_var: Option<String>,

        /// Browser command for a Web connection in custom mode; an empty value
        /// removes it
        #[arg(long, value_name = "COMMAND")]
        browser: Option<String>,

        // --- Kubernetes-specific flags ---
        /// Kubeconfig file for a Kubernetes connection; an empty value goes
        /// back to the default ($KUBECONFIG, then ~/.kube/config)
        #[arg(long, value_name = "PATH")]
        kubeconfig: Option<String>,

        /// Kubernetes context; an empty value uses the current-context
        #[arg(long, value_name = "NAME")]
        context: Option<String>,

        /// Kubernetes namespace; an empty value uses the context's namespace
        #[arg(long, value_name = "NAME")]
        namespace: Option<String>,

        /// Pod to exec into (-H/--host sets it too for a Kubernetes connection)
        #[arg(long, value_name = "NAME")]
        pod: Option<String>,

        /// Container within the pod; an empty value removes it
        #[arg(long, value_name = "NAME")]
        container: Option<String>,

        /// Shell to start inside the container
        #[arg(long, value_name = "PATH", value_parser = ["/bin/sh", "/bin/bash", "/bin/ash", "/bin/zsh"])]
        shell: Option<String>,

        /// Temporary pod (kubectl run --rm) instead of exec. Bare flag enables;
        /// `false` goes back to exec into the pod. Enabling it cannot be
        /// combined with --pod, -H or --container
        #[arg(long, value_name = "BOOL", num_args = 0..=1, default_missing_value = "true")]
        busybox: Option<bool>,

        /// Image for the temporary pod; needs busybox mode
        #[arg(long, value_name = "IMAGE")]
        busybox_image: Option<String>,

        /// Additional kubectl argument (repeatable; appends), e.g.
        /// --k8s-custom-arg --request-timeout=30s
        #[arg(long, value_name = "ARG", allow_hyphen_values = true)]
        k8s_custom_arg: Vec<String>,

        /// Use HTTPS for a WinRM connection
        #[arg(long, value_name = "BOOL", num_args = 0..=1, default_missing_value = "true")]
        winrm_ssl: Option<bool>,

        /// Accept a self-signed HTTPS certificate when running scripts over WinRM
        #[arg(long, value_name = "BOOL", num_args = 0..=1, default_missing_value = "true")]
        winrm_accept_invalid_certs: Option<bool>,

        /// Output filter: pipe terminal output through this command
        /// (e.g. chromaterm, ccze). Pass an empty string to remove the filter.
        #[arg(long, value_name = "COMMAND")]
        postpend_command: Option<String>,

        /// Argument for the output filter. Repeat for several arguments,
        /// e.g. --postpend-arg --config --postpend-arg ~/.chromaterm.yml
        #[arg(long, value_name = "ARG")]
        postpend_arg: Vec<String>,

        /// Enable or disable the configured output filter without removing it.
        /// Bare --postpend-enabled enables; --postpend-enabled false disables.
        #[arg(long, value_name = "BOOL", num_args = 0..=1, default_missing_value = "true")]
        postpend_enabled: Option<bool>,

        /// SSH: answer sudo/su/doas password prompts with the connection password.
        /// Bare --elevated-enabled enables; --elevated-enabled false disables.
        #[arg(long, value_name = "BOOL", num_args = 0..=1, default_missing_value = "true")]
        elevated_enabled: Option<bool>,

        /// SSH: an anchored regex matching a privilege-escalation prompt.
        /// Repeat for several patterns; replaces the built-in set.
        #[arg(long, value_name = "REGEX")]
        elevated_prompt: Vec<String>,

        /// SSH: milliseconds to wait after an escalation prompt before answering
        #[arg(long, value_name = "MS")]
        elevated_delay: Option<u32>,
    },

    /// Collect a read-only device report across SSH connections
    #[cfg(feature = "client-launch")]
    #[command(about = "Run one read-only `show` command on multiple SSH \
                       connections and print the parsed rows as one table")]
    Report {
        /// Report to collect
        #[arg(value_enum)]
        kind: ReportKind,

        /// Target connection names, UUIDs or name prefixes (duplicates collapse)
        #[arg(value_name = "CONNECTION")]
        connections: Vec<String>,

        /// Choose targets by tag (used only when no names are given)
        #[arg(short, long)]
        tag: Option<String>,

        /// Choose targets by group name (used only when no names are given)
        #[arg(short, long)]
        group: Option<String>,

        /// Output format for the collected rows
        #[arg(long, value_enum)]
        format: Option<OutputFormat>,
    },

    /// Send Wake-on-LAN magic packet
    #[command(about = "Wake a sleeping machine using Wake-on-LAN")]
    Wol {
        /// Connection name or MAC address
        /// (format: AA:BB:CC:DD:EE:FF or AA-BB-CC-DD-EE-FF)
        target: String,

        /// Broadcast address (default: 255.255.255.255)
        #[arg(short, long, default_value = "255.255.255.255")]
        broadcast: String,

        /// UDP port (default: 9)
        #[arg(short, long, default_value = "9")]
        port: u16,
    },

    /// Manage command snippets
    #[command(subcommand, about = "Manage command snippets")]
    Snippet(SnippetCommands),

    /// Manage connection groups
    #[command(subcommand, about = "Manage connection groups")]
    Group(GroupCommands),

    /// Manage connection templates
    #[command(subcommand, about = "Manage connection templates")]
    Template(TemplateCommands),

    /// Run a local script: bash on SSH connections, PowerShell (.ps1) on WinRM ones.
    /// A .rsc session script is refused; run it from Run Local Script in the GUI.
    #[command(about = "Run a local script on SSH or WinRM connections")]
    RunScript {
        /// Path to the local script: bash for SSH connections, a .ps1 file for WinRM ones
        script: std::path::PathBuf,

        /// Connection name or UUID to run on (repeatable)
        #[arg(long = "on", value_name = "NAME|UUID")]
        connections: Vec<String>,

        /// Group name or UUID to run on, including subgroups (repeatable)
        #[arg(long = "group", value_name = "NAME|UUID")]
        groups: Vec<String>,

        /// Hosts to run on at once (1-64)
        #[arg(long, default_value_t = rustconn_core::remote_script::DEFAULT_PARALLEL)]
        parallel: usize,

        /// Time limit per host, in seconds
        #[arg(long, default_value_t = rustconn_core::remote_script::DEFAULT_HOST_TIMEOUT.as_secs())]
        timeout: u64,

        /// Do not ask for confirmation
        #[arg(short, long)]
        yes: bool,

        /// Ask once and use that password for every host set to ask at connect
        #[arg(long)]
        same_password: bool,

        /// Record a host key seen for the first time, on the target and on every
        /// jump host (StrictHostKeyChecking=accept-new); a changed key is still refused
        #[arg(long)]
        accept_new_host_keys: bool,

        /// `json` prints one JSON document with each host's exit code, stdout,
        /// stderr and timed_out instead of the output lines; the default prints
        /// the lines (`table` is the same)
        #[arg(short, long, value_enum)]
        format: Option<OutputFormat>,
    },

    /// Run one command on one SSH connection, without a script file. It is
    /// `run-script` for a one-line script: the same host key rules, `--yes`
    /// and saved-password handling.
    #[command(about = "Run one command on one SSH connection (non-interactive)")]
    RunCommand {
        /// Connection name or UUID to run on
        #[arg(value_name = "NAME|UUID")]
        name: String,

        /// The command, after `--`; the words are joined with spaces and run by
        /// bash on the host, so quote what the host's shell must see as one word
        #[arg(
            last = true,
            required = true,
            value_name = "COMMAND",
            allow_hyphen_values = true
        )]
        command: Vec<String>,

        /// Time limit, in seconds
        #[arg(long, default_value_t = rustconn_core::remote_script::DEFAULT_HOST_TIMEOUT.as_secs())]
        timeout: u64,

        /// Do not ask for confirmation
        #[arg(short, long)]
        yes: bool,

        /// Record a host key seen for the first time, on the target and on every
        /// jump host (StrictHostKeyChecking=accept-new); a changed key is still refused
        #[arg(long)]
        accept_new_host_keys: bool,

        /// `json` prints one JSON document with the exit code, stdout, stderr and
        /// timed_out instead of the output lines (the same document as run-script)
        #[arg(short, long, value_enum)]
        format: Option<OutputFormat>,
    },

    /// Manage connection clusters
    #[command(subcommand, about = "Manage connection clusters")]
    Cluster(ClusterCommands),

    /// Manage global variables
    #[command(subcommand, about = "Manage global variables")]
    Var(VariableCommands),

    /// Manage secret backends and credentials
    #[cfg(any(feature = "secret-management", feature = "keepass-verify"))]
    #[command(subcommand, about = "Manage secret backends and credentials")]
    Secret(SecretCommands),

    /// Manage smart folders
    #[command(
        subcommand,
        about = "Manage smart folders for dynamic connection grouping"
    )]
    SmartFolder(SmartFolderCommands),

    /// Manage dynamic folders
    #[command(
        subcommand,
        about = "Manage dynamic folders (script-generated connections)"
    )]
    DynamicFolder(DynamicFolderCommands),

    /// Manage session recordings
    #[command(subcommand, about = "Manage session recordings")]
    Recording(RecordingCommands),

    /// Duplicate a connection
    #[command(about = "Duplicate an existing connection")]
    Duplicate {
        /// Connection name or UUID to duplicate
        name: String,

        /// New name for the duplicated connection (default: "connection_name (copy)")
        #[arg(short, long, visible_alias = "name", conflicts_with = "range")]
        new_name: Option<String>,

        /// Create one copy per number, e.g. 'host[02-10]'. Quote it for the shell
        #[arg(long, value_name = "PATTERN")]
        range: Option<String>,

        /// Host range for --range, e.g. '10.0.0.[2-10]'. Optional when the
        /// source's host contains its name
        #[arg(long, value_name = "PATTERN", requires = "range")]
        host_range: Option<String>,
    },

    /// Open SFTP session for an SSH connection
    #[command(about = "Open SFTP file browser or CLI session for an SSH connection")]
    Sftp {
        /// Connection name or UUID
        name: String,

        /// Use sftp CLI instead of file manager
        #[arg(long)]
        cli: bool,

        /// Open SFTP via Midnight Commander (mc) in terminal
        #[arg(long)]
        mc: bool,
    },

    /// Show connection statistics
    #[command(about = "Show connection statistics")]
    Stats {
        /// Output format (table, json, csv)
        #[arg(short, long, value_enum)]
        format: Option<OutputFormat>,
    },

    /// Generate shell completions
    #[command(about = "Generate shell completion scripts")]
    Completions {
        /// Shell to generate completions for
        #[arg(value_enum)]
        shell: Shell,
    },

    /// Generate man page
    #[command(about = "Generate man page and write to stdout")]
    ManPage,

    /// Cloud Sync and inventory sync operations
    #[command(subcommand, about = "Cloud Sync operations and inventory sync")]
    Sync(SyncCommands),

    /// View and manage connection history
    #[command(subcommand, about = "View and manage connection history")]
    History(HistoryCommands),

    /// Pin a connection to favorites
    #[command(about = "Pin a connection to favorites")]
    Pin {
        /// Connection name or UUID
        name: String,
    },

    /// Unpin a connection from favorites
    #[command(about = "Unpin a connection from favorites")]
    Unpin {
        /// Connection name or UUID
        name: String,
    },

    /// Manage connection tags
    #[command(subcommand, about = "Manage connection tags")]
    Tag(TagCommands),

    /// Move a connection to a different group
    #[command(about = "Move a connection to a different group")]
    Move {
        /// Connection name or UUID
        name: String,

        /// Target group name (creates the group if missing)
        #[arg(short, long)]
        group: String,
    },

    /// Manage per-connection monitoring
    #[command(subcommand, about = "Manage per-connection monitoring")]
    Monitor(MonitorCommands),

    /// Manage optional media codecs
    #[command(subcommand, about = "Manage optional media codecs (H.264 for RDP GFX)")]
    Codec(CodecCommands),

    /// Bind a privileged UDP port and hand it to the GUI that asked for it
    #[command(hide = true)]
    TftpBind {
        /// Unix socket the GUI is listening on
        #[arg(long)]
        socket: PathBuf,

        /// Address to bind, e.g. 127.0.0.1:69
        #[arg(long)]
        addr: SocketAddr,
    },
}

/// Codec management subcommands.
///
/// Currently just the on-demand Cisco OpenH264 download, which is the only
/// library the RDP GFX H.264 loader accepts on a packaged install. The download
/// requires the user to accept Cisco's license, which is why it is an explicit
/// subcommand with a required opt-in flag rather than something that ever runs
/// automatically.
#[derive(Subcommand)]
pub enum CodecCommands {
    /// Download Cisco's official OpenH264 binary to enable H.264 in RDP GFX.
    ///
    /// Downloads the official binary from Cisco's CDN
    /// (ciscobinary.openh264.org) into the user cache. Cisco — not RustConn —
    /// provides this binary and holds the MPEG-LA patent licence for it; see
    /// <https://www.openh264.org/BINARY_LICENSE.txt>. The download runs only
    /// with `--accept-cisco-license`.
    #[command(
        name = "download-h264",
        about = "Download Cisco's OpenH264 binary to enable H.264 RDP GFX decoding"
    )]
    DownloadH264 {
        /// Accept Cisco's OpenH264 binary licence and download the binary.
        ///
        /// Required: without it the command prints what it would do and the
        /// licence URL, and downloads nothing.
        #[arg(long)]
        accept_cisco_license: bool,
    },
}

/// The device reports `report` knows how to collect.
///
/// Each is one read-only `show` command plus a local parser for its output;
/// the command strings live with the parsers in `commands/report.rs`.
#[cfg(feature = "client-launch")]
#[derive(Clone, Copy, Debug, ValueEnum)]
pub enum ReportKind {
    /// Device inventory from `show version`
    Inventory,
    /// CDP neighbours from `show cdp neighbors detail`
    Cdp,
    /// ARP table from `show ip arp`
    Arp,
    /// MAC address table from `show mac address-table`
    Mac,
    /// VLAN table from `show vlan`
    Vlan,
    /// Interface counters from `show interfaces`
    InterfaceStats,
    /// Route next-hop summary from `show ip route`
    NextHop,
    /// Raw EIGRP topology from `show ip eigrp topology`
    EigrpTopology,
    /// EIGRP successor summary from `show ip eigrp topology`
    EigrpSummary,
    /// Switchport/MAC/IP mapping from `show interface status` and friends
    Switchport,
    /// ARP table merged from several devices (one row per entry)
    MergedArp,
    /// Switches that know a MAC in a VLAN range
    MacsByVlan,
    /// Device documentation from a list of show commands
    DocumentDevice,
    /// AireOS WLC access-point detail
    AireosApDetail,
    /// AireOS WLC access-point summary
    AireosApSummary,
    /// AireOS WLC authorization lists
    AireosAuthList,
    /// AireOS WLC interface detail
    AireosInterfaceDetail,
    /// AireOS WLC mobility-group summary
    AireosMobilityGroup,
    /// AireOS WLC WLAN/remote-LAN/guest-LAN detail
    AireosWlanDetail,
    /// Cisco IOS BGP neighbours from `show ip bgp summary`
    CiscoBgp,
    /// Huawei VRP BGP peers from `display bgp peer`
    HuaweiBgp,
    /// Juniper Junos BGP peers from `show bgp summary`
    JuniperBgp,
}

/// Output format for the list command
#[derive(Clone, Copy, Debug, ValueEnum)]
pub enum OutputFormat {
    /// Display as formatted table
    Table,
    /// Output as JSON
    Json,
    /// Output as CSV
    Csv,
}

impl OutputFormat {
    /// Resolves the format a listing/show command should actually print, given
    /// what the user asked for on the command line.
    ///
    /// `requested` is `None` when no `--format` was given (the field defaulted)
    /// and `Some(fmt)` when the user passed `--format fmt` explicitly.
    ///
    /// Per clig.dev, "If stdin or stdout is not an interactive terminal, prefer
    /// structured output." That downgrade applies **only** to the defaulted
    /// case: a bare `rustconn-cli list` piped into a file emits JSON. An
    /// explicit `--format table` is honoured verbatim even when piped — the user
    /// asked for a table and a surprise JSON downgrade breaks `… | grep` and
    /// `… | column`. An explicit `--format json`/`--format csv` is likewise
    /// returned unchanged (they were never downgraded).
    #[must_use]
    pub(crate) fn effective(requested: Option<Self>) -> Self {
        match requested {
            // No --format given: default to table on a terminal, JSON off it.
            None => {
                if std::io::stdout().is_terminal() {
                    Self::Table
                } else {
                    Self::Json
                }
            }
            // --format given explicitly: honour it verbatim, pipe or not.
            Some(fmt) => fmt,
        }
    }
}

/// Export format options
#[derive(Clone, Copy, Debug, ValueEnum)]
pub enum ExportFormatArg {
    /// Ansible inventory format (INI or YAML)
    Ansible,
    /// OpenSSH config format
    SshConfig,
    /// Remmina connection files
    Remmina,
    /// Asbru-CM YAML format
    Asbru,
    /// Native `RustConn` format (.rcn)
    Native,
    /// Royal TS XML format (.rtsz)
    RoyalTs,
    /// MobaXterm session format (.mxtsessions)
    MobaXterm,
    /// CSV format (.csv)
    Csv,
    /// SecureCRT session format (.ini directory)
    #[value(name = "secure-crt", alias = "securecrt")]
    SecureCrt,
    /// Microsoft Remote Desktop file (.rdp) — RDP connections only
    #[value(name = "rdp-file", alias = "rdp")]
    RdpFile,
}

/// Import format options
#[derive(Clone, Copy, Debug, ValueEnum)]
pub enum ImportFormatArg {
    /// Ansible inventory format
    Ansible,
    /// OpenSSH config format
    SshConfig,
    /// Remmina connection files
    Remmina,
    /// Asbru-CM YAML format
    Asbru,
    /// Native `RustConn` format (.rcn)
    Native,
    /// Royal TS XML format (.rtsz)
    RoyalTs,
    /// MobaXterm session format (.mxtsessions)
    MobaXterm,
    /// Microsoft RDP file (.rdp)
    #[value(name = "rdp", alias = "rdp-file")]
    Rdp,
    /// Remote Desktop Manager JSON export
    #[value(name = "rdm", alias = "remote-desktop-manager")]
    Rdm,
    /// Virt-Viewer connection file (.vv)
    #[value(name = "virt-viewer", alias = "vv")]
    VirtViewer,
    /// Libvirt domain XML / GNOME Boxes
    #[value(name = "libvirt", alias = "gnome-boxes")]
    Libvirt,
    /// CSV format (.csv)
    Csv,
    /// PuTTY / KiTTY sessions from a Registry export (.reg)
    Putty,
    /// mRemoteNG connection file (confCons.xml)
    #[value(name = "mremoteng", alias = "m-remote-ng")]
    MRemoteNg,
    /// SecureCRT session format (.ini directory)
    #[value(name = "secure-crt", alias = "securecrt")]
    SecureCrt,
}

/// Snippet subcommands
#[derive(Subcommand)]
pub enum SnippetCommands {
    /// List all snippets
    #[command(about = "List all command snippets")]
    List {
        /// Output format
        #[arg(short, long, value_enum)]
        format: Option<OutputFormat>,

        /// Filter by category
        #[arg(short, long)]
        category: Option<String>,

        /// Filter by tag
        #[arg(short, long)]
        tag: Option<String>,
    },

    /// Show snippet details
    #[command(about = "Show snippet details and variables")]
    Show {
        /// Snippet name or ID
        name: String,
    },

    /// Add a new snippet
    #[command(about = "Add a new command snippet")]
    Add {
        /// Snippet name
        #[arg(short, long)]
        name: String,

        /// Command template (use ${var} for variables)
        #[arg(short, long)]
        command: String,

        /// Description
        #[arg(short, long)]
        description: Option<String>,

        /// Category
        #[arg(long)]
        category: Option<String>,

        /// Tags (comma-separated)
        #[arg(short, long)]
        tags: Option<String>,

        /// Ask for confirmation before running this snippet
        #[arg(long)]
        confirm: bool,
    },

    /// Edit an existing snippet
    #[command(about = "Edit an existing command snippet")]
    Edit {
        /// Snippet name or ID
        name: String,

        /// New name
        #[arg(long)]
        new_name: Option<String>,

        /// New command template (use ${var} for variables)
        #[arg(short, long)]
        command: Option<String>,

        /// New description
        #[arg(short, long)]
        description: Option<String>,

        /// New category
        #[arg(long)]
        category: Option<String>,

        /// New tags (comma-separated, replaces existing)
        #[arg(short, long)]
        tags: Option<String>,

        // `Option` so that omitting the flag leaves the current setting alone,
        // rather than an absent flag meaning "turn it off". `num_args(0..=1)` with
        // a missing value of `true` so that a bare `--confirm` works here exactly
        // as it does on `add`: the flag had the same name on both subcommands but
        // required a value on this one only, so the obvious spelling failed with
        // "a value is required". Kept as a `//` comment, not a doc comment — clap
        // renders doc comments as user-facing long help, and clap already appends
        // the possible values itself.
        /// Ask for confirmation before running this snippet
        #[arg(long, num_args = 0..=1, default_missing_value = "true")]
        confirm: Option<bool>,
    },

    /// Delete a snippet
    #[command(about = "Delete a command snippet")]
    Delete {
        /// Snippet name or ID
        name: String,
    },

    /// Execute a snippet with variable substitution
    #[command(about = "Show snippet command with variable substitution")]
    Run {
        /// Snippet name or ID
        name: String,

        /// Variable values (format: var=value, can be repeated)
        // Long form only: `-v` is the global `--verbose`.
        #[arg(long, value_parser = parse_key_val)]
        var: Vec<(String, String)>,

        /// Actually execute the command (default: just print)
        #[arg(short, long)]
        execute: bool,

        /// Skip the prompt for a snippet marked "confirm before running"
        #[arg(long)]
        force: bool,
    },
}

/// Group subcommands
#[derive(Subcommand)]
#[expect(
    clippy::large_enum_variant,
    reason = "Clap derives the parser from the fields themselves, so `Edit`'s one-per-flag \
              layout cannot be boxed away; the value is built once per process"
)]
pub enum GroupCommands {
    /// List all groups
    #[command(about = "List all connection groups")]
    List {
        /// Output format
        #[arg(short, long, value_enum)]
        format: Option<OutputFormat>,
    },

    /// Show group details
    #[command(about = "Show group details and connections")]
    Show {
        /// Group name or ID
        name: String,

        /// Output format (table, json, csv)
        #[arg(short, long, value_enum)]
        format: Option<OutputFormat>,
    },

    /// Create a new group
    #[command(about = "Create a new connection group")]
    Create {
        /// Group name
        #[arg(short, long)]
        name: String,

        /// Parent group name or ID
        #[arg(short, long)]
        parent: Option<String>,

        /// Description
        #[arg(short, long)]
        description: Option<String>,

        /// Custom icon: an emoji ("🏢"), an icon theme name
        /// ("starred-symbolic") or a bundled Font Awesome brand
        /// ("fa-brands-ubuntu-symbolic", fa-brands-NAME-symbolic)
        #[arg(long)]
        icon: Option<String>,

        /// Whether the GUI's Jump Host pickers list this group's SSH
        /// connections: true, false, or inherit from the parent [default: inherit]
        #[arg(long, value_name = "CHOICE", value_parser = ["true", "false", "inherit"])]
        offer_as_jump_host: Option<String>,

        /// Environment label for the group and everything beneath it that sets
        /// none: production (prod), staging (stage), development (dev),
        /// inherit (clears the label) or a custom label up to 24 characters
        #[arg(long, value_name = "ENV")]
        environment: Option<String>,
    },

    /// Delete a group. Without --cascade its connections become ungrouped and
    /// its child groups move to its parent; the group goes to the trash.
    #[command(
        about = "Delete a connection group",
        long_about = "Delete a connection group. Without --cascade its connections become \
                      ungrouped and its child groups move to its parent; the group goes to \
                      the trash"
    )]
    Delete {
        /// Group name or ID
        name: String,
        /// Also delete every descendant group and every connection in them;
        /// all of it goes to the trash. Asks for confirmation unless --force
        #[arg(long)]
        cascade: bool,
        /// Skip the --cascade confirmation prompt
        #[arg(short, long, requires = "cascade")]
        force: bool,
    },

    /// Add a connection to a group
    #[command(about = "Add a connection to a group")]
    AddConnection {
        /// Group name or ID
        #[arg(short, long)]
        group: String,

        /// Connection name or ID
        #[arg(short, long)]
        connection: String,
    },

    /// Remove a connection from a group
    #[command(about = "Remove a connection from a group")]
    RemoveConnection {
        /// Group name or ID
        #[arg(short, long)]
        group: String,

        /// Connection name or ID
        #[arg(short, long)]
        connection: String,
    },

    /// Edit group SSH inheritance settings
    #[command(about = "Edit group properties (name, icon, parent, SSH inheritance)")]
    Edit {
        /// Group name or ID
        name: String,

        /// New name for the group
        #[arg(long)]
        new_name: Option<String>,

        /// New parent group name or ID (use "none" to move to root)
        #[arg(long)]
        parent: Option<String>,

        /// Description
        #[arg(long)]
        description: Option<String>,

        /// Custom icon: an emoji, an icon theme name or a bundled Font
        /// Awesome brand (fa-brands-NAME-symbolic); an empty value clears it
        #[arg(long)]
        icon: Option<String>,

        /// SSH key path for inheritance by child connections (local-only)
        #[arg(long)]
        ssh_key_path: Option<String>,

        /// SSH authentication method (password, publickey, agent,
        /// keyboard-interactive, security-key)
        #[arg(long)]
        ssh_auth_method: Option<String>,

        /// SSH ProxyJump host for inheritance
        #[arg(long)]
        ssh_proxy_jump: Option<String>,

        /// SSH agent socket override for inheritance (local-only)
        #[arg(long)]
        ssh_agent_socket: Option<String>,

        /// Whether the GUI's Jump Host pickers list this group's SSH
        /// connections: true, false, or inherit from the parent group. The
        /// nearest group that sets it decides; a connection's own
        /// --offer-as-jump-host false still hides it
        #[arg(long, value_name = "CHOICE", value_parser = ["true", "false", "inherit"])]
        offer_as_jump_host: Option<String>,

        /// Environment label for the group and everything beneath it that sets
        /// none: production (prod), staging (stage), development (dev),
        /// inherit (clears the label) or a custom label up to 24 characters
        #[arg(long, value_name = "ENV")]
        environment: Option<String>,

        /// KeePass database (.kdbx) for the vault passwords of this group and
        /// the connections under it that set none of their own (local-only,
        /// never synced). An empty string clears it
        #[arg(long, value_name = "PATH")]
        kdbx_path: Option<String>,

        /// Add an expect rule (JSON: {"pattern":"...","response":"...","priority":0,"timeout_ms":0,"one_shot":true})
        /// Can be specified multiple times
        #[arg(long, value_name = "JSON")]
        add_expect_rule: Vec<String>,

        /// Remove all existing expect rules before adding new ones
        #[arg(long)]
        clear_expect_rules: bool,

        /// Add a post-login script command. Can be specified multiple times
        #[arg(long, value_name = "COMMAND")]
        add_post_login_script: Vec<String>,

        /// Remove all existing post-login scripts before adding new ones
        #[arg(long)]
        clear_post_login_scripts: bool,
        /// Expected text of the device's username prompt for automatic login,
        /// inherited by connections (empty string clears it)
        #[arg(long, value_name = "TEXT")]
        username_prompt: Option<String>,
        /// Expected text of the device's password prompt for automatic login,
        /// inherited by connections (empty string clears it)
        #[arg(long, value_name = "TEXT")]
        password_prompt: Option<String>,
    },
}

/// Template subcommands
#[derive(Subcommand)]
pub enum TemplateCommands {
    /// List all templates
    #[command(about = "List all connection templates")]
    List {
        /// Output format
        #[arg(short, long, value_enum)]
        format: Option<OutputFormat>,

        /// Filter by protocol (ssh, rdp, vnc, spice)
        #[arg(short, long)]
        protocol: Option<String>,
    },

    /// Show template details
    #[command(about = "Show template details")]
    Show {
        /// Template name or ID
        name: String,
    },

    /// Create a new template
    #[command(about = "Create a new connection template")]
    Create {
        /// Template name
        #[arg(short, long)]
        name: String,

        /// Protocol type (ssh, rdp, vnc, spice)
        #[arg(short = 'P', long, default_value = "ssh")]
        protocol: String,

        /// Default host
        #[arg(short = 'H', long)]
        host: Option<String>,

        /// Default port
        #[arg(short, long)]
        port: Option<u16>,

        /// Default username
        #[arg(short, long)]
        user: Option<String>,

        /// Description
        #[arg(short, long)]
        description: Option<String>,
    },

    /// Edit an existing template
    #[command(about = "Edit an existing connection template")]
    Edit {
        /// Template name or ID
        name: String,

        /// New name
        #[arg(long)]
        new_name: Option<String>,

        /// New default host
        #[arg(short = 'H', long)]
        host: Option<String>,

        /// New default port
        #[arg(short, long)]
        port: Option<u16>,

        /// New default username
        #[arg(short, long)]
        user: Option<String>,

        /// New description
        #[arg(short, long)]
        description: Option<String>,
    },

    /// Delete a template
    #[command(about = "Delete a connection template")]
    Delete {
        /// Template name or ID
        name: String,
    },

    /// Create a connection from a template
    #[command(about = "Create a new connection from a template")]
    Apply {
        /// Template name or ID
        template: String,

        /// Name for the new connection
        #[arg(short, long)]
        name: Option<String>,

        /// Override host
        #[arg(short = 'H', long)]
        host: Option<String>,

        /// Override port
        #[arg(short, long)]
        port: Option<u16>,

        /// Override username
        #[arg(short, long)]
        user: Option<String>,
    },
}

/// Cluster subcommands
#[derive(Subcommand)]
pub enum ClusterCommands {
    /// List all clusters
    #[command(about = "List all connection clusters")]
    List {
        /// Output format
        #[arg(short, long, value_enum)]
        format: Option<OutputFormat>,
    },

    /// Show cluster details
    #[command(about = "Show cluster details and connections")]
    Show {
        /// Cluster name or ID
        name: String,
    },

    /// Create a new cluster
    #[command(about = "Create a new connection cluster")]
    Create {
        /// Cluster name
        #[arg(short, long)]
        name: String,

        /// Connection names or IDs to include (comma-separated)
        #[arg(short, long)]
        connections: Option<String>,

        /// Deprecated no-op since 0.14.8 (accepted for script compatibility)
        #[arg(short, long, hide = true)]
        broadcast: bool,
    },

    /// Edit a cluster (rename)
    #[command(about = "Rename a cluster")]
    Edit {
        /// Cluster name or ID
        name: String,

        /// New name
        #[arg(long)]
        new_name: Option<String>,

        /// Deprecated no-op since 0.14.8 (accepted for script compatibility)
        #[arg(short, long, hide = true)]
        broadcast: Option<bool>,
    },

    /// Delete a cluster
    #[command(about = "Delete a connection cluster")]
    Delete {
        /// Cluster name or ID
        name: String,
    },

    /// Add a connection to a cluster
    #[command(about = "Add a connection to a cluster")]
    AddConnection {
        /// Cluster name or ID
        #[arg(short = 'C', long)]
        cluster: String,

        /// Connection name or ID
        #[arg(short, long)]
        connection: String,
    },

    /// Remove a connection from a cluster
    #[command(about = "Remove a connection from a cluster")]
    RemoveConnection {
        /// Cluster name or ID
        #[arg(short = 'C', long)]
        cluster: String,

        /// Connection name or ID
        #[arg(short, long)]
        connection: String,
    },
}

/// Variable subcommands
#[derive(Subcommand)]
pub enum VariableCommands {
    /// List all global variables
    #[command(about = "List all global variables")]
    List {
        /// Output format
        #[arg(short, long, value_enum)]
        format: Option<OutputFormat>,
    },

    /// Show variable details
    #[command(about = "Show variable value")]
    Show {
        /// Variable name
        name: String,
    },

    /// Set a global variable
    #[command(about = "Set a global variable value")]
    Set {
        /// Variable name
        name: String,

        /// Variable value
        value: String,

        /// Mark as secret (value will be masked in output)
        #[arg(short, long)]
        secret: bool,

        /// Description
        #[arg(short, long)]
        description: Option<String>,
    },

    /// Delete a global variable
    #[command(about = "Delete a global variable")]
    Delete {
        /// Variable name
        name: String,
    },
}

/// Secret backend subcommands
#[cfg(any(feature = "secret-management", feature = "keepass-verify"))]
#[derive(Subcommand)]
pub enum SecretCommands {
    /// Show available secret backends and their status
    #[cfg(feature = "secret-management")]
    #[command(about = "Show available secret backends and their status")]
    Status,

    /// Get password for a connection from secret backend
    #[cfg(feature = "secret-management")]
    #[command(about = "Get password for a connection from secret backend")]
    Get {
        /// Connection name or ID
        connection: String,

        /// Secret backend to use (keyring/libsecret, keepass/keepassxc,
        /// bitwarden/bw, 1password/op, passbolt, pass, proton-pass,
        /// encrypted-file/file, portable/portable-file)
        #[arg(short, long)]
        backend: Option<String>,
    },

    /// Store password for a connection in secret backend
    #[cfg(feature = "secret-management")]
    #[command(about = "Store password for a connection in secret backend")]
    Set {
        /// Connection name or ID
        connection: String,

        /// Username (optional, uses connection username if not specified)
        #[arg(short, long)]
        user: Option<String>,

        /// Password via argument (DEPRECATED: visible in /proc/cmdline;
        /// prefer --password-stdin or interactive prompt)
        #[arg(short, long, conflicts_with = "password_stdin")]
        password: Option<String>,

        /// Read password from stdin (one line, no trailing newline required).
        /// Safer than --password because the value never appears in process
        /// listings. Example: echo "s3cret" | rustconn-cli secret set myhost --password-stdin
        #[arg(long, conflicts_with = "password")]
        password_stdin: bool,

        /// Secret backend to use (keyring/libsecret, keepass/keepassxc,
        /// bitwarden/bw, 1password/op, passbolt, pass, proton-pass,
        /// encrypted-file/file, portable/portable-file)
        #[arg(short, long)]
        backend: Option<String>,
    },

    /// Delete password for a connection from secret backend
    #[cfg(feature = "secret-management")]
    #[command(about = "Delete password for a connection from secret backend")]
    Delete {
        /// Connection name or ID
        connection: String,

        /// Secret backend to use (keyring/libsecret, keepass/keepassxc,
        /// bitwarden/bw, 1password/op, passbolt, pass, proton-pass,
        /// encrypted-file/file, portable/portable-file)
        #[arg(short, long)]
        backend: Option<String>,
    },

    /// Verify KeePass database credentials
    #[command(about = "Verify KeePass database credentials")]
    VerifyKeepass {
        /// Path to KDBX file
        #[arg(short, long)]
        database: PathBuf,

        /// Path to key file (optional)
        #[arg(short, long)]
        key_file: Option<PathBuf>,

        /// YubiKey Challenge-Response slot for unlocking, as `slot[:serial]`
        /// (e.g. `2` or `2:12345678`). Composes with a password and/or key file.
        /// Touch the key when it blinks.
        #[arg(short = 'y', long)]
        yubikey: Option<String>,
    },
}

/// Smart folder subcommands
#[derive(Subcommand)]
pub enum SmartFolderCommands {
    /// List all smart folders
    #[command(about = "List all smart folders")]
    List {
        /// Output format
        #[arg(short, long, value_enum)]
        format: Option<OutputFormat>,
    },

    /// Show connections matching a smart folder
    #[command(about = "Show connections matching a smart folder's filters")]
    Show {
        /// Smart folder name or ID
        name: String,
    },

    /// Create a new smart folder
    #[command(about = "Create a new smart folder with filter criteria")]
    Create {
        /// Smart folder name
        #[arg(short, long)]
        name: String,

        /// Custom icon (emoji, e.g. "🚀")
        #[arg(short, long)]
        icon: Option<String>,

        /// Filter by protocol (ssh, rdp, vnc, etc.)
        #[arg(short, long)]
        protocol: Option<String>,

        /// Filter by host glob pattern (e.g. "*.prod.*")
        #[arg(short = 'H', long)]
        host_pattern: Option<String>,

        /// Filter by tags (comma-separated)
        #[arg(short, long)]
        tags: Option<String>,
    },

    /// Edit an existing smart folder
    #[command(about = "Edit a smart folder's filters")]
    Edit {
        /// Smart folder name or ID
        name: String,

        /// New name
        #[arg(long)]
        new_name: Option<String>,

        /// New icon (emoji; use "none" to clear)
        #[arg(short, long)]
        icon: Option<String>,

        /// New protocol filter (ssh, rdp, vnc, etc.; use "none" to clear)
        #[arg(short, long)]
        protocol: Option<String>,

        /// New host glob pattern (use "none" to clear)
        #[arg(short = 'H', long)]
        host_pattern: Option<String>,

        /// New tags (comma-separated, replaces existing; use "none" to clear)
        #[arg(short, long)]
        tags: Option<String>,
    },

    /// Delete a smart folder
    #[command(about = "Delete a smart folder")]
    Delete {
        /// Smart folder name or ID
        name: String,
    },
}

/// Dynamic folder subcommands
#[derive(Subcommand)]
pub enum DynamicFolderCommands {
    /// List groups with dynamic folder configuration
    #[command(about = "List groups with dynamic folder configuration")]
    List {
        /// Output format
        #[arg(short, long, value_enum)]
        format: Option<OutputFormat>,
    },

    /// Refresh a dynamic folder (execute its script)
    #[command(about = "Execute the dynamic folder script and update connections")]
    Refresh {
        /// Group name or ID containing the dynamic folder
        name: String,
    },

    /// Show dynamic folder configuration for a group
    #[command(about = "Show dynamic folder configuration and generated connections")]
    Show {
        /// Group name or ID
        name: String,
    },

    /// Set (create or update) a dynamic folder on a group
    #[command(about = "Configure a dynamic folder script, or a Proxmox VE host, on a group")]
    Set {
        /// Group name or ID
        name: String,

        /// Shell script to execute (run via sh -c)
        #[arg(short, long, required_unless_present = "proxmox_host")]
        script: Option<String>,

        /// List the VMs and containers of this Proxmox VE host instead of
        /// running a script; the folder's key or password is used to log in
        #[arg(long, conflicts_with_all = ["script", "workdir"])]
        proxmox_host: Option<String>,

        /// SSH port of the Proxmox host
        #[arg(long, default_value = "22", requires = "proxmox_host")]
        proxmox_port: u16,

        /// SSH user on the Proxmox host: root, or a user that may use sudo
        #[arg(long, default_value = "root", requires = "proxmox_host")]
        proxmox_user: String,

        /// Do not open VMs over SSH through the Proxmox host; try them only
        /// directly from this computer
        #[arg(long, requires = "proxmox_host")]
        proxmox_no_jump: bool,

        /// Do not fall back to a VM's serial console (qm terminal) when it
        /// has no SSH route
        #[arg(long, requires = "proxmox_host")]
        proxmox_no_serial: bool,

        /// Working directory for the script
        #[arg(short, long)]
        workdir: Option<String>,

        /// Script timeout in seconds (default: 30)
        #[arg(short, long, default_value = "30")]
        timeout: u64,

        /// Auto-refresh interval in seconds (0 = manual only)
        #[arg(short, long, default_value = "0")]
        refresh_interval: u64,
    },

    /// Remove dynamic folder configuration from a group
    #[command(about = "Remove dynamic folder configuration from a group")]
    Remove {
        /// Group name or ID
        name: String,
    },
}

/// Recording subcommands
#[derive(Subcommand)]
pub enum RecordingCommands {
    /// List all recordings with metadata
    #[command(about = "List all recordings with metadata")]
    List {
        /// Output format
        #[arg(long, value_enum)]
        format: Option<OutputFormat>,
    },

    /// Delete a recording by name
    #[command(about = "Delete a recording by name")]
    Delete {
        /// Recording display name or connection name
        name: String,

        /// Skip confirmation prompt
        #[arg(long)]
        force: bool,
    },

    /// Import external scriptreplay files
    #[command(about = "Import external scriptreplay files")]
    Import {
        /// Path to the data file
        data_file: PathBuf,

        /// Path to the timing file
        timing_file: PathBuf,
    },
}

/// Sync subcommands (Cloud Sync + inventory sync)
#[derive(Subcommand)]
pub enum SyncCommands {
    /// Show Cloud Sync status (sync directory, device name, per-group status)
    #[command(about = "Show Cloud Sync status")]
    Status,

    /// List all synced groups with mode and last sync time
    #[command(about = "List all synced groups")]
    List {
        /// Output format
        #[arg(short, long, value_enum)]
        format: Option<OutputFormat>,
    },

    /// Export a Master group to its sync file
    #[command(about = "Export a Master group to its cloud sync file")]
    Export {
        /// Group name or ID to export
        group: String,
    },

    /// Import a .rcn sync file
    #[command(about = "Import a .rcn cloud sync file")]
    Import {
        /// Path to the .rcn file
        file: String,
    },

    /// Export all Master groups and import all Import groups
    #[command(about = "Sync now: export all Master groups, import all Import groups")]
    Now,

    /// Sync connections from a dynamic inventory source (JSON/YAML)
    #[command(about = "Sync connections from a dynamic inventory source (JSON/YAML)")]
    Inventory {
        /// Path to inventory file (JSON or YAML)
        file: PathBuf,

        /// Source identifier for tagging (e.g. "netbox", "ansible")
        #[arg(short, long)]
        source: String,

        /// Remove connections from this source that are no longer in the inventory
        #[arg(long)]
        remove_stale: bool,

        /// Dry run — show what would change without modifying anything
        #[arg(long)]
        dry_run: bool,
    },
}

/// History subcommands
#[derive(Subcommand)]
pub enum HistoryCommands {
    /// List recent connection history
    #[command(about = "List recent connection history entries")]
    List {
        /// Output format
        #[arg(short, long, value_enum)]
        format: Option<OutputFormat>,

        /// Maximum number of entries to show
        #[arg(short, long, default_value = "20")]
        limit: usize,

        /// Filter by connection name
        #[arg(short, long)]
        connection: Option<String>,
    },

    /// Show details of a specific history entry
    #[command(about = "Show details of a specific history entry")]
    Show {
        /// History entry ID (UUID)
        id: String,
    },

    /// Clear all connection history
    #[command(about = "Clear all connection history")]
    Clear {
        /// Skip confirmation prompt
        #[arg(short, long)]
        force: bool,
    },
}

/// Tag subcommands
#[derive(Subcommand)]
pub enum TagCommands {
    /// List all tags used across connections
    #[command(about = "List all tags used across connections")]
    List {
        /// Output format
        #[arg(short, long, value_enum)]
        format: Option<OutputFormat>,
    },

    /// Add a tag to a connection
    #[command(about = "Add a tag to a connection")]
    Add {
        /// Connection name or UUID, as for pin, move and show
        #[arg(
            value_name = "CONNECTION",
            required_unless_present = "connection",
            conflicts_with = "connection"
        )]
        target: Option<String>,

        /// Connection name or UUID (same as the positional argument)
        #[arg(short, long)]
        connection: Option<String>,

        /// Tag to add
        #[arg(short, long)]
        tag: String,
    },

    /// Remove a tag from a connection
    #[command(about = "Remove a tag from a connection")]
    Remove {
        /// Connection name or UUID, as for pin, move and show
        #[arg(
            value_name = "CONNECTION",
            required_unless_present = "connection",
            conflicts_with = "connection"
        )]
        target: Option<String>,

        /// Connection name or UUID (same as the positional argument)
        #[arg(short, long)]
        connection: Option<String>,

        /// Tag to remove
        #[arg(short, long)]
        tag: String,
    },
}

/// Monitor subcommands
#[derive(Subcommand)]
pub enum MonitorCommands {
    /// Enable monitoring for a connection
    #[command(about = "Enable per-connection monitoring")]
    Enable {
        /// Connection name or UUID
        name: String,

        /// Polling interval in seconds (overrides global setting)
        #[arg(short, long)]
        interval: Option<u8>,
    },

    /// Disable monitoring for a connection
    #[command(about = "Disable per-connection monitoring")]
    Disable {
        /// Connection name or UUID
        name: String,
    },

    /// Show the effective monitoring configuration for a connection (not live metrics)
    #[command(about = "Show the effective monitoring configuration (not live metrics)")]
    Metrics {
        /// Connection name or UUID
        name: String,

        /// Output format
        #[arg(short, long, value_enum)]
        format: Option<OutputFormat>,
    },

    /// Make connections follow the global monitoring setting again
    #[command(
        about = "Remove the per-connection monitoring on/off override (keeps a custom interval)"
    )]
    Reset {
        /// Connection name or UUID
        #[arg(required_unless_present = "all", conflicts_with = "all")]
        name: Option<String>,

        /// Reset every connection
        #[arg(long)]
        all: bool,
    },
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory;

    use super::Cli;

    /// Catches duplicate short/long flags (e.g. a subcommand `-c` shadowing the
    /// global `--config`), which otherwise panic only when completions are built.
    #[test]
    fn command_definition_is_valid() {
        // The command tree is deep enough to overflow the 2 MiB default test
        // thread stack in a debug build; the main thread has 8 MiB.
        std::thread::Builder::new()
            .stack_size(16 * 1024 * 1024)
            .spawn(|| Cli::command().debug_assert())
            .expect("spawn test thread")
            .join()
            .expect("command definition is valid");
    }
}
