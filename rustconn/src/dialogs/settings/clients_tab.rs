//! Clients detection tab using libadwaita components
//!
//! Client detection is performed asynchronously to avoid blocking the UI thread.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use adw::prelude::*;
use gtk4::prelude::*;
use gtk4::{Align, Button, Label, Spinner, glib};
use libadwaita as adw;
use rustconn_core::protocol::{ClientDetectionResult, HostInfo, install_plan};

use crate::async_utils::spawn_async;
use crate::i18n::{i18n, i18n_f};

/// Client detection info for async loading
#[derive(Clone)]
struct ClientInfo {
    title: String,
    name: String,
    installed: bool,
    version: Option<String>,
    path: Option<String>,
    install_hint: InstallHint,
    /// For protocols with embedded support, show as available even without external client
    has_embedded: bool,
    /// Name of the embedded implementation
    embedded_name: Option<String>,
    /// Registry id for the Install... action, when the row has one.
    component_id: Option<&'static str>,
}

/// What a row says when its client is missing, kept in English until the row
/// is drawn: detection runs on a worker thread, translation on the GTK one.
#[derive(Clone)]
enum InstallHint {
    /// A sentence, translated with `i18n()` when shown. Each one shown has a
    /// marker in [`_install_hint_markers`] so `xgettext` sees it. Rows that
    /// have an Install... button leave it empty: the dialog carries the advice.
    Text(String),
}

impl InstallHint {
    fn text(hint: &str) -> Self {
        Self::Text(hint.to_owned())
    }

    fn is_empty(&self) -> bool {
        match self {
            Self::Text(text) => text.is_empty(),
        }
    }

    fn translated(&self) -> String {
        match self {
            Self::Text(text) if text.is_empty() => String::new(),
            Self::Text(text) => i18n(text),
        }
    }
}

/// Never called: makes the row titles and hints that reach `i18n()` through a
/// variable visible to `xgettext`. The SSH, RDP and VNC hints are left out on
/// purpose: those rows show the embedded client instead, so their hint is never
/// drawn.
fn _install_hint_markers() {
    i18n("SSH Client");
    i18n("RDP Client");
    i18n("VNC Client");
    i18n("SPICE Client");
    i18n("WinRM Client");
    i18n("SFTP Client");
    i18n("Install FileZilla to open SFTP in a file-transfer app");
    i18n("Required for AWS SSM sessions");
}

/// The `use_openh264` value currently on disk (the Media Codecs switch writes
/// it directly), or `None` when the settings file cannot be read.
pub fn persisted_use_openh264() -> Option<bool> {
    rustconn_core::config::ConfigManager::new()
        .ok()?
        .load_settings()
        .ok()
        .map(|s| s.connection.use_openh264)
}

/// Creates the clients detection page using AdwPreferencesPage
/// Client detection is performed asynchronously after the page is shown.
pub fn create_clients_page() -> adw::PreferencesPage {
    // One host reading for the whole page: every row's Install... action uses
    // it, so a refresh does not re-read os-release per row.
    let host = HostInfo::detect();

    let page = adw::PreferencesPage::builder()
        .title(i18n("Clients"))
        .icon_name("preferences-system-symbolic")
        .build();

    // === Core Clients Group ===
    let core_group = adw::PreferencesGroup::builder()
        .title(i18n("Core Clients"))
        .description(i18n("Essential connection clients"))
        .build();

    // Add placeholder rows with spinners
    let ssh_row = create_loading_row("SSH Client");
    let rdp_row = create_loading_row("RDP Client");
    let vnc_row = create_loading_row("VNC Client");
    let spice_row = create_loading_row("SPICE Client");
    let waypipe_row = create_loading_row("Waypipe");
    let winrm_row = create_loading_row("WinRM Client");
    let sftp_row = create_loading_row("SFTP Client");

    core_group.add(&ssh_row);
    core_group.add(&rdp_row);
    core_group.add(&vnc_row);
    core_group.add(&spice_row);
    core_group.add(&waypipe_row);
    core_group.add(&winrm_row);
    core_group.add(&sftp_row);

    page.add(&core_group);

    // === Zero Trust Clients Group ===
    let zerotrust_group = adw::PreferencesGroup::builder()
        .title(i18n("Zero Trust Clients"))
        .description(i18n("Cloud provider CLI tools"))
        .build();

    let zerotrust_names = [
        "AWS CLI",
        "AWS SSM Plugin",
        "Google Cloud CLI",
        "Azure CLI",
        "OCI CLI",
        "Cloudflare CLI",
        "Teleport CLI",
        "Tailscale CLI",
        "Boundary CLI",
        "Hoop.dev CLI",
    ];

    let mut zerotrust_rows = Vec::new();
    for name in &zerotrust_names {
        let row = create_loading_row(name);
        zerotrust_group.add(&row);
        zerotrust_rows.push(row);
    }

    page.add(&zerotrust_group);

    // === Container Orchestration Group ===
    let k8s_group = adw::PreferencesGroup::builder()
        .title(i18n("Container Orchestration"))
        .description(i18n("Kubernetes CLI tools"))
        .build();

    let kubectl_row = create_loading_row("kubectl");
    k8s_group.add(&kubectl_row);

    page.add(&k8s_group);

    // === Media Codecs Group (H.264 for RDP GFX) ===
    //
    // On a packaged install the RDP GFX H.264 decoder can only load Cisco's own
    // published OpenH264 binary — distribution builds are refused by the
    // loader's SHA-256 allow-list. Cisco holds the MPEG-LA patent licence for
    // the binary a user downloads on demand from its CDN, so this is a strictly
    // user-initiated, consent-gated download (openh264.org binary licence).
    if rustconn_core::rdp_client::openh264_download::artifact().is_some() {
        let codec_group = adw::PreferencesGroup::builder()
            .title(i18n("Media Codecs"))
            .description(i18n(
                "OpenH264 Video Codec provided by Cisco Systems, Inc. — optional H.264 decoder for RDP graphics (GFX) sessions.",
            ))
            .build();

        // Enable/disable switch. The OpenH264 binary licence requires the codec
        // to be switchable off and back on without re-downloading; this persists
        // `ConnectionSettings::use_openh264` and gates the loader at runtime.
        let use_openh264 = rustconn_core::config::ConfigManager::new()
            .ok()
            .and_then(|m| m.load_settings().ok())
            .is_none_or(|s| s.connection.use_openh264);
        rustconn_core::rdp_client::openh264_download::set_openh264_enabled(use_openh264);

        let use_row = adw::SwitchRow::builder()
            .title(i18n("Use OpenH264"))
            .subtitle(i18n(
                "Decode H.264 in RDP GFX sessions with the Cisco codec when it is installed.",
            ))
            .active(use_openh264)
            .build();
        // `set_active` below re-enters this handler; the flag stops that second
        // call from saving again.
        let reverting = std::rc::Rc::new(std::cell::Cell::new(false));
        use_row.connect_active_notify(move |row| {
            if reverting.get() {
                return;
            }
            let enabled = row.is_active();
            let saved = rustconn_core::config::ConfigManager::new()
                .and_then(|manager| {
                    let mut settings = manager.load_settings()?;
                    settings.connection.use_openh264 = enabled;
                    manager.save_settings(&settings)
                });
            match saved {
                Ok(()) => {
                    rustconn_core::rdp_client::openh264_download::set_openh264_enabled(enabled);
                }
                Err(e) => {
                    tracing::error!(?e, "Failed to persist use_openh264");
                    // Keep the switch and the running state equal to what is on
                    // disk, then tell the user in a dialog that stays until read.
                    reverting.set(true);
                    row.set_active(!enabled);
                    reverting.set(false);
                    crate::alert::show_error(
                        row,
                        &i18n("Could not save the setting"),
                        &i18n_f(
                            "Use OpenH264 was not changed because the settings file could not be written: {}",
                            &[&e.to_string()],
                        ),
                    );
                }
            }
        });
        codec_group.add(&use_row);

        codec_group.add(&build_h264_codec_row());
        page.add(&codec_group);
    }

    // Every detectable row with its group, in detection order: core clients,
    // then Zero Trust, then kubectl. Refresh swaps the rows in place.
    let mut slots: Vec<(adw::PreferencesGroup, adw::ActionRow)> = Vec::new();
    for row in [
        &ssh_row,
        &rdp_row,
        &vnc_row,
        &spice_row,
        &waypipe_row,
        &winrm_row,
        &sftp_row,
    ] {
        slots.push((core_group.clone(), row.clone()));
    }
    for row in &zerotrust_rows {
        slots.push((zerotrust_group.clone(), row.clone()));
    }
    slots.push((k8s_group.clone(), kubectl_row.clone()));
    let slots = Rc::new(RefCell::new(slots));

    // Refresh button: re-runs detection past the 5-minute cache, so a client
    // installed while the dialog is open shows up without reopening it.
    let refresh_label = i18n("Refresh client detection");
    let refresh_button = Button::builder()
        .icon_name("view-refresh-symbolic")
        .tooltip_text(refresh_label.as_str())
        .valign(Align::Center)
        .css_classes(["flat"])
        .build();
    refresh_button.update_property(&[gtk4::accessible::Property::Label(&refresh_label)]);
    core_group.set_header_suffix(Some(&refresh_button));
    {
        let slots = slots.clone();
        refresh_button.connect_clicked(move |button| {
            button.set_sensitive(false);
            // The connection editor's FreeRDP list remembers host misses for
            // a minute; a refresh is the user saying something was installed.
            crate::embedded_rdp::detect::forget_missing_clients();
            reset_to_loading(&slots);
            start_detection(&slots, true, button.clone(), host);
        });
    }

    start_detection(&slots, false, refresh_button, host);

    page
}

