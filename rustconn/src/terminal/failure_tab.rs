//! The tab that says why a connection could not start (issue #520).
//!
//! A connection that fails before it has a session (a closed port, a
//! missing client, a refused first RDP handshake, a page that never loaded)
//! used to say so only in a toast. After **Connect All** several of those
//! queued up and each one vanished after a few seconds, so the reasons could
//! not be read. Each failure now gets a tab of its own: the connection's name,
//! where it was going, the reason, and **Retry**.
//!
//! The tab is not a session. It is kept out of `sessions` and `session_info`
//! like a recording playback tab, so it never counts as an open session, is
//! never saved or restored with a workspace, and closes without the "Close
//! Connected Tab?" question. A connection has at most one: a new failure
//! replaces it, and a tab the connection gets later closes it.

use super::*;

/// What a failure tab shows.
#[derive(Debug, Clone)]
pub struct ConnectionFailure {
    /// The saved connection that failed; **Retry** starts it again.
    pub connection_id: Uuid,
    /// The connection's name, the tab's title.
    pub name: String,
    /// Where the connection was going, from [`failure_target`].
    pub target: Option<String>,
    /// Why it failed, when the start said so.
    pub reason: Option<String>,
}

/// Where `conn` was going, as a failure tab shows it.
///
/// `user@host:port` for a network connection, with an IPv6 address in
/// brackets; the host field alone for a Web bookmark (a URL), a serial device,
/// and Kubernetes and Zero Trust connections, whose port means nothing to the
/// reader. `None` when there is no host to show.
#[must_use]
pub fn failure_target(conn: &rustconn_core::Connection) -> Option<String> {
    use rustconn_core::models::ProtocolType;

    let host = conn.host.trim();
    if host.is_empty() {
        return None;
    }
    if matches!(
        conn.protocol,
        ProtocolType::Web
            | ProtocolType::Serial
            | ProtocolType::Kubernetes
            | ProtocolType::ZeroTrust
    ) {
        return Some(host.to_owned());
    }
    let host = if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]")
    } else {
        host.to_owned()
    };
    let address = if conn.port == 0 {
        host
    } else {
        format!("{host}:{}", conn.port)
    };
    Some(match conn.username.as_deref().map(str::trim) {
        Some(user) if !user.is_empty() => format!("{user}@{address}"),
        _ => address,
    })
}

impl TerminalNotebook {
    /// Shows `failure` in a tab of its own and selects it.
    ///
    /// A failure tab the connection already has is replaced, so a repeated
    /// **Connect All** leaves one tab per failing connection.
    pub fn show_connection_failure(&self, failure: &ConnectionFailure) {
        // A start that fails will not bring the tab a cluster registration is
        // waiting for, and a registration left behind would pull the
        // connection's next, unrelated tab into the cluster.
        self.forget_cluster_pending(failure.connection_id);
        tracing::info!(
            connection_id = %failure.connection_id,
            has_reason = failure.reason.is_some(),
            replaces = self.failure_tabs.borrow().contains_key(&failure.connection_id),
            "Showing a connection failure tab"
        );
        let content = GtkBox::new(Orientation::Vertical, 0);
        content.set_hexpand(true);
        content.set_vexpand(true);
        content.append(&failure_page(failure, &self.tab_view));
        // Nothing runs in a failure tab: Ctrl+D closes it, as an ended
        // session's tab.
        self.attach_failure_tab_ctrl_d(&content);

        let tab_container = TabPageContainer::single(&content);
        let page = self.tab_view.append(tab_container.widget());
        page.set_title(&failure.name);
        // A shape, not a colour, marks the tab (HIG: never colour alone).
        page.set_icon(Some(&gio::ThemedIcon::new("dialog-error-symbolic")));
        page.set_tooltip(&i18n_f("Connection to ‘{}’ failed", &[&failure.name]));
        self.tab_view.set_selected_page(&page);

        // Closed after the new page is selected, so the old one is never the
        // selected page when it goes (see `remove_welcome_page`).
        let previous = self
            .failure_tabs
            .borrow_mut()
            .insert(failure.connection_id, page);
        if let Some(previous) = previous {
            self.close_failure_page(&previous);
        }
        self.remove_welcome_page();
    }

