//! Review step of the import dialog.
//!
//! After an importer has run, nothing is saved yet. This page lists what the
//! import would add, grouped by how it relates to the saved connections, and
//! lets the user untick single entries. Only the ticked ones are applied; no
//! field of a saved connection is ever changed or merged.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use adw::prelude::*;
use gtk4::prelude::*;
use gtk4::{Box as GtkBox, Button, CheckButton, Label, ListBox, Orientation};
use libadwaita as adw;
use rustconn_core::import::{
    DuplicateAction, FieldChange, ImportPreview, ImportResult, ImportWarning, MergeStrategy,
    NotUpdated, PreviewKind,
};
use rustconn_core::models::Connection;
use uuid::Uuid;

use crate::i18n::{i18n, i18n_f, ni18n_f};

/// Rows created per main-loop iteration, so a 500+ entry import never blocks
/// the window for a visible time.
const ROWS_PER_TICK: usize = 40;

/// The preview shared between the dialog and its row handlers.
pub(super) type PreviewCell = Rc<RefCell<Option<ImportPreview>>>;

/// Update mode of the review: instead of skipping an exact duplicate, the saved
/// connection takes the settings of the import. Off until the user switches it on.
#[derive(Default)]
pub(super) struct UpdateState {
    /// The switch is on: ticked exact duplicates update the saved connection.
    pub enabled: bool,
    /// Indices into the preview of the exact duplicates ticked for an update.
    pub ticked: HashSet<usize>,
    /// Indices of the exact duplicates whose saved connection would change.
    pub updatable: HashSet<usize>,
    /// The saved connections the preview was made against.
    pub existing: Vec<Connection>,
}

/// The update state shared between the dialog and the row handlers.
pub(super) type UpdateCell = Rc<RefCell<UpdateState>>;