/// Rows in the Core Clients group: SSH, RDP, VNC, SPICE, Waypipe, WinRM, SFTP.
const CORE_CLIENT_ROWS: usize = 7;

/// Swaps every tracked row for a "Checking…" placeholder.
fn reset_to_loading(slots: &Rc<RefCell<Vec<(adw::PreferencesGroup, adw::ActionRow)>>>) {
    // Rows of one group are removed first, then re-added in order: adding
    // appends, so the order only holds when a whole group is redone together.
    let mut slots = slots.borrow_mut();
    for (group, row) in slots.iter() {
        group.remove(row);
    }
    for (group, row) in slots.iter_mut() {
        let loading = create_loading_row(&row.title());
        group.add(&loading);
        *row = loading;
    }
}

/// Runs detection on an OS thread and swaps the results into the rows.
///
/// `refresh` skips the 5-minute cache of the core clients. `button` is
/// re-enabled when the results have landed.
fn start_detection(
    slots: &Rc<RefCell<Vec<(adw::PreferencesGroup, adw::ActionRow)>>>,
    refresh: bool,
    button: Button,
    host: HostInfo,
) {
    // Run detection on a real OS thread so the GTK main loop stays idle
    // and can render frames while detection runs in the background.
    // GTK widgets are not Send, so we use a channel to pass results back.
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let result = detect_all_clients(refresh);
        let _ = tx.send(result);
    });

    let slots = slots.clone();
    // Poll the channel from the main thread; GTK widgets stay here.
    // 50 ms timeout instead of `idle_add_local`: an idle source never sleeps, so
    // it would spin the main loop at full speed until detection finishes.
    glib::timeout_add_local(std::time::Duration::from_millis(50), move || {
        match rx.try_recv() {
            Ok((core_clients, zerotrust_clients, k8s_clients)) => {
                let mut slots = slots.borrow_mut();
                // Core clients are the first slots, Zero Trust follows, kubectl is last.
                let zerotrust_start = CORE_CLIENT_ROWS;
                let k8s_index = slots.len() - 1;
                if core_clients.len() >= CORE_CLIENT_ROWS {
                    for (i, client) in core_clients.iter().take(CORE_CLIENT_ROWS).enumerate() {
                        replace_slot(&mut slots[i], client, host);
                    }
                }
                for (i, client) in zerotrust_clients.iter().enumerate() {
                    if zerotrust_start + i < k8s_index {
                        replace_slot(&mut slots[zerotrust_start + i], client, host);
                    }
                }
                if let Some(kubectl_info) = k8s_clients.first() {
                    replace_slot(&mut slots[k8s_index], kubectl_info, host);
                }
                button.set_sensitive(true);
                glib::ControlFlow::Break
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                button.set_sensitive(true);
                glib::ControlFlow::Break
            }
        }
    });
}

fn replace_slot(
    slot: &mut (adw::PreferencesGroup, adw::ActionRow),
    client: &ClientInfo,
    host: HostInfo,
) {
    slot.1 = update_client_row(&slot.0, &slot.1, client, host);
}

/// Creates a loading placeholder row with spinner
fn create_loading_row(title: &str) -> adw::ActionRow {
    let row = adw::ActionRow::builder()
        .title(i18n(title))
        .subtitle(i18n("Checking…"))
        .build();

    let spinner = Spinner::builder()
        .spinning(true)
        .valign(gtk4::Align::Center)
        .build();
    row.add_prefix(&spinner);

    row
}

