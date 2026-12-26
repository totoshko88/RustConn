//! Flatpak Components Dialog
//!
//! This dialog allows users to download and manage external CLI components
//! when running in Flatpak sandbox. It is only visible in Flatpak environment.
//!
//! Features:
//! - Download progress with percentage
//! - Cancel button for long downloads
//! - User-friendly error messages via toast
//! - SHA256 verification where a hash exists; components installed without a
//!   hash check carry an "Unverified" badge (`rustconn_core::protocol::is_unverified`)

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use gtk4::prelude::*;
use gtk4::{
    Align, Box as GtkBox, Button, Label, Orientation, PolicyType, ScrolledWindow, Spinner, glib,
};
use libadwaita as adw;
use rustconn_core::cli_download::{
    ComponentCategory, DownloadCancellation, DownloadableComponent, InstallMethod, NativeArch,
    NativeOs, get_available_components, get_installation_status, get_user_friendly_error,
    install_component, uninstall_component, update_component,
};
use rustconn_core::{ChecksumPolicy, can_install_here, is_sandboxed};

use crate::async_utils::spawn_async;
use crate::dialogs::widgets::dialog_pack_action;
use crate::i18n::i18n;

/// Dialog for managing Flatpak components
///
/// Note: `component_rows` field is kept alive for GTK widget lifecycle.
/// The rows contain GTK widgets that must remain valid while the dialog is open.
pub struct FlatpakComponentsDialog {
    /// The dialog
    dialog: adw::Dialog,
    /// Toast overlay for notifications
    toast_overlay: adw::ToastOverlay,
    /// List of component rows for updating status
    /// Note: This field appears unused but is required to keep GTK widgets alive
    #[expect(
        dead_code,
        reason = "kept alive for GTK widget lifecycle / future API exposure"
    )]
    component_rows: Rc<RefCell<Vec<ComponentRow>>>,
    /// Parent widget for presenting
    parent: Option<gtk4::Widget>,
}

struct ComponentRow {
    component_id: &'static str,
    status_label: Label,
    action_button: Button,
    update_button: Button,
    cancel_button: Button,
    spinner: Spinner,
    cancel_token: Rc<RefCell<Option<DownloadCancellation>>>,
}

impl FlatpakComponentsDialog {
    /// Create a new components dialog
    ///
    /// Returns `None` where managed installs are unavailable (native macOS
    /// until EC-3b).
    #[must_use]
    pub fn new(parent: Option<&impl IsA<gtk4::Window>>) -> Option<Self> {
        if !can_install_here() {
            return None;
        }

        let dialog = adw::Dialog::builder()
            .title(i18n("Components"))
            .content_width(600)
            .content_height(500)
            .build();

        let toast_overlay = adw::ToastOverlay::new();
        let component_rows = Rc::new(RefCell::new(Vec::new()));

        let content = Self::build_content(&component_rows);
        toast_overlay.set_child(Some(&content));

        let toolbar_view = adw::ToolbarView::new();
        toolbar_view.add_top_bar(&Self::build_header_bar(&component_rows));
        toolbar_view.set_content(Some(&toast_overlay));

        dialog.set_child(Some(&toolbar_view));

        let stored_parent: Option<gtk4::Widget> =
            parent.map(|p| p.clone().upcast::<gtk4::Window>().upcast::<gtk4::Widget>());

        Some(Self {
            dialog,
            toast_overlay,
            component_rows,
            parent: stored_parent,
        })
    }

    fn build_header_bar(component_rows: &Rc<RefCell<Vec<ComponentRow>>>) -> adw::HeaderBar {
        let header = adw::HeaderBar::new();

        // Refresh All button on the left (GNOME HIG)
        let refresh_btn = Button::from_icon_name("view-refresh-symbolic");
        refresh_btn.set_tooltip_text(Some(&i18n("Update All")));
        refresh_btn.update_property(&[gtk4::accessible::Property::Label(&i18n("Update All"))]);

        let rows_clone = component_rows.clone();
        refresh_btn.connect_clicked(move |_| {
            let rows = rows_clone.borrow();
            for info in rows.iter() {
                // Only update installed & downloadable components
                let is_installed = info
                    .action_button
                    .label()
                    .is_some_and(|l| l == i18n("Remove"));
                if is_installed && info.update_button.is_visible() {
                    info.update_button.emit_clicked();
                }
            }
        });
        dialog_pack_action(&header, &refresh_btn);

        header
    }

