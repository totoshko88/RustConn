//! Import dialog for importing connections from external sources
//!
//! Provides a GTK4 dialog with source selection, progress display,
//! and result summary for importing connections from Asbru-CM, SSH config,
//! Remmina, and Ansible inventory files.
//!
//! Updated for GTK 4.10+ compatibility using Window instead of Dialog.

mod preview;
mod sources;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gtk4::prelude::*;
use gtk4::{
    Box as GtkBox, Button, Label, ListBox, Orientation, ProgressBar, ScrolledWindow, Separator,
    Stack,
};
use libadwaita as adw;
use rustconn_core::import::{
    AnsibleInventoryImporter, AsbruImporter, ImportResult, ImportSource, ImportWarning,
    LibvirtDaemonImporter, LibvirtXmlImporter, RemminaImporter, SshConfigImporter,
};
use rustconn_core::models::Connection;
use rustconn_core::progress::LocalProgressReporter;

use crate::i18n::{i18n, i18n_f};

/// Import dialog for importing connections from external sources
pub struct ImportDialog {
    dialog: adw::Dialog,
    stack: Stack,
    source_list: ListBox,
    progress_bar: ProgressBar,
    progress_label: Label,
    result_header: Label,
    result_label: Label,
    result_details: Label,
    review: preview::ReviewParts,
    cancel_button: Button,
    /// Saved connections the review compares the import against.
    existing: Rc<RefCell<Vec<Connection>>>,
    import_button: Button,
    // Note: close_button is not stored as a field since its click handler
    // is connected inline in the constructor and it's not accessed elsewhere
    result: Rc<RefCell<Option<ImportResult>>>,
    source_name: Rc<RefCell<String>>,
    on_complete: super::ImportCallback,
    on_complete_with_source: super::ImportWithSourceCallback,
    parent: Option<gtk4::Window>,
}

/// What the result page says when the import found no connections.
struct EmptyOutcome {
    /// Page title.
    title: String,
    /// Summary line; never claims an import that has not happened.
    summary: String,
    /// Groups, snippets or smart folders wait for the user's confirmation, so
    /// the page offers Import and Cancel instead of a lone Close.
    importable: bool,
}

/// Sets the primary header button text, tooltip and accessible label together,
/// so assistive technology never announces "Import" on a "Close" button.
fn set_primary_action(button: &Button, text: &str) {
    button.set_label(text);
    button.set_tooltip_text(Some(text));
    button.update_property(&[gtk4::accessible::Property::Label(text)]);
}

/// Title, summary and button mode for a result without connections.
fn empty_outcome(result: &ImportResult) -> EmptyOutcome {
    let groups = result.groups.len();
    let snippets = result.snippets.len();
    let folders = result.smart_folders.len();
    if groups + snippets + folders > 0 {
        return EmptyOutcome {
            title: i18n("Review Import"),
            summary: i18n_f(
                "No connections were found. You can import {} group(s), {} snippet(s) and {} smart folder(s).",
                &[
                    &groups.to_string(),
                    &snippets.to_string(),
                    &folders.to_string(),
                ],
            ),
            importable: true,
        };
    }
    EmptyOutcome {
        title: if result.errors.is_empty() {
            i18n("Import Complete")
        } else {
            i18n("Import Failed")
        },
        summary: ImportDialog::format_summary(result, None),
        importable: false,
    }
}

impl ImportDialog {
    /// Creates a new import dialog
    #[must_use]
    pub fn new(parent: Option<&gtk4::Window>) -> Self {
        let dialog = adw::Dialog::builder()
            .title(i18n("Import Connections"))
            .content_width(600)
            .content_height(500)
            .build();

        // Header bar with Import icon button and standard window buttons (GNOME HIG)
        let header = adw::HeaderBar::new();
        let import_button = Button::from_icon_name("document-open-symbolic");
        import_button.set_tooltip_text(Some(&i18n("Import")));
        import_button.update_property(&[gtk4::accessible::Property::Label(&i18n("Import"))]);
        import_button.add_css_class("suggested-action");
        // Cancel only shows on the review page, where leaving must clearly
        // change nothing. Like the App Lock dialog it is packed first (start)
        // and Import last (end), the GNOME HIG order, instead of using
        // `dialog_pack_action`.
        let cancel_button = Button::with_label(&i18n("Cancel"));
        cancel_button.set_visible(false);
        header.pack_start(&cancel_button);
        header.pack_end(&import_button);

        // Create main layout with header at top using ToolbarView
        let toolbar_view = adw::ToolbarView::new();
        toolbar_view.add_top_bar(&header);

        // Create main content area with clamp
        let clamp = adw::Clamp::builder()
            .maximum_size(600)
            .tightening_threshold(400)
            .build();

        let content = GtkBox::new(Orientation::Vertical, 12);
        content.set_margin_top(12);
        content.set_margin_bottom(12);
        content.set_margin_start(12);
        content.set_margin_end(12);

        // Create stack for different views
        let stack = Stack::new();
        stack.set_vexpand(true);
        content.append(&stack);

        clamp.set_child(Some(&content));
        toolbar_view.set_content(Some(&clamp));
        dialog.set_child(Some(&toolbar_view));

        // === Source Selection Page ===
        let source_page = Self::create_source_page();
        stack.add_named(&source_page.0, Some("source"));

        // === Progress Page ===
        let (progress_page, progress_bar, progress_label) = Self::create_progress_page();
        stack.add_named(&progress_page, Some("progress"));

        // === Result Page ===
        let (result_page, result_header, result_label, result_details, preview_box) =
            Self::create_result_page();
        stack.add_named(&result_page, Some("result"));

        // Set initial page
        stack.set_visible_child_name("source");

        let on_complete: super::ImportCallback = Rc::new(RefCell::new(None));
        let on_complete_with_source: super::ImportWithSourceCallback = Rc::new(RefCell::new(None));
        let source_name: Rc<RefCell<String>> = Rc::new(RefCell::new(String::new()));

        let result_label_for_review = result_label.clone();
        let dialog_inst = Self {
            dialog,
            stack,
            source_list: source_page.1,
            progress_bar,
            progress_label,
            result_header,
            result_label,
            result_details,
            review: preview::ReviewParts {
                container: preview_box,
                headline: result_label_for_review,
                import_button: import_button.clone(),
                cell: Rc::new(RefCell::new(None)),
                updates: Rc::new(RefCell::new(preview::UpdateState::default())),
            },
            cancel_button,
            existing: Rc::new(RefCell::new(Vec::new())),
            import_button,
            result: Rc::new(RefCell::new(None)),
            source_name,
            on_complete,
            on_complete_with_source,
            parent: parent.cloned(),
        };

        // Wire up source selection to import button state
        dialog_inst.connect_source_selection_to_import_button();

        dialog_inst
    }