/// Builds the "H.264 codec (Cisco OpenH264)" row with its Download button.
///
/// Behaviour:
/// * If a valid Cisco blob is already cached, the row shows "Installed ✓" and no
///   action button.
/// * Otherwise it shows a Download button. Clicking it opens a confirm dialog
///   stating what will be downloaded, from where, and that it is Cisco's binary
///   under Cisco's licence. On confirm it runs the consent-gated downloader with
///   a spinner, then reports success (active on the next RDP connection, no
///   restart) or the error inline.
///
/// All download/consent policy lives in `rustconn-core`; this only renders it.
fn build_h264_codec_row() -> adw::ActionRow {
    use rustconn_core::rdp_client::openh264_download;

    let already_installed = openh264_download::cached_openh264_path().is_some();

    let row = adw::ActionRow::builder()
        .title(i18n("H.264 codec (Cisco OpenH264)"))
        .subtitle(i18n(
            "Enables H.264 in RDP graphics (GFX) sessions. Fetched on demand from openh264.org under Cisco's binary licence.",
        ))
        .subtitle_lines(0)
        .build();

    // Spinner (hidden until a download is in flight).
    let spinner = Spinner::builder()
        .valign(Align::Center)
        .visible(false)
        .build();
    row.add_prefix(&spinner);

    // Status label — "Installed" when the cache already holds a valid blob.
    let status_label = Label::builder()
        .label(if already_installed {
            i18n("Installed ✓")
        } else {
            String::new()
        })
        .valign(Align::Center)
        .css_classes(if already_installed {
            vec!["success"]
        } else {
            vec![]
        })
        .build();
    row.add_suffix(&status_label);

    // Download button — only when not already installed.
    let download_button = Button::builder()
        .label(i18n("Download"))
        .valign(Align::Center)
        .visible(!already_installed)
        .build();
    download_button.add_css_class("suggested-action");

    let button_for_click = download_button.clone();
    let spinner_for_click = spinner.clone();
    let status_for_click = status_label.clone();
    download_button.connect_clicked(move |btn| {
        confirm_and_download_h264(
            btn,
            &button_for_click,
            &spinner_for_click,
            &status_for_click,
        );
    });

    // Remove button — only when a blob is installed. Deletes the cached library
    // (the licence's disable path can also fully remove it) and resets the row
    // to the Download state.
    let remove_button = Button::builder()
        .label(i18n("Remove"))
        .valign(Align::Center)
        .visible(already_installed)
        .build();
    remove_button.add_css_class("destructive-action");
    {
        let status_label = status_label.clone();
        let download_button = download_button.clone();
        remove_button.connect_clicked(move |btn| {
            use rustconn_core::rdp_client::openh264_download;
            match openh264_download::remove_openh264() {
                Ok(_) => {
                    openh264_download::invalidate_loader_cache();
                    status_label.set_label("");
                    status_label.remove_css_class("success");
                    status_label.remove_css_class("error");
                    status_label.set_tooltip_text(None);
                    download_button.set_visible(true);
                    download_button.set_sensitive(true);
                    btn.set_visible(false);
                }
                Err(error) => {
                    tracing::error!(?error, "OpenH264 remove failed");
                    status_label.set_label(&i18n("Remove failed"));
                    status_label.add_css_class("error");
                    status_label.set_tooltip_text(Some(&error.to_string()));
                }
            }
        });
    }
    row.add_suffix(&remove_button);
    row.add_suffix(&download_button);

    row
}

/// Shows the consent confirm dialog, then runs the download on confirm.
fn confirm_and_download_h264(
    clicked: &Button,
    download_button: &Button,
    spinner: &Spinner,
    status_label: &Label,
) {
    use rustconn_core::rdp_client::openh264_download;

    let url = openh264_download::download_url().unwrap_or_default();
    let dest = openh264_download::cache_path()
        .map(|p| p.display().to_string())
        .unwrap_or_default();

    let body = i18n_f(
        "This downloads the OpenH264 Video Codec provided by Cisco Systems, Inc. from:\n{}\n\n\
and installs it to:\n{}\n\n\
Cisco — not RustConn — provides this binary and holds the MPEG-LA patent licence for it. \
By downloading you accept Cisco's binary licence:\n{}\n\nDownload it?",
        &[&url, &dest, &"https://www.openh264.org/BINARY_LICENSE.txt"],
    );

    let confirm = adw::AlertDialog::new(Some(&i18n("Download H.264 codec?")), Some(&body));
    confirm.add_response("cancel", &i18n("Cancel"));
    confirm.add_response("download", &i18n("Download"));
    confirm.set_response_appearance("download", adw::ResponseAppearance::Suggested);
    // Default is Cancel, not Download: a licence-accepting network fetch must
    // never happen on an accidental Enter.
    confirm.set_default_response(Some("cancel"));
    confirm.set_close_response("cancel");

    let download_button = download_button.clone();
    let spinner = spinner.clone();
    let status_label = status_label.clone();
    confirm.connect_response(None, move |_, response| {
        if response == "download" {
            start_h264_download(&download_button, &spinner, &status_label);
        }
    });

    // Present on the row's own window so the dialog is correctly parented.
    let parent = clicked.root().and_downcast::<gtk4::Window>();
    confirm.present(parent.as_ref());
}

/// Runs the consent-gated download async, updating the row as it goes.
fn start_h264_download(download_button: &Button, spinner: &Spinner, status_label: &Label) {
    use rustconn_core::rdp_client::openh264_download;

    // Enter in-flight state: spinner on, button disabled.
    download_button.set_sensitive(false);
    spinner.set_visible(true);
    spinner.start();
    status_label.set_label(&i18n("Downloading…"));
    status_label.remove_css_class("success");
    status_label.remove_css_class("error");

    let download_button = download_button.clone();
    let spinner = spinner.clone();
    let status_label = status_label.clone();

    spawn_async(async move {
        // consent == true: this runs only in direct response to the user
        // confirming the dialog above.
        let result = openh264_download::download_openh264(true).await;

        glib::idle_add_local_once(move || {
            spinner.stop();
            spinner.set_visible(false);
            match result {
                Ok(_) => {
                    // Clear the loader's cached probe so the NEXT RDP connection
                    // re-scans and finds the freshly downloaded blob — no app
                    // restart needed (already-open sessions keep RemoteFX).
                    openh264_download::invalidate_loader_cache();
                    status_label.set_label(&i18n("Installed ✓"));
                    status_label.set_tooltip_text(Some(&i18n(
                        "H.264 is active for new RDP connections. Open sessions keep their current path until reconnected.",
                    )));
                    status_label.remove_css_class("error");
                    status_label.add_css_class("success");
                    download_button.set_visible(false);
                }
                Err(ref error) => {
                    tracing::error!(?error, "OpenH264 download failed");
                    status_label.set_label(&i18n("Download failed"));
                    status_label.remove_css_class("success");
                    status_label.add_css_class("error");
                    let detail = error.to_string();
                    status_label.set_tooltip_text(Some(&detail));
                    // Also surface the reason on the row itself, so it is visible
                    // without hovering the small status label.
                    if let Some(row) = status_label
                        .ancestor(adw::ActionRow::static_type())
                        .and_downcast::<adw::ActionRow>()
                    {
                        row.set_subtitle(&i18n_f("Download failed: {}", &[&detail]));
                    }
                    // Allow a retry.
                    download_button.set_sensitive(true);
                }
            }
        });
    });
}

