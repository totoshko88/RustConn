//! "Run Local Script…": runs a local script on the selected hosts, bash over SSH
//! or PowerShell over WinRM.
//!
//! The ssh arguments, jump hosts and passwords come from
//! [`build_key_setup_launch`], i.e. from the same code a live session uses; the
//! run itself is [`rustconn_core::remote_script`].

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Duration;

use adw::prelude::*;
use gtk4::glib;
use libadwaita as adw;
use rustconn_core::automation::ScriptEngine;
use rustconn_core::config::ConfigManager;
use rustconn_core::models::{Connection, ConnectionGroup, PasswordSource, ProtocolType};
use rustconn_core::remote_script::{
    self, AskRequest, AskSink, DEFAULT_HOST_TIMEOUT, DEFAULT_PARALLEL, LaunchError, MAX_PARALLEL,
    RemoteHost, RunOptions, ScriptEvent, ScriptEventSink, ScriptFileError, ScriptKind,
    ScriptOutcome, ScriptTransport, WinRmTarget,
};
use rustconn_core::script::ScriptManager;
use secrecy::{ExposeSecret, SecretString};
use uuid::Uuid;

use super::protocols::{
    dash_refusal_message, resolve_connection_target, resolve_globals_with_ask,
    ssh_tunnel_params_via_jump, start_gateway_probe_quiet, substitute_variables,
};
use super::protocols_ssh::build_key_setup_launch;
use super::types::SharedSidebar;
use crate::i18n::{i18n, i18n_f, ni18n_f};
use crate::state::SharedAppState;
use crate::utils::spawn_blocking_with_callback;

/// How often script progress is copied to the window.
const EVENT_POLL: Duration = Duration::from_millis(50);
/// Most events applied per poll, so a chatty script cannot stall the window.
const EVENTS_PER_POLL: usize = 500;

/// One line of the host list.
///
/// The status is the row's subtitle, which a screen reader reads with the
/// host's name; a suffix label is not part of what the row announces. The
/// icon repeats it as a shape, so a screen reader skips it.
struct HostRow {
    row: adw::ActionRow,
    icon: gtk4::Image,
}

impl HostRow {
    fn new(name: &str) -> Self {
        let icon = gtk4::Image::builder()
            .accessible_role(gtk4::AccessibleRole::Presentation)
            .visible(false)
            .build();
        let row = adw::ActionRow::builder()
            .title(name)
            .subtitle(i18n("Waiting"))
            .use_markup(false)
            .build();
        row.add_prefix(&icon);
        Self { row, icon }
    }

    /// Sets the status text and its icon; `None` hides the icon.
    fn set_status(&self, text: &str, icon: Option<&str>) {
        self.row.set_subtitle(text);
        self.icon.set_icon_name(icon);
        self.icon.set_visible(icon.is_some());
    }
}

/// The icon of a finished host: a check for success, a warning for a run that
/// was stopped and an error for everything else, so a failed host stands out
/// without relying on colour.
fn outcome_icon(outcome: ScriptOutcome) -> &'static str {
    match outcome {
        ScriptOutcome::Succeeded => "object-select-symbolic",
        ScriptOutcome::TimedOut | ScriptOutcome::Cancelled => "dialog-warning-symbolic",
        ScriptOutcome::ScriptFailed { .. }
        | ScriptOutcome::StepFailed
        | ScriptOutcome::ConnectionFailed
        | ScriptOutcome::NotStarted => "dialog-error-symbolic",
    }
}

/// The icon of a host whose script is running.
const RUNNING_ICON: &str = "content-loading-symbolic";

/// The read-only example a fresh dialog starts from. It only reads: running it
/// changes nothing on a host.
const EXAMPLE_SCRIPT: &str = r#"#!/usr/bin/env bash
# Read-only inventory: RustConn pipes this to bash on every selected SSH host.
echo "host: $(hostname 2>/dev/null || uname -n)"
echo "user: $(id -un 2>/dev/null)"
echo "kernel: $(uname -srm 2>/dev/null)"
echo "uptime: $(uptime 2>/dev/null)"
"#;

/// The window of one run.
struct RunView {
    dialog: adw::Dialog,
    stack: gtk4::Stack,
    title: adw::WindowTitle,
    run_button: gtk4::Button,
    stop_button: gtk4::Button,
    rerun_button: gtk4::Button,
    list: gtk4::ListBox,
    output_view: gtk4::TextView,
    rows: RefCell<Vec<HostRow>>,
    output: RefCell<Vec<String>>,
    selected: Cell<usize>,
    cancel: Arc<AtomicBool>,
    /// The answers of hosts set to ask at connect, until the run has started.
    typed_passwords: RefCell<HashMap<Uuid, SecretString>>,
    succeeded: Cell<usize>,
    failed: Cell<usize>,
    finished: Cell<usize>,
    /// Whether this run already offered the pywinrm install prompt. Every
    /// WinRM host fails on the same missing library, so one prompt per run.
    pywinrm_prompted: Cell<bool>,
    /// Set when the user asked to close a running window: it closes once
    /// every host has stopped.
    close_when_done: Cell<bool>,
    /// What the run ran — the script, its options and its targets — kept so
    /// its not-succeeded hosts can be re-run with the same settings.
    run: RefCell<Option<RunSpec>>,
    /// The last outcome of each row, aligned with `rows`; `None` while a host
    /// has not finished yet, and the fact `failed_subset` filters on.
    outcomes: RefCell<Vec<Option<ScriptOutcome>>>,
    /// The bar under the output that names this run's folder.
    folder_bar: gtk4::Box,
    folder_icon: gtk4::Image,
    folder_label: gtk4::Label,
    /// Where finished hosts' output is written, once the folder exists.
    output_dir: RefCell<Option<PathBuf>>,
}

/// What a run ran, kept after it finished so a re-run of its not-succeeded
/// hosts reuses the very same script and options.
struct RunSpec {
    script: Vec<u8>,
    options: RunOptions,
    ids: Vec<Uuid>,
    names: Vec<String>,
    file_name: String,
}

/// Says why a host was not started; core's text is untranslated.
fn launch_error_text(error: &LaunchError) -> String {
    match error {
        LaunchError::SshNotFound => {
            i18n("ssh was not found. Install OpenSSH to run scripts on SSH hosts.")
        }
        LaunchError::PythonNotFound => i18n(
            "python3 was not found. Install Python 3 with the pywinrm library to run scripts on WinRM hosts.",
        ),
        LaunchError::PyWinRmNotInstalled if rustconn_core::is_sandboxed() => i18n(
            "The pywinrm library is not installed. Install pywinrm in Menu → Components to run scripts on WinRM hosts.",
        ),
        LaunchError::PyWinRmNotInstalled => i18n(
            "The pywinrm library is not installed. Install python3-winrm from your distribution, or run: pip install pywinrm",
        ),
        LaunchError::NoWinRmPassword => {
            i18n("WinRM needs a password, and none is saved or entered for this host")
        }
        LaunchError::InvalidTarget { detail } => {
            i18n_f("This host cannot be reached with ssh: {}", &[detail])
        }
        LaunchError::PasswordNotStaged { detail } => {
            i18n_f("The password could not be handed to ssh: {}", &[detail])
        }
        LaunchError::TunnelFailed { detail } => i18n_f(
            "The SSH tunnel through the jump host could not be opened: {}",
            &[detail],
        ),
        LaunchError::RequestNotEncoded { detail } => {
            i18n_f("The WinRM request could not be prepared: {}", &[detail])
        }
        LaunchError::SpawnFailed { program, detail } => {
            i18n_f("{} could not be started: {}", &[program, detail])
        }
        LaunchError::ProductionNotConfirmed => {
            i18n("This is a production host and the run was not confirmed for production")
        }
        LaunchError::SessionNeedsSsh => i18n("A session script needs an SSH connection, not WinRM"),
    }
}

/// Shows `error` under the setup form and marks the script field, or clears
/// both with `None`. Every setup error is about the chosen file. The label
/// appears silently, so the error is also read out.
fn show_setup_error(label: &gtk4::Label, path_row: &adw::EntryRow, error: Option<&str>) {
    crate::dialogs::widgets::set_invalid(path_row, error.is_some());
    label.set_visible(error.is_some());
    if let Some(text) = error {
        label.set_text(text);
        path_row
            .upcast_ref::<gtk4::Widget>()
            .announce(text, gtk4::AccessibleAnnouncementPriority::High);
    }
}

fn script_error_text(error: &ScriptFileError) -> String {
    match error {
        ScriptFileError::Unreadable(_) => i18n("The script could not be read"),
        ScriptFileError::NotAFile => i18n("Choose a script file, not a folder"),
        ScriptFileError::Empty => i18n("The script is empty"),
        ScriptFileError::TooLarge { max } => i18n_f(
            "The script is larger than {}",
            &[glib::format_size_full(*max, glib::FormatSizeFlags::IEC_UNITS).as_str()],
        ),
        ScriptFileError::Binary => i18n("This is a binary file, not a script"),
    }
}

/// The typed password of each host set to ask at connect.
///
/// With `shared` (the "Use One Password for All Hosts" switch on) every host
/// gets that one; otherwise each host gets its own field. An empty field gives
/// that host no password, never the one typed for another host.
fn typed_passwords(
    fields: impl Iterator<Item = (Uuid, SecretString)>,
    shared: Option<SecretString>,
) -> HashMap<Uuid, SecretString> {
    let given = |secret: SecretString| (!secret.expose_secret().is_empty()).then_some(secret);
    match shared {
        Some(shared) => {
            let Some(shared) = given(shared) else {
                return HashMap::new();
            };
            fields.map(|(id, _)| (id, shared.clone())).collect()
        }
        None => fields
            .filter_map(|(id, secret)| given(secret).map(|p| (id, p)))
            .collect(),
    }
}

/// One script kind's targets.
#[derive(Default)]
struct Plan {
    ids: Vec<Uuid>,
    names: Vec<String>,
}

impl Plan {
    fn of(targets: &remote_script::ScriptTargets<'_>) -> Self {
        Self {
            ids: targets.hosts.iter().map(|c| c.id).collect(),
            names: targets.hosts.iter().map(|c| c.name.clone()).collect(),
        }
    }
}

/// What the setup form's selection resolves to, for both script kinds.
#[derive(Default)]
struct Plans {
    bash: Plan,
    powershell: Plan,
    /// Selected connections a script cannot reach at all.
    left_out: usize,
    /// Hosts that will ask for a password at connect.
    asking: Vec<(Uuid, String)>,
}

