//! Automation tab for the connection dialog
//!
//! Contains the Expect Rules section (auto-respond to terminal patterns),
//! a pattern tester, and pre-connect / post-disconnect task configuration.

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use gtk4::prelude::*;
use gtk4::{Box as GtkBox, Button, Entry, Label, ListBox, Orientation, ScrolledWindow, SpinButton};
use libadwaita as adw;
use rustconn_core::automation::builtin_templates;

use super::widgets::EntryRowBuilder;
use crate::i18n::i18n;

/// All widgets created by [`create_automation_combined_tab`].
pub(super) struct AutomationTabWidgets {
    /// The outer container added to the view stack.
    pub(super) container: GtkBox,
    /// Expected text of the device's username prompt (empty = built-in matcher).
    pub(super) login_username_prompt_entry: Entry,
    /// Expected text of the device's password prompt (empty = built-in matcher).
    pub(super) login_password_prompt_entry: Entry,
    /// Login prompt watcher timeout in seconds (0 = built-in default).
    pub(super) login_timeout_spin: SpinButton,
    /// Expect rules list box.
    pub(super) expect_rules_list: ListBox,
    /// Button to add a new expect rule.
    pub(super) add_expect_rule_button: Button,
    /// Auto-run scripts list box.
    pub(super) auto_scripts_list: ListBox,
    /// Shared state for auto-run script ids.
    pub(super) auto_scripts: Rc<RefCell<Vec<String>>>,
    /// Command macros list box.
    pub(super) command_macros_list: ListBox,
    /// Button to add a new command macro.
    pub(super) add_command_macro_button: Button,
    /// Container holding template picker buttons.
    pub(super) template_list_box: GtkBox,
    /// Entry for the pattern tester.
    pub(super) expect_pattern_test_entry: Entry,
    /// Label showing pattern test results.
    pub(super) expect_test_result_label: Label,
    /// Pre-connect task enabled switch.
    pub(super) pre_connect_enabled_switch: adw::SwitchRow,
    /// Pre-connect command entry.
    pub(super) pre_connect_command_entry: Entry,
    /// Pre-connect timeout spin button.
    pub(super) pre_connect_timeout_spin: SpinButton,
    /// Pre-connect abort on failure switch.
    pub(super) pre_connect_abort_switch: adw::SwitchRow,
    /// Pre-connect first-connection-only switch.
    pub(super) pre_connect_first_only_switch: adw::SwitchRow,
    /// Post-disconnect task enabled switch.
    pub(super) post_disconnect_enabled_switch: adw::SwitchRow,
    /// Post-disconnect command entry.
    pub(super) post_disconnect_command_entry: Entry,
    /// Post-disconnect timeout spin button.
    pub(super) post_disconnect_timeout_spin: SpinButton,
    /// Post-disconnect last-connection-only switch.
    pub(super) post_disconnect_last_only_switch: adw::SwitchRow,
    /// Postpend command enabled switch.
    pub(super) postpend_enabled_switch: adw::SwitchRow,
    /// Postpend command entry (e.g., chromaterm, pv).
    pub(super) postpend_command_entry: Entry,
    /// Postpend command arguments entry.
    pub(super) postpend_args_entry: Entry,
}