/// Widgets and data the review page needs.
#[derive(Clone)]
pub(super) struct ReviewParts {
    pub container: GtkBox,
    pub headline: Label,
    pub import_button: Button,
    pub cell: PreviewCell,
    pub updates: UpdateCell,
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

/// Maps the id an imported entry has to the id of the saved connection it stands
/// for, for the jump hosts of an update.
fn jump_host_resolver(
    preview: &ImportPreview,
    existing: &[Connection],
) -> impl Fn(Uuid) -> Option<Uuid> + use<> {
    let remap: HashMap<Uuid, Uuid> = preview
        .connections
        .iter()
        .filter_map(|p| Some((p.connection.id, p.existing_id?)))
        .collect();
    let known: HashSet<Uuid> = existing.iter().map(|c| c.id).collect();
    move |id| {
        remap
            .get(&id)
            .copied()
            .or_else(|| known.contains(&id).then_some(id))
    }
}

/// What entry `index` would do to the saved connection it is an exact duplicate of.
/// An exact duplicate needs no confirmation: the CLI's `--update` does the same.
fn update_of(
    preview: &ImportPreview,
    index: usize,
    existing: &[Connection],
    jump_host: &impl Fn(Uuid) -> Option<Uuid>,
) -> Result<rustconn_core::import::ConnectionUpdate, NotUpdated> {
    let entry = &preview.connections[index];
    let saved = entry
        .existing_id
        .and_then(|id| existing.iter().find(|c| c.id == id))
        .ok_or(NotUpdated::NoMatch)?;
    entry.update(saved, false, jump_host)
}

/// The updates the user ticked, for the dialog to hand to the caller. Computed
/// Count for `ngettext`, saturating instead of wrapping.
fn plural_count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// from the preview and the saved connections as they are now, so that nothing the
/// review did not show is written.
pub(super) fn planned_updates(parts: &ReviewParts) -> Vec<super::super::ImportUpdate> {
    let cell = parts.cell.borrow();
    cell.as_ref().map_or_else(Vec::new, |preview| {
        plan_updates(preview, &parts.updates.borrow())
    })
}

fn plan_updates(preview: &ImportPreview, state: &UpdateState) -> Vec<super::super::ImportUpdate> {
    if !state.enabled {
        return Vec::new();
    }
    let jump_host = jump_host_resolver(preview, &state.existing);
    let mut indices: Vec<usize> = state.ticked.iter().copied().collect();
    indices.sort_unstable();
    let mut done = HashSet::new();
    let mut out = Vec::new();
    for index in indices {
        let Ok(update) = update_of(preview, index, &state.existing, &jump_host) else {
            continue;
        };
        // A file that holds the same server twice updates it once.
        if !done.insert(update.connection.id) {
            continue;
        }
        let Some(saved) = state.existing.iter().find(|c| c.id == update.connection.id) else {
            continue;
        };
        out.push(super::super::ImportUpdate {
            base_updated_at: saved.updated_at,
            connection: update.connection,
        });
    }
    out
}

/// One line per change, the way the CLI lists them. Values are shortened to stay on
/// one line; a masked one says only that it changed.
fn changes_text(changes: &[FieldChange]) -> String {
    const SHOWN: usize = 6;
    const WIDTH: usize = 48;
    let short = |value: &Option<String>| {
        let text = value.as_deref().unwrap_or("-");
        if text.chars().count() > WIDTH {
            let cut: String = text.chars().take(WIDTH).collect();
            format!("{cut}…")
        } else {
            text.to_owned()
        }
    };
    let mut lines: Vec<String> = changes
        .iter()
        .take(SHOWN)
        .map(|c| {
            if c.is_hidden() {
                i18n_f("{}: changed, value hidden", &[&c.field])
            } else {
                format!("{}: {} → {}", c.field, short(&c.before), short(&c.after))
            }
        })
        .collect();
    if changes.len() > SHOWN {
        lines.push(i18n_f(
            "… and {} more",
            &[&(changes.len() - SHOWN).to_string()],
        ));
    }
    lines.join("\n")
}

fn not_updated_text(reason: NotUpdated) -> String {
    match reason {
        NotUpdated::Unchanged => i18n("Already up to date"),
        NotUpdated::Managed => i18n("Managed by a dynamic folder or Group Sync, not updated"),
        NotUpdated::OtherProtocol => {
            i18n("The saved connection uses another protocol, not updated")
        }
        NotUpdated::NotConfirmed => i18n("Only the name or the address matches, not updated"),
        NotUpdated::NoMatch => i18n("No saved connection matches, not updated"),
        NotUpdated::Incompatible => i18n("The settings cannot be combined, not updated"),
    }
}

/// An exact-duplicate row in the review, for update mode to rewrite.
struct ExactRow {
    index: usize,
    row: adw::ActionRow,
    check: CheckButton,
    base_subtitle: String,
}

/// The heading, hint and count of the exact-duplicate section.
struct ExactSection {
    heading: Label,
    hint: Label,
    count: usize,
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
    let has_exact = preview
        .connections
        .iter()
        .any(|p| p.kind == PreviewKind::ExactDuplicate && p.existing_id.is_some());
    *parts.cell.borrow_mut() = Some(preview);
    *parts.updates.borrow_mut() = UpdateState {
        existing: existing.to_vec(),
        ..UpdateState::default()
    };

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
            let updates = parts.updates.borrow().ticked.len();
            let mut text = ni18n_f(
                "{} of {} connection selected",
                "{} of {} connections selected",
                plural_count(total),
                &[&selected.to_string(), &total.to_string()],
            );
            if updates > 0 {
                text.push_str(", ");
                text.push_str(&ni18n_f(
                    "{} saved connection to update",
                    "{} saved connections to update",
                    plural_count(updates),
                    &[&updates.to_string()],
                ));
                text.push_str(". ");
                text.push_str(&i18n_f(
                    "The new ones are added to the '{} Import' group.",
                    &[&source],
                ));
            } else {
                text.push_str(". ");
                text.push_str(&i18n_f(
                    "They are added to the '{} Import' group.",
                    &[&source],
                ));
            }
            parts.headline.set_text(&text);
            parts
                .import_button
                .set_sensitive(import_enabled(built.get(), selected + updates));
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

