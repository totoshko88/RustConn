//! "Copy" menu actions: put one field of a connection on the clipboard.
//!
//! Every entry is addressed by connection id, never by the sidebar selection,
//! so the same action serves the sidebar, a smart folder and a session tab
//! (issue #357). Which fields a connection offers, and their text, is decided
//! in `rustconn_core::connection::copy_field`.

use rustconn_core::connection::{
    CopyField, copy_fields, copy_text, resolve_jump_chain, resolve_proxy_jump_value,
};
use rustconn_core::models::{Connection, ConnectionGroup, PasswordSource};
use secrecy::ExposeSecret;
use zeroize::Zeroizing;

use std::cell::RefCell;
use std::rc::Weak;

use super::*;
use crate::i18n::{i18n, i18n_f};

/// Seconds after which a copied secret is removed from the clipboard, if the
/// clipboard still holds it. Long enough to paste into a login form, short
/// enough that it does not linger for the next paste.
const SECRET_CLIPBOARD_TTL_SECS: u32 = 30;

// "Password copied (auto-clears in 30s)" is an existing, fully translated
// string shared with the password generator, so it names the number instead
// of taking it as a placeholder. Changing the TTL means changing that string.
const _: () = assert!(SECRET_CLIPBOARD_TTL_SECS == 30);

/// Name of the parameterised copy action, without the `win.` prefix.
pub(crate) const COPY_FIELD_ACTION: &str = "copy-connection-field";

/// Name of the no-argument action that copies the active tab's address,
/// without the `win.` prefix.
pub(crate) const COPY_ADDRESS_ACTION: &str = "copy-connection-address";

/// One entry of a "Copy" menu, ready to render.
#[derive(Debug, Clone)]
pub(crate) struct CopyMenuEntry {
    /// The translated label shown in the menu.
    pub(crate) label: String,
    /// Target of [`COPY_FIELD_ACTION`]: `"<connection id>|<field key>"`.
    pub(crate) target: String,
    /// Whether this is a custom property, so a separator can set them apart.
    pub(crate) is_property: bool,
}

/// Builds the "Copy" menu entries for `connection`.
pub(crate) fn copy_menu_entries(connection: &rustconn_core::Connection) -> Vec<CopyMenuEntry> {
    copy_fields(connection)
        .into_iter()
        .map(|field| CopyMenuEntry {
            label: copy_field_label(connection, &field),
            target: format!("{}|{}", connection.id, field.key()),
            is_property: matches!(field, CopyField::Property(_)),
        })
        .collect()
}

/// The sidebar's "Copy" submenu items for `connection`, custom properties set
/// apart by a separator.
pub(crate) fn sidebar_copy_items(
    connection: &rustconn_core::Connection,
) -> Vec<crate::sidebar_ui::ContextMenuItem> {
    use crate::sidebar_ui::ContextMenuItem;

    let mut items = Vec::new();
    let mut in_properties = false;
    for entry in copy_menu_entries(connection) {
        if entry.is_property && !in_properties && !items.is_empty() {
            items.push(ContextMenuItem::Separator);
        }
        in_properties |= entry.is_property;
        items.push(ContextMenuItem::action_with_target(
            &entry.label,
            COPY_FIELD_ACTION,
            &entry.target.to_variant(),
        ));
    }
    items
}

/// Fills a stable `gio::Menu` with `entries`, ready to sit under **Copy ▸**.
///
/// The caller reuses one submenu object across menu rebuilds and refills it
/// here, so GTK re-points the popover's existing stack page instead of adding
/// a second one. Built-in fields and custom properties go in separate sections,
/// which draws the same separator the sidebar inserts between them.
pub(crate) fn fill_copy_submenu(submenu: &gio::Menu, entries: &[CopyMenuEntry]) {
    submenu.remove_all();
    let builtins = gio::Menu::new();
    let properties = gio::Menu::new();
    for entry in entries {
        let item = gio::MenuItem::new(Some(&entry.label), None);
        item.set_action_and_target_value(
            Some(&format!("win.{COPY_FIELD_ACTION}")),
            Some(&entry.target.to_variant()),
        );
        if entry.is_property {
            properties.append_item(&item);
        } else {
            builtins.append_item(&item);
        }
    }
    if builtins.n_items() > 0 {
        submenu.append_section(None, &builtins);
    }
    if properties.n_items() > 0 {
        submenu.append_section(None, &properties);
    }
}

