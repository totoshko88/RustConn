//! Confirmation before the user closes a tab that hosts a split view.
//!
//! A split tab is one `TabPage` owned by one session; the other sessions of the
//! layout are parked guests with no tab of their own. Closing that page used to
//! end the owner silently and return the guests to tabs, while the tab title
//! named whichever pane had focus. The `close-page` handler now holds a user's
//! close of such a tab and asks here: **Remove Split** keeps every session,
//! **Close All Sessions** ends all of them, **Cancel** keeps the tab.
//!
//! Programmatic closes mark the session with `CloseIntent::Programmatic`
//! before calling `close_page`, so they never reach a dialog (see
//! `detach::split_close_decision`).

use super::detach::{CloseIntent, ShellState, clean_command_name, foreground_is_busy, take_intent};
use super::*;

/// Asks the window layer which sessions a tab's split shows: the owner first,
/// then its guests. Empty when the session owns no split.
pub(super) type SplitMembersProvider = Rc<RefCell<Option<Box<dyn Fn(Uuid) -> Vec<Uuid>>>>>;

/// How many session names a dialog body lists before it counts the rest.
const MAX_NAMES_SHOWN: usize = 3;

/// Splits a list of names into the ones shown and the count left out (pure).
#[must_use]
pub(super) fn summarize_names(names: &[String], max_shown: usize) -> (Vec<&str>, usize) {
    let shown: Vec<&str> = names.iter().take(max_shown).map(String::as_str).collect();
    let rest = names.len().saturating_sub(shown.len());
    (shown, rest)
}

/// Formats session names for a dialog body: `'a', 'b', 'c' and 2 more`.
fn names_text(names: &[String]) -> String {
    let (shown, rest) = summarize_names(names, MAX_NAMES_SHOWN);
    let list = shown
        .iter()
        .map(|name| format!("'{name}'"))
        .collect::<Vec<_>>()
        .join(", ");
    if rest == 0 {
        list
    } else {
        i18n_f("{} and {} more", &[&list, &rest.to_string()])
    }
}

/// Whether a bulk close must ask (pure).
///
/// It asks when the batch holds a split tab (its guests would be ended too) or
/// at least one connected tab (issue #505); otherwise it closes at once, as
/// before. The two reasons share one dialog, so a batch never asks twice.
#[must_use]
pub(super) const fn batch_asks(split_hosts: usize, connected: usize) -> bool {
    split_hosts > 0 || connected > 0
}

/// The answer to the single-tab dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SingleOutcome {
    Cancel,
    RemoveSplit,
    CloseAll,
}

impl SingleOutcome {
    fn from_response(response: &str) -> Self {
        match response {
            "unsplit" => Self::RemoveSplit,
            "close_all" => Self::CloseAll,
            _ => Self::Cancel,
        }
    }
}

/// A split host found in a batch of tabs, with the guests its split shows.
pub(super) struct SplitHost {
    owner: Uuid,
    guests: Vec<Uuid>,
}

/// The shared notebook state the split close confirmation needs.
///
/// Holds the same `Rc` handles as the notebook rather than a reference to it,
/// so a dialog response closure can outlive the call without an `Rc` cycle
/// back to the notebook (as `DetachHooks` does for the tab menu).
#[derive(Clone)]
pub(super) struct SplitCloseHooks {
    tab_view: adw::TabView,
    sessions: Rc<RefCell<HashMap<Uuid, adw::TabPage>>>,
    session_info: Rc<RefCell<HashMap<Uuid, TerminalSession>>>,
    intents: Rc<RefCell<HashMap<Uuid, CloseIntent>>>,
    members: SplitMembersProvider,
    pending: Rc<RefCell<HashSet<Uuid>>>,
    established: Rc<RefCell<super::established::EstablishedSessions>>,
    disconnected: Rc<RefCell<HashSet<Uuid>>>,
    confirm_connected: Rc<std::cell::Cell<bool>>,
    pty_relays: Rc<RefCell<HashMap<Uuid, super::pty_relay::PtyRelay>>>,
    child_pids: Rc<RefCell<HashMap<Uuid, i32>>>,
}