/// Updates a row with detected client info
fn update_client_row(
    group: &adw::PreferencesGroup,
    row: &adw::ActionRow,
    client: &ClientInfo,
    host: HostInfo,
) -> adw::ActionRow {
    // Remove spinner prefix
    if let Some(prefix) = row.first_child()
        && let Some(box_widget) = prefix.downcast_ref::<gtk4::Box>()
        && let Some(first) = box_widget.first_child()
        && first.downcast_ref::<Spinner>().is_some()
    {
        box_widget.remove(&first);
    }

    // Determine subtitle based on embedded support and external client availability
    // Translation happens here on the GTK main thread (background threads store raw English)
    let subtitle = if client.has_embedded {
        if client.installed {
            // External client found — path is not translatable
            client.path.clone().unwrap_or_else(|| client.name.clone())
        } else {
            // No external client, but embedded is available
            i18n_f(
                "Using embedded {} (external not found)",
                &[client.embedded_name.as_deref().unwrap_or("client")],
            )
        }
    } else if client.installed {
        client.path.clone().unwrap_or_else(|| client.name.clone())
    } else if !client.install_hint.is_empty() {
        client.install_hint.translated()
    } else {
        i18n("Not installed")
    };
    row.set_subtitle(&subtitle);

    // Create new row with proper styling (easier than modifying existing)
    // The subtitle is a full install path (`/opt/homebrew/Cellar/…`) once
    // detection lands, a few seconds after the dialog opens. Left unlimited it
    // widens the whole preferences dialog past its content width and clips every
    // page, so keep it to one ellipsised line and put the full text in a tooltip.
    let new_row = adw::ActionRow::builder()
        .title(i18n(&client.title))
        .subtitle(&subtitle)
        .subtitle_lines(1)
        .build();
    new_row.set_tooltip_text(Some(&subtitle));

    // Status indicator. The glyph and its colour are the visual cue; the
    // accessible label and tooltip carry the same meaning as words, because a
    // bare "✓"/"✗" plus a CSS colour is exactly the "conveyed by colour
    // alone" case — a screen reader would otherwise read out the glyph and
    // nothing else.
    let (icon, css_class, status_text) = if client.has_embedded {
        // Embedded support available - always show as available
        if client.installed {
            ("✓", "success", i18n("Installed")) // External client found
        } else {
            // The embedded client works, so it is marked available like an
            // installed one; the subtitle says which. The "accent" colour it
            // had is the theme's accent, red-orange on Ubuntu, where the
            // dot read as an error.
            ("✓", "success", i18n("Using embedded client"))
        }
    } else if client.installed {
        ("✓", "success", i18n("Installed"))
    } else {
        ("✗", "error", i18n("Not found"))
    };

    let status_label = Label::builder()
        .label(icon)
        .valign(gtk4::Align::Center)
        .css_classes([css_class])
        .build();
    status_label.set_tooltip_text(Some(&status_text));
    status_label.update_property(&[gtk4::accessible::Property::Label(&status_text)]);
    new_row.add_prefix(&status_label);

    // Version label
    if client.installed {
        if let Some(ref v) = client.version {
            // Suffix labels never shrink, so an unbounded version string
            // (some CLIs print a whole banner) would force the dialog wider.
            let version_label = Label::builder()
                .label(v)
                .valign(gtk4::Align::Center)
                .css_classes(["dim-label"])
                .ellipsize(gtk4::pango::EllipsizeMode::End)
                .max_width_chars(24)
                .build();
            version_label.set_tooltip_text(Some(v));
            new_row.add_suffix(&version_label);
        }
    } else if client.has_embedded {
        // Show embedded indicator
        let embedded_label = Label::builder()
            .label(i18n("Embedded"))
            .valign(gtk4::Align::Center)
            .css_classes(["dim-label"])
            .build();
        new_row.add_suffix(&embedded_label);
    }

    // Which copy is in use: the managed dir or a system install. Native only;
    // a sandbox has no system copy to distinguish.
    if client.installed
        && !rustconn_core::is_sandboxed()
        && let Some(path) = client.path.as_deref()
    {
        let managed = rustconn_core::cli_download::is_managed_path(std::path::Path::new(path));
        let copy_label = Label::builder()
            .label(if managed {
                i18n("RustConn")
            } else {
                i18n("System")
            })
            .valign(Align::Center)
            .css_classes(["dim-label"])
            .build();
        new_row.add_suffix(&copy_label);
    }

    // Install... only where the existing detection reports a missing client
    // that has no embedded fallback. The button uses the row's own detection,
    // never the registry probe (F5: on macOS keepassxc-cli lives in the .app,
    // not on PATH), and the host read once for the page.
    if !client.installed
        && !client.has_embedded
        && let Some(id) = client.component_id
        && let Some(plan) = install_plan(id, &host)
    {
        let install_button = Button::builder()
            .label(format!("{}…", i18n("Install")))
            .valign(Align::Center)
            .build();
        install_button.connect_clicked(move |button| {
            let Some(window) = button.root().and_downcast::<gtk4::Window>() else {
                return;
            };
            if plan.in_app_download {
                if let Some(dialog) = crate::dialogs::FlatpakComponentsDialog::new(Some(&window)) {
                    dialog.present();
                }
            } else {
                crate::dialogs::install_client::present_missing_client_with_host(&window, id, host);
            }
        });
        new_row.add_suffix(&install_button);
    }

    // Replace old row with new one
    let position = get_row_position(group, row);
    group.remove(row);

    // Insert at correct position
    if let Some(pos) = position {
        insert_row_at_position(group, &new_row, pos);
    } else {
        group.add(&new_row);
    }
    new_row
}

/// Gets the position of a row in a group
fn get_row_position(group: &adw::PreferencesGroup, target_row: &adw::ActionRow) -> Option<usize> {
    let mut position = 0;
    let mut child = group.first_child();

    while let Some(widget) = child {
        // Skip the group header/title widgets
        if let Some(listbox) = widget.downcast_ref::<gtk4::ListBox>() {
            let mut row_child = listbox.first_child();
            while let Some(row_widget) = row_child {
                if let Some(row) = row_widget.downcast_ref::<adw::ActionRow>() {
                    if row == target_row {
                        return Some(position);
                    }
                    position += 1;
                }
                row_child = row_widget.next_sibling();
            }
        }
        child = widget.next_sibling();
    }
    None
}

/// Inserts a row at a specific position in a group
fn insert_row_at_position(group: &adw::PreferencesGroup, row: &adw::ActionRow, _position: usize) {
    // PreferencesGroup doesn't support insert_at, so we just add
    // The order is maintained by replacing rows in sequence
    group.add(row);
}

/// Detects all clients in a background thread with parallelized CLI checks
fn detect_all_clients(refresh: bool) -> (Vec<ClientInfo>, Vec<ClientInfo>, Vec<ClientInfo>) {
    // Run core and zero trust detection in parallel
    std::thread::scope(|s| {
        let core_handle = s.spawn(move || detect_core_clients(refresh));
        let zt_handle = s.spawn(detect_zerotrust_clients);
        let k8s_handle = s.spawn(detect_k8s_clients);

        let core_clients = core_handle.join().unwrap_or_default();
        let zerotrust_clients = zt_handle.join().unwrap_or_default();
        let k8s_clients = k8s_handle.join().unwrap_or_default();
        (core_clients, zerotrust_clients, k8s_clients)
    })
}