impl Plans {
    fn is_empty(&self) -> bool {
        self.bash.ids.is_empty() && self.powershell.ids.is_empty()
    }
}

/// Resolves a selection of connection and group ids to what each kind runs on.
fn plans(ids: &[Uuid], connections: &[Connection], groups: &[ConnectionGroup]) -> Plans {
    let bash = remote_script::script_targets(ids, connections, groups, ScriptKind::Bash);
    let powershell =
        remote_script::script_targets(ids, connections, groups, ScriptKind::PowerShell);
    // `skipped` counts what is not SSH for bash and not WinRM for PowerShell;
    // the difference is what neither can reach.
    let left_out = bash.skipped.saturating_sub(powershell.hosts.len());
    let asking = bash
        .hosts
        .iter()
        .chain(&powershell.hosts)
        .filter(|c| c.password_source == PasswordSource::Prompt)
        .map(|c| (c.id, c.name.clone()))
        .collect();
    Plans {
        bash: Plan::of(&bash),
        powershell: Plan::of(&powershell),
        left_out,
        asking,
    }
}

/// The connections the host picker offers, by name.
fn pickable(connections: &[Connection]) -> Vec<&Connection> {
    let mut list: Vec<&Connection> = connections
        .iter()
        .filter(|c| matches!(c.protocol, ProtocolType::Ssh | ProtocolType::WinRm))
        .collect();
    list.sort_by_key(|c| c.name.to_lowercase());
    list
}

/// The setup page's target widgets, kept so the host picker can change the
/// selection without closing the dialog.
struct TargetForm {
    connections: Rc<Vec<Connection>>,
    groups: Rc<Vec<ConnectionGroup>>,
    /// Connection ids chosen in the picker; a group id from the sidebar
    /// resolves through `script_targets` until the picker replaces the list.
    chosen: RefCell<Vec<Uuid>>,
    /// The chosen file's kind; a `.rsc` run reaches SSH hosts only.
    kind: Cell<ScriptKind>,
    hosts_row: adw::ActionRow,
    passwords_group: adw::PreferencesGroup,
    same_password_row: adw::SwitchRow,
    shared_password_row: adw::PasswordEntryRow,
    /// One field per host that asks for a password, kept when a host is
    /// deselected so a typed answer survives re-checking it.
    password_rows: RefCell<HashMap<Uuid, adw::PasswordEntryRow>>,
}

impl TargetForm {
    fn new(
        connections: Rc<Vec<Connection>>,
        groups: Rc<Vec<ConnectionGroup>>,
        chosen: Vec<Uuid>,
    ) -> Self {
        let hosts_row = adw::ActionRow::builder()
            .title(i18n("Hosts"))
            .subtitle_lines(3)
            .use_markup(false)
            .activatable(true)
            .build();
        let arrow = gtk4::Image::from_icon_name("go-next-symbolic");
        arrow.set_accessible_role(gtk4::AccessibleRole::Presentation);
        hosts_row.add_suffix(&arrow);

        let passwords_group = adw::PreferencesGroup::builder()
            .title(i18n("Passwords"))
            .description(i18n(
                "For hosts set to ask at connect. A host whose field is empty gets no password.",
            ))
            .build();
        // One answer for every host only when asked for: an empty field used to
        // reuse the one above it, which sent a password to hosts nobody typed it for.
        let same_password_row = adw::SwitchRow::builder()
            .title(i18n("Use One Password for All Hosts"))
            .build();
        let shared_password_row = adw::PasswordEntryRow::builder()
            .title(i18n("Password for All Hosts"))
            .visible(false)
            .build();
        passwords_group.add(&same_password_row);
        passwords_group.add(&shared_password_row);

        Self {
            connections,
            groups,
            chosen: RefCell::new(chosen),
            kind: Cell::new(ScriptKind::Bash),
            hosts_row,
            passwords_group,
            same_password_row,
            shared_password_row,
            password_rows: RefCell::default(),
        }
    }

    fn plans(&self) -> Plans {
        plans(&self.chosen.borrow(), &self.connections, &self.groups)
    }

    /// Re-resolves the selection and shows it; returns what it resolved to.
    fn refresh(&self) -> Plans {
        let plans = self.plans();
        self.show(&plans);
        plans
    }

    /// Shows the resolved targets, adding the field of a host picked for the
    /// first time.
    fn show(&self, plans: &Plans) {
        // A `.rsc` script runs in a session, so only SSH hosts can run it; a
        // WinRM host is left out rather than silently given a bash script.
        let ssh_only = self.kind.get() == ScriptKind::Rsc;
        let names: Vec<&str> = if ssh_only {
            plans.bash.names.iter().map(String::as_str).collect()
        } else {
            plans
                .bash
                .names
                .iter()
                .chain(&plans.powershell.names)
                .map(String::as_str)
                .collect()
        };
        let left_out = if ssh_only {
            plans.left_out + plans.powershell.names.len()
        } else {
            plans.left_out
        };
        self.hosts_row.set_subtitle(&names.join(", "));
        if left_out > 0 && ssh_only {
            self.hosts_row.set_title(&i18n_f(
                "Hosts (not using SSH, left out: {})",
                &[&left_out.to_string()],
            ));
        } else if left_out > 0 {
            self.hosts_row.set_title(&i18n_f(
                "Hosts (not using SSH or WinRM, left out: {})",
                &[&left_out.to_string()],
            ));
        } else {
            self.hosts_row.set_title(&i18n("Hosts"));
        }

        let asking: Vec<(Uuid, String)> = if ssh_only {
            plans
                .asking
                .iter()
                .filter(|(id, _)| plans.bash.ids.contains(id))
                .cloned()
                .collect()
        } else {
            plans.asking.clone()
        };
        let shared = self.same_password_row.is_active();
        self.passwords_group.set_visible(!asking.is_empty());
        self.same_password_row.set_visible(asking.len() > 1);
        self.shared_password_row.set_visible(shared);
        let mut rows = self.password_rows.borrow_mut();
        for (id, name) in &asking {
            let row = rows.entry(*id).or_insert_with(|| {
                let row = adw::PasswordEntryRow::builder().title(name).build();
                self.passwords_group.add(&row);
                row
            });
            row.set_visible(!shared);
        }
        for (id, row) in rows.iter() {
            if !asking.iter().any(|(asking, _)| asking == id) {
                row.set_visible(false);
            }
        }
    }
}

/// Shows the checklist of hosts a script can run on; the form takes the
/// confirmed selection.
fn open_picker(form: &Rc<TargetForm>, parent: &adw::Dialog) {
    let list = gtk4::ListBox::builder()
        .selection_mode(gtk4::SelectionMode::None)
        .css_classes(["boxed-list"])
        .build();
    let checks: Vec<(Uuid, gtk4::CheckButton)> = {
        let chosen = form.chosen.borrow();
        pickable(&form.connections)
            .into_iter()
            .map(|connection| {
                let check = gtk4::CheckButton::new();
                check.set_active(chosen.contains(&connection.id));
                let protocol = match connection.protocol {
                    ProtocolType::WinRm => "WinRM",
                    _ => "SSH",
                };
                let row = adw::ActionRow::builder()
                    .title(&connection.name)
                    .use_markup(false)
                    .subtitle(&format!("{} · {protocol}", connection.host))
                    .activatable(true)
                    .build();
                row.add_suffix(&check);
                row.set_activatable_widget(Some(&check));
                list.append(&row);
                (connection.id, check)
            })
            .collect()
    };

    let search = gtk4::SearchEntry::new();
    crate::dialogs::widgets::close_dialog_on_escape(&search);
    search.set_placeholder_text(Some(&i18n("Search")));
    search.update_property(&[gtk4::accessible::Property::Label(&i18n("Search"))]);
    {
        let query = Rc::new(RefCell::new(String::new()));
        let filter_query = Rc::clone(&query);
        list.set_filter_func(move |row| {
            row.downcast_ref::<adw::ActionRow>().is_some_and(|row| {
                row.title()
                    .to_lowercase()
                    .contains(filter_query.borrow().as_str())
            })
        });
        let list = list.clone();
        search.connect_search_changed(move |entry| {
            *query.borrow_mut() = entry.text().to_lowercase();
            list.invalidate_filter();
        });
    }

    let all = gtk4::Button::with_label(&i18n("Select All"));
    let none = gtk4::Button::with_label(&i18n("Deselect All"));
    for (button, active) in [(&all, true), (&none, false)] {
        button.add_css_class("flat");
        let checks = checks.clone();
        button.connect_clicked(move |_| {
            for (_, check) in &checks {
                check.set_active(active);
            }
        });
    }
    let bar = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
    bar.append(&search);
    bar.append(&all);
    bar.append(&none);
    search.set_hexpand(true);

    let content = gtk4::Box::new(gtk4::Orientation::Vertical, 12);
    content.set_margin_top(12);
    content.set_margin_bottom(12);
    content.set_margin_start(12);
    content.set_margin_end(12);
    content.append(&bar);
    content.append(
        &gtk4::ScrolledWindow::builder()
            .hscrollbar_policy(gtk4::PolicyType::Never)
            .child(&list)
            .vexpand(true)
            .build(),
    );

    let dialog = adw::Dialog::builder()
        .title(i18n("Hosts"))
        .content_width(520)
        .content_height(560)
        .build();
    let cancel = gtk4::Button::with_label(&i18n("Cancel"));
    let select = gtk4::Button::with_label(&i18n("Select"));
    select.add_css_class("suggested-action");
    // Cancel is the way out, so the header carries no close button of its
    // own: a ✕ beside Select would be a second, unlabelled Cancel.
    let header = adw::HeaderBar::builder()
        .show_start_title_buttons(false)
        .show_end_title_buttons(false)
        .build();
    header.pack_start(&cancel);
    header.pack_end(&select);
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&header);
    toolbar.set_content(Some(&content));
    dialog.set_child(Some(&toolbar));

    cancel.connect_clicked({
        let dialog = dialog.clone();
        move |_| {
            dialog.close();
        }
    });
    select.connect_clicked({
        let dialog = dialog.clone();
        let form = Rc::clone(form);
        move |_| {
            let picked = checks
                .iter()
                .filter(|(_, check)| check.is_active())
                .map(|(id, _)| *id)
                .collect();
            *form.chosen.borrow_mut() = picked;
            form.refresh();
            dialog.close();
        }
    });

    dialog.present(Some(parent));
}

