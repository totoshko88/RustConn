//! Shared widget builder for an Expect rule editor row.
//!
//! Used by the connection dialog and the group dialog so both build the same
//! pattern/response/priority/timeout widgets with the same validation.

use gtk4::prelude::*;
use gtk4::{Box as GtkBox, Button, CheckButton, Entry, Label, ListBoxRow, Orientation, SpinButton};
use rustconn_core::automation::ExpectRule;
use uuid::Uuid;

use crate::i18n::i18n;

/// Widgets of one Expect rule row, before any state wiring.
pub(crate) struct ExpectRuleWidgets {
    pub(crate) row: ListBoxRow,
    pub(crate) id: Uuid,
    pub(crate) pattern_entry: Entry,
    pub(crate) response_entry: Entry,
    pub(crate) priority_spin: SpinButton,
    pub(crate) timeout_spin: SpinButton,
    pub(crate) enabled_check: CheckButton,
    pub(crate) one_shot_check: CheckButton,
    pub(crate) delete_button: Button,
    pub(crate) move_up_button: Button,
    pub(crate) move_down_button: Button,
}

/// Builds the Expect rule row widgets, pre-filled from `rule` when given.
#[expect(
    clippy::too_many_lines,
    reason = "long widget construction; splitting per row only relocates the boilerplate"
)]
pub(crate) fn build_expect_rule_widgets(rule: Option<&ExpectRule>) -> ExpectRuleWidgets {
    let main_box = GtkBox::new(Orientation::Vertical, 6);
    main_box.set_margin_top(12);
    main_box.set_margin_bottom(12);
    main_box.set_margin_start(12);
    main_box.set_margin_end(12);

    // Row 0: Action buttons (delete, move up/down) — top-right for visibility
    let action_box = GtkBox::new(Orientation::Horizontal, 4);
    action_box.set_halign(gtk4::Align::End);

    let move_up_button = Button::builder()
        .icon_name("go-up-symbolic")
        .css_classes(["flat"])
        .tooltip_text(i18n("Move up (higher priority)"))
        .build();
    move_up_button.update_property(&[gtk4::accessible::Property::Label(&i18n("Move rule up"))]);
    let move_down_button = Button::builder()
        .icon_name("go-down-symbolic")
        .css_classes(["flat"])
        .tooltip_text(i18n("Move down (lower priority)"))
        .build();
    move_down_button.update_property(&[gtk4::accessible::Property::Label(&i18n("Move rule down"))]);
    let delete_button = Button::builder()
        .icon_name("user-trash-symbolic")
        .css_classes(["flat"])
        .tooltip_text(i18n("Delete rule"))
        .build();
    delete_button.update_property(&[gtk4::accessible::Property::Label(&i18n("Delete rule"))]);
    action_box.append(&move_up_button);
    action_box.append(&move_down_button);
    action_box.append(&delete_button);
    main_box.append(&action_box);

    // Row 1: Pattern entry (full width)
    let pattern_box = GtkBox::new(Orientation::Horizontal, 6);
    let pattern_label = Label::builder()
        .label(i18n("Pattern:"))
        .halign(gtk4::Align::End)
        .width_chars(10)
        .build();
    let pattern_entry = Entry::builder()
        .hexpand(true)
        .placeholder_text(i18n("Regex pattern (e.g., password:\\s*$)"))
        .tooltip_text(i18n("Regular expression to match against terminal output"))
        .build();
    pattern_box.append(&pattern_label);
    pattern_box.append(&pattern_entry);
    main_box.append(&pattern_box);

    // Row 2: Response entry + "Insert Variable" button
    let response_box = GtkBox::new(Orientation::Horizontal, 6);
    let response_label = Label::builder()
        .label(i18n("Response:"))
        .halign(gtk4::Align::End)
        .width_chars(10)
        .build();
    let response_entry = Entry::builder()
        .hexpand(true)
        .placeholder_text(i18n("Text to send (e.g., ${password}\\n)"))
        .tooltip_text(i18n(
            "Response to send when pattern matches. Use ${password}, ${username}, or ${VAR_NAME} for variables.",
        ))
        .build();

    // "Insert Variable" button with popover
    let var_menu_button = gtk4::MenuButton::builder()
        .icon_name("list-add-symbolic")
        .css_classes(["flat"])
        .tooltip_text(i18n("Insert a variable placeholder"))
        .build();
    var_menu_button.update_property(&[gtk4::accessible::Property::Label(&i18n("Insert variable"))]);

    let var_popover = gtk4::Popover::new();
    var_popover.set_size_request(220, -1);
    let var_list = GtkBox::new(Orientation::Vertical, 2);
    var_list.set_margin_top(6);
    var_list.set_margin_bottom(6);
    var_list.set_margin_start(6);
    var_list.set_margin_end(6);

    let builtin_header = Label::builder()
        .label(i18n("Built-in"))
        .halign(gtk4::Align::Start)
        .css_classes(["dim-label", "caption"])
        .build();
    var_list.append(&builtin_header);

    for (var_name, var_desc) in [
        ("${password}", i18n("Connection password")),
        ("${username}", i18n("Connection username")),
        ("${host}", i18n("Connection host")),
        ("${port}", i18n("Connection port")),
    ] {
        let btn = Button::builder()
            .label(var_name)
            .css_classes(["flat"])
            .tooltip_text(&var_desc)
            .build();
        let entry_clone = response_entry.clone();
        let var = var_name.to_string();
        btn.connect_clicked(move |btn| {
            let pos = entry_clone.position();
            entry_clone.insert_text(&var, &mut pos.clone());
            #[expect(
                clippy::cast_possible_wrap,
                reason = "value range fits the target signed type by construction in this code path"
            )]
            entry_clone.set_position(pos + var.len() as i32);
            if let Some(popover) = btn
                .ancestor(gtk4::Popover::static_type())
                .and_then(|w| w.downcast::<gtk4::Popover>().ok())
            {
                popover.popdown();
            }
        });
        var_list.append(&btn);
    }

    let special_header = Label::builder()
        .label(i18n("Special"))
        .halign(gtk4::Align::Start)
        .css_classes(["dim-label", "caption"])
        .margin_top(4)
        .build();
    var_list.append(&special_header);

    let newline_btn = Button::builder()
        .label("\\n")
        .css_classes(["flat"])
        .tooltip_text(i18n("Newline (Enter key)"))
        .build();
    {
        let entry_clone = response_entry.clone();
        newline_btn.connect_clicked(move |btn| {
            let pos = entry_clone.position();
            entry_clone.insert_text("\\n", &mut pos.clone());
            entry_clone.set_position(pos + 2);
            if let Some(popover) = btn
                .ancestor(gtk4::Popover::static_type())
                .and_then(|w| w.downcast::<gtk4::Popover>().ok())
            {
                popover.popdown();
            }
        });
    }
    var_list.append(&newline_btn);

    var_popover.set_child(Some(&var_list));
    var_menu_button.set_popover(Some(&var_popover));

    response_box.append(&response_label);
    response_box.append(&response_entry);
    response_box.append(&var_menu_button);
    main_box.append(&response_box);

    // Row 3: Priority, Timeout, Enabled, One-shot — compact horizontal row
    let settings_box = GtkBox::new(Orientation::Horizontal, 8);
    settings_box.set_halign(gtk4::Align::Start);

    let priority_label = Label::builder()
        .label(i18n("Priority:"))
        .css_classes(["dim-label", "caption"])
        .build();
    let priority_adj = gtk4::Adjustment::new(0.0, -1000.0, 1000.0, 1.0, 10.0, 0.0);
    let priority_spin = SpinButton::builder()
        .adjustment(&priority_adj)
        .climb_rate(1.0)
        .digits(0)
        .width_chars(5)
        .tooltip_text(i18n("Higher priority rules are checked first"))
        .build();

    let timeout_label = Label::builder()
        .label(i18n("Timeout:"))
        .css_classes(["dim-label", "caption"])
        .build();
    let timeout_adj = gtk4::Adjustment::new(0.0, 0.0, 60000.0, 100.0, 1000.0, 0.0);
    let timeout_spin = SpinButton::builder()
        .adjustment(&timeout_adj)
        .climb_rate(1.0)
        .digits(0)
        .width_chars(6)
        .tooltip_text(i18n("Timeout in milliseconds (0 = no timeout)"))
        .build();

    let enabled_check = CheckButton::builder()
        .label(i18n("Enabled"))
        .active(true)
        .build();

    let one_shot_check = CheckButton::builder()
        .label(i18n("One-shot"))
        .active(true)
        .tooltip_text(i18n("Fire only once, then remove the rule"))
        .build();

    settings_box.append(&priority_label);
    settings_box.append(&priority_spin);
    settings_box.append(&timeout_label);
    settings_box.append(&timeout_spin);
    settings_box.append(&enabled_check);
    settings_box.append(&one_shot_check);
    main_box.append(&settings_box);

    // Row 4: Regex validation label
    let validation_label = Label::builder()
        .halign(gtk4::Align::Start)
        .css_classes(["error"])
        .visible(false)
        .build();
    main_box.append(&validation_label);

    // Wire regex validation on pattern entry
    let validation_label_clone = validation_label.clone();
    pattern_entry.connect_changed(move |entry| {
        let text = entry.text().to_string();
        if text.is_empty() {
            validation_label_clone.set_visible(false);
            entry.remove_css_class("error");
        } else {
            match regex::Regex::new(&text) {
                Ok(_) => {
                    validation_label_clone.set_visible(false);
                    entry.remove_css_class("error");
                }
                Err(e) => {
                    validation_label_clone.set_text(&e.to_string());
                    validation_label_clone.set_visible(true);
                    entry.add_css_class("error");
                }
            }
        }
    });

    // Populate from existing rule if provided
    let id = rule.map_or_else(Uuid::new_v4, |r| {
        pattern_entry.set_text(&r.pattern);
        response_entry.set_text(&r.response);
        priority_spin.set_value(f64::from(r.priority));
        timeout_spin.set_value(f64::from(r.timeout_ms.unwrap_or(0)));
        enabled_check.set_active(r.enabled);
        one_shot_check.set_active(r.one_shot);
        r.id
    });

    let row = ListBoxRow::builder().child(&main_box).build();

    ExpectRuleWidgets {
        row,
        id,
        pattern_entry,
        response_entry,
        priority_spin,
        timeout_spin,
        enabled_check,
        one_shot_check,
        delete_button,
        move_up_button,
        move_down_button,
    }
}
