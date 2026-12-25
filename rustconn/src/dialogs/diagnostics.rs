//! The Diagnose Connection dialog.
//!
//! Runs [`rustconn_core::diagnostics`] on one connection and shows the five
//! steps as expanders under a one-sentence verdict. The run starts when the
//! dialog opens (choosing the menu item was the explicit action), never blocks
//! the main thread (it lives on its own thread with its own runtime, like the
//! network scan) and stops when **Cancel** is pressed or the dialog is closed.
//!
//! Nothing here changes a connection, a vault or a setting. A button for a
//! suggested action (Unlock, Edit Connection…) appears only when the caller
//! passes an [`ActionHandler`]; the dialog itself cannot carry those out.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use adw::prelude::*;
use gtk4::prelude::*;
use libadwaita as adw;
use rustconn_core::config::{SecretBackendType, SecretSettings};
use rustconn_core::diagnostics::env::{ComponentState, VaultState};
use rustconn_core::diagnostics::model::{
    Check, CheckStatus, ComponentId, Detail, DiagnosticsEvent, DiagnosticsReport,
    RecommendedAction, StepId,
};
use rustconn_core::diagnostics::{
    DiagnosticsOptions, DiagnosticsRequest, Identity, SystemEnv, render, run, text,
};
use rustconn_core::models::{Connection, ConnectionGroup, PasswordSource};
use rustconn_core::secret::CancellationToken;
use rustconn_core::testing::TestContext;
use uuid::Uuid;

use super::diagnostics_text as words;
use crate::i18n::{i18n, i18n_f};
use crate::state::SharedAppState;

/// What the application does when the person presses the button of a suggested
/// action. The dialog stays open; the caller decides whether to close it.
pub type ActionHandler = Rc<dyn Fn(RecommendedAction)>;

/// A message from the worker thread.
enum Message {
    Event(DiagnosticsEvent),
    Done(Box<DiagnosticsReport>),
}

/// Opens the dialog for `connection_id` and starts the checks.
///
/// Does nothing when the connection no longer exists.
pub fn present_diagnostics(
    parent: &impl IsA<gtk4::Widget>,
    state: &SharedAppState,
    connection_id: Uuid,
    on_action: Option<ActionHandler>,
) {
    let snapshot = {
        // Another handler may hold the state; do not panic on a RefCell borrow.
        let Ok(mut state) = state.try_borrow_mut() else {
            return;
        };
        let Some(connection) = state.get_connection(connection_id).cloned() else {
            return;
        };
        Snapshot {
            connection,
            connections: state.connection_manager().list_connections_owned(),
            groups: state.list_groups().into_iter().cloned().collect(),
            network: state.settings().network.clone(),
            secrets: state.settings().secrets.clone(),
            variables: state
                .settings()
                .global_variables
                .iter()
                .map(|v| v.name.clone())
                .collect(),
        }
    };
    let view = View::new(snapshot, on_action);
    view.dialog.present(Some(parent));
    view.start();
}

/// The inputs of a run, copied so the worker thread owns them.
struct Snapshot {
    connection: Connection,
    connections: Vec<Connection>,
    groups: Vec<ConnectionGroup>,
    network: rustconn_core::config::NetworkSettings,
    secrets: SecretSettings,
    variables: std::collections::HashSet<String>,
}

#[derive(Clone)]
struct View {
    dialog: adw::Dialog,
    snapshot: Rc<Snapshot>,
    on_action: Option<ActionHandler>,
    toasts: adw::ToastOverlay,
    summary_icon: gtk4::Image,
    summary_title: gtk4::Label,
    summary_detail: gtk4::Label,
    spinner: crate::spinner::Spinner,
    action_button: gtk4::Button,
    steps: gtk4::Box,
    details_switch: adw::SwitchRow,
    run_button: gtk4::Button,
    copy_button: gtk4::Button,
    cancel: Rc<RefCell<CancellationToken>>,
    running: Rc<Cell<bool>>,
    report: Rc<RefCell<Option<DiagnosticsReport>>>,
    action: Rc<Cell<Option<RecommendedAction>>>,
    /// Bumped on every run, so a stale worker's messages are dropped.
    generation: Rc<Cell<u32>>,
}

