//! Reusable widget builders for dialogs
//!
//! This module provides builder patterns for common libadwaita widgets used
//! across dialogs, reducing code duplication and ensuring consistent
//! styling following GNOME HIG.

use adw::prelude::*;
use gtk4::prelude::*;
use gtk4::{Button, CheckButton, DropDown, Entry, SpinButton, StringList};
use libadwaita as adw;

use crate::i18n::{i18n, i18n_f};

/// Creates a standard dialog header bar following GNOME HIG.
///
/// Returns `(header_bar, end_button)`. The action button is placed at the end
/// with the `suggested-action` CSS class.
///
/// The native window controls stay on the **start** side: for an `adw::Dialog`
/// that renders the close (✕) button. Escape closing a dialog is discoverable
/// only to someone who already knows the shortcut; GNOME HIG expects a visible
/// close affordance in the header, and hiding both sides left dialogs — the RDP
/// password prompt among them — with no on-screen way out. The end-side buttons
/// stay hidden so the primary action is the only button packed there.
///
/// # Arguments
///
/// * `end_label` - Label for the end (action) button.
#[must_use]
pub fn dialog_header(end_label: &str) -> (adw::HeaderBar, Button) {
    let header = adw::HeaderBar::new();
    header.set_show_end_title_buttons(false);
    header.set_show_start_title_buttons(true);

    let end_btn = Button::builder()
        .label(i18n(end_label))
        .css_classes(["suggested-action"])
        .build();

    header.pack_end(&end_btn);

    (header, end_btn)
}

/// Lets Escape in `search` close the dialog it is in.
///
/// `GtkSearchEntry` binds Escape to `stop-search` and consumes the key before
/// `adw::Dialog` sees it, so a dialog whose search has the focus stayed open
/// (#537).
pub fn close_dialog_on_escape(search: &gtk4::SearchEntry) {
    search.connect_stop_search(|search| {
        if let Some(dialog) = search
            .ancestor(adw::Dialog::static_type())
            .and_downcast::<adw::Dialog>()
        {
            dialog.close();
        }
    });
}

/// Which side of a header bar the close button sits on, from a
/// `gtk-decoration-layout` string such as `appmenu:minimize,maximize,close`.
///
/// Returns `Some(true)` for the start side, `Some(false)` for the end side and
/// `None` when the layout has no close button.
#[must_use]
pub fn close_button_on_start(layout: &str) -> Option<bool> {
    let (start, end) = layout.split_once(':').unwrap_or((layout, ""));
    let has_close = |side: &str| side.split(',').any(|item| item.trim() == "close");
    if has_close(start) {
        Some(true)
    } else if has_close(end) {
        Some(false)
    } else {
        None
    }
}

/// Packs a header-bar action (Add, New, Refresh, a dialog's primary button)
/// on the side opposite the close button, so the two never sit together.
///
/// The side follows the user's `gtk-decoration-layout` (GNOME's
/// `button-layout`): by default the close button is at the end and the action
/// at the start (GNOME HIG: main header actions at the start); with `close:`
/// the action moves to the end. libadwaita places only the window controls by
/// that layout, not hand-made buttons, hence this helper. Dialogs that carry
/// their own Cancel button keep the fixed HIG order (Cancel first, affirmative
/// last) and do not use it. macOS always packs at the end.
pub fn dialog_pack_action(header: &adw::HeaderBar, button: &impl IsA<gtk4::Widget>) {
    let close_on_start = gtk4::Settings::default()
        .and_then(|s| s.gtk_decoration_layout())
        .and_then(|l| close_button_on_start(&l))
        == Some(true);
    if cfg!(target_os = "macos") || close_on_start {
        header.pack_end(button);
    } else {
        header.pack_start(button);
    }
}

/// Serialises a form's result for change detection, without the listed keys
/// (ids and timestamps that differ on every build). `None` when it does not
/// serialise. Kept in memory only, never logged.
pub fn form_signature<T: serde::Serialize>(value: &T, skip: &[&str]) -> Option<String> {
    let mut value = serde_json::to_value(value).ok()?;
    if let Some(object) = value.as_object_mut() {
        for key in skip {
            object.remove(*key);
        }
    }
    serde_json::to_string(&value).ok()
}

/// Collects what the user can edit under `root`, for change detection.
///
/// Reads text, toggles, selections and numbers from the widget tree, for forms
/// that have no single "build the result" function. Popovers and search entries
/// are skipped: they hold transient list state, not form data. Kept in memory
/// only.
///
/// shortcut: compares widget state, not the data model, so a field that
/// changes value on its own after the first interaction counts as an edit;
/// switch to a build-based signature (see [`form_signature`]) if one appears.
#[must_use]
pub fn widget_tree_signature(root: &impl IsA<gtk4::Widget>) -> Option<String> {
    fn walk(widget: &gtk4::Widget, out: &mut String) {
        use std::fmt::Write;
        // A scroller's scrollbars hold a `Range` on the scroller's own
        // adjustment: scrolling is not an edit.
        if widget.is::<gtk4::Popover>()
            || widget.is::<gtk4::SearchEntry>()
            || widget.is::<gtk4::Scrollbar>()
        {
            return;
        }
        if let Some(view) = widget.downcast_ref::<gtk4::TextView>() {
            let buffer = view.buffer();
            let (start, end) = buffer.bounds();
            let _ = write!(out, "T{}\u{1}", buffer.text(&start, &end, false));
        } else if let Some(editable) = widget.dynamic_cast_ref::<gtk4::Editable>() {
            let _ = write!(out, "E{}\u{1}", editable.text());
        }
        if let Some(w) = widget.downcast_ref::<gtk4::Switch>() {
            let _ = write!(out, "S{}\u{1}", w.is_active());
        } else if let Some(w) = widget.downcast_ref::<gtk4::CheckButton>() {
            let _ = write!(out, "C{}\u{1}", w.is_active());
        } else if let Some(w) = widget.downcast_ref::<gtk4::DropDown>() {
            let _ = write!(out, "D{}\u{1}", w.selected());
        } else if let Some(w) = widget.downcast_ref::<adw::ComboRow>() {
            let _ = write!(out, "R{}\u{1}", w.selected());
        } else if let Some(w) = widget.downcast_ref::<adw::SpinRow>() {
            let _ = write!(out, "N{}\u{1}", w.value());
        } else if let Some(w) = widget.downcast_ref::<gtk4::Range>() {
            let _ = write!(out, "G{}\u{1}", w.value());
        } else if let Some(w) = widget.downcast_ref::<gtk4::ColorDialogButton>() {
            let _ = write!(out, "K{}\u{1}", w.rgba());
        }
        let mut child = widget.first_child();
        while let Some(c) = child {
            walk(&c, out);
            child = c.next_sibling();
        }
    }
    let mut out = String::new();
    walk(root.upcast_ref(), &mut out);
    Some(out)
}