    let exact_section: Rc<RefCell<Option<ExactSection>>> = Rc::new(RefCell::new(None));
    let exact_rows: Rc<RefCell<Vec<ExactRow>>> = Rc::new(RefCell::new(Vec::new()));
    // Off by default; only offered when an exact duplicate can be updated. Locked
    // until every row exists.
    let update_switch = adw::SwitchRow::builder()
        .title(i18n("Update saved connections"))
        .subtitle(i18n(
            "Instead of skipping exact duplicates, change the saved connection to the settings of the import. Logins and passwords stay as they are. A copy of the connections file is made first.",
        ))
        .sensitive(false)
        .build();
    if has_exact {
        let group = ListBox::builder()
            .selection_mode(gtk4::SelectionMode::None)
            .css_classes(["boxed-list"])
            .build();
        group.append(&update_switch);
        parts.container.append(&group);
    }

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
            let hint = Label::builder()
                .label(section_hint(*kind))
                .css_classes(["dim-label", "caption"])
                .halign(gtk4::Align::Start)
                .wrap(true)
                .xalign(0.0)
                .build();
            parts.container.append(&hint);
            if *kind == PreviewKind::ExactDuplicate {
                *exact_section.borrow_mut() = Some(ExactSection {
                    heading: heading.clone(),
                    hint: hint.clone(),
                    count: indices.len(),
                });
            }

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
                    kind: p.kind,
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
    let updates = parts.updates.clone();

    // The switch rewrites the exact-duplicate rows in place, so that what the
    // user ticked elsewhere stays ticked.
    update_switch.connect_active_notify({
        let cell = cell.clone();
        let updates = updates.clone();
        let exact_rows = exact_rows.clone();
        let exact_section = exact_section.clone();
        let refresh = refresh.clone();
        move |switch| {
            let enabled = switch.is_active();
            // Untick under the old mode: that resets the preview action or the
            // update tick, whichever the row held.
            for row in exact_rows.borrow().iter() {
                row.check.set_active(false);
            }
            let outcomes: HashMap<usize, Result<Vec<FieldChange>, NotUpdated>> = {
                let cell = cell.borrow();
                let mut state = updates.borrow_mut();
                state.enabled = enabled;
                state.ticked.clear();
                state.updatable.clear();
                match cell.as_ref() {
                    Some(preview) if enabled => {
                        let jump_host = jump_host_resolver(preview, &state.existing);
                        let outcomes: HashMap<_, _> = exact_rows
                            .borrow()
                            .iter()
                            .map(|row| {
                                let outcome = update_of(preview, row.index, &state.existing, &jump_host)
                                    .map(|u| u.changes);
                                (row.index, outcome)
                            })
                            .collect();
                        state.updatable = outcomes
                            .iter()
                            .filter(|(_, o)| o.is_ok())
                            .map(|(i, _)| *i)
                            .collect();
                        outcomes
                    }
                    _ => HashMap::new(),
                }
            };
            for row in exact_rows.borrow().iter() {
                let outcome = outcomes.get(&row.index);
                let subtitle = match outcome {
                    None => row.base_subtitle.clone(),
                    Some(Ok(changes)) => format!("{}\n{}", row.base_subtitle, changes_text(changes)),
                    Some(Err(reason)) => {
                        format!("{}\n{}", row.base_subtitle, not_updated_text(*reason))
                    }
                };
                row.row
                    .set_subtitle(&gtk4::glib::markup_escape_text(&subtitle));
                row.check
                    .set_sensitive(!enabled || matches!(outcome, Some(Ok(_))));
                if matches!(outcome, Some(Ok(_))) {
                    row.check.set_active(true);
                }
            }
            if let Some(section) = exact_section.borrow().as_ref() {
                let n = section.count.to_string();
                section.heading.set_label(&if enabled {
                    i18n_f("Update saved connection ({})", &[&n])
                } else {
                    section_title(PreviewKind::ExactDuplicate, section.count)
                });
                section.hint.set_label(&if enabled {
                    i18n("Ticked entries change the saved connection to the settings listed under them. Nothing else of the saved one changes.")
                } else {
                    section_hint(PreviewKind::ExactDuplicate)
                });
            }
            refresh();
        }
    });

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
            let is_exact = row.kind == PreviewKind::ExactDuplicate;
            let cell = cell.clone();
            let refresh = refresh.clone();
            let updates = updates.clone();
            check.connect_toggled(move |c| {
                if is_exact && updates.borrow().enabled {
                    // Update mode: the tick means "update", never "add a copy".
                    let mut state = updates.borrow_mut();
                    if c.is_active() && !state.updatable.contains(&index) {
                        drop(state);
                        c.set_active(false);
                        return;
                    }
                    if c.is_active() {
                        state.ticked.insert(index);
                    } else {
                        state.ticked.remove(&index);
                    }
                    drop(state);
                    refresh();
                    return;
                }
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
            if is_exact {
                exact_rows.borrow_mut().push(ExactRow {
                    index,
                    row: action_row.clone(),
                    check: check.clone(),
                    base_subtitle: row.subtitle.clone(),
                });
            }
            section_checks[row.section].borrow_mut().push(check);
        }
        if rows.len() == 0 {
            for b in &section_buttons {
                b.set_sensitive(true);
            }
            update_switch.set_sensitive(true);
            // Re-evaluates the button from the final selection.
            built.set(true);
            let selected = cell.borrow().as_ref().map_or(0, selected_count);
            import_button.set_sensitive(import_enabled(
                true,
                selected + updates.borrow().ticked.len(),
            ));
            return gtk4::glib::ControlFlow::Break;
        }
        gtk4::glib::ControlFlow::Continue
    });
}

