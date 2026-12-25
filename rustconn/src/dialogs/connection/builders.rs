//! Connection dialog data collection and building.
//!
//! This module contains `ConnectionDialogData` — a struct that collects references

// OCI Bastion has target_id and target_ip fields which are semantically different
#![allow(
    clippy::similar_names,
    reason = "module-wide override for legacy code; refactored case by case"
)]
//! to all dialog widgets and provides `validate()` and `build_connection()` methods
//! to produce a `ConnectionDialogResult` from the current widget state.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;

use adw::prelude::*;
use gtk4::prelude::*;
use gtk4::{CheckButton, ColorDialogButton, DropDown, Entry, SpinButton, TextView};
use libadwaita as adw;
use rustconn_core::activity_monitor::{ActivityMonitorConfig, MonitorMode};
use rustconn_core::automation::{ConnectionTask, ExpectRule, TaskCondition};
use rustconn_core::models::{
    AwsSsmConfig, AzureBastionConfig, AzureSshConfig, BackspaceSends, BoundaryConfig,
    CloudflareAccessConfig, CommandMacro, Connection, ConnectionThemeOverride, CustomProperty,
    DeleteSends, GcpIapConfig, GenericZeroTrustConfig, HighlightRule, HoopDevConfig,
    OciBastionConfig, PasswordSource, ProtocolConfig, RdpAudioMode, RdpClientMode,
    RdpClipboardDirection, RdpConfig, RdpDisplayMode, RdpPerformanceMode, Resolution,
    ScaleOverride, SharedFolder, SpiceConfig, SpiceImageCompression, SshAuthMethod, SshConfig,
    SshKeySource, TailscaleSshConfig, TeleportConfig, VncClientMode, VncConfig, VncDesktopSize,
    VncPerformanceMode, ZeroTrustConfig, ZeroTrustProvider, ZeroTrustProviderConfig,
};
use rustconn_core::session::LogConfig;
use rustconn_core::variables::Variable;
use rustconn_core::wol::{DEFAULT_BROADCAST_ADDRESS, MacAddress, WolConfig};
use uuid::Uuid;

use super::logging_tab;
use crate::i18n::i18n;

/// Reads an entry, returning `None` for blank input.
///
/// Used for optional string fields where "the user left it alone" and "the user
/// typed spaces" must both persist as absent rather than as an empty string.
fn non_empty_text(entry: &Entry) -> Option<String> {
    let text = entry.text().trim().to_string();
    if text.is_empty() { None } else { Some(text) }
}

/// The Unix socket a SPICE connection saves from the editor's switch and path
/// entry: `None` unless the switch is on and the path is not blank. A socket
/// connection saves no Jump Host, so the fallback editor reads this too.
pub(super) fn spice_unix_socket_path(switch_on: bool, path_text: &str) -> Option<PathBuf> {
    let path = path_text.trim();
    (switch_on && !path.is_empty()).then(|| PathBuf::from(path))
}

/// Widget name that marks an SPA key row whose key is in the vault (F-08). An
/// empty marked row means "keep the stored key".
// shortcut: a widget name instead of a dialog field keeps the change to this
// file and `populate.rs`; replace with a field if more state is needed.
pub(super) const SPA_KEY_IN_VAULT: &str = "spa-key-in-vault";

/// True when the row has a typed key, or is marked as holding one in the vault.
fn spa_key_present(entry: &adw::PasswordEntryRow) -> bool {
    !entry.text().is_empty() || entry.widget_name() == SPA_KEY_IN_VAULT
}