    /// Connects source list selection changes to import button enabled state
    ///
    /// When a source is selected, the import button is enabled.
    /// When no source is selected or the selected source is unavailable, the button is disabled.
    fn connect_source_selection_to_import_button(&self) {
        let import_button = self.import_button.clone();

        // Update button state based on initial selection
        self.update_import_button_state();

        // Connect to selection changes
        self.source_list.connect_row_selected(move |_, row| {
            let should_enable = row.is_some_and(vte4::WidgetExt::is_sensitive);
            import_button.set_sensitive(should_enable);
        });
    }

    /// Updates the import button state based on current selection
    fn update_import_button_state(&self) {
        let should_enable = self
            .source_list
            .selected_row()
            .is_some_and(|row| row.is_sensitive());
        self.import_button.set_sensitive(should_enable);
    }

    fn create_progress_page() -> (GtkBox, ProgressBar, Label) {
        let vbox = GtkBox::new(Orientation::Vertical, 12);
        vbox.set_valign(gtk4::Align::Center);

        let header = Label::builder()
            .label(i18n("Importing…"))
            .css_classes(["title-3"])
            .build();
        vbox.append(&header);

        let progress_bar = ProgressBar::builder()
            .show_text(true)
            .margin_top(12)
            .margin_bottom(12)
            .build();
        vbox.append(&progress_bar);

        let progress_label = Label::builder()
            .label(i18n("Scanning for connections…"))
            .wrap(true)
            .css_classes(["dim-label"])
            .build();
        vbox.append(&progress_label);

        (vbox, progress_bar, progress_label)
    }

    fn create_result_page() -> (GtkBox, Label, Label, Label, GtkBox) {
        let vbox = GtkBox::new(Orientation::Vertical, 12);

        let header = Label::builder()
            .label(i18n("Import Complete"))
            .css_classes(["title-3"])
            .halign(gtk4::Align::Start)
            .build();
        vbox.append(&header);

        let result_label = Label::builder()
            .halign(gtk4::Align::Start)
            .wrap(true)
            .xalign(0.0)
            .build();
        vbox.append(&result_label);

        vbox.append(&Separator::new(Orientation::Horizontal));

        let scrolled = ScrolledWindow::builder()
            .hscrollbar_policy(gtk4::PolicyType::Never)
            .vscrollbar_policy(gtk4::PolicyType::Automatic)
            .vexpand(true)
            .build();
        let inner = GtkBox::new(Orientation::Vertical, 6);

        // Rows of the review step; empty when there is nothing to choose.
        let preview_box = GtkBox::new(Orientation::Vertical, 6);
        inner.append(&preview_box);

        let details_header = Label::builder()
            .label(i18n("Details"))
            .css_classes(["heading"])
            .halign(gtk4::Align::Start)
            .margin_top(8)
            .build();
        inner.append(&details_header);

        let result_details = Label::builder()
            .halign(gtk4::Align::Start)
            .valign(gtk4::Align::Start)
            .wrap(true)
            .xalign(0.0)
            .selectable(true)
            .build();
        inner.append(&result_details);
        scrolled.set_child(Some(&inner));

        vbox.append(&scrolled);

        (vbox, header, result_label, result_details, preview_box)
    }

    /// Gets the selected import source ID
    ///
    /// Returns the source ID string (e.g., "`ssh_config`", "asbru") if a source is selected,
    /// or None if no source is selected.
    #[must_use]
    pub fn get_selected_source(&self) -> Option<String> {
        self.source_list.selected_row().and_then(|row| {
            let name = row.widget_name();
            if name.is_empty() {
                None
            } else {
                Some(name.to_string())
            }
        })
    }

    /// Converts an import result or error into an `ImportResult`.
    ///
    /// On success, returns the result as-is. On error, logs the technical
    /// details via `tracing` and returns an `ImportResult` with the error
    /// preserved in the `errors` vec so the UI can display it.
    fn import_or_error(
        result: Result<ImportResult, rustconn_core::error::ImportError>,
        source_name: &str,
    ) -> ImportResult {
        match result {
            Ok(r) => r.with_validation_warnings(),
            Err(e) => {
                tracing::error!(?e, "Import failed for {}", source_name);
                let mut failed = ImportResult::default();
                failed.add_error(e);
                failed
            }
        }
    }

    /// Performs the import operation for the given source ID
    ///
    /// This method executes the appropriate importer based on the source ID
    /// and returns the import result containing connections, groups, skipped entries, and errors.
    #[must_use]
    pub fn do_import(&self, source_id: &str) -> ImportResult {
        Self::do_import_blocking(source_id)
    }

    /// Performs the import operation on a background thread.
    ///
    /// This is the `Send`-safe variant used by `spawn_blocking_with_callback`.
    /// Does not reference any GTK widgets.
    #[must_use]
    pub fn do_import_blocking(source_id: &str) -> ImportResult {
        match source_id {
            "ssh_config" => {
                let importer = SshConfigImporter::new();
                Self::import_or_error(importer.import(), "SSH config")
            }
            "asbru" => {
                let importer = AsbruImporter::new().with_password_import(true);
                Self::import_or_error(importer.import(), "Asbru-CM")
            }
            "remmina" => {
                let importer = RemminaImporter::new();
                Self::import_or_error(importer.import(), "Remmina")
            }
            "ansible" => {
                let importer = AnsibleInventoryImporter::new();
                Self::import_or_error(importer.import(), "Ansible inventory")
            }
            "libvirt" => {
                let importer = LibvirtXmlImporter::new();
                Self::import_or_error(importer.import(), "Libvirt")
            }
            "libvirt_daemon" => {
                let importer = LibvirtDaemonImporter::new();
                Self::import_or_error(importer.import(), "Libvirt Daemon")
            }
            _ => ImportResult::default(),
        }
    }

    /// Updates the result page with import results
    ///
    /// Displays a summary of successful imports and detailed information about:
    /// - Successfully imported connections and groups
    /// - Skipped entries with reasons
    /// - Errors encountered during import
    pub fn show_results(&self, result: &ImportResult) {
        self.show_results_with_source(result, None);
    }

    /// Updates the result page with import results and optional source name
    ///
    /// Displays a summary including the source name if provided.
    pub fn show_results_with_source(&self, result: &ImportResult, source_name: Option<&str>) {
        self.result_label
            .set_text(&Self::format_summary(result, source_name));

        let details = Self::format_import_details(result);
        self.result_details.set_text(&details);
    }