fn outcome_text(outcome: ScriptOutcome) -> String {
    match outcome {
        ScriptOutcome::Succeeded => i18n("Succeeded"),
        ScriptOutcome::ScriptFailed { code: Some(code) } => {
            i18n_f("Failed with exit code {}", &[&code.to_string()])
        }
        ScriptOutcome::ScriptFailed { code: None } => i18n("Stopped by a signal"),
        ScriptOutcome::StepFailed => i18n("Stopped on a script error"),
        ScriptOutcome::ConnectionFailed => i18n("Connection failed"),
        ScriptOutcome::TimedOut => i18n("Timed out"),
        ScriptOutcome::Cancelled => i18n("Cancelled"),
        ScriptOutcome::NotStarted => i18n("Could not start"),
    }
}

/// Writes the read-only example under `<config>/script-examples/` once and
/// returns its path.
///
/// An existing file is never overwritten: the user may have edited it, and a
/// dialog opening is no reason to lose that. A failure is logged and leaves
/// the field empty, exactly as it was before the example existed.
fn seed_example_script(config: &ConfigManager) -> Option<PathBuf> {
    let dir = config.config_dir().join("script-examples");
    let path = dir.join("multi-host-inventory.sh");
    if path.exists() {
        return Some(path);
    }
    if let Err(error) = std::fs::create_dir_all(&dir) {
        tracing::warn!(%error, dir = %dir.display(), "could not create the script example folder");
        return None;
    }
    if let Err(error) = std::fs::write(&path, EXAMPLE_SCRIPT) {
        tracing::warn!(%error, path = %path.display(), "could not write the example script");
        return None;
    }
    Some(path)
}

/// One file the Script dropdown offers.
struct ScriptChoice {
    label: String,
    path: PathBuf,
}

/// The scripts this window can run, by file name.
///
/// The read-only example and any shell or PowerShell file kept beside it, then
/// every `.rsc` in the script library. The library examples are seeded first,
/// so a first open lists them even if Tools → Scripts has never run.
fn script_choices(config: &ConfigManager) -> Vec<ScriptChoice> {
    crate::dialogs::script::ensure_bundled_examples_for(config.clone());
    let mut choices = Vec::new();
    for dir in [
        config.config_dir().join("script-examples"),
        ScriptManager::new(config.clone()).scripts_dir(),
    ] {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_file() && runnable_script(&path) {
                let label = path.file_name().map_or_else(
                    || i18n("Script"),
                    |name| name.to_string_lossy().into_owned(),
                );
                choices.push(ScriptChoice { label, path });
            }
        }
    }
    choices.sort_by_key(|choice| choice.label.to_lowercase());
    choices.dedup_by(|a, b| a.path == b.path);
    choices
}

/// The label the **Available Scripts** row shows for a path.
fn chosen_script_label(choices: &[ScriptChoice], path: &str) -> String {
    choices
        .iter()
        .find(|choice| choice.path.to_string_lossy().as_ref() == path)
        .map_or_else(|| i18n("Choose File"), |choice| choice.label.clone())
}

/// Lets the user pick one of the scripts the window can run.
///
/// A list, not a `ComboRow`: sixty device scripts need search, and the
/// selected row has to survive filtering. The path row stays editable, so a
/// file outside these folders is still one browse away.
fn open_script_picker(
    parent: &adw::Dialog,
    choices: &Rc<Vec<ScriptChoice>>,
    path_row: &adw::EntryRow,
) {
    let list = gtk4::ListBox::builder()
        .selection_mode(gtk4::SelectionMode::Single)
        .css_classes(["boxed-list"])
        .build();
    let rows: Vec<(PathBuf, adw::ActionRow)> = choices
        .iter()
        .map(|choice| {
            let row = adw::ActionRow::builder()
                .title(&choice.label)
                .subtitle(choice.path.to_string_lossy().as_ref())
                .subtitle_lines(1)
                .activatable(true)
                .build();
            list.append(&row);
            (choice.path.clone(), row)
        })
        .collect();

    let current = path_row.text();
    if let Some((_, row)) = rows
        .iter()
        .find(|(path, _)| path.to_string_lossy().as_ref() == current.as_str())
    {
        list.select_row(Some(row));
        row.grab_focus();
    }

    let search = gtk4::SearchEntry::new();
    crate::dialogs::widgets::close_dialog_on_escape(&search);
    search.set_placeholder_text(Some(&i18n("Search")));
    search.update_property(&[gtk4::accessible::Property::Label(&i18n("Search"))]);
    {
        let query = Rc::new(RefCell::new(String::new()));
        let filter_query = Rc::clone(&query);
        list.set_filter_func(move |row| {
            row.downcast_ref::<adw::ActionRow>().is_some_and(|row| {
                let title = row.title().to_lowercase();
                let subtitle = row.subtitle().unwrap_or_default().to_lowercase();
                let query = filter_query.borrow();
                title.contains(query.as_str()) || subtitle.contains(query.as_str())
            })
        });
        let list = list.clone();
        search.connect_search_changed(move |entry| {
            *query.borrow_mut() = entry.text().to_lowercase();
            list.invalidate_filter();
        });
    }

    let content = gtk4::Box::new(gtk4::Orientation::Vertical, 12);
    content.set_margin_top(12);
    content.set_margin_bottom(12);
    content.set_margin_start(12);
    content.set_margin_end(12);
    content.append(&search);
    content.append(
        &gtk4::ScrolledWindow::builder()
            .hscrollbar_policy(gtk4::PolicyType::Never)
            .child(&list)
            .vexpand(true)
            .build(),
    );

    let dialog = adw::Dialog::builder()
        .title(i18n("Available Scripts"))
        .content_width(560)
        .content_height(600)
        .build();
    let cancel = gtk4::Button::with_label(&i18n("Cancel"));
    let select = gtk4::Button::with_label(&i18n("Select"));
    select.add_css_class("suggested-action");
    // Cancel is the way out, so the header carries no close button of its
    // own: a ✕ beside Select would be a second, unlabelled Cancel.
    let header = adw::HeaderBar::builder()
        .show_start_title_buttons(false)
        .show_end_title_buttons(false)
        .build();
    header.pack_start(&cancel);
    header.pack_end(&select);
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&header);
    toolbar.set_content(Some(&content));
    dialog.set_child(Some(&toolbar));

    cancel.connect_clicked({
        let dialog = dialog.clone();
        move |_| {
            dialog.close();
        }
    });
    let apply = Rc::new({
        let dialog = dialog.clone();
        let rows = rows.clone();
        let list = list.clone();
        let path_row = path_row.clone();
        move || {
            let Some(selected) = list.selected_row() else {
                return;
            };
            let Ok(selected) = selected.downcast::<adw::ActionRow>() else {
                return;
            };
            if let Some((path, _)) = rows.iter().find(|(_, row)| row == &selected) {
                path_row.set_text(&path.to_string_lossy());
            }
            dialog.close();
        }
    });
    select.connect_clicked({
        let apply = Rc::clone(&apply);
        move |_| apply()
    });
    list.connect_row_activated({
        let apply = Rc::clone(&apply);
        move |_, _| apply()
    });
    dialog.present(Some(parent));
}

/// Whether the run window can execute a file by extension.
fn runnable_script(path: &std::path::Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            ["sh", "bash", "ps1", "rsc"]
                .iter()
                .any(|known| extension.eq_ignore_ascii_case(known))
        })
}

/// What the setup page says about the chosen kind.
fn script_description(kind: ScriptKind) -> String {
    match kind {
        ScriptKind::Rsc => i18n(
            "A .rsc script runs like Tools → Scripts, in one session per SSH host. A question with the same text is asked once for every host, its own log files are not written (this run keeps each host's output), and WinRM hosts are left out.",
        ),
        ScriptKind::Bash | ScriptKind::PowerShell => i18n(
            "A .ps1 file runs in PowerShell on WinRM hosts; any other file runs with bash on SSH hosts, as the login user. Nothing is saved on the hosts. An SSH host you have never connected to is refused until its key is known.",
        ),
    }
}