pub(super) struct ConnectionDialogData<'a> {
    pub name_entry: &'a Entry,
    pub icon_entry: &'a Entry,
    pub description_view: &'a TextView,
    pub host_entry: &'a Entry,
    pub port_spin: &'a SpinButton,
    pub username_entry: &'a Entry,
    pub domain_entry: &'a Entry,
    pub tags_entry: &'a Entry,
    pub protocol_dropdown: &'a DropDown,
    pub password_source_dropdown: &'a DropDown,
    pub password_entry: &'a adw::PasswordEntryRow,
    pub variable_dropdown: &'a DropDown,
    pub group_dropdown: &'a DropDown,
    pub groups_data: &'a Rc<RefCell<Vec<(Option<Uuid>, String)>>>,
    pub ssh_auth_dropdown: &'a DropDown,
    pub ssh_key_source_dropdown: &'a DropDown,
    pub ssh_key_entry: &'a Entry,
    pub ssh_agent_key_dropdown: &'a DropDown,
    pub ssh_agent_keys: &'a Rc<RefCell<Vec<rustconn_core::ssh_agent::AgentKey>>>,
    pub ssh_proxy_entry: &'a Entry,
    pub ssh_proxy_command_entry: &'a Entry,
    pub ssh_identities_only: &'a CheckButton,
    pub ssh_control_master: &'a CheckButton,
    pub ssh_agent_forwarding: &'a CheckButton,
    pub ssh_waypipe: &'a CheckButton,
    pub ssh_x11_forwarding: &'a CheckButton,
    pub ssh_compression: &'a CheckButton,
    pub ssh_verbose: &'a CheckButton,
    pub ssh_mptcp: &'a CheckButton,
    pub ssh_startup_entry: &'a Entry,
    pub ssh_options_entry: &'a Entry,
    pub ssh_backspace_dropdown: &'a DropDown,
    pub ssh_delete_dropdown: &'a DropDown,
    /// Erase modes the edited connection was loaded with, used for SFTP only —
    /// see `ConnectionDialog::sftp_erase_modes` (issue #271).
    pub sftp_erase_modes: &'a Rc<Cell<(BackspaceSends, DeleteSends)>>,
    pub ssh_agent_socket_entry: &'a adw::EntryRow,
    pub ssh_pkcs11_entry: &'a adw::EntryRow,
    pub ssh_remote_path_entry: &'a adw::EntryRow,
    pub ssh_keep_alive_interval: &'a adw::SpinRow,
    pub ssh_keep_alive_count_max: &'a adw::SpinRow,
    pub ssh_elevated_switch: &'a adw::SwitchRow,
    pub ssh_elevated_prompts_view: &'a TextView,
    pub ssh_elevated_delay_spin: &'a adw::SpinRow,
    pub ssh_port_forwards: &'a Rc<RefCell<Vec<rustconn_core::models::PortForward>>>,
    pub rdp_client_mode_dropdown: &'a DropDown,
    pub rdp_performance_mode_dropdown: &'a DropDown,
    pub rdp_display_mode_dropdown: &'a DropDown,
    pub rdp_width_spin: &'a SpinButton,
    pub rdp_height_spin: &'a SpinButton,
    pub rdp_color_dropdown: &'a DropDown,
    pub rdp_scale_override_dropdown: &'a DropDown,
    pub rdp_audio_mode_dropdown: &'a DropDown,
    pub rdp_server_os_dropdown: &'a DropDown,
    pub rdp_printer_check: &'a adw::SwitchRow,
    pub rdp_gateway_entry: &'a Entry,
    pub rdp_gateway_port_spin: &'a SpinButton,
    pub rdp_gateway_username_entry: &'a Entry,
    pub rdp_disable_nla_check: &'a adw::SwitchRow,
    pub rdp_security_layer_dropdown: &'a DropDown,
    pub rdp_freerdp_client_dropdown: &'a DropDown,
    pub rdp_tls_security_level_spin: &'a SpinButton,
    pub rdp_ignore_certificate_check: &'a adw::SwitchRow,
    pub rdp_clipboard_row: &'a adw::ComboRow,
    pub rdp_show_local_cursor_check: &'a adw::SwitchRow,
    pub rdp_floating_toolbar_check: &'a adw::SwitchRow,
    pub rdp_jiggler_check: &'a adw::SwitchRow,
    pub rdp_jiggler_interval_spin: &'a SpinButton,
    pub rdp_autotype_delay_spin: &'a SpinButton,
    pub rdp_autotype_initial_delay_spin: &'a SpinButton,
    pub rdp_dynamic_resolution_check: &'a adw::SwitchRow,
    pub rdp_smart_sizing_check: &'a adw::SwitchRow,
    pub rdp_reconnect_on_resize_check: &'a adw::SwitchRow,
    pub rdp_mptcp_check: &'a adw::SwitchRow,
    pub rdp_fido2_check: &'a adw::SwitchRow,
    pub rdp_admin_session_check: &'a adw::SwitchRow,
    pub rdp_view_only_check: &'a adw::SwitchRow,
    pub rdp_microphone_check: &'a adw::SwitchRow,
    pub rdp_smartcard_check: &'a adw::SwitchRow,
    pub rdp_load_balance_entry: &'a Entry,
    pub rdp_auto_reconnect_check: &'a adw::SwitchRow,
    pub rdp_keyboard_hook_dropdown: &'a DropDown,
    pub rdp_monitors_entry: &'a Entry,
    pub rdp_kerberos_check: &'a adw::SwitchRow,
    pub rdp_kdc_address_entry: &'a adw::EntryRow,
    pub rdp_jump_host_dropdown: &'a DropDown,
    pub rdp_connections_data: &'a Rc<RefCell<Vec<(Option<Uuid>, String)>>>,
    pub rdp_freerdp_clients_data: &'a Rc<RefCell<Vec<String>>>,
    pub rdp_shared_folders: &'a Rc<RefCell<Vec<SharedFolder>>>,
    pub rdp_custom_args_entry: &'a Entry,
    pub rdp_keyboard_layout_dropdown: &'a DropDown,
    pub rdp_remote_app_program_entry: &'a Entry,
    pub rdp_remote_app_args_entry: &'a Entry,
    pub rdp_remote_app_name_entry: &'a Entry,
    pub rdp_graphics_mode_dropdown: &'a DropDown,
    pub vnc_client_mode_dropdown: &'a DropDown,
    pub vnc_viewer_dropdown: &'a DropDown,
    pub vnc_performance_mode_dropdown: &'a DropDown,
    pub vnc_encoding_dropdown: &'a DropDown,
    pub vnc_compression_spin: &'a SpinButton,
    pub vnc_quality_spin: &'a SpinButton,
    pub vnc_view_only_check: &'a adw::SwitchRow,
    pub vnc_scaling_check: &'a adw::SwitchRow,
    pub vnc_clipboard_check: &'a adw::SwitchRow,
    pub vnc_show_local_cursor_check: &'a adw::SwitchRow,
    pub vnc_floating_toolbar_check: &'a adw::SwitchRow,
    pub vnc_scale_override_dropdown: &'a DropDown,
    pub vnc_custom_args_entry: &'a Entry,
    pub vnc_jump_host_dropdown: &'a DropDown,
    pub vnc_accept_certificate_check: &'a adw::SwitchRow,
    pub vnc_mptcp_check: &'a adw::SwitchRow,
    pub vnc_desktop_size_dropdown: &'a DropDown,
    pub vnc_resolution_width_spin: &'a SpinButton,
    pub vnc_resolution_height_spin: &'a SpinButton,
    pub vnc_connections_data: &'a Rc<RefCell<Vec<(Option<Uuid>, String)>>>,
    pub vnc_viewers_data: &'a Rc<RefCell<Vec<String>>>,
    pub spice_tls_check: &'a adw::SwitchRow,
    pub spice_ca_cert_entry: &'a Entry,
    pub spice_skip_verify_check: &'a adw::SwitchRow,
    pub spice_usb_check: &'a adw::SwitchRow,
    pub spice_clipboard_check: &'a adw::SwitchRow,
    pub spice_show_local_cursor_check: &'a adw::SwitchRow,
    pub spice_compression_dropdown: &'a DropDown,
    pub spice_proxy_entry: &'a Entry,
    pub spice_shared_folders: &'a Rc<RefCell<Vec<SharedFolder>>>,
    pub spice_jump_host_dropdown: &'a DropDown,
    pub spice_connections_data: &'a Rc<RefCell<Vec<(Option<Uuid>, String)>>>,
    pub spice_unix_socket_check: &'a adw::SwitchRow,
    pub spice_socket_path_entry: &'a Entry,
    // Zero Trust fields
    pub zt_provider_dropdown: &'a DropDown,
    pub zt_aws_target_entry: &'a adw::EntryRow,
    pub zt_aws_profile_entry: &'a adw::EntryRow,
    pub zt_aws_region_entry: &'a adw::EntryRow,
    pub zt_gcp_instance_entry: &'a adw::EntryRow,
    pub zt_gcp_zone_entry: &'a adw::EntryRow,
    pub zt_gcp_project_entry: &'a adw::EntryRow,
    pub zt_azure_bastion_resource_id_entry: &'a adw::EntryRow,
    pub zt_azure_bastion_rg_entry: &'a adw::EntryRow,
    pub zt_azure_bastion_name_entry: &'a adw::EntryRow,
    pub zt_azure_ssh_vm_entry: &'a adw::EntryRow,
    pub zt_azure_ssh_rg_entry: &'a adw::EntryRow,
    pub zt_oci_bastion_id_entry: &'a adw::EntryRow,
    pub zt_oci_target_id_entry: &'a adw::EntryRow,
    pub zt_oci_target_ip_entry: &'a adw::EntryRow,
    pub zt_oci_ssh_key_entry: &'a adw::EntryRow,
    pub zt_oci_session_ttl_spin: &'a adw::SpinRow,
    pub zt_cf_hostname_entry: &'a adw::EntryRow,
    pub zt_teleport_host_entry: &'a adw::EntryRow,
    pub zt_teleport_cluster_entry: &'a adw::EntryRow,
    pub zt_tailscale_host_entry: &'a adw::EntryRow,
    pub zt_boundary_target_entry: &'a adw::EntryRow,
    pub zt_boundary_addr_entry: &'a adw::EntryRow,
    pub zt_hoop_connection_name_entry: &'a adw::EntryRow,
    pub zt_hoop_gateway_url_entry: &'a adw::EntryRow,
    pub zt_hoop_grpc_url_entry: &'a adw::EntryRow,
    pub zt_generic_command_entry: &'a adw::EntryRow,
    pub zt_generic_keep_shell_row: &'a adw::SwitchRow,
    pub zt_custom_args_entry: &'a Entry,
    // Telnet fields
    pub telnet_custom_args_entry: &'a Entry,
    pub telnet_backspace_dropdown: &'a DropDown,
    pub telnet_delete_dropdown: &'a DropDown,
    pub winrm_ssl_switch: &'a adw::SwitchRow,
    pub winrm_accept_certs_switch: &'a adw::SwitchRow,
    pub winrm_jump_host_dropdown: &'a DropDown,
    pub winrm_custom_args_entry: &'a Entry,
    // Serial fields
    pub serial_device_entry: &'a Entry,
    pub serial_baud_dropdown: &'a DropDown,
    pub serial_data_bits_dropdown: &'a DropDown,
    pub serial_stop_bits_dropdown: &'a DropDown,
    pub serial_parity_dropdown: &'a DropDown,
    pub serial_flow_control_dropdown: &'a DropDown,
    pub serial_custom_args_entry: &'a Entry,
    pub serial_backspace_dropdown: &'a DropDown,
    pub serial_delete_dropdown: &'a DropDown,
    // Kubernetes fields
    pub k8s_kubeconfig_entry: &'a Entry,
    pub k8s_context_entry: &'a Entry,
    pub k8s_namespace_entry: &'a Entry,
    pub k8s_pod_entry: &'a Entry,
    pub k8s_container_entry: &'a Entry,
    pub k8s_shell_dropdown: &'a DropDown,
    pub k8s_busybox_check: &'a CheckButton,
    pub k8s_busybox_image_entry: &'a Entry,
    pub k8s_custom_args_entry: &'a Entry,
    // MOSH fields
    pub mosh_port_range_entry: &'a Entry,
    pub mosh_predict_dropdown: &'a DropDown,
    pub mosh_server_binary_entry: &'a Entry,
    // Web fields
    pub web_browser_entry: &'a Entry,
    pub web_private_mode_switch: &'a adw::SwitchRow,
    pub web_browser_mode_combo: &'a adw::ComboRow,
    pub web_javascript_switch: &'a adw::SwitchRow,
    pub web_user_agent_row: &'a adw::EntryRow,
    pub web_floating_toolbar_switch: &'a adw::SwitchRow,
    pub web_tunnel_dropdown: &'a adw::ComboRow,
    pub web_socks_proxy_row: &'a adw::EntryRow,
    pub web_socks_user_row: &'a adw::EntryRow,
    pub web_socks_password_var_row: &'a adw::EntryRow,
    pub web_connections_data: &'a Rc<RefCell<Vec<(Option<uuid::Uuid>, String)>>>,
    pub local_variables: &'a HashMap<String, Variable>,
    pub logging_tab: &'a logging_tab::LoggingTab,
    pub expect_rules: &'a Vec<ExpectRule>,
    pub auto_scripts: &'a Vec<String>,
    pub command_macros: &'a Vec<CommandMacro>,
    /// Expected text of the device's username prompt for automatic login (issue #254).
    pub login_username_prompt_entry: &'a Entry,
    /// Expected text of the device's password prompt for automatic login.
    pub login_password_prompt_entry: &'a Entry,
    /// Login prompt watcher timeout in seconds (0 = built-in default).
    pub login_timeout_spin: &'a SpinButton,
    // Task fields
    pub pre_connect_enabled_switch: &'a adw::SwitchRow,
    pub pre_connect_command_entry: &'a Entry,
    pub pre_connect_timeout_spin: &'a SpinButton,
    pub pre_connect_abort_switch: &'a adw::SwitchRow,
    pub pre_connect_first_only_switch: &'a adw::SwitchRow,
    pub post_disconnect_enabled_switch: &'a adw::SwitchRow,
    pub post_disconnect_command_entry: &'a Entry,
    pub post_disconnect_timeout_spin: &'a SpinButton,
    pub post_disconnect_last_only_switch: &'a adw::SwitchRow,
    // Postpend command (output filter) fields
    pub postpend_enabled_switch: &'a adw::SwitchRow,
    pub postpend_command_entry: &'a Entry,
    pub postpend_args_entry: &'a Entry,
    // Custom properties
    pub custom_properties: &'a Vec<CustomProperty>,
    // WOL fields
    pub wol_enabled_check: &'a CheckButton,
    pub wol_mac_entry: &'a Entry,
    pub wol_broadcast_entry: &'a Entry,
    pub wol_port_spin: &'a SpinButton,
    pub wol_wait_spin: &'a SpinButton,
    // Terminal theme fields
    pub theme_bg_button: &'a ColorDialogButton,
    pub theme_fg_button: &'a ColorDialogButton,
    pub theme_cursor_button: &'a ColorDialogButton,
    pub editing_id: &'a Rc<RefCell<Option<Uuid>>>,
    /// `WebConfig` the dialog was populated from — carries the two fields the
    /// Web page has no widget for. See `ConnectionDialog::web_config_seed`.
    pub web_config_seed: &'a Rc<RefCell<Option<rustconn_core::models::WebConfig>>>,
    // Jump Host fields
    /// Connection-level, so it is on the Basic tab rather than the SSH page —
    /// see `general_tab::BasicTabWidgets::network_mode_row` (issue #301).
    pub network_mode_row: &'a adw::ComboRow,
    pub fallback_jump_hosts: &'a crate::dialogs::widgets::FallbackJumpHostsEditor,
    pub offer_as_jump_host_row: &'a adw::SwitchRow,
    pub environment_rows: &'a crate::environment_ui::EnvironmentRows,
    pub ssh_jump_host_dropdown: &'a DropDown,
    pub connections_data: &'a Rc<RefCell<Vec<(Option<Uuid>, String)>>>,
    // Script credential fields
    pub script_command_entry: &'a Entry,
    // Credential backend profile for the Vault password
    pub secret_backend_picker: &'a crate::dialogs::backend_profiles::BackendPicker,
    // A vault entry chosen instead of RustConn's own
    pub vault_entry_row: &'a crate::dialogs::vault_entry::VaultEntryRow,
    // Remote monitoring override field: Use global setting / Enabled / Disabled
    pub monitoring_combo: &'a adw::ComboRow,
    /// `MonitoringConfig` the dialog was populated from — carries the interval
    /// the editor has no widget for. See `ConnectionDialog::monitoring_config_seed`.
    pub monitoring_config_seed:
        &'a Rc<RefCell<Option<rustconn_core::monitoring::MonitoringConfig>>>,
    // Session recording field
    pub recording_toggle: &'a adw::SwitchRow,
    // Highlight rules
    pub highlight_rules: &'a Vec<HighlightRule>,
    // Activity monitor fields
    pub activity_mode_combo: &'a adw::ComboRow,
    pub activity_quiet_period_spin: &'a adw::SpinRow,
    pub activity_silence_timeout_spin: &'a adw::SpinRow,
    // Retry config fields
    pub retry_enabled_toggle: &'a adw::SwitchRow,
    pub retry_max_attempts_spin: &'a adw::SpinRow,
    pub retry_initial_delay_spin: &'a adw::SpinRow,
    pub retry_max_delay_spin: &'a adw::SpinRow,
    // Skip pre-connect TCP port check for this connection
    pub skip_port_check_toggle: &'a adw::SwitchRow,
    pub knock_sequence_entry: &'a gtk4::Entry,
    // SPA (fwknop) fields
    pub spa_enabled_toggle: &'a adw::SwitchRow,
    pub spa_rij_key_entry: &'a adw::PasswordEntryRow,
    pub spa_hmac_key_entry: &'a adw::PasswordEntryRow,
    pub spa_access_entry: &'a adw::EntryRow,
    pub spa_port_spin: &'a adw::SpinRow,
    pub spa_allow_ip_combo: &'a adw::ComboRow,
}
impl ConnectionDialogData<'_> {
    pub(super) fn validate(&self) -> Result<(), String> {
        let name = self.name_entry.text();
        if name.trim().is_empty() {
            return Err(i18n("Connection name is required"));
        }

        // Protocol-specific validation using dropdown indices
        // 0=SSH, 1=RDP, 2=VNC, 3=SPICE, 4=Zero Trust, 5=Telnet, 6=Serial
        let protocol_idx = self.protocol_dropdown.selected();
        let is_zerotrust = protocol_idx == 4;
        let is_serial = protocol_idx == 6;
        let is_kubernetes = protocol_idx == 8;

        // A SPICE connection through a unix socket needs no host
        let is_spice_socket = protocol_idx == 3
            && spice_unix_socket_path(
                self.spice_unix_socket_check.is_active(),
                &self.spice_socket_path_entry.text(),
            )
            .is_some();

        // Host and port are optional for Zero Trust, Serial, Kubernetes and SPICE sockets
        if !is_zerotrust && !is_serial && !is_kubernetes && !is_spice_socket {
            let host = self.host_entry.text();
            if host.trim().is_empty() {
                return Err(i18n("Host is required"));
            }

            let host_str = host.trim();
            if host_str.contains(' ') {
                return Err(i18n("Host cannot contain spaces"));
            }

            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "value range fits the target type and is non-negative by construction in this code path"
            )]
            let port = self.port_spin.value() as u16;
            if port == 0 {
                return Err(i18n("Port must be greater than 0"));
            }
        }

        // Serial requires a device path
        if is_serial {
            let device = self.serial_device_entry.text();
            if device.trim().is_empty() {
                return Err(i18n("Device path is required for serial connections"));
            }
        }

        // Zero Trust requires the selected provider's identifying field(s)
        if is_zerotrust {
            self.validate_zerotrust()?;
        }
        if protocol_idx == 0 {
            // SSH
            let auth_idx = self.ssh_auth_dropdown.selected();
            if auth_idx == 1 {
                // Public Key — key path is only required when Key Source is "File" (1).
                // "Default" (0) uses ~/.ssh/id_rsa, id_ed25519, id_ecdsa automatically.
                let key_source_idx = self.ssh_key_source_dropdown.selected();
                if key_source_idx == 1 {
                    let key_path = self.ssh_key_entry.text();
                    if key_path.trim().is_empty() {
                        return Err(i18n(
                            "SSH key path is required for public key authentication",
                        ));
                    }
                }
            }
            // SSH-1: Warn when auth=Password but password_source=None
            if auth_idx == 0 {
                // Password auth
                let pw_source_idx = self.password_source_dropdown.selected();
                if pw_source_idx == 4 {
                    // None
                    return Err(i18n(
                        "Password source is 'None' but auth method is Password. Set source to Prompt or Vault.",
                    ));
                }
            }
        }

        // K8S-1: Kubernetes pod validation
        if is_kubernetes && !self.k8s_busybox_check.is_active() {
            let pod = self.k8s_pod_entry.text();
            if pod.trim().is_empty() {
                return Err(i18n("Pod name is required when Busybox mode is disabled"));
            }
        }
        // RDP (1): a KDC Address the Kerberos exchange could not use must not be
        // saved. Checked only while Kerberos is on — the field is inactive
        // otherwise, and `build_rdp_config` drops an invalid value then.
        let kdc_address = self.rdp_kdc_address_entry.text();
        if protocol_idx == 1
            && self.rdp_kerberos_check.is_active()
            && rustconn_core::rdp_client::normalize_kdc_url(&kdc_address).is_err()
        {
            return Err(i18n(
                "The KDC address is not valid. Enter a host name, host:port, or a tcp://, udp://, http:// or https:// address.",
            ));
        }
        // RDP (1): a monitor list with a token that is not a number must not be
        // saved, or `build_rdp_config` would drop the whole list without a word.
        if protocol_idx == 1
            && rustconn_core::models::parse_monitor_ids(&self.rdp_monitors_entry.text()).is_err()
        {
            return Err(i18n(
                "The monitor numbers are not valid. Enter whole numbers separated by commas, for example 0,1.",
            ));
        }
        // RDP (1) and VNC (2) use native embedding, no client validation needed

        // WOL validation
        if self.wol_enabled_check.is_active() {
            let mac_text = self.wol_mac_entry.text();
            if mac_text.trim().is_empty() {
                return Err(i18n("MAC address is required when WOL is enabled"));
            }
            // Validate MAC address format
            if MacAddress::parse(mac_text.trim()).is_err() {
                return Err(i18n(
                    "Invalid MAC address format. Use AA:BB:CC:DD:EE:FF or AA-BB-CC-DD-EE-FF",
                ));
            }
        }

        // Icon validation
        let icon_text = self.icon_entry.text();
        rustconn_core::dialog_utils::validate_icon(icon_text.trim())
            .map_err(|e| i18n(&e.to_string()))?;

        // An invalid port knock sequence would be dropped by `build_connection`
        let knock_text = self.knock_sequence_entry.text();
        let knock_text = knock_text.trim();
        if !knock_text.is_empty()
            && rustconn_core::connection::knock::KnockSequence::parse(knock_text).is_err()
        {
            return Err(i18n("Invalid format. Use: 7000 8000/tcp 9000/udp"));
        }

        // The SPA packet is sent only when both keys are set; one key alone
        // would be skipped without a word at connect time.
        if self.spa_enabled_toggle.is_active()
            && (!spa_key_present(self.spa_rij_key_entry)
                || !spa_key_present(self.spa_hmac_key_entry))
        {
            return Err(i18n(
                "Both the Rijndael key and the HMAC key are required for fwknop SPA",
            ));
        }

        // Web (10): Custom browser mode requires a non-empty browser command
        if protocol_idx == 10 {
            use crate::dialogs::connection::web::browser_mode_from_combo_index;
            let socks_proxy = self.web_socks_proxy_row.text();
            if !socks_proxy.trim().is_empty() {
                if rustconn_core::protocol::normalize_socks_proxy(&socks_proxy).is_err() {
                    return Err(i18n(
                        "Enter the SOCKS5 proxy as host:port, with any login in its own fields",
                    ));
                }
                if self.web_tunnel_dropdown.selected() != 0 {
                    return Err(i18n(
                        "Choose either an SSH tunnel or a SOCKS proxy, not both",
                    ));
                }
            }
            let has_user = !self.web_socks_user_row.text().trim().is_empty();
            let has_variable = !self.web_socks_password_var_row.text().trim().is_empty();
            if has_user != has_variable || (has_user && socks_proxy.trim().is_empty()) {
                return Err(i18n(
                    "A SOCKS5 login needs a proxy, a username and a password variable",
                ));
            }
            let mode = browser_mode_from_combo_index(self.web_browser_mode_combo.selected());
            if mode == rustconn_core::models::WebBrowserMode::Custom {
                let browser_text = self.web_browser_entry.text();
                if browser_text.trim().is_empty() {
                    return Err(i18n(
                        "Browser command is required when Custom mode is selected",
                    ));
                }
            }
        }

        Ok(())
    }

    /// Validates that the selected Zero Trust provider has its required
    /// identifying field(s) filled in.
    ///
    /// Only the fields that form the provider's target identity are checked;
    /// genuinely optional fields (AWS profile/region, Teleport cluster, Hoop.dev
    /// URLs, …) are left to their defaults. Indices match `zt_provider_dropdown`
    /// and [`Self::build_zerotrust_config`].
    fn validate_zerotrust(&self) -> Result<(), String> {
        let filled = |row: &adw::EntryRow| !row.text().trim().is_empty();
        match self.zt_provider_dropdown.selected() {
            0 => {
                if !filled(self.zt_aws_target_entry) {
                    return Err(i18n("AWS SSM target instance ID is required"));
                }
            }
            1 => {
                if !filled(self.zt_gcp_instance_entry) || !filled(self.zt_gcp_zone_entry) {
                    return Err(i18n("GCP instance name and zone are required"));
                }
            }
            2 => {
                if !filled(self.zt_azure_bastion_resource_id_entry)
                    || !filled(self.zt_azure_bastion_rg_entry)
                    || !filled(self.zt_azure_bastion_name_entry)
                {
                    return Err(i18n(
                        "Azure Bastion resource ID, resource group, and bastion name are required",
                    ));
                }
            }
            3 => {
                if !filled(self.zt_azure_ssh_vm_entry) || !filled(self.zt_azure_ssh_rg_entry) {
                    return Err(i18n("Azure VM name and resource group are required"));
                }
            }
            4 => {
                if !filled(self.zt_oci_bastion_id_entry)
                    || !filled(self.zt_oci_target_id_entry)
                    || !filled(self.zt_oci_target_ip_entry)
                {
                    return Err(i18n(
                        "OCI bastion OCID, target OCID, and target private IP are required",
                    ));
                }
            }
            5 => {
                if !filled(self.zt_cf_hostname_entry) {
                    return Err(i18n("Cloudflare Access hostname is required"));
                }
            }
            6 => {
                if !filled(self.zt_teleport_host_entry) {
                    return Err(i18n("Teleport host is required"));
                }
            }
            7 => {
                if !filled(self.zt_tailscale_host_entry) {
                    return Err(i18n("Tailscale host is required"));
                }
            }
            8 => {
                if !filled(self.zt_boundary_target_entry) {
                    return Err(i18n("Boundary target is required"));
                }
            }
            9 => {
                if !filled(self.zt_hoop_connection_name_entry) {
                    return Err(i18n("Hoop.dev connection name is required"));
                }
            }
            _ => {
                if !filled(self.zt_generic_command_entry) {
                    return Err(i18n(
                        "Command template is required for the Generic provider",
                    ));
                }
            }
        }
        Ok(())
    }

    pub(super) fn build_connection(&self) -> Option<super::ConnectionDialogResult> {
        let name = self.name_entry.text().trim().to_string();
        let buffer = self.description_view.buffer();
        let description_text = buffer.text(&buffer.start_iter(), &buffer.end_iter(), false);
        let description = if description_text.trim().is_empty() {
            None
        } else {
            Some(description_text.trim().to_string())
        };
        let host = self.host_entry.text().trim().to_string();
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "value range fits the target type and is non-negative by construction in this code path"
        )]
        let port = self.port_spin.value() as u16;

        let protocol_config = self.build_protocol_config()?;

        let mut conn = Connection::new(name, host, port, protocol_config);
        conn.description = description;

        // Set custom icon if provided
        let icon_text = self.icon_entry.text().trim().to_string();
        if !icon_text.is_empty() {
            conn.icon = Some(icon_text);
        }

        let username = self.username_entry.text();
        if !username.trim().is_empty() {
            conn.username = Some(username.trim().to_string());
        }

        let domain = self.domain_entry.text();
        if !domain.trim().is_empty() {
            conn.domain = Some(domain.trim().to_string());
        }

        let tags_text = self.tags_entry.text();
        if !tags_text.trim().is_empty() {
            conn.tags = tags_text
                .split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                // Filter out desc: tags since we now have a dedicated description field
                .filter(|s| !s.starts_with("desc:"))
                .collect();
        }

        // Password source - map dropdown index to enum
        // Dropdown order: Prompt(0), Vault(1), Variable(2), Inherit(3), None(4), Script(5)
        conn.password_source = match self.password_source_dropdown.selected() {
            1 => PasswordSource::Vault,
            2 => {
                // Variable — get selected variable name from dropdown
                let selected = self.variable_dropdown.selected();
                let model = self.variable_dropdown.model();
                let var_name = model
                    .and_then(|m| {
                        m.downcast_ref::<gtk4::StringList>()
                            .and_then(|sl| sl.string(selected))
                    })
                    .map_or_else(String::new, |s| s.to_string());
                PasswordSource::Variable(var_name)
            }
            3 => PasswordSource::Inherit,
            4 => PasswordSource::None,
            5 => {
                let cmd = self.script_command_entry.text().trim().to_string();
                PasswordSource::Script(cmd)
            }
            _ => PasswordSource::Prompt, // 0 and any other value default to Prompt
        };

        // Per-connection KeePass database override (issue #411), chosen with
        // the backend choice. Only kept for the Vault source, where the choice
        // is shown: a path left over after switching to Prompt/Variable must
        // not be saved. None means inherit from the group chain, then the
        // global database.
        conn.kdbx_path_override = if self.password_source_dropdown.selected() == 1 {
            self.secret_backend_picker.database()
        } else {
            None
        };

        // Credential backend profile: like the database override, only for the
        // Vault source, where the rows are shown. A choice switched off is kept.
        (conn.secret_backend, conn.secret_backend_off) =
            if self.password_source_dropdown.selected() == 1 {
                self.secret_backend_picker.choice()
            } else {
                (None, false)
            };
        (conn.vault_entry, conn.vault_entry_off) = if self.password_source_dropdown.selected() == 1
        {
            self.vault_entry_row.choice()
        } else {
            (None, false)
        };

        // Network mode — Inherit(0) / Direct(1). Set for every protocol, not
        // just SSH: RDP, VNC and SPICE also inherit a bastion (issue #301). The
        // row is on the Basic tab for the same reason.
        conn.network_mode = if self.network_mode_row.selected() == 1 {
            rustconn_core::models::NetworkMode::Direct
        } else {
            rustconn_core::models::NetworkMode::Inherit
        };
        // Fallbacks are used only behind the connection's own Jump Host, as
        // the editor's visibility shows; a hidden list is not kept.
        conn.fallback_jump_host_ids = if conn.jump_host_id().is_some() {
            self.fallback_jump_hosts.value()
        } else {
            Vec::new()
        };
        // Whether the Jump Host pickers list this connection (issue #465).
        conn.offer_as_jump_host = self.offer_as_jump_host_row.is_active();
        conn.environment = self.environment_rows.get();
        // Set local variables
        conn.local_variables = self.local_variables.clone();

        // Set log config if enabled
        conn.log_config = self.build_log_config();

        // Set expect rules (filter out empty patterns)
        conn.automation.expect_rules = self
            .expect_rules
            .iter()
            .filter(|r| !r.pattern.is_empty())
            .cloned()
            .collect();
        // Set auto-run script ids, dropping blank rows.
        conn.automation.auto_scripts = self
            .auto_scripts
            .iter()
            .filter(|s| !s.trim().is_empty())
            .cloned()
            .collect();
        // Set command macros, dropping all-blank rows the user added but never
        // filled in. Everything else was validated before this point
        // (`command_macros::validate_for_save`), so an empty command is never
        // stored.
        conn.automation.command_macros = self
            .command_macros
            .iter()
            .filter(|m| !m.is_blank())
            .cloned()
            .collect();
        // Automatic-login prompt overrides — blank means "use the built-in
        // matcher", and is stored as None so a parent group can still supply
        // the wording (issue #254).
        conn.automation.username_prompt = non_empty_text(self.login_username_prompt_entry);
        conn.automation.password_prompt = non_empty_text(self.login_password_prompt_entry);
        // Login watcher timeout: 0 in the UI means "use the built-in default"
        // (stored as None so a parent group can still supply a value).
        let login_timeout = self.login_timeout_spin.value_as_int();
        conn.automation.login_timeout_secs = if login_timeout > 0 {
            u32::try_from(login_timeout).ok()
        } else {
            None
        };

        // Warn if the username prompt text looks like it would also match as a
        // password prompt — the password matcher wins on a tie, so auto-login
        // would never send the username.
        if let Some(ref up) = conn.automation.username_prompt
            && rustconn_core::connection::looks_like_password_prompt(up)
        {
            tracing::warn!(
                username_prompt = %up,
                "The configured username prompt also matches as a password prompt; \
                 the password matcher wins on a tie, so the username will never be sent"
            );
        }

        // Set pre-connect task if enabled
        conn.pre_connect_task = self.build_pre_connect_task();

        // Set post-disconnect task if enabled
        conn.post_disconnect_task = self.build_post_disconnect_task();

        // Set custom properties (filter out empty names)
        conn.custom_properties = self
            .custom_properties
            .iter()
            .filter(|p| !p.name.trim().is_empty())
            .cloned()
            .collect();

        // Set WOL config if enabled
        conn.wol_config = self.build_wol_config();

        // Set terminal theme override
        {
            let bg_hex = super::advanced_tab::rgba_to_hex(&self.theme_bg_button.rgba());
            let fg_hex = super::advanced_tab::rgba_to_hex(&self.theme_fg_button.rgba());
            let cur_hex = super::advanced_tab::rgba_to_hex(&self.theme_cursor_button.rgba());

            // Only set if at least one color differs from default (black bg, white fg/cursor)
            let is_default_bg = bg_hex == "#000000";
            let is_default_fg = fg_hex == "#ffffff";
            let is_default_cur = cur_hex == "#ffffff";

            if !(is_default_bg && is_default_fg && is_default_cur) {
                let theme = ConnectionThemeOverride {
                    background: if is_default_bg { None } else { Some(bg_hex) },
                    foreground: if is_default_fg { None } else { Some(fg_hex) },
                    cursor: if is_default_cur { None } else { Some(cur_hex) },
                };
                if !theme.is_empty() {
                    conn.theme_override = Some(theme);
                }
            }
        }

        // Remote monitoring override (issue #352). "Use global setting" stores
        // no on/off value, so the connection follows the global switch; Enabled
        // still runs with the global switch off (#125), Disabled never runs
        // (#106). Applied to the config the dialog was populated from, so an
        // interval set with `rustconn-cli monitor enable --interval` survives.
        let monitoring_choice =
            super::advanced_tab::monitoring_choice_from_index(self.monitoring_combo.selected());
        conn.monitoring_config =
            monitoring_choice.apply(self.monitoring_config_seed.borrow().as_ref());

        // Set session recording
        conn.session_recording_enabled = self.recording_toggle.is_active();

        // Set skip-port-check override
        conn.skip_port_check = self.skip_port_check_toggle.is_active();

        // Set port knock sequence (parse from entry text)
        let knock_text = self.knock_sequence_entry.text().to_string();
        let knock_text = knock_text.trim();
        conn.knock_sequence = if knock_text.is_empty() {
            None
        } else {
            rustconn_core::connection::knock::KnockSequence::parse(knock_text).ok()
        };

        // Set SPA (fwknop) config if enabled
        conn.spa_config = if self.spa_enabled_toggle.is_active() {
            let rij_key = self.spa_rij_key_entry.text().to_string();
            let hmac_key = self.spa_hmac_key_entry.text().to_string();
            // An empty row marked "in vault" keeps the stored key; typed text
            // replaces it and is moved to the vault after the save.
            let rij_in_vault =
                rij_key.is_empty() && self.spa_rij_key_entry.widget_name() == SPA_KEY_IN_VAULT;
            let hmac_in_vault =
                hmac_key.is_empty() && self.spa_hmac_key_entry.widget_name() == SPA_KEY_IN_VAULT;
            let access = self.spa_access_entry.text().trim().to_string();
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "port range 1..65535 fits u16"
            )]
            let dest_port = self.spa_port_spin.value() as u16;
            let allow_ip = match self.spa_allow_ip_combo.selected() {
                1 => rustconn_core::connection::knock::SpaAllowIp::ResolvePublic,
                2 => rustconn_core::connection::knock::SpaAllowIp::Explicit(String::new()),
                _ => rustconn_core::connection::knock::SpaAllowIp::SourceIp,
            };
            Some(rustconn_core::connection::knock::SpaConfig {
                rijndael_key_ref: if rij_key.is_empty() {
                    None
                } else {
                    Some(rij_key)
                },
                hmac_key_ref: if hmac_key.is_empty() {
                    None
                } else {
                    Some(hmac_key)
                },
                rijndael_key_in_vault: rij_in_vault,
                hmac_key_in_vault: hmac_in_vault,
                access: if access.is_empty() {
                    "tcp/22".to_string()
                } else {
                    access
                },
                dest_port,
                allow_ip,
            })
        } else {
            None
        };

        // Set highlight rules (filter out empty patterns)
        conn.highlight_rules = self
            .highlight_rules
            .iter()
            .filter(|r| !r.pattern.is_empty())
            .cloned()
            .collect();

        // Set activity monitor config
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "value range fits the target type and is non-negative by construction in this code path"
        )]
        {
            // `Off` becomes `None` rather than `Some(Off)`: this is a per-connection
            // *override*, and "no override" is how the connection inherits the
            // global default. Storing `Some(Off)` would pin it to Off instead.
            let mode = match crate::monitor_mode::from_index(self.activity_mode_combo.selected()) {
                MonitorMode::Off => None,
                other => Some(other),
            };
            let quiet = self.activity_quiet_period_spin.value() as u32;
            let silence = self.activity_silence_timeout_spin.value() as u32;

            // Store None if all defaults (Off, 10, 30) to keep config clean
            let is_default = mode.is_none() && quiet == 10 && silence == 30;
            conn.activity_monitor_config = if is_default {
                None
            } else {
                Some(ActivityMonitorConfig {
                    mode,
                    quiet_period_secs: if quiet == 10 { None } else { Some(quiet) },
                    silence_timeout_secs: if silence == 30 { None } else { Some(silence) },
                })
            };
        }

        // Set retry config
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "value range fits the target type and is non-negative by construction in this code path"
        )]
        {
            let enabled = self.retry_enabled_toggle.is_active();
            let max_attempts = self.retry_max_attempts_spin.value() as u32;
            let initial_delay_ms = self.retry_initial_delay_spin.value() as u64;
            let max_delay_ms = self.retry_max_delay_spin.value() as u64;

            // Store None if all defaults to keep config clean
            let is_default =
                enabled && max_attempts == 3 && initial_delay_ms == 1000 && max_delay_ms == 30_000;
            conn.retry_config = if is_default {
                None
            } else {
                Some(rustconn_core::RetryConfig {
                    max_attempts,
                    initial_delay_ms,
                    max_delay_ms,
                    backoff_multiplier: rustconn_core::connection::DEFAULT_BACKOFF_MULTIPLIER,
                    enabled,
                })
            };
        }

        // Set postpend command (output filter like ChromaTerm)
        conn.postpend = self.build_postpend();

        // Set group from dropdown
        let selected_idx = self.group_dropdown.selected() as usize;
        let groups_data = self.groups_data.borrow();
        if selected_idx < groups_data.len() {
            conn.group_id = groups_data[selected_idx].0;
        }

        if let Some(id) = *self.editing_id.borrow() {
            conn.id = id;
        }

        // Extract password if user entered one (for Vault source only).
        // Capture directly into Zeroizing so the intermediate String is wiped
        // on drop instead of leaking a plaintext copy on the heap.
        let password_source_idx = self.password_source_dropdown.selected();
        let password = if password_source_idx == 1 {
            let pwd = zeroize::Zeroizing::new(self.password_entry.text().to_string());
            if pwd.is_empty() {
                None
            } else {
                Some(secrecy::SecretString::from(pwd.as_str()))
            }
        } else {
            None
        };

        Some(super::ConnectionDialogResult {
            connection: conn,
            password,
        })
    }

    fn build_wol_config(&self) -> Option<WolConfig> {
        if !self.wol_enabled_check.is_active() {
            return None;
        }

        let mac_text = self.wol_mac_entry.text();
        let mac_address = MacAddress::parse(mac_text.trim()).ok()?;

        let broadcast_address = self.wol_broadcast_entry.text().trim().to_string();
        let broadcast_address = if broadcast_address.is_empty() {
            DEFAULT_BROADCAST_ADDRESS.to_string()
        } else {
            broadcast_address
        };

        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "value range fits the target type and is non-negative by construction in this code path"
        )]
        let port = self.wol_port_spin.value() as u16;
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "value range fits the target type and is non-negative by construction in this code path"
        )]
        let wait_seconds = self.wol_wait_spin.value() as u32;

        Some(WolConfig {
            mac_address,
            broadcast_address,
            port,
            wait_seconds,
        })
    }

    fn build_pre_connect_task(&self) -> Option<ConnectionTask> {
        if !self.pre_connect_enabled_switch.is_active() {
            return None;
        }

        let command = self.pre_connect_command_entry.text().trim().to_string();
        if command.is_empty() {
            return None;
        }

        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "value range fits the target type and is non-negative by construction in this code path"
        )]
        let timeout_ms = self.pre_connect_timeout_spin.value() as u32;
        let timeout = if timeout_ms > 0 {
            Some(timeout_ms)
        } else {
            None
        };

        let condition = TaskCondition {
            only_first_in_folder: self.pre_connect_first_only_switch.is_active(),
            only_last_in_folder: false,
        };

        let mut task = ConnectionTask::new_pre_connect(command)
            .with_condition(condition)
            .with_abort_on_failure(self.pre_connect_abort_switch.is_active());

        if let Some(t) = timeout {
            task = task.with_timeout(t);
        }

        Some(task)
    }

    fn build_post_disconnect_task(&self) -> Option<ConnectionTask> {
        if !self.post_disconnect_enabled_switch.is_active() {
            return None;
        }

        let command = self.post_disconnect_command_entry.text().trim().to_string();
        if command.is_empty() {
            return None;
        }

        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "value range fits the target type and is non-negative by construction in this code path"
        )]
        let timeout_ms = self.post_disconnect_timeout_spin.value() as u32;
        let timeout = if timeout_ms > 0 {
            Some(timeout_ms)
        } else {
            None
        };

        let condition = TaskCondition {
            only_first_in_folder: false,
            only_last_in_folder: self.post_disconnect_last_only_switch.is_active(),
        };

        let mut task = ConnectionTask::new_post_disconnect(command).with_condition(condition);

        if let Some(t) = timeout {
            task = task.with_timeout(t);
        }

        Some(task)
    }

    fn build_postpend(&self) -> Option<rustconn_core::models::PostpendCommand> {
        let command = self.postpend_command_entry.text().trim().to_string();
        if command.is_empty() {
            return None;
        }

        // Quote-aware split so a postpend arg with a space survives intact.
        let args = Self::parse_args(&self.postpend_args_entry.text());

        Some(rustconn_core::models::PostpendCommand {
            command,
            args,
            enabled: self.postpend_enabled_switch.is_active(),
        })
    }

    fn build_log_config(&self) -> Option<LogConfig> {
        self.logging_tab.build()
    }

    fn build_protocol_config(&self) -> Option<ProtocolConfig> {
        let protocol_idx = self.protocol_dropdown.selected();

        match protocol_idx {
            0 => Some(ProtocolConfig::Ssh(self.build_ssh_config())),
            1 => Some(ProtocolConfig::Rdp(self.build_rdp_config())),
            2 => Some(ProtocolConfig::Vnc(self.build_vnc_config())),
            3 => Some(ProtocolConfig::Spice(self.build_spice_config())),
            4 => Some(ProtocolConfig::ZeroTrust(self.build_zerotrust_config())),
            5 => Some(ProtocolConfig::Telnet(self.build_telnet_config())),
            6 => Some(ProtocolConfig::Serial(self.build_serial_config())),
            7 => Some(ProtocolConfig::Sftp(self.build_sftp_config())),
            8 => Some(ProtocolConfig::Kubernetes(self.build_kubernetes_config())),
            9 => Some(ProtocolConfig::Mosh(self.build_mosh_config())),
            10 => Some(ProtocolConfig::Web(self.build_web_config())),
            11 => Some(ProtocolConfig::WinRm(self.build_winrm_config())),
            _ => None,
        }
    }

    fn build_zerotrust_config(&self) -> ZeroTrustConfig {
        let provider_idx = self.zt_provider_dropdown.selected();
        let provider = match provider_idx {
            0 => ZeroTrustProvider::AwsSsm,
            1 => ZeroTrustProvider::GcpIap,
            2 => ZeroTrustProvider::AzureBastion,
            3 => ZeroTrustProvider::AzureSsh,
            4 => ZeroTrustProvider::OciBastion,
            5 => ZeroTrustProvider::CloudflareAccess,
            6 => ZeroTrustProvider::Teleport,
            7 => ZeroTrustProvider::TailscaleSsh,
            8 => ZeroTrustProvider::Boundary,
            9 => ZeroTrustProvider::HoopDev,
            _ => ZeroTrustProvider::Generic,
        };

        let provider_config = match provider {
            ZeroTrustProvider::AwsSsm => ZeroTrustProviderConfig::AwsSsm(AwsSsmConfig {
                target: self.zt_aws_target_entry.text().trim().to_string(),
                profile: {
                    let text = self.zt_aws_profile_entry.text();
                    if text.trim().is_empty() {
                        "default".to_string()
                    } else {
                        text.trim().to_string()
                    }
                },
                region: {
                    let text = self.zt_aws_region_entry.text();
                    if text.trim().is_empty() {
                        None
                    } else {
                        Some(text.trim().to_string())
                    }
                },
            }),
            ZeroTrustProvider::GcpIap => ZeroTrustProviderConfig::GcpIap(GcpIapConfig {
                instance: self.zt_gcp_instance_entry.text().trim().to_string(),
                zone: self.zt_gcp_zone_entry.text().trim().to_string(),
                project: {
                    let text = self.zt_gcp_project_entry.text();
                    if text.trim().is_empty() {
                        None
                    } else {
                        Some(text.trim().to_string())
                    }
                },
            }),
            ZeroTrustProvider::AzureBastion => {
                ZeroTrustProviderConfig::AzureBastion(AzureBastionConfig {
                    target_resource_id: self
                        .zt_azure_bastion_resource_id_entry
                        .text()
                        .trim()
                        .to_string(),
                    resource_group: self.zt_azure_bastion_rg_entry.text().trim().to_string(),
                    bastion_name: self.zt_azure_bastion_name_entry.text().trim().to_string(),
                })
            }
            ZeroTrustProvider::AzureSsh => ZeroTrustProviderConfig::AzureSsh(AzureSshConfig {
                vm_name: self.zt_azure_ssh_vm_entry.text().trim().to_string(),
                resource_group: self.zt_azure_ssh_rg_entry.text().trim().to_string(),
            }),
            ZeroTrustProvider::OciBastion => {
                ZeroTrustProviderConfig::OciBastion(OciBastionConfig {
                    bastion_id: self.zt_oci_bastion_id_entry.text().trim().to_string(),
                    target_resource_id: self.zt_oci_target_id_entry.text().trim().to_string(),
                    target_private_ip: self.zt_oci_target_ip_entry.text().trim().to_string(),
                    ssh_public_key_file: {
                        let text = self.zt_oci_ssh_key_entry.text();
                        let trimmed = text.trim();
                        if trimmed.is_empty() {
                            default_ssh_pub_key_path()
                        } else {
                            PathBuf::from(trimmed)
                        }
                    },
                    session_ttl: self.zt_oci_session_ttl_spin.value() as u32,
                })
            }
            ZeroTrustProvider::CloudflareAccess => {
                ZeroTrustProviderConfig::CloudflareAccess(CloudflareAccessConfig {
                    hostname: self.zt_cf_hostname_entry.text().trim().to_string(),
                    username: None,
                })
            }
            ZeroTrustProvider::Teleport => ZeroTrustProviderConfig::Teleport(TeleportConfig {
                host: self.zt_teleport_host_entry.text().trim().to_string(),
                username: None,
                cluster: {
                    let text = self.zt_teleport_cluster_entry.text();
                    if text.trim().is_empty() {
                        None
                    } else {
                        Some(text.trim().to_string())
                    }
                },
            }),
            ZeroTrustProvider::TailscaleSsh => {
                ZeroTrustProviderConfig::TailscaleSsh(TailscaleSshConfig {
                    host: self.zt_tailscale_host_entry.text().trim().to_string(),
                    username: None,
                })
            }
            ZeroTrustProvider::Boundary => ZeroTrustProviderConfig::Boundary(BoundaryConfig {
                target: self.zt_boundary_target_entry.text().trim().to_string(),
                addr: {
                    let text = self.zt_boundary_addr_entry.text();
                    if text.trim().is_empty() {
                        None
                    } else {
                        Some(text.trim().to_string())
                    }
                },
            }),
            ZeroTrustProvider::HoopDev => ZeroTrustProviderConfig::HoopDev(HoopDevConfig {
                connection_name: self.zt_hoop_connection_name_entry.text().trim().to_string(),
                gateway_url: {
                    let text = self.zt_hoop_gateway_url_entry.text();
                    if text.trim().is_empty() {
                        None
                    } else {
                        Some(text.trim().to_string())
                    }
                },
                grpc_url: {
                    let text = self.zt_hoop_grpc_url_entry.text();
                    if text.trim().is_empty() {
                        None
                    } else {
                        Some(text.trim().to_string())
                    }
                },
            }),
            ZeroTrustProvider::Generic => {
                ZeroTrustProviderConfig::Generic(GenericZeroTrustConfig {
                    command_template: self.zt_generic_command_entry.text().trim().to_string(),
                    keep_shell_open: self.zt_generic_keep_shell_row.is_active(),
                })
            }
        };

        let custom_args = Self::parse_args(&self.zt_custom_args_entry.text());

        ZeroTrustConfig {
            provider,
            provider_config,
            custom_args,
        }
    }

    fn build_winrm_config(&self) -> rustconn_core::models::WinRmConfig {
        rustconn_core::models::WinRmConfig {
            use_ssl: self.winrm_ssl_switch.is_active(),
            custom_args: Self::parse_args(&self.winrm_custom_args_entry.text()),
            accept_invalid_certs: self.winrm_accept_certs_switch.is_active(),
            jump_host_id: self
                .vnc_connections_data
                .borrow()
                .get(self.winrm_jump_host_dropdown.selected() as usize)
                .and_then(|(id, _)| *id),
        }
    }

    fn build_telnet_config(&self) -> rustconn_core::models::TelnetConfig {
        let custom_args = Self::parse_args(&self.telnet_custom_args_entry.text());
        let backspace_sends = rustconn_core::models::BackspaceSends::from_index(
            self.telnet_backspace_dropdown.selected(),
        );
        let delete_sends =
            rustconn_core::models::DeleteSends::from_index(self.telnet_delete_dropdown.selected());
        rustconn_core::models::TelnetConfig {
            custom_args,
            backspace_sends,
            delete_sends,
        }
    }

    fn build_serial_config(&self) -> rustconn_core::models::SerialConfig {
        let device = self.serial_device_entry.text().trim().to_string();
        let custom_args = Self::parse_args(&self.serial_custom_args_entry.text());
        rustconn_core::models::SerialConfig {
            device,
            baud_rate: rustconn_core::SerialBaudRate::from_index(
                self.serial_baud_dropdown.selected(),
            ),
            data_bits: rustconn_core::SerialDataBits::from_index(
                self.serial_data_bits_dropdown.selected(),
            ),
            stop_bits: rustconn_core::SerialStopBits::from_index(
                self.serial_stop_bits_dropdown.selected(),
            ),
            parity: rustconn_core::SerialParity::from_index(self.serial_parity_dropdown.selected()),
            flow_control: rustconn_core::SerialFlowControl::from_index(
                self.serial_flow_control_dropdown.selected(),
            ),
            custom_args,
            backspace_sends: BackspaceSends::from_index(self.serial_backspace_dropdown.selected()),
            delete_sends: DeleteSends::from_index(self.serial_delete_dropdown.selected()),
        }
    }

    fn build_kubernetes_config(&self) -> rustconn_core::models::KubernetesConfig {
        let kubeconfig = {
            let text = self.k8s_kubeconfig_entry.text();
            if text.trim().is_empty() {
                None
            } else {
                Some(PathBuf::from(text.trim().to_string()))
            }
        };
        let context = {
            let text = self.k8s_context_entry.text();
            if text.trim().is_empty() {
                None
            } else {
                Some(text.trim().to_string())
            }
        };
        let namespace = {
            let text = self.k8s_namespace_entry.text();
            if text.trim().is_empty() {
                None
            } else {
                Some(text.trim().to_string())
            }
        };
        let pod = {
            let text = self.k8s_pod_entry.text();
            if text.trim().is_empty() {
                None
            } else {
                Some(text.trim().to_string())
            }
        };
        let container = {
            let text = self.k8s_container_entry.text();
            if text.trim().is_empty() {
                None
            } else {
                Some(text.trim().to_string())
            }
        };
        let shells = ["/bin/sh", "/bin/bash", "/bin/ash", "/bin/zsh"];
        let shell_idx = self.k8s_shell_dropdown.selected() as usize;
        let shell = shells.get(shell_idx).unwrap_or(&"/bin/sh").to_string();
        let busybox_image = {
            let text = self.k8s_busybox_image_entry.text();
            if text.trim().is_empty() {
                "busybox:latest".to_string()
            } else {
                text.trim().to_string()
            }
        };
        let custom_args = Self::parse_args(&self.k8s_custom_args_entry.text());
        rustconn_core::models::KubernetesConfig {
            kubeconfig,
            context,
            namespace,
            pod,
            container,
            shell,
            use_busybox: self.k8s_busybox_check.is_active(),
            busybox_image,
            custom_args,
        }
    }

    fn build_mosh_config(&self) -> rustconn_core::models::MoshConfig {
        // MOSH uses the main port spin for SSH port (general tab)
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "value range fits the target type and is non-negative by construction in this code path"
        )]
        let ssh_port_val = self.port_spin.value() as u16;
        let ssh_port = if ssh_port_val == 22 {
            None
        } else {
            Some(ssh_port_val)
        };
        let port_range = {
            let text = self.mosh_port_range_entry.text();
            if text.trim().is_empty() {
                None
            } else {
                Some(text.trim().to_string())
            }
        };
        let predict_mode = match self.mosh_predict_dropdown.selected() {
            1 => rustconn_core::models::MoshPredictMode::Always,
            2 => rustconn_core::models::MoshPredictMode::Never,
            _ => rustconn_core::models::MoshPredictMode::Adaptive,
        };
        let server_binary = {
            let text = self.mosh_server_binary_entry.text();
            if text.trim().is_empty() {
                None
            } else {
                Some(text.trim().to_string())
            }
        };
        rustconn_core::models::MoshConfig {
            ssh_port,
            port_range,
            server_binary,
            predict_mode,
            custom_args: Vec::new(),
            // MOSH shares the SSH page's Keyboard group, so the choice was
            // visible while MOSH was selected and belongs in MoshConfig — before
            // issue #271's follow-up it was read here by nobody and dropped.
            backspace_sends: BackspaceSends::from_index(self.ssh_backspace_dropdown.selected()),
            delete_sends: DeleteSends::from_index(self.ssh_delete_dropdown.selected()),
        }
    }

    fn build_web_config(&self) -> rustconn_core::models::WebConfig {
        use crate::dialogs::connection::web::browser_mode_from_combo_index;

        let browser = {
            let text = self.web_browser_entry.text();
            if text.trim().is_empty() {
                None
            } else {
                Some(text.trim().to_string())
            }
        };

        let browser_mode = browser_mode_from_combo_index(self.web_browser_mode_combo.selected());

        let user_agent = {
            let text = self.web_user_agent_row.text();
            if text.trim().is_empty() {
                None
            } else {
                Some(text.trim().to_string())
            }
        };

        // Start from what the dialog was populated with, so the two fields the
        // Web page has no widget for are carried over rather than rebuilt from
        // literals — `zoom_level` used to snap back to 100% and
        // `accept_invalid_certs` to false on every save. A new connection has no
        // seed and correctly gets the defaults.
        // The "(None)" first entry maps to a direct connection; any other index
        // resolves to the SSH connection id at that position (same shape as the
        // jump-host dropdowns).
        let tunnel_via = {
            let idx = self.web_tunnel_dropdown.selected() as usize;
            let conns = self.web_connections_data.borrow();
            conns.get(idx).and_then(|(id, _)| *id)
        };

        let trimmed = |row: &adw::EntryRow| {
            let text = row.text();
            (!text.trim().is_empty()).then(|| text.trim().to_string())
        };
        let socks_proxy_username = trimmed(self.web_socks_user_row);
        let socks_proxy_password_variable = trimmed(self.web_socks_password_var_row);
        let socks_proxy =
            rustconn_core::protocol::normalize_socks_proxy(&self.web_socks_proxy_row.text()).ok();

        rustconn_core::models::WebConfig {
            browser,
            private_mode: self.web_private_mode_switch.is_active(),
            browser_mode,
            javascript_enabled: self.web_javascript_switch.is_active(),
            user_agent,
            hide_floating_toolbar: !self.web_floating_toolbar_switch.is_active(),
            tunnel_via,
            socks_proxy,
            socks_proxy_username,
            socks_proxy_password_variable,
            ..self.web_config_seed.borrow().clone().unwrap_or_default()
        }
    }

    /// Reads the currently selected agent key from the agent-key dropdown.
    ///
    /// Returns the `(key_source, key_path, agent_key_fingerprint)` triple used
    /// by [`Self::build_ssh_config`]; falls back to `Default` when the dropdown
    /// selection is out of range (e.g. no keys loaded from the agent).
    fn ssh_agent_key_selection(&self) -> (SshKeySource, Option<PathBuf>, Option<String>) {
        let keys = self.ssh_agent_keys.borrow();
        let selected_idx = self.ssh_agent_key_dropdown.selected() as usize;
        keys.get(selected_idx)
            .map_or((SshKeySource::Default, None, None), |key| {
                (
                    SshKeySource::Agent {
                        fingerprint: key.fingerprint.clone(),
                        comment: key.comment.clone(),
                    },
                    None,
                    Some(key.fingerprint.clone()),
                )
            })
    }

    fn build_ssh_config(&self) -> SshConfig {
        let auth_method = match self.ssh_auth_dropdown.selected() {
            1 => SshAuthMethod::PublicKey,
            2 => SshAuthMethod::KeyboardInteractive,
            3 => SshAuthMethod::Agent,
            4 => SshAuthMethod::SecurityKey,
            _ => SshAuthMethod::Password, // 0 and any other value default to Password
        };

        // Derive the key material. Most auth methods follow the explicit
        // key-source selector, but SSH Agent and Security Key (FIDO2) auth
        // replace that selector in the UI with their own row (the agent-key
        // dropdown / the key-file entry). Their key material must therefore be
        // read from those rows directly — the key-source dropdown is hidden for
        // them and stays at its stale Default value, so consulting it would
        // silently drop the selected agent key or the sk key path.
        let (key_source, key_path, agent_key_fingerprint) = match auth_method {
            SshAuthMethod::Agent => self.ssh_agent_key_selection(),
            SshAuthMethod::SecurityKey => {
                let text = self.ssh_key_entry.text();
                if text.trim().is_empty() {
                    (SshKeySource::Default, None, None)
                } else {
                    let path = PathBuf::from(text.trim().to_string());
                    (SshKeySource::File { path: path.clone() }, Some(path), None)
                }
            }
            _ => match self.ssh_key_source_dropdown.selected() {
                1 => {
                    // File source
                    let text = self.ssh_key_entry.text();
                    if text.trim().is_empty() {
                        (SshKeySource::Default, None, None)
                    } else {
                        let path = PathBuf::from(text.trim().to_string());
                        (SshKeySource::File { path: path.clone() }, Some(path), None)
                    }
                }
                2 => self.ssh_agent_key_selection(),
                3 => (SshKeySource::Inherit, None, None),
                // Default (0) or any other value
                _ => (SshKeySource::Default, None, None),
            },
        };

        let startup_command = {
            let text = self.ssh_startup_entry.text();
            if text.trim().is_empty() {
                None
            } else {
                Some(text.trim().to_string())
            }
        };

        // Jump Host
        let jump_idx = self.ssh_jump_host_dropdown.selected() as usize;
        let connections = self.connections_data.borrow();
        let jump_host_id = if jump_idx < connections.len() {
            connections[jump_idx].0
        } else {
            None
        };

        // ProxyJump text entry
        let proxy_jump = self.ssh_proxy_entry.text();
        let proxy_jump_opt = if proxy_jump.trim().is_empty() {
            None
        } else {
            Some(proxy_jump.trim().to_string())
        };

        // ProxyCommand text entry
        let proxy_command = self.ssh_proxy_command_entry.text();
        let proxy_command_opt = if proxy_command.trim().is_empty() {
            None
        } else {
            Some(proxy_command.trim().to_string())
        };

        // PKCS#11 provider library path (hardware-token auth)
        let pkcs11_provider = {
            let text = self.ssh_pkcs11_entry.text();
            if text.trim().is_empty() {
                None
            } else {
                Some(text.trim().to_string())
            }
        };

        // SFTP remote directory override (empty → auto-detect home, issue #212)
        let remote_path = {
            let text = self.ssh_remote_path_entry.text();
            if text.trim().is_empty() {
                None
            } else {
                Some(text.trim().to_string())
            }
        };

        let custom_options = Self::parse_custom_options(&self.ssh_options_entry.text());

        let ssh_agent_socket = {
            let text = self.ssh_agent_socket_entry.text();
            if text.trim().is_empty() {
                None
            } else {
                Some(text.trim().to_string())
            }
        };

        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "value range fits the target type and is non-negative by construction in this code path"
        )]
        let keep_alive_interval = {
            let val = self.ssh_keep_alive_interval.value() as u32;
            if val == 0 { None } else { Some(val) }
        };
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "value range fits the target type and is non-negative by construction in this code path"
        )]
        let keep_alive_count_max = {
            let val = self.ssh_keep_alive_count_max.value() as u32;
            // Only store if keep-alive interval is set and count differs from default (3)
            if keep_alive_interval.is_some() && val != 3 {
                Some(val)
            } else if keep_alive_interval.is_some() {
                // Store default explicitly when interval is set
                Some(val)
            } else {
                None
            }
        };

        SshConfig {
            auth_method,
            key_path,
            key_source,
            agent_key_fingerprint,
            identities_only: self.ssh_identities_only.is_active(),
            proxy_jump: proxy_jump_opt,
            proxy_command: proxy_command_opt,
            pkcs11_provider,
            jump_host_id, // Add this field
            use_control_master: self.ssh_control_master.is_active(),
            agent_forwarding: self.ssh_agent_forwarding.is_active(),
            waypipe: self.ssh_waypipe.is_active(),
            x11_forwarding: self.ssh_x11_forwarding.is_active(),
            compression: self.ssh_compression.is_active(),
            verbose: self.ssh_verbose.is_active(),
            mptcp: self.ssh_mptcp.is_active(),
            custom_options,
            startup_command,
            port_forwards: self.ssh_port_forwards.borrow().clone(),
            ssh_agent_socket,
            keep_alive_interval,
            keep_alive_count_max,
            remote_path,
            backspace_sends: BackspaceSends::from_index(self.ssh_backspace_dropdown.selected()),
            delete_sends: DeleteSends::from_index(self.ssh_delete_dropdown.selected()),
            elevated: self.build_elevated_credentials(),
        }
    }

    /// Builds the SFTP configuration, which is an [`SshConfig`] with the erase
    /// modes taken from the connection rather than from the dropdowns.
    ///
    /// SFTP opens an `mc` file-manager tab that never applies the choice, so the
    /// editor hides the Keyboard group while SFTP is selected. The shared
    /// dropdowns may then be showing something the user set on the SSH or MOSH
    /// page, which must not be written here (issue #271).
    fn build_sftp_config(&self) -> SshConfig {
        let (backspace_sends, delete_sends) = self.sftp_erase_modes.get();
        SshConfig {
            backspace_sends,
            delete_sends,
            ..self.build_ssh_config()
        }
    }

    fn build_rdp_config(&self) -> RdpConfig {
        let client_mode = RdpClientMode::from_index(self.rdp_client_mode_dropdown.selected());
        let performance_mode =
            RdpPerformanceMode::from_index(self.rdp_performance_mode_dropdown.selected());

        let external_display_mode =
            RdpDisplayMode::from_index(self.rdp_display_mode_dropdown.selected());

        // Stored only when the display mode actually reads it. This used to be
        // written unconditionally, which is how every profile ended up carrying
        // the spin button's 1920x1080 default — the row is hidden unless a custom
        // resolution was asked for, so the value was never seen and never chosen,
        // and it then sized every external window regardless of the display.
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "value range fits the target type and is non-negative by construction in this code path"
        )]
        let resolution = external_display_mode.uses_stored_resolution().then(|| {
            Resolution::new(
                self.rdp_width_spin.value() as u32,
                self.rdp_height_spin.value() as u32,
            )
        });

        // Map dropdown index to color depth. Index 0 ("Negotiate") stores
        // `None`, so no `/bpp:` reaches FreeRDP (see #381): 0->None, 1->32,
        // 2->24, 3->16, 4->15, 5->8.
        let color_depth = match self.rdp_color_dropdown.selected() {
            2 => Some(24),
            3 => Some(16),
            4 => Some(15),
            5 => Some(8),
            0 => None,
            _ => Some(32), // 1 and any other value default to 32
        };

        let gateway = {
            let text = self.rdp_gateway_entry.text();
            if text.trim().is_empty() {
                None
            } else {
                #[expect(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "value range fits the target type and is non-negative by construction in this code path"
                )]
                let port = self.rdp_gateway_port_spin.value() as u16;
                let username_text = self.rdp_gateway_username_entry.text();
                let username = if username_text.trim().is_empty() {
                    None
                } else {
                    Some(username_text.trim().to_string())
                };
                Some(rustconn_core::models::RdpGateway {
                    hostname: text.trim().to_string(),
                    port,
                    username,
                })
            }
        };

        let custom_args = Self::parse_args(&self.rdp_custom_args_entry.text());

        // The legacy `audio_redirect` bool is written alongside the mode so an
        // older RustConn reading this profile still sees local redirection
        // correctly, and the Remmina/MobaXterm exporters keep working.
        let audio_mode = RdpAudioMode::from_index(self.rdp_audio_mode_dropdown.selected());
        let server_os =
            rustconn_core::models::RdpServerOs::from_index(self.rdp_server_os_dropdown.selected());

        // The legacy `clipboard_enabled` bool is written alongside the direction
        // (via `clipboard_direction.enabled()`) so an older RustConn and the
        // bool-only exporters stay correct.
        let rdp_clipboard_direction =
            RdpClipboardDirection::from_index(self.rdp_clipboard_row.selected());

        let shared_folders = self.rdp_shared_folders.borrow().clone();

        // The KDC Address, stored normalized. Kept while Kerberos is off so that
        // turning it back on restores the address; an invalid value is refused
        // by `validate` while Kerberos is on, and dropped here otherwise.
        let kdc_address = self.rdp_kdc_address_entry.text();
        let kdc_proxy_url = rustconn_core::rdp_client::normalize_kdc_url(&kdc_address)
            .ok()
            .flatten();

        RdpConfig {
            client_mode,
            performance_mode,
            graphics_mode: match self.rdp_graphics_mode_dropdown.selected() {
                1 => rustconn_core::rdp_client::graphics::GraphicsMode::Legacy,
                2 => rustconn_core::rdp_client::graphics::GraphicsMode::RemoteFx,
                _ => rustconn_core::rdp_client::graphics::GraphicsMode::Auto,
            },
            external_display_mode,
            // `validate` refuses a list with a token that is not a number, so the
            // empty fallback is only reached by code that skips validation; it
            // must not turn into a bad `/monitors:` argument.
            monitor_ids: rustconn_core::models::parse_monitor_ids(&self.rdp_monitors_entry.text())
                .unwrap_or_default(),
            resolution,
            color_depth,
            audio_redirect: audio_mode.is_local_playback(),
            audio_mode: Some(audio_mode),
            server_os,
            printer_enabled: self.rdp_printer_check.is_active(),
            gateway,
            shared_folders,
            custom_args,
            keyboard_layout: super::dialog::dropdown_index_to_klid(
                self.rdp_keyboard_layout_dropdown.selected(),
            ),
            freerdp_client_override: {
                let idx = self.rdp_freerdp_client_dropdown.selected() as usize;
                if idx == 0 {
                    None
                } else {
                    self.rdp_freerdp_clients_data.borrow().get(idx - 1).cloned()
                }
            },
            scale_override: ScaleOverride::from_index(self.rdp_scale_override_dropdown.selected()),
            disable_nla: self.rdp_disable_nla_check.is_active(),
            admin_session: self.rdp_admin_session_check.is_active(),
            view_only: self.rdp_view_only_check.is_active(),
            security_layer: rustconn_core::models::RdpSecurityLayer::from_index(
                self.rdp_security_layer_dropdown.selected(),
            ),
            tls_security_level: {
                let level = self.rdp_tls_security_level_spin.value() as u8;
                // Only store if non-default (level != 2) to keep config clean
                if level == 2 { None } else { Some(level) }
            },
            ignore_certificate: self.rdp_ignore_certificate_check.is_active(),
            clipboard_enabled: rdp_clipboard_direction.enabled(),
            clipboard_direction: Some(rdp_clipboard_direction),
            show_local_cursor: self.rdp_show_local_cursor_check.is_active(),
            hide_floating_toolbar: !self.rdp_floating_toolbar_check.is_active(),
            jiggler_enabled: self.rdp_jiggler_check.is_active(),
            jiggler_interval_secs: self.rdp_jiggler_interval_spin.value() as u32,
            jump_host_id: {
                let idx = self.rdp_jump_host_dropdown.selected() as usize;
                let conns = self.rdp_connections_data.borrow();
                if idx < conns.len() {
                    conns[idx].0
                } else {
                    None
                }
            },
            autotype_delay_ms: self.rdp_autotype_delay_spin.value() as u32,
            autotype_initial_delay_ms: self.rdp_autotype_initial_delay_spin.value() as u32,
            dynamic_resolution: self.rdp_dynamic_resolution_check.is_active(),
            smart_sizing: self.rdp_smart_sizing_check.is_active(),
            reconnect_on_resize: self.rdp_reconnect_on_resize_check.is_active(),
            mptcp: self.rdp_mptcp_check.is_active(),
            fido2_enabled: self.rdp_fido2_check.is_active(),
            microphone_enabled: self.rdp_microphone_check.is_active(),
            smartcard_enabled: self.rdp_smartcard_check.is_active(),
            load_balance_info: {
                let text = self.rdp_load_balance_entry.text();
                if text.trim().is_empty() {
                    None
                } else {
                    Some(text.trim().to_string())
                }
            },
            auto_reconnect: self.rdp_auto_reconnect_check.is_active(),
            keyboard_hook: rustconn_core::models::RdpKeyboardHook::from_index(
                self.rdp_keyboard_hook_dropdown.selected(),
            ),
            kerberos_enabled: self.rdp_kerberos_check.is_active(),
            kdc_proxy_url,
            script_paste_via_clipboard: true,
            remote_app_program: {
                let text = self.rdp_remote_app_program_entry.text();
                if text.trim().is_empty() {
                    None
                } else {
                    Some(text.trim().to_string())
                }
            },
            remote_app_args: {
                let text = self.rdp_remote_app_args_entry.text();
                if text.trim().is_empty() {
                    None
                } else {
                    Some(text.trim().to_string())
                }
            },
            remote_app_name: {
                let text = self.rdp_remote_app_name_entry.text();
                if text.trim().is_empty() {
                    None
                } else {
                    Some(text.trim().to_string())
                }
            },
        }
    }

    fn build_vnc_config(&self) -> VncConfig {
        let client_mode = VncClientMode::from_index(self.vnc_client_mode_dropdown.selected());
        let performance_mode =
            VncPerformanceMode::from_index(self.vnc_performance_mode_dropdown.selected());

        // VNC-1: Map dropdown index to encoding string
        // Items: ["Auto", "Tight", "ZRLE", "Hextile", "Raw", "CopyRect"]
        let encoding = match self.vnc_encoding_dropdown.selected() {
            1 => Some("tight".to_string()),
            2 => Some("zrle".to_string()),
            3 => Some("hextile".to_string()),
            4 => Some("raw".to_string()),
            5 => Some("copyrect".to_string()),
            _ => None, // Auto = no override
        };

        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "value range fits the target type and is non-negative by construction in this code path"
        )]
        let compression = Some(self.vnc_compression_spin.value() as u8);
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "value range fits the target type and is non-negative by construction in this code path"
        )]
        let quality = Some(self.vnc_quality_spin.value() as u8);

        let custom_args = Self::parse_args(&self.vnc_custom_args_entry.text());

        let desktop_size = VncDesktopSize::from_index(self.vnc_desktop_size_dropdown.selected());
        VncConfig {
            client_mode,
            performance_mode,
            encoding,
            compression,
            quality,
            view_only: self.vnc_view_only_check.is_active(),
            scaling: self.vnc_scaling_check.is_active(),
            clipboard_enabled: self.vnc_clipboard_check.is_active(),
            custom_args,
            vnc_viewer_override: {
                let idx = self.vnc_viewer_dropdown.selected() as usize;
                if idx == 0 {
                    None
                } else {
                    self.vnc_viewers_data.borrow().get(idx - 1).cloned()
                }
            },
            scale_override: ScaleOverride::from_index(self.vnc_scale_override_dropdown.selected()),
            show_local_cursor: self.vnc_show_local_cursor_check.is_active(),
            hide_floating_toolbar: !self.vnc_floating_toolbar_check.is_active(),
            jump_host_id: {
                let idx = self.vnc_jump_host_dropdown.selected() as usize;
                let conns = self.vnc_connections_data.borrow();
                if idx < conns.len() {
                    conns[idx].0
                } else {
                    None
                }
            },
            accept_certificate: self.vnc_accept_certificate_check.is_active(),
            mptcp: self.vnc_mptcp_check.is_active(),
            desktop_size,
            // Only a fixed size keeps its resolution: the stored 1920x1080
            // spin default must not ride along in every profile (the RDP rule).
            resolution: desktop_size.uses_stored_resolution().then(|| {
                Resolution::new(
                    self.vnc_resolution_width_spin.value_as_int().unsigned_abs(),
                    self.vnc_resolution_height_spin
                        .value_as_int()
                        .unsigned_abs(),
                )
            }),
        }
    }

    fn build_spice_config(&self) -> SpiceConfig {
        let ca_cert_path = {
            let text = self.spice_ca_cert_entry.text();
            if text.trim().is_empty() {
                None
            } else {
                Some(PathBuf::from(text.trim().to_string()))
            }
        };

        // Map dropdown index to compression mode: 0->Auto, 1->Off, 2->Glz, 3->Lz, 4->Quic
        let image_compression = match self.spice_compression_dropdown.selected() {
            1 => Some(SpiceImageCompression::Off),
            2 => Some(SpiceImageCompression::Glz),
            3 => Some(SpiceImageCompression::Lz),
            4 => Some(SpiceImageCompression::Quic),
            _ => Some(SpiceImageCompression::Auto), // 0 and any other value default to Auto
        };

        let unix_socket_path = spice_unix_socket_path(
            self.spice_unix_socket_check.is_active(),
            &self.spice_socket_path_entry.text(),
        );

        SpiceConfig {
            tls_enabled: self.spice_tls_check.is_active(),
            ca_cert_path,
            skip_cert_verify: self.spice_skip_verify_check.is_active(),
            usb_redirection: self.spice_usb_check.is_active(),
            shared_folders: self.spice_shared_folders.borrow().clone(),
            clipboard_enabled: self.spice_clipboard_check.is_active(),
            image_compression,
            proxy: {
                let text = self.spice_proxy_entry.text();
                if text.trim().is_empty() {
                    None
                } else {
                    Some(text.trim().to_string())
                }
            },
            show_local_cursor: self.spice_show_local_cursor_check.is_active(),
            jump_host_id: if unix_socket_path.is_some() {
                // Socket mode is local — jump host does not apply
                None
            } else {
                let idx = self.spice_jump_host_dropdown.selected() as usize;
                let conns = self.spice_connections_data.borrow();
                if idx < conns.len() {
                    conns[idx].0
                } else {
                    None
                }
            },
            unix_socket_path,
        }
    }

    fn parse_custom_options(text: &str) -> HashMap<String, String> {
        rustconn_core::dialog_utils::parse_custom_options(text)
    }

    fn parse_args(text: &str) -> Vec<String> {
        rustconn_core::dialog_utils::parse_args(text)
    }

    /// Builds elevated credentials from the SSH privilege escalation settings.
    ///
    /// Patterns are newline-separated, not comma-separated: a regex may contain a
    /// comma — `\w{1,3}` is the ordinary case — and splitting on it would cut such
    /// a pattern into two unusable halves.
    fn build_elevated_credentials(&self) -> Option<rustconn_core::models::ElevatedCredentials> {
        if !self.ssh_elevated_switch.is_active() {
            return None;
        }

        let custom_prompts = {
            let buffer = self.ssh_elevated_prompts_view.buffer();
            let text = buffer.text(&buffer.start_iter(), &buffer.end_iter(), false);
            text.lines()
                .map(|line| line.trim().to_string())
                .filter(|line| !line.is_empty())
                .collect()
        };

        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "the adjustment clamps the spin row to 0..=5000, so the value is a small non-negative integer"
        )]
        let delay_ms = self.ssh_elevated_delay_spin.value() as u32;

        Some(rustconn_core::models::ElevatedCredentials {
            enabled: true,
            custom_prompts,
            delay_ms,
        })
    }
}

/// Returns the default SSH public key path (~/.ssh/id_rsa.pub)
fn default_ssh_pub_key_path() -> PathBuf {
    dirs::home_dir().unwrap_or_default().join(".ssh/id_rsa.pub")
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::spice_unix_socket_path;

    #[test]
    fn spice_socket_needs_the_switch_and_a_path() {
        assert_eq!(
            spice_unix_socket_path(true, " /run/vm.sock "),
            Some(PathBuf::from("/run/vm.sock"))
        );
        assert_eq!(spice_unix_socket_path(true, "  "), None);
        assert_eq!(spice_unix_socket_path(false, "/run/vm.sock"), None);
    }
}