/// Creates the combined Automation tab (Expect Rules + Tasks).
#[expect(
    clippy::too_many_lines,
    reason = "long match/dispatch over many enum variants; splitting per variant only relocates the boilerplate"
)]
pub(super) fn create_automation_combined_tab() -> AutomationTabWidgets {
    let scrolled = ScrolledWindow::builder()
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .vscrollbar_policy(gtk4::PolicyType::Automatic)
        .vexpand(true)
        .build();
    scrolled.set_overlay_scrolling(true);

    let clamp = adw::Clamp::builder()
        .maximum_size(600)
        .tightening_threshold(600)
        .build();

    let content = GtkBox::new(Orientation::Vertical, 12);
    content.set_margin_top(12);
    content.set_margin_bottom(12);
    content.set_margin_start(12);
    content.set_margin_end(12);

    // === Automatic Login Section (issue #254) ===
    let (login_group, login_username_prompt_entry, login_password_prompt_entry, login_timeout_spin) =
        create_automatic_login_section();
    content.append(&login_group);

    // === Expect Rules Section ===
    let rules_group = adw::PreferencesGroup::builder()
        .title(i18n("Expect Rules"))
        .description(i18n("Auto-respond to terminal patterns (priority order)"))
        .build();

    // Info banner about variable substitution (consistent with group dialog)
    let variables_info = Label::builder()
        .label(i18n(
            // Accurate again as of issue #257: the four built-ins really are
            // resolved at connection time now. Deliberately left byte-identical
            // to the string all 14 catalogues already translate — the extra
            // detail (${host}, ${port}, and that ${password} needs a Password
            // Source) lives in the user guide rather than costing a new msgid.
            "Responses support ${password}, ${username}, and ${VARIABLE_NAME} placeholders resolved at connection time",
        ))
        .wrap(true)
        .halign(gtk4::Align::Start)
        .css_classes(["dim-label", "caption"])
        .build();
    variables_info.set_margin_bottom(6);
    rules_group.add(&variables_info);

    let expect_rules_list = ListBox::builder()
        .selection_mode(gtk4::SelectionMode::None)
        .css_classes(["boxed-list"])
        .build();
    expect_rules_list.set_placeholder(Some(&crate::utils::empty_list_placeholder(&i18n(
        "No expect rules",
    ))));

    // No inner ScrolledWindow — the tab's own scrolled window handles scrolling.
    // This avoids the scroll-in-scroll anti-pattern (GNOME HIG).
    rules_group.add(&expect_rules_list);

    let rules_button_box = GtkBox::new(Orientation::Horizontal, 8);
    rules_button_box.set_halign(gtk4::Align::End);
    rules_button_box.set_margin_top(12);

    let template_menu_button = gtk4::MenuButton::builder()
        .label(i18n("From Template"))
        .tooltip_text(i18n("Add rules from a built-in template"))
        .build();

    let template_popover = gtk4::Popover::new();
    let template_list_box = GtkBox::new(Orientation::Vertical, 4);
    template_list_box.set_margin_top(12);
    template_list_box.set_margin_bottom(12);
    template_list_box.set_margin_start(12);
    template_list_box.set_margin_end(12);

    for template in builtin_templates() {
        // Add protocol hint to SSH-specific templates for consistency with group dialog
        let label = if template.protocol_hint.is_empty() {
            template.name.to_string()
        } else {
            format!(
                "{} ({})",
                template.name,
                template.protocol_hint.to_uppercase()
            )
        };
        let btn = Button::builder()
            .label(&label)
            .css_classes(["flat"])
            .tooltip_text(template.description)
            .build();
        template_list_box.append(&btn);
    }
    template_popover.set_child(Some(&template_list_box));
    // Fixed width prevents layout shifts when different templates are selected
    template_popover.set_size_request(280, -1);
    template_menu_button.set_popover(Some(&template_popover));

    let add_rule_button = Button::builder()
        .label(i18n("Add Rule"))
        .css_classes(["suggested-action"])
        .build();
    rules_button_box.append(&template_menu_button);
    rules_button_box.append(&add_rule_button);

    rules_group.add(&rules_button_box);
    content.append(&rules_group);

    // === Auto-run Scripts Section ===
    let auto_scripts_group = adw::PreferencesGroup::builder()
        .title(i18n("Auto-run Scripts"))
        .description(i18n(
            "Scripts from the script library to run after this connection's session starts",
        ))
        .build();

    let auto_scripts: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
    let auto_scripts_list = ListBox::builder()
        .selection_mode(gtk4::SelectionMode::None)
        .css_classes(["boxed-list"])
        .build();
    auto_scripts_list.set_placeholder(Some(&crate::utils::empty_list_placeholder(&i18n(
        "No auto-run scripts",
    ))));
    auto_scripts_group.add(&auto_scripts_list);

    let auto_button_box = GtkBox::new(Orientation::Horizontal, 8);
    auto_button_box.set_halign(gtk4::Align::End);
    auto_button_box.set_margin_top(12);
    let add_auto_script_button = Button::builder().label(i18n("Add Script")).build();
    auto_button_box.append(&add_auto_script_button);
    auto_scripts_group.add(&auto_button_box);
    content.append(&auto_scripts_group);

    // Wire the Add button. Rows keep the shared vector in sync.
    {
        let list = auto_scripts_list.clone();
        let scripts = auto_scripts.clone();
        add_auto_script_button.connect_clicked(move |_| {
            let row = add_auto_script_row(&list, &scripts, None);
            row.grab_focus();
        });
    }

    // === Command Macros Section ===
    let macros_group = adw::PreferencesGroup::builder()
        .title(i18n("Command Macros"))
        .description(i18n(
            "Commands sent with a shortcut while this connection's terminal has keyboard focus",
        ))
        .build();

    let command_macros_list = ListBox::builder()
        .selection_mode(gtk4::SelectionMode::None)
        .css_classes(["boxed-list"])
        .build();
    command_macros_list.set_placeholder(Some(&crate::utils::empty_list_placeholder(&i18n(
        "No command macros",
    ))));
    macros_group.add(&command_macros_list);

    let macros_button_box = GtkBox::new(Orientation::Horizontal, 8);
    macros_button_box.set_halign(gtk4::Align::End);
    macros_button_box.set_margin_top(12);

    // Default style: the dialog's Save is the one suggested action (GNOME HIG).
    let add_command_macro_button = Button::builder().label(i18n("Add Macro")).build();
    macros_button_box.append(&add_command_macro_button);

    macros_group.add(&macros_button_box);
    content.append(&macros_group);

    // Pattern tester (collapsible)
    let tester_group = adw::PreferencesGroup::builder().build();
    let tester_expander = adw::ExpanderRow::builder()
        .title(i18n("Pattern Tester"))
        .subtitle(i18n("Test text against expect rule patterns"))
        .show_enable_switch(false)
        .build();

    let test_entry = Entry::builder()
        .hexpand(true)
        .valign(gtk4::Align::Center)
        .placeholder_text(i18n("Test text against patterns"))
        .build();

    let test_row = adw::ActionRow::builder().title(i18n("Test Input")).build();
    test_row.add_suffix(&test_entry);
    tester_expander.add_row(&test_row);

    let result_label = Label::builder()
        .label(i18n("Enter text to test"))
        .halign(gtk4::Align::Start)
        .wrap(true)
        .css_classes(["dim-label"])
        .build();

    let result_row = adw::ActionRow::builder().title(i18n("Result")).build();
    result_row.add_suffix(&result_label);
    tester_expander.add_row(&result_row);

    tester_group.add(&tester_expander);
    content.append(&tester_group);

    // === Pre-Connect Task Section ===
    let (
        pre_connect_group,
        pre_connect_enabled_switch,
        pre_connect_command_entry,
        pre_connect_timeout_spin,
        pre_connect_abort_switch,
        pre_connect_first_only_switch,
    ) = create_task_section(&i18n("Pre-Connect Task"), true);
    content.append(&pre_connect_group);

    // === Post-Disconnect Task Section ===
    let (
        post_disconnect_group,
        post_disconnect_enabled_switch,
        post_disconnect_command_entry,
        post_disconnect_timeout_spin,
        _post_disconnect_abort_switch,
        post_disconnect_last_only_switch,
    ) = create_task_section(&i18n("Post-Disconnect Task"), false);
    content.append(&post_disconnect_group);

    // === Postpend Command Section (ChromaTerm, etc.) ===
    let (postpend_group, postpend_enabled_switch, postpend_command_entry, postpend_args_entry) =
        create_postpend_section();
    content.append(&postpend_group);

    clamp.set_child(Some(&content));
    scrolled.set_child(Some(&clamp));

    let vbox = GtkBox::new(Orientation::Vertical, 0);
    vbox.append(&scrolled);

    AutomationTabWidgets {
        container: vbox,
        login_username_prompt_entry,
        login_password_prompt_entry,
        login_timeout_spin,
        expect_rules_list,
        add_expect_rule_button: add_rule_button,
        auto_scripts_list,
        auto_scripts,
        command_macros_list,
        add_command_macro_button,
        template_list_box,
        expect_pattern_test_entry: test_entry,
        expect_test_result_label: result_label,
        pre_connect_enabled_switch,
        pre_connect_command_entry,
        pre_connect_timeout_spin,
        pre_connect_abort_switch,
        pre_connect_first_only_switch,
        post_disconnect_enabled_switch,
        post_disconnect_command_entry,
        post_disconnect_timeout_spin,
        post_disconnect_last_only_switch,
        postpend_enabled_switch,
        postpend_command_entry,
        postpend_args_entry,
    }
}