/// Why closing a tab needs a question first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CloseAsk {
    /// A connection is live (issue #505).
    Connected,
    /// A local shell runs a command in the foreground (issue #616), named when
    /// the system tells.
    RunningTask(Option<String>),
}

/// The question before a tab closes, worded for `ask` (issues #505, #616), for
/// every window that can close one: **Cancel** (default and Escape) or
/// **Close Tab**.
///
/// It names the session and nothing else: no terminal text, host-key
/// fingerprint or prompt.
///
/// A running command is named by the program's own name only, never its
/// arguments, which can hold secrets. Responses are the same for both wordings.
pub(crate) fn close_dialog(ask: &CloseAsk, name: &str) -> adw::AlertDialog {
    let (heading, body) = match ask {
        CloseAsk::Connected => (
            i18n("Close Connected Tab?"),
            i18n_f(
                "'{}' is connected. Closing this tab ends the session.",
                &[name],
            ),
        ),
        CloseAsk::RunningTask(Some(command)) => (
            i18n("Close Terminal With a Running Task?"),
            i18n_f(
                "'{}' is still running '{}'. Closing this tab ends it.",
                &[name, command],
            ),
        ),
        CloseAsk::RunningTask(None) => (
            i18n("Close Terminal With a Running Task?"),
            i18n_f(
                "'{}' is still running a task. Closing this tab ends it.",
                &[name],
            ),
        ),
    };
    let dialog = adw::AlertDialog::builder()
        .heading(heading)
        .body(body)
        .build();
    dialog.add_response("cancel", &i18n("Cancel"));
    dialog.add_response("close", &i18n("Close Tab"));
    dialog.set_response_appearance("close", adw::ResponseAppearance::Destructive);
    dialog.set_default_response(Some("cancel"));
    dialog.set_close_response("cancel");
    dialog
}

/// Reads the foreground process group of a local shell's terminal and the
/// shell's own pid, when both are known.
fn shell_groups(
    relays: &HashMap<Uuid, super::pty_relay::PtyRelay>,
    child_pids: &HashMap<Uuid, i32>,
    session_id: Uuid,
) -> Option<(i32, i32)> {
    let shell = *child_pids.get(&session_id)?;
    let foreground = relays.get(&session_id)?.foreground_pgrp()?;
    Some((shell, foreground))
}

/// Whether a local shell has a command running in the foreground.
fn shell_state_of(
    relays: &HashMap<Uuid, super::pty_relay::PtyRelay>,
    child_pids: &HashMap<Uuid, i32>,
    session_id: Uuid,
) -> ShellState {
    match shell_groups(relays, child_pids, session_id) {
        Some((shell, foreground)) if foreground_is_busy(Some(foreground), shell) => {
            ShellState::Busy
        }
        _ => ShellState::Idle,
    }
}

/// The program name of the group in the foreground, read from the process
/// table. `None` where it is not readable (not Linux, or the process is gone).
fn foreground_command(foreground_pgrp: i32) -> Option<String> {
    #[cfg(target_os = "linux")]
    {
        std::fs::read_to_string(format!("/proc/{foreground_pgrp}/comm"))
            .ok()
            .and_then(|raw| clean_command_name(&raw))
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (foreground_pgrp, clean_command_name);
        None
    }
}

impl TerminalNotebook {
    /// Bundles the state the split close confirmation works on.
    pub(super) fn split_close_hooks(&self) -> SplitCloseHooks {
        SplitCloseHooks {
            tab_view: self.tab_view.clone(),
            sessions: Rc::clone(&self.sessions),
            session_info: Rc::clone(&self.session_info),
            intents: Rc::clone(&self.close_intents),
            members: Rc::clone(&self.split_members),
            pending: Rc::clone(&self.split_close_pending),
            established: Rc::clone(&self.established_sessions),
            disconnected: Rc::clone(&self.disconnected_sessions),
            confirm_connected: Rc::clone(&self.confirm_close_connected),
            pty_relays: Rc::clone(&self.pty_relays),
            child_pids: Rc::clone(&self.vte_child_pids),
        }
    }

