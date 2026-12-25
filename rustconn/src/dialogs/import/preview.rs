//! Review step of the import dialog.
//!
//! After an importer has run, nothing is saved yet. This page lists what the
//! import would add, grouped by how it relates to the saved connections, and
//! lets the user untick single entries. Only the ticked ones are applied; no
//! field of a saved connection is ever changed or merged.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use adw::prelude::*;
use gtk4::prelude::*;
use gtk4::{Box as GtkBox, Button, CheckButton, Label, ListBox, Orientation};
use libadwaita as adw;
use rustconn_core::import::{
    DuplicateAction, ImportPreview, ImportResult, ImportWarning, MergeStrategy, PreviewKind,
};
use rustconn_core::models::Connection;
use uuid::Uuid;

use crate::i18n::{i18n, i18n_f};

/// Rows created per main-loop iteration, so a 500+ entry import never blocks
/// the window for a visible time.
const ROWS_PER_TICK: usize = 40;

/// The preview shared between the dialog and its row handlers.
pub(super) type PreviewCell = Rc<RefCell<Option<ImportPreview>>>;

/// Widgets and data the review page needs.
#[derive(Clone)]
pub(super) struct ReviewParts {
    pub container: GtkBox,
    pub headline: Label,
    pub import_button: Button,
    pub cell: PreviewCell,
}

/// The sections of the page, in display order.
const SECTIONS: [PreviewKind; 3] = [
    PreviewKind::New,
    PreviewKind::PotentialDuplicate,
    PreviewKind::ExactDuplicate,
];

fn section_title(kind: PreviewKind, count: usize) -> String {
    let n = count.to_string();
    match kind {
        PreviewKind::New => i18n_f("Add ({})", &[&n]),
        PreviewKind::PotentialDuplicate => i18n_f("Potential duplicate ({})", &[&n]),
        PreviewKind::ExactDuplicate => i18n_f("Skip exact duplicate ({})", &[&n]),
    }
}

fn section_hint(kind: PreviewKind) -> String {
    match kind {
        PreviewKind::New => i18n("Nothing saved looks like these. They are ticked."),
        PreviewKind::PotentialDuplicate => i18n(
            "A saved connection has the same name, or the same host and port. Tick an entry to add it as a separate connection.",
        ),
        PreviewKind::ExactDuplicate => i18n(
            "Already saved with the same name, host, port, protocol and user. They are not ticked.",
        ),
    }
}

/// Number of connections the user has ticked.
fn selected_count(preview: &ImportPreview) -> usize {
    preview
        .connections
        .iter()
        .filter(|p| p.suggested_action == DuplicateAction::CreateDuplicate)
        .count()
}

/// The import button is live only once every row exists and at least one is ticked.
fn import_enabled(built: bool, selected: usize) -> bool {
    built && selected > 0
}