/// Reduces a signature to a hash, so the guard keeps no field text (which may
/// include passwords) for the lifetime of the dialog. `DefaultHasher::new()`
/// has fixed keys, so equal signatures give equal digests within a process.
fn signature_digest(signature: Option<String>) -> Option<u64> {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    signature?.hash(&mut hasher);
    Some(hasher.finish())
}

/// Asks before an editor dialog closes with edits that were not saved.
///
/// Cancel, Escape, the close button and a click outside all arrive as
/// `close-attempt` because `can-close` is off. The save path must therefore end
/// with `force_close()`, not `close()`. The first key press or click inside the
/// dialog (seen in the capture phase, before the widget handles it) records
/// `signature()` as the baseline, and closing compares it with the signature
/// now. A dialog the user never touched closes at once, which keeps fields that
/// fill in after the dialog opens from counting as edits.
///
/// The returned handle is for a form that fills fields in by itself after the
/// first interaction (the connection wizard sets a protocol's defaults); other
/// callers drop it.
pub fn guard_unsaved_changes(
    dialog: &adw::Dialog,
    signature: impl Fn() -> Option<String> + 'static,
) -> UnsavedChangesGuard {
    use std::cell::RefCell;
    use std::rc::Rc;

    dialog.set_can_close(false);
    let signature: Rc<dyn Fn() -> Option<u64>> = Rc::new(move || signature_digest(signature()));
    let baseline: Rc<RefCell<Option<Option<u64>>>> = Rc::new(RefCell::new(None));

    let arm = {
        let signature = Rc::clone(&signature);
        let baseline = Rc::clone(&baseline);
        Rc::new(move || {
            if baseline.borrow().is_none() {
                *baseline.borrow_mut() = Some(signature());
            }
        })
    };
    let target: gtk4::Widget = dialog.child().unwrap_or_else(|| dialog.clone().upcast());
    let keys = gtk4::EventControllerKey::new();
    keys.set_propagation_phase(gtk4::PropagationPhase::Capture);
    let arm_keys = Rc::clone(&arm);
    keys.connect_key_pressed(move |_, _, _, _| {
        arm_keys();
        gtk4::glib::Propagation::Proceed
    });
    target.add_controller(keys);
    let clicks = gtk4::GestureClick::new();
    clicks.set_propagation_phase(gtk4::PropagationPhase::Capture);
    clicks.connect_pressed(move |_, _, _, _| arm());
    target.add_controller(clicks);

    let handle = UnsavedChangesGuard {
        is_clean: {
            let signature = Rc::clone(&signature);
            let baseline = Rc::clone(&baseline);
            Rc::new(move || {
                baseline
                    .borrow()
                    .as_ref()
                    .is_none_or(|before| *before == signature())
            })
        },
        reset: {
            let baseline = Rc::clone(&baseline);
            Rc::new(move || *baseline.borrow_mut() = None)
        },
    };
    dialog.connect_close_attempt(move |dialog| {
        let changed = baseline
            .borrow()
            .as_ref()
            .is_some_and(|before| *before != signature());
        if !changed {
            dialog.force_close();
            return;
        }
        let confirm = adw::AlertDialog::new(
            Some(&i18n("Discard Changes?")),
            Some(&i18n("Your unsaved changes will be lost.")),
        );
        confirm.add_response("keep", &i18n("Keep Editing"));
        confirm.add_response("discard", &i18n("Discard"));
        confirm.set_response_appearance("discard", adw::ResponseAppearance::Destructive);
        confirm.set_default_response(Some("keep"));
        confirm.set_close_response("keep");
        let dialog_for_response = dialog.clone();
        confirm.connect_response(None, move |_, response| {
            if response == "discard" {
                dialog_for_response.force_close();
            }
        });
        confirm.present(Some(dialog));
    });
    handle
}

/// Handle to the discard guard of one dialog, see [`guard_unsaved_changes`].
#[derive(Clone)]
pub struct UnsavedChangesGuard {
    is_clean: std::rc::Rc<dyn Fn() -> bool>,
    reset: std::rc::Rc<dyn Fn()>,
}

impl UnsavedChangesGuard {
    /// Whether the form is as it was at the first interaction (or untouched).
    #[must_use]
    pub fn is_clean(&self) -> bool {
        (self.is_clean)()
    }

    /// Forgets the baseline, so the next interaction records a new one. For a
    /// form that just filled in defaults on a clean form: those are not edits.
    pub fn reset(&self) {
        (self.reset)();
    }
}

/// Longest label a Jump Host entry may have before it is cut with an ellipsis, so
/// a long path and host cannot stretch the dialog the dropdown sits in.
const JUMP_HOST_LABEL_MAX_CHARS: usize = 60;
/// The rows of a Jump Host dropdown: `(None)` first, then every connection that
/// can serve as a gateway, each labelled with its group (issue #465).
///
/// Every Jump Host picker builds its rows here, so they offer the same
/// connections in the same order with the same labels. The first element of a
/// pair is the id to store, `None` for the "(None)" row; the dropdown position
/// indexes this list. `keep` names gateways to show even if they opted out, for
/// whatever the picker edits already uses (see
/// [`rustconn_core::connection::jump_host_candidates`]).
#[must_use]
pub fn jump_host_choices(
    connections: &[rustconn_core::models::Connection],
    groups: &[rustconn_core::models::ConnectionGroup],
    keep: &[uuid::Uuid],
) -> Vec<(Option<uuid::Uuid>, String)> {
    let mut choices = vec![(None, i18n("(None)"))];
    choices.extend(
        rustconn_core::connection::jump_host_candidates(connections, groups, keep)
            .into_iter()
            .map(|c| (Some(c.id), c.label(JUMP_HOST_LABEL_MAX_CHARS))),
    );
    choices
}
/// The rows of a Group dropdown: "(Root)" first, then every group in sidebar
/// order, its depth shown by indentation.
///
/// Shared by the connection editor and the New Connection wizard, so both
/// offer the same destinations. Groups are placed as in the sidebar, so a group
/// whose parent is gone, or that is in a cycle of parents, has an entry too.
#[must_use]
pub fn group_choices(
    groups: &[rustconn_core::models::ConnectionGroup],
) -> Vec<(Option<uuid::Uuid>, String)> {
    let mut choices = vec![(None, i18n("(Root)"))];
    let groups: Vec<&rustconn_core::models::ConnectionGroup> = groups.iter().collect();
    for (group, depth) in crate::window::tree_order::groups_by_depth(&groups) {
        let indent = "  ".repeat(depth);
        choices.push((Some(group.id), format!("{}{}", indent, group.name)));
    }
    choices
}
/// Whether a Jump Host dropdown position names a saved connection rather than
/// "(None)" (index 0 of every Jump Host dropdown) or no selection.
#[must_use]
pub const fn names_jump_host(selected: u32) -> bool {
    selected != 0 && selected != gtk4::INVALID_LIST_POSITION
}