    /// Sets how the notebook learns which sessions a tab's split shows.
    ///
    /// The provider gets a session id and returns the owner first, then its
    /// guests, or nothing when the session owns no split.
    pub fn set_split_members_provider<F>(&self, provider: F)
    where
        F: Fn(Uuid) -> Vec<Uuid> + 'static,
    {
        *self.split_members.borrow_mut() = Some(Box::new(provider));
    }

    /// The sessions shown by the split the given session owns, owner first.
    #[must_use]
    pub fn split_members(&self, session_id: Uuid) -> Vec<Uuid> {
        self.split_close_hooks().members(session_id)
    }

    /// Closes a session's tab as the user would, through the tab's own close.
    ///
    /// Unlike [`Self::close_tab`] it records no programmatic intent, so a tab
    /// that hosts a split asks first. Nothing is torn down before the answer.
    pub fn request_close_tab(&self, session_id: Uuid) {
        let page = self.sessions.borrow().get(&session_id).cloned();
        if let Some(page) = page {
            self.tab_view.close_page(&page);
        } else {
            tracing::debug!(session = %session_id, "request_close_tab: no tab page");
        }
    }

    /// Why a user's close of this session's tab would ask, if it would
    /// (issues #505, #616): the session is connected, or it is a local shell
    /// with a command running. Read live, as the `close-page` handler decides.
    ///
    /// For callers that tear state down before closing: such a close must go
    /// through [`Self::request_close_tab`] so nothing changes until the answer.
    /// A split host is not counted: its own dialog asks.
    #[must_use]
    pub fn close_ask(&self, session_id: Uuid) -> Option<CloseAsk> {
        self.split_close_hooks().close_ask(session_id)
    }

    /// Whether a user's close of this session's tab would ask now.
    #[must_use]
    pub fn close_would_ask(&self, session_id: Uuid) -> bool {
        self.close_ask(session_id).is_some()
    }

    /// Records that the next close of this session's tab is the application's.
    pub(super) fn mark_programmatic_close(&self, session_id: Uuid) {
        self.split_close_hooks()
            .mark(session_id, CloseIntent::Programmatic);
    }
}

impl SplitCloseHooks {
    /// The sessions of the split the given session owns, owner first.
    ///
    /// Fails open: with no provider, or while the window layer is busy with its
    /// bridge map, the tab closes as it did before this dialog existed.
    pub(super) fn members(&self, session_id: Uuid) -> Vec<Uuid> {
        let Ok(provider) = self.members.try_borrow() else {
            tracing::warn!(session = %session_id, "split members provider busy; not asking");
            return Vec::new();
        };
        provider
            .as_ref()
            .map_or_else(Vec::new, |provider| provider(session_id))
    }

    /// Consumes the recorded intent of a session's close (default: the user).
    pub(super) fn take_intent(&self, session_id: Uuid) -> CloseIntent {
        take_intent(&mut self.intents.borrow_mut(), session_id)
    }

    /// Records the intent of the next close of a session's tab.
    pub(super) fn mark(&self, session_id: Uuid, intent: CloseIntent) {
        self.intents.borrow_mut().insert(session_id, intent);
    }

    fn name(&self, session_id: Uuid) -> String {
        self.session_info
            .borrow()
            .get(&session_id)
            .map(|info| info.name.clone())
            .unwrap_or_default()
    }

    fn page(&self, session_id: Uuid) -> Option<adw::TabPage> {
        self.sessions.borrow().get(&session_id).cloned()
    }

    /// Whether a page is still in the tab view (a dialog may outlive it).
    fn holds_page(&self, page: &adw::TabPage) -> bool {
        (0..self.tab_view.n_pages()).any(|i| self.tab_view.nth_page(i) == *page)
    }

