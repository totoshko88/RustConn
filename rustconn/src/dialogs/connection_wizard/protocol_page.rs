//! Step 1: Protocol selection page
//!
//! Displays protocols in five groups with headers, side by side when there is
//! room and wrapping on narrow windows: Secure Shell | Remote Desktop |
//! Terminal | Cloud (AWS SSM, Google Cloud IAP, Azure, Zero Trust) |
//! Infrastructure (Kubernetes, Proxmox VE, Web). No group has more than four
//! cards, so none scrolls at the dialog's default size.
//! Each button shows icon + label + subtitle for discoverability.
//! A search entry on top filters the cards by name and description.
//! Clicking a protocol advances to Step 2; the footer also offers Advanced,
//! Import Connections and New Dynamic Folder.

use std::cell::RefCell;
use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::{Box as GtkBox, Button, Image, Label, Orientation};
use libadwaita as adw;
use libadwaita::prelude::{AdwDialogExt, NavigationPageExt};
use rustconn_core::models::{ProtocolType, ZeroTrustProvider};

use crate::i18n::{i18n, i18n_f};

/// Protocol page — Step 1 of the wizard
pub struct ProtocolPage {
    pub page: adw::NavigationPage,
    /// The FlowBox holding the five groups; the wizard's breakpoints fold it
    /// to three, then two groups per line in a narrow dialog.
    pub groups: gtk4::FlowBox,
    on_protocol_selected:
        Rc<RefCell<Option<Box<dyn Fn(ProtocolType, bool, Option<ZeroTrustProvider>)>>>>,
    on_advanced: Rc<RefCell<Option<Box<dyn Fn()>>>>,
    on_proxmox: Rc<RefCell<Option<Box<dyn Fn()>>>>,
    on_import: Rc<RefCell<Option<Box<dyn Fn()>>>>,
}

/// Protocol button definition
struct ProtocolDef {
    protocol: ProtocolType,
    label: &'static str,
    subtitle: String,
    icon: &'static str,
    /// Drawn when the icon theme and the app's resource lack `icon`.
    fallback: &'static str,
    /// Index into [`group_titles`]
    group: usize,
    /// `true` for the "Custom Command" card, which shares `ProtocolType::ZeroTrust`
    /// with the "Zero Trust" card but opens the wizard in custom-command mode.
    is_custom_command: bool,
    /// `true` for the "Proxmox VE" card, which opens the Proxmox folder page
    /// instead of a connection; its `protocol` is not used.
    is_proxmox: bool,
    /// The Zero Trust provider the form opens on; `None` for the cards of other types and Custom Command.
    zt_provider: Option<ZeroTrustProvider>,
    /// Extra search words that are not translated (provider names and
    /// abbreviations people type), matched like the label.
    keywords: &'static str,
    /// Longer tooltip and accessible description; `None` gives the tooltip
    /// "{label} connection". The accessible name is always "{label} connection",
    /// so it contains the text on the card (voice control says what it reads).
    tooltip: Option<String>,
}

/// A card on the page: its definition's index and its button.
struct Card {
    index: usize,
    button: Button,
}

/// The five group titles, left to right.
fn group_titles() -> [String; 5] {
    [
        i18n("Secure Shell"),
        i18n("Remote Desktop"),
        i18n("Terminal"),
        i18n("Cloud"),
        i18n("Infrastructure"),
    ]
}

