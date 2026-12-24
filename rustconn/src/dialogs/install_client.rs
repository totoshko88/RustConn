//! The "Install..." dialog for a client the launcher needs.
//!
//! The dialog is copy-only: commands come from the registry through
//! [`rustconn_core::protocol::install_plan`] and are put on the clipboard, never
//! run. The text builder is pure so the empty-command and documentation rules
//! are tested without GTK.

use adw::prelude::*;
use gtk4::prelude::*;
use gtk4::{Align, Box as GtkBox, Button, Label, Orientation, glib};
use libadwaita as adw;
use rustconn_core::protocol::{
    HostInfo, InstallPlan, MissingClient, SandboxKind, install_plan, missing_client,
};

use crate::i18n::{i18n, i18n_f};

/// Base of the repository's documentation on GitHub.
const DOCS_BASE: &str = "https://github.com/totoshko88/RustConn/blob";

thread_local! {
    /// Components with an install dialog open. A group connect can launch
    /// several connections at once; one dialog per component is enough, and
    /// the caller treats an already-open prompt as shown.
    static OPEN_PROMPTS: std::cell::RefCell<std::collections::HashSet<&'static str>> =
        std::cell::RefCell::new(std::collections::HashSet::new());
}

/// Claims the one open prompt for `id`. `false` when it is already open.
fn claim_prompt(id: &'static str) -> bool {
    OPEN_PROMPTS.with(|open| open.borrow_mut().insert(id))
}

/// Lets the next launch prompt for `id` again.
fn release_prompt(id: &'static str) {
    OPEN_PROMPTS.with(|open| {
        open.borrow_mut().remove(id);
    });
}

/// The URL of a `docs/FILE.md#slug` anchor.
///
/// `release_tag` is the tag the build was made from ([`release_tag`]); `None`
/// reads `main`.
#[must_use]
pub(crate) fn docs_url(anchor: &str, release_tag: Option<&str>) -> String {
    let reference = release_tag.filter(|tag| !tag.is_empty()).unwrap_or("main");
    format!("{DOCS_BASE}/{reference}/{anchor}")
}

/// The tag the documentation links of this build read, or `None` for `main`.
///
/// `release_build` is whether the build is optimised without debug assertions,
/// which is how every package is built: `cargo build --release` in the OBS
/// spec, `debian.rules`, the release workflow, the Flatpak and Flathub
/// manifests, the Snap, the Homebrew formula and the Nix package. Each is built
/// from its release tag, `v` and the crate version, so that tag exists and has
/// the docs the registry's anchors were checked against. A development build
/// reads `main`: its version is the last release's until the bump, and after
/// the bump a tag that does not exist yet.
///
/// Derived here rather than set by the packages: the `RUSTCONN_DOCS_TAG` this
/// replaced was read with `option_env!`, no build ever set it, and every build
/// opened `main`. Setting it per channel would also need the Flathub manifest,
/// which only the maintainer edits.
#[must_use]
pub(crate) const fn release_tag(release_build: bool) -> Option<&'static str> {
    if release_build {
        Some(concat!("v", env!("CARGO_PKG_VERSION")))
    } else {
        None
    }
}

/// What the dialog shows, built from registry data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct InstallClientText {
    /// "X is required".
    pub heading: String,
    /// The instruction above a command, or the plan's note.
    pub body: String,
    /// Commands to copy. Empty in a sandbox and for docs-only components.
    pub commands: Vec<&'static str>,
    /// The documentation link, when the component has an anchor.
    pub docs_url: Option<String>,
    /// Whether the sandbox can download the component from the app, which
    /// adds the Components button.
    pub in_app_download: bool,
    /// Whether a native managed install is available, which adds the
    /// "Install in RustConn" button.
    pub managed: bool,
}

/// Builds the dialog text from a missing client, its plan and the sandbox.
///
/// A sandbox never shows a command, even if a plan somehow carried one. A
/// component without a documentation anchor gets no documentation line.
#[must_use]
pub(crate) fn install_client_text(
    client: &MissingClient,
    plan: &InstallPlan,
    sandbox: SandboxKind,
    release_tag: Option<&str>,
) -> InstallClientText {
    let commands: Vec<&'static str> = if sandbox == SandboxKind::None {
        plan.commands
            .iter()
            .map(|command| command.command)
            .collect()
    } else {
        Vec::new()
    };
    let body = if commands.is_empty() {
        plan.note.clone().unwrap_or_default()
    } else {
        i18n("Run this command in a terminal:")
    };
    InstallClientText {
        heading: i18n_f("{} is required", &[client.name]),
        body,
        commands,
        docs_url: plan.docs.map(|anchor| docs_url(anchor, release_tag)),
        in_app_download: plan.in_app_download,
        managed: plan.managed,
    }
}