/// Creates the Automatic Login section (issue #254).
///
/// Telnet and serial consoles authenticate by typing at the device's own
/// prompts, and network gear words them inconsistently — `>>User name:` on a
/// Huawei OLT, `Username:` on a Huawei switch, `login:` on a Datacom. These two
/// fields let a connection (or a whole group) state the exact wording; empty
/// means the built-in matchers, which already cover the three above.
///
/// Returns the group, the two prompt entries (username/password order), and the
/// login-timeout spin button.
pub(crate) fn create_automatic_login_section() -> (adw::PreferencesGroup, Entry, Entry, SpinButton)
{
    let group = adw::PreferencesGroup::builder()
        .title(i18n("Automatic Login"))
        // NOTE: each string stays on one line. A Rust `\`-continuation strips the
        // newline and the following indentation, but xgettext parses these files
        // as C and keeps the spaces, so the extracted msgid would no longer match
        // the string looked up at runtime and the translation would never apply.
        .description(i18n(
            "Telnet and serial sessions log in by typing at the device's own prompts. SSH types only the password.",
        ))
        .build();

    let (username_row, username_entry) = EntryRowBuilder::new(i18n("Username Prompt"))
        .subtitle(i18n(
            "Expected text; empty detects login:, Username: and >>User name:",
        ))
        .placeholder("User name:")
        .build();
    group.add(&username_row);

    let (password_row, password_entry) = EntryRowBuilder::new(i18n("Password Prompt"))
        .subtitle(i18n(
            "Expected text; empty detects Password: in every supported language",
        ))
        .placeholder("Password:")
        .build();
    group.add(&password_row);

    // Login timeout: how long the prompt watcher waits before giving up. 0 =
    // use the built-in default (10 s). Range 0..600 s. Previously TOML-only
    // (`login_timeout_secs` in the automation section); exposed here so a slow
    // device with a long banner can be tuned from the interface.
    let timeout_adj = gtk4::Adjustment::new(0.0, 0.0, 600.0, 5.0, 30.0, 0.0);
    let timeout_spin = SpinButton::builder()
        .adjustment(&timeout_adj)
        .climb_rate(1.0)
        .digits(0)
        .valign(gtk4::Align::Center)
        .build();
    let timeout_row = adw::ActionRow::builder()
        .title(i18n("Login Timeout (seconds)"))
        .subtitle(i18n("How long to watch for the prompt; 0 = default (10 s)"))
        .build();
    timeout_row.add_suffix(&timeout_spin);
    group.add(&timeout_row);

    (group, username_entry, password_entry, timeout_spin)
}