    /// Closes sessions through their tab, without asking.
    ///
    /// Used for the guests of a split once its owner has closed: the owner's
    /// teardown (`on_split_cleanup`) gave each guest its tab back, so each one
    /// is ended through the ordinary `close-page` teardown.
    pub(super) fn close_forced(&self, session_ids: &[Uuid]) {
        for &session_id in session_ids {
            let Some(page) = self.page(session_id) else {
                tracing::warn!(
                    session = %session_id,
                    "split close: session has no tab page to close"
                );
                continue;
            };
            self.mark(session_id, CloseIntent::Programmatic);
            self.tab_view.close_page(&page);
        }
    }

    /// Finds the tabs among `session_ids` that host a split of two or more.
    pub(super) fn split_hosts(&self, session_ids: &[Uuid]) -> Vec<SplitHost> {
        session_ids
            .iter()
            .filter_map(|&owner| {
                let members = self.members(owner);
                (super::detach::split_close_decision(
                    !members.is_empty(),
                    members.len(),
                    CloseIntent::User,
                ) == super::detach::SplitCloseDecision::Ask)
                    .then(|| SplitHost {
                        owner,
                        guests: members.into_iter().filter(|&id| id != owner).collect(),
                    })
            })
            .collect()
    }

    /// Why a user's close of this session's tab would ask, if it would
    /// (issues #505, #616). Same rule as the `close-page` handler.
    pub(super) fn close_ask(&self, session_id: Uuid) -> Option<CloseAsk> {
        let is_local = self
            .session_info
            .borrow()
            .get(&session_id)
            .is_some_and(|info| info.protocol == LOCAL_SHELL_PROTOCOL);
        let relays = self.pty_relays.borrow();
        let pids = self.child_pids.borrow();
        let shell = if is_local {
            shell_state_of(&relays, &pids, session_id)
        } else {
            ShellState::NotShell
        };
        let asks = super::detach::close_confirmation_decision(
            self.confirm_connected.get(),
            CloseIntent::User,
            super::detach::liveness_of(
                self.established.borrow().contains(session_id),
                self.disconnected.borrow().contains(&session_id),
            ),
            shell,
            super::detach::SplitCloseDecision::Close,
        ) == super::detach::CloseConfirmation::Ask;
        asks.then(|| match shell {
            ShellState::Busy => CloseAsk::RunningTask(
                shell_groups(&relays, &pids, session_id)
                    .and_then(|(_, foreground)| foreground_command(foreground)),
            ),
            _ => CloseAsk::Connected,
        })
    }

    /// The sessions among `session_ids` that a user's close would ask about,
    /// split hosts left out (their dialog covers them). Same rule as the
    /// single-tab question. Connected connections first, then busy shells.
    pub(super) fn asking_among(&self, session_ids: &[Uuid]) -> (Vec<Uuid>, Vec<Uuid>) {
        let mut connected = Vec::new();
        let mut running = Vec::new();
        for &id in session_ids {
            match self.close_ask(id) {
                Some(CloseAsk::Connected) => connected.push(id),
                Some(CloseAsk::RunningTask(_)) => running.push(id),
                None => {}
            }
        }
        (connected, running)
    }

    /// The text a bulk close adds when the batch contains connected tabs.
    fn batch_connected_note(&self, connected: &[Uuid]) -> String {
        let names: Vec<String> = connected.iter().map(|&id| self.name(id)).collect();
        i18n_f(
            "These tabs have a live connection: {}. Closing them ends their sessions.",
            &[&names_text(&names)],
        )
    }

    /// The text a bulk close adds when the batch contains busy local shells.
    fn batch_running_note(&self, running: &[Uuid]) -> String {
        let names: Vec<String> = running.iter().map(|&id| self.name(id)).collect();
        i18n_f(
            "These terminals are still running a task: {}. Closing them ends it.",
            &[&names_text(&names)],
        )
    }

    /// The text a bulk close adds when the batch contains split tabs.
    pub(super) fn batch_split_note(&self, hosts: &[SplitHost]) -> String {
        let names: Vec<String> = hosts
            .iter()
            .flat_map(|host| host.guests.iter())
            .map(|&guest| self.name(guest))
            .collect();
        i18n_f(
            "Some of these tabs hold a split view. Closing them also disconnects the other sessions shown there: {}.",
            &[&names_text(&names)],
        )
    }

