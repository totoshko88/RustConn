//! Step 1: Protocol selection page
//!
//! Displays protocols in four groups with headers, side by side when there is
//! room and wrapping on narrow windows: Secure Shell | Remote Desktop |
//! Terminal | Other
//! Each button shows icon + label + subtitle for discoverability.
//! Clicking a protocol advances to Step 2.

use std::cell::RefCell;
use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::{Box as GtkBox, Button, Image, Label, Orientation};
use libadwaita as adw;
use rustconn_core::models::ProtocolType;

use crate::i18n::{i18n, i18n_f};

/// Protocol page — Step 1 of the wizard
pub struct ProtocolPage {
    pub page: adw::NavigationPage,
    /// The FlowBox holding the four groups; the wizard's breakpoint folds it
    /// to two groups per line in a narrow dialog.
    pub groups: gtk4::FlowBox,
    on_protocol_selected: Rc<RefCell<Option<Box<dyn Fn(ProtocolType, bool)>>>>,
    on_advanced: Rc<RefCell<Option<Box<dyn Fn()>>>>,
    on_proxmox: Rc<RefCell<Option<Box<dyn Fn()>>>>,
}

/// Protocol button definition
struct ProtocolDef {
    protocol: ProtocolType,
    label: &'static str,
    subtitle: &'static str,
    icon: &'static str,
    /// `true` for the "Custom Command" card, which shares `ProtocolType::ZeroTrust`
    /// with the "Zero Trust" card but opens the wizard in custom-command mode.
    is_custom_command: bool,
    /// `true` for the "Proxmox VE" card, which opens the Proxmox folder page
    /// instead of a connection; its `protocol` is not used.
    is_proxmox: bool,
}