/// Creates a task section (pre-connect or post-disconnect) wrapped in an `ExpanderRow`.
///
/// Uses libadwaita components following GNOME HIG.
pub(super) fn create_task_section(
    title: &str,
    is_pre_connect: bool,
) -> (
    adw::PreferencesGroup,
    adw::SwitchRow,
    Entry,
    SpinButton,
    adw::SwitchRow,
    adw::SwitchRow,
) {
    let subtitle = if is_pre_connect {
        i18n("Run command before connecting")
    } else {
        i18n("Run command after disconnecting")
    };

    let group = adw::PreferencesGroup::builder().build();
    let expander = adw::ExpanderRow::builder()
        .title(title)
        .subtitle(subtitle)
        .show_enable_switch(false)
        .build();

    // Enable switch
    let enabled_switch = adw::SwitchRow::builder()
        .title(i18n("Enable Task"))
        .active(false)
        .build();
    expander.add_row(&enabled_switch);

    // Command entry
    let command_entry = Entry::builder()
        .hexpand(true)
        .valign(gtk4::Align::Center)
        .placeholder_text(i18n("e.g., /path/to/script.sh or vpn-connect ${host}"))
        .sensitive(false)
        .build();

    let command_row = adw::ActionRow::builder()
        .title(i18n("Command"))
        .subtitle(i18n(
            "Shell command to execute (supports ${variable} syntax)",
        ))
        .build();
    command_row.add_suffix(&command_entry);
    expander.add_row(&command_row);

    // Timeout
    let timeout_adj = gtk4::Adjustment::new(0.0, 0.0, 300_000.0, 1000.0, 5000.0, 0.0);
    let timeout_spin = SpinButton::builder()
        .adjustment(&timeout_adj)
        .climb_rate(1.0)
        .digits(0)
        .valign(gtk4::Align::Center)
        .sensitive(false)
        .build();

    let timeout_row = adw::ActionRow::builder()
        .title(i18n("Timeout (ms)"))
        .subtitle(i18n("0 = no timeout"))
        .build();
    timeout_row.add_suffix(&timeout_spin);
    expander.add_row(&timeout_row);

    // Abort on failure (pre-connect only)
    let abort_switch = adw::SwitchRow::builder()
        .title(i18n("Abort on Failure"))
        .subtitle(i18n("Cancel connection if this task fails"))
        .active(true)
        .sensitive(false)
        .build();

    if is_pre_connect {
        expander.add_row(&abort_switch);
    }

    // Condition switch
    let (condition_title, condition_subtitle) = if is_pre_connect {
        (
            i18n("First Connection Only"),
            i18n("Only run when opening the first connection in a folder (useful for VPN setup)"),
        )
    } else {
        (
            i18n("Last Connection Only"),
            i18n("Only run when closing the last connection in a folder (useful for cleanup)"),
        )
    };

    let condition_switch = adw::SwitchRow::builder()
        .title(condition_title)
        .subtitle(condition_subtitle)
        .active(false)
        .sensitive(false)
        .build();
    expander.add_row(&condition_switch);

    group.add(&expander);

    // Connect enabled switch to enable/disable other fields
    let command_entry_clone = command_entry.clone();
    let timeout_spin_clone = timeout_spin.clone();
    let abort_switch_clone = abort_switch.clone();
    let condition_switch_clone = condition_switch.clone();
    enabled_switch.connect_active_notify(move |switch| {
        let enabled = switch.is_active();
        command_entry_clone.set_sensitive(enabled);
        timeout_spin_clone.set_sensitive(enabled);
        abort_switch_clone.set_sensitive(enabled);
        condition_switch_clone.set_sensitive(enabled);
    });

    (
        group,
        enabled_switch,
        command_entry,
        timeout_spin,
        abort_switch,
        condition_switch,
    )
}