    /// Closes a batch the user confirmed, then the guests of its split tabs.
    pub(super) fn close_confirmed(&self, pages: &[adw::TabPage], hosts: &[SplitHost]) {
        // Every page of the batch is marked, not only the split hosts: the user
        // has answered for all of them, so a connected tab must not ask again
        // when its own close reaches the `close-page` handler.
        let confirmed: Vec<Uuid> = {
            let sessions = self.sessions.borrow();
            sessions
                .iter()
                .filter(|(_, page)| pages.contains(page))
                .map(|(id, _)| *id)
                .collect()
        };
        for session_id in confirmed {
            self.mark(session_id, CloseIntent::BatchConfirmed);
        }
        for host in hosts {
            if self.page(host.owner).is_some() {
                self.mark(host.owner, CloseIntent::BatchConfirmed);
            }
        }
        for page in pages {
            if self.holds_page(page) {
                self.tab_view.close_page(page);
            }
        }
        let guests: Vec<Uuid> = hosts
            .iter()
            .flat_map(|host| host.guests.iter().copied())
            .collect();
        self.close_forced(&guests);
    }

    /// Closes a batch of tabs, asking once when it includes a split tab or a
    /// connected one.
    pub(super) fn close_pages(&self, pages: Vec<adw::TabPage>) {
        let ids: Vec<Uuid> = {
            let sessions = self.sessions.borrow();
            pages
                .iter()
                .filter_map(|page| sessions.iter().find(|(_, p)| *p == page).map(|(id, _)| *id))
                .collect()
        };
        let hosts = self.split_hosts(&ids);
        // A split host has its own wording in the dialog, so it is not listed
        // as a connected tab as well.
        let owners: Vec<Uuid> = hosts.iter().map(|host| host.owner).collect();
        let (connected, running) = self.asking_among(&ids);
        let connected: Vec<Uuid> = connected
            .into_iter()
            .filter(|id| !owners.contains(id))
            .collect();
        let running: Vec<Uuid> = running
            .into_iter()
            .filter(|id| !owners.contains(id))
            .collect();
        if !batch_asks(hosts.len(), connected.len() + running.len()) {
            for page in &pages {
                self.tab_view.close_page(page);
            }
            return;
        }
        let Some(root) = self.tab_view.root() else {
            tracing::warn!("bulk close: no window to ask in; nothing closed");
            return;
        };
        let mut notes = Vec::new();
        if !connected.is_empty() {
            notes.push(self.batch_connected_note(&connected));
        }
        if !running.is_empty() {
            notes.push(self.batch_running_note(&running));
        }
        if !hosts.is_empty() {
            notes.push(self.batch_split_note(&hosts));
        }
        let heading = if hosts.is_empty() && connected.is_empty() {
            i18n("Close Terminals With Running Tasks?")
        } else if hosts.is_empty() {
            i18n("Close Connected Tabs?")
        } else {
            i18n("Close Tabs With Split Views?")
        };
        let dialog = adw::AlertDialog::builder()
            .heading(heading)
            .body(notes.join("\n\n"))
            .build();
        dialog.add_response("cancel", &i18n("Cancel"));
        dialog.add_response("close_all", &i18n("Close All Sessions"));
        dialog.set_response_appearance("close_all", adw::ResponseAppearance::Destructive);
        dialog.set_default_response(Some("cancel"));
        dialog.set_close_response("cancel");
        let hooks = self.clone();
        let pages = Rc::new(pages);
        let hosts = Rc::new(hosts);
        dialog.connect_response(None, move |_, response| {
            if response != "close_all" {
                return;
            }
            let hooks = hooks.clone();
            let pages = Rc::clone(&pages);
            let hosts = Rc::clone(&hosts);
            // Run after the response signal has returned, outside any borrow
            // the dispatching code may hold.
            glib::idle_add_local_once(move || hooks.close_confirmed(&pages, &hosts));
        });
        dialog.present(Some(&root));
    }