/// Rebuilds the review page for `result`, replacing whatever it showed.
///
/// Rows appear a few at a time. The import button stays disabled until the
/// last one is in, so the user cannot confirm a half-built list.
pub(super) fn populate(
    parts: &ReviewParts,
    result: &ImportResult,
    existing: &[Connection],
    source_name: &str,
) {
    while let Some(child) = parts.container.first_child() {
        parts.container.remove(&child);
    }

    let preview = ImportPreview::from_result(
        result,
        existing,
        &[],
        MergeStrategy::SkipExisting,
        "import",
        source_name,
    );
    let names: HashMap<Uuid, String> = existing.iter().map(|c| (c.id, c.name.clone())).collect();
    let total = preview.connections.len();
    *parts.cell.borrow_mut() = Some(preview);

    let source = source_name.to_string();
    // Set once the last row is in; `refresh` keeps Import locked until then.
    let built = Rc::new(Cell::new(false));
    let refresh: Rc<dyn Fn()> = {
        let parts = parts.clone();
        let built = built.clone();
        Rc::new(move || {
            let cell = parts.cell.borrow();
            let Some(preview) = cell.as_ref() else { return };
            let selected = selected_count(preview);
            parts.headline.set_text(&i18n_f(
                "{} of {} connection(s) selected. They are added to the '{} Import' group.",
                &[&selected.to_string(), &total.to_string(), &source],
            ));
            parts
                .import_button
                .set_sensitive(import_enabled(built.get(), selected));
        })
    };
    refresh();
    // Locked until every row exists.
    parts.import_button.set_sensitive(false);

    // (connection index, section list, check button) in display order.
    let mut pending: Vec<(usize, ListBox)> = Vec::new();
    let mut section_buttons: Vec<Button> = Vec::new();
    let section_checks: Vec<Rc<RefCell<Vec<CheckButton>>>> = SECTIONS
        .iter()
        .map(|_| Rc::new(RefCell::new(Vec::new())))
        .collect();

    {
        let cell = parts.cell.borrow();
        let preview = cell.as_ref().expect("preview was just stored");
        for (section, kind) in SECTIONS.iter().enumerate() {
            let indices: Vec<usize> = preview
                .connections
                .iter()
                .enumerate()
                .filter(|(_, p)| p.kind == *kind)
                .map(|(i, _)| i)
                .collect();
            if indices.is_empty() {
                continue;
            }

            let heading = Label::builder()
                .label(section_title(*kind, indices.len()))
                .css_classes(["heading"])
                .halign(gtk4::Align::Start)
                .wrap(true)
                .xalign(0.0)
                .margin_top(6)
                .build();
            parts.container.append(&heading);
            parts.container.append(
                &Label::builder()
                    .label(section_hint(*kind))
                    .css_classes(["dim-label", "caption"])
                    .halign(gtk4::Align::Start)
                    .wrap(true)
                    .xalign(0.0)
                    .build(),
            );

            let buttons = GtkBox::new(Orientation::Horizontal, 6);
            let all = Button::with_label(&i18n("Select All"));
            let none = Button::with_label(&i18n("Select None"));
            for b in [&all, &none] {
                b.add_css_class("flat");
                b.set_sensitive(false);
                buttons.append(b);
                section_buttons.push(b.clone());
            }
            let checks = section_checks[section].clone();
            all.connect_clicked({
                let checks = checks.clone();
                move |_| {
                    for c in checks.borrow().iter() {
                        c.set_active(true);
                    }
                }
            });
            none.connect_clicked(move |_| {
                for c in checks.borrow().iter() {
                    c.set_active(false);
                }
            });
            parts.container.append(&buttons);

            let list = ListBox::builder()
                .selection_mode(gtk4::SelectionMode::None)
                .css_classes(["boxed-list"])
                .build();
            parts.container.append(&list);
            pending.extend(indices.into_iter().map(|i| (i, list.clone())));
        }
    }

    // Row data is copied up front: the idle loop must not hold a borrow of
    // the preview while the toggled handlers need it mutably.
    let rows: Vec<RowData> = {
        let cell = parts.cell.borrow();
        let preview = cell.as_ref().expect("preview was just stored");
        pending
            .iter()
            .map(|(i, list)| {
                let p = &preview.connections[*i];
                let section = SECTIONS
                    .iter()
                    .position(|k| *k == p.kind)
                    .unwrap_or_default();
                RowData {
                    index: *i,
                    list: list.clone(),
                    section,
                    title: p.connection.name.clone(),
                    subtitle: row_subtitle(
                        &p.connection,
                        p.existing_id.and_then(|id| names.get(&id)),
                        p.kind,
                    ),
                    ticked: p.suggested_action == DuplicateAction::CreateDuplicate,
                }
            })
            .collect()
    };

    let import_button = parts.import_button.clone();
    let cell = parts.cell.clone();
    let mut rows = rows.into_iter();
    gtk4::glib::idle_add_local(move || {
        for row in rows.by_ref().take(ROWS_PER_TICK) {
            let check = CheckButton::new();
            check.set_active(row.ticked);
            check.update_property(&[gtk4::accessible::Property::Label(&row.title)]);
            let action_row = adw::ActionRow::builder()
                .title(gtk4::glib::markup_escape_text(&row.title))
                .subtitle(gtk4::glib::markup_escape_text(&row.subtitle))
                .activatable_widget(&check)
                .build();
            action_row.add_prefix(&check);
            row.list.append(&action_row);

            let index = row.index;
            let cell = cell.clone();
            let refresh = refresh.clone();
            check.connect_toggled(move |c| {
                if let Some(preview) = cell.borrow_mut().as_mut() {
                    preview.set_connection_action(
                        index,
                        if c.is_active() {
                            DuplicateAction::CreateDuplicate
                        } else {
                            DuplicateAction::Skip
                        },
                    );
                }
                refresh();
            });
            section_checks[row.section].borrow_mut().push(check);
        }
        if rows.len() == 0 {
            for b in &section_buttons {
                b.set_sensitive(true);
            }
            // Re-evaluates the button from the final selection.
            built.set(true);
            import_button.set_sensitive(import_enabled(
                true,
                cell.borrow().as_ref().map_or(0, selected_count),
            ));
            return gtk4::glib::ControlFlow::Break;
        }
        gtk4::glib::ControlFlow::Continue
    });
}