/// Creates the Postpend Command section for output filtering (e.g., ChromaTerm).
///
/// Allows piping terminal output through an external command for syntax
/// highlighting, bandwidth metering, or other transformations.
///
/// Returns the group, the enabled switch, command entry, and args entry.
fn create_postpend_section() -> (adw::PreferencesGroup, adw::SwitchRow, Entry, Entry) {
    let group = adw::PreferencesGroup::builder()
        .title(i18n("Output Filter"))
        .description(i18n(
            "Pipe terminal output through an external command for highlighting or processing",
        ))
        .build();

    let expander = adw::ExpanderRow::builder()
        .title(i18n("Filter Command"))
        .subtitle(i18n("e.g., ChromaTerm for syntax highlighting"))
        .show_enable_switch(false)
        .build();

    // Enable switch
    let enabled_switch = adw::SwitchRow::builder()
        .title(i18n("Enable"))
        .subtitle(i18n("Pipe session output through this command"))
        .active(false)
        .build();
    expander.add_row(&enabled_switch);

    // Command entry
    let command_entry = Entry::builder()
        .hexpand(true)
        .valign(gtk4::Align::Center)
        .placeholder_text("chromaterm")
        .sensitive(false)
        .build();

    let command_row = adw::ActionRow::builder()
        .title(i18n("Command"))
        .subtitle(i18n("Executable name or path (e.g., chromaterm, pv, ccze)"))
        .build();
    command_row.add_suffix(&command_entry);
    expander.add_row(&command_row);

    // Arguments entry
    let args_entry = Entry::builder()
        .hexpand(true)
        .valign(gtk4::Align::Center)
        .placeholder_text("--config /path/to/config.yml")
        .sensitive(false)
        .build();

    let args_row = adw::ActionRow::builder()
        .title(i18n("Arguments"))
        .subtitle(i18n("Space-separated arguments to pass to the command"))
        .build();
    args_row.add_suffix(&args_entry);
    expander.add_row(&args_row);

    group.add(&expander);

    // Connect enabled switch to enable/disable other fields
    let command_entry_clone = command_entry.clone();
    let args_entry_clone = args_entry.clone();
    enabled_switch.connect_active_notify(move |switch| {
        let enabled = switch.is_active();
        command_entry_clone.set_sensitive(enabled);
        args_entry_clone.set_sensitive(enabled);
    });

    (group, enabled_switch, command_entry, args_entry)
}