impl View {
    fn new(snapshot: Snapshot, on_action: Option<ActionHandler>) -> Self {
        let dialog = adw::Dialog::builder()
            .title(i18n("Diagnose Connection"))
            .content_width(480)
            .content_height(560)
            .build();

        let header = adw::HeaderBar::new();
        let copy_button = gtk4::Button::from_icon_name("edit-copy-symbolic");
        copy_button.set_tooltip_text(Some(&i18n("Copy Report")));
        copy_button.update_property(&[gtk4::accessible::Property::Label(&i18n("Copy Report"))]);
        copy_button.set_sensitive(false);
        header.pack_end(&copy_button);

        let summary_icon = gtk4::Image::from_icon_name("content-loading-symbolic");
        summary_icon.set_pixel_size(32);
        summary_icon.set_accessible_role(gtk4::AccessibleRole::Presentation);
        let spinner = crate::spinner::sized(32, 32);
        let icon_stack = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        icon_stack.set_halign(gtk4::Align::Center);
        icon_stack.append(&summary_icon);
        icon_stack.append(&spinner);

        let summary_title = gtk4::Label::new(Some(&i18n("Checking…")));
        summary_title.add_css_class("title-2");
        summary_title.set_wrap(true);
        summary_title.set_justify(gtk4::Justification::Center);
        let summary_detail = gtk4::Label::new(None);
        summary_detail.set_wrap(true);
        summary_detail.set_justify(gtk4::Justification::Center);
        summary_detail.set_selectable(true);
        summary_detail.add_css_class("dim-label");
        let action_button = gtk4::Button::new();
        action_button.add_css_class("pill");
        action_button.add_css_class("suggested-action");
        action_button.set_halign(gtk4::Align::Center);
        action_button.set_visible(false);

        let summary = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
        summary.append(&icon_stack);
        summary.append(&summary_title);
        summary.append(&summary_detail);
        summary.append(&action_button);

        let steps = gtk4::Box::new(gtk4::Orientation::Vertical, 12);

        let details_switch = adw::SwitchRow::builder()
            .title(i18n("Include host names and details"))
            .subtitle(i18n(
                "Adds host names and key file names to the copied report. Check it before you share it.",
            ))
            .build();
        let report_group = adw::PreferencesGroup::builder()
            .title(i18n("Report"))
            .build();
        report_group.add(&details_switch);

        let run_button = gtk4::Button::with_label(&i18n("Cancel"));
        run_button.add_css_class("pill");
        run_button.set_halign(gtk4::Align::Center);

        let content = gtk4::Box::new(gtk4::Orientation::Vertical, 18);
        content.set_margin_top(12);
        content.set_margin_bottom(18);
        content.set_margin_start(12);
        content.set_margin_end(12);
        content.append(&summary);
        content.append(&steps);
        content.append(&report_group);
        content.append(&run_button);

        let clamp = adw::Clamp::builder()
            .maximum_size(560)
            .tightening_threshold(360)
            .child(&content)
            .build();
        let scroll = gtk4::ScrolledWindow::builder()
            .hscrollbar_policy(gtk4::PolicyType::Never)
            .vexpand(true)
            .child(&clamp)
            .build();
        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&header);
        toolbar.set_content(Some(&scroll));
        let toasts = adw::ToastOverlay::new();
        toasts.set_child(Some(&toolbar));
        dialog.set_child(Some(&toasts));