impl ProtocolPage {
    /// Creates the protocol selection page.
    ///
    /// Layout: four groups, each a header label with its protocol buttons
    /// stacked beneath it; up to four groups per line.
    #[must_use]
    pub fn new() -> Self {
        let on_protocol_selected: Rc<RefCell<Option<Box<dyn Fn(ProtocolType, bool)>>>> =
            Rc::new(RefCell::new(None));
        let on_advanced: Rc<RefCell<Option<Box<dyn Fn()>>>> = Rc::new(RefCell::new(None));
        let on_proxmox: Rc<RefCell<Option<Box<dyn Fn()>>>> = Rc::new(RefCell::new(None));

        let content = GtkBox::new(Orientation::Vertical, 12);
        content.set_margin_top(12);
        content.set_margin_bottom(12);
        content.set_margin_start(12);
        content.set_margin_end(12);

        let clamp = adw::Clamp::builder()
            .maximum_size(580)
            // No tightening margin: the four groups need the full width to
            // sit side by side in the normal-sized dialog.
            .tightening_threshold(580)
            .child(&content)
            .build();

        // === Column definitions ===
        // Four groups; Terminal has one card more than the others.
        let col_ssh = (
            "Secure Shell",
            vec![
                ProtocolDef {
                    protocol: ProtocolType::Ssh,
                    label: "SSH",
                    subtitle: "Secure remote shell",
                    icon: "utilities-terminal-symbolic",
                    is_custom_command: false,
                    is_proxmox: false,
                },
                ProtocolDef {
                    protocol: ProtocolType::Sftp,
                    label: "SFTP",
                    subtitle: "File transfer",
                    icon: "folder-remote-symbolic",
                    is_custom_command: false,
                    is_proxmox: false,
                },
                ProtocolDef {
                    protocol: ProtocolType::Mosh,
                    label: "MOSH",
                    subtitle: "Mobile shell",
                    icon: "network-cellular-signal-excellent-symbolic",
                    is_custom_command: false,
                    is_proxmox: false,
                },
            ],
        );

        let col_desktop = (
            "Remote Desktop",
            vec![
                ProtocolDef {
                    protocol: ProtocolType::Rdp,
                    label: "RDP",
                    subtitle: "Windows desktop",
                    icon: "computer-symbolic",
                    is_custom_command: false,
                    is_proxmox: false,
                },
                ProtocolDef {
                    protocol: ProtocolType::Vnc,
                    label: "VNC",
                    subtitle: "Screen sharing",
                    icon: "preferences-desktop-remote-desktop-symbolic",
                    is_custom_command: false,
                    is_proxmox: false,
                },
                ProtocolDef {
                    protocol: ProtocolType::Spice,
                    label: "SPICE",
                    subtitle: "VM display",
                    icon: "video-display-symbolic",
                    is_custom_command: false,
                    is_proxmox: false,
                },
            ],
        );

        let col_terminal = (
            "Terminal",
            vec![
                ProtocolDef {
                    protocol: ProtocolType::Telnet,
                    label: "Telnet",
                    subtitle: "Unencrypted",
                    icon: "network-wired-symbolic",
                    is_custom_command: false,
                    is_proxmox: false,
                },
                ProtocolDef {
                    protocol: ProtocolType::WinRm,
                    label: "WinRM",
                    subtitle: "Windows PowerShell",
                    icon: "utilities-terminal-symbolic",
                    is_custom_command: false,
                    is_proxmox: false,
                },
                ProtocolDef {
                    protocol: ProtocolType::Serial,
                    label: "Serial",
                    subtitle: "Console port",
                    icon: "media-removable-symbolic",
                    is_custom_command: false,
                    is_proxmox: false,
                },
                ProtocolDef {
                    protocol: ProtocolType::ZeroTrust,
                    label: "Custom Command",
                    subtitle: "Run any CLI tool",
                    icon: "system-run-symbolic",
                    is_custom_command: true,
                    is_proxmox: false,
                },
            ],
        );

        let col_other = (
            "Other",
            vec![
                ProtocolDef {
                    protocol: ProtocolType::Kubernetes,
                    label: "Kubernetes",
                    subtitle: "Pod shell",
                    icon: "application-x-executable-symbolic",
                    is_custom_command: false,
                    is_proxmox: false,
                },
                ProtocolDef {
                    protocol: ProtocolType::ZeroTrust,
                    label: "Zero Trust",
                    subtitle: "Cloud access",
                    icon: "channel-secure-symbolic",
                    is_custom_command: false,
                    is_proxmox: false,
                },
                ProtocolDef {
                    protocol: ProtocolType::Web,
                    label: "Web",
                    subtitle: "Browser URL",
                    icon: "web-browser-symbolic",
                    is_custom_command: false,
                    is_proxmox: false,
                },
                ProtocolDef {
                    protocol: ProtocolType::Ssh,
                    label: "Proxmox VE",
                    subtitle: "VMs and containers",
                    icon: "rustconn-proxmox-symbolic",
                    is_custom_command: false,
                    is_proxmox: true,
                },
            ],
        );

        // The four groups go in a FlowBox: always four side by side in the
        // normal dialog, two per line below the wizard's 520sp breakpoint (the
        // adaptive minimum is 360 px wide). Each group starts at the top and its
        // buttons keep their own height, so the cards line up in rows across the
        // groups even though Terminal has one card more than the others; they
        // used to stretch to fill the column, which put every column's cards at
        // different heights. Homogeneous children: GTK 4.14 mis-measures a
        // non-homogeneous FlowBox.
        let columns_box = gtk4::FlowBox::builder()
            .homogeneous(true)
            .min_children_per_line(4)
            .max_children_per_line(4)
            .selection_mode(gtk4::SelectionMode::None)
            .column_spacing(6)
            .row_spacing(18)
            .valign(gtk4::Align::Start)
            .build();

        let columns = [&col_ssh, &col_desktop, &col_terminal, &col_other];
        for (title, protocols) in columns {
            let column = GtkBox::new(Orientation::Vertical, 12);
            column.set_valign(gtk4::Align::Start);
            // The groups share the line's width; at their natural width they
            // sat in the middle with "Remote Desktop" wrapped to two lines.
            column.set_hexpand(true);

            // Column header (centered)
            let header = Label::new(Some(&i18n(title)));
            header.add_css_class("heading");
            // Capped (a little wider than the cards: "Remote Desktop" fits on
            // one line) so a long translation does not widen the
            // group, and filling the group's width (centred text) so it wraps
            // only when the group is really that narrow: centred, a label only
            // gets its capped natural width and "Remote Desktop" always wrapped.
            header.set_halign(gtk4::Align::Fill);
            header.set_wrap(true);
            // Word wrapping alone keeps the longest word whole, and a long one
            // ("Fjernskrivebord" at 1.5x text) made the groups wider than the
            // dialog, which then clipped the right one. WordChar breaks inside
            // a word only where it would not fit otherwise.
            header.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
            header.set_justify(gtk4::Justification::Center);
            header.set_max_width_chars(16);
            header.set_margin_bottom(6);
            column.append(&header);

            for proto_def in protocols {
                let btn =
                    Self::create_protocol_button(proto_def, &on_protocol_selected, &on_proxmox);
                column.append(&btn);
            }

            columns_box.insert(&column, -1);
        }
        // The FlowBox only lays the groups out; the cards inside take focus.
        crate::dialogs::widgets::make_flow_box_layout_only(&columns_box);

        content.append(&columns_box);

        // Advanced button (sticky bottom bar)
        let footer = GtkBox::new(Orientation::Horizontal, 0);
        footer.set_margin_top(6);
        footer.set_margin_bottom(6);
        footer.set_margin_start(12);
        footer.set_margin_end(12);
        let advanced_btn = Button::with_label(&i18n("Advanced…"));
        advanced_btn.add_css_class("flat");
        advanced_btn.add_css_class("dim-label");
        advanced_btn.set_tooltip_text(Some(&i18n("Open full connection editor")));
        advanced_btn.update_property(&[gtk4::accessible::Property::Label(&i18n(
            "Open full connection editor",
        ))]);
        footer.append(&advanced_btn);

        let on_advanced_clone = on_advanced.clone();
        advanced_btn.connect_clicked(move |_| {
            if let Some(ref cb) = *on_advanced_clone.borrow() {
                cb();
            }
        });

        let toolbar_view = adw::ToolbarView::new();
        toolbar_view.add_top_bar(&adw::HeaderBar::new());
        // Scrolls when the groups wrap to more lines than the dialog is tall.
        let scrolled = gtk4::ScrolledWindow::builder()
            .hscrollbar_policy(gtk4::PolicyType::Never)
            .vexpand(true)
            .child(&clamp)
            .build();
        toolbar_view.set_content(Some(&scrolled));
        toolbar_view.add_bottom_bar(&footer);

        let page = adw::NavigationPage::builder()
            .title(i18n("New Connection"))
            .child(&toolbar_view)
            .build();

        Self {
            page,
            groups: columns_box,
            on_protocol_selected,
            on_advanced,
            on_proxmox,
        }
    }