/// Editor for an ordered list of fallback jump hosts.
///
/// Shared by the connection and group editors, which store the same list.
#[derive(Clone)]
pub struct FallbackJumpHostsEditor {
    inner: std::rc::Rc<FallbackJumpHostsInner>,
}

struct FallbackJumpHostsInner {
    expander: adw::ExpanderRow,
    add_row: adw::ActionRow,
    add_dropdown: DropDown,
    add_button: Button,
    /// Every saved connection that can act as a gateway, as `(id, label)`.
    options: std::cell::RefCell<Vec<(uuid::Uuid, String)>>,
    /// The connection being edited, which cannot be its own gateway.
    owner: std::cell::Cell<Option<uuid::Uuid>>,
    selected: std::cell::RefCell<Vec<uuid::Uuid>>,
    /// What each entry of `add_dropdown` adds, parallel to its model.
    addable: std::cell::RefCell<Vec<uuid::Uuid>>,
    rows: std::cell::RefCell<Vec<FallbackRow>>,
}

/// One listed fallback jump host and its buttons.
struct FallbackRow {
    row: adw::ActionRow,
    up: Button,
    down: Button,
    remove: Button,
}

impl FallbackRow {
    fn button(&self, action: RowAction) -> &Button {
        match action {
            RowAction::Up => &self.up,
            RowAction::Down => &self.down,
            RowAction::Remove => &self.remove,
        }
    }
}

/// A row button's action.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RowAction {
    Up,
    Down,
    Remove,
}

/// The edit a rebuild follows, which decides where keyboard focus goes.
///
/// A rebuild replaces every row, so the focused button is destroyed (or, for
/// Add, unparented) and the next Tab would start at the top of the dialog.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Refocus {
    /// The list was loaded, not edited: leave focus where it is.
    Keep,
    /// `action` was clicked on the row that was at `index`.
    Row { index: usize, action: RowAction },
    /// An entry was added.
    Added,
}

/// The widget that receives focus after a rebuild.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FocusTarget {
    Unchanged,
    Button { index: usize, action: RowAction },
    AddDropdown,
}

impl Refocus {
    /// Where focus goes in the rebuilt list of `len` entries; `can_add` is
    /// whether the Add row is still sensitive.
    fn target(self, len: usize, can_add: bool) -> FocusTarget {
        let fallback = if can_add {
            FocusTarget::AddDropdown
        } else {
            FocusTarget::Unchanged
        };
        let Some(last) = len.checked_sub(1) else {
            return match self {
                Self::Keep => FocusTarget::Unchanged,
                _ => fallback,
            };
        };
        match self {
            Self::Keep => FocusTarget::Unchanged,
            Self::Added if can_add => FocusTarget::AddDropdown,
            // Nothing left to add: stay on the entry just added.
            Self::Added => FocusTarget::Button {
                index: last,
                action: RowAction::Remove,
            },
            // The next entry slides into place, so Remove can be pressed again.
            Self::Row {
                index,
                action: RowAction::Remove,
            } => FocusTarget::Button {
                index: index.min(last),
                action: RowAction::Remove,
            },
            // Follow the moved entry. At the top or bottom the arrow just used
            // is insensitive, so take the other one; a single entry has neither.
            Self::Row { index, action } => {
                let at = if action == RowAction::Up {
                    index.saturating_sub(1)
                } else {
                    index + 1
                }
                .min(last);
                let can_go = |action| match action {
                    RowAction::Up => at > 0,
                    RowAction::Down => at < last,
                    RowAction::Remove => true,
                };
                let other = if action == RowAction::Up {
                    RowAction::Down
                } else {
                    RowAction::Up
                };
                let action = [action, other, RowAction::Remove]
                    .into_iter()
                    .find(|action| can_go(*action))
                    .unwrap_or(RowAction::Remove);
                FocusTarget::Button { index: at, action }
            }
        }
    }
}

/// Applies `action` to entry `id` wherever it is now, and returns the
/// position it had before, or `None` when it is no longer in the list.
///
/// A move at the top or bottom leaves the list as it is.
fn apply_row_action(
    selected: &mut Vec<uuid::Uuid>,
    id: uuid::Uuid,
    action: RowAction,
) -> Option<usize> {
    let index = selected.iter().position(|entry| *entry == id)?;
    let other = match action {
        RowAction::Up => index.checked_sub(1),
        RowAction::Down => Some(index + 1).filter(|other| *other < selected.len()),
        RowAction::Remove => {
            selected.remove(index);
            return Some(index);
        }
    };
    if let Some(other) = other {
        selected.swap(index, other);
    }
    Some(index)
}

impl FallbackJumpHostsEditor {
    /// Creates an empty editor.
    #[must_use]
    pub fn new() -> Self {
        let expander = adw::ExpanderRow::builder()
            .title(i18n("Fallback Jump Hosts"))
            .subtitle(i18n("Tried in order when the Jump Host is unreachable"))
            .build();

        let add_dropdown = DropDown::builder().valign(gtk4::Align::Center).build();
        enable_string_search(&add_dropdown);
        add_dropdown.set_size_request(140, -1);
        add_dropdown.update_property(&[gtk4::accessible::Property::Label(&i18n(
            "Fallback Jump Host to Add",
        ))]);
        let add_label = i18n("Add Fallback Jump Host");
        let add_button = Button::builder()
            .icon_name("list-add-symbolic")
            .tooltip_text(&add_label)
            .valign(gtk4::Align::Center)
            .css_classes(["flat"])
            .build();
        add_button.update_property(&[gtk4::accessible::Property::Label(&add_label)]);
        let add_row = adw::ActionRow::builder().title(&add_label).build();
        add_row.add_suffix(&add_dropdown);
        add_row.add_suffix(&add_button);

        let editor = Self {
            inner: std::rc::Rc::new(FallbackJumpHostsInner {
                expander,
                add_row,
                add_dropdown,
                add_button,
                options: std::cell::RefCell::default(),
                owner: std::cell::Cell::default(),
                selected: std::cell::RefCell::default(),
                addable: std::cell::RefCell::default(),
                rows: std::cell::RefCell::default(),
            }),
        };
        let weak = std::rc::Rc::downgrade(&editor.inner);
        editor.inner.add_button.connect_clicked(move |_| {
            let Some(inner) = weak.upgrade() else { return };
            let index = inner.add_dropdown.selected() as usize;
            let chosen = inner.addable.borrow().get(index).copied();
            if let Some(id) = chosen {
                inner.selected.borrow_mut().push(id);
                FallbackJumpHostsInner::rebuild(&inner, Refocus::Added);
            }
        });
        FallbackJumpHostsInner::rebuild(&editor.inner, Refocus::Keep);
        editor
    }

    /// The row to place in a preferences group or another expander.
    #[must_use]
    pub fn widget(&self) -> &adw::ExpanderRow {
        &self.inner.expander
    }

    /// Sets the connections that can be picked, as `(id, label)`.
    pub fn set_options(&self, options: Vec<(uuid::Uuid, String)>) {
        *self.inner.options.borrow_mut() = options;
        FallbackJumpHostsInner::rebuild(&self.inner, Refocus::Keep);
    }