/// Every card, in reading order: group by group, top to bottom. Search and
/// Enter use this order, so the first match is the first card on screen.
fn card_defs() -> Vec<ProtocolDef> {
    let def = |protocol, label, subtitle: String, icon, group| ProtocolDef {
        protocol,
        label,
        subtitle,
        icon,
        fallback: "computer-symbolic",
        group,
        is_custom_command: false,
        is_proxmox: false,
        zt_provider: None,
        keywords: "",
        tooltip: None,
    };
    // A Zero Trust card that opens the form on `provider`.
    let provider_card = |provider, label, subtitle: String, icon, keywords, tooltip: String| {
        let mut card = def(ProtocolType::ZeroTrust, label, subtitle, icon, 3);
        card.fallback = "channel-secure-symbolic";
        card.zt_provider = Some(provider);
        card.keywords = keywords;
        card.tooltip = Some(tooltip);
        card
    };
    let mut custom = def(
        ProtocolType::ZeroTrust,
        "Custom Command",
        i18n("Run any CLI tool"),
        "system-run-symbolic",
        2,
    );
    custom.is_custom_command = true;
    let mut proxmox = def(
        ProtocolType::Ssh,
        "Proxmox VE",
        i18n("VMs and containers"),
        "rustconn-proxmox-symbolic",
        4,
    );
    proxmox.is_proxmox = true;
    vec![
        def(
            ProtocolType::Ssh,
            "SSH",
            i18n("Secure remote shell"),
            "utilities-terminal-symbolic",
            0,
        ),
        def(
            ProtocolType::Sftp,
            "SFTP",
            i18n("File transfer"),
            "folder-remote-symbolic",
            0,
        ),
        def(
            ProtocolType::Mosh,
            "MOSH",
            i18n("Mobile shell"),
            "network-cellular-signal-excellent-symbolic",
            0,
        ),
        def(
            ProtocolType::Rdp,
            "RDP",
            i18n("Windows desktop"),
            "computer-symbolic",
            1,
        ),
        def(
            ProtocolType::Vnc,
            "VNC",
            i18n("Screen sharing"),
            "preferences-desktop-remote-desktop-symbolic",
            1,
        ),
        def(
            ProtocolType::Spice,
            "SPICE",
            i18n("VM display"),
            "video-display-symbolic",
            1,
        ),
        def(
            ProtocolType::WinRm,
            "WinRM",
            i18n("Windows PowerShell"),
            "utilities-terminal-symbolic",
            1,
        ),
        def(
            ProtocolType::Telnet,
            "Telnet",
            i18n("Unencrypted"),
            "network-wired-symbolic",
            2,
        ),
        def(
            ProtocolType::Serial,
            "Serial",
            i18n("Console port"),
            "media-removable-symbolic",
            2,
        ),
        custom,
        provider_card(
            ZeroTrustProvider::AwsSsm,
            "AWS SSM",
            i18n("Session Manager"),
            "fa-brands-aws-symbolic",
            "amazon aws ssm",
            i18n("AWS Systems Manager Session Manager"),
        ),
        provider_card(
            ZeroTrustProvider::GcpIap,
            "Google Cloud IAP",
            i18n("IAP tunnel"),
            "fa-brands-google-symbolic",
            "gcp google cloud iap",
            i18n("Google Cloud Identity-Aware Proxy tunnel"),
        ),
        // One card for both Azure providers; the form opens on Bastion and
        // its Provider row offers Azure SSH.
        provider_card(
            ZeroTrustProvider::AzureBastion,
            "Azure",
            i18n("Bastion or SSH"),
            // Font Awesome has no Azure mark; the Microsoft one is the
            // vendor's own.
            "fa-brands-microsoft-symbolic",
            "azure bastion ssh aad",
            i18n("Azure Bastion or Azure SSH"),
        ),
        {
            let mut zero_trust = def(
                ProtocolType::ZeroTrust,
                "Zero Trust",
                i18n("Other providers"),
                "channel-secure-symbolic",
                3,
            );
            // AWS, Google Cloud and Azure have their own cards, so this one
            // opens on the first of the others.
            zero_trust.zt_provider = Some(ZeroTrustProvider::CloudflareAccess);
            zero_trust.keywords = "cloudflare teleport tailscale boundary hoop";
            zero_trust
        },
        {
            let mut k8s = def(
                ProtocolType::Kubernetes,
                "Kubernetes",
                i18n("Pod shell"),
                "fa-brands-kubernetes-symbolic",
                4,
            );
            k8s.fallback = "application-x-executable-symbolic";
            k8s
        },
        proxmox,
        def(
            ProtocolType::Web,
            "Web",
            i18n("Browser URL"),
            "web-browser-symbolic",
            4,
        ),
    ]
}

/// `true` when every word of `query` occurs in the card's name, description or
/// keywords, ignoring case. An empty query matches everything.
fn card_matches(query: &str, def: &ProtocolDef) -> bool {
    let text = format!("{} {} {}", def.label, def.subtitle, def.keywords).to_lowercase();
    query
        .to_lowercase()
        .split_whitespace()
        .all(|word| text.contains(word))
}

/// Which of `defs` the query leaves visible, in the same order.
fn visible_cards(query: &str, defs: &[ProtocolDef]) -> Vec<bool> {
    defs.iter().map(|d| card_matches(query, d)).collect()
}