        let view = Self {
            dialog,
            snapshot: Rc::new(snapshot),
            on_action,
            toasts,
            summary_icon,
            summary_title,
            summary_detail,
            spinner,
            action_button,
            steps,
            details_switch,
            run_button,
            copy_button,
            cancel: Rc::new(RefCell::new(CancellationToken::new())),
            running: Rc::new(Cell::new(false)),
            report: Rc::new(RefCell::new(None)),
            action: Rc::new(Cell::new(None)),
            generation: Rc::new(Cell::new(0)),
        };
        view.connect();
        view
    }

    fn connect(&self) {
        let view = self.clone();
        self.run_button.connect_clicked(move |_| {
            if view.running.get() {
                view.cancel.borrow().cancel();
                // The worker may need a moment to stop; show that the click
                // registered and stop further clicks.
                view.run_button.set_label(&i18n("Cancelling…"));
                view.run_button.set_sensitive(false);
            } else {
                view.start();
            }
        });
        let view = self.clone();
        self.copy_button
            .connect_clicked(move |_| view.copy_report());
        let view = self.clone();
        self.action_button.connect_clicked(move |_| {
            if let (Some(handler), Some(action)) = (&view.on_action, view.action.get()) {
                handler(action);
            }
        });
        // Closing the dialog stops the run: the worker ends with its channel.
        let view = self.clone();
        self.dialog.connect_closed(move |_| {
            view.generation.set(view.generation.get().wrapping_add(1));
            view.cancel.borrow().cancel();
        });
    }

    fn set_running(&self, running: bool) {
        self.running.set(running);
        self.run_button.set_sensitive(true);
        self.spinner.set_visible(running);
        self.summary_icon.set_visible(!running);
        self.copy_button
            .set_sensitive(!running && self.report.borrow().is_some());
        if running {
            self.run_button.set_label(&i18n("Cancel"));
        } else {
            // Not suggested: the Unlock / Edit button above is the one
            // recommended next step, and a view carries one emphasized button.
            self.run_button.set_label(&i18n("Run Again"));
        }
    }

    /// Starts a run on a worker thread and feeds its progress into the dialog.
    fn start(&self) {
        while let Some(child) = self.steps.first_child() {
            self.steps.remove(&child);
        }
        *self.report.borrow_mut() = None;
        self.action.set(None);
        self.action_button.set_visible(false);
        self.summary_title.set_label(&i18n("Checking…"));
        self.summary_detail.set_label("");
        self.set_running(true);

        let generation = self.generation.get().wrapping_add(1);
        self.generation.set(generation);
        let token = CancellationToken::new();
        *self.cancel.borrow_mut() = token.clone();

        let (sender, receiver) = async_channel::unbounded::<Message>();
        let snapshot = Arc::new(OwnedSnapshot::from(&*self.snapshot));
        std::thread::spawn(move || {
            let runtime = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime,
                Err(error) => {
                    tracing::error!(%error, "diagnostics runtime could not start");
                    return;
                }
            };
            let env = system_env(&snapshot.secrets);
            let options = DiagnosticsOptions {
                defined_variables: snapshot.variables.clone(),
                ..DiagnosticsOptions::default()
            };
            let request = DiagnosticsRequest {
                connection: &snapshot.connection,
                ctx: TestContext {
                    connections: &snapshot.connections,
                    groups: &snapshot.groups,
                    network: &snapshot.network,
                },
                options: &options,
            };
            let events = sender.clone();
            let report = runtime.block_on(run(request, &env, &token, &move |event| {
                // A closed channel means the dialog is gone; the token ends the run.
                let _ = events.try_send(Message::Event(event));
            }));
            let _ = sender.try_send(Message::Done(Box::new(report)));
        });

        let view = self.clone();
        gtk4::glib::spawn_future_local(async move {
            while let Ok(message) = receiver.recv().await {
                if view.generation.get() != generation {
                    return;
                }
                match message {
                    Message::Event(DiagnosticsEvent::CheckStarted(_, id)) => {
                        view.summary_detail
                            .set_label(&i18n_f("Checking: {}", &[&words::check_label(id)]));
                    }
                    Message::Event(
                        DiagnosticsEvent::CheckFinished(_)
                        | DiagnosticsEvent::StepStarted(_)
                        | DiagnosticsEvent::Finished,
                    ) => {}
                    Message::Done(report) => view.show_report(*report),
                }
            }
            if view.generation.get() == generation && view.running.get() {
                // The worker ended without a report (its runtime could not start).
                view.summary_title
                    .set_label(&i18n("The checks could not run."));
                view.summary_detail.set_label("");
                view.set_running(false);
            }
        });
    }

    fn show_report(&self, report: DiagnosticsReport) {
        let who = Identity::current();
        for step in &report.steps {
            self.steps
                .append(&step_row(step.step, step.status, &step.checks, &who));
        }

        let (icon, title) = if report.cancelled {
            ("dialog-information-symbolic", i18n("Cancelled"))
        } else {
            match report.verdict {
                CheckStatus::Passed | CheckStatus::Skipped => {
                    ("object-select-symbolic", i18n("No problems found"))
                }
                CheckStatus::Warning => (
                    "dialog-warning-symbolic",
                    i18n("The connection may have problems"),
                ),
                CheckStatus::Failed => (
                    "dialog-error-symbolic",
                    i18n("The connection will probably fail"),
                ),
            }
        };
        self.summary_icon.set_icon_name(Some(icon));
        self.summary_title.set_label(&title);
        // The title is not a live region; tell a screen reader the run ended.
        self.summary_title
            .announce(&title, gtk4::AccessibleAnnouncementPriority::Medium);
        let detail = match report.primary_check() {
            Some(check) => {
                let mut line = format!(
                    "{}: {}",
                    words::check_label(check.id),
                    words::finding(check.finding.code)
                );
                if let Some(action) = check.action {
                    line.push('\n');
                    line.push_str(&words::action_text(action));
                }
                self.offer(check.action);
                line
            }
            None if report.cancelled => i18n("What finished before you cancelled is listed below."),
            None => i18n(
                "No problem was found in the checks that ran. That does not promise the connection will succeed.",
            ),
        };
        self.summary_detail.set_label(&detail);
        *self.report.borrow_mut() = Some(report);
        self.set_running(false);
    }

    /// Shows the button of the suggested action, when the caller can carry it out.
    fn offer(&self, action: Option<RecommendedAction>) {
        self.action.set(action);
        let label = action
            .filter(|_| self.on_action.is_some())
            .and_then(words::action_button);
        match label {
            Some(label) => {
                self.action_button.set_label(&label);
                self.action_button.set_visible(true);
            }
            None => self.action_button.set_visible(false),
        }
    }

    fn copy_report(&self) {
        let Some(report) = self.report.borrow().clone() else {
            return;
        };
        let detail = if self.details_switch.is_active() {
            Detail::Detailed
        } else {
            Detail::Safe
        };
        let report_text = render(&report, detail, &Identity::current());
        self.dialog.clipboard().set_text(&report_text);
        self.toasts
            .add_toast(crate::toast::plain_toast(&i18n("Report copied")));
    }
}