/// What the Connection Details popover shows for one connection (issue #521).
#[derive(Debug, Clone)]
pub(crate) struct ConnectionDetails {
    /// The connection's id, for the actions the popover runs.
    pub(crate) id: Uuid,
    /// The connection's name, the popover's heading.
    pub(crate) name: String,
    /// The protocol, translated, shown under the heading.
    pub(crate) protocol: String,
    /// One row per field the Copy menu offers, in the same order.
    pub(crate) rows: Vec<DetailRow>,
    /// The description, if the connection has one.
    pub(crate) description: Option<String>,
    /// The groups the connection sits in, `Parent/Child`, if it is in one.
    pub(crate) group_path: Option<String>,
    /// The connection's tags.
    pub(crate) tags: Vec<String>,
    /// Where the password comes from, in words. Never the secret itself.
    pub(crate) credential_source: String,
    /// The jump hosts the connection goes through, client first, or `None`
    /// for a direct connection.
    pub(crate) route: Option<String>,
    /// When the connection was last opened, as a Unix timestamp.
    pub(crate) last_connected: Option<i64>,
    /// The environment in force (own value or the nearest group's) as its
    /// display name ("Production" or the custom label), without the
    /// "Environment" caption, which the Connection Details row supplies;
    /// `None` when nothing is set anywhere.
    pub(crate) environment: Option<String>,
}

/// One row of the Connection Details popover.
#[derive(Debug, Clone)]
pub(crate) struct DetailRow {
    /// The translated field name.
    pub(crate) label: String,
    /// The value shown under the name, if it may be shown (see [`detail_value`]).
    pub(crate) value: Option<String>,
    /// Target of [`COPY_FIELD_ACTION`], as in [`CopyMenuEntry::target`].
    pub(crate) target: String,
    /// Whether this is a custom property, so the popover can set them apart.
    pub(crate) is_property: bool,
}

/// Collects the Connection Details of `conn_id`, or `None` when the
/// connection is not in the store (a local shell, a quick connection).
///
/// Reads only what is already known: the store, the credential cached at
/// connect time and the global network settings. The secret backend is not
/// asked, because opening a popover must not make a vault ask to be unlocked;
/// the copy buttons ask it, as the Copy menu does.
pub(crate) fn connection_details(
    state: &crate::state::AppState,
    conn_id: Uuid,
) -> Option<ConnectionDetails> {
    let connection = state.get_connection(conn_id)?;
    let fields = copy_fields(connection);
    let proxy_jump = if fields.contains(&CopyField::SshCommand) {
        resolve_proxy_jump_value(
            connection,
            &state.list_connections_owned(),
            &state.list_groups_owned(),
            &state.settings().network,
        )
    } else {
        None
    };
    let cached_username = state
        .get_cached_credentials(conn_id)
        .map(|creds| creds.username.clone());
    let rows = fields
        .into_iter()
        .map(|field| DetailRow {
            label: detail_label(connection, &field),
            value: detail_value(
                connection,
                &field,
                cached_username.as_deref(),
                proxy_jump.as_deref(),
            ),
            target: format!("{}|{}", connection.id, field.key()),
            is_property: matches!(field, CopyField::Property(_)),
        })
        .collect();
    let groups = state.list_groups_owned();
    Some(ConnectionDetails {
        id: connection.id,
        description: connection
            .description
            .as_deref()
            .map(str::trim)
            .filter(|d| !d.is_empty())
            .map(str::to_string),
        group_path: connection
            .group_id
            .and_then(|group_id| state.get_group_path(group_id)),
        tags: connection.tags.clone(),
        credential_source: credential_source_text(connection, &groups),
        route: route_text(
            connection,
            &state.list_connections_owned(),
            &groups,
            &state.settings().network,
            super::protocols::resolve_first_hop_id(state, connection),
        ),
        last_connected: connection.last_connected.map(|t| t.timestamp()),
        environment: crate::environment_ui::display_name(
            &rustconn_core::models::effective_environment(connection, &groups),
        ),
        name: connection.name.clone(),
        // The protocol names are translated where they are words ("Serial").
        protocol: i18n(&connection.protocol.to_string()),
        rows,
    })
}