    /// Formats the one-line verdict shown above the import details.
    ///
    /// `source_name` names the group the connections land in, when known.
    /// Split out of `show_results_with_source` so the wording is decided by a
    /// pure function that the unit tests can reach without a display.
    #[must_use]
    pub fn format_summary(result: &ImportResult, source_name: Option<&str>) -> String {
        if result.connections.is_empty() && !result.errors.is_empty() {
            return i18n_f(
                "Import failed with {} error(s). No connections were imported.",
                &[&result.errors.len().to_string()],
            );
        }

        // Nothing arrived and nothing failed, so neither the success nor the
        // failure wording is true. Saying "Successfully imported 0
        // connection(s)" above a list of warnings is what made the result page
        // contradict itself.
        if result.connections.is_empty() && result.groups.is_empty() && !result.warnings.is_empty()
        {
            return i18n_f(
                "Nothing was imported. See the {} warning(s) below.",
                &[&result.warnings.len().to_string()],
            );
        }

        // Nothing imported at all — no connections, no groups, no errors and no
        // warnings. Reporting "Successfully imported 0 connection(s)" here is
        // exactly what made the default SSH-config import look like it worked
        // when it had found nothing (issue #368). Say so plainly instead.
        if result.connections.is_empty() && result.groups.is_empty() {
            return i18n("Nothing was imported — no connections were found in the source.");
        }

        let conn_count = result.connections.len().to_string();
        let group_count = result.groups.len().to_string();
        source_name.map_or_else(
            || {
                i18n_f(
                    "Successfully imported {} connection(s) and {} group(s).",
                    &[&conn_count, &group_count],
                )
            },
            |name| {
                i18n_f(
                    "Successfully imported {} connection(s) and {} group(s).\nConnections will be added to '{} Import' group.",
                    &[&conn_count, &group_count, name],
                )
            },
        )
    }

    /// Translates one warning produced by `rustconn-core` into display text.
    ///
    /// `rustconn-core` is GUI-free and carries no i18n, so it hands the dialog
    /// a typed reason and the msgid literals live here, where `xgettext` can
    /// extract them. Every literal must stay byte-identical to
    /// `ImportWarning::message()` in `rustconn-core`.
    #[must_use]
    pub fn format_warning(warning: &ImportWarning) -> String {
        match warning {
            ImportWarning::PasswordsEncrypted { source_name } => i18n_f(
                "Passwords were not imported: {} keeps them encrypted inside the document. The affected connections ask for a password on connect.",
                &[source_name],
            ),
            ImportWarning::InlineCaCertificateSaved { path } => i18n_f(
                "Inline CA certificate saved to {}",
                &[&path.display().to_string()],
            ),
            ImportWarning::ConnectionAutomation {
                connection_name,
                task_count,
                expect_rule_count,
            } => i18n_f(
                "Connection '{}' has {} automation task(s) and {} expect rule(s) — review before running",
                &[
                    connection_name,
                    &task_count.to_string(),
                    &expect_rule_count.to_string(),
                ],
            ),
            ImportWarning::PortIgnored {
                connection_name,
                rejected_port,
                port,
            } => i18n_f(
                "Connection '{}': ignored unusable Port '{}', using port {}",
                &[connection_name, rejected_port, &port.to_string()],
            ),
            ImportWarning::CloudSyncImportMode => {
                i18n("Imported as Cloud Sync group (Import mode). Use Sync Now to keep it updated.")
            }
            ImportWarning::TemplatesNotImported { count } => i18n_f(
                "{} template(s) skipped (not supported in batch import)",
                &[&count.to_string()],
            ),
            ImportWarning::ClustersNotImported { count } => i18n_f(
                "{} cluster(s) skipped (not supported in batch import)",
                &[&count.to_string()],
            ),
            ImportWarning::VariablesNotImported { count } => i18n_f(
                "{} variable(s) skipped (not supported in batch import)",
                &[&count.to_string()],
            ),
            ImportWarning::PasswordNotDecrypted { connection_name } => i18n_f(
                "Connection '{}': its saved password could not be decrypted, so it was not imported. The connection asks for a password on connect.",
                &[connection_name],
            ),
            ImportWarning::PasswordNotInConfig { connection_name } => i18n_f(
                "Connection '{}': Ásbrú does not keep its password in its config file, so it was not imported. The connection asks for a password on connect.",
                &[connection_name],
            ),
            ImportWarning::FtpImportedAsSftp { connection_name } => i18n_f(
                "Connection '{}' was an FTP session, imported as SFTP — RustConn has no FTP client. Check the port (SFTP uses 22), the credentials and whether the server speaks SFTP before connecting.",
                &[connection_name],
            ),
            ImportWarning::RemminaKeyringUnavailable => i18n(
                "Remmina passwords were not imported: the Secret Service (GNOME Keyring, KWallet or KeePassXC) is not reachable from RustConn. Start or unlock it, or allow access to org.freedesktop.secrets in a sandbox, and import again. The connections ask for a password on connect.",
            ),
            ImportWarning::ConnectionNameEmpty { position } => i18n_f(
                "Connection {} has no name. It was imported as it is; give it a name.",
                &[&position.to_string()],
            ),
            ImportWarning::ConnectionHostEmpty { connection_name } => i18n_f(
                "Connection '{}' has no host. It was imported as it is; set a host before connecting.",
                &[connection_name],
            ),
            ImportWarning::ConnectionPortZero { connection_name } => i18n_f(
                "Connection '{}' has port 0. It was imported as it is; set a port before connecting.",
                &[connection_name],
            ),
            ImportWarning::JumpHostMissing { connection_name } => i18n_f(
                "Connection '{}' uses a jump host that is not part of this import. It was imported as it is; check its jump host before connecting.",
                &[connection_name],
            ),
            ImportWarning::SshTunnelNotImported { connection_name } => i18n_f(
                "Connection '{}' uses an SSH tunnel that could not be imported as a jump host. It was imported without it; set a jump host before connecting.",
                &[connection_name],
            ),
            ImportWarning::GroupNameEmpty { position } => i18n_f(
                "Group {} has no name. It was imported as it is; give it a name.",
                &[&position.to_string()],
            ),
            ImportWarning::SnippetIncomplete { position } => i18n_f(
                "Snippet {} has no name or no command. It was imported as it is; complete it before running.",
                &[&position.to_string()],
            ),
        }
    }