/// [`Snapshot`] again, `Send`: a worker thread cannot hold the `Rc`.
struct OwnedSnapshot {
    connection: Connection,
    connections: Vec<Connection>,
    groups: Vec<ConnectionGroup>,
    network: rustconn_core::config::NetworkSettings,
    secrets: SecretSettings,
    variables: std::collections::HashSet<String>,
}

impl From<&Snapshot> for OwnedSnapshot {
    fn from(s: &Snapshot) -> Self {
        Self {
            connection: s.connection.clone(),
            connections: s.connections.clone(),
            groups: s.groups.clone(),
            network: s.network.clone(),
            secrets: s.secrets.clone(),
            variables: s.variables.clone(),
        }
    }
}

/// The real system, with the application's knowledge plugged in: which FreeRDP
/// the connect path would launch, and whether the secret backend is unlocked.
fn system_env(secrets: &SecretSettings) -> SystemEnv {
    let secrets = secrets.clone();
    SystemEnv::new()
        .with_component_probe(Arc::new(|id| match id {
            // The cached probe the connect path uses, so the dialog and a real
            // connection agree on which client is usable.
            ComponentId::FreeRdp => crate::embedded_rdp::detect::detect_best_freerdp()
                .map(|_| ComponentState::Installed(None)),
            _ => None,
        }))
        .with_vault_probe(Arc::new(move |connection| {
            vault_state(&secrets, connection)
        }))
}

/// What the credential path would find, without asking for anything.
///
/// Mirrors the two checks `AppState` runs before it resolves (the portable
/// file's session passphrase, a Bitwarden session). A KeePass database or a
/// per-connection backend profile is not looked into: those are `Unknown`, a
/// warning, rather than a guess.
fn vault_state(secrets: &SecretSettings, connection: &Connection) -> VaultState {
    if connection.secret_backend.is_some() || connection.password_source != PasswordSource::Vault {
        return VaultState::Unknown;
    }
    match secrets.preferred_backend {
        SecretBackendType::PortableEncryptedFile if secrets.portable_passphrase.is_none() => {
            VaultState::Locked
        }
        SecretBackendType::Bitwarden => {
            let dir = secrets.bitwarden_data_dir.as_deref();
            let unlocked = secrets.bitwarden_storage()
                != rustconn_core::secret::CredentialStorage::None
                || rustconn_core::secret::has_session_key_in(dir)
                || (dir.is_none() && std::env::var_os("BW_SESSION").is_some_and(|v| !v.is_empty()));
            if unlocked {
                VaultState::Available(None)
            } else {
                VaultState::Locked
            }
        }
        _ => VaultState::Unknown,
    }
}