/// Where the connection's password comes from, in words. A `Script` is named
/// without its command and a variable without its name, so the text holds
/// nothing a person would not want on a screenshot. A connection that inherits
/// says which group supplies the source and what it is.
fn credential_source_text(connection: &Connection, groups: &[ConnectionGroup]) -> String {
    fn plain(source: &PasswordSource) -> String {
        match source {
            PasswordSource::None => i18n("No password stored"),
            PasswordSource::Vault => i18n("Secret vault"),
            PasswordSource::Prompt => i18n("Asked on each connection"),
            PasswordSource::Inherit => i18n("Inherited from a group"),
            PasswordSource::Variable(_) => i18n("Global variable"),
            PasswordSource::Script(_) => i18n("Script"),
        }
    }
    if connection.password_source != PasswordSource::Inherit {
        return plain(&connection.password_source);
    }
    let mut seen = std::collections::HashSet::new();
    let mut current = connection.group_id;
    while let Some(id) = current {
        if !seen.insert(id) {
            break;
        }
        let Some(group) = groups.iter().find(|g| g.id == id) else {
            break;
        };
        if let Some(source) = group
            .password_source
            .as_ref()
            .filter(|s| **s != PasswordSource::Inherit)
        {
            return i18n_f("{} (from group {})", &[&plain(source), &group.name]);
        }
        current = group.parent_id;
    }
    i18n("Inherited from a group, none set")
}

/// The jump hosts of `connection`, client first, joined with an arrow, or
/// `None` when the connection goes straight to its host. Follows the same
/// resolution as a real connect (own field, group, global network settings).
fn route_text(
    connection: &Connection,
    connections: &[Connection],
    groups: &[ConnectionGroup],
    network: &rustconn_core::NetworkSettings,
    first_hop: Option<Uuid>,
) -> Option<String> {
    let chain = resolve_jump_chain(connection, connections, groups, network);
    if let Some(value) = chain.proxy_jump_value() {
        return Some(value.replace(',', " → "));
    }
    // RDP, VNC and SPICE keep a jump host reference of their own.
    let id = first_hop?;
    connections
        .iter()
        .find(|c| c.id == id)
        .map(|c| c.name.clone())
}

/// The popover's name for `field`: the menu label, except that the port is
/// plain "Port", because the popover shows its value on the row anyway.
fn detail_label(connection: &rustconn_core::Connection, field: &CopyField) -> String {
    match field {
        CopyField::Port => i18n("Port"),
        _ => copy_field_label(connection, field),
    }
}

/// The value the popover shows under `field`, or `None` to show only its name.
///
/// A secret is never shown: the password, whose value only the secret backend
/// has, and a **Protected** custom property. The user name is the one
/// resolved at connect time when there is one, as Copy copies it, otherwise
/// the stored one; a user name only the password source knows is not shown.
/// The SSH command is the one Copy builds, with `proxy_jump` resolved.
fn detail_value(
    connection: &rustconn_core::Connection,
    field: &CopyField,
    cached_username: Option<&str>,
    proxy_jump: Option<&str>,
) -> Option<String> {
    if field.is_sensitive(connection) {
        return None;
    }
    if *field == CopyField::Username
        && let Some(username) = cached_username.filter(|u| !u.trim().is_empty())
    {
        return Some(username.to_string());
    }
    copy_text(connection, field, proxy_jump)
}

/// The menu label of `field`. The port carries its value, so a list of
/// routers on different ports can be told apart without opening the editor;
/// nothing secret ever appears in a label.
fn copy_field_label(connection: &rustconn_core::Connection, field: &CopyField) -> String {
    match field {
        CopyField::Host => i18n("Host"),
        CopyField::Port => i18n_f("Port ({})", &[&connection.port.to_string()]),
        CopyField::Address => i18n("Address"),
        CopyField::Username => i18n("Username"),
        CopyField::Password => i18n("Password"),
        CopyField::SshCommand => i18n("SSH Command"),
        // A user-chosen name, shown as typed.
        CopyField::Property(name) => name.clone(),
    }
}