    /// Holds the close of a split tab and asks what to do with it.
    ///
    /// Called from the `close-page` handler, which returns without finishing
    /// the close; every answer calls `close_page_finish(page, false)` exactly
    /// once and then does its work.
    pub(super) fn present_single(&self, page: &adw::TabPage, owner: Uuid, members: &[Uuid]) {
        if !self.pending.borrow_mut().insert(owner) {
            // A dialog for this tab is already open.
            self.tab_view.close_page_finish(page, false);
            return;
        }
        let Some(root) = self.tab_view.root() else {
            tracing::warn!(session = %owner, "split close: no window to ask in; tab kept");
            self.pending.borrow_mut().remove(&owner);
            self.tab_view.close_page_finish(page, false);
            return;
        };
        let guests: Vec<Uuid> = members.iter().copied().filter(|&id| id != owner).collect();
        let guest_names: Vec<String> = guests.iter().map(|&id| self.name(id)).collect();
        let dialog = adw::AlertDialog::builder()
            .heading(i18n("Close Split Tab?"))
            .body(i18n_f(
                "This tab belongs to '{}'. Its split view also shows {}.\n\nRemove Split keeps every session open in its own tab. Close All Sessions disconnects all of them.",
                &[&self.name(owner), &names_text(&guest_names)],
            ))
            .build();
        dialog.add_response("cancel", &i18n("Cancel"));
        dialog.add_response("unsplit", &i18n("Remove Split"));
        dialog.add_response("close_all", &i18n("Close All Sessions"));
        dialog.set_response_appearance("close_all", adw::ResponseAppearance::Destructive);
        dialog.set_default_response(Some("unsplit"));
        dialog.set_close_response("cancel");
        let hooks = self.clone();
        let page = page.clone();
        let guests = Rc::new(guests);
        dialog.connect_response(None, move |_, response| {
            let outcome = SingleOutcome::from_response(response);
            let hooks = hooks.clone();
            let page = page.clone();
            let guests = Rc::clone(&guests);
            // Run after the response signal has returned, outside any borrow
            // the dispatching code may hold.
            glib::idle_add_local_once(move || {
                hooks.finish_single(&page, owner, &guests, outcome);
            });
        });
        dialog.present(Some(&root));
    }

    /// Holds the close of a connected tab and asks whether to end its session.
    ///
    /// Same contract as [`Self::present_single`]: called from the `close-page`
    /// handler, which returns without finishing the close, and every answer
    /// calls `close_page_finish(page, false)` exactly once. The dialog names
    /// the session and nothing else: no terminal text, host-key fingerprint or
    /// prompt. Cancel is the default and the Escape answer, so a stray Enter
    /// typed at a password prompt keeps the session.
    pub(super) fn present_connected(&self, page: &adw::TabPage, session_id: Uuid, ask: &CloseAsk) {
        if !self.pending.borrow_mut().insert(session_id) {
            // A dialog for this tab is already open.
            self.tab_view.close_page_finish(page, false);
            return;
        }
        let Some(root) = self.tab_view.root() else {
            tracing::warn!(session = %session_id, "connected close: no window to ask in; tab kept");
            self.pending.borrow_mut().remove(&session_id);
            self.tab_view.close_page_finish(page, false);
            return;
        };
        let dialog = close_dialog(ask, &self.name(session_id));
        let hooks = self.clone();
        let page = page.clone();
        dialog.connect_response(None, move |_, response| {
            let close = response == "close";
            let hooks = hooks.clone();
            let page = page.clone();
            // Run after the response signal has returned, outside any borrow
            // the dispatching code may hold.
            glib::idle_add_local_once(move || hooks.finish_connected(&page, session_id, close));
        });
        dialog.present(Some(&root));
    }