    /// Formats import result details into a displayable string
    #[must_use]
    pub fn format_import_details(result: &ImportResult) -> String {
        use std::fmt::Write;
        let mut details = String::new();

        // List imported connections
        if !result.connections.is_empty() {
            details.push_str(&i18n("Imported connections:"));
            details.push('\n');
            for conn in &result.connections {
                let _ = writeln!(details, "  • {} ({}:{})", conn.name, conn.host, conn.port);
            }
            details.push('\n');
        }

        // List skipped entries
        if !result.skipped.is_empty() {
            let _ = writeln!(
                details,
                "{}",
                i18n_f("Skipped {} entries:", &[&result.skipped.len().to_string()])
            );
            for skipped in &result.skipped {
                let _ = writeln!(details, "  • {}: {}", skipped.identifier, skipped.reason);
            }
            details.push('\n');
        }

        // List warnings about limitations of the source format
        if !result.warnings.is_empty() {
            let _ = writeln!(
                details,
                "{}",
                i18n_f("Warnings ({}):", &[&result.warnings.len().to_string()])
            );
            for warning in &result.warnings {
                let _ = writeln!(details, "  • {}", Self::format_warning(warning));
            }
            details.push('\n');
        }

        // List errors
        if !result.errors.is_empty() {
            let _ = writeln!(
                details,
                "{}",
                i18n_f("Errors ({}):", &[&result.errors.len().to_string()])
            );
            for error in &result.errors {
                let _ = writeln!(details, "  • {error}");
            }
        }

        if details.is_empty() {
            details = i18n("No connections found in the selected source.");
        }

        details
    }

    /// Gives the dialog the saved connections the review compares against.
    pub fn set_existing_connections(&self, connections: Vec<Connection>) {
        *self.existing.borrow_mut() = connections;
    }

    /// Takes the pending result, keeping only what the review left ticked, and the
    /// saved connections the review left ticked for an update.
    fn confirmed_result(
        result_cell: &Rc<RefCell<Option<ImportResult>>>,
        review: &preview::ReviewParts,
    ) -> Option<(ImportResult, Vec<super::ImportUpdate>)> {
        let result = result_cell.borrow_mut().take()?;
        let updates = preview::planned_updates(review);
        let preview = review.cell.borrow_mut().take();
        Some((
            match preview {
                Some(p) => p.confirmed_result(result),
                None => result,
            },
            updates,
        ))
    }