/// Detects core protocol clients (SSH, RDP, VNC, SPICE, Waypipe, WinRM, SFTP)
fn detect_core_clients(refresh: bool) -> Vec<ClientInfo> {
    let detection_result = if refresh {
        ClientDetectionResult::refresh_cached()
    } else {
        ClientDetectionResult::detect_cached()
    };

    let mut core_clients = Vec::with_capacity(CORE_CLIENT_ROWS);

    // SSH - always embedded via VTE terminal
    core_clients.push(ClientInfo {
        title: "SSH Client".to_string(),
        name: detection_result.ssh.name.clone(),
        installed: detection_result.ssh.installed,
        version: detection_result.ssh.version.clone(),
        path: detection_result
            .ssh
            .path
            .as_ref()
            .map(|p| p.display().to_string()),
        install_hint: InstallHint::Text(
            detection_result
                .ssh
                .install_hint
                .clone()
                .unwrap_or_default(),
        ),
        has_embedded: true,
        embedded_name: Some("VTE Terminal".to_string()),
        component_id: Some("ssh"),
    });

    // RDP - embedded via IronRDP, external fallback to xfreerdp
    core_clients.push(ClientInfo {
        title: "RDP Client".to_string(),
        name: detection_result.rdp.name.clone(),
        installed: detection_result.rdp.installed,
        version: detection_result.rdp.version.clone(),
        path: detection_result
            .rdp
            .path
            .as_ref()
            .map(|p| p.display().to_string()),
        // The core probe knows the platform: `brew install freerdp` on macOS.
        install_hint: InstallHint::Text(
            detection_result
                .rdp
                .install_hint
                .clone()
                .unwrap_or_default(),
        ),
        has_embedded: true,
        embedded_name: Some("IronRDP".to_string()),
        component_id: Some("freerdp"),
    });

    // VNC - embedded via vnc-rs, external fallback to vncviewer
    core_clients.push(ClientInfo {
        title: "VNC Client".to_string(),
        name: detection_result.vnc.name.clone(),
        installed: detection_result.vnc.installed,
        version: detection_result.vnc.version.clone(),
        path: detection_result
            .vnc
            .path
            .as_ref()
            .map(|p| p.display().to_string()),
        install_hint: InstallHint::text("Optional: Install tigervnc-viewer (tigervnc) package"),
        has_embedded: true,
        embedded_name: Some("vnc-rs".to_string()),
        component_id: Some("vnc-viewer"),
    });

    // SPICE — external viewer only; the embedded spice-gtk client was removed in
    // 0.18.0. This used to run its own `which remote-viewer`, a third copy of the
    // probe that disagreed with the launcher's whenever `which` was missing and
    // said "not installed" for a viewer the session would have found (#303). It
    // now asks the same detector the launch does, host fallback included.
    let spice_viewer = rustconn_core::spice_client::detect_spice_viewer();
    // A host viewer carries a marker the user has no reason to read; show the
    // binary name and resolve its path on the host so the row is not blank.
    let spice_on_host = spice_viewer
        .as_deref()
        .and_then(|v| v.strip_prefix(rustconn_core::spice_client::HOST_VIEWER_PREFIX));
    let spice_name = spice_on_host
        .map(str::to_owned)
        .or_else(|| spice_viewer.clone())
        .unwrap_or_else(|| "remote-viewer".to_string());
    let spice_path = match spice_on_host {
        Some(binary) => rustconn_core::which::find_on_host(binary),
        None => spice_viewer
            .as_deref()
            .and_then(rustconn_core::which::find_in_path),
    };
    // Not probed for a host viewer: every `--version` run would be a
    // `flatpak-spawn` round trip, and the whole row set waits for the slowest
    // probe (detection runs on a worker thread, not the GTK main thread).
    let spice_version = if spice_on_host.is_some() {
        None
    } else {
        spice_path
            .as_deref()
            .and_then(|p| get_version(p, &["--version"]))
    };

    core_clients.push(ClientInfo {
        title: "SPICE Client".to_string(),
        name: spice_name,
        installed: spice_viewer.is_some(),
        version: spice_version,
        path: spice_path.map(|p| p.display().to_string()),
        install_hint: InstallHint::text(""),
        has_embedded: false,
        embedded_name: None,
        component_id: Some("spice"),
    });

    // Waypipe - Wayland application forwarding for SSH
    core_clients.push(ClientInfo {
        title: "Waypipe".to_string(),
        name: detection_result.waypipe.name.clone(),
        installed: detection_result.waypipe.installed,
        version: detection_result.waypipe.version.clone(),
        path: detection_result
            .waypipe
            .path
            .as_ref()
            .map(|p| p.display().to_string()),
        install_hint: InstallHint::text(""),
        has_embedded: false,
        embedded_name: None,
        component_id: Some("waypipe"),
    });

    // WinRM - external `evil-winrm` only. Looked up the way the launcher does it
    // (PATH, then the Flatpak host), so the row agrees with what a session finds.
    // The version is not probed: `evil-winrm` is a Ruby script and a host copy
    // would cost a `flatpak-spawn` round trip.
    let winrm = rustconn_core::protocol::locate_winrm_client();
    core_clients.push(ClientInfo {
        title: "WinRM Client".to_string(),
        name: rustconn_core::protocol::WINRM_CLIENT.to_string(),
        installed: winrm.is_some(),
        version: None,
        path: winrm.map(|client| match client {
            rustconn_core::protocol::WinRmClient::Local(path)
            | rustconn_core::protocol::WinRmClient::Host(path) => path.display().to_string(),
        }),
        install_hint: InstallHint::text(""),
        has_embedded: false,
        embedded_name: None,
        component_id: Some("evil-winrm"),
    });

    // SFTP - the app "Open SFTP" starts, found by the same lookup as the action.
    // No version: FileZilla and the file managers are GUI apps, so the suffix
    // label says where the choice came from instead.
    let sftp = sftp_client();
    core_clients.push(ClientInfo {
        title: "SFTP Client".to_string(),
        name: sftp
            .as_ref()
            .map_or_else(|| "FileZilla".to_string(), |(name, _, _)| name.clone()),
        installed: sftp.is_some(),
        version: sftp.as_ref().and_then(|(_, _, label)| label.clone()),
        path: sftp.map(|(_, path, _)| path.display().to_string()),
        install_hint: InstallHint::text("Install FileZilla to open SFTP in a file-transfer app"),
        has_embedded: false,
        embedded_name: None,
        component_id: None,
    });

    core_clients
}