/// Opens the dialog for the connections and groups selected in the sidebar.
pub(super) fn open_dialog(
    window: &adw::ApplicationWindow,
    state: &SharedAppState,
    sidebar: &SharedSidebar,
) {
    let mut selected = sidebar.get_selected_ids();
    if selected.is_empty()
        && let Some(item) = sidebar.get_selected_item()
        && let Ok(id) = Uuid::parse_str(&item.id())
    {
        selected.push(id);
    }

    let Ok(state_ref) = state.try_borrow() else {
        return;
    };
    let config_manager = state_ref.config_manager().clone();
    let connections = Rc::new(state_ref.list_connections_owned());
    let groups = Rc::new(state_ref.list_groups_owned());
    drop(state_ref);

    // The sidebar selection only seeds the form; the host picker edits it.
    // With nothing selected the window still opens and the picker starts, so
    // choosing hosts never needs Ctrl+click in the sidebar first.
    let form = Rc::new(TargetForm::new(connections, groups, selected));
    let picker_first = form.refresh().is_empty();

    let path_row = adw::EntryRow::builder().title(i18n("Script File")).build();
    // A fresh dialog has no file to remember; start from the read-only example
    // so the window is usable without hunting for a script. It stays editable,
    // and choosing another file replaces it.
    if let Some(example) = seed_example_script(&config_manager) {
        path_row.set_text(&example.to_string_lossy());
    }
    // One picker for everything this window can run: the example, any shell
    // or PowerShell file beside it, and the `.rsc` library. Filling the path
    // row from a pick keeps the field editable, so a file outside these
    // folders is still one browse away.
    let choices = Rc::new(script_choices(&config_manager));
    let script_row = adw::ActionRow::builder()
        .title(i18n("Available Scripts"))
        .subtitle(chosen_script_label(&choices, &path_row.text()))
        .activatable(true)
        .build();
    let script_arrow = gtk4::Image::from_icon_name("go-next-symbolic");
    script_arrow.set_accessible_role(gtk4::AccessibleRole::Presentation);
    script_row.add_suffix(&script_arrow);
    let browse_label = i18n("Choose File");
    let browse = gtk4::Button::builder()
        .icon_name("document-open-symbolic")
        .tooltip_text(&browse_label)
        .valign(gtk4::Align::Center)
        .css_classes(["flat"])
        .build();
    browse.update_property(&[gtk4::accessible::Property::Label(&browse_label)]);
    path_row.add_suffix(&browse);
    let parallel_row = adw::SpinRow::with_range(1.0, MAX_PARALLEL as f64, 1.0);
    parallel_row.set_title(&i18n("Hosts at Once"));
    parallel_row.set_value(DEFAULT_PARALLEL as f64);
    let timeout_row = adw::SpinRow::with_range(1.0, 1440.0, 1.0);
    timeout_row.set_title(&i18n("Time Limit per Host (minutes)"));
    timeout_row.set_value((DEFAULT_HOST_TIMEOUT.as_secs() / 60) as f64);

    let group = adw::PreferencesGroup::builder()
        .description(script_description(ScriptKind::Bash))
        .build();
    group.add(&form.hosts_row);
    group.add(&script_row);
    group.add(&path_row);
    group.add(&parallel_row);
    group.add(&timeout_row);
    let error_label = gtk4::Label::builder()
        .wrap(true)
        .xalign(0.0)
        .css_classes(["error"])
        .visible(false)
        .build();
    let setup = gtk4::Box::new(gtk4::Orientation::Vertical, 12);
    setup.set_margin_top(12);
    setup.set_margin_bottom(12);
    setup.set_margin_start(12);
    setup.set_margin_end(12);
    setup.append(&group);
    setup.append(&form.passwords_group);
    setup.append(&error_label);

    let list = gtk4::ListBox::builder()
        .selection_mode(gtk4::SelectionMode::Single)
        .css_classes(["navigation-sidebar"])
        .build();
    let output_view = gtk4::TextView::builder()
        .editable(false)
        .cursor_visible(false)
        .monospace(true)
        .wrap_mode(gtk4::WrapMode::WordChar)
        .left_margin(8)
        .right_margin(8)
        .top_margin(8)
        .bottom_margin(8)
        .build();
    output_view.update_property(&[gtk4::accessible::Property::Label(&i18n("Script Output"))]);
    let output_scroller = gtk4::ScrolledWindow::builder()
        .child(&output_view)
        .vexpand(true)
        .build();
    // Every finished host's output lands in this folder; the path stays on
    // screen so a run does not end in files nobody can find.
    let folder_icon = gtk4::Image::from_icon_name("folder-symbolic");
    folder_icon.set_accessible_role(gtk4::AccessibleRole::Presentation);
    let folder_label = gtk4::Label::builder()
        .selectable(true)
        .ellipsize(gtk4::pango::EllipsizeMode::Middle)
        .xalign(0.0)
        .hexpand(true)
        .css_classes(["dim-label", "caption"])
        .build();
    let folder_bar = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
    folder_bar.set_margin_top(6);
    folder_bar.set_margin_bottom(6);
    folder_bar.set_margin_start(12);
    folder_bar.set_margin_end(12);
    folder_bar.append(&folder_icon);
    folder_bar.append(&folder_label);
    folder_bar.set_visible(false);
    let output_page = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    output_page.append(&output_scroller);
    output_page.append(&gtk4::Separator::new(gtk4::Orientation::Horizontal));
    output_page.append(&folder_bar);

    // A split view, not a paned one: below 500sp the host list folds into an
    // overlay behind the header toggle instead of squeezing the output.
    let results = adw::OverlaySplitView::builder()
        .min_sidebar_width(220.0)
        .max_sidebar_width(300.0)
        .sidebar_width_fraction(0.32)
        .sidebar(
            &gtk4::ScrolledWindow::builder()
                .hscrollbar_policy(gtk4::PolicyType::Never)
                .child(&list)
                .build(),
        )
        .content(&output_page)
        .build();

    let stack = gtk4::Stack::new();
    let setup_scroller = gtk4::ScrolledWindow::builder()
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .child(&setup)
        .build();
    stack.add_named(&setup_scroller, Some("setup"));
    stack.add_named(&results, Some("results"));

    let title = adw::WindowTitle::new(&i18n("Run Local Script"), "");
    let run_button = gtk4::Button::builder()
        .label(i18n("Run"))
        .css_classes(["suggested-action"])
        .build();
    let stop_button = gtk4::Button::builder()
        .label(i18n("Stop"))
        .css_classes(["destructive-action"])
        .visible(false)
        .build();
    let rerun_button = gtk4::Button::builder()
        .label(i18n("Re-run Failed"))
        .css_classes(["suggested-action"])
        .visible(false)
        .build();
    let sidebar_toggle = gtk4::ToggleButton::builder()
        .icon_name("sidebar-show-symbolic")
        .tooltip_text(i18n("Hosts"))
        .visible(false)
        .build();
    sidebar_toggle.add_css_class("flat");
    sidebar_toggle.update_property(&[gtk4::accessible::Property::Label(&i18n("Hosts"))]);
    results
        .bind_property("show-sidebar", &sidebar_toggle, "active")
        .bidirectional()
        .sync_create()
        .build();

    let header = adw::HeaderBar::new();
    header.set_title_widget(Some(&title));
    header.pack_start(&sidebar_toggle);
    header.pack_start(&run_button);
    header.pack_start(&stop_button);
    header.pack_start(&rerun_button);
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&header);
    toolbar.set_content(Some(&stack));
    let dialog = adw::Dialog::builder()
        .title(i18n("Run Local Script"))
        .content_width(820)
        .content_height(540)
        // A dialog with a breakpoint needs its own minimum size (AdwDialog
        // warns otherwise); a child's request does not count.
        .width_request(360)
        .height_request(294)
        .child(&toolbar)
        .build();
    // Below 500sp the host list folds behind the header toggle.
    let breakpoint = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
        adw::BreakpointConditionLengthType::MaxWidth,
        500.0,
        adw::LengthUnit::Sp,
    ));
    breakpoint.add_setter(&results, "collapsed", Some(&true.to_value()));
    dialog.add_breakpoint(breakpoint);

    let view = Rc::new(RunView {
        dialog: dialog.clone(),
        stack,
        title,
        run_button: run_button.clone(),
        stop_button: stop_button.clone(),
        rerun_button: rerun_button.clone(),
        list: list.clone(),
        output_view,
        rows: RefCell::default(),
        output: RefCell::default(),
        selected: Cell::new(0),
        cancel: Arc::new(AtomicBool::new(false)),
        typed_passwords: RefCell::default(),
        succeeded: Cell::new(0),
        failed: Cell::new(0),
        finished: Cell::new(0),
        pywinrm_prompted: Cell::new(false),
        close_when_done: Cell::new(false),
        folder_bar,
        folder_icon,
        folder_label,
        output_dir: RefCell::default(),
        run: RefCell::default(),
        outcomes: RefCell::default(),
    });

    // The toggle belongs to the results page only, and only while the split is
    // collapsed: on the setup page there is no host list to show.
    {
        let toggle = sidebar_toggle.clone();
        let split = results.clone();
        let stack = view.stack.clone();
        let refresh = move || {
            let results_page = stack
                .visible_child_name()
                .is_some_and(|name| name == "results");
            toggle.set_visible(results_page && split.is_collapsed());
        };
        view.stack.connect_visible_child_name_notify({
            let refresh = refresh.clone();
            move |_| refresh()
        });
        results.connect_collapsed_notify(move |_| refresh());
    }

    // The host row opens the checklist; the switch redraws the password fields.
    form.hosts_row.connect_activated({
        let form = Rc::clone(&form);
        let dialog = dialog.clone();
        move |_| open_picker(&form, &dialog)
    });
    form.same_password_row.connect_active_notify({
        let form = Rc::clone(&form);
        move |_| {
            let plans = form.plans();
            form.show(&plans);
        }
    });

    // While a run is going `can_close` is false, so Escape and the close
    // button land here instead of doing nothing.
    dialog.connect_close_attempt({
        let view = Rc::downgrade(&view);
        move |_| {
            if let Some(view) = view.upgrade() {
                confirm_stop(&view);
            }
        }
    });
    stop_button.connect_clicked({
        let view = Rc::clone(&view);
        move |button| {
            view.cancel.store(true, Ordering::Relaxed);
            button.set_sensitive(false);
        }
    });
    list.connect_row_selected({
        let view = Rc::clone(&view);
        move |_, row| {
            let Some(row) = row else { return };
            let index = usize::try_from(row.index()).unwrap_or(0);
            view.selected.set(index);
            let text = view.output.borrow().get(index).cloned().unwrap_or_default();
            view.output_view.buffer().set_text(&text);
            if let Some(host_row) = view.rows.borrow().get(index) {
                view.output_view
                    .update_property(&[gtk4::accessible::Property::Label(&i18n_f(
                        "Output of {}",
                        &[&host_row.row.title()],
                    ))]);
            }
        }
    });
    browse.connect_clicked({
        let path_row = path_row.clone();
        let dialog = dialog.clone();
        move |_| {
            let chooser = gtk4::FileDialog::builder()
                .title(i18n("Choose Script"))
                .modal(true)
                .build();
            let parent = dialog.root().and_downcast::<gtk4::Window>();
            let path_row = path_row.clone();
            chooser.open(
                parent.as_ref(),
                gtk4::gio::Cancellable::NONE,
                move |result| {
                    if let Ok(file) = result
                        && let Some(path) = file.path()
                    {
                        path_row.set_text(&path.to_string_lossy());
                    }
                },
            );
        }
    });
    script_row.connect_activated({
        let dialog = dialog.clone();
        let choices = Rc::clone(&choices);
        let path_row = path_row.clone();
        move |_| open_script_picker(&dialog, &choices, &path_row)
    });
    {
        let error_label = error_label.clone();
        let form = Rc::clone(&form);
        let group = group.clone();
        let script_row = script_row.clone();
        let choices = Rc::clone(&choices);
        path_row.connect_changed(move |row| {
            show_setup_error(&error_label, row, None);
            script_row.set_subtitle(&chosen_script_label(&choices, row.text().as_str()));
            let kind = ScriptKind::of_path(&PathBuf::from(row.text().trim()));
            if form.kind.get() != kind {
                form.kind.set(kind);
                group.set_description(Some(&script_description(kind)));
                form.refresh();
            }
        });
    }
    run_button.connect_clicked({
        let view = Rc::clone(&view);
        let form = Rc::clone(&form);
        let state = state.clone();
        move |_| {
            let path = PathBuf::from(path_row.text().trim());
            let script = match remote_script::load_script(&path) {
                Ok(script) => script,
                Err(error) => {
                    show_setup_error(&error_label, &path_row, Some(&script_error_text(&error)));
                    return;
                }
            };
            let kind = ScriptKind::of_path(&path);
            if kind == ScriptKind::Rsc {
                let Ok(source) = std::str::from_utf8(&script) else {
                    show_setup_error(
                        &error_label,
                        &path_row,
                        Some(&i18n("This session script is not valid text")),
                    );
                    return;
                };
                match ScriptEngine::parse(source) {
                    Ok(engine) if engine.uses_session_control() => {
                        show_setup_error(
                            &error_label,
                            &path_row,
                            Some(&i18n(
                                "This script starts or manages sessions; it cannot run on several hosts",
                            )),
                        );
                        return;
                    }
                    Ok(_) => {}
                    Err(error) => {
                        show_setup_error(
                            &error_label,
                            &path_row,
                            Some(&i18n_f(
                                "This session script does not parse: {}",
                                &[&error.to_string()],
                            )),
                        );
                        return;
                    }
                }
            }
            form.kind.set(kind);
            let plans = form.refresh();
            let (host_ids, host_names) = match kind {
                ScriptKind::Bash | ScriptKind::Rsc => (&plans.bash.ids, &plans.bash.names),
                ScriptKind::PowerShell => (&plans.powershell.ids, &plans.powershell.names),
            };
            if host_ids.is_empty() {
                show_setup_error(
                    &error_label,
                    &path_row,
                    Some(&i18n(
                        "None of the selected hosts can run this type of script",
                    )),
                );
                return;
            }
            show_setup_error(&error_label, &path_row, None);
            // Each field's text goes straight into a `SecretString`, with no named
            // copy left to drop unzeroed. The GTK entry buffer itself cannot be
            // zeroed from Rust (secrets-guide.md); the fields are emptied once the
            // run is confirmed.
            let shared = form
                .same_password_row
                .is_active()
                .then(|| SecretString::from(form.shared_password_row.text().to_string()));
            let fields = form.password_rows.borrow();
            // Only the hosts in this run are read: a field kept for a host the
            // user deselected must not send its password anywhere.
            *view.typed_passwords.borrow_mut() = typed_passwords(
                plans.asking.iter().filter_map(|(id, _)| {
                    fields
                        .get(id)
                        .map(|row| (*id, SecretString::from(row.text().to_string())))
                }),
                shared,
            );
            let entries = fields
                .values()
                .cloned()
                .chain(std::iter::once(form.shared_password_row.clone()))
                .collect();
            drop(fields);
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "both spin rows are bounded to small positive ranges"
            )]
            let (parallel, timeout_minutes) =
                (parallel_row.value() as usize, timeout_row.value() as u64);
            let options = RunOptions {
                parallel,
                timeout: Duration::from_secs(timeout_minutes * 60),
                cancel: Arc::clone(&view.cancel),
                // The window refuses an unknown host key; only
                // `run-script --accept-new-host-keys` relaxes it.
                accept_new_host_keys: false,
                // Set by the confirmation dialog when the user accepts.
                production_confirmed: false,
            };
            confirm_and_start(
                &view,
                &state,
                host_ids.clone(),
                host_names.clone(),
                path.file_name()
                    .map_or_else(String::new, |n| n.to_string_lossy().into_owned()),
                script,
                options,
                entries,
            );
        }
    });

    rerun_button.connect_clicked({
        let view = Rc::clone(&view);
        let state = state.clone();
        move |_| {
            let (ids, names, script, options, file_name) = {
                let run = view.run.borrow();
                let Some(spec) = run.as_ref() else {
                    return;
                };
                let (ids, names) = failed_subset(spec, &view.outcomes.borrow());
                if ids.is_empty() {
                    return;
                }
                (
                    ids,
                    names,
                    spec.script.clone(),
                    spec.options.clone(),
                    spec.file_name.clone(),
                )
            };
            confirm_and_start(
                &view,
                &state,
                ids,
                names,
                file_name,
                script,
                options,
                Vec::new(),
            );
        }
    });

    dialog.present(Some(window));
    if picker_first {
        open_picker(&form, &dialog);
    }
}