    /// The failure tab `connection_id` has now, if any.
    ///
    /// A caller compares it before and after a start to tell whether the start
    /// already said why it failed.
    #[must_use]
    pub fn failure_tab_of(&self, connection_id: Uuid) -> Option<adw::TabPage> {
        self.failure_tabs.borrow().get(&connection_id).cloned()
    }

    /// Closes the failure tab of `connection_id`, if it has one: the
    /// connection has a tab of its own again.
    pub(super) fn close_failure_tab(&self, connection_id: Uuid) {
        let page = self.failure_tabs.borrow_mut().remove(&connection_id);
        if let Some(page) = page {
            self.close_failure_page(&page);
        }
    }

    /// Closes `page` if it is still in this notebook. A failure tab can be
    /// dragged to another window, where it is that window's to close.
    fn close_failure_page(&self, page: &adw::TabPage) {
        if (0..self.tab_view.n_pages()).any(|i| &self.tab_view.nth_page(i) == page) {
            self.tab_view.close_page(page);
        }
    }
}

/// The failure tab's content: what failed, where, why, and **Retry**.
fn failure_page(failure: &ConnectionFailure, tab_view: &adw::TabView) -> adw::StatusPage {
    let status = adw::StatusPage::builder()
        .icon_name("network-error-symbolic")
        .title(i18n_f("Connection to ‘{}’ failed", &[&failure.name]))
        .vexpand(true)
        .build();
    if let Some(target) = &failure.target {
        // The description is markup; a URL can hold `&`.
        status.set_description(Some(&glib::markup_escape_text(target)));
    }

    let body = GtkBox::new(Orientation::Vertical, 18);
    body.set_halign(gtk4::Align::Center);
    if let Some(reason) = failure.reason.as_deref().filter(|r| !r.trim().is_empty()) {
        // Selectable, so the reason can be copied into a search or a report.
        let label = gtk4::Label::builder()
            .label(reason.trim())
            .wrap(true)
            .wrap_mode(gtk4::pango::WrapMode::WordChar)
            .justify(gtk4::Justification::Center)
            .max_width_chars(70)
            .selectable(true)
            .build();
        body.append(&label);
    }

    let retry = gtk4::Button::with_label(&i18n("Retry"));
    retry.add_css_class("pill");
    retry.add_css_class("suggested-action");
    retry.set_halign(gtk4::Align::Center);
    let connection_id = failure.connection_id;
    // Weak: the button lives inside one of the view's pages.
    let tab_view = tab_view.downgrade();
    retry.connect_clicked(move |button| {
        let Some(root) = button.root() else {
            return;
        };
        let target = connection_id.to_string().to_variant();
        if let Err(e) = root.activate_action("win.retry-connect", Some(&target)) {
            // A failure tab dragged to a window without the action.
            tracing::warn!(%connection_id, %e, "Retry from a failure tab found no retry action");
            return;
        }
        // The retry starts its own tab, or a new failure tab that already
        // replaced this one; close this one if it is still here.
        let Some(tab_view) = tab_view.upgrade() else {
            return;
        };
        let page = (0..tab_view.n_pages())
            .map(|i| tab_view.nth_page(i))
            .find(|page| button.is_ancestor(&page.child()));
        if let Some(page) = page {
            tab_view.close_page(&page);
        }
    });
    body.append(&retry);
    status.set_child(Some(&body));
    status
}

#[cfg(test)]
mod tests {
    use rustconn_core::models::ProtocolType;

    use super::failure_target;

    fn conn(
        protocol: ProtocolType,
        host: &str,
        port: u16,
        user: Option<&str>,
    ) -> rustconn_core::Connection {
        // Only the fields `failure_target` reads matter here.
        let mut conn = rustconn_core::Connection::new_ssh("c".to_owned(), host.to_owned(), port);
        conn.protocol = protocol;
        conn.username = user.map(str::to_owned);
        conn
    }