    /// Carries out the answer to the connected-tab dialog.
    fn finish_connected(&self, page: &adw::TabPage, session_id: Uuid, close: bool) {
        self.pending.borrow_mut().remove(&session_id);
        self.tab_view.close_page_finish(page, false);
        // While the dialog was open the page was closing, so libadwaita
        // ignored any close the application asked for meanwhile (a clean exit,
        // a script) and left its mark behind. Honour it now, whatever the
        // answer: the session it belonged to is gone either way.
        let late_close = self.intents.borrow_mut().remove(&session_id).is_some();
        tracing::debug!(session = %session_id, close, late_close, "connected close answered");
        if !self.holds_page(page) {
            return;
        }
        if close {
            // The user has answered for this close, so the handler must not ask
            // again, also when the session ended while the dialog was open.
            self.mark(session_id, CloseIntent::BatchConfirmed);
            self.tab_view.close_page(page);
        } else if late_close {
            self.close_forced(&[session_id]);
        }
    }

    /// Carries out the answer to the single-tab dialog.
    fn finish_single(
        &self,
        page: &adw::TabPage,
        owner: Uuid,
        guests: &[Uuid],
        outcome: SingleOutcome,
    ) {
        self.pending.borrow_mut().remove(&owner);
        self.tab_view.close_page_finish(page, false);
        // While the dialog was open the page was closing, so libadwaita
        // ignored any close the application asked for meanwhile (a clean exit,
        // a script) and left its mark behind. Honour it now.
        let late_close = self.intents.borrow_mut().remove(&owner).is_some();
        tracing::debug!(session = %owner, ?outcome, late_close, "split close answered");
        match outcome {
            SingleOutcome::CloseAll => {
                self.close_forced(&[owner]);
                self.close_forced(guests);
            }
            SingleOutcome::Cancel | SingleOutcome::RemoveSplit if late_close => {
                self.close_forced(&[owner]);
            }
            SingleOutcome::RemoveSplit => self.remove_split(page),
            SingleOutcome::Cancel => {}
        }
    }

    /// Dissolves the split of `page` through `win.unsplit`, as `tab.unsplit`
    /// does: that action acts on the selected tab, so the page is selected
    /// first.
    fn remove_split(&self, page: &adw::TabPage) {
        self.tab_view.set_selected_page(page);
        let Some(window) = self
            .tab_view
            .root()
            .and_then(|root| root.downcast::<gtk4::ApplicationWindow>().ok())
        else {
            tracing::warn!("split close: could not find ApplicationWindow for Remove Split");
            return;
        };
        if !gtk4::prelude::ActionGroupExt::is_action_enabled(&window, "unsplit") {
            tracing::debug!("split close: win.unsplit is disabled; split kept");
            return;
        }
        gtk4::prelude::ActionGroupExt::activate_action(&window, "unsplit", None);
    }
}

#[cfg(test)]
mod tests {
    use super::{batch_asks, summarize_names};

    /// A batch asks for a split tab or a connected one, once for both.
    #[test]
    fn a_batch_asks_for_a_split_host_or_a_connected_tab() {
        assert!(!batch_asks(0, 0), "nothing to lose closes at once");
        assert!(batch_asks(1, 0));
        assert!(batch_asks(0, 1));
        assert!(batch_asks(2, 3));
    }

    fn names(n: usize) -> Vec<String> {
        (0..n).map(|i| format!("host{i}")).collect()
    }

    #[test]
    fn summarize_names_shows_all_up_to_limit() {
        for n in 1..=3 {
            let list = names(n);
            let (shown, rest) = summarize_names(&list, 3);
            assert_eq!(shown.len(), n);
            assert_eq!(rest, 0);
        }
    }

    #[test]
    fn summarize_names_truncates_to_three_plus_count() {
        let list = names(5);
        let (shown, rest) = summarize_names(&list, 3);
        assert_eq!(shown, ["host0", "host1", "host2"]);
        assert_eq!(rest, 2);
    }

    #[test]
    fn summarize_names_empty_and_one() {
        let (shown, rest) = summarize_names(&[], 3);
        assert!(shown.is_empty());
        assert_eq!(rest, 0);
        let one = names(1);
        assert_eq!(summarize_names(&one, 3), (vec!["host0"], 0));
    }
}

#[cfg(test)]
mod connected_close_gui_tests {
    use super::*;