/// Whether the connection's effective environment is Production. A state
/// that cannot be read counts as production: the host is then asked about, and
/// the core refuses it unless the run was confirmed for production.
fn is_production(state: &SharedAppState, connection: &Connection) -> bool {
    state.try_borrow().map_or(true, |s| {
        rustconn_core::models::effective_environment(connection, &s.list_groups_owned())
            .is_production()
    })
}

/// The names of the production hosts among `ids`.
fn production_host_names(state: &SharedAppState, ids: &[Uuid]) -> Vec<String> {
    let Ok(state_ref) = state.try_borrow() else {
        return Vec::new();
    };
    let groups = state_ref.list_groups_owned();
    ids.iter()
        .filter_map(|id| state_ref.get_connection(*id))
        .filter(|c| rustconn_core::models::effective_environment(c, &groups).is_production())
        .map(|c| c.name.clone())
        .collect()
}

/// Running code on many machines at once deserves one explicit question.
///
/// The typed passwords are already in `view.typed_passwords`. Once the run is
/// confirmed `password_rows` are emptied, so the setup page, which stays alive
/// behind the results, no longer holds them; a cancelled question keeps them for
/// the next try.
#[expect(
    clippy::too_many_arguments,
    reason = "one call site; each argument is a distinct piece of the run"
)]
fn confirm_and_start(
    view: &Rc<RunView>,
    state: &SharedAppState,
    host_ids: Vec<Uuid>,
    host_names: Vec<String>,
    file_name: String,
    script: Vec<u8>,
    options: RunOptions,
    password_rows: Vec<adw::PasswordEntryRow>,
) {
    let count = u32::try_from(host_names.len()).unwrap_or(u32::MAX);
    let production = production_host_names(state, &host_ids);
    let mut body = ni18n_f(
        "It will run on {} host as its login user, and its changes cannot be undone.",
        "It will run on {} hosts as their login users, and its changes cannot be undone.",
        count,
        &[&count.to_string()],
    );
    if !production.is_empty() {
        body.push_str("\n\n");
        body.push_str(&i18n_f(
            "Production hosts: {}",
            &[production.join(", ").as_str()],
        ));
    }
    let heading = if production.is_empty() {
        i18n_f("Run ‘{}’?", &[file_name.as_str()])
    } else {
        i18n_f("Run ‘{}’ on production?", &[file_name.as_str()])
    };
    let confirm = adw::AlertDialog::new(Some(&heading), Some(&body));
    // The names go in a scrolled list, not the body: sixty of them joined
    // with commas made the alert taller than the screen. Widened through the
    // child, as gnome-hig.md describes for an AlertDialog that is read.
    let names = gtk4::Label::builder()
        .label(host_names.join("\n"))
        .xalign(0.0)
        .yalign(0.0)
        .selectable(true)
        .wrap(true)
        .wrap_mode(gtk4::pango::WrapMode::WordChar)
        .margin_top(6)
        .margin_bottom(6)
        .margin_start(12)
        .margin_end(12)
        .build();
    names.update_property(&[gtk4::accessible::Property::Label(&i18n("Hosts"))]);
    confirm.set_extra_child(Some(
        &gtk4::ScrolledWindow::builder()
            .hscrollbar_policy(gtk4::PolicyType::Never)
            .min_content_width(320)
            .max_content_width(520)
            .propagate_natural_height(true)
            .max_content_height(240)
            .child(&names)
            .css_classes(["card"])
            .build(),
    ));
    confirm.add_response("cancel", &i18n("Cancel"));
    confirm.add_response("run", &i18n("Run"));
    confirm.set_response_appearance("run", adw::ResponseAppearance::Destructive);
    confirm.set_default_response(Some("cancel"));
    confirm.set_close_response("cancel");

    let parent = view.dialog.clone();
    let view = Rc::clone(view);
    let state = state.clone();
    let start = Cell::new(Some((host_ids, host_names, script, options)));
    confirm.connect_response(None, move |_, response| {
        if response == "run"
            && let Some((ids, names, script, mut options)) = start.take()
        {
            // This dialog is the question the core's guard waits for.
            options.production_confirmed = true;
            for row in &password_rows {
                row.set_text("");
            }
            begin_run(&view, &state, ids, &names, &file_name, script, options);
        }
    });
    confirm.present(Some(&parent));
}

/// Shows the results page and picks each host's jump host.
fn begin_run(
    view: &Rc<RunView>,
    state: &SharedAppState,
    host_ids: Vec<Uuid>,
    host_names: &[String],
    file_name: &str,
    script: Vec<u8>,
    options: RunOptions,
) {
    // A re-run replaces the previous attempt's rows; on a first run the list
    // is empty and the reset is a no-op.
    reset_results(view);
    start_output_folder(view, state, file_name);
    // The stored options of a re-run carry the same cancel flag; a fresh run
    // must not inherit a stop that never happened.
    view.cancel.store(false, Ordering::Relaxed);
    *view.run.borrow_mut() = Some(RunSpec {
        script: script.clone(),
        options: options.clone(),
        ids: host_ids.clone(),
        names: host_names.to_vec(),
        file_name: file_name.to_string(),
    });
    *view.outcomes.borrow_mut() = vec![None; host_ids.len()];
    for name in host_names {
        let host_row = HostRow::new(name);
        view.list.append(&host_row.row);
        view.rows.borrow_mut().push(host_row);
        view.output.borrow_mut().push(String::new());
    }
    view.list.select_row(view.list.row_at_index(0).as_ref());
    view.stack.set_visible_child_name("results");
    view.run_button.set_visible(false);
    view.rerun_button.set_visible(false);
    view.stop_button.set_visible(true);
    // Run had focus and is gone; Stop is what the keyboard needs next.
    view.stop_button.grab_focus();
    view.dialog.set_can_close(false);

    let kind = ScriptKind::of_path(std::path::Path::new(file_name));
    let outstanding = Rc::new(Cell::new(host_ids.len()));
    let next = Rc::new(Cell::new(Some((host_ids.clone(), script, options))));
    let on_probed: Rc<dyn Fn()> = Rc::new({
        let view = Rc::clone(view);
        let state = state.clone();
        move || {
            outstanding.set(outstanding.get() - 1);
            if outstanding.get() == 0
                && let Some((ids, script, options)) = next.take()
            {
                prepare_hosts(&view, &state, ids, script, options, kind);
            }
        }
    });
    for id in host_ids {
        let done = Rc::clone(&on_probed);
        if !start_gateway_probe_quiet(state, id, move || done()) {
            on_probed();
        }
    }
}