    /// Fills the result page: the review list when the import found
    /// connections, otherwise the plain outcome with a Close button.
    #[expect(
        clippy::too_many_arguments,
        reason = "mirrors the widgets of the result page 1:1"
    )]
    fn show_review(
        review: &preview::ReviewParts,
        result_cell: &Rc<RefCell<Option<ImportResult>>>,
        existing: &[Connection],
        source_name: &str,
        header: &Label,
        summary: &Label,
        details: &Label,
        import_button: &Button,
        cancel_button: &Button,
    ) {
        let guard = result_cell.borrow();
        let Some(result) = guard.as_ref() else { return };
        *review.cell.borrow_mut() = None;

        if result.connections.is_empty() {
            // Nothing to choose from. File importers always write a
            // "Successfully imported" line, so replace it with a truthful one.
            let outcome = empty_outcome(result);
            header.set_text(&outcome.title);
            summary.set_text(&outcome.summary);
            while let Some(child) = review.container.first_child() {
                review.container.remove(&child);
            }
            if outcome.importable {
                set_primary_action(&import_button, &i18n("Import"));
                cancel_button.set_visible(true);
            } else {
                set_primary_action(&import_button, &i18n("Close"));
                cancel_button.set_visible(false);
            }
            import_button.set_sensitive(true);
            return;
        }

        header.set_text(&i18n("Review Import"));
        details.set_text(&preview::format_notes(result, Self::format_warning));
        summary.set_text("");
        set_primary_action(&import_button, &i18n("Import"));
        cancel_button.set_visible(true);
        preview::populate(review, result, existing, source_name);
    }

    /// Runs the dialog and calls the callback with the result
    ///
    /// The import button is wired to:
    /// 1. Get the selected source via `get_selected_source()`
    /// 2. Perform import via `do_import()`
    /// 3. Display results via `show_results()`
    pub fn run<F: Fn(Option<ImportResult>) + 'static>(&self, cb: F) {
        // Store callback
        *self.on_complete.borrow_mut() = Some(Box::new(cb));

        let dialog = self.dialog.clone();
        let stack = self.stack.clone();
        let source_list = self.source_list.clone();
        let progress_bar = self.progress_bar.clone();
        let progress_label = self.progress_label.clone();
        let result_label = self.result_label.clone();
        let result_details = self.result_details.clone();
        let import_button = self.import_button.clone();
        let result_cell = self.result.clone();
        let on_complete = self.on_complete.clone();

        // Closing from the result page (Esc, ✕) applies the import exactly as
        // "Done" does, so the "Successfully imported" summary stays true. Done
        // takes the result first, which makes this a no-op after it.
        {
            let result_cell = result_cell.clone();
            let on_complete = on_complete.clone();
            dialog.connect_closed(move |_| {
                let pending = result_cell.borrow_mut().take();
                if pending.is_some()
                    && let Some(ref cb) = *on_complete.borrow()
                {
                    cb(pending);
                }
            });
        }

        // Wire import button click to do_import()
        import_button.connect_clicked(move |btn| {
            let current_page = stack.visible_child_name();

            if current_page.as_deref() == Some("result") {
                // Done - close dialog
                if let Some(ref cb) = *on_complete.borrow() {
                    cb(result_cell.borrow_mut().take());
                }
                dialog.close();
                return;
            }

            // Get selected source using get_selected_source() pattern
            let source_id = source_list.selected_row().and_then(|row| {
                let name = row.widget_name();
                if name.is_empty() {
                    None
                } else {
                    Some(name.to_string())
                }
            });

            if let Some(source_id) = source_id {
                // Show progress page
                stack.set_visible_child_name("progress");
                btn.set_sensitive(false);
                progress_bar.set_fraction(0.0);

                let display_name = Self::get_source_display_name(&source_id);
                progress_label.set_text(&i18n_f("Importing from {}…", &[&display_name]));

                // Run import on a background thread to avoid blocking the GTK
                // main loop (file I/O, virsh subprocess, argon2 can take seconds).
                progress_bar.pulse();
                let progress_bar_c = progress_bar.clone();
                let progress_label_c = progress_label.clone();
                let result_label_c = result_label.clone();
                let result_details_c = result_details.clone();
                let result_cell_c = result_cell.clone();
                let stack_c = stack.clone();
                let btn_c = btn.clone();
                let source_id_owned = source_id.clone();
                crate::utils::spawn_blocking_with_callback(
                    move || Self::do_import_blocking(&source_id_owned),
                    move |result| {
                        progress_bar_c.set_fraction(1.0);
                        progress_label_c.set_text(&i18n("Import complete"));

                        // Show results — distinguish success from failure
                        result_label_c.set_text(&Self::format_summary(&result, None));

                        let details = Self::format_import_details(&result);
                        result_details_c.set_text(&details);

                        *result_cell_c.borrow_mut() = Some(result);
                        stack_c.set_visible_child_name("result");
                        set_primary_action(&btn_c, &i18n("Import"));
                        btn_c.set_sensitive(true);
                    },
                );
            }
        });

        self.dialog.present(self.parent.as_ref());
    }

    /// Runs the dialog and calls the callback with the result and source name
    ///
    /// Similar to `run()` but also provides the source name to the callback.
    /// The import button is wired to:
    /// 1. Get the selected source via `get_selected_source()`
    /// 2. Perform import via `do_import()`
    /// 3. Display results via `show_results_with_source()`
    #[expect(
        clippy::too_many_lines,
        reason = "long match/dispatch over many enum variants; splitting per variant only relocates the boilerplate"
    )]
    pub fn run_with_source<
        F: Fn(Option<ImportResult>, String, Vec<super::ImportUpdate>) + 'static,
    >(
        &self,
        cb: F,
    ) {
        // Store callback
        *self.on_complete_with_source.borrow_mut() = Some(Box::new(cb));

        let dialog = self.dialog.clone();
        let stack = self.stack.clone();
        let source_list = self.source_list.clone();
        let progress_bar = self.progress_bar.clone();
        let progress_label = self.progress_label.clone();
        let result_label = self.result_label.clone();
        let result_details = self.result_details.clone();
        let import_button = self.import_button.clone();
        let result_cell = self.result.clone();
        let source_name_cell = self.source_name.clone();
        let on_complete_with_source = self.on_complete_with_source.clone();
        let parent_window = self.parent.clone();
        let review = self.review.clone();
        let existing = self.existing.clone();
        let result_header = self.result_header.clone();
        let cancel_button = self.cancel_button.clone();

        // Review step: whichever importer filled the result and switched to
        // the result page, list what it found and let the user pick. Runs in
        // an idle so the importer's own code has finished setting its texts.
        {
            let review = review.clone();
            let existing = existing.clone();
            let result_cell = result_cell.clone();
            let source_name_cell = source_name_cell.clone();
            let result_label = result_label.clone();
            let result_details = result_details.clone();
            let import_button = import_button.clone();
            let cancel_button = cancel_button.clone();
            let result_header = result_header.clone();
            self.stack.connect_visible_child_name_notify(move |stack| {
                if stack.visible_child_name().as_deref() != Some("result") {
                    return;
                }
                let review = review.clone();
                let existing = existing.clone();
                let result_cell = result_cell.clone();
                let source_name_cell = source_name_cell.clone();
                let result_label = result_label.clone();
                let result_details = result_details.clone();
                let import_button = import_button.clone();
                let cancel_button = cancel_button.clone();
                let result_header = result_header.clone();
                gtk4::glib::idle_add_local_once(move || {
                    Self::show_review(
                        &review,
                        &result_cell,
                        &existing.borrow(),
                        &source_name_cell.borrow(),
                        &result_header,
                        &result_label,
                        &result_details,
                        &import_button,
                        &cancel_button,
                    );
                });
            });
        }

        cancel_button.connect_clicked({
            let dialog = dialog.clone();
            move |_| {
                dialog.close();
            }
        });

        // Closing the dialog (Cancel, Esc, ✕) never imports: only the Import
        // button on the review page does. The pending result is dropped.
        dialog.connect_closed({
            let result_cell = result_cell.clone();
            let review = review.clone();
            move |_| {
                result_cell.borrow_mut().take();
                review.cell.borrow_mut().take();
            }
        });

        // Wire import button click to do_import()
        import_button.connect_clicked(move |btn| {
            let current_page = stack.visible_child_name();

            if current_page.as_deref() == Some("result") {
                // Import the ticked entries and close the dialog
                if let Some(ref cb) = *on_complete_with_source.borrow() {
                    let source = source_name_cell.borrow().clone();
                    // An import that found nothing only closes.
                    let (result, updates) = Self::confirmed_result(&result_cell, &review)
                        .map_or((None, Vec::new()), |(r, u)| (Some(r), u));
                    let result = result.filter(|r| {
                        !(updates.is_empty()
                            && r.connections.is_empty()
                            && r.groups.is_empty()
                            && r.snippets.is_empty()
                            && r.smart_folders.is_empty())
                    });
                    if result.is_some() {
                        cb(result, source, updates);
                    }
                }
                dialog.close();
                return;
            }

            // Get selected source using get_selected_source() pattern
            let source_id = source_list.selected_row().and_then(|row| {
                let name = row.widget_name();
                if name.is_empty() {
                    None
                } else {
                    Some(name.to_string())
                }
            });

            if let Some(source_id) = source_id {
                // Show progress page
                stack.set_visible_child_name("progress");
                btn.set_sensitive(false);
                progress_bar.set_fraction(0.0);

                let display_name = Self::get_source_display_name(&source_id);
                progress_label.set_text(&i18n_f("Importing from {}…", &[&display_name]));

                // Handle special case for file-based import
                if source_id == "ssh_config_file" {
                    Self::handle_ssh_config_file_import(
                        parent_window.as_ref(),
                        &stack,
                        &progress_bar,
                        &progress_label,
                        &result_label,
                        &result_details,
                        &result_cell,
                        &source_name_cell,
                        btn,
                    );
                    return;
                }

                if source_id == "asbru_file" {
                    Self::handle_asbru_file_import(
                        parent_window.as_ref(),
                        &stack,
                        &progress_bar,
                        &progress_label,
                        &result_label,
                        &result_details,
                        &result_cell,
                        &source_name_cell,
                        btn,
                    );
                    return;
                }

                if source_id == "ansible_file" {
                    Self::handle_ansible_file_import(
                        parent_window.as_ref(),
                        &stack,
                        &progress_bar,
                        &progress_label,
                        &result_label,
                        &result_details,
                        &result_cell,
                        &source_name_cell,
                        btn,
                    );
                    return;
                }

                if source_id == "native_file" {
                    Self::handle_native_file_import(
                        parent_window.as_ref(),
                        &stack,
                        &progress_bar,
                        &progress_label,
                        &result_label,
                        &result_details,
                        &result_cell,
                        &source_name_cell,
                        btn,
                    );
                    return;
                }

                if source_id == "royalts_file" {
                    Self::handle_royalts_file_import(
                        parent_window.as_ref(),
                        &stack,
                        &progress_bar,
                        &progress_label,
                        &result_label,
                        &result_details,
                        &result_cell,
                        &source_name_cell,
                        btn,
                    );
                    return;
                }

                if source_id == "rdm_file" {
                    Self::handle_rdm_file_import(
                        parent_window.as_ref(),
                        &stack,
                        &progress_bar,
                        &progress_label,
                        &result_label,
                        &result_details,
                        &result_cell,
                        &source_name_cell,
                        btn,
                    );
                    return;
                }

                if source_id == "mobaxterm_file" {
                    Self::handle_mobaxterm_file_import(
                        parent_window.as_ref(),
                        &stack,
                        &progress_bar,
                        &progress_label,
                        &result_label,
                        &result_details,
                        &result_cell,
                        &source_name_cell,
                        btn,
                    );
                    return;
                }

                if source_id == "putty_file" {
                    Self::handle_putty_file_import(
                        parent_window.as_ref(),
                        &stack,
                        &progress_bar,
                        &progress_label,
                        &result_label,
                        &result_details,
                        &result_cell,
                        &source_name_cell,
                        btn,
                    );
                    return;
                }

                if source_id == "mremoteng_file" {
                    Self::handle_mremoteng_file_import(
                        parent_window.as_ref(),
                        &stack,
                        &progress_bar,
                        &progress_label,
                        &result_label,
                        &result_details,
                        &result_cell,
                        &source_name_cell,
                        btn,
                    );
                    return;
                }

                if source_id == "libvirt_file" {
                    Self::handle_libvirt_file_import(
                        parent_window.as_ref(),
                        &stack,
                        &progress_bar,
                        &progress_label,
                        &result_label,
                        &result_details,
                        &result_cell,
                        &source_name_cell,
                        btn,
                    );
                    return;
                }

                if source_id == "vv_file" {
                    Self::handle_vv_file_import(
                        parent_window.as_ref(),
                        &stack,
                        &progress_bar,
                        &progress_label,
                        &result_label,
                        &result_details,
                        &result_cell,
                        &source_name_cell,
                        btn,
                    );
                    return;
                }

                if source_id == "rdp_file" {
                    Self::handle_rdp_file_import(
                        parent_window.as_ref(),
                        &stack,
                        &progress_bar,
                        &progress_label,
                        &result_label,
                        &result_details,
                        &result_cell,
                        &source_name_cell,
                        btn,
                    );
                    return;
                }

                if source_id == "csv_file" {
                    Self::handle_csv_file_import(
                        parent_window.as_ref(),
                        &stack,
                        &progress_bar,
                        &progress_label,
                        &result_label,
                        &result_details,
                        &result_cell,
                        &source_name_cell,
                        btn,
                    );
                    return;
                }

                if source_id == "multi_file" {
                    Self::handle_multi_file_import(
                        parent_window.as_ref(),
                        &stack,
                        &progress_bar,
                        &progress_label,
                        &result_label,
                        &result_details,
                        &result_cell,
                        &source_name_cell,
                        btn,
                    );
                    return;
                }

                // Run import on a background thread to avoid blocking
                // the GTK main loop.
                progress_bar.pulse();
                let progress_bar_c = progress_bar.clone();
                let progress_label_c = progress_label.clone();
                let result_label_c = result_label.clone();
                let result_details_c = result_details.clone();
                let result_cell_c = result_cell.clone();
                let source_name_cell_c = source_name_cell.clone();
                let stack_c = stack.clone();
                let btn_c = btn.clone();
                let display_name_c = display_name.clone();
                let source_id_owned = source_id.clone();
                crate::utils::spawn_blocking_with_callback(
                    move || Self::do_import_blocking(&source_id_owned),
                    move |result| {
                        // Store source name
                        *source_name_cell_c.borrow_mut() = display_name_c.clone();

                        progress_bar_c.set_fraction(1.0);
                        progress_label_c.set_text(&i18n("Import complete"));

                        // Show results — distinguish success from failure
                        result_label_c
                            .set_text(&Self::format_summary(&result, Some(&display_name_c)));

                        let details = Self::format_import_details(&result);
                        result_details_c.set_text(&details);

                        *result_cell_c.borrow_mut() = Some(result);
                        stack_c.set_visible_child_name("result");
                        set_primary_action(&btn_c, &i18n("Import"));
                        btn_c.set_sensitive(true);
                    },
                );
            }
        });

        // Double-click on source row triggers import
        let gesture = gtk4::GestureClick::new();
        gesture.set_button(1); // Left mouse button
        let import_button_dblclick = self.import_button.clone();
        let source_list_dblclick = self.source_list.clone();
        gesture.connect_pressed(move |gesture, n_press, _x, y| {
            if n_press == 2 {
                // Double-click
                if let Some(row) = source_list_dblclick.row_at_y(y as i32) {
                    // Only trigger if row is sensitive (available)
                    if row.is_sensitive() {
                        import_button_dblclick.emit_clicked();
                    }
                }
                gesture.set_state(gtk4::EventSequenceState::Claimed);
            }
        });
        self.source_list.add_controller(gesture);

        self.dialog.present(self.parent.as_ref());
    }

    /// Returns a reference to the underlying dialog
    #[must_use]
    pub const fn dialog(&self) -> &adw::Dialog {
        &self.dialog
    }

    /// Creates a progress reporter that updates the dialog's progress bar
    ///
    /// This method creates a `LocalProgressReporter` that updates the
    /// progress bar and label in the import dialog during import operations.
    ///
    /// # Arguments
    ///
    /// * `progress_bar` - The progress bar to update
    /// * `progress_label` - The label to update with status messages
    /// * `cancelled` - Shared cancellation flag
    ///
    /// # Returns
    ///
    /// A `LocalProgressReporter` that can be used for progress updates.
    #[must_use]
    pub fn create_progress_reporter(
        progress_bar: &ProgressBar,
        progress_label: &Label,
        cancelled: Rc<Cell<bool>>,
    ) -> LocalProgressReporter<impl Fn(usize, usize, &str)> {
        let bar = progress_bar.clone();
        let label = progress_label.clone();

        LocalProgressReporter::with_cancel_flag(
            move |current, total, message| {
                let fraction = if total > 0 {
                    current as f64 / total as f64
                } else {
                    0.0
                };
                bar.set_fraction(fraction);
                bar.set_text(Some(&format!("{current}/{total}")));
                label.set_text(message);

                // Process pending GTK events to keep UI responsive
                while gtk4::glib::MainContext::default().iteration(false) {}
            },
            cancelled,
        )
    }

    /// Performs import with progress reporting
    ///
    /// This method performs the import operation, updating the progress bar
    /// during the operation. Since GTK widgets are not thread-safe, we use
    /// a local progress reporter that updates the UI directly.
    ///
    /// # Arguments
    ///
    /// * `source_id` - The ID of the import source
    /// * `progress_bar` - The progress bar to update
    /// * `progress_label` - The label to update with status messages
    ///
    /// # Returns
    ///
    /// The import result containing connections, groups, skipped entries, and errors.
    #[must_use]
    pub fn do_import_with_progress(
        source_id: &str,
        progress_bar: &ProgressBar,
        progress_label: &Label,
    ) -> ImportResult {
        let cancelled = Rc::new(Cell::new(false));
        let reporter = Self::create_progress_reporter(progress_bar, progress_label, cancelled);

        // Report start of import
        reporter.report(0, 1, &i18n_f("Starting import from {}…", &[source_id]));

        let result = match source_id {
            "ssh_config" => {
                let importer = SshConfigImporter::new();
                let paths = importer.default_paths();
                let total = paths.len().max(1);

                for (i, path) in paths.iter().enumerate() {
                    reporter.report(
                        i,
                        total,
                        &i18n_f("Importing from {}…", &[&path.display().to_string()]),
                    );
                    if reporter.is_cancelled() {
                        return ImportResult::default();
                    }
                }

                Self::import_or_error(importer.import(), "SSH config")
            }
            "asbru" => {
                let importer = AsbruImporter::new().with_password_import(true);
                let paths = importer.default_paths();
                let total = paths.len().max(1);

                for (i, path) in paths.iter().enumerate() {
                    reporter.report(
                        i,
                        total,
                        &i18n_f("Importing from {}…", &[&path.display().to_string()]),
                    );
                    if reporter.is_cancelled() {
                        return ImportResult::default();
                    }
                }

                Self::import_or_error(importer.import(), "Asbru-CM")
            }
            "remmina" => {
                let importer = RemminaImporter::new();
                let paths = importer.default_paths();
                let total = paths.len().max(1);

                for (i, path) in paths.iter().enumerate() {
                    reporter.report(
                        i,
                        total,
                        &i18n_f("Importing from {}…", &[&path.display().to_string()]),
                    );
                    if reporter.is_cancelled() {
                        return ImportResult::default();
                    }
                }

                Self::import_or_error(importer.import(), "Remmina")
            }
            "ansible" => {
                let importer = AnsibleInventoryImporter::new();
                let paths = importer.default_paths();
                let total = paths.len().max(1);

                for (i, path) in paths.iter().enumerate() {
                    reporter.report(
                        i,
                        total,
                        &i18n_f("Importing from {}…", &[&path.display().to_string()]),
                    );
                    if reporter.is_cancelled() {
                        return ImportResult::default();
                    }
                }

                Self::import_or_error(importer.import(), "Ansible inventory")
            }
            "libvirt" => {
                let importer = LibvirtXmlImporter::new();
                let paths = importer.default_paths();
                let total = paths.len().max(1);

                for (i, path) in paths.iter().enumerate() {
                    reporter.report(
                        i,
                        total,
                        &i18n_f("Importing from {}…", &[&path.display().to_string()]),
                    );
                    if reporter.is_cancelled() {
                        return ImportResult::default();
                    }
                }

                Self::import_or_error(importer.import(), "Libvirt")
            }
            "libvirt_daemon" => {
                reporter.report(0, 1, &i18n("Querying libvirt daemon…"));
                if reporter.is_cancelled() {
                    return ImportResult::default();
                }

                let importer = LibvirtDaemonImporter::new();
                Self::import_or_error(importer.import(), "Libvirt Daemon")
            }
            _ => ImportResult::default(),
        };

        // Report completion
        reporter.report(1, 1, &i18n("Import complete"));
        result
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use rustconn_core::error::ImportError;
    use rustconn_core::import::{ImportResult, ImportWarning, SkippedEntry};
    use rustconn_core::models::{Connection, ConnectionGroup, ProtocolConfig, Snippet, SshConfig};

    use super::{EmptyOutcome, ImportDialog, empty_outcome};

    /// The header button carries an explicit accessible Label, so a direct
    /// `set_label` would leave tooltip and Label stale. Widgets cannot be
    /// realized in unit tests, hence this source-level guard.
    #[test]
    fn primary_button_text_only_changes_through_set_primary_action() {
        for (name, src) in [
            ("mod.rs", include_str!("mod.rs")),
            ("sources.rs", include_str!("sources.rs")),
        ] {
            for (i, line) in src.lines().enumerate() {
                let direct = ["btn_clone", "btn_c", "import_button"]
                    .iter()
                    .any(|b| line.contains(&format!("{b}.set_label(")));
                assert!(!direct, "{name}:{}: use set_primary_action", i + 1);
            }
        }
    }

    fn assert_truthful(o: &EmptyOutcome) {
        assert!(
            !o.summary.contains("Successfully"),
            "an empty result must not claim success: {}",
            o.summary
        );
    }

    #[test]
    fn nothing_found_is_complete_and_closes() {
        let o = empty_outcome(&ImportResult::new());
        assert_truthful(&o);
        assert_eq!(o.title, "Import Complete");
        assert!(!o.importable);
    }

    #[test]
    fn errors_only_is_failed_and_closes() {
        let mut r = ImportResult::new();
        r.add_error(parse_error("bad file"));
        let o = empty_outcome(&r);
        assert_truthful(&o);
        assert_eq!(o.title, "Import Failed");
        assert!(!o.importable);
    }

    #[test]
    fn groups_only_waits_for_confirmation() {
        let mut r = ImportResult::new();
        r.groups.push(ConnectionGroup::new("g".to_string()));
        let o = empty_outcome(&r);
        assert_truthful(&o);
        assert_eq!(o.title, "Review Import");
        assert!(o.importable);
        assert!(
            o.summary.contains("No connections were found"),
            "{}",
            o.summary
        );
    }

    #[test]
    fn other_content_only_waits_for_confirmation() {
        let mut r = ImportResult::new();
        r.snippets
            .push(Snippet::new("s".to_string(), "ls".to_string()));
        let o = empty_outcome(&r);
        assert_truthful(&o);
        assert!(o.importable);
        assert!(!o.summary.contains("Nothing was imported"), "{}", o.summary);
    }

    #[test]
    fn errors_with_groups_do_not_say_failed_beside_import() {
        let mut r = ImportResult::new();
        r.add_error(parse_error("bad entry"));
        r.groups.push(ConnectionGroup::new("g".to_string()));
        let o = empty_outcome(&r);
        assert_truthful(&o);
        assert_eq!(o.title, "Review Import");
        assert!(o.importable);
    }

    #[test]
    fn connections_keep_the_success_summary() {
        let mut r = ImportResult::new();
        r.add_connection(ssh_connection("a", "a.example.com", 22));
        assert_eq!(
            ImportDialog::format_summary(&r, None),
            "Successfully imported 1 connection(s) and 0 group(s)."
        );
    }

    fn ssh_connection(name: &str, host: &str, port: u16) -> Connection {
        Connection::new(
            name.to_string(),
            host.to_string(),
            port,
            ProtocolConfig::Ssh(SshConfig::default()),
        )
    }

    fn parse_error(reason: &str) -> ImportError {
        ImportError::ParseError {
            source_name: "Royal TS".to_string(),
            reason: reason.to_string(),
        }
    }

    #[test]
    fn details_list_imported_connections() {
        let mut result = ImportResult::new();
        result.add_connection(ssh_connection("web01", "web01.example.com", 22));
        result.add_connection(ssh_connection("db01", "db01.example.com", 2222));

        let details = ImportDialog::format_import_details(&result);
        assert!(details.contains("Imported connections:"), "{details}");
        assert!(
            details.contains("• web01 (web01.example.com:22)"),
            "{details}"
        );
        assert!(
            details.contains("• db01 (db01.example.com:2222)"),
            "{details}"
        );
        assert!(!details.contains("Warnings ("), "{details}");
        assert!(!details.contains("Errors ("), "{details}");
        assert!(!details.contains("No connections found"), "{details}");

        assert_eq!(
            ImportDialog::format_summary(&result, None),
            "Successfully imported 2 connection(s) and 0 group(s)."
        );
    }

    /// A result with nothing but warnings used to be summarised as
    /// "Successfully imported 0 connection(s) and 0 group(s)." above the very
    /// warnings explaining that nothing arrived.
    #[test]
    fn warnings_only_summary_agrees_with_the_details() {
        let mut result = ImportResult::new();
        result.add_warning(ImportWarning::PasswordsEncrypted {
            source_name: "Royal TS",
        });

        let summary = ImportDialog::format_summary(&result, Some("Royal TS"));
        assert!(!summary.contains("Successfully imported"), "{summary}");
        assert!(!summary.contains("Import failed"), "{summary}");
        assert_eq!(summary, "Nothing was imported. See the 1 warning(s) below.");

        let details = ImportDialog::format_import_details(&result);
        assert!(details.contains("Warnings (1):"), "{details}");
        assert!(
            details.contains("Passwords were not imported: Royal TS keeps them encrypted"),
            "{details}"
        );
        // The details are not empty, so the "nothing found" fallback must not
        // fire and contradict the warning list.
        assert!(!details.contains("No connections found"), "{details}");
    }

    #[test]
    fn details_list_warnings_and_errors_together() {
        let mut result = ImportResult::new();
        result.add_warning(ImportWarning::InlineCaCertificateSaved {
            path: PathBuf::from("/tmp/ca-0123.pem"),
        });
        result.add_error(parse_error("unexpected end of document"));

        let details = ImportDialog::format_import_details(&result);
        assert!(details.contains("Warnings (1):"), "{details}");
        assert!(
            details.contains("• Inline CA certificate saved to /tmp/ca-0123.pem"),
            "{details}"
        );
        assert!(details.contains("Errors (1):"), "{details}");
        assert!(details.contains("unexpected end of document"), "{details}");

        // An error outranks a warning: the import still failed.
        assert_eq!(
            ImportDialog::format_summary(&result, None),
            "Import failed with 1 error(s). No connections were imported."
        );
    }

    #[test]
    fn details_sections_keep_a_fixed_order() {
        let mut result = ImportResult::new();
        result.add_connection(ssh_connection("web01", "web01.example.com", 22));
        result.add_skipped(SkippedEntry::new("no-host", "Missing host"));
        result.add_warning(ImportWarning::TemplatesNotImported { count: 3 });
        result.add_error(parse_error("truncated"));

        let details = ImportDialog::format_import_details(&result);
        let offset = |needle: &str| {
            details
                .find(needle)
                .unwrap_or_else(|| panic!("missing section {needle} in:\n{details}"))
        };

        let connections = offset("Imported connections:");
        let skipped = offset("Skipped 1 entries:");
        let warnings = offset("Warnings (1):");
        let errors = offset("Errors (1):");

        assert!(
            connections < skipped && skipped < warnings && warnings < errors,
            "sections must read connections, skipped, warnings, errors:\n{details}"
        );
        assert!(
            details.contains("• 3 template(s) skipped (not supported in batch import)"),
            "{details}"
        );
    }

    #[test]
    fn empty_result_falls_back_to_the_nothing_found_message() {
        let result = ImportResult::new();

        assert_eq!(
            ImportDialog::format_import_details(&result),
            "No connections found in the selected source."
        );
        // An empty import (no connections, no groups, no warnings) must NOT
        // read as a zero-count success — that is exactly what made #368 look
        // like it worked. format_summary now says nothing was imported.
        assert_eq!(
            ImportDialog::format_summary(&result, None),
            "Nothing was imported — no connections were found in the source."
        );
    }

    /// Every literal in `format_warning` must match `ImportWarning::message()`
    /// byte for byte, or `xgettext` extracts a msgid the dialog never looks up
    /// and the warning stays untranslated forever. Untranslated `i18n_f`
    /// substitutes placeholders exactly like the core `Display` impl, so
    /// equality here is the check.
    #[test]
    fn warning_literals_match_the_core_msgids() {
        let warnings = [
            ImportWarning::PasswordsEncrypted {
                source_name: "Royal TS",
            },
            ImportWarning::InlineCaCertificateSaved {
                path: PathBuf::from("/tmp/ca.pem"),
            },
            ImportWarning::ConnectionAutomation {
                connection_name: "web01".to_string(),
                task_count: 2,
                expect_rule_count: 1,
            },
            ImportWarning::PortIgnored {
                connection_name: "typo".to_string(),
                rejected_port: "70000".to_string(),
                port: 22,
            },
            ImportWarning::CloudSyncImportMode,
            ImportWarning::RemminaKeyringUnavailable,
            ImportWarning::TemplatesNotImported { count: 1 },
            ImportWarning::ClustersNotImported { count: 2 },
            ImportWarning::VariablesNotImported { count: 3 },
            ImportWarning::ConnectionNameEmpty { position: 2 },
            ImportWarning::ConnectionHostEmpty {
                connection_name: "a".to_string(),
            },
            ImportWarning::ConnectionPortZero {
                connection_name: "a".to_string(),
            },
            ImportWarning::JumpHostMissing {
                connection_name: "a".to_string(),
            },
            ImportWarning::SshTunnelNotImported {
                connection_name: "a".to_string(),
            },
            ImportWarning::GroupNameEmpty { position: 1 },
            ImportWarning::SnippetIncomplete { position: 1 },
        ];

        for warning in &warnings {
            assert_eq!(
                ImportDialog::format_warning(warning),
                warning.to_string(),
                "dialog literal drifted from the core msgid for {warning:?}"
            );
        }
    }
}