/// The app "Open SFTP" would start: its name, its path and the suffix label.
/// The label is `Default: <app>` for the system's `sftp://` handler and the
/// app's name for a fallback, which tells the two apart without a new string.
fn sftp_client() -> Option<(String, std::path::PathBuf, Option<String>)> {
    #[cfg(target_os = "macos")]
    {
        let (name, path) = crate::sftp_opener::installed_client()?;
        Some((name.clone(), path, Some(name)))
    }
    #[cfg(not(target_os = "macos"))]
    {
        use rustconn_core::sftp::SftpClientSource;
        let client = crate::sftp_linux::linux_client()?;
        let label = match client.source {
            SftpClientSource::SystemDefault => i18n_f("Default: {}", &[&client.name]),
            SftpClientSource::Fallback | SftpClientSource::XdgOpen => client.name.clone(),
        };
        Some((client.name, client.program, Some(label)))
    }
}

/// Detects zero trust CLI clients in parallel
fn detect_zerotrust_clients() -> Vec<ClientInfo> {
    // Titles and hints stay here (they are translated); the program name and its
    // version arguments come from the component registry by id.
    let zerotrust_configs: [(&str, &str, InstallHint); 10] = [
        ("AWS CLI", "aws", InstallHint::text("")),
        (
            "AWS SSM Plugin",
            "session-manager-plugin",
            InstallHint::text("Required for AWS SSM sessions"),
        ),
        ("Google Cloud CLI", "gcloud", InstallHint::text("")),
        ("Azure CLI", "az", InstallHint::text("")),
        ("OCI CLI", "oci", InstallHint::text("")),
        ("Cloudflare CLI", "cloudflared", InstallHint::text("")),
        ("Teleport CLI", "tsh", InstallHint::text("")),
        ("Tailscale CLI", "tailscale", InstallHint::text("")),
        ("Boundary CLI", "boundary", InstallHint::text("")),
        ("Hoop.dev CLI", "hoop", InstallHint::text("")),
    ];

    // Run all zero trust detections in parallel.
    // We must collect handles first to spawn all threads before joining.
    #[expect(
        clippy::needless_collect,
        reason = "intermediate Vec is required because the following loop borrows the source mutably"
    )]
    std::thread::scope(|s| {
        let handles: Vec<_> = zerotrust_configs
            .iter()
            .map(|(title, id, install_hint)| {
                s.spawn(move || {
                    let Some(binary) = registry_binary(id) else {
                        return ClientInfo {
                            title: (*title).to_string(),
                            name: (*id).to_string(),
                            installed: false,
                            version: None,
                            path: None,
                            install_hint: install_hint.clone(),
                            has_embedded: false,
                            embedded_name: None,
                            component_id: Some(*id),
                        };
                    };
                    let (command, version_arg) = (binary.name, binary.version_args);
                    let mut command_path = find_command(command);
                    let version = command_path
                        .as_ref()
                        .and_then(|p| get_version_with_env(p, version_arg, command));
                    // No version may just mean unparseable output; only then pay
                    // for a second run to tell that apart from a dead wrapper.
                    if version.is_none()
                        && command_path
                            .as_ref()
                            .is_some_and(|p| !is_runnable(p, version_arg))
                    {
                        command_path = None;
                    }
                    let installed = command_path.is_some();
                    let path_str = command_path.as_ref().map(|p| p.display().to_string());

                    ClientInfo {
                        title: (*title).to_string(),
                        name: command.to_string(),
                        installed,
                        version,
                        path: path_str,
                        install_hint: install_hint.clone(),
                        has_embedded: false,
                        embedded_name: None,
                        component_id: Some(*id),
                    }
                })
            })
            .collect();

        handles
            .into_iter()
            .map(|h| {
                h.join().unwrap_or_else(|_| ClientInfo {
                    title: String::new(),
                    name: String::new(),
                    installed: false,
                    version: None,
                    path: None,
                    install_hint: InstallHint::text(""),
                    has_embedded: false,
                    embedded_name: None,
                    component_id: None,
                })
            })
            .collect()
    })
}

/// Detects Kubernetes / container orchestration CLI clients
fn detect_k8s_clients() -> Vec<ClientInfo> {
    let Some(binary) = registry_binary("kubectl") else {
        return Vec::new();
    };
    let command_path = find_command(binary.name);
    let installed = command_path.is_some();
    let version = command_path.as_ref().and_then(|p| {
        let extended_path = rustconn_core::cli_download::get_extended_path();
        // The registry's arguments: `version --client` (`--short` was removed
        // in kubectl v1.28). Output format: "Client Version: v1.36.0"
        let output = std::process::Command::new(p)
            .args(binary.version_args)
            .env("PATH", &extended_path)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .output()
            .ok()?;
        let stdout = String::from_utf8_lossy(&output.stdout);
        // Extract version from "Client Version: vX.Y.Z"
        stdout.lines().find_map(|line| {
            line.strip_prefix("Client Version:")
                .map(|v| v.trim().to_string())
                .filter(|s| !s.is_empty())
        })
    });
    let path_str = command_path.as_ref().map(|p| p.display().to_string());

    vec![ClientInfo {
        title: "kubectl".to_string(),
        name: binary.name.to_string(),
        installed,
        version,
        path: path_str,
        install_hint: InstallHint::text(""),
        has_embedded: false,
        embedded_name: None,
        component_id: Some("kubectl"),
    }]
}

/// The registry's first binary for component `id`.
fn registry_binary(id: &str) -> Option<&'static rustconn_core::protocol::Binary> {
    rustconn_core::protocol::component_spec(id)?
        .binaries
        .first()
}

/// Finds a command in the managed CLI directory or the shared resolver's
/// search path, which ends with `~/bin`, `~/.local/bin` and `~/.cargo/bin`.
///
/// A sandbox has no system copy, so the managed dir stays first there.
/// Natively the shared resolver is system-first and falls back to the managed
/// dir only when the system has no such tool.
fn find_command(command: &str) -> Option<PathBuf> {
    if rustconn_core::is_sandboxed()
        && let Some(path) = find_in_flatpak_cli_dir(command)
    {
        return Some(path);
    }

    // PATH, plus the sandbox and Homebrew directories the shared resolver knows
    // about. Resolved in process rather than by spawning `which` (#303).
    if let Some(path) = rustconn_core::which::find_in_path(command) {
        return Some(path);
    }

    // Component-specific layouts (custom installers) that are not on the
    // managed search path.
    find_in_flatpak_cli_dir(command)
}