impl MainWindow {
    /// Registers `win.copy-connection-field`, `win.copy-connection-address`
    /// and `win.edit-connection-by-id`, and puts the Connection Details button
    /// in the tab bar.
    pub(crate) fn setup_copy_field_actions(
        &self,
        window: &adw::ApplicationWindow,
        state: &SharedAppState,
        sidebar: &SharedSidebar,
    ) {
        // The focused tab, or the focused pane of a split. Weak, because the
        // Connection Details button lives in the notebook's own tab bar.
        let notebook = Rc::downgrade(&self.terminal_notebook);
        let active_connection: Rc<dyn Fn() -> Option<Uuid>> = Rc::new(move || {
            let notebook = notebook.upgrade()?;
            let session = notebook.active_named_session_id()?;
            notebook
                .get_session_info(session)
                .map(|info| info.connection_id)
        });
        install_copy_actions(
            window,
            Rc::downgrade(state),
            self.toast_overlay.clone(),
            Rc::clone(&active_connection),
        );
        self.terminal_notebook
            .prepend_tab_bar_action(&super::connection_details::details_button(
                Rc::downgrade(state),
                active_connection,
            ));

        let edit_action =
            gio::SimpleAction::new("edit-connection-by-id", Some(glib::VariantTy::STRING));
        let state_clone = state.clone();
        let sidebar_clone = sidebar.clone();
        let notebook_clone = self.terminal_notebook.clone();
        let window_weak = window.downgrade();
        let key_setup_ctx = self.key_setup_context(window, state, sidebar);
        edit_action.connect_activate(move |_, param| {
            let Some(id) = param
                .and_then(glib::Variant::get::<String>)
                .and_then(|s| Uuid::parse_str(&s).ok())
            else {
                return;
            };
            if let Some(win) = window_weak.upgrade() {
                super::edit_dialogs::edit_connection_by_id(
                    win.upcast_ref(),
                    &state_clone,
                    &sidebar_clone,
                    &notebook_clone,
                    id,
                    &key_setup_ctx,
                );
            }
        });
        window.add_action(&edit_action);
    }
}

/// Registers `win.copy-connection-field` and `win.copy-connection-address` on
/// `window`.
///
/// `active_connection` answers which connection **Copy Address** acts on: the
/// focused tab, or the focused pane of a split. A `None` answer makes the
/// shortcut a silent no-op, which covers the Welcome tab, a local shell and a
/// quick connection that is not in the store.
pub(crate) fn install_copy_actions(
    window: &adw::ApplicationWindow,
    state: Weak<RefCell<crate::state::AppState>>,
    toast: SharedToastOverlay,
    active_connection: Rc<dyn Fn() -> Option<Uuid>>,
) {
    let copy_action = gio::SimpleAction::new(COPY_FIELD_ACTION, Some(glib::VariantTy::STRING));
    let window_weak = window.downgrade();
    let state_for_copy = state.clone();
    let toast_for_copy = toast.clone();
    copy_action.connect_activate(move |_, param| {
        let Some(target) = param.and_then(glib::Variant::get::<String>) else {
            return;
        };
        let Some((id, key)) = target.split_once('|') else {
            return;
        };
        let (Ok(conn_id), Some(field)) = (Uuid::parse_str(id), CopyField::from_key(key)) else {
            tracing::warn!(%target, "Malformed copy-connection-field target");
            return;
        };
        let Some(win) = window_weak.upgrade() else {
            return;
        };
        let Some(state) = state_for_copy.upgrade() else {
            return;
        };
        copy_connection_field(&win, &state, &toast_for_copy, conn_id, &field);
    });
    window.add_action(&copy_action);

    let address_action = gio::SimpleAction::new(COPY_ADDRESS_ACTION, None);
    let window_weak = window.downgrade();
    address_action.connect_activate(move |_, _| {
        let Some(conn_id) = active_connection() else {
            return;
        };
        let Some(win) = window_weak.upgrade() else {
            return;
        };
        let Some(state) = state.upgrade() else {
            return;
        };
        copy_connection_field(&win, &state, &toast, conn_id, &CopyField::Address);
    });
    window.add_action(&address_action);
}

/// Copies `field` of the connection `conn_id` and confirms with a toast.
pub(crate) fn copy_connection_field(
    window: &adw::ApplicationWindow,
    state: &SharedAppState,
    toast: &SharedToastOverlay,
    conn_id: Uuid,
    field: &CopyField,
) {
    match field {
        CopyField::Username => return copy_username(window, state, toast, conn_id),
        CopyField::Password => return copy_password(window, state, toast, conn_id),
        _ => {}
    }

    let (text, sensitive) = {
        let Ok(state_ref) = state.try_borrow() else {
            return;
        };
        let Some(conn) = state_ref.get_connection(conn_id) else {
            return;
        };
        let proxy_jump = if *field == CopyField::SshCommand {
            resolve_proxy_jump_value(
                conn,
                &state_ref.list_connections_owned(),
                &state_ref.list_groups_owned(),
                &state_ref.settings().network,
            )
        } else {
            None
        };
        (
            copy_text(conn, field, proxy_jump.as_deref()).map(Zeroizing::new),
            field.is_sensitive(conn),
        )
    };
    let Some(text) = text else {
        return;
    };

    if sensitive {
        copy_secret(
            window,
            toast,
            text,
            &i18n_f(
                "Copied (auto-clears in {}s)",
                &[&SECRET_CLIPBOARD_TTL_SECS.to_string()],
            ),
        );
    } else {
        gtk4::prelude::WidgetExt::display(window)
            .clipboard()
            .set_text(&text);
        toast.show_success(&i18n("Copied"));
    }
}