    fn build_content(component_rows: &Rc<RefCell<Vec<ComponentRow>>>) -> GtkBox {
        let content = GtkBox::new(Orientation::Vertical, 0);

        let scrolled = ScrolledWindow::builder()
            .vexpand(true)
            .hscrollbar_policy(PolicyType::Never)
            .build();

        let clamp = adw::Clamp::builder()
            .maximum_size(600)
            .margin_start(12)
            .margin_end(12)
            .margin_top(12)
            .margin_bottom(12)
            .build();

        let inner = GtkBox::new(Orientation::Vertical, 24);

        // Info banner
        let info_banner = crate::toast::plain_banner(&if is_sandboxed() {
            i18n(
                "Showing sandbox-compatible components only. Rows marked Unverified are installed without a SHA256 hash check.",
            )
        } else {
            i18n(
                "Managed components are installed in your user data directory and used only when the system tool is missing.",
            )
        });
        info_banner.set_revealed(true);
        inner.append(&info_banner);

        // Protocol clients section — may be empty in Flatpak
        // since xfreerdp/vncviewer need host display access
        let protocol_group = Self::build_category_group(
            &i18n("Protocol Clients"),
            &i18n(
                "Optional for external RDP/VNC/SPICE connections. \
             Embedded clients (IronRDP, vnc-rs) are preferred.",
            ),
            ComponentCategory::ProtocolClient,
            component_rows,
        );
        if Self::category_has_visible_components(ComponentCategory::ProtocolClient) {
            inner.append(&protocol_group);
        }

        // Zero Trust section
        let zerotrust_group = Self::build_category_group(
            &i18n("Zero Trust CLIs"),
            &i18n("Required for Zero Trust connections (AWS SSM, GCP IAP, Azure Bastion, etc.)"),
            ComponentCategory::ZeroTrust,
            component_rows,
        );
        if Self::category_has_visible_components(ComponentCategory::ZeroTrust) {
            inner.append(&zerotrust_group);
        }

        // Password managers section
        let password_group = Self::build_category_group(
            &i18n("Password Manager CLIs"),
            &i18n("Required for Bitwarden, 1Password and Proton Pass integration"),
            ComponentCategory::PasswordManager,
            component_rows,
        );
        if Self::category_has_visible_components(ComponentCategory::PasswordManager) {
            inner.append(&password_group);
        }

        // Container orchestration section
        let k8s_group = Self::build_category_group(
            &i18n("Container Orchestration"),
            &i18n("Required for Kubernetes pod shell connections"),
            ComponentCategory::ContainerOrchestration,
            component_rows,
        );
        if Self::category_has_visible_components(ComponentCategory::ContainerOrchestration) {
            inner.append(&k8s_group);
        }

        // Libraries for Run Local Script
        let scripts_group = Self::build_category_group(
            &i18n("Remote Scripts"),
            &i18n("Required to run PowerShell scripts on WinRM hosts with Run Local Script"),
            ComponentCategory::ScriptRunner,
            component_rows,
        );
        if Self::category_has_visible_components(ComponentCategory::ScriptRunner) {
            inner.append(&scripts_group);
        }

        clamp.set_child(Some(&inner));
        scrolled.set_child(Some(&clamp));
        content.append(&scrolled);

        content
    }

