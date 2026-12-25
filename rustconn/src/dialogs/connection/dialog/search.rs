//! Search over the rows of the connection editor.
//!
//! The index (page, group, row) is built once, after every tab exists, by
//! walking the widget tree of each `ViewStack` page for `adw::PreferencesRow`s.
//! Titles are read when a search runs, not stored, so a row that is relabelled
//! later (Host becomes URL for a web connection) is found under its new name.
//! A row that is hidden, or that sits on a protocol page other than the shown
//! one, is skipped. Enter jumps to the first match (again: the next one), shows
//! its page, expands the groups around it and focuses it.
//!
//! shortcut: only `adw::PreferencesRow`s are indexed; a control placed in a bare
//! box and rows added to a list after construction (port forwards, rules) are
//! not found. Upgrade when such a control needs to be searchable.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gtk4::prelude::*;
use libadwaita as adw;

use crate::i18n::{i18n, i18n_f};

/// One searchable row and where it lives.
struct Entry {
    /// Name of the `ViewStack` page holding the row.
    page: String,
    row: adw::PreferencesRow,
    group: Option<adw::PreferencesGroup>,
}

/// The search bar for the editor and its toggle button for the header bar.
pub(super) struct SearchUi {
    pub bar: gtk4::SearchBar,
    entry: gtk4::SearchEntry,
    status: gtk4::Label,
    pub toggle: gtk4::ToggleButton,
}

impl SearchUi {
    /// Builds the (still unwired) search bar and its toggle.
    pub(super) fn new() -> Self {
        let entry = gtk4::SearchEntry::builder()
            .hexpand(true)
            .placeholder_text(i18n("Search settings"))
            .build();
        entry.update_property(&[gtk4::accessible::Property::Label(&i18n(
            "Search the settings of this connection",
        ))]);
        let status = gtk4::Label::builder()
            .css_classes(["dim-label", "caption"])
            .build();
        let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
        row.append(&entry);
        row.append(&status);
        let clamp = adw::Clamp::builder().maximum_size(500).child(&row).build();
        let bar = gtk4::SearchBar::new();
        bar.set_child(Some(&clamp));
        bar.connect_entry(&entry);
        bar.set_key_capture_widget(None::<&gtk4::Widget>);

        let toggle = gtk4::ToggleButton::builder()
            .icon_name("edit-find-symbolic")
            .tooltip_text(i18n("Search Settings (Ctrl+F)"))
            .build();
        toggle.update_property(&[gtk4::accessible::Property::Label(&i18n("Search Settings"))]);
        toggle
            .bind_property("active", &bar, "search-mode-enabled")
            .bidirectional()
            .sync_create()
            .build();
        Self {
            bar,
            entry,
            status,
            toggle,
        }
    }

    /// Ctrl+F on `widget` opens the bar and focuses the entry.
    pub(super) fn add_shortcut(&self, widget: &impl IsA<gtk4::Widget>) {
        let toggle = self.toggle.clone();
        let entry = self.entry.clone();
        let action = gtk4::CallbackAction::new(move |_, _| {
            toggle.set_active(true);
            entry.grab_focus();
            gtk4::glib::Propagation::Stop
        });
        let shortcut = gtk4::Shortcut::new(
            gtk4::ShortcutTrigger::parse_string("<Control>f"),
            Some(action),
        );
        let controller = gtk4::ShortcutController::new();
        controller.add_shortcut(shortcut);
        widget.add_controller(controller);
    }

    /// Indexes the rows of `view_stack` and connects the entry to them.
    pub(super) fn wire(&self, view_stack: &adw::ViewStack) {
        let mut index = Vec::new();
        let pages = view_stack.pages();
        for i in 0..pages.n_items() {
            let Some(page) = pages.item(i).and_downcast::<adw::ViewStackPage>() else {
                continue;
            };
            let name = page.name().map(|n| n.to_string()).unwrap_or_default();
            collect(&page.child(), &name, None, &mut index);
        }
        let index = Rc::new(index);
        let matches: Rc<RefCell<Vec<usize>>> = Rc::default();
        // Position in `matches` of the row last jumped to; None before a jump.
        let current: Rc<Cell<Option<usize>>> = Rc::default();

        {
            let (index, matches, current) = (index.clone(), matches.clone(), current.clone());
            let (entry, status) = (self.entry.clone(), self.status.clone());
            self.entry.connect_search_changed(move |e| {
                let found = find(&index, e.text().as_str());
                current.set(None);
                let query_empty = e.text().trim().is_empty();
                if query_empty {
                    status.set_text("");
                    entry.remove_css_class("error");
                } else if found.is_empty() {
                    status.set_text(&i18n("No results"));
                    entry.add_css_class("error");
                } else {
                    status.set_text(&i18n_f("{} found", &[&found.len().to_string()]));
                    entry.remove_css_class("error");
                }
                *matches.borrow_mut() = found;
            });
        }

        let step = {
            let (index, matches, current) = (index.clone(), matches.clone(), current.clone());
            let (view_stack, status) = (view_stack.clone(), self.status.clone());
            Rc::new(move |forward: bool| {
                let list = matches.borrow();
                if list.is_empty() {
                    return;
                }
                let len = list.len();
                let next = match (current.get(), forward) {
                    (None, true) => 0,
                    (None, false) => len - 1,
                    (Some(i), true) => (i + 1) % len,
                    (Some(i), false) => (i + len - 1) % len,
                };
                current.set(Some(next));
                status.set_text(&i18n_f(
                    "{} of {}",
                    &[&(next + 1).to_string(), &len.to_string()],
                ));
                jump(&view_stack, &index[list[next]]);
            })
        };
        {
            let step = step.clone();
            self.entry.connect_activate(move |_| step(true));
        }
        {
            let step = step.clone();
            self.entry.connect_next_match(move |_| step(true));
        }
        self.entry.connect_previous_match(move |_| step(false));
    }
}