/// Copies the user name: the one resolved at connect time when there is one,
/// otherwise the one stored on the connection, otherwise the one the secret
/// backend (vault, variable, script, parent group) supplies.
pub(crate) fn copy_username(
    window: &adw::ApplicationWindow,
    state: &SharedAppState,
    toast: &SharedToastOverlay,
    conn_id: Uuid,
) {
    {
        let Ok(state_ref) = state.try_borrow() else {
            return;
        };
        let Some(conn) = state_ref.get_connection(conn_id) else {
            return;
        };
        let known = state_ref
            .get_cached_credentials(conn_id)
            .map(|creds| creds.username.clone())
            .filter(|u| !u.trim().is_empty())
            .or_else(|| conn.username.clone().filter(|u| !u.trim().is_empty()));
        if let Some(username) = known {
            set_username_clipboard(window, toast, &username);
            return;
        }
    }

    // Nothing cached or stored: the field was offered because the password
    // source can supply a user name too, so ask it. The borrow above is
    // released first, because the resolver re-borrows the state.
    let window_weak = window.downgrade();
    let toast = toast.clone();
    crate::state::resolve_credentials_gtk(state, conn_id, move |result| {
        use rustconn_core::sync::CredentialResolutionResult;
        let resolved = match result {
            Ok(CredentialResolutionResult::Resolved(creds)) => {
                creds.username.filter(|u| !u.trim().is_empty())
            }
            Ok(_) => None,
            Err(e) => {
                tracing::warn!(error = %e, "Failed to resolve credentials for username copy");
                None
            }
        };
        match (resolved, window_weak.upgrade()) {
            (Some(username), Some(win)) => set_username_clipboard(&win, &toast, &username),
            _ => toast.show_warning(&i18n("No username configured")),
        }
    });
}

/// Puts a user name on the clipboard and confirms with a toast.
fn set_username_clipboard(
    window: &adw::ApplicationWindow,
    toast: &SharedToastOverlay,
    username: &str,
) {
    gtk4::prelude::WidgetExt::display(window)
        .clipboard()
        .set_text(username);
    toast.show_success(&i18n("Username copied"));
}

/// Copies the password, clearing it from the clipboard after
/// [`SECRET_CLIPBOARD_TTL_SECS`]. Uses the credential cached at connect time
/// when there is one, and otherwise resolves it from the secret backend.
pub(crate) fn copy_password(
    window: &adw::ApplicationWindow,
    state: &SharedAppState,
    toast: &SharedToastOverlay,
    conn_id: Uuid,
) {
    let password_copied = i18n("Password copied (auto-clears in 30s)");
    {
        let Ok(state_ref) = state.try_borrow() else {
            return;
        };
        if state_ref.get_connection(conn_id).is_none() {
            return;
        }
        if let Some(creds) = state_ref.get_cached_credentials(conn_id) {
            let pw = creds.password.expose_secret();
            if pw.is_empty() {
                toast.show_warning(&i18n("Cached password is empty"));
            } else {
                copy_secret(
                    window,
                    toast,
                    Zeroizing::new(pw.to_string()),
                    &password_copied,
                );
            }
            return;
        }
    }

    // Not cached: resolve from the secret backend. The borrow above is
    // released first, because the resolver re-borrows the state.
    let window_weak = window.downgrade();
    let toast = toast.clone();
    crate::state::resolve_credentials_gtk(state, conn_id, move |result| {
        use rustconn_core::sync::CredentialResolutionResult;
        match result {
            Ok(CredentialResolutionResult::Resolved(creds)) => match creds.password {
                Some(ref password) if !password.expose_secret().is_empty() => {
                    if let Some(win) = window_weak.upgrade() {
                        copy_secret(
                            &win,
                            &toast,
                            Zeroizing::new(password.expose_secret().to_string()),
                            &password_copied,
                        );
                    }
                }
                Some(_) => toast.show_warning(&i18n("Password is empty")),
                None => toast.show_warning(&i18n("No password configured for this connection")),
            },
            Ok(_) => toast.show_warning(&i18n("No password configured for this connection")),
            Err(e) => {
                tracing::warn!(error = %e, "Failed to resolve credentials for copy");
                toast.show_warning(&i18n("Could not retrieve password from secret backend"));
            }
        }
    });
}