struct RowData {
    kind: PreviewKind,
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
    use std::collections::HashSet;

    use rustconn_core::import::{
        ImportPreview, ImportResult, ImportWarning, MergeStrategy, PreviewKind, SkippedEntry,
    };
    use rustconn_core::models::Connection;
    use uuid::Uuid;

    use super::{UpdateState, format_notes, import_enabled, plan_updates};

    fn ssh(name: &str, host: &str, desc: Option<&str>) -> Connection {
        let mut c = Connection::new_ssh(name.to_owned(), host.to_owned(), 22);
        c.description = desc.map(str::to_owned);
        c
    }

    fn state_for(existing: Vec<Connection>, enabled: bool, ticked: &[usize]) -> UpdateState {
        UpdateState {
            enabled,
            ticked: ticked.iter().copied().collect(),
            updatable: HashSet::new(),
            existing,
        }
    }

    #[test]
    fn update_mode_changes_only_ticked_exact_duplicates_and_only_when_on() {
        let saved = ssh("web", "10.0.0.1", None);
        let mut incoming = ssh("web", "10.0.0.1", Some("new description"));
        incoming.id = Uuid::new_v4();
        let mut result = ImportResult::new();
        result.add_connection(incoming);
        let existing = vec![saved.clone()];
        let preview = ImportPreview::from_result(
            &result,
            &existing,
            &[],
            MergeStrategy::SkipExisting,
            "import",
            "x",
        );
        assert_eq!(preview.connections[0].kind, PreviewKind::ExactDuplicate);

        // Off (the default): nothing is updated, even with a stale tick.
        assert!(plan_updates(&preview, &state_for(existing.clone(), false, &[0])).is_empty());
        // On but not ticked: nothing.
        assert!(plan_updates(&preview, &state_for(existing.clone(), true, &[])).is_empty());
        // On and ticked: the saved connection, with the new description.
        let plan = plan_updates(&preview, &state_for(existing, true, &[0]));
        assert_eq!(plan.len(), 1);
        assert_eq!(plan[0].connection.id, saved.id);
        assert_eq!(
            plan[0].connection.description.as_deref(),
            Some("new description")
        );
        assert_eq!(plan[0].base_updated_at, saved.updated_at);
    }

    #[test]
    fn a_file_with_the_same_server_twice_updates_it_once() {
        let saved = ssh("web", "10.0.0.1", None);
        let mut result = ImportResult::new();
        for desc in ["a", "b"] {
            let mut c = ssh("web", "10.0.0.1", Some(desc));
            c.id = Uuid::new_v4();
            result.add_connection(c);
        }
        let existing = vec![saved];
        let preview = ImportPreview::from_result(
            &result,
            &existing,
            &[],
            MergeStrategy::SkipExisting,
            "import",
            "x",
        );
        let plan = plan_updates(&preview, &state_for(existing, true, &[0, 1]));
        assert_eq!(plan.len(), 1);
    }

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