    /// Components this environment can install: the sandbox list in a sandbox,
    /// the native allow-list on a native host.
    fn available_components() -> Vec<&'static DownloadableComponent> {
        let available = get_available_components();
        if is_sandboxed() {
            available
                .into_iter()
                .filter(|c| c.is_downloadable())
                .collect()
        } else {
            available
        }
    }

    /// Returns `true` if a category has any component to display.
    fn category_has_visible_components(category: ComponentCategory) -> bool {
        Self::available_components()
            .into_iter()
            .any(|c| c.category == category)
    }

    fn build_category_group(
        title: &str,
        description: &str,
        category: ComponentCategory,
        component_rows: &Rc<RefCell<Vec<ComponentRow>>>,
    ) -> adw::PreferencesGroup {
        let group = adw::PreferencesGroup::builder()
            .title(title)
            .description(description)
            .build();

        let components: Vec<_> = Self::available_components()
            .into_iter()
            .filter(|c| c.category == category)
            .collect();
        let status = get_installation_status();

        for component in components {
            let is_installed = status
                .iter()
                .find(|(c, _)| c.id == component.id)
                .is_some_and(|(_, installed)| *installed);

            let row = Self::build_component_row(component, is_installed, component_rows);
            group.add(&row);
        }

        group
    }

    fn build_component_row(
        component: &'static DownloadableComponent,
        is_installed: bool,
        component_rows: &Rc<RefCell<Vec<ComponentRow>>>,
    ) -> adw::ActionRow {
        let row = adw::ActionRow::builder()
            .title(component.name)
            .subtitle(component.description)
            .build();

        // Badge, size and status share one stacked suffix: three side-by-side
        // labels left no room for the title in a 360 px dialog.
        let info_box = GtkBox::new(Orientation::Vertical, 2);
        info_box.set_valign(Align::Center);
        info_box.set_halign(Align::End);

        // Installed without a hash check: say so, in words and not only in colour.
        if rustconn_core::protocol::is_unverified(component) {
            let tooltip = if component.install_method == InstallMethod::Gem {
                i18n(GEM_CHECKSUM_TEXT)
            } else {
                i18n("Installed without a SHA256 hash check")
            };
            let badge = Label::builder()
                .label(i18n("Unverified"))
                .css_classes(["warning", "caption"])
                .tooltip_text(tooltip)
                .build();
            badge.set_halign(Align::End);
            info_box.append(&badge);
        }

        // Size hint label
        let size_label = Label::builder()
            .label(component.size_hint)
            .css_classes(["dim-label"])
            .build();
        size_label.set_halign(Align::End);
        info_box.append(&size_label);

        // Status label — show version when installed and available
        let installed_text = if is_installed {
            if let Some(ver) = component.pinned_version {
                format!("{} ({})", i18n("Installed"), ver)
            } else {
                i18n("Installed")
            }
        } else {
            String::new()
        };
        let status_label = Label::builder()
            .label(&installed_text)
            .css_classes(if is_installed {
                vec!["success"]
            } else {
                vec![]
            })
            .build();
        status_label.set_halign(Align::End);
        info_box.append(&status_label);
        row.add_suffix(&info_box);

        // Spinner (hidden by default)
        let spinner = Spinner::builder()
            .valign(Align::Center)
            .visible(false)
            .build();
        row.add_suffix(&spinner);

        // Cancel button (hidden by default)
        let cancel_button = Button::builder()
            .icon_name("process-stop-symbolic")
            .tooltip_text(i18n("Cancel"))
            .valign(Align::Center)
            .visible(false)
            .build();
        cancel_button.add_css_class("flat");
        cancel_button.update_property(&[gtk4::accessible::Property::Label(&i18n(
            "Cancel component operation",
        ))]);
        row.add_suffix(&cancel_button);

        // Update button (visible only when installed and downloadable)
        let update_button = Button::builder()
            .icon_name("view-refresh-symbolic")
            .tooltip_text(i18n("Update"))
            .valign(Align::Center)
            .visible(is_installed && component.is_downloadable())
            .build();
        update_button.add_css_class("flat");
        update_button
            .update_property(&[gtk4::accessible::Property::Label(&i18n("Update component"))]);
        row.add_suffix(&update_button);

        // Action button (Install/Remove)
        let action_button = Button::builder().valign(Align::Center).build();

        if is_installed {
            action_button.set_label(&i18n("Remove"));
            action_button.add_css_class("destructive-action");
        } else if component.is_downloadable() {
            action_button.set_label(&i18n("Install"));
            action_button.add_css_class("suggested-action");
        } else {
            action_button.set_label(&i18n("N/A"));
            action_button.set_sensitive(false);
            action_button.set_tooltip_text(Some(&i18n("Not available for download")));
        }

        // Store row info for updates
        let cancel_token: Rc<RefCell<Option<DownloadCancellation>>> = Rc::new(RefCell::new(None));

        let row_info = ComponentRow {
            component_id: component.id,
            status_label: status_label.clone(),
            action_button: action_button.clone(),
            update_button: update_button.clone(),
            cancel_button: cancel_button.clone(),
            spinner: spinner.clone(),
            cancel_token: cancel_token.clone(),
        };
        component_rows.borrow_mut().push(row_info);

        // Connect cancel button
        let token_for_cancel = cancel_token.clone();
        cancel_button.connect_clicked(move |_| {
            if let Some(token) = token_for_cancel.borrow().as_ref() {
                token.cancel();
            }
        });

        // Connect action button click (Install/Remove)
        let rows_clone = component_rows.clone();
        action_button.connect_clicked(move |button| {
            let is_currently_installed = button.label().is_some_and(|l| l == i18n("Remove"));
            if !is_currently_installed
                && !is_sandboxed()
                && let Some(window) = button.root().and_downcast::<gtk4::Window>()
            {
                Self::confirm_native_action(&window, component, false, rows_clone.clone());
                return;
            }
            Self::handle_action_click(component, is_currently_installed, false, &rows_clone);
        });

        // Connect update button click
        let rows_for_update = component_rows.clone();
        let update_button_for_click = update_button.clone();
        update_button.connect_clicked(move |_| {
            if !is_sandboxed()
                && let Some(window) = update_button_for_click
                    .root()
                    .and_downcast::<gtk4::Window>()
            {
                Self::confirm_native_action(&window, component, true, rows_for_update.clone());
                return;
            }
            Self::handle_action_click(component, false, true, &rows_for_update);
        });

        row.add_suffix(&action_button);
        row
    }

    /// Asks before a native managed install/update. The body names the source,
    /// version, size and checksum status; the checksum sentence is the honest
    /// one for `Published` (same vendor, corruption not compromise).
    fn confirm_native_action(
        window: &gtk4::Window,
        component: &'static DownloadableComponent,
        is_update: bool,
        rows: Rc<RefCell<Vec<ComponentRow>>>,
    ) {
        let action = if is_update {
            i18n("Update")
        } else {
            i18n("Install")
        };
        let heading = format!("{action} {}?", component.name);
        let build = NativeOs::current()
            .zip(NativeArch::current())
            .and_then(|(os, arch)| component.native_build_for(os, arch));
        let text = native_consent_text(component, build);
        let body = format!(
            "{}: {}\n{}: {}\n{}: {}\n{}",
            i18n("URL"),
            text.url,
            i18n("Version"),
            text.version,
            i18n("Size"),
            text.size,
            i18n(text.checksum),
        );
        crate::alert::show_confirm(window, &heading, &body, &action, false, move |confirmed| {
            if confirmed {
                Self::handle_action_click(component, false, is_update, &rows);
            }
        });
    }

    fn handle_action_click(
        component: &'static DownloadableComponent,
        is_uninstall: bool,
        is_update: bool,
        rows: &Rc<RefCell<Vec<ComponentRow>>>,
    ) {
        // Find our row info and update UI
        {
            let rows_ref = rows.borrow();
            if let Some(info) = rows_ref.iter().find(|r| r.component_id == component.id) {
                info.action_button.set_sensitive(false);
                info.update_button.set_sensitive(false);
                info.status_label.set_label("...");

                if !is_uninstall {
                    // Show spinner and cancel button for install/update
                    info.spinner.set_visible(true);
                    info.spinner.start();
                    info.cancel_button.set_visible(true);

                    // Create new cancellation token
                    let token = DownloadCancellation::new();
                    *info.cancel_token.borrow_mut() = Some(token);
                }
            }
        }

        let rows_for_callback = rows.clone();

        if is_uninstall {
            // Uninstall
            spawn_async(async move {
                let result = uninstall_component(component).await;
                glib::idle_add_local_once(move || {
                    Self::update_row_after_action(&rows_for_callback, component.id, result, false);
                });
            });
        } else if is_update {
            // Update
            let component_id = component.id;
            let cancel_token = {
                let rows_ref = rows.borrow();
                rows_ref
                    .iter()
                    .find(|r| r.component_id == component_id)
                    .and_then(|info| info.cancel_token.borrow().clone())
                    .unwrap_or_default()
            };

            spawn_async(async move {
                let result = update_component(component, None, cancel_token).await;
                glib::idle_add_local_once(move || {
                    Self::update_row_after_action(
                        &rows_for_callback,
                        component.id,
                        result.map(|_| ()),
                        true,
                    );
                });
            });
        } else {
            // Install
            let component_id = component.id;
            let cancel_token = {
                let rows_ref = rows.borrow();
                rows_ref
                    .iter()
                    .find(|r| r.component_id == component_id)
                    .and_then(|info| info.cancel_token.borrow().clone())
                    .unwrap_or_default()
            };

            spawn_async(async move {
                let result = install_component(component, None, cancel_token).await;
                glib::idle_add_local_once(move || {
                    Self::update_row_after_action(
                        &rows_for_callback,
                        component.id,
                        result.map(|_| ()),
                        true,
                    );
                });
            });
        }
    }

    fn update_row_after_action(
        rows: &Rc<RefCell<Vec<ComponentRow>>>,
        component_id: &str,
        result: Result<(), rustconn_core::cli_download::CliDownloadError>,
        was_install: bool,
    ) {
        let rows_ref = rows.borrow();
        let row_info = rows_ref.iter().find(|r| r.component_id == component_id);

        // Get component to check if downloadable
        let component = rustconn_core::cli_download::get_component(component_id);

        if let Some(info) = row_info {
            // Hide progress UI
            info.spinner.stop();
            info.spinner.set_visible(false);
            info.cancel_button.set_visible(false);
            info.action_button.set_sensitive(true);
            info.update_button.set_sensitive(true);

            // Clear cancel token
            *info.cancel_token.borrow_mut() = None;

            match result {
                Ok(()) => {
                    let is_now_installed = was_install;
                    let installed_label = if is_now_installed {
                        if let Some(ver) = component.and_then(|c| c.pinned_version) {
                            format!("{} ({})", i18n("Installed"), ver)
                        } else {
                            i18n("Installed")
                        }
                    } else {
                        String::new()
                    };
                    info.status_label.set_label(&installed_label);
                    info.status_label.remove_css_class("error");

                    if is_now_installed {
                        info.status_label.add_css_class("success");
                        info.action_button.set_label(&i18n("Remove"));
                        info.action_button.remove_css_class("suggested-action");
                        info.action_button.add_css_class("destructive-action");
                        // Show update button if component is downloadable
                        let is_downloadable = component.is_some_and(|c| c.is_downloadable());
                        info.update_button.set_visible(is_downloadable);
                    } else {
                        info.status_label.remove_css_class("success");
                        info.action_button.set_label(&i18n("Install"));
                        info.action_button.remove_css_class("destructive-action");
                        info.action_button.add_css_class("suggested-action");
                        // Hide update button when not installed
                        info.update_button.set_visible(false);
                    }
                }
                Err(ref error) => {
                    // Log technical details
                    tracing::error!(?error, "Component {} action failed", component_id);

                    // Show user-friendly message
                    let user_msg = get_user_friendly_error(error);
                    info.status_label.set_label(&i18n("Failed"));
                    info.status_label.remove_css_class("success");
                    info.status_label.add_css_class("error");

                    // Show toast with user-friendly error
                    // Note: We can't access toast_overlay here, so we just update the label
                    info.status_label.set_tooltip_text(Some(&user_msg));
                }
            }
        }
    }

    /// Show the dialog
    pub fn present(&self) {
        self.dialog
            .present(self.parent.as_ref().map(|w| w as &gtk4::Widget));
    }

    /// Show a toast message
    pub fn show_toast(&self, message: &str) {
        self.toast_overlay
            .add_toast(crate::toast::plain_toast(message));
    }

    /// Get toast overlay for external error display
    #[must_use]
    pub fn toast_overlay(&self) -> &adw::ToastOverlay {
        &self.toast_overlay
    }
}