/// Finds a command in Flatpak CLI installation directory
fn find_in_flatpak_cli_dir(command: &str) -> Option<PathBuf> {
    // Get CLI install directory from rustconn_core
    let cli_dir = rustconn_core::cli_download::get_cli_install_dir()?;

    // Check if the component is registered and find its binary
    if let Some(component) = rustconn_core::cli_download::get_component(command)
        && let Some(path) = component.find_installed_binary()
    {
        return Some(path);
    }

    // Also search common subdirectories in CLI dir
    // pip-installed CLIs (az, oci) are in python/bin
    // AWS CLI v2 is in aws-cli/bin or aws-cli/v2/current/bin
    // SSM Plugin is in ssm-plugin/usr/local/sessionmanagerplugin/bin
    let search_dirs = [
        cli_dir.join("python/bin"),
        cli_dir.join("aws-cli/bin"),
        cli_dir.join("aws-cli/v2/current/bin"),
        cli_dir.join("ssm-plugin/usr/local/sessionmanagerplugin/bin"),
        cli_dir.join("google-cloud-sdk/bin"),
        cli_dir.join("teleport"),
        cli_dir.join("tailscale"),
        cli_dir.join("cloudflared"),
        cli_dir.join("boundary"),
        cli_dir.join("bitwarden"),
        cli_dir.join("1password"),
        cli_dir.join("proton-pass"),
        cli_dir.join("tigervnc"),
        cli_dir.join("tigervnc/usr/bin"),
        cli_dir.join("kubectl"),
        cli_dir.join("hoop"),
    ];

    for dir in &search_dirs {
        let path = dir.join(command);
        if path.exists() {
            return Some(path);
        }
    }

    // Recursive search in CLI dir (limited depth)
    rustconn_core::cli_download::find_binary_recursive(&cli_dir, command, 5)
}

/// Gets version output from a command and parses it
fn get_version(command_path: &std::path::Path, version_args: &[&str]) -> Option<String> {
    get_version_with_env(command_path, version_args, "")
}

/// CLI version check timeout (6 seconds)
///
/// Some CLIs (gcloud, az, oci) load Python runtimes and can take 3-5 seconds.
/// This timeout prevents a single slow CLI from blocking the entire detection.
const VERSION_CHECK_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(6);

/// Gets version output from a command with proper environment setup and timeout
fn get_version_with_env(
    command_path: &std::path::Path,
    version_args: &[&str],
    command_name: &str,
) -> Option<String> {
    // Build command with extended PATH for Flatpak CLI tools
    let extended_path = rustconn_core::cli_download::get_extended_path();

    let mut cmd = std::process::Command::new(command_path);
    cmd.args(version_args)
        .env("PATH", &extended_path)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());

    // In a sandbox, pip/cloud CLIs need their config dir redirected to a
    // writable location (host dirs are read-only or absent under confinement).
    if rustconn_core::flatpak::is_flatpak() {
        match command_name {
            "az" => {
                if let Some(dir) = rustconn_core::flatpak::get_flatpak_azure_config_dir() {
                    cmd.env("AZURE_CONFIG_DIR", dir);
                }
            }
            "oci" => {
                if let Some(dir) = rustconn_core::flatpak::get_flatpak_oci_config_dir() {
                    cmd.env("OCI_CLI_CONFIG_FILE", dir.join("config"));
                }
            }
            "gcloud" => {
                if let Some(dir) = rustconn_core::flatpak::get_flatpak_gcloud_config_dir() {
                    cmd.env("CLOUDSDK_CONFIG", dir);
                }
            }
            _ => {}
        }
    } else if rustconn_core::is_snap() {
        match command_name {
            "az" => {
                if let Some(dir) = rustconn_core::snap::get_snap_azure_config_dir() {
                    cmd.env("AZURE_CONFIG_DIR", dir);
                }
            }
            "oci" => {
                if let Some(dir) = rustconn_core::snap::get_snap_oci_config_dir() {
                    cmd.env("OCI_CLI_CONFIG_FILE", dir.join("config"));
                }
            }
            "gcloud" => {
                if let Some(dir) = rustconn_core::snap::get_snap_gcloud_config_dir() {
                    cmd.env("CLOUDSDK_CONFIG", dir);
                }
            }
            _ => {}
        }
    }

    let child = cmd.spawn().ok()?;
    let output =
        match rustconn_core::proc::wait_bounded(child, VERSION_CHECK_TIMEOUT, "client --version")
            .ok()?
        {
            rustconn_core::proc::Waited::Exited(output) => output,
            rustconn_core::proc::Waited::TimedOut => {
                return Some("installed (timeout)".to_string());
            }
        };

    // 126/127 is the shell saying the command could not be run at all — a
    // wrapper script whose target is gone (`/usr/local/bin/tailscale` left
    // behind after Tailscale.app was removed). Its stderr is an error message,
    // not a version string, so it must not be shown as one.
    if is_unrunnable_exit(output.status.code()) {
        return None;
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);

    let version_str = if stdout.trim().is_empty() {
        stderr.to_string()
    } else {
        stdout.to_string()
    };

    // Use command name if provided, otherwise extract from path
    let cmd_name = if command_name.is_empty() {
        command_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
    } else {
        command_name
    };

    parse_version_output(cmd_name, &version_str)
        .or_else(|| read_installed_version_file(command_name))
}

/// Whether an exit code is the shell's "cannot execute" (126) or "not found" (127).
const fn is_unrunnable_exit(code: Option<i32>) -> bool {
    matches!(code, Some(126 | 127))
}

/// Runs a found CLI once to check it can actually execute.
///
/// A path on disk is not proof of a working install: a wrapper script can
/// outlive the program it launches. Used to mark such a client "Not found"
/// instead of installed with an error message for a version.
fn is_runnable(command_path: &std::path::Path, version_args: &[&str]) -> bool {
    let Ok(child) = std::process::Command::new(command_path)
        .args(version_args)
        .env("PATH", rustconn_core::cli_download::get_extended_path())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
    else {
        return false;
    };
    match rustconn_core::proc::wait_bounded(child, VERSION_CHECK_TIMEOUT, "client runnable check") {
        Ok(rustconn_core::proc::Waited::Exited(output)) => {
            !is_unrunnable_exit(output.status.code())
        }
        // Still running means it started; a slow CLI is not a broken one.
        Ok(rustconn_core::proc::Waited::TimedOut) => true,
        Err(_) => false,
    }
}