/// Puts `secret` on the clipboard and removes it again after
/// [`SECRET_CLIPBOARD_TTL_SECS`], unless something else was copied meanwhile.
fn copy_secret(
    window: &adw::ApplicationWindow,
    toast: &SharedToastOverlay,
    secret: Zeroizing<String>,
    message: &str,
) {
    let clipboard = gtk4::prelude::WidgetExt::display(window).clipboard();
    clipboard.set_text(&secret);
    toast.show_success(message);
    let clipboard_weak = clipboard.downgrade();
    glib::timeout_add_seconds_local_once(SECRET_CLIPBOARD_TTL_SECS, move || {
        if let Some(cb) = clipboard_weak.upgrade() {
            cb.read_text_async(gio::Cancellable::NONE, move |result| {
                if let Ok(Some(current)) = result
                    && current.as_str() == secret.as_str()
                    && let Some(cb2) = clipboard_weak.upgrade()
                {
                    cb2.set_text("");
                }
            });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::{credential_source_text, detail_value};
    use rustconn_core::connection::CopyField;
    use rustconn_core::models::{Connection, CustomProperty, PasswordSource};

    fn router() -> Connection {
        let mut conn = Connection::new_ssh("router".to_string(), "10.0.0.1".to_string(), 2222);
        conn.password_source = PasswordSource::Vault;
        conn.custom_properties = vec![
            CustomProperty::new_url("Admin URL", "https://10.0.0.1:8443"),
            CustomProperty::new_protected("SNMP community", "s3cret"),
        ];
        conn
    }

    #[test]
    fn secrets_are_never_shown() {
        let conn = router();
        assert_eq!(detail_value(&conn, &CopyField::Password, None, None), None);
        let community = CopyField::Property("SNMP community".to_string());
        assert_eq!(detail_value(&conn, &community, None, None), None);
        let url = CopyField::Property("Admin URL".to_string());
        assert_eq!(
            detail_value(&conn, &url, None, None).as_deref(),
            Some("https://10.0.0.1:8443")
        );
    }

    #[test]
    fn the_username_is_the_one_copy_would_copy_without_asking_the_vault() {
        let mut conn = router();
        // Only the vault knows it: shown as the name alone.
        assert_eq!(detail_value(&conn, &CopyField::Username, None, None), None);
        conn.username = Some("admin".to_string());
        assert_eq!(
            detail_value(&conn, &CopyField::Username, None, None).as_deref(),
            Some("admin")
        );
        // Resolved at connect time wins over the stored one, as in Copy.
        assert_eq!(
            detail_value(&conn, &CopyField::Username, Some("ops"), None).as_deref(),
            Some("ops")
        );
        assert_eq!(
            detail_value(&conn, &CopyField::Username, Some("  "), None).as_deref(),
            Some("admin")
        );
    }

    #[test]
    fn plain_fields_show_what_copy_copies() {
        let mut conn = router();
        conn.username = Some("admin".to_string());
        assert_eq!(
            detail_value(&conn, &CopyField::Port, None, None).as_deref(),
            Some("2222")
        );
        assert_eq!(
            detail_value(&conn, &CopyField::Address, None, None).as_deref(),
            Some("10.0.0.1:2222")
        );
        assert_eq!(
            detail_value(&conn, &CopyField::SshCommand, None, Some("jump.lan")).as_deref(),
            Some("ssh -p 2222 -J jump.lan admin@10.0.0.1")
        );
    }

    #[test]
    fn credential_source_never_names_a_secret() {
        use rustconn_core::models::ConnectionGroup;
        let mut conn = router();
        conn.password_source = PasswordSource::Script("pass show secret-thing".to_string());
        assert!(!credential_source_text(&conn, &[]).contains("secret-thing"));
        conn.password_source = PasswordSource::Variable("TOKEN_NAME".to_string());
        assert!(!credential_source_text(&conn, &[]).contains("TOKEN_NAME"));

        let mut parent = ConnectionGroup::new("Prod".to_string());
        parent.password_source = Some(PasswordSource::Vault);
        let mut child = ConnectionGroup::with_parent("Web".to_string(), parent.id);
        child.password_source = Some(PasswordSource::Inherit);
        conn.password_source = PasswordSource::Inherit;
        conn.group_id = Some(child.id);
        let text = credential_source_text(&conn, &[parent, child]);
        assert!(text.contains("Prod"), "{text}");
    }
}