    /// Loads the stored list; `owner` is the connection being edited, if any.
    pub fn set_value(&self, owner: Option<uuid::Uuid>, selected: &[uuid::Uuid]) {
        self.inner.owner.set(owner);
        *self.inner.selected.borrow_mut() = selected.to_vec();
        FallbackJumpHostsInner::rebuild(&self.inner, Refocus::Keep);
    }

    /// Returns the list in failover order.
    #[must_use]
    pub fn value(&self) -> Vec<uuid::Uuid> {
        self.inner.selected.borrow().clone()
    }
}

impl Default for FallbackJumpHostsEditor {
    fn default() -> Self {
        Self::new()
    }
}

impl FallbackJumpHostsInner {
    fn label_of(&self, id: uuid::Uuid) -> String {
        self.options
            .borrow()
            .iter()
            .find(|(option, _)| *option == id)
            .map_or_else(|| i18n("(unknown connection)"), |(_, label)| label.clone())
    }

    fn rebuild(this: &std::rc::Rc<Self>, refocus: Refocus) {
        for entry in this.rows.borrow_mut().drain(..) {
            this.expander.remove(&entry.row);
        }
        // The first rebuild (from `new`) runs before the add row was ever added.
        // `adw_expander_row_remove` on an unparented child matches its lazily
        // created, still-NULL prefix box and calls `gtk_box_remove(NULL, …)`:
        // three Gtk-CRITICALs on every editor dialog that builds this widget.
        if this.add_row.parent().is_some() {
            this.expander.remove(&this.add_row);
        }

        let selected = this.selected.borrow().clone();
        for (index, id) in selected.iter().enumerate() {
            let label = this.label_of(*id);
            let row = adw::ActionRow::builder()
                .title(&label)
                .use_markup(false)
                .build();
            // The tooltip sits next to the host's name; a screen reader that
            // lands on the button hears only the accessible label, so it
            // names the host.
            let up = Self::row_button(
                this,
                "go-up-symbolic",
                &i18n("Move Up"),
                &i18n_f("Move {} up", &[&label]),
                *id,
                RowAction::Up,
            );
            up.set_sensitive(index > 0);
            let down = Self::row_button(
                this,
                "go-down-symbolic",
                &i18n("Move Down"),
                &i18n_f("Move {} down", &[&label]),
                *id,
                RowAction::Down,
            );
            down.set_sensitive(index + 1 < selected.len());
            let remove = Self::row_button(
                this,
                "list-remove-symbolic",
                &i18n("Remove"),
                &i18n_f("Remove {}", &[&label]),
                *id,
                RowAction::Remove,
            );
            row.add_suffix(&up);
            row.add_suffix(&down);
            row.add_suffix(&remove);
            this.expander.add_row(&row);
            this.rows.borrow_mut().push(FallbackRow {
                row,
                up,
                down,
                remove,
            });
        }

        let addable: Vec<(uuid::Uuid, String)> = this
            .options
            .borrow()
            .iter()
            .filter(|(id, _)| !selected.contains(id) && this.owner.get() != Some(*id))
            .cloned()
            .collect();
        let labels: Vec<&str> = addable.iter().map(|(_, label)| label.as_str()).collect();
        this.add_dropdown.set_model(Some(&StringList::new(&labels)));
        this.add_row.set_sensitive(!addable.is_empty());
        *this.addable.borrow_mut() = addable.into_iter().map(|(id, _)| id).collect();
        this.expander.add_row(&this.add_row);

        match refocus.target(selected.len(), this.add_row.is_sensitive()) {
            FocusTarget::Unchanged => {}
            FocusTarget::AddDropdown => {
                this.add_dropdown.grab_focus();
            }
            FocusTarget::Button { index, action } => {
                if let Some(entry) = this.rows.borrow().get(index) {
                    entry.button(action).grab_focus();
                }
            }
        }
    }

    /// Builds a button that applies `action` to entry `id`.
    fn row_button(
        this: &std::rc::Rc<Self>,
        icon: &str,
        tooltip: &str,
        accessible_label: &str,
        id: uuid::Uuid,
        action: RowAction,
    ) -> Button {
        let button = Button::builder()
            .icon_name(icon)
            .tooltip_text(tooltip)
            .valign(gtk4::Align::Center)
            .css_classes(["flat"])
            .build();
        button.update_property(&[gtk4::accessible::Property::Label(accessible_label)]);
        let weak = std::rc::Rc::downgrade(this);
        button.connect_clicked(move |_| {
            let Some(inner) = weak.upgrade() else { return };
            // A second click can land before the idle rebuild. The button
            // names its entry, not a position, so it still acts on that entry.
            let applied = apply_row_action(&mut inner.selected.borrow_mut(), id, action);
            let Some(index) = applied else { return };
            // Later than this click: rebuilding removes the button being clicked.
            let refocus = Refocus::Row { index, action };
            gtk4::glib::idle_add_local_once(move || Self::rebuild(&inner, refocus));
        });
        button
    }
}

/// Common label strings used across dialogs
pub mod labels {
    use crate::i18n::i18n;

    /// Label for root group in group dropdown
    pub fn root_group() -> String {
        i18n("(Root)")
    }

    /// Label for no selection in dropdowns
    pub fn none_label() -> String {
        i18n("(None)")
    }

    /// Label when no SSH keys are loaded from agent
    pub fn no_keys_loaded() -> String {
        i18n("(No keys loaded)")
    }
}

/// Builder for creating `adw::ActionRow` with a `CheckButton` suffix.
///
/// # i18n
///
/// `title` and `subtitle` are shown **verbatim**, as for [`EntryRowBuilder`]:
/// wrap them in `i18n()` / `i18n_f()` at the call site so `xgettext` extracts
/// the literal.
///
/// # Example
/// ```ignore
/// let (row, checkbox) = CheckboxRowBuilder::new(i18n("Enable Feature"))
///     .subtitle(i18n("Description of the feature"))
///     .active(true)
///     .build();
/// group.add(&row);
/// ```
#[derive(Default)]
pub struct CheckboxRowBuilder {
    title: String,
    subtitle: Option<String>,
    active: bool,
}

impl CheckboxRowBuilder {
    /// Creates a new builder with the given **already-translated** title.
    #[must_use]
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            subtitle: None,
            active: false,
        }
    }

    /// Sets the **already-translated** subtitle (description) for the row.
    #[must_use]
    pub fn subtitle(mut self, subtitle: impl Into<String>) -> Self {
        self.subtitle = Some(subtitle.into());
        self
    }

    /// Sets the initial active state of the checkbox.
    #[must_use]
    pub fn active(mut self, active: bool) -> Self {
        self.active = active;
        self
    }

    /// Builds the `ActionRow` and `CheckButton`.
    ///
    /// Returns a tuple of (row, checkbox) for adding to a preferences group
    /// and connecting signals.
    #[must_use]
    pub fn build(self) -> (adw::ActionRow, CheckButton) {
        let checkbox = CheckButton::new();
        checkbox.set_active(self.active);

        let mut row_builder = adw::ActionRow::builder()
            .title(&self.title)
            .activatable_widget(&checkbox);

        if let Some(subtitle) = &self.subtitle {
            row_builder = row_builder.subtitle(subtitle);
        }

        let row = row_builder.build();
        row.add_suffix(&checkbox);

        (row, checkbox)
    }
}

