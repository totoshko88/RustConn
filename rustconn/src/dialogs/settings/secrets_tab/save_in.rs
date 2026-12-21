//! "Save In": the organization collection, or the personal vault, where a
//! Bitwarden backend creates RustConn's entries.

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use gtk4::prelude::*;
use libadwaita as adw;
use rustconn_core::config::SecretSettings;

use crate::i18n::i18n;

/// Markup-safe row text: `ActionRow` titles are Pango markup.
fn glib_escape(text: &str) -> String {
    gtk4::glib::markup_escape_text(text).to_string()
}

/// Where a Bitwarden backend creates RustConn's entries.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SaveIn {
    /// Organization and collection ids, with "Organization / Collection";
    /// `None` is the personal vault.
    collection: Option<(String, String, String)>,
}

impl SaveIn {
    pub fn of(secrets: &SecretSettings) -> Self {
        let collection = match (
            secrets.bitwarden_organization_id.clone(),
            secrets.bitwarden_collection_id.clone(),
        ) {
            (Some(org), Some(collection)) => Some((
                org,
                collection,
                secrets
                    .bitwarden_save_location
                    .clone()
                    .unwrap_or_else(|| i18n("Organization collection")),
            )),
            _ => None,
        };
        Self { collection }
    }

    fn from_location(location: &rustconn_core::secret::SaveLocation) -> Self {
        let collection = match (
            &location.organization,
            &location.collection,
            location.label(),
        ) {
            (Some((org, _)), Some((collection, _)), Some(label)) => {
                Some((org.clone(), collection.clone(), label))
            }
            _ => None,
        };
        Self { collection }
    }

    pub fn label(&self) -> String {
        self.collection
            .as_ref()
            .map_or_else(|| i18n("Personal vault"), |(_, _, label)| label.clone())
    }

    pub fn apply(&self, secrets: &mut SecretSettings) {
        let (org, collection, label) = self
            .collection
            .clone()
            .map_or((None, None, None), |(o, c, l)| (Some(o), Some(c), Some(l)));
        secrets.bitwarden_organization_id = org;
        secrets.bitwarden_collection_id = collection;
        secrets.bitwarden_save_location = label;
    }
}

/// Lists the personal vault and the account's organization collections;
/// `on_pick` gets the one the user activates.
pub fn present_save_in_chooser(
    parent: &impl IsA<gtk4::Widget>,
    secrets: SecretSettings,
    on_pick: impl Fn(SaveIn) + 'static,
) {
    let dialog = adw::Dialog::builder()
        .title(i18n("Save In"))
        .content_width(460)
        .content_height(480)
        .build();
    let list = gtk4::ListBox::builder()
        .selection_mode(gtk4::SelectionMode::None)
        .css_classes(["boxed-list"])
        .margin_top(12)
        .margin_bottom(12)
        .margin_start(12)
        .margin_end(12)
        .valign(gtk4::Align::Start)
        .build();
    let status = adw::StatusPage::builder()
        .icon_name("dialog-password-symbolic")
        .title(i18n("Reading the vault…"))
        .child(&crate::spinner::sized(32, 32))
        .build();
    let stack = gtk4::Stack::new();
    stack.add_named(&status, Some("status"));
    stack.add_named(
        &gtk4::ScrolledWindow::builder()
            .hscrollbar_policy(gtk4::PolicyType::Never)
            .vexpand(true)
            .child(&list)
            .build(),
        Some("list"),
    );
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&adw::HeaderBar::new());
    toolbar.set_content(Some(&stack));
    dialog.set_child(Some(&toolbar));

    let choices: Rc<RefCell<Vec<SaveIn>>> = Rc::default();
    {
        let choices = choices.clone();
        let dialog = dialog.clone();
        list.connect_row_activated(move |_, row| {
            let index = usize::try_from(row.index()).unwrap_or(usize::MAX);
            let picked = choices.borrow().get(index).cloned();
            if let Some(choice) = picked {
                on_pick(choice);
                dialog.close();
            }
        });
    }

    load_locations(SaveInUi {
        list,
        stack,
        status,
        choices,
        secrets: Rc::new(secrets),
    });

    dialog.present(Some(parent));
}

/// The Save In list's widgets, for loading (again, after an unlock).
#[derive(Clone)]
struct SaveInUi {
    list: gtk4::ListBox,
    stack: gtk4::Stack,
    status: adw::StatusPage,
    choices: Rc<RefCell<Vec<SaveIn>>>,
    secrets: Rc<SecretSettings>,
}

/// Reads the account's collections on a worker thread and lists them after
/// the personal vault. A vault that cannot be read is usually locked: the
/// master password field is offered right in the list.
fn load_locations(ui: SaveInUi) {
    ui.status.set_icon_name(Some("dialog-password-symbolic"));
    ui.status.set_title(&i18n("Reading the vault…"));
    ui.status.set_description(None);
    ui.status.set_child(Some(&crate::spinner::sized(32, 32)));
    ui.stack.set_visible_child_name("status");
    let secrets = (*ui.secrets).clone();
    gtk4::glib::spawn_future_local(async move {
        let result =
            gtk4::gio::spawn_blocking(move || crate::vault_ops::list_save_locations(&secrets))
                .await
                .unwrap_or_else(|_| Err("the vault reader stopped unexpectedly".to_owned()));
        match result {
            Ok(locations) => {
                while let Some(row) = ui.list.first_child() {
                    ui.list.remove(&row);
                }
                let mut all = vec![SaveIn::default()];
                all.extend(locations.iter().map(SaveIn::from_location));
                for choice in &all {
                    let row = adw::ActionRow::builder()
                        .title(glib_escape(&choice.label()))
                        .activatable(true)
                        .build();
                    if choice.collection.is_none() {
                        row.set_subtitle(&i18n("Only you see the entries"));
                    }
                    ui.list.append(&row);
                }
                *ui.choices.borrow_mut() = all;
                ui.stack.set_visible_child_name("list");
            }
            Err(e) => {
                tracing::warn!(error = %e, "Could not list the Bitwarden collections");
                let reload = ui.clone();
                crate::dialogs::vault_entry::offer_unlock_in(
                    &ui.status,
                    ui.secrets.bitwarden_data_dir.clone(),
                    &i18n("Enter the master password to list its collections."),
                    move || load_locations(reload.clone()),
                );
            }
        }
    });
}