struct RowData {
    index: usize,
    list: ListBox,
    section: usize,
    title: String,
    subtitle: String,
    ticked: bool,
}

fn row_subtitle(conn: &Connection, saved_name: Option<&String>, kind: PreviewKind) -> String {
    let mut text = format!("{}:{} · {}", conn.host, conn.port, conn.protocol);
    if let Some(user) = conn.username.as_deref().filter(|u| !u.is_empty()) {
        text.push_str(" · ");
        text.push_str(user);
    }
    if kind != PreviewKind::New
        && let Some(name) = saved_name
    {
        text.push('\n');
        text.push_str(&i18n_f("Matches saved connection '{}'", &[name]));
    }
    text
}

/// The details text under the list: everything the import cannot carry over.
///
/// Skipped entries and the cluster, variable and template warnings are
/// "not imported"; the other warnings are things to check afterwards.
pub(super) fn format_notes(
    result: &ImportResult,
    format_warning: impl Fn(&ImportWarning) -> String,
) -> String {
    use std::fmt::Write;
    let is_unsupported = |w: &ImportWarning| {
        matches!(
            w,
            ImportWarning::ClustersNotImported { .. }
                | ImportWarning::TemplatesNotImported { .. }
                | ImportWarning::VariablesNotImported { .. }
        )
    };
    let unsupported: Vec<&ImportWarning> = result
        .warnings
        .iter()
        .filter(|w| is_unsupported(w))
        .collect();
    let warnings: Vec<&ImportWarning> = result
        .warnings
        .iter()
        .filter(|w| !is_unsupported(w))
        .collect();

    let mut out = String::new();
    let count = unsupported.len() + result.skipped.len();
    if count > 0 {
        let _ = writeln!(
            out,
            "{}",
            i18n_f("Not imported ({}):", &[&count.to_string()])
        );
        for s in &result.skipped {
            let _ = writeln!(out, "  • {}: {}", s.identifier, s.reason);
        }
        for w in unsupported {
            let _ = writeln!(out, "  • {}", format_warning(w));
        }
        out.push('\n');
    }
    if !warnings.is_empty() {
        let _ = writeln!(
            out,
            "{}",
            i18n_f("Warnings ({}):", &[&warnings.len().to_string()])
        );
        for w in warnings {
            let _ = writeln!(out, "  • {}", format_warning(w));
        }
        out.push('\n');
    }
    if !result.errors.is_empty() {
        let _ = writeln!(
            out,
            "{}",
            i18n_f("Errors ({}):", &[&result.errors.len().to_string()])
        );
        for e in &result.errors {
            let _ = writeln!(out, "  • {e}");
        }
        out.push('\n');
    }
    out.push_str(&i18n(
        "Clusters, variables and templates are never part of an import and are skipped.",
    ));
    out
}

#[cfg(test)]
mod tests {
    use rustconn_core::import::{ImportResult, ImportWarning, SkippedEntry};

    use super::{format_notes, import_enabled};

    #[test]
    fn import_stays_locked_until_the_list_is_built() {
        assert!(!import_enabled(false, 5));
        assert!(!import_enabled(true, 0));
        assert!(import_enabled(true, 1));
    }

    #[test]
    fn notes_split_unsupported_from_warnings() {
        let mut r = ImportResult::new();
        r.add_skipped(SkippedEntry::new("x", "bad"));
        r.add_warning(ImportWarning::ClustersNotImported { count: 2 });
        r.add_warning(ImportWarning::CloudSyncImportMode);
        let text = format_notes(&r, |w| format!("{w:?}"));
        let not_imported = text.find("Not imported (2):").expect("heading");
        let warnings = text.find("Warnings (1):").expect("heading");
        assert!(not_imported < warnings);
        assert!(text[not_imported..warnings].contains("ClustersNotImported"));
        assert!(text.ends_with("skipped."));
    }
}