fn status_icon(status: CheckStatus) -> (&'static str, &'static str) {
    match status {
        CheckStatus::Passed => ("object-select-symbolic", "success"),
        CheckStatus::Warning => ("dialog-warning-symbolic", "warning"),
        CheckStatus::Failed => ("dialog-error-symbolic", "error"),
        CheckStatus::Skipped => ("action-unavailable-symbolic", "dim-label"),
    }
}

fn status_image(status: CheckStatus) -> gtk4::Image {
    let (name, class) = status_icon(status);
    let image = gtk4::Image::from_icon_name(name);
    image.add_css_class(class);
    // The word beside it says the same; the icon is decoration for a reader.
    image.set_accessible_role(gtk4::AccessibleRole::Presentation);
    image
}

fn step_row(
    step: StepId,
    status: CheckStatus,
    checks: &[Check],
    who: &Identity,
) -> adw::ExpanderRow {
    let row = adw::ExpanderRow::builder()
        .use_markup(false)
        .title(words::step_title(step))
        .subtitle(words::status_word(status))
        .build();
    row.add_prefix(&status_image(status));
    row.set_expanded(matches!(status, CheckStatus::Warning | CheckStatus::Failed));
    for check in checks {
        row.add_row(&check_row(check, who));
    }
    if checks.is_empty() {
        let empty = adw::ActionRow::builder()
            .title(words::skip_text(
                rustconn_core::diagnostics::SkipReason::NotApplicable,
            ))
            .build();
        row.add_row(&empty);
    }
    row
}

fn check_row(check: &Check, who: &Identity) -> adw::ActionRow {
    let label = words::check_label(check.id);
    let mut subtitle = match (check.status, check.skip) {
        (CheckStatus::Skipped, Some(reason)) => words::skip_text(reason),
        _ => words::finding(check.finding.code),
    };
    // On the person's own screen the host is shown; a copied report decides
    // separately what to include.
    let values = text::fields_text(&check.finding.fields, Detail::Detailed, who);
    if !values.is_empty() {
        subtitle = format!("{subtitle} ({values})");
    }
    if let Some(action) = check.action {
        subtitle = format!("{subtitle}\n{}", words::action_text(action));
    }
    // Host names and error text are data, not markup.
    let row = adw::ActionRow::builder()
        .use_markup(false)
        .title(&label)
        .subtitle(&subtitle)
        .title_lines(0)
        .subtitle_lines(0)
        .build();
    row.add_prefix(&status_image(check.status));
    let word = gtk4::Label::new(Some(&words::status_word(check.status)));
    word.add_css_class("caption");
    word.add_css_class("dim-label");
    row.add_suffix(&word);
    row
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vault_connection() -> Connection {
        let mut c = Connection::new_ssh("a".into(), "h".into(), 22);
        c.password_source = PasswordSource::Vault;
        c
    }

    #[test]
    fn a_portable_store_without_its_passphrase_is_locked() {
        let secrets = SecretSettings {
            preferred_backend: SecretBackendType::PortableEncryptedFile,
            portable_passphrase: None,
            ..SecretSettings::default()
        };
        assert_eq!(
            vault_state(&secrets, &vault_connection()),
            VaultState::Locked
        );
    }

    #[test]
    fn what_the_dialog_cannot_tell_is_unknown_not_a_guess() {
        let secrets = SecretSettings::default();
        let mut c = vault_connection();
        c.secret_backend = Some(Uuid::new_v4());
        assert_eq!(vault_state(&secrets, &c), VaultState::Unknown);
        let mut prompt = vault_connection();
        prompt.password_source = PasswordSource::Prompt;
        assert_eq!(vault_state(&secrets, &prompt), VaultState::Unknown);
    }
}