/// The button of the first visible card, in reading order.
fn first_visible(cards: &[(usize, Button)], visible: &[bool]) -> Option<Button> {
    cards
        .iter()
        .find(|(index, _)| visible[*index])
        .map(|(_, button)| button.clone())
}

/// `true` when at least one card of `group` is visible.
fn group_has_match(group: usize, defs: &[ProtocolDef], visible: &[bool]) -> bool {
    defs.iter()
        .zip(visible)
        .any(|(d, shown)| *shown && d.group == group)
}

impl ProtocolPage {
    /// Creates the protocol selection page.
    ///
    /// Layout: five groups, each a header label with its protocol buttons
    /// stacked beneath it; up to five groups per line. `dialog` is the wizard
    /// that Escape in an empty search closes.
    #[must_use]
    pub fn new(dialog: &adw::Dialog) -> Self {
        let on_protocol_selected: Rc<
            RefCell<Option<Box<dyn Fn(ProtocolType, bool, Option<ZeroTrustProvider>)>>>,
        > = Rc::new(RefCell::new(None));
        let on_advanced: Rc<RefCell<Option<Box<dyn Fn()>>>> = Rc::new(RefCell::new(None));
        let on_proxmox: Rc<RefCell<Option<Box<dyn Fn()>>>> = Rc::new(RefCell::new(None));
        let on_import: Rc<RefCell<Option<Box<dyn Fn()>>>> = Rc::new(RefCell::new(None));

        let content = GtkBox::new(Orientation::Vertical, 12);
        content.set_margin_top(12);
        content.set_margin_bottom(12);
        content.set_margin_start(12);
        content.set_margin_end(12);

        let clamp = adw::Clamp::builder()
            .maximum_size(720)
            // No tightening margin: the five groups need the full width to
            // sit side by side in the normal-sized dialog.
            .tightening_threshold(720)
            .child(&content)
            .build();

        let defs = card_defs();
        let group_titles = group_titles();

        // The five groups go in a FlowBox: always five side by side in the
        // normal dialog, three per line below the wizard's 640sp breakpoint and
        // two below 480sp (the adaptive minimum is 360 px wide). Each group starts at the top and its
        // buttons keep their own height, so the cards line up in rows across the
        // groups even though the groups have three or four cards; they
        // used to stretch to fill the column, which put every column's cards at
        // different heights. Homogeneous children: GTK 4.14 mis-measures a
        // non-homogeneous FlowBox.
        let columns_box = gtk4::FlowBox::builder()
            .homogeneous(true)
            .min_children_per_line(5)
            .max_children_per_line(5)
            .selection_mode(gtk4::SelectionMode::None)
            .column_spacing(6)
            .row_spacing(18)
            .valign(gtk4::Align::Start)
            .build();

        let mut cards: Vec<Card> = Vec::with_capacity(defs.len());
        let mut group_children: Vec<gtk4::Widget> = Vec::with_capacity(group_titles.len());
        // A wrapped header (a wider font, as on macOS, turns "Remote Desktop"
        // into two lines) must not push its column down: the headers share one
        // height. Collected here, equalized once the widths are known. The cards
        // are not levelled across the groups: that would give every row the
        // height of its tallest card and grow the dialog past its height.
        let mut headers: Vec<gtk4::Widget> = Vec::new();
        for (group, title) in group_titles.iter().enumerate() {
            let column = GtkBox::new(Orientation::Vertical, 12);
            column.set_valign(gtk4::Align::Start);
            // The groups share the line's width; at their natural width they
            // sat in the middle with "Remote Desktop" wrapped to two lines.
            column.set_hexpand(true);

            // Column header (centered)
            let header = Label::new(Some(title));
            header.add_css_class("heading");
            // Capped (a little wider than the cards: "Remote Desktop" fits on
            // one line) so a long translation does not widen the group, and
            // filling the group's width (centred text) so it wraps only when
            // the group is really that narrow.
            header.set_halign(gtk4::Align::Fill);
            header.set_wrap(true);
            // WordChar breaks inside a word only where it would not fit
            // otherwise ("Fjernskrivebord" at 1.5x text widened the groups).
            header.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
            header.set_justify(gtk4::Justification::Center);
            header.set_max_width_chars(16);
            header.set_margin_bottom(6);
            column.append(&header);
            headers.push(header.clone().upcast());
            for (index, def) in defs.iter().enumerate().filter(|(_, d)| d.group == group) {
                let btn = Self::create_protocol_button(def, &on_protocol_selected, &on_proxmox);
                column.append(&btn);
                cards.push(Card { index, button: btn });
            }

            columns_box.insert(&column, -1);
            if let Some(child) = column.parent() {
                group_children.push(child);
            }
        }
        // The FlowBox only lays the groups out; the cards inside take focus.
        crate::dialogs::widgets::make_flow_box_layout_only(&columns_box);

        content.append(&columns_box);

        // Shown instead of the groups when the search matches nothing.
        let no_results = adw::StatusPage::builder()
            .icon_name("edit-find-symbolic")
            .title(i18n("No Results"))
            .description(i18n("No connection type matches your search."))
            .visible(false)
            .build();
        content.append(&no_results);

        // Search entry, pinned under the header bar so it stays in view while
        // the groups scroll.
        let search = gtk4::SearchEntry::builder()
            .placeholder_text(i18n("Search connection types…"))
            .hexpand(true)
            .build();
        search.update_property(&[gtk4::accessible::Property::Label(&i18n(
            "Search connection types",
        ))]);
        let search_clamp = adw::Clamp::builder()
            .maximum_size(720)
            .tightening_threshold(720)
            .child(&search)
            .margin_top(6)
            .margin_start(12)
            .margin_end(12)
            .build();

        let filter = Rc::new({
            let search = search.clone();
            let columns_box = columns_box.clone();
            let no_results = no_results.clone();
            let cards: Vec<(usize, Button)> =
                cards.iter().map(|c| (c.index, c.button.clone())).collect();
            move || {
                let visible = visible_cards(&search.text(), &defs);
                for (index, button) in &cards {
                    button.set_visible(visible[*index]);
                }
                for (group, child) in group_children.iter().enumerate() {
                    child.set_visible(group_has_match(group, &defs, &visible));
                }
                let any = visible.iter().any(|v| *v);
                columns_box.set_visible(any);
                no_results.set_visible(!any);
                first_visible(&cards, &visible)
            }
        });

        let filter_changed = filter.clone();
        search.connect_search_changed(move |_| {
            filter_changed();
        });
        // Enter takes the first match in reading order. The filter runs again
        // first: search-changed is delayed, so a fast Enter would see the
        // previous result.
        let filter_activate = filter.clone();
        search.connect_activate(move |_| {
            if let Some(button) = filter_activate() {
                button.emit_clicked();
            }
        });
        // Escape clears the text first and only then closes the dialog; Down
        // moves to the first visible card (Tab does too).
        let keys = gtk4::EventControllerKey::new();
        keys.set_propagation_phase(gtk4::PropagationPhase::Capture);
        let search_keys = search.clone();
        let filter_keys = filter.clone();
        let dialog_keys = dialog.downgrade();
        keys.connect_key_pressed(move |_, key, _, _| match key {
            gtk4::gdk::Key::Escape => {
                if search_keys.text().is_empty() {
                    // The entry would swallow the key; close the dialog itself.
                    // Not `window.close`: an AdwDialog is not a window, so that
                    // action would resolve to the main window behind it.
                    if let Some(dialog) = dialog_keys.upgrade() {
                        dialog.close();
                    }
                } else {
                    search_keys.set_text("");
                }
                gtk4::glib::Propagation::Stop
            }
            gtk4::gdk::Key::Down => {
                if let Some(button) = filter_keys() {
                    button.grab_focus();
                }
                gtk4::glib::Propagation::Stop
            }
            _ => gtk4::glib::Propagation::Proceed,
        });
        search.add_controller(keys);

        // Footer: Advanced on the left, the two other ways to add things on
        // the right. A homogeneous FlowBox so the three buttons share a line
        // when there is room and stack below that (the dialog is 360 px wide
        // at its narrowest).
        let advanced_btn = Button::with_label(&i18n("Advanced…"));
        advanced_btn.add_css_class("flat");
        advanced_btn.set_tooltip_text(Some(&i18n("Open full connection editor")));
        advanced_btn.update_property(&[gtk4::accessible::Property::Label(&i18n(
            "Open full connection editor",
        ))]);
        let import_btn = Button::with_label(&i18n("Import Connections"));
        import_btn.add_css_class("flat");
        import_btn.set_tooltip_text(Some(&i18n(
            "Import connections from a file or another tool",
        )));
        let folder_btn = Button::with_label(&i18n("New Dynamic Folder"));
        folder_btn.add_css_class("flat");
        folder_btn.set_tooltip_text(Some(&i18n(
            "Create a folder that fills itself from a Proxmox VE host",
        )));

        let footer = gtk4::FlowBox::builder()
            .homogeneous(true)
            .min_children_per_line(1)
            .max_children_per_line(3)
            .selection_mode(gtk4::SelectionMode::None)
            .column_spacing(6)
            .row_spacing(0)
            .margin_top(6)
            .margin_bottom(6)
            .margin_start(12)
            .margin_end(12)
            .build();
        footer.insert(&advanced_btn, -1);
        footer.insert(&import_btn, -1);
        footer.insert(&folder_btn, -1);
        crate::dialogs::widgets::make_flow_box_layout_only(&footer);

        let on_advanced_clone = on_advanced.clone();
        advanced_btn.connect_clicked(move |_| {
            if let Some(ref cb) = *on_advanced_clone.borrow() {
                cb();
            }
        });
        let on_import_clone = on_import.clone();
        import_btn.connect_clicked(move |_| {
            if let Some(ref cb) = *on_import_clone.borrow() {
                cb();
            }
        });
        // The same page as the Proxmox VE card: the only dynamic folder the
        // wizard creates.
        let on_proxmox_clone = on_proxmox.clone();
        folder_btn.connect_clicked(move |_| {
            if let Some(ref cb) = *on_proxmox_clone.borrow() {
                cb();
            }
        });

        let toolbar_view = adw::ToolbarView::new();
        toolbar_view.add_top_bar(&adw::HeaderBar::new());
        toolbar_view.add_top_bar(&search_clamp);
        // Scrolls when the groups wrap to more lines than the dialog is tall.
        let scrolled = gtk4::ScrolledWindow::builder()
            .hscrollbar_policy(gtk4::PolicyType::Never)
            .vexpand(true)
            // Reports the grid's full height, so the wizard can grow to fit it
            // (`ProtocolPage::fit_on_resize`); the dialog still scrolls
            // when the window is too short for that.
            .propagate_natural_height(true)
            .child(&clamp)
            .build();
        toolbar_view.set_content(Some(&scrolled));
        toolbar_view.add_bottom_bar(&footer);

        let page = adw::NavigationPage::builder()
            .title(i18n("New Connection"))
            .child(&toolbar_view)
            .build();
        Self::fit_on_resize(&columns_box, headers, &page, dialog);

        // The search entry has focus when the page opens, and again when the
        // user comes back to it.
        let focus_search = search.clone();
        page.connect_showing(move |_| {
            let search = focus_search.clone();
            gtk4::glib::idle_add_local_once(move || {
                search.grab_focus();
            });
        });
        let focus_search = search.clone();
        page.connect_map(move |_| {
            let search = focus_search.clone();
            gtk4::glib::idle_add_local_once(move || {
                search.grab_focus();
            });
        });

        Self {
            page,
            groups: columns_box,
            on_protocol_selected,
            on_advanced,
            on_proxmox,
            on_import,
        }
    }