/// Works out each host's route, off the main thread where it can block.
fn prepare_hosts(
    view: &Rc<RunView>,
    state: &SharedAppState,
    ids: Vec<Uuid>,
    script: Vec<u8>,
    options: RunOptions,
    kind: ScriptKind,
) {
    // `None` for a missing connection and for a host or user name that starts
    // with a dash: no `ssh -G` runs for it, and `build_hosts` does not start it.
    let lookups: Vec<Option<(String, u16, Option<String>)>> = {
        let state_ref = state.borrow();
        ids.iter()
            .map(|id| {
                let globals = resolve_globals_with_ask(state, *id);
                let conn = state_ref.get_connection(*id)?;
                resolve_connection_target(&conn.host, conn.username.as_deref(), &globals)
                    .map(|(host, user)| (host, conn.port, user))
            })
            .collect()
    };

    let view = Rc::clone(view);
    let state = state.clone();
    spawn_blocking_with_callback(
        move || {
            lookups
                .into_iter()
                .map(|lookup| {
                    lookup.is_none_or(|(host, port, user)| {
                        rustconn_core::ssh_tunnel::ssh_config_declares_proxy(
                            &host,
                            port,
                            user.as_deref(),
                        )
                    })
                })
                .collect::<Vec<bool>>()
        },
        move |declares| {
            // Every host's own password and its jump hosts', read from the vault
            // here on a worker, so `build_hosts` only reads the cache.
            let wanted: Vec<Uuid> = state
                .try_borrow()
                .map(|s| {
                    ids.iter()
                        .flat_map(|id| std::iter::once(*id).chain(s.jump_password_ids(*id)))
                        .collect()
                })
                .unwrap_or_default();
            let warm_state = state.clone();
            crate::state::warm_connection_passwords(&warm_state, &wanted, move || {
                build_hosts(view, state, ids, declares, script, options, kind);
            });
        },
    );
}

/// Builds the launch of each host, one per main-loop turn.
///
/// The vault reads (each host's password and its bastions') are done before this
/// by `warm_connection_passwords` on a worker; this only reads the cache. One
/// host per turn keeps the window painting while the launches are built.
fn build_hosts(
    view: Rc<RunView>,
    state: SharedAppState,
    ids: Vec<Uuid>,
    declares: Vec<bool>,
    script: Vec<u8>,
    options: RunOptions,
    kind: ScriptKind,
) {
    let mut queue = ids.into_iter().zip(declares).enumerate();
    let mut hosts = Vec::new();
    let mut row_of_host = Vec::new();
    let mut launch = Some((script, options));
    glib::idle_add_local(move || {
        if view.cancel.load(Ordering::Relaxed) {
            for row in view.rows.borrow().iter() {
                row.set_status(
                    &i18n("Cancelled"),
                    Some(outcome_icon(ScriptOutcome::Cancelled)),
                );
            }
            finish(&view);
            return glib::ControlFlow::Break;
        }
        let Some((row, (id, declares_proxy))) = queue.next() else {
            if let Some((script, options)) = launch.take() {
                start_workers(
                    &view,
                    std::mem::take(&mut hosts),
                    std::mem::take(&mut row_of_host),
                    script,
                    options,
                    kind,
                );
            }
            return glib::ControlFlow::Break;
        };
        let connection = state
            .try_borrow()
            .ok()
            .and_then(|s| s.get_connection(id).cloned());
        let Some(connection) = connection else {
            record_outcome(&view, row, ScriptOutcome::NotStarted);
            return glib::ControlFlow::Continue;
        };
        let password = state
            .try_borrow()
            .ok()
            .and_then(|s| s.cached_connection_password(id))
            .or_else(|| view.typed_passwords.borrow().get(&id).cloned());
        let transport = if connection.protocol == rustconn_core::models::ProtocolType::WinRm {
            winrm_transport(&state, &connection, password)
        } else {
            let groups = state.borrow().list_groups_owned();
            let Some(launch_info) = build_key_setup_launch(
                &connection,
                &state,
                &groups,
                password,
                Some(declares_proxy),
                // Nobody watches a run: a bastion in a generated ProxyCommand
                // must already be known, never accepted on first sight.
                rustconn_core::ssh_tunnel::HopHostKeys::KnownOnly,
            ) else {
                // `None` only when the host or user name resolves to something
                // ssh would read as an option. Said in the host's output, as a
                // reason the run reports for any host it does not start.
                append_output(&view, row, &dash_refusal_message());
                write_host_output(&view, row);
                record_outcome(&view, row, ScriptOutcome::NotStarted);
                return glib::ControlFlow::Continue;
            };
            Some(ScriptTransport::Ssh {
                target: launch_info.target,
                credentials: launch_info.credentials,
            })
        };
        let Some(transport) = transport else {
            record_outcome(&view, row, ScriptOutcome::NotStarted);
            return glib::ControlFlow::Continue;
        };
        let production = is_production(&state, &connection);
        hosts.push(RemoteHost {
            name: connection.name,
            transport,
            production,
        });
        row_of_host.push(row);
        glib::ControlFlow::Continue
    });
}

/// How a WinRM host is reached: its address after variables, and any tunnel.
fn winrm_transport(
    state: &SharedAppState,
    connection: &rustconn_core::Connection,
    password: Option<SecretString>,
) -> Option<ScriptTransport> {
    let globals = resolve_globals_with_ask(state, connection.id);
    let mut resolved = connection.clone();
    resolved.host = substitute_variables(&connection.host, &globals);
    resolved.username = connection
        .username
        .as_ref()
        .map(|user| substitute_variables(user, &globals));
    // Nobody watches a run: the hops past the first refuse an unknown key too.
    let tunnel = ssh_tunnel_params_via_jump(
        state,
        connection,
        resolved.host.clone(),
        resolved.port,
        rustconn_core::ssh_tunnel::HopHostKeys::KnownOnly,
    );
    WinRmTarget::for_connection(&resolved, password, tunnel).map(ScriptTransport::WinRm)
}

/// Runs the hosts on a worker thread and copies progress to the window.
fn start_workers(
    view: &Rc<RunView>,
    hosts: Vec<RemoteHost>,
    row_of_host: Vec<usize>,
    script: Vec<u8>,
    options: RunOptions,
    kind: ScriptKind,
) {
    view.typed_passwords.borrow_mut().clear();
    if hosts.is_empty() {
        finish(view);
        return;
    }
    if kind == ScriptKind::Rsc {
        start_session_workers(view, hosts, row_of_host, script, options);
        return;
    }
    let total = hosts.len();
    let (sender, receiver) = mpsc::channel();
    let sink: ScriptEventSink = Arc::new(move |event| {
        let _ = sender.send(event);
    });
    std::thread::spawn(move || {
        remote_script::run_script(&Arc::new(script), &hosts, &options, &sink);
    });

    let view = Rc::clone(view);
    let mut done = 0;
    glib::timeout_add_local(EVENT_POLL, move || {
        for _ in 0..EVENTS_PER_POLL {
            let Ok(event) = receiver.try_recv() else {
                break;
            };
            if matches!(event, ScriptEvent::Finished { .. }) {
                done += 1;
            }
            apply_event(&view, event, &row_of_host);
        }
        if done == total {
            finish(&view);
            return glib::ControlFlow::Break;
        }
        glib::ControlFlow::Continue
    });
}

/// Runs a `.rsc` session script on each host, off the main thread.
///
/// Its `ask` questions arrive on a second channel, so the dialog is shown by
/// the same poll that paints the results.
fn start_session_workers(
    view: &Rc<RunView>,
    hosts: Vec<RemoteHost>,
    row_of_host: Vec<usize>,
    script: Vec<u8>,
    options: RunOptions,
) {
    let Ok(source) = String::from_utf8(script) else {
        for row in row_of_host {
            record_outcome(view, row, ScriptOutcome::NotStarted);
        }
        finish(view);
        return;
    };
    let total = hosts.len();
    let (sender, receiver) = mpsc::channel();
    let sink: ScriptEventSink = Arc::new(move |event| {
        let _ = sender.send(event);
    });
    let (ask_sender, ask_receiver) = mpsc::channel::<AskRequest>();
    let ask: AskSink = Arc::new(move |request| {
        let _ = ask_sender.send(request);
    });
    let host_count = hosts.len();
    std::thread::spawn(move || {
        if let Err(error) =
            remote_script::run_session_script(&source, &hosts, &options, &ask, &sink)
        {
            // The setup page already parsed the file; this is the race where
            // the file changed between choosing it and confirming the run.
            tracing::warn!(%error, "the session script could not start");
            for host in 0..host_count {
                sink(ScriptEvent::NotStarted {
                    host,
                    reason: LaunchError::SpawnFailed {
                        program: "script".to_string(),
                        detail: error.to_string(),
                    },
                });
                sink(ScriptEvent::Finished {
                    host,
                    outcome: ScriptOutcome::NotStarted,
                });
            }
        }
    });

    let view = Rc::clone(view);
    let mut done = 0;
    glib::timeout_add_local(EVENT_POLL, move || {
        while let Ok(request) = ask_receiver.try_recv() {
            show_session_ask(&view, request);
        }
        for _ in 0..EVENTS_PER_POLL {
            let Ok(event) = receiver.try_recv() else {
                break;
            };
            if matches!(event, ScriptEvent::Finished { .. }) {
                done += 1;
            }
            apply_event(&view, event, &row_of_host);
        }
        if done == total {
            finish(&view);
            return glib::ControlFlow::Break;
        }
        glib::ControlFlow::Continue
    });
}

/// Asks one of a session script's questions, once for the whole run.
fn show_session_ask(view: &Rc<RunView>, request: AskRequest) {
    let AskRequest {
        prompt,
        host_name,
        echo,
        default,
        reply,
        ..
    } = request;
    // A visible answer is reused for every host that asks the same question;
    // a hidden one (an enable password) belongs to this host alone.
    let subtitle = if echo {
        i18n_f(
            "Asked by {} — the answer is used for every host that asks it.",
            &[&host_name],
        )
    } else {
        i18n_f(
            "Asked by {} — this answer is used for this host only.",
            &[&host_name],
        )
    };
    crate::script_runner::show_ask_dialog(
        Some(view.dialog.upcast_ref()),
        &prompt,
        Some(&subtitle),
        echo,
        default.as_deref(),
        move |answer| {
            // The host thread is gone (the run stopped): the answer, possibly
            // a hidden one, comes back in the error and is wiped here.
            if let Err(std::sync::mpsc::SendError(Some(mut unsent))) = reply.send(answer) {
                zeroize::Zeroize::zeroize(&mut unsent);
            }
        },
    );
}