    #[test]
    fn a_network_target_is_user_host_and_port() {
        let ssh = conn(ProtocolType::Ssh, "web01.lab", 22, Some("admin"));
        assert_eq!(failure_target(&ssh).as_deref(), Some("admin@web01.lab:22"));
        let rdp = conn(ProtocolType::Rdp, "10.0.0.5", 3389, None);
        assert_eq!(failure_target(&rdp).as_deref(), Some("10.0.0.5:3389"));
        let blank_user = conn(ProtocolType::Telnet, "eve.lab", 32769, Some("  "));
        assert_eq!(
            failure_target(&blank_user).as_deref(),
            Some("eve.lab:32769")
        );
    }

    #[test]
    fn an_ipv6_address_goes_in_brackets() {
        let v6 = conn(ProtocolType::Ssh, "2001:db8::1", 22, None);
        assert_eq!(failure_target(&v6).as_deref(), Some("[2001:db8::1]:22"));
        let bracketed = conn(ProtocolType::Vnc, "[2001:db8::1]", 5900, None);
        assert_eq!(
            failure_target(&bracketed).as_deref(),
            Some("[2001:db8::1]:5900")
        );
    }

    #[test]
    fn a_url_or_device_is_shown_as_it_is() {
        let web = conn(ProtocolType::Web, "https://intranet/?a=1&b=2", 443, None);
        assert_eq!(
            failure_target(&web).as_deref(),
            Some("https://intranet/?a=1&b=2")
        );
        let serial = conn(ProtocolType::Serial, "/dev/ttyUSB0", 0, Some("u"));
        assert_eq!(failure_target(&serial).as_deref(), Some("/dev/ttyUSB0"));
    }

    #[test]
    fn no_host_shows_no_target() {
        assert_eq!(
            failure_target(&conn(ProtocolType::Ssh, "  ", 22, None)),
            None
        );
    }

    /// One failure tab per connection: a new failure replaces it, and a tab
    /// the connection gets closes it.
    #[test]
    #[ignore = "initialises GTK: needs a display and its own process; run with xvfb-run -a scripts/run-ignored-gui-tests.sh"]
    fn a_connection_keeps_one_failure_tab_until_it_gets_a_tab() {
        use super::{ConnectionFailure, TerminalNotebook};
        use uuid::Uuid;

        if libadwaita::init().is_err() {
            return;
        }
        let notebook = TerminalNotebook::new(false);
        let (a, b) = (Uuid::from_u128(520), Uuid::from_u128(521));
        let failure = |connection_id| ConnectionFailure {
            connection_id,
            name: "web01".to_owned(),
            target: Some("admin@web01:22".to_owned()),
            reason: Some("Connection refused".to_owned()),
        };

        notebook.mark_cluster_pending(Uuid::from_u128(7), "prod", a, false);
        notebook.show_connection_failure(&failure(a));
        assert!(
            !notebook.cluster_pending.borrow().contains_key(&a),
            "a failed start drops its cluster registration"
        );
        let first = notebook.failure_tab_of(a).expect("a failure tab");
        notebook.show_connection_failure(&failure(a));
        let second = notebook.failure_tab_of(a).expect("a failure tab");
        assert_ne!(first, second, "a new failure replaces the tab");
        assert_eq!(notebook.tab_view.n_pages(), 1, "one tab per connection");
        assert_eq!(notebook.session_count(), 0, "a failure tab is no session");

        notebook.show_connection_failure(&failure(b));
        assert_eq!(notebook.tab_view.n_pages(), 2);
        let content = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        // Every session tab is announced through `notify_tab_added`.
        notebook.add_embedded_session_tab(Uuid::from_u128(1), b, "web02", "vnc", &content, None);
        assert_eq!(notebook.failure_tab_of(b), None, "its own tab closes it");

        notebook.tab_view.close_page(&second);
        assert_eq!(notebook.failure_tab_of(a), None, "closing forgets it");
        assert_eq!(notebook.tab_view.n_pages(), 1, "the session tab stays");
    }
}