/// Builder for creating `adw::ActionRow` with an `Entry` suffix.
///
/// # i18n
///
/// `title`, `subtitle` and `placeholder` are passed through to the widget
/// **verbatim** — callers MUST wrap user-facing strings in `i18n()` /
/// `i18n_f()` at the call site so `xgettext` extracts them into the POT.
///
/// # Example
/// ```ignore
/// let (row, entry) = EntryRowBuilder::new(&i18n("Hostname"))
///     .subtitle(&i18n("Server address"))
///     .placeholder(&i18n("example.com"))
///     .build();
/// group.add(&row);
/// ```
#[derive(Default)]
pub struct EntryRowBuilder {
    title: String,
    subtitle: Option<String>,
    placeholder: Option<String>,
    text: Option<String>,
}

impl EntryRowBuilder {
    /// Creates a new builder with the given **already-translated** title.
    ///
    /// Pass `&i18n("...")` so `xgettext` picks up the literal.
    #[must_use]
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            subtitle: None,
            placeholder: None,
            text: None,
        }
    }

    /// Sets the **already-translated** subtitle (description) for the row.
    #[must_use]
    pub fn subtitle(mut self, subtitle: impl Into<String>) -> Self {
        self.subtitle = Some(subtitle.into());
        self
    }

    /// Sets the **already-translated** placeholder text for the entry.
    #[must_use]
    pub fn placeholder(mut self, placeholder: impl Into<String>) -> Self {
        self.placeholder = Some(placeholder.into());
        self
    }

    /// Sets the initial text value (raw, not translated).
    #[must_use]
    pub fn text(mut self, text: impl Into<String>) -> Self {
        self.text = Some(text.into());
        self
    }

    /// Builds the `ActionRow` and `Entry`.
    ///
    /// Returns a tuple of (row, entry) for adding to a preferences group
    /// and connecting signals.
    #[must_use]
    pub fn build(self) -> (adw::ActionRow, Entry) {
        let mut entry_builder = Entry::builder().hexpand(true).valign(gtk4::Align::Center);

        if let Some(placeholder) = &self.placeholder {
            entry_builder = entry_builder.placeholder_text(placeholder);
        }

        let entry = entry_builder.build();

        if let Some(text) = &self.text {
            entry.set_text(text);
        }

        // title / subtitle are expected to be already translated by the caller
        // (see struct doc comment).
        let mut row_builder = adw::ActionRow::builder().title(&self.title);

        if let Some(subtitle) = &self.subtitle {
            row_builder = row_builder.subtitle(subtitle);
        }

        let row = row_builder.build();
        row.add_suffix(&entry);

        (row, entry)
    }
}

/// Builder for creating `adw::ActionRow` with a `SpinButton` suffix.
///
/// # i18n
///
/// `title` and `subtitle` are shown **verbatim**, as for [`EntryRowBuilder`]:
/// wrap them in `i18n()` / `i18n_f()` at the call site so `xgettext` extracts
/// the literal.
///
/// # Example
/// ```ignore
/// let (row, spin) = SpinRowBuilder::new(i18n("Port"))
///     .subtitle(i18n("Connection port"))
///     .range(1.0, 65535.0)
///     .value(22.0)
///     .build();
/// group.add(&row);
/// ```
#[derive(Default)]
pub struct SpinRowBuilder {
    title: String,
    subtitle: Option<String>,
    min: f64,
    max: f64,
    step: f64,
    value: f64,
    digits: u32,
}

impl SpinRowBuilder {
    /// Creates a new builder with the given **already-translated** title.
    #[must_use]
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            subtitle: None,
            min: 0.0,
            max: 100.0,
            step: 1.0,
            value: 0.0,
            digits: 0,
        }
    }

    /// Sets the **already-translated** subtitle (description) for the row.
    #[must_use]
    pub fn subtitle(mut self, subtitle: impl Into<String>) -> Self {
        self.subtitle = Some(subtitle.into());
        self
    }

    /// Sets the range (min, max) for the spin button.
    #[must_use]
    pub fn range(mut self, min: f64, max: f64) -> Self {
        self.min = min;
        self.max = max;
        self
    }

    /// Sets the step increment.
    #[must_use]
    pub fn step(mut self, step: f64) -> Self {
        self.step = step;
        self
    }

    /// Sets the initial value.
    #[must_use]
    pub fn value(mut self, value: f64) -> Self {
        self.value = value;
        self
    }

    /// Sets the number of decimal digits to display.
    #[must_use]
    pub fn digits(mut self, digits: u32) -> Self {
        self.digits = digits;
        self
    }

    /// Builds the `ActionRow` and `SpinButton`.
    ///
    /// Returns a tuple of (row, spin_button) for adding to a preferences group
    /// and connecting signals.
    #[must_use]
    pub fn build(self) -> (adw::ActionRow, SpinButton) {
        let adjustment =
            gtk4::Adjustment::new(self.value, self.min, self.max, self.step, 10.0, 0.0);

        let spin = SpinButton::builder()
            .adjustment(&adjustment)
            .digits(self.digits)
            .valign(gtk4::Align::Center)
            .build();

        let mut row_builder = adw::ActionRow::builder().title(&self.title);

        if let Some(subtitle) = &self.subtitle {
            row_builder = row_builder.subtitle(subtitle);
        }

        let row = row_builder.build();
        row.add_suffix(&spin);

        (row, spin)
    }
}

/// Makes a `GtkFlowBox` a layout container only.
///
/// Its children are columns, groups or buttons, not items to pick, but
/// GtkFlowBox styles each child as one: a grey background under the pointer and
/// a focus stop of its own. Hover
/// is to be decoration of something that reacts (GNOME HIG), and these children
/// do not, so the `layout-only` class (`assets/style.css`) drops the highlight
/// and the children leave the focus chain to the widgets inside them.
///
/// Call it after the children are inserted.
pub fn make_flow_box_layout_only(flow_box: &gtk4::FlowBox) {
    flow_box.add_css_class("layout-only");
    let mut child = flow_box.first_child();
    while let Some(widget) = child {
        widget.set_focusable(false);
        child = widget.next_sibling();
    }
}