    /// Connect callback for the Import Connections button
    pub fn connect_import<F: Fn() + 'static>(&self, f: F) {
        *self.on_import.borrow_mut() = Some(Box::new(f));
    }

    /// Connect callback for protocol selection
    /// The bool parameter indicates "custom command mode" (true for Custom Command shortcut);
    /// the provider is the one a Zero Trust card opens the form on.
    pub fn connect_protocol_selected<
        F: Fn(ProtocolType, bool, Option<ZeroTrustProvider>) + 'static,
    >(
        &self,
        f: F,
    ) {
        *self.on_protocol_selected.borrow_mut() = Some(Box::new(f));
    }

    /// Connect callback for the Proxmox VE card
    pub fn connect_proxmox<F: Fn() + 'static>(&self, f: F) {
        *self.on_proxmox.borrow_mut() = Some(Box::new(f));
    }

    /// Keeps the group headers one height at whatever width the groups
    /// currently have, then grows `dialog` to the height `page` needs.
    ///
    /// Not a `gtk::SizeGroup`: it measures a label without a width limit, as one
    /// line, so a header that wraps at its real width still comes out taller
    /// than the others. This measures at the allocated width instead.
    ///
    /// The dialog's 580 px fit the grid at the GNOME font; a wider one (macOS)
    /// wraps more labels and left the last row behind a scroll bar. The fit is
    /// measured after the headers are levelled, because the levelling is what
    /// makes the tallest group taller. It never shrinks the dialog, so the
    /// later pages keep its height and it does not jump between steps;
    /// libadwaita still caps the dialog at the window's height.
    ///
    /// The widths are known only after a layout, so the work runs from a tick
    /// callback — but only while they settle: it is armed when the grid is
    /// shown and when the dialog crosses a breakpoint (the two moments the
    /// group width changes), and stops after two frames without a change. A
    /// callback left running would make GTK draw a frame on every tick for as
    /// long as the dialog is open.
    fn fit_on_resize(
        columns_box: &gtk4::FlowBox,
        headers: Vec<gtk4::Widget>,
        page: &adw::NavigationPage,
        dialog: &adw::Dialog,
    ) {
        let fit = Rc::new(HeaderFit {
            headers,
            dialog: dialog.downgrade(),
            page: page.downgrade(),
            last: std::cell::Cell::new((0, 0)),
            running: std::cell::Cell::new(false),
        });
        {
            let fit = Rc::clone(&fit);
            columns_box.connect_map(move |flow| HeaderFit::arm(&fit, flow));
        }
        let flow = columns_box.downgrade();
        dialog.connect_current_breakpoint_notify(move |_| {
            if let Some(flow) = flow.upgrade() {
                HeaderFit::arm(&fit, &flow);
            }
        });
    }
    /// Connect callback for Advanced button
    pub fn connect_advanced<F: Fn() + 'static>(&self, f: F) {
        *self.on_advanced.borrow_mut() = Some(Box::new(f));
    }

    /// Creates a single protocol button (icon + label + subtitle, vertically stacked)
    fn create_protocol_button(
        proto_def: &ProtocolDef,
        on_selected: &Rc<
            RefCell<Option<Box<dyn Fn(ProtocolType, bool, Option<ZeroTrustProvider>)>>>,
        >,
        on_proxmox: &Rc<RefCell<Option<Box<dyn Fn()>>>>,
    ) -> Button {
        let btn = Button::builder()
            .css_classes(["flat", "protocol-button"])
            .height_request(88)
            .build();

        let btn_content = GtkBox::new(Orientation::Vertical, 2);
        btn_content.set_valign(gtk4::Align::Start);
        btn_content.set_halign(gtk4::Align::Center);

        // The brand marks (Font Awesome, the Proxmox mark) come from a
        // compiled resource; a build without it shows the card's generic icon
        // instead of a broken-image glyph. The icon is decoration: the label
        // is the accessible name. Not a fallback list: GTK searches every theme for every name before
        // the app's resource, so the theme's computer icon would always win.
        let has_icon = gtk4::gdk::Display::default()
            .is_some_and(|display| gtk4::IconTheme::for_display(&display).has_icon(proto_def.icon));
        let icon = Image::from_icon_name(if has_icon {
            proto_def.icon
        } else {
            proto_def.fallback
        });
        icon.set_pixel_size(32);
        btn_content.append(&icon);

        let label = Label::new(Some(proto_def.label));
        label.set_wrap(true);
        label.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
        label.set_justify(gtk4::Justification::Center);
        label.set_max_width_chars(12);
        label.add_css_class("caption-heading");
        btn_content.append(&label);

        let subtitle = Label::new(Some(&proto_def.subtitle));
        // A long subtitle ("Windows PowerShell", or longer once translated)
        // wraps instead of widening the card: the widest card sets the width
        // of every group, and five groups have to fit side by side.
        subtitle.set_wrap(true);
        // As the header: a word too long for the card breaks rather than
        // widening every group past the dialog.
        subtitle.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
        subtitle.set_justify(gtk4::Justification::Center);
        subtitle.set_max_width_chars(12);
        subtitle.add_css_class("caption");
        subtitle.add_css_class("dim-label");
        btn_content.append(&subtitle);

        btn.set_child(Some(&btn_content));

        let protocol = proto_def.protocol;
        let is_custom_cmd = proto_def.is_custom_command;
        let zt_provider = proto_def.zt_provider;
        let name = i18n_f("{} connection", &[proto_def.label]);
        let tooltip = proto_def.tooltip.clone().unwrap_or_else(|| name.clone());
        btn.set_tooltip_text(Some(&tooltip));
        btn.update_property(&[gtk4::accessible::Property::Label(&name)]);
        if proto_def.tooltip.is_some() {
            btn.update_property(&[gtk4::accessible::Property::Description(&tooltip)]);
        }

        let on_selected_clone = on_selected.clone();
        let on_proxmox_clone = on_proxmox.clone();
        let is_proxmox = proto_def.is_proxmox;
        btn.connect_clicked(move |_| {
            if is_proxmox {
                if let Some(ref cb) = *on_proxmox_clone.borrow() {
                    cb();
                }
            } else if let Some(ref cb) = *on_selected_clone.borrow() {
                cb(protocol, is_custom_cmd, zt_provider);
            }
        });

        btn
    }
}