/// Shows the install dialog for component `id`.
///
/// Detects the host for this one call. The Clients tab, which already has a
/// [`HostInfo`], uses [`present_missing_client_with_host`] instead. Returns
/// `false` when the component is unknown or there is no window to present on,
/// so the caller can keep its old toast.
pub fn present_missing_client(parent: &impl IsA<gtk4::Widget>, id: &str) -> bool {
    present_missing_client_with_host(parent, id, HostInfo::detect())
}

/// Shows the install dialog for component `id` on a known `host`.
///
/// Returns `false` when the component is unknown or the parent has no root
/// window; the caller then falls back to its own message.
pub(crate) fn present_missing_client_with_host(
    parent: &impl IsA<gtk4::Widget>,
    id: &str,
    host: HostInfo,
) -> bool {
    let (Some(client), Some(plan)) = (missing_client(id), install_plan(id, &host)) else {
        return false;
    };
    let Some(window) = parent.root().and_downcast::<gtk4::Window>() else {
        return false;
    };
    // Several launches at once (a group connect) must not stack copies of
    // the same prompt. An already-open dialog is the prompt.
    if !claim_prompt(client.id) {
        return true;
    }
    let text = install_client_text(
        &client,
        &plan,
        host.sandbox,
        release_tag(!cfg!(debug_assertions)),
    );

    let dialog = adw::Dialog::builder()
        .title(i18n("Install"))
        .content_width(520)
        .build();
    let prompt_id = client.id;
    dialog.connect_closed(move |_| release_prompt(prompt_id));

    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&adw::HeaderBar::new());

    let content = GtkBox::new(Orientation::Vertical, 12);
    content.set_margin_top(18);
    content.set_margin_bottom(18);
    content.set_margin_start(18);
    content.set_margin_end(18);

    let heading = Label::builder()
        .label(&text.heading)
        .xalign(0.0)
        .wrap(true)
        .css_classes(["title-2"])
        .build();
    content.append(&heading);

    if !text.body.is_empty() {
        let body = Label::builder()
            .label(&text.body)
            .xalign(0.0)
            .wrap(true)
            .selectable(true)
            .build();
        content.append(&body);
    }

    if !text.commands.is_empty() {
        let commands_box = GtkBox::new(Orientation::Vertical, 6);
        commands_box.add_css_class("card");
        commands_box.set_margin_top(6);
        commands_box.set_margin_bottom(6);
        for command in &text.commands {
            let command_label = Label::builder()
                .label(*command)
                .xalign(0.0)
                .wrap(true)
                .wrap_mode(gtk4::pango::WrapMode::Char)
                .selectable(true)
                .css_classes(["monospace"])
                .margin_top(8)
                .margin_bottom(8)
                .margin_start(12)
                .margin_end(12)
                .build();
            commands_box.append(&command_label);
        }
        content.append(&commands_box);
    }

    // Up to four buttons (Cancel, Open, Install/Components, Copy) are about
    // 380 px in a row; a WrapBox moves the last ones to a second line in a
    // narrow window. Without libadwaita 1.7 the row stays a plain box.
    #[cfg(feature = "adw-1-7")]
    let buttons = {
        let wrap = adw::WrapBox::new();
        wrap.set_child_spacing(8);
        wrap.set_line_spacing(8);
        wrap.set_natural_line_length(380);
        wrap.set_align(1.0);
        wrap
    };
    #[cfg(not(feature = "adw-1-7"))]
    let buttons = GtkBox::new(Orientation::Horizontal, 8);
    buttons.set_halign(Align::End);
    buttons.set_margin_top(6);

    let cancel = Button::builder().label(i18n("Cancel")).build();
    let dialog_weak = dialog.downgrade();
    cancel.connect_clicked(move |_| {
        if let Some(dialog) = dialog_weak.upgrade() {
            dialog.close();
        }
    });
    buttons.append(&cancel);

    if let Some(url) = text.docs_url.clone() {
        let open = Button::builder().label(i18n("Open")).build();
        let docs_window = window.clone();
        open.connect_clicked(move |_| {
            gtk4::UriLauncher::new(&url).launch(
                Some(&docs_window),
                gtk4::gio::Cancellable::NONE,
                |result| {
                    if let Err(error) = result
                        && !error.matches(gtk4::DialogError::Dismissed)
                    {
                        tracing::warn!(%error, "could not open the install documentation");
                    }
                },
            );
        });
        buttons.append(&open);
    }

    // In a sandbox the registry cannot give a command; when the component can
    // be downloaded in the app, offer the Components dialog instead of a dead
    // end. On a native host the allow-list offers the managed install. The
    // dialog closes first, so there is no stacked dialog.
    let components_label = if text.managed {
        Some(i18n("Install in RustConn"))
    } else if text.in_app_download {
        Some(i18n("Components"))
    } else {
        None
    };
    if let Some(label) = components_label {
        let components = Button::builder().label(label).build();
        let dialog_weak = dialog.downgrade();
        let components_window = window.clone();
        components.connect_clicked(move |_| {
            if let Some(dialog) = dialog_weak.upgrade() {
                dialog.close();
            }
            if let Some(components) =
                crate::dialogs::FlatpakComponentsDialog::new(Some(&components_window))
            {
                components.present();
            }
        });
        buttons.append(&components);
    }

    if !text.commands.is_empty() {
        let copy_text = text.commands.join("\n");
        let copy = Button::builder()
            .label(i18n("Copy"))
            .css_classes(["suggested-action"])
            .build();
        let copy_weak = copy.downgrade();
        copy.connect_clicked(move |button| {
            button.display().clipboard().set_text(&copy_text);
            button.set_label(&i18n("Copied"));
            let copy_weak = copy_weak.clone();
            glib::timeout_add_local_once(std::time::Duration::from_millis(1500), move || {
                if let Some(button) = copy_weak.upgrade() {
                    button.set_label(&i18n("Copy"));
                }
            });
        });
        buttons.append(&copy);
    }

    content.append(&buttons);
    toolbar.set_content(Some(&content));
    dialog.set_child(Some(&toolbar));
    dialog.present(Some(parent));
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn client(name: &'static str) -> MissingClient {
        MissingClient {
            id: "test",
            name,
            binary: Some("test"),
            protocols: &["ssh"],
            doc_anchor: None,
        }
    }

    fn plan(
        commands: Vec<&'static str>,
        docs: Option<&'static str>,
        note: Option<&str>,
    ) -> InstallPlan {
        InstallPlan {
            commands: commands
                .into_iter()
                .map(|command| rustconn_core::protocol::PackageCommand {
                    manager: rustconn_core::protocol::PackageManager::Apt,
                    command,
                })
                .collect(),
            docs,
            note: note.map(str::to_string),
            managed: false,
            in_app_download: false,
        }
    }

    #[test]
    fn docs_url_uses_the_release_tag_then_main() {
        assert_eq!(
            docs_url("docs/USER_GUIDE.md#spice", Some("v0.27.0")),
            "https://github.com/totoshko88/RustConn/blob/v0.27.0/docs/USER_GUIDE.md#spice"
        );
        assert_eq!(
            docs_url("docs/USER_GUIDE.md#spice", None),
            "https://github.com/totoshko88/RustConn/blob/main/docs/USER_GUIDE.md#spice"
        );
        assert_eq!(
            docs_url("docs/USER_GUIDE.md#spice", Some("")),
            "https://github.com/totoshko88/RustConn/blob/main/docs/USER_GUIDE.md#spice"
        );
    }

    /// A release build links to the tag `release.sh` creates for its version
    /// (`v` and the version), a development build to `main`. `cargo test`
    /// builds with debug assertions, so the release case is only reachable
    /// through the argument.
    #[test]
    fn release_builds_link_to_their_tag_and_development_builds_to_main() {
        let version = env!("CARGO_PKG_VERSION");
        assert_eq!(release_tag(true), Some(format!("v{version}").as_str()));
        assert_eq!(
            docs_url("docs/USER_GUIDE.md#telnet", release_tag(true)),
            format!(
                "https://github.com/totoshko88/RustConn/blob/v{version}/docs/USER_GUIDE.md#telnet"
            )
        );
        assert_eq!(release_tag(false), None);
        assert_eq!(
            docs_url("docs/USER_GUIDE.md#telnet", release_tag(false)),
            "https://github.com/totoshko88/RustConn/blob/main/docs/USER_GUIDE.md#telnet"
        );
    }

    #[test]
    fn text_with_a_command_has_the_instruction_and_docs() {
        let text = install_client_text(
            &client("mosh"),
            &plan(
                vec!["sudo apt install mosh"],
                Some("docs/USER_GUIDE.md#mosh-protocol"),
                None,
            ),
            SandboxKind::None,
            Some("v0.27.0"),
        );
        assert_eq!(text.heading, "mosh is required");
        assert_eq!(text.body, "Run this command in a terminal:");
        assert_eq!(text.commands, ["sudo apt install mosh"]);
        assert_eq!(
            text.docs_url.as_deref(),
            Some(
                "https://github.com/totoshko88/RustConn/blob/v0.27.0/docs/USER_GUIDE.md#mosh-protocol"
            )
        );
    }

    #[test]
    fn text_without_commands_uses_the_note_and_may_have_no_docs_line() {
        let text = install_client_text(
            &client("Proton Pass CLI"),
            &plan(vec![], None, Some("Install it from the vendor's website.")),
            SandboxKind::None,
            None,
        );
        assert_eq!(text.body, "Install it from the vendor's website.");
        assert!(text.commands.is_empty());
        assert_eq!(text.docs_url, None);
    }

    #[test]
    fn text_with_no_command_and_no_note_still_has_a_heading() {
        let text = install_client_text(
            &client("rdesktop"),
            &plan(
                vec![],
                Some("docs/USER_GUIDE.md#choosing-the-freerdp-client"),
                None,
            ),
            SandboxKind::None,
            None,
        );
        assert_eq!(text.heading, "rdesktop is required");
        assert!(text.body.is_empty());
        assert!(text.docs_url.is_some());
    }

    /// The launchers wired to this dialog. Each row is a call site, its
    /// registry id and the protocol that call site serves.
    const WIRED_LAUNCHERS: &[(&str, &str, &str)] = &[
        ("SPICE viewer", "spice", "spice"),
        ("Serial", "picocom", "serial"),
        ("MOSH", "mosh", "mosh"),
        ("Kubernetes", "kubectl", "kubernetes"),
        ("Telnet", "telnet", "telnet"),
        ("Midnight Commander", "mc", "sftp"),
        ("WinRM", "evil-winrm", "winrm"),
        ("Run Local Script", "pywinrm", "winrm"),
    ];

    #[test]
    fn wired_launchers_resolve_in_the_registry_with_their_protocol() {
        use rustconn_core::protocol::{HostOs, PackageManager};

        let host = HostInfo {
            os: HostOs::Linux,
            package_manager: Some(PackageManager::Apt),
            sandbox: SandboxKind::None,
            rhel_family: false,
            arch: rustconn_core::protocol::HostArch::X86_64,
        };
        for (site, id, protocol) in WIRED_LAUNCHERS {
            let client =
                missing_client(id).unwrap_or_else(|| panic!("{site}: no registry id `{id}`"));
            assert!(
                client.protocols.contains(protocol),
                "{site}: `{id}` protocols are {:?}",
                client.protocols
            );
            assert!(
                install_plan(id, &host).is_some(),
                "{site}: `{id}` has no install plan"
            );
        }
    }

    #[test]
    fn text_flags_an_in_app_download_for_the_components_button() {
        let mut downloadable = plan(
            vec![],
            Some("docs/USER_GUIDE.md#kubernetes-shell"),
            Some("kubectl can be downloaded from inside the app (Components)."),
        );
        downloadable.in_app_download = true;
        let text = install_client_text(
            &client("kubectl"),
            &downloadable,
            SandboxKind::Flatpak,
            None,
        );
        assert!(text.in_app_download);
        assert!(text.commands.is_empty());
        assert_eq!(
            text.body,
            "kubectl can be downloaded from inside the app (Components)."
        );
        assert!(!plan(vec!["sudo apt install mosh"], None, None).in_app_download);
    }

    #[test]
    fn text_flags_a_native_managed_install() {
        let mut managed = plan(
            vec![],
            Some("docs/USER_GUIDE.md#kubernetes-shell"),
            Some("No package-manager command is known for kubectl."),
        );
        managed.managed = true;
        let text = install_client_text(&client("kubectl"), &managed, SandboxKind::None, None);
        assert!(text.managed);
    }

    /// A sandbox never shows a command, even if a plan carried one, and the
    /// body falls back to the plan's note.
    #[test]
    fn text_in_a_sandbox_drops_commands() {
        let text = install_client_text(
            &client("mosh"),
            &plan(
                vec!["sudo apt install mosh"],
                None,
                Some("Install mosh on the host system."),
            ),
            SandboxKind::Flatpak,
            None,
        );
        assert!(text.commands.is_empty());
        assert_eq!(text.body, "Install mosh on the host system.");
        assert_eq!(text.docs_url, None);
    }

    /// A group connect launches several sessions at once; only one dialog
    /// per component may be open.
    #[test]
    fn one_open_prompt_per_component() {
        assert!(claim_prompt("test-mc"));
        assert!(!claim_prompt("test-mc"));
        assert!(claim_prompt("test-telnet"));
        release_prompt("test-mc");
        assert!(claim_prompt("test-mc"));
        release_prompt("test-mc");
        release_prompt("test-telnet");
    }
}