/// Makes a `StringList`-backed [`DropDown`] type-to-search actually work.
///
/// `DropDown::set_enable_search(true)` shows a search entry, but it filters on
/// nothing unless the dropdown has an expression that yields the string to match
/// against. A dropdown created with `Expression::NONE` therefore shows a dead
/// search box (the jump-host pickers had exactly this bug). This installs a
/// property expression reading the `string` of each `StringObject` and turns
/// search on, so typing filters a long connection list to the matching entries.
///
/// Matching is case-insensitive **substring**, not GTK's default prefix: group
/// pickers list full paths (`Import/Dev/AimSmarter/RubyStudio`), and a prefix
/// match never finds `RubyStudio` there.
///
/// Call it on any dropdown whose model is a [`StringList`] and whose list can
/// grow long — the jump-host / tunnel pickers, where a user may have hundreds of
/// connections, and every group picker.
pub fn enable_string_search(dropdown: &DropDown) {
    dropdown.set_expression(Some(string_object_expression()));
    dropdown.set_enable_search(true);
    // `search-match-mode` is GTK 4.12; the crate's floor is `v4_14`.
    dropdown.set_search_match_mode(gtk4::StringFilterMatchMode::Substring);
}
/// [`enable_string_search`] for a `StringList`-backed [`adw::ComboRow`].
///
/// A ComboRow needs the same expression before `set_enable_search` filters
/// anything. Substring matching needs `ComboRow::set_search_match_mode`,
/// which is libadwaita 1.6, so it is behind `adw-1-6`.
// ponytail: a baseline (libadwaita 1.5) build keeps the ComboRow's prefix
// match, so an indented `└ name` label is not found by typing `name`; drop the
// cfg when `adw-1-6` is retired.
pub fn enable_combo_row_search(row: &adw::ComboRow) {
    row.set_expression(Some(string_object_expression()));
    row.set_enable_search(true);
    #[cfg(feature = "adw-1-6")]
    row.set_search_match_mode(gtk4::StringFilterMatchMode::Substring);
}
/// Expression reading the `string` property of each `StringObject`.
fn string_object_expression() -> gtk4::PropertyExpression {
    gtk4::PropertyExpression::new(
        gtk4::StringObject::static_type(),
        None::<gtk4::Expression>,
        "string",
    )
}

/// Builder for creating `adw::ActionRow` with a `DropDown` suffix.
///
/// # i18n
///
/// `title`, `subtitle` and the items are shown **verbatim**, as for
/// [`EntryRowBuilder`]: wrap user-facing text in `i18n()` / `i18n_f()` at the
/// call site so `xgettext` extracts the literal.
///
/// # Example
/// ```ignore
/// let (row, dropdown) = DropdownRowBuilder::new(i18n("Protocol"))
///     .subtitle(i18n("Connection protocol"))
///     .items(&["SSH", "RDP", "VNC"])
///     .selected(0)
///     .build();
/// group.add(&row);
/// ```
#[derive(Default)]
pub struct DropdownRowBuilder {
    title: String,
    subtitle: Option<String>,
    items: Vec<String>,
    selected: u32,
}

impl DropdownRowBuilder {
    /// Creates a new builder with the given **already-translated** title.
    #[must_use]
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            subtitle: None,
            items: Vec::new(),
            selected: 0,
        }
    }

    /// Sets the **already-translated** subtitle (description) for the row.
    #[must_use]
    pub fn subtitle(mut self, subtitle: impl Into<String>) -> Self {
        self.subtitle = Some(subtitle.into());
        self
    }

    /// Sets the dropdown items.
    #[must_use]
    pub fn items(mut self, items: &[&str]) -> Self {
        self.items = items.iter().map(|s| (*s).to_string()).collect();
        self
    }

    /// Sets the initially selected item index.
    #[must_use]
    pub fn selected(mut self, index: u32) -> Self {
        self.selected = index;
        self
    }

    /// Builds the `ActionRow` and `DropDown`.
    ///
    /// Returns a tuple of (row, dropdown) for adding to a preferences group
    /// and connecting signals.
    #[must_use]
    pub fn build(self) -> (adw::ActionRow, DropDown) {
        let items_refs: Vec<&str> = self.items.iter().map(String::as_str).collect();
        let string_list = StringList::new(&items_refs);
        let dropdown = DropDown::new(Some(string_list), gtk4::Expression::NONE);
        dropdown.set_selected(self.selected);

        let mut row_builder = adw::ActionRow::builder().title(&self.title);

        if let Some(subtitle) = &self.subtitle {
            row_builder = row_builder.subtitle(subtitle);
        }

        let row = row_builder.build();
        row.add_suffix(&dropdown);

        (row, dropdown)
    }
}

/// Builder for creating `adw::SwitchRow`.
///
/// # i18n
///
/// `title` and `subtitle` are shown **verbatim**, as for [`EntryRowBuilder`]:
/// wrap them in `i18n()` / `i18n_f()` at the call site so `xgettext` extracts
/// the literal.
///
/// # Example
/// ```ignore
/// let switch_row = SwitchRowBuilder::new(i18n("Enable Feature"))
///     .subtitle(i18n("Description of the feature"))
///     .active(true)
///     .build();
/// group.add(&switch_row);
/// ```
#[derive(Default)]
pub struct SwitchRowBuilder {
    title: String,
    subtitle: Option<String>,
    active: bool,
}

impl SwitchRowBuilder {
    /// Creates a new builder with the given **already-translated** title.
    #[must_use]
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            subtitle: None,
            active: false,
        }
    }

    /// Sets the **already-translated** subtitle (description) for the row.
    #[must_use]
    pub fn subtitle(mut self, subtitle: impl Into<String>) -> Self {
        self.subtitle = Some(subtitle.into());
        self
    }

    /// Sets the initial active state of the switch.
    #[must_use]
    pub fn active(mut self, active: bool) -> Self {
        self.active = active;
        self
    }

    /// Builds the `SwitchRow`.
    ///
    /// Returns the switch row for adding to a preferences group.
    #[must_use]
    pub fn build(self) -> adw::SwitchRow {
        let mut builder = adw::SwitchRow::builder()
            .title(&self.title)
            .active(self.active);

        if let Some(subtitle) = &self.subtitle {
            builder = builder.subtitle(subtitle);
        }

        builder.build()
    }
}

/// Marks `field` invalid or valid, for the eye and for assistive technology.
///
/// The red outline alone tells a screen reader nothing, and the HIG asks
/// that no information be carried by colour only, so the accessible
/// `invalid` state follows the `error` style class. Shared by the highlight
/// rule editors and the RDP connection editor's KDC Address.
pub fn set_invalid(field: &impl IsA<gtk4::Widget>, invalid: bool) {
    let widget = field.upcast_ref::<gtk4::Widget>();
    if invalid {
        widget.add_css_class("error");
        widget.update_state(&[gtk4::accessible::State::Invalid(
            gtk4::AccessibleInvalidState::True,
        )]);
    } else {
        widget.remove_css_class("error");
        widget.reset_state(gtk4::AccessibleState::Invalid);
    }
}

/// Shared text and field feedback for the two highlight rule editors.
///
/// The global editor in Settings and the per-connection one in the connection
/// editor used to accept anything silently: an invalid pattern or colour was
/// stored and then drew nothing, with no sign of why (issue #343). Both now
/// mark such a field with the `error` style class. The value itself is still
/// stored as typed, so nothing is lost mid-edit.
pub mod highlight_fields {
    use gtk4::prelude::*;