/// State of [`ProtocolPage::fit_on_resize`]: the headers it levels and the
/// dialog it grows.
struct HeaderFit {
    headers: Vec<gtk4::Widget>,
    dialog: gtk4::glib::WeakRef<adw::Dialog>,
    page: gtk4::glib::WeakRef<adw::NavigationPage>,
    /// `(grid width, first header width)` at the last levelling.
    last: std::cell::Cell<(i32, i32)>,
    /// Whether a tick callback is already running.
    running: std::cell::Cell<bool>,
}

impl HeaderFit {
    /// Levels and fits on the coming frames until the widths stop changing.
    fn arm(fit: &Rc<Self>, flow: &gtk4::FlowBox) {
        if fit.running.replace(true) {
            return;
        }
        let fit = Rc::clone(fit);
        // `add_tick_callback` takes an `Fn`, so the count lives in a `Cell`.
        let unchanged = std::cell::Cell::new(0_u8);
        flow.add_tick_callback(move |flow, _| {
            let key = (flow.width(), fit.headers.first().map_or(0, |h| h.width()));
            if key.0 > 0 && key != fit.last.get() {
                fit.last.set(key);
                fit.level();
                unchanged.set(0);
            } else if key.0 > 0 {
                unchanged.set(unchanged.get().saturating_add(1));
            }
            if unchanged.get() >= 2 {
                fit.running.set(false);
                gtk4::glib::ControlFlow::Break
            } else {
                gtk4::glib::ControlFlow::Continue
            }
        });
    }