/// Check if the external components menu should be visible.
///
/// Visible where managed installs are available: a confined sandbox (snap or
/// Flatpak) or native Linux (EC-3a). macOS native is EC-3b.
#[must_use]
pub fn should_show_flatpak_components_menu() -> bool {
    can_install_here()
}

/// What the native consent dialog says about one component.
#[derive(Debug, Clone, PartialEq, Eq)]
struct NativeConsentText {
    url: String,
    version: String,
    size: String,
    checksum: &'static str,
}

/// Builds the consent facts from registry data. `build` is the resolved native
/// build, or `None` when the component has none for this host; unknown values
/// are shown as "unknown", never invented.
fn native_consent_text(
    component: &DownloadableComponent,
    build: Option<&rustconn_core::cli_download::NativeBuild>,
) -> NativeConsentText {
    let unknown = || "unknown".to_string();
    NativeConsentText {
        url: build.map_or_else(unknown, |build| build.url.to_string()),
        version: component
            .pinned_version
            .map_or_else(unknown, str::to_string),
        size: if component.size_hint.is_empty() {
            unknown()
        } else {
            component.size_hint.to_string()
        },
        checksum: match component.checksum {
            ChecksumPolicy::Static(_) if component.install_method == InstallMethod::Gem => {
                GEM_CHECKSUM_TEXT
            }
            ChecksumPolicy::Static(_) => "Verified against a pinned SHA256 checksum.",
            ChecksumPolicy::Published => {
                "Checksum fetched from the vendor at install time; this catches corruption, not a compromised vendor."
            }
            ChecksumPolicy::SkipLatest | ChecksumPolicy::None => {
                "Installed without a SHA256 hash check"
            }
        },
    }
}