    /// A user's close of a tab asks only when its session is connected and the
    /// setting is on; nothing is torn down until the answer.
    ///
    /// One notebook per process: a second `adw::TabView` in a run crashes GTK.
    #[test]
    #[ignore = "initialises GTK: needs a display and its own process; run with xvfb-run -a scripts/run-ignored-gui-tests.sh"]
    fn a_connected_tab_is_held_until_answered() {
        if gtk4::init().is_err() || libadwaita::init().is_err() {
            return;
        }
        let notebook = TerminalNotebook::new(false);
        // The dialog needs a window to be presented in.
        let window = gtk4::Window::new();
        window.set_child(Some(notebook.widget()));
        let settings = rustconn_core::config::TerminalSettings::default();
        let create = |n: u128| {
            notebook.create_terminal_tab_with_settings(
                Uuid::from_u128(n),
                "ssh host",
                "ssh",
                None,
                &settings,
                None,
                &[],
            )
        };
        let holds = |id: Uuid| {
            let page = notebook.sessions.borrow().get(&id).cloned();
            page.is_some_and(|page| {
                (0..notebook.tab_view.n_pages()).any(|i| notebook.tab_view.nth_page(i) == page)
            })
        };

        // Still connecting: closes at once.
        let connecting = create(1);
        assert!(!notebook.close_would_ask(connecting));
        notebook.request_close_tab(connecting);
        assert!(!holds(connecting), "a connecting tab closes without asking");

        // Connected: held, and no teardown happened.
        let connected = create(2);
        notebook.mark_session_established(connected);
        assert!(notebook.close_would_ask(connected));
        notebook.request_close_tab(connected);
        assert!(holds(connected), "a connected tab is held for the answer");
        assert!(notebook.is_session_established(connected));
        assert!(notebook.split_close_pending.borrow().contains(&connected));

        // The application's own close (Disconnect) never asks.
        let disconnect = create(3);
        notebook.mark_session_established(disconnect);
        notebook.close_tab(disconnect);
        assert!(!holds(disconnect));

        // The setting off: no question.
        notebook.set_confirm_close_connected(false);
        let off = create(4);
        notebook.mark_session_established(off);
        assert!(!notebook.close_would_ask(off));
        notebook.request_close_tab(off);
        assert!(!holds(off));
    }

    /// A bulk close with a connected tab holds every page for one question, and
    /// the confirmed close marks every page so none of them asks again.
    ///
    /// One notebook per process, so this is its own test.
    #[test]
    #[ignore = "initialises GTK: needs a display and its own process; run with xvfb-run -a scripts/run-ignored-gui-tests.sh"]
    fn a_batch_with_a_connected_tab_asks_once() {
        if gtk4::init().is_err() || libadwaita::init().is_err() {
            return;
        }
        let notebook = TerminalNotebook::new(false);
        let window = gtk4::Window::new();
        window.set_child(Some(notebook.widget()));
        let settings = rustconn_core::config::TerminalSettings::default();
        let create = |n: u128| {
            notebook.create_terminal_tab_with_settings(
                Uuid::from_u128(n),
                "ssh host",
                "ssh",
                None,
                &settings,
                None,
                &[],
            )
        };
        let (a, b, idle) = (create(1), create(2), create(3));
        notebook.mark_session_established(a);
        notebook.mark_session_established(b);
        let pages: Vec<adw::TabPage> = [a, b, idle]
            .iter()
            .filter_map(|id| notebook.sessions.borrow().get(id).cloned())
            .collect();
        let hooks = notebook.split_close_hooks();

        assert_eq!(hooks.asking_among(&[a, b, idle]).0, vec![a, b]);
        hooks.close_pages(pages.clone());
        assert_eq!(
            notebook.tab_view.n_pages(),
            3,
            "the batch waits for its one answer"
        );

        hooks.close_confirmed(&pages, &[]);
        assert!(
            notebook.split_close_pending.borrow().is_empty(),
            "no tab asked again"
        );
        assert!(
            (0..notebook.tab_view.n_pages())
                .all(|i| !pages.contains(&notebook.tab_view.nth_page(i))),
            "every page of the confirmed batch closed"
        );
    }
}