    /// Connect callback for protocol selection
    /// The bool parameter indicates "custom command mode" (true for Custom Command shortcut)
    pub fn connect_protocol_selected<F: Fn(ProtocolType, bool) + 'static>(&self, f: F) {
        *self.on_protocol_selected.borrow_mut() = Some(Box::new(f));
    }

    /// Connect callback for the Proxmox VE card
    pub fn connect_proxmox<F: Fn() + 'static>(&self, f: F) {
        *self.on_proxmox.borrow_mut() = Some(Box::new(f));
    }

    /// Connect callback for Advanced button
    pub fn connect_advanced<F: Fn() + 'static>(&self, f: F) {
        *self.on_advanced.borrow_mut() = Some(Box::new(f));
    }

    /// Creates a single protocol button (icon + label + subtitle, vertically stacked)
    fn create_protocol_button(
        proto_def: &ProtocolDef,
        on_selected: &Rc<RefCell<Option<Box<dyn Fn(ProtocolType, bool)>>>>,
        on_proxmox: &Rc<RefCell<Option<Box<dyn Fn()>>>>,
    ) -> Button {
        let btn = Button::builder()
            .css_classes(["flat", "protocol-button"])
            .height_request(88)
            .build();

        let btn_content = GtkBox::new(Orientation::Vertical, 2);
        btn_content.set_valign(gtk4::Align::Start);
        btn_content.set_halign(gtk4::Align::Center);

        // RustConn's own icons (the Proxmox mark) come from a compiled
        // resource; a build without it shows the generic computer instead.
        // Not a fallback list: GTK searches every theme for every name before
        // the app's resource, so the theme's computer icon would always win.
        let has_icon = gtk4::gdk::Display::default()
            .is_some_and(|display| gtk4::IconTheme::for_display(&display).has_icon(proto_def.icon));
        let icon = Image::from_icon_name(if has_icon {
            proto_def.icon
        } else {
            "computer-symbolic"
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

        let subtitle = Label::new(Some(&i18n(proto_def.subtitle)));
        // A long subtitle ("Windows PowerShell", or longer once translated)
        // wraps instead of widening the card: the widest card sets the width
        // of every group, and four groups have to fit side by side.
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
        let tooltip = i18n_f("{} connection", &[proto_def.label]);
        btn.set_tooltip_text(Some(&tooltip));
        btn.update_property(&[gtk4::accessible::Property::Label(&tooltip)]);

        let on_selected_clone = on_selected.clone();
        let on_proxmox_clone = on_proxmox.clone();
        let is_proxmox = proto_def.is_proxmox;
        btn.connect_clicked(move |_| {
            if is_proxmox {
                if let Some(ref cb) = *on_proxmox_clone.borrow() {
                    cb();
                }
            } else if let Some(ref cb) = *on_selected_clone.borrow() {
                cb(protocol, is_custom_cmd);
            }
        });

        btn
    }
}