    use super::set_invalid;
    use crate::i18n::i18n;

    /// Label of the underline (foreground) colour field.
    ///
    /// The overlay cannot recolour the terminal's glyphs, so the foreground
    /// colour is drawn as an underline. It used to be labelled "Text colour",
    /// which promised something the terminal never did (issue #343).
    #[must_use]
    pub fn underline_colour_label() -> String {
        i18n("Underline colour (#RRGGBB)")
    }

    /// Label of the background colour field.
    #[must_use]
    pub fn background_colour_label() -> String {
        i18n("Background colour (#RRGGBB)")
    }

    /// Tooltip of the underline (foreground) colour field.
    #[must_use]
    pub fn underline_colour_tooltip() -> String {
        i18n(
            "Hexadecimal colour such as #00AAFF, drawn as an underline under the match. Leave empty for none. To recolour the text itself, give the connection an Output Filter such as ChromaTerm.",
        )
    }

    /// Tooltip of the background colour field.
    #[must_use]
    pub fn background_colour_tooltip() -> String {
        i18n("Hexadecimal colour such as #402020. Leave empty for no background.")
    }

    /// Marks a colour field invalid unless its text is empty or `#RRGGBB`.
    pub fn show_colour_validity(field: &impl IsA<gtk4::Widget>, text: &str) {
        set_invalid(field, !rustconn_core::highlight::is_valid_color_input(text));
    }

    /// Marks a pattern field invalid when its text is not a regular expression.
    ///
    /// An invalid pattern's tooltip becomes the regex engine's own message,
    /// which names the problem; a valid one gets `tooltip` back.
    pub fn show_pattern_validity(field: &impl IsA<gtk4::Widget>, text: &str, tooltip: &str) {
        match rustconn_core::highlight::validate_pattern(text) {
            Ok(()) => {
                set_invalid(field, false);
                field.set_tooltip_text(Some(tooltip));
            }
            Err(error) => {
                set_invalid(field, true);
                field.set_tooltip_text(Some(&error.to_string()));
            }
        }
    }

    #[cfg(test)]
    mod tests {
        /// The style class and the accessible state are set and cleared
        /// together; a field corrected by the user must lose both.
        #[test]
        #[ignore = "initialises GTK: needs a display and its own process; run alone with `cargo test -p rustconn --bin rustconn -- --ignored --exact <this test path>`"]
        fn an_invalid_colour_is_flagged_and_a_corrected_one_is_cleared() {
            use gtk4::prelude::*;

            if gtk4::init().is_err() {
                return;
            }
            let entry = gtk4::Entry::new();
            super::show_colour_validity(&entry, "#0а0ff");
            assert!(entry.has_css_class("error"));
            super::show_colour_validity(&entry, "#00AAFF");
            assert!(!entry.has_css_class("error"));
            super::show_colour_validity(&entry, "");
            assert!(
                !entry.has_css_class("error"),
                "an empty field means no colour"
            );
        }
    }
}

/// Opens the "Select KeePass Database" file chooser over the window of
/// `anchor` and passes the chosen local `.kdbx` path to `on_pick` (issue #411).
///
/// Shared by the connection editor and the group editor, through the backend
/// choice, so both pick a database file the same way.
pub fn choose_kdbx_file(
    anchor: &impl IsA<gtk4::Widget>,
    on_pick: impl Fn(std::path::PathBuf) + 'static,
) {
    let filter = gtk4::FileFilter::new();
    filter.add_pattern("*.kdbx");
    filter.set_name(Some(&i18n("KeePass Database (*.kdbx)")));
    let filters = gtk4::gio::ListStore::new::<gtk4::FileFilter>();
    filters.append(&filter);
    let dialog = gtk4::FileDialog::builder()
        .title(i18n("Select KeePass Database"))
        .modal(true)
        .filters(&filters)
        .default_filter(&filter)
        .build();
    let Some(window) = anchor
        .root()
        .and_then(|r| r.downcast::<gtk4::Window>().ok())
    else {
        tracing::warn!("KeePass database picker: anchor has no window root");
        return;
    };
    dialog.open(
        Some(&window),
        gtk4::gio::Cancellable::NONE,
        move |result| match result {
            Ok(file) => {
                if let Some(path) = file.path() {
                    on_pick(path);
                } else {
                    tracing::warn!("KeePass database picker: chosen file has no local path");
                }
            }
            Err(e) => tracing::debug!(error = %e, "KeePass database picker closed"),
        },
    );
}