fn apply_event(view: &Rc<RunView>, event: ScriptEvent, row_of_host: &[usize]) {
    match event {
        ScriptEvent::Started { host } => {
            if let Some(row) = view.rows.borrow().get(row_of_host[host]) {
                row.set_status(&i18n("Running"), Some(RUNNING_ICON));
            }
        }
        ScriptEvent::Output { host, line, .. } => append_output(view, row_of_host[host], &line),
        ScriptEvent::OutputTruncated { host } => {
            append_output(view, row_of_host[host], &i18n("[further output dropped]"));
        }
        ScriptEvent::NotStarted { host, reason } => {
            if matches!(reason, LaunchError::PyWinRmNotInstalled) {
                prompt_pywinrm_once(view);
            }
            append_output(view, row_of_host[host], &launch_error_text(&reason));
        }
        ScriptEvent::Finished { host, outcome } => {
            write_host_output(view, row_of_host[host]);
            record_outcome(view, row_of_host[host], outcome);
        }
    }
}

/// Offers the pywinrm install dialog once per run.
///
/// Every WinRM host of a PowerShell run fails on the same missing library,
/// so the per-host rows keep their text and the prompt appears only for the
/// first one. A dialog that cannot be shown (no window) leaves the rows as
/// they were.
fn prompt_pywinrm_once(view: &Rc<RunView>) {
    if view.pywinrm_prompted.replace(true) {
        return;
    }
    let parent: &gtk4::Widget = view.dialog.upcast_ref();
    if !crate::dialogs::present_missing_client(parent, "pywinrm") {
        tracing::debug!("the pywinrm prompt could not be shown; the row text stays");
    }
}

fn append_output(view: &Rc<RunView>, row: usize, line: &str) {
    if let Some(text) = view.output.borrow_mut().get_mut(row) {
        text.push_str(line);
        text.push('\n');
    }
    if view.selected.get() == row {
        let buffer = view.output_view.buffer();
        let mut end = buffer.end_iter();
        buffer.insert(&mut end, &format!("{line}\n"));
        view.output_view
            .scroll_to_mark(&buffer.get_insert(), 0.0, false, 0.0, 1.0);
    }
}

/// Drops a finished run's rows, output and counters, so a re-run starts with
/// its own list. A first run finds everything empty and loses nothing.
fn reset_results(view: &RunView) {
    while let Some(child) = view.list.first_child() {
        view.list.remove(&child);
    }
    view.rows.borrow_mut().clear();
    view.output.borrow_mut().clear();
    view.outcomes.borrow_mut().clear();
    view.output_view.buffer().set_text("");
    view.selected.set(0);
    view.succeeded.set(0);
    view.failed.set(0);
    view.finished.set(0);
    view.pywinrm_prompted.set(false);
    view.title.set_subtitle("");
    view.folder_bar.set_visible(false);
    view.folder_icon.set_icon_name(Some("folder-symbolic"));
    view.folder_label.set_text("");
    *view.output_dir.borrow_mut() = None;
}

/// A file-name piece safe on every platform: letters, digits, `-`, `_`. The
/// script file name and the host name are both untrusted here (a host is a
/// user-typed connection name and may hold `/` or `..`).
fn file_stem(name: &str) -> String {
    let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
    let cleaned: String = stem
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if cleaned.is_empty() {
        "script".to_string()
    } else {
        cleaned
    }
}

/// The next free run folder for `base`.
///
/// The timestamp is only second-resolution and two runs can start together;
/// the counter keeps their rows and files apart.
fn run_folder(runs: &Path, base: &str) -> PathBuf {
    let mut dir = runs.join(base);
    let mut n = 2;
    while dir.exists() {
        dir = runs.join(format!("{base}-{n}"));
        n += 1;
    }
    dir
}