/// Reads the `.version` file written during CLI installation as a fallback
/// when the CLI command itself doesn't return parseable version output.
fn read_installed_version_file(command_name: &str) -> Option<String> {
    let component = rustconn_core::cli_download::get_component(command_name)?;
    let cli_dir = rustconn_core::cli_download::get_cli_install_dir()?;
    let version_file = cli_dir.join(component.install_subdir).join(".version");
    std::fs::read_to_string(version_file)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

/// Parses version from command output based on command type
fn parse_version_output(command: &str, output: &str) -> Option<String> {
    match command {
        "aws" => {
            // AWS CLI v2 format: "aws-cli/2.22.35 Python/3.13.1 Linux/6.12.10-200.fc41.x86_64 exe/x86_64.fedora.41"
            // Extract version from "aws-cli/X.Y.Z"
            output.lines().next().and_then(|line| {
                for part in line.split_whitespace() {
                    if let Some(version) = part.strip_prefix("aws-cli/") {
                        return Some(version.to_string());
                    }
                }
                None
            })
        }

        "gcloud" => output.lines().find_map(|line| {
            line.strip_prefix("Google Cloud SDK ")
                .map(|v| v.trim().to_string())
        }),

        "az" => {
            // Format: "azure-cli                         2.82.0 *"
            // Find the version number (digit-starting word, not "*")
            output.lines().find_map(|line| {
                let trimmed = line.trim();
                if trimmed.starts_with("azure-cli") {
                    for part in trimmed.split_whitespace() {
                        if part != "azure-cli"
                            && part != "*"
                            && part.chars().next().is_some_and(|c| c.is_ascii_digit())
                        {
                            return Some(part.to_string());
                        }
                    }
                }
                None
            })
        }

        "cloudflared" => output.lines().next().and_then(|line| {
            line.split_whitespace()
                .nth(2)
                .map(|v| v.trim_end_matches(['(', ' ']).to_string())
        }),

        "tsh" => {
            // Format: "Teleport v18.6.5 git:v18.6.5-0-g4bc3277 go1.24.12"
            // Extract version like "v18.6.5"
            output.lines().next().and_then(|line| {
                for part in line.split_whitespace() {
                    if part.starts_with('v')
                        && part.chars().nth(1).is_some_and(|c| c.is_ascii_digit())
                    {
                        return Some(part.to_string());
                    }
                }
                None
            })
        }

        "boundary" => output.lines().find_map(|line| {
            let trimmed = line.trim();
            if trimmed.starts_with("Version Number:") {
                trimmed.split(':').nth(1).map(|s| s.trim().to_string())
            } else {
                None
            }
        }),

        "tailscale" => output
            .lines()
            .next()
            .map(|line| line.trim().to_string())
            .filter(|s| !s.is_empty()),

        "hoop" => {
            // `hoop version` outputs JSON: {"version":"1.59.3","git_commit":"...","build_date":"..."}
            // Extract the "version" field value.
            let trimmed = output.trim();
            if trimmed.starts_with('{') {
                // Simple JSON extraction without serde — find "version":"<value>"
                trimmed
                    .split("\"version\"")
                    .nth(1)
                    .and_then(|rest| {
                        // skip colon and optional whitespace, then grab quoted value
                        let after_colon = rest.trim_start().strip_prefix(':')?;
                        let after_ws = after_colon.trim_start().strip_prefix('"')?;
                        let end = after_ws.find('"')?;
                        Some(after_ws[..end].to_string())
                    })
                    .or_else(|| {
                        // Fallback: return first 30 chars to avoid blowing up the UI
                        Some(trimmed.chars().take(30).collect())
                    })
            } else {
                // Plain text output — take first line
                output
                    .lines()
                    .next()
                    .map(|line| line.trim().to_string())
                    .filter(|s| !s.is_empty())
            }
        }

        "oci" => {
            // OCI CLI prints a bare version string like "3.44.1".
            // A broken install (missing oci_cli module) emits a Python
            // traceback to stderr which we must not display as the version.
            let first_line = output.lines().next().unwrap_or("").trim();
            if first_line.is_empty()
                || first_line.starts_with("Traceback")
                || first_line.starts_with("Error")
                || first_line.contains("ModuleNotFoundError")
            {
                None
            } else {
                Some(first_line.to_string())
            }
        }

        "ssm-cli" => {
            // ssm-session-client pip package
            // Format: "ssm-cli X.Y.Z" or just version number
            output.lines().next().map(|line| {
                let trimmed = line.trim();
                // If it starts with "ssm-cli", extract version after it
                if let Some(rest) = trimmed.strip_prefix("ssm-cli") {
                    rest.trim().to_string()
                } else if trimmed.chars().next().is_some_and(|c| c.is_ascii_digit()) {
                    // If it's a version number (starts with digit), return it
                    trimmed.to_string()
                } else {
                    // Otherwise just indicate it's installed
                    "installed".to_string()
                }
            })
        }

        "session-manager-plugin" => {
            // AWS Session Manager Plugin
            // Format: "The Session Manager plugin was installed successfully. Use the AWS CLI to start a session."
            // or version output like "1.2.650.0"
            output.lines().next().map(|line| {
                let trimmed = line.trim();
                // If it's a version number (starts with digit), return it
                if trimmed.chars().next().is_some_and(|c| c.is_ascii_digit()) {
                    trimmed.to_string()
                } else if trimmed.contains("installed successfully") {
                    "installed".to_string()
                } else {
                    // Otherwise just indicate it's installed
                    "installed".to_string()
                }
            })
        }

        "remote-viewer" => {
            // Format: "remote-viewer, version 11.0" or localized "remote-viewer, версія 11.0"
            // The version number is always the last word on the first line
            output.lines().next().and_then(|line| {
                let trimmed = line.trim();
                if trimmed.starts_with("remote-viewer") {
                    // Extract the last word which should be the version number
                    trimmed.split_whitespace().last().map(String::from)
                } else {
                    Some(trimmed.to_string())
                }
            })
        }

        _ => output
            .lines()
            .find(|line| !line.trim().is_empty())
            .map(|s| s.trim().to_string()),
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// Writes an executable shell script into a fresh temp dir.
    fn script(body: &str) -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("tool");
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).expect("write the script");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
            .expect("make the script executable");
        (dir, path)
    }

    /// A wrapper whose target is gone (the Tailscale.app case) has no version
    /// and is not runnable, so it is reported as not found.
    #[test]
    fn a_wrapper_whose_target_is_gone_is_not_installed() {
        let (_dir, path) = script("/nonexistent/Tailscale \"$@\"");
        assert_eq!(
            get_version_with_env(&path, &["--version"], "tailscale"),
            None
        );
        assert!(!is_runnable(&path, &["--version"]));
    }

    #[test]
    fn a_working_cli_reports_its_version() {
        let (_dir, path) = script("echo 1.90.0");
        assert_eq!(
            get_version_with_env(&path, &["--version"], "tailscale").as_deref(),
            Some("1.90.0")
        );
        assert!(is_runnable(&path, &["--version"]));
    }

    /// Every zero-trust and Kubernetes row finds its program in the registry,
    /// and Boundary is asked with `version`, whose output the row's parser reads.
    #[test]
    fn rows_resolve_in_the_registry() {
        for id in [
            "aws",
            "session-manager-plugin",
            "gcloud",
            "az",
            "oci",
            "cloudflared",
            "tsh",
            "tailscale",
            "boundary",
            "hoop",
            "kubectl",
        ] {
            assert!(registry_binary(id).is_some(), "{id}");
        }
        assert_eq!(
            registry_binary("boundary").map(|b| b.version_args),
            Some(&["version"][..])
        );
        assert_eq!(
            registry_binary("kubectl").map(|b| b.version_args),
            Some(&["version", "--client"][..])
        );
    }

    /// Boundary's `version` output carries the line the row's parser looks for.
    #[test]
    fn boundary_version_output_is_parsed() {
        let output = "Version information:\n  Git Revision:   abc\n  Version Number: 0.15.0\n";
        assert_eq!(
            parse_version_output("boundary", output).as_deref(),
            Some("0.15.0")
        );
    }
}