/// Adds a row for one auto-run script id to the list, keeping `scripts` in
/// sync with what is on screen. The id is picked from a dropdown of the
/// scripts currently in the library.
///
/// The row is a `ListBoxRow` holding a plain horizontal box rather than an
/// `AdwActionRow`: an action row's suffix buttons were not drawn in this list,
/// which left the delete control invisible.
pub(super) fn add_auto_script_row(
    list: &ListBox,
    scripts: &Rc<RefCell<Vec<String>>>,
    existing: Option<&str>,
) -> gtk4::DropDown {
    let (ids, labels, selected) = crate::dialogs::script::auto_script_choices(existing);
    let refs: Vec<&str> = labels.iter().map(String::as_str).collect();
    let model = gtk4::StringList::new(&refs);
    let dropdown = gtk4::DropDown::builder()
        .model(&model)
        .hexpand(true)
        .build();
    dropdown.set_selected(selected);

    // Two distinct actions: the trash button deletes the script from the
    // library (it disappears everywhere), the unlink button only detaches it
    // from this connection.
    let delete_script = Button::from_icon_name("user-trash-symbolic");
    delete_script.add_css_class("flat");
    delete_script.set_valign(gtk4::Align::Center);
    delete_script.set_tooltip_text(Some(&i18n("Delete script from the library")));
    delete_script.update_property(&[gtk4::accessible::Property::Label(&i18n(
        "Delete script from the library",
    ))]);

    let remove = Button::from_icon_name("list-remove-symbolic");
    remove.add_css_class("flat");
    remove.set_valign(gtk4::Align::Center);
    remove.set_tooltip_text(Some(&i18n("Remove from this list")));
    remove.update_property(&[gtk4::accessible::Property::Label(&i18n(
        "Remove from this list",
    ))]);

    let row_box = GtkBox::new(Orientation::Horizontal, 8);
    row_box.append(&dropdown);
    row_box.append(&delete_script);
    row_box.append(&remove);

    let row = gtk4::ListBoxRow::builder().child(&row_box).build();
    list.append(&row);

    // The row was appended, so its index is the last one.
    scripts
        .borrow_mut()
        .push(script_id_at(&ids, dropdown.selected()));

    let ids_change = ids.clone();
    let scripts_for_change = scripts.clone();
    let row_for_change = row.clone();
    dropdown.connect_selected_notify(move |d| {
        let idx = row_for_change.index();
        if idx < 0 {
            return;
        }
        let mut store = scripts_for_change.borrow_mut();
        let idx = idx as usize;
        if idx < store.len() {
            store[idx] = script_id_at(&ids_change, d.selected());
        }
    });

    // Delete from the library, after confirmation: removes the file and this
    // row. A failed delete keeps the row, so the editor still shows the truth.
    let list_delete = list.clone();
    let scripts_delete = scripts.clone();
    let row_delete = row.clone();
    delete_script.connect_clicked(move |btn| {
        let Ok(idx) = usize::try_from(row_delete.index()) else {
            return;
        };
        let id = scripts_delete
            .borrow()
            .get(idx)
            .cloned()
            .unwrap_or_default();
        if id.is_empty() {
            return;
        }
        let list_delete = list_delete.clone();
        let scripts_delete = scripts_delete.clone();
        let row_delete = row_delete.clone();
        crate::dialogs::script::confirm_delete_script(btn, &id, move || {
            // Re-read the index: rows above may have been removed meanwhile.
            let idx = usize::try_from(row_delete.index()).ok();
            list_delete.remove(&row_delete);
            let mut store = scripts_delete.borrow_mut();
            if let Some(idx) = idx
                && idx < store.len()
            {
                store.remove(idx);
            }
        });
    });

    // Remove from this connection only: the script stays in the library.
    let list_remove = list.clone();
    let scripts_remove = scripts.clone();
    let row_remove = row.clone();
    remove.connect_clicked(move |_| {
        let idx = row_remove.index();
        list_remove.remove(&row_remove);
        if idx < 0 {
            return;
        }
        let mut store = scripts_remove.borrow_mut();
        let idx = idx as usize;
        if idx < store.len() {
            store.remove(idx);
        }
    });

    dropdown
}

/// Returns the script id at a dropdown selection index, or "" when out of
/// range (e.g. an empty library).
fn script_id_at(ids: &[String], selected: u32) -> String {
    ids.get(selected as usize).cloned().unwrap_or_default()
}