/// Creates a directory that only the user can list.
///
/// The run folder holds remote output, which can contain credentials; 0600
/// files are not enough if another local user can read the host names and the
/// file names from a 0755 directory.
fn private_dir(path: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// A host's log name: the sanitised title plus a short connection id, so two
/// connections with the same name (allowed) cannot overwrite each other.
fn host_log_name(name: &str, id: Option<Uuid>) -> String {
    let stem = file_stem(name);
    match id {
        Some(id) => format!("{stem}-{}.log", &id.to_string()[..8]),
        None => format!("{stem}.log"),
    }
}

/// Creates this run's folder under the configuration directory and shows it
/// under the output. A failure is shown in the same bar rather than logged
/// only: a folder nobody can find is indistinguishable from no feature.
fn start_output_folder(view: &RunView, state: &SharedAppState, file_name: &str) {
    let config_dir = state.borrow().config_manager().config_dir().to_path_buf();
    let runs = config_dir.join("script-runs");
    let base = format!(
        "{}-{}",
        file_stem(file_name),
        chrono::Local::now().format("%Y%m%d-%H%M%S")
    );
    let dir = run_folder(&runs, &base);
    match private_dir(&runs).and_then(|()| private_dir(&dir)) {
        Ok(()) => {
            view.folder_icon.set_icon_name(Some("folder-symbolic"));
            view.folder_label.set_text(&dir.to_string_lossy());
            view.folder_label
                .set_tooltip_text(Some(&dir.to_string_lossy()));
            view.folder_bar.set_visible(true);
            *view.output_dir.borrow_mut() = Some(dir);
        }
        Err(error) => {
            tracing::error!(%error, dir = %dir.display(), "could not create the script output folder");
            view.folder_icon
                .set_icon_name(Some("dialog-warning-symbolic"));
            view.folder_label.set_text(&i18n_f(
                "The output folder could not be created, so host output is not saved: {}",
                &[&error.to_string()],
            ));
            view.folder_label
                .set_tooltip_text(Some(&dir.to_string_lossy()));
            view.folder_bar.set_visible(true);
        }
    }
}

/// Writes one finished host's collected output to `<folder>/<host>-<id>.log`,
/// 0600 because remote output can hold credentials. A host that produced
/// nothing still gets its file: an empty file says "ran, printed nothing", a
/// missing one says "unknown".
fn write_host_output(view: &RunView, row: usize) {
    let Some(dir) = view.output_dir.borrow().clone() else {
        return;
    };
    let Some(output) = view.output.borrow().get(row).cloned() else {
        return;
    };
    let Some(name) = view
        .rows
        .borrow()
        .get(row)
        .map(|host| host.row.title().to_string())
    else {
        return;
    };
    let id = view
        .run
        .borrow()
        .as_ref()
        .and_then(|spec| spec.ids.get(row))
        .copied();
    let path = dir.join(host_log_name(&name, id));
    if let Err(error) = rustconn_core::fs_atomic::atomic_write(&path, output.as_bytes(), 0o600) {
        tracing::error!(%error, path = %path.display(), "could not write a host's script output");
        view.folder_icon
            .set_icon_name(Some("dialog-warning-symbolic"));
        view.folder_label.set_text(&i18n_f(
            "The output of {} could not be saved: {}",
            &[&name, &error.to_string()],
        ));
        view.folder_label
            .set_tooltip_text(Some(&path.to_string_lossy()));
    }
}

/// The hosts of `spec` whose recorded outcome is not [`ScriptOutcome::Succeeded`],
/// in run order: the re-run targets. `NotStarted` counts — the host never ran —
/// and so does an unrecorded row: a host whose finish never arrived.
#[must_use]
fn failed_subset(spec: &RunSpec, outcomes: &[Option<ScriptOutcome>]) -> (Vec<Uuid>, Vec<String>) {
    spec.ids
        .iter()
        .zip(&spec.names)
        .enumerate()
        .filter(|(row, _)| outcomes.get(*row).copied().flatten() != Some(ScriptOutcome::Succeeded))
        .map(|(_, (id, name))| (*id, name.clone()))
        .unzip()
}

/// Whether the finished run deserves the re-run offer: something ran, and
/// something of it did not succeed.
#[must_use]
const fn offers_rerun(finished: usize, failed: usize) -> bool {
    finished > 0 && failed > 0
}

fn record_outcome(view: &Rc<RunView>, row: usize, outcome: ScriptOutcome) {
    if let Some(slot) = view.outcomes.borrow_mut().get_mut(row) {
        *slot = Some(outcome);
    }
    view.finished.set(view.finished.get() + 1);
    let succeeded = outcome == ScriptOutcome::Succeeded;
    if succeeded {
        view.succeeded.set(view.succeeded.get() + 1);
    } else {
        view.failed.set(view.failed.get() + 1);
    }
    if let Some(host_row) = view.rows.borrow().get(row) {
        host_row.set_status(&outcome_text(outcome), Some(outcome_icon(outcome)));
    }
    show_progress(view);
}

fn progress_text(view: &RunView) -> String {
    i18n_f(
        "Succeeded: {}, not succeeded: {}",
        &[
            &view.succeeded.get().to_string(),
            &view.failed.get().to_string(),
        ],
    )
}

fn show_progress(view: &RunView) {
    view.title.set_subtitle(&progress_text(view));
}

/// Asks whether to stop a run the user tried to close.
fn confirm_stop(view: &Rc<RunView>) {
    // Stop was already pressed: the answer is known, close once it has stopped.
    if view.cancel.load(Ordering::Relaxed) {
        stop_and_close(view);
        return;
    }
    let alert = adw::AlertDialog::new(
        Some(&i18n("Stop the Script?")),
        Some(&i18n(
            "It is stopped on every host still running it, and the window closes. Changes it has already made stay in place.",
        )),
    );
    alert.add_response("cancel", &i18n("Keep Running"));
    alert.add_response("stop", &i18n("Stop and Close"));
    alert.set_response_appearance("stop", adw::ResponseAppearance::Destructive);
    alert.set_default_response(Some("cancel"));
    alert.set_close_response("cancel");
    alert.connect_response(None, {
        let view = Rc::clone(view);
        move |_, response| {
            if response == "stop" {
                stop_and_close(&view);
            }
        }
    });
    alert.present(Some(&view.dialog));
}

/// Stops the run and closes the window, at once if the run has already ended.
fn stop_and_close(view: &RunView) {
    view.cancel.store(true, Ordering::Relaxed);
    view.stop_button.set_sensitive(false);
    // The run may have ended while the question was open.
    if view.dialog.can_close() {
        view.dialog.close();
    } else {
        view.close_when_done.set(true);
    }
}

fn finish(view: &RunView) {
    show_progress(view);
    view.stop_button.set_visible(false);
    view.rerun_button
        .set_visible(offers_rerun(view.finished.get(), view.failed.get()));
    view.dialog.set_can_close(true);
    if view.close_when_done.get() {
        view.dialog.close();
        return;
    }
    // Stop had focus and is gone; the results are what is left to read.
    view.list.grab_focus();
    // The header subtitle changes silently; say once that the run is over.
    view.list.announce(
        &i18n_f("Script finished. {}", &[&progress_text(view)]),
        gtk4::AccessibleAnnouncementPriority::Medium,
    );
}

#[cfg(test)]
mod tests {
    use secrecy::{ExposeSecret, SecretString};
    use uuid::Uuid;

    use super::{
        RunOptions, RunSpec, ScriptOutcome, failed_subset, offers_rerun, runnable_script,
        script_choices, typed_passwords,
    };

    fn secret(text: &str) -> SecretString {
        SecretString::from(text.to_string())
    }

    /// Three hosts, one succeeded, one failed with a status, one that never
    /// recorded an outcome — the last two are the re-run targets.
    #[test]
    fn the_failed_subset_is_every_not_succeeded_host() {
        let spec = RunSpec {
            script: Vec::new(),
            options: RunOptions::default(),
            ids: vec![Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4()],
            names: vec!["a".to_string(), "b".to_string(), "c".to_string()],
            file_name: "collect.sh".to_string(),
        };
        let outcomes = vec![
            Some(ScriptOutcome::Succeeded),
            Some(ScriptOutcome::ScriptFailed { code: Some(1) }),
            None,
        ];
        let (ids, names) = failed_subset(&spec, &outcomes);
        assert_eq!(ids, spec.ids[1..3]);
        assert_eq!(names, ["b".to_string(), "c".to_string()]);
    }

    #[test]
    fn a_clean_run_offers_no_rerun() {
        let spec = RunSpec {
            script: Vec::new(),
            options: RunOptions::default(),
            ids: vec![Uuid::new_v4()],
            names: vec!["a".to_string()],
            file_name: "collect.sh".to_string(),
        };
        let (ids, names) = failed_subset(
            &spec,
            &[
                Some(ScriptOutcome::Succeeded),
                Some(ScriptOutcome::Succeeded),
                Some(ScriptOutcome::Succeeded),
            ],
        );
        assert!(ids.is_empty());
        assert!(names.is_empty());
        assert!(!offers_rerun(3, 0));
        assert!(offers_rerun(3, 2));
        // Nothing may be offered while the run is still going.
        assert!(!offers_rerun(0, 1));
    }

    #[test]
    fn an_empty_field_gives_no_password() {
        let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
        let typed = typed_passwords([(a, secret("first")), (b, secret(""))].into_iter(), None);
        assert_eq!(typed.len(), 1);
        assert_eq!(typed[&a].expose_secret(), "first");
        assert!(!typed.contains_key(&b), "b must not reuse a's password");
    }

    #[test]
    fn one_password_goes_to_every_host() {
        let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
        let typed = typed_passwords(
            [(a, secret("ignored")), (b, secret(""))].into_iter(),
            Some(secret("shared")),
        );
        assert_eq!(typed[&a].expose_secret(), "shared");
        assert_eq!(typed[&b].expose_secret(), "shared");
        let none = typed_passwords([(a, secret("ignored"))].into_iter(), Some(secret("")));
        assert!(none.is_empty(), "an empty shared field sends nothing");
    }

    #[test]
    fn every_outcome_has_an_icon_and_failures_differ_from_success() {
        use rustconn_core::remote_script::ScriptOutcome;

        let success = super::outcome_icon(ScriptOutcome::Succeeded);
        for outcome in [
            ScriptOutcome::ScriptFailed { code: Some(1) },
            ScriptOutcome::ScriptFailed { code: None },
            ScriptOutcome::StepFailed,
            ScriptOutcome::ConnectionFailed,
            ScriptOutcome::TimedOut,
            ScriptOutcome::Cancelled,
            ScriptOutcome::NotStarted,
        ] {
            let icon = super::outcome_icon(outcome);
            assert!(icon.ends_with("-symbolic"), "{outcome:?}: {icon}");
            assert_ne!(icon, success, "{outcome:?}");
            assert_ne!(icon, super::RUNNING_ICON, "{outcome:?}");
        }
        assert_eq!(
            super::outcome_icon(ScriptOutcome::ConnectionFailed),
            "dialog-error-symbolic"
        );
        assert_eq!(
            super::outcome_icon(ScriptOutcome::TimedOut),
            "dialog-warning-symbolic"
        );
    }

    #[test]
    fn an_edited_example_script_is_not_overwritten() {
        use rustconn_core::config::ConfigManager;

        let dir = tempfile::tempdir().expect("temp dir");
        let config = ConfigManager::with_config_dir(dir.path().to_path_buf());
        let path = super::seed_example_script(&config).expect("the example is written");
        assert!(path.exists());

        std::fs::write(&path, "# my own\n").expect("edit the example");
        let again = super::seed_example_script(&config).expect("the example path");
        assert_eq!(again, path);
        assert_eq!(
            std::fs::read_to_string(&path).expect("read the example"),
            "# my own\n"
        );
    }

    #[test]
    fn a_host_name_cannot_escape_the_output_folder() {
        // A connection name is user input and ends up in a path.
        let stem = super::file_stem("../../etc/passwd");
        assert!(!stem.contains('/'), "{stem}");
        assert!(!stem.contains('\\'), "{stem}");
        assert!(!stem.contains(".."), "{stem}");
        assert_eq!(super::file_stem("collect.sh"), "collect");
        assert_eq!(super::file_stem(""), "script");
        assert_eq!(super::file_stem("Raypo 1 (switch)"), "Raypo_1__switch_");
    }

    #[test]
    fn a_host_log_name_keeps_same_named_connections_apart() {
        let first = Uuid::new_v4();
        let second = Uuid::new_v4();
        let first_name = super::host_log_name("Raypo 1", Some(first));
        let second_name = super::host_log_name("Raypo 1", Some(second));
        assert_ne!(first_name, second_name);
        assert!(first_name.starts_with("Raypo_1-"), "{first_name}");
        assert!(
            std::path::Path::new(&first_name)
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("log"))
        );
        assert_eq!(super::host_log_name("Raypo 1", None), "Raypo_1.log");
    }

    #[test]
    fn a_second_run_in_the_same_second_gets_another_folder() {
        let dir = tempfile::tempdir().expect("temp dir");
        std::fs::create_dir_all(dir.path().join("base")).unwrap();
        std::fs::create_dir_all(dir.path().join("base-2")).unwrap();
        assert_eq!(
            super::run_folder(dir.path(), "base"),
            dir.path().join("base-3")
        );
    }

    #[cfg(unix)]
    #[test]
    fn the_run_folder_is_private() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().expect("temp dir");
        let runs = dir.path().join("script-runs");
        super::private_dir(&runs).expect("runs dir");
        super::private_dir(&runs.join("run")).expect("run dir");
        for path in [&runs, &runs.join("run")] {
            let mode = std::fs::metadata(path)
                .expect("metadata")
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o700, "{}", path.display());
        }
    }

    #[test]
    fn only_runnable_extensions_enter_the_picker() {
        use std::path::Path;

        assert!(runnable_script(Path::new("a.sh")));
        assert!(runnable_script(Path::new("a.BASH")));
        assert!(runnable_script(Path::new("a.ps1")));
        assert!(runnable_script(Path::new("a.rsc")));
        assert!(!runnable_script(Path::new("a.txt")));
        assert!(!runnable_script(Path::new("a")));
    }

    #[test]
    fn the_picker_unites_shell_and_session_examples() {
        let dir = tempfile::tempdir().expect("temp dir");
        let config =
            rustconn_core::config::ConfigManager::with_config_dir(dir.path().to_path_buf());
        std::fs::create_dir_all(config.config_dir().join("script-examples")).unwrap();
        std::fs::write(
            config.config_dir().join("script-examples/check.sh"),
            "true\n",
        )
        .unwrap();
        std::fs::write(config.config_dir().join("script-examples/notes.txt"), "x\n").unwrap();
        std::fs::create_dir_all(config.config_dir().join("scripts")).unwrap();
        std::fs::write(
            config.config_dir().join("scripts/housekeeping.rsc"),
            "print ok\n",
        )
        .unwrap();

        let choices = script_choices(&config);
        let labels: Vec<&str> = choices.iter().map(|choice| choice.label.as_str()).collect();
        assert!(labels.contains(&"check.sh"), "{labels:?}");
        assert!(labels.contains(&"housekeeping.rsc"), "{labels:?}");
        assert!(!labels.contains(&"notes.txt"), "{labels:?}");
        // The bundled `.rsc` examples are seeded into the same list, so the
        // picker holds both kinds rather than only the one shell example.
        assert!(
            labels.iter().any(|label| {
                std::path::Path::new(label)
                    .extension()
                    .is_some_and(|extension| extension.eq_ignore_ascii_case("rsc"))
                    && *label != "housekeeping.rsc"
            }),
            "{labels:?}"
        );
        assert_eq!(
            labels.iter().filter(|label| **label == "check.sh").count(),
            1,
            "no duplicate entries: {labels:?}"
        );
    }

    #[test]
    fn a_selection_resolves_per_script_kind() {
        use rustconn_core::models::{ProtocolConfig, RdpConfig, SshConfig, WinRmConfig};

        fn connection(name: &str, config: ProtocolConfig) -> rustconn_core::models::Connection {
            rustconn_core::models::Connection::new(
                name.to_string(),
                "192.0.2.1".to_string(),
                22,
                config,
            )
        }

        let ssh = connection("a-ssh", ProtocolConfig::Ssh(SshConfig::default()));
        let winrm = connection("b-winrm", ProtocolConfig::WinRm(WinRmConfig::default()));
        let rdp = connection("c-rdp", ProtocolConfig::Rdp(RdpConfig::default()));
        let all = vec![ssh, winrm, rdp];
        let selected = vec![all[0].id, all[1].id, all[2].id];

        let plans = super::plans(&selected, &all, &[]);
        assert_eq!(plans.bash.ids, vec![all[0].id]);
        assert_eq!(plans.powershell.ids, vec![all[1].id]);
        assert_eq!(
            plans.left_out, 1,
            "the RDP host is reachable by neither kind"
        );
        assert!(plans.asking.is_empty(), "none of them asks for a password");

        let names: Vec<&str> = super::pickable(&all)
            .iter()
            .map(|c| c.name.as_str())
            .collect();
        assert_eq!(names, ["a-ssh", "b-winrm"], "RDP is not a script host");
    }
}