/// What the checksum covers for a gem install.
const GEM_CHECKSUM_TEXT: &str = "The gem file is checked against a pinned SHA256 checksum. Its dependencies are downloaded from rubygems.org and are not checked.";

/// Never called: the checksum sentences are chosen at runtime, so make them
/// visible to `xgettext`.
fn _consent_markers() {
    i18n(
        "The gem file is checked against a pinned SHA256 checksum. Its dependencies are downloaded from rubygems.org and are not checked.",
    );
    i18n("Verified against a pinned SHA256 checksum.");
    i18n(
        "Checksum fetched from the vendor at install time; this catches corruption, not a compromised vendor.",
    );
    i18n("Installed without a SHA256 hash check");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn consent_names_the_download_and_its_checksum_status() {
        let kubectl = rustconn_core::cli_download::get_component("kubectl").expect("kubectl");
        let text = native_consent_text(
            kubectl,
            kubectl.native_build_for(NativeOs::Linux, NativeArch::X86_64),
        );
        assert_eq!(text.url, "https://dl.k8s.io/release/stable.txt");
        assert_eq!(text.version, "unknown");
        assert_eq!(text.size, "~50 MB");
        assert!(text.checksum.contains("corruption"));
        assert!(text.checksum.contains("not a compromised vendor"));

        let vnc = rustconn_core::cli_download::get_component("vncviewer").expect("vncviewer");
        let text = native_consent_text(
            vnc,
            vnc.native_build_for(NativeOs::Linux, NativeArch::X86_64),
        );
        assert_eq!(text.version, "1.16.2");
        assert!(text.checksum.contains("pinned"));
        let gem = rustconn_core::cli_download::get_component("evil-winrm").expect("evil-winrm");
        let text = native_consent_text(
            gem,
            gem.native_build_for(NativeOs::Linux, NativeArch::X86_64),
        );
        assert_eq!(text.version, "4.1");
        assert!(text.url.ends_with("evil-winrm-4.1.gem"));
        assert!(text.checksum.contains("dependencies"));
        // No aarch64 build: the URL is unknown rather than invented.
        assert_eq!(
            native_consent_text(
                vnc,
                vnc.native_build_for(NativeOs::Linux, NativeArch::Aarch64)
            )
            .url,
            "unknown"
        );
    }
}