/// Adds every titled `PreferencesRow` below `widget` to `out`.
fn collect(
    widget: &gtk4::Widget,
    page: &str,
    group: Option<&adw::PreferencesGroup>,
    out: &mut Vec<Entry>,
) {
    let mut child = widget.first_child();
    while let Some(c) = child {
        child = c.next_sibling();
        if let Some(row) = c.downcast_ref::<adw::PreferencesRow>() {
            // The header row inside an ExpanderRow repeats the expander's own
            // title; the expander is the entry, so the repeat is not.
            let inside_expander = row
                .parent()
                .and_then(|p| p.ancestor(adw::ExpanderRow::static_type()))
                .and_downcast::<adw::ExpanderRow>()
                .is_some_and(|e| e.title() == row.title());
            if !row.title().is_empty() && !inside_expander {
                out.push(Entry {
                    page: page.to_owned(),
                    row: row.clone(),
                    group: group.cloned(),
                });
            }
            // Only an expander holds rows of its own.
            if c.is::<adw::ExpanderRow>() {
                collect(&c, page, group, out);
            }
        } else if let Some(g) = c.downcast_ref::<adw::PreferencesGroup>() {
            collect(&c, page, Some(g), out);
        } else {
            collect(&c, page, group, out);
        }
    }
}

/// True when no ancestor hides the row: an invisible widget, or a `Stack` page
/// other than the shown one (the protocol pages).
fn is_relevant(row: &adw::PreferencesRow) -> bool {
    let mut cur: Option<gtk4::Widget> = Some(row.clone().upcast());
    while let Some(w) = cur {
        if !w.is_visible() {
            return false;
        }
        let parent = w.parent();
        if let Some(stack) = parent
            .as_ref()
            .and_then(|p| p.downcast_ref::<gtk4::Stack>())
            && stack.visible_child().as_ref() != Some(&w)
        {
            return false;
        }
        cur = parent;
    }
    true
}

/// Lower-case text a query is matched against: the row's title and subtitle,
/// its group's title and the titles of the expanders around it.
fn haystack(entry: &Entry) -> String {
    let mut text = entry.row.title().to_string();
    if let Some(sub) = entry.row.dynamic_cast_ref::<adw::ActionRow>() {
        text.push(' ');
        text.push_str(sub.subtitle().as_deref().unwrap_or_default());
    }
    if let Some(g) = &entry.group {
        text.push(' ');
        text.push_str(&g.title());
    }
    let mut cur = entry.row.parent();
    while let Some(w) = cur {
        if let Some(e) = w.downcast_ref::<adw::ExpanderRow>() {
            text.push(' ');
            text.push_str(&e.title());
        }
        cur = w.parent();
    }
    text.to_lowercase()
}

/// Indexes of the relevant rows that contain every word of `query`.
fn find(index: &[Entry], query: &str) -> Vec<usize> {
    let query = query.to_lowercase();
    let words: Vec<&str> = query.split_whitespace().collect();
    if words.is_empty() {
        return Vec::new();
    }
    index
        .iter()
        .enumerate()
        .filter(|(_, e)| is_relevant(&e.row))
        .filter(|(_, e)| {
            let text = haystack(e);
            words.iter().all(|w| text.contains(w))
        })
        .map(|(i, _)| i)
        .collect()
}

/// Shows the row's page, expands the groups around it and focuses it.
fn jump(view_stack: &adw::ViewStack, entry: &Entry) {
    view_stack.set_visible_child_name(&entry.page);
    let mut cur = entry.row.parent();
    while let Some(w) = cur {
        if let Some(e) = w.downcast_ref::<adw::ExpanderRow>() {
            e.set_expanded(true);
        }
        cur = w.parent();
    }
    // Focus from an idle callback: the page and the expander only become
    // mapped after this signal returns, and focusing a widget that is not
    // yet mapped is what crashed fresh widgets elsewhere in the app.
    let row = entry.row.clone();
    gtk4::glib::idle_add_local_once(move || {
        if row.is_mapped() && !row.grab_focus() {
            row.child_focus(gtk4::DirectionType::TabForward);
        }
    });
}