/// Marker function for xgettext to discover dialog header button labels.
/// These strings are used indirectly via `dialog_header()` and would otherwise
/// be invisible to the POT extraction tool.
///
/// This function is never called at runtime.
fn _i18n_markers() {
    // Button labels used in dialog_header() across the codebase
    i18n("Close");
    i18n("Save");
    i18n("Create");
    i18n("Export");
    i18n("Import");
    i18n("Copy");
    i18n("Connect");
    i18n("Send");
    i18n("Use Template");
    i18n("Done");
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Scrolling a page moves the scrollbar `Range` on the scroller's own
    /// adjustment; that must not look like an edit (D1-07 discard prompt).
    #[test]
    #[ignore = "initialises GTK: needs a display and its own process; run with xvfb-run -a scripts/run-ignored-gui-tests.sh"]
    fn scrolling_alone_does_not_change_the_tree_signature() {
        if gtk4::init().is_err() {
            return;
        }
        let tall = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        for _ in 0..40 {
            tall.append(&gtk4::Entry::new());
        }
        let scroller = gtk4::ScrolledWindow::builder().child(&tall).build();
        let window = gtk4::Window::new();
        window.set_default_size(300, 200);
        window.set_child(Some(&scroller));
        window.present();
        for _ in 0..50 {
            gtk4::glib::MainContext::default().iteration(false);
        }
        let adjustment = scroller.vadjustment();
        assert!(
            adjustment.upper() > adjustment.page_size(),
            "nothing to scroll"
        );
        let before = widget_tree_signature(&scroller);
        adjustment.set_value(adjustment.upper() - adjustment.page_size());
        assert!(adjustment.value() > 0.0, "the page did not scroll");
        assert_eq!(widget_tree_signature(&scroller), before);
        // A real edit is still seen.
        let first = tall.first_child().and_downcast::<gtk4::Entry>().unwrap();
        first.set_text("edited");
        assert_ne!(widget_tree_signature(&scroller), before);
    }

    /// A colour chosen in the colour dialog is an edit even when nothing else
    /// in the form changed (group Terminal Theme).
    #[test]
    #[ignore = "initialises GTK: needs a display and its own process; run with xvfb-run -a scripts/run-ignored-gui-tests.sh"]
    fn a_colour_only_change_changes_the_tree_signature() {
        if gtk4::init().is_err() {
            return;
        }
        let button = gtk4::ColorDialogButton::new(Some(gtk4::ColorDialog::new()));
        button.set_rgba(&gtk4::gdk::RGBA::new(0.0, 0.0, 0.0, 1.0));
        let holder = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        holder.append(&button);
        let before = widget_tree_signature(&holder);
        button.set_rgba(&gtk4::gdk::RGBA::new(1.0, 0.0, 0.0, 1.0));
        assert_ne!(widget_tree_signature(&holder), before);
    }

    #[test]
    #[ignore = "initialises GTK: needs a display and its own process; run with xvfb-run -a scripts/run-ignored-gui-tests.sh"]
    fn escape_in_the_search_closes_the_dialog() {
        if adw::init().is_err() {
            return;
        }
        let search = gtk4::SearchEntry::new();
        close_dialog_on_escape(&search);
        let dialog = adw::Dialog::builder().child(&search).build();
        let closed = std::rc::Rc::new(std::cell::Cell::new(false));
        let seen = std::rc::Rc::clone(&closed);
        dialog.connect_closed(move |_| seen.set(true));
        let window = adw::Window::new();
        window.present();
        dialog.present(Some(&window));

        let wait_for = |done: &dyn Fn() -> bool| {
            let start = std::time::Instant::now();
            while !done() && start.elapsed() < std::time::Duration::from_secs(5) {
                gtk4::glib::MainContext::default().iteration(false);
            }
        };
        wait_for(&|| search.is_mapped());
        assert!(search.is_mapped(), "the dialog never opened");

        // What GtkSearchEntry emits for the Escape key.
        search.emit_stop_search();
        wait_for(&|| closed.get());
        assert!(closed.get(), "the dialog stayed open");
    }

    #[test]
    fn signature_digest_tells_equal_from_different() {
        let digest = |s: &str| signature_digest(Some(s.to_owned()));
        assert_eq!(digest("a"), digest("a"));
        assert_ne!(digest("a"), digest("b"));
        assert_eq!(signature_digest(None), None);
    }

    #[test]
    fn close_button_side_follows_layout() {
        assert_eq!(
            close_button_on_start("appmenu:minimize,maximize,close"),
            Some(false)
        );
        assert_eq!(close_button_on_start(":close"), Some(false));
        assert_eq!(close_button_on_start("close:"), Some(true));
        assert_eq!(close_button_on_start("close,minimize:menu"), Some(true));
        assert_eq!(close_button_on_start("icon:minimize"), None);
        assert_eq!(close_button_on_start(""), None);
        assert_eq!(close_button_on_start("close"), Some(true));
    }

    #[test]
    fn test_labels_functions() {
        // Labels return non-empty strings (actual content depends on locale)
        assert_ne!(labels::root_group(), "");
        assert_ne!(labels::none_label(), "");
        assert_ne!(labels::no_keys_loaded(), "");
    }

    fn button(index: usize, action: RowAction) -> FocusTarget {
        FocusTarget::Button { index, action }
    }

    fn row(index: usize, action: RowAction) -> Refocus {
        Refocus::Row { index, action }
    }

    #[test]
    fn loading_the_list_leaves_focus_alone() {
        assert_eq!(Refocus::Keep.target(3, true), FocusTarget::Unchanged);
        assert_eq!(Refocus::Keep.target(0, true), FocusTarget::Unchanged);
    }

    #[test]
    fn a_moved_entry_keeps_focus_on_its_arrow() {
        // Entry 2 of 3 moved up to 1: Move Up is still usable there.
        assert_eq!(
            row(2, RowAction::Up).target(3, true),
            button(1, RowAction::Up)
        );
        // Entry 1 moved up to the top, where Move Up is insensitive.
        assert_eq!(
            row(1, RowAction::Up).target(3, true),
            button(0, RowAction::Down)
        );
        assert_eq!(
            row(0, RowAction::Down).target(3, true),
            button(1, RowAction::Down)
        );
        // Entry 1 moved down to the bottom, where Move Down is insensitive.
        assert_eq!(
            row(1, RowAction::Down).target(3, true),
            button(2, RowAction::Up)
        );
    }

    #[test]
    fn removing_an_entry_focuses_the_one_that_takes_its_place() {
        assert_eq!(
            row(0, RowAction::Remove).target(2, true),
            button(0, RowAction::Remove)
        );
        // The last entry went: the new last one takes focus.
        assert_eq!(
            row(2, RowAction::Remove).target(2, true),
            button(1, RowAction::Remove)
        );
        // The list is empty: focus goes to the Add dropdown.
        assert_eq!(
            row(0, RowAction::Remove).target(0, true),
            FocusTarget::AddDropdown
        );
        assert_eq!(
            row(0, RowAction::Remove).target(0, false),
            FocusTarget::Unchanged
        );
    }

    #[test]
    fn adding_an_entry_returns_to_the_add_dropdown() {
        assert_eq!(Refocus::Added.target(2, true), FocusTarget::AddDropdown);
        // Nothing is left to add, so the dropdown is insensitive.
        assert_eq!(
            Refocus::Added.target(2, false),
            button(1, RowAction::Remove)
        );
    }

    #[test]
    fn a_stale_click_never_points_past_the_list() {
        assert_eq!(
            row(5, RowAction::Down).target(2, true),
            button(1, RowAction::Up)
        );
        assert_eq!(
            row(5, RowAction::Remove).target(2, true),
            button(1, RowAction::Remove)
        );
    }

    fn ids(count: u128) -> Vec<uuid::Uuid> {
        (1..=count).map(uuid::Uuid::from_u128).collect()
    }

    #[test]
    fn two_quick_moves_move_the_same_entry_twice() {
        let [a, b, c] = [1, 2, 3].map(uuid::Uuid::from_u128);
        let mut selected = ids(3);
        // Both clicks land on c's Move Up before the list redraws.
        assert_eq!(apply_row_action(&mut selected, c, RowAction::Up), Some(2));
        assert_eq!(apply_row_action(&mut selected, c, RowAction::Up), Some(1));
        assert_eq!(selected, vec![c, a, b]);
    }

    #[test]
    fn a_second_remove_click_does_not_remove_the_neighbour() {
        let [a, b, c] = [1, 2, 3].map(uuid::Uuid::from_u128);
        let mut selected = ids(3);
        assert_eq!(
            apply_row_action(&mut selected, b, RowAction::Remove),
            Some(1)
        );
        assert_eq!(apply_row_action(&mut selected, b, RowAction::Remove), None);
        assert_eq!(selected, vec![a, c]);
    }

    #[test]
    fn a_move_at_the_edge_changes_nothing() {
        let [a, _, c] = [1, 2, 3].map(uuid::Uuid::from_u128);
        let mut selected = ids(3);
        assert_eq!(apply_row_action(&mut selected, a, RowAction::Up), Some(0));
        assert_eq!(apply_row_action(&mut selected, c, RowAction::Down), Some(2));
        assert_eq!(selected, ids(3));
    }
}