    fn level(&self) {
        for header in &self.headers {
            header.set_height_request(-1);
        }
        let tallest = self
            .headers
            .iter()
            .filter(|h| h.width() > 0)
            .map(|h| h.measure(Orientation::Vertical, h.width()).0)
            .fold(0, i32::max);
        for header in &self.headers {
            header.set_height_request(tallest);
        }
        if let (Some(dialog), Some(page)) = (self.dialog.upgrade(), self.page.upgrade()) {
            let (_, natural, _, _) = page.measure(Orientation::Vertical, page.width());
            if natural > dialog.content_height() {
                dialog.set_content_height(natural);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels_in(group: usize) -> Vec<&'static str> {
        card_defs()
            .iter()
            .filter(|d| d.group == group)
            .map(|d| d.label)
            .collect()
    }

    fn shown(query: &str) -> Vec<&'static str> {
        let defs = card_defs();
        let visible = visible_cards(query, &defs);
        defs.iter()
            .zip(visible)
            .filter(|(_, v)| *v)
            .map(|(d, _)| d.label)
            .collect()
    }

    #[test]
    fn groups_are_balanced_and_complete() {
        assert_eq!(labels_in(0), ["SSH", "SFTP", "MOSH"]);
        assert_eq!(labels_in(1), ["RDP", "VNC", "SPICE", "WinRM"]);
        assert_eq!(labels_in(2), ["Telnet", "Serial", "Custom Command"]);
        assert_eq!(
            labels_in(3),
            ["AWS SSM", "Google Cloud IAP", "Azure", "Zero Trust"]
        );
        assert_eq!(labels_in(4), ["Kubernetes", "Proxmox VE", "Web"]);
        // No column is taller than four cards, so none scrolls.
        assert!((0..5).all(|g| labels_in(g).len() <= 4));
        assert_eq!(card_defs().len(), 17);
    }

    #[test]
    fn cards_are_listed_group_by_group() {
        let groups: Vec<usize> = card_defs().iter().map(|d| d.group).collect();
        assert!(groups.windows(2).all(|w| w[0] <= w[1]));
    }

    #[test]
    fn empty_query_shows_everything() {
        assert_eq!(shown("").len(), 17);
        assert_eq!(shown("   ").len(), 17);
    }

    #[test]
    fn query_matches_name_and_description_ignoring_case() {
        assert_eq!(shown("spice"), ["SPICE"]);
        assert_eq!(shown("POWERSHELL"), ["WinRM"]);
        assert_eq!(shown("browser"), ["Web"]);
    }

    #[test]
    fn every_word_must_match_and_order_is_reading_order() {
        assert_eq!(shown("shell"), ["SSH", "MOSH", "WinRM", "Kubernetes"]);
        assert_eq!(shown("secure shell"), ["SSH"]);
        assert!(shown("shell zzz").is_empty());
    }

    #[test]
    fn empty_groups_are_hidden() {
        let defs = card_defs();
        let visible = visible_cards("vnc", &defs);
        let groups: Vec<bool> = (0..5)
            .map(|g| group_has_match(g, &defs, &visible))
            .collect();
        assert_eq!(groups, [false, true, false, false, false]);
        let none = visible_cards("zzz", &defs);
        assert!((0..5).all(|g| !group_has_match(g, &defs, &none)));
    }

    #[test]
    fn proxmox_card_stays_and_opens_the_folder_page() {
        let defs = card_defs();
        let proxmox: Vec<_> = defs.iter().filter(|d| d.is_proxmox).collect();
        assert_eq!(proxmox.len(), 1);
        assert_eq!(proxmox[0].label, "Proxmox VE");
    }

    #[test]
    fn cloud_cards_are_found_by_provider_names() {
        for query in ["aws", "ssm", "amazon"] {
            assert_eq!(shown(query), ["AWS SSM"], "{query}");
        }
        for query in ["gcp", "google", "iap"] {
            assert_eq!(shown(query), ["Google Cloud IAP"], "{query}");
        }
        for query in ["azure", "bastion", "AAD"] {
            assert_eq!(shown(query), ["Azure"], "{query}");
        }
        assert_eq!(shown("tailscale"), ["Zero Trust"]);
        assert_eq!(shown("zero trust"), ["Zero Trust"]);
    }

    #[test]
    fn provider_cards_open_the_zero_trust_form_on_their_provider() {
        let provider = |label: &str| {
            let defs = card_defs();
            let card = defs.iter().find(|d| d.label == label).unwrap();
            (card.protocol, card.zt_provider, card.is_custom_command)
        };
        let zt = ProtocolType::ZeroTrust;
        assert_eq!(
            provider("AWS SSM"),
            (zt, Some(ZeroTrustProvider::AwsSsm), false)
        );
        assert_eq!(
            provider("Google Cloud IAP"),
            (zt, Some(ZeroTrustProvider::GcpIap), false)
        );
        assert_eq!(
            provider("Azure"),
            (zt, Some(ZeroTrustProvider::AzureBastion), false)
        );
        // The generic card must not repeat a provider that has its own card.
        assert_eq!(
            provider("Zero Trust"),
            (zt, Some(ZeroTrustProvider::CloudflareAccess), false)
        );
        // Custom Command opens the form in its own mode, with no provider.
        assert_eq!(provider("Custom Command"), (zt, None, true));
        let named = card_defs()
            .iter()
            .filter(|d| d.zt_provider.is_some())
            .count();
        assert_eq!(named, 4);
    }

    #[test]
    fn brand_icons_exist_in_the_bundled_sets() {
        let own = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/icons/symbolic");
        let mut brands = 0;
        for d in card_defs() {
            if let Some(name) = d
                .icon
                .strip_prefix("fa-brands-")
                .and_then(|n| n.strip_suffix("-symbolic"))
            {
                brands += 1;
                assert!(
                    crate::fontawesome::icons()
                        .iter()
                        .any(|i| i.style == "brands" && i.name == name),
                    "{} is not bundled",
                    d.icon
                );
            } else if d.icon.starts_with("rustconn-") {
                assert!(own.join(format!("{}.svg", d.icon)).is_file(), "{}", d.icon);
            }
        }
        // AWS, Google, Azure (Microsoft) and Kubernetes.
        assert_eq!(brands, 4);
    }

    #[test]
    fn every_card_has_a_generic_fallback_icon() {
        for d in card_defs() {
            assert!(d.fallback.ends_with("-symbolic"), "{}", d.label);
            assert!(!d.icon.is_empty(), "{}", d.label);
        }
    }
}
