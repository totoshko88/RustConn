//! A picker for the **Icon** fields of connections, groups, templates and
//! Smart Folders.
//!
//! Those fields take one string that is either an emoji or a GTK icon name
//! (see [`crate::icon_render`]). Typing either from memory is hard, so
//! [`button`] returns a menu button to put beside the field: it previews the
//! current value and opens a popover with a searchable grid of icon names the
//! active theme carries and a grid of emoji suited to labelling machines and
//! groups, plus GTK's full emoji chooser for anything else. A third page lists
//! the Font Awesome Free icons the binary bundles ([`crate::fontawesome`]).
//! Picking an entry writes it into the field, which stays editable as before.

use gtk4::prelude::*;
use gtk4::{
    Align, Box as GtkBox, Button, CustomFilter, EmojiChooser, FilterListModel, FlowBox, Image,
    Label, MenuButton, Orientation, Popover, ScrolledWindow, SearchEntry, Stack, StackSwitcher,
    StringList, StringObject, glib,
};

use crate::i18n::i18n;

/// Icon names offered on the **Icons** page, each with words to search by.
///
/// Every name is checked against the active theme when the picker opens, so a
/// name a theme lacks (a Flatpak runtime ships only Adwaita) is not shown.
const ICONS: &[(&str, &str)] = &[
    ("network-server-symbolic", "server host rack"),
    ("computer-symbolic", "computer desktop pc workstation"),
    ("video-display-symbolic", "display monitor screen"),
    ("computer-apple-ipad-symbolic", "tablet ipad apple"),
    ("phone-symbolic", "phone mobile"),
    ("tv-symbolic", "tv television media"),
    ("display-projector-symbolic", "projector"),
    ("printer-symbolic", "printer"),
    ("printer-network-symbolic", "printer network"),
    ("scanner-symbolic", "scanner"),
    ("modem-symbolic", "modem router"),
    ("network-wired-symbolic", "network wired ethernet lan cable"),
    ("network-wireless-symbolic", "network wireless wifi wlan"),
    (
        "network-cellular-symbolic",
        "network cellular mobile lte 5g",
    ),
    ("network-workgroup-symbolic", "network workgroup share smb"),
    ("network-vpn-symbolic", "vpn tunnel"),
    ("bluetooth-symbolic", "bluetooth"),
    ("drive-harddisk-symbolic", "disk drive storage hdd"),
    ("drive-harddisk-solidstate-symbolic", "ssd disk storage"),
    ("drive-multidisk-symbolic", "raid nas storage array"),
    ("drive-removable-media-symbolic", "usb removable media"),
    ("media-tape-symbolic", "tape backup archive"),
    ("uninterruptible-power-supply-symbolic", "ups power battery"),
    ("input-keyboard-symbolic", "keyboard kvm console"),
    ("input-gaming-symbolic", "game gaming console"),
    ("utilities-terminal-symbolic", "terminal shell console ssh"),
    ("system-run-symbolic", "run execute script"),
    (
        "applications-engineering-symbolic",
        "engineering build tools",
    ),
    ("applications-science-symbolic", "science lab test"),
    ("applications-system-symbolic", "system admin"),
    (
        "preferences-system-symbolic",
        "settings preferences configuration",
    ),
    ("emblem-system-symbolic", "gear cog system"),
    ("folder-symbolic", "folder directory"),
    ("folder-remote-symbolic", "folder remote network share"),
    ("folder-documents-symbolic", "folder documents"),
    ("user-home-symbolic", "home house"),
    ("user-desktop-symbolic", "desktop"),
    ("start-here-symbolic", "start os logo"),
    ("web-browser-symbolic", "web browser globe internet http"),
    ("channel-secure-symbolic", "lock secure padlock"),
    ("dialog-password-symbolic", "password key credential"),
    ("security-high-symbolic", "security shield firewall"),
    ("auth-smartcard-symbolic", "smartcard card token"),
    ("auth-fingerprint-symbolic", "fingerprint biometric"),
    ("application-certificate-symbolic", "certificate tls ssl"),
    ("package-x-generic-symbolic", "package box container"),
    ("application-x-addon-symbolic", "addon plugin puzzle"),
    ("application-x-firmware-symbolic", "firmware chip embedded"),
    (
        "x-office-spreadsheet-symbolic",
        "spreadsheet table database",
    ),
    ("text-x-generic-symbolic", "text document file"),
    ("mail-unread-symbolic", "mail email smtp"),
    ("x-office-calendar-symbolic", "calendar schedule"),
    ("starred-symbolic", "star favorite"),
    ("emblem-important-symbolic", "important warning alert"),
    ("dialog-information-symbolic", "information info"),
    ("weather-clear-symbolic", "sun weather clear"),
    ("weather-overcast-symbolic", "cloud weather"),
    ("alarm-symbolic", "alarm clock"),
    ("avatar-default-symbolic", "user person account"),
    ("system-users-symbolic", "users people team"),
    ("emote-love-symbolic", "heart love"),
    ("face-smile-symbolic", "smile face happy"),
    ("airplane-mode-symbolic", "airplane plane travel"),
    ("camera-web-symbolic", "camera webcam"),
    ("audio-speakers-symbolic", "speakers audio sound"),
];

/// Emoji offered on the **Emoji** page, each with words to search by.
const EMOJI: &[(&str, &str)] = &[
    ("🖥️", "desktop computer monitor pc"),
    ("💻", "laptop notebook computer"),
    ("🖨️", "printer"),
    ("⌨️", "keyboard"),
    ("🖱️", "mouse"),
    ("📱", "phone mobile"),
    ("📡", "antenna satellite dish"),
    ("🛰️", "satellite"),
    ("📶", "signal wifi network"),
    ("🌐", "globe web internet network"),
    ("☁️", "cloud"),
    ("🗄️", "cabinet server storage"),
    ("💾", "floppy save disk"),
    ("💿", "disc cd optical"),
    ("📦", "package box container"),
    ("🐳", "whale docker container"),
    ("🐧", "penguin linux"),
    ("🍎", "apple mac macos"),
    ("🪟", "window windows"),
    ("😈", "devil bsd"),
    ("🦀", "crab rust"),
    ("🐍", "snake python"),
    ("☕", "coffee java"),
    ("🐘", "elephant postgres database"),
    ("🐬", "dolphin mysql database"),
    ("🍃", "leaf mongo database"),
    ("🏠", "home house"),
    ("🏢", "office building company"),
    ("🏭", "factory industry"),
    ("🏫", "school"),
    ("🏥", "hospital"),
    ("🏦", "bank"),
    ("🧪", "test lab staging"),
    ("🚀", "rocket production deploy"),
    ("🔥", "fire hot production"),
    ("⚡", "lightning fast power"),
    ("🔒", "lock secure"),
    ("🔓", "unlock open"),
    ("🔑", "key password"),
    ("🗝️", "old key"),
    ("🛡️", "shield security firewall"),
    ("🧱", "brick wall firewall"),
    ("🔧", "wrench tool maintenance"),
    ("🛠️", "tools build"),
    ("⚙️", "gear settings"),
    ("🔌", "plug power"),
    ("🔋", "battery ups"),
    ("💡", "bulb idea iot"),
    ("🌡️", "thermometer sensor"),
    ("📷", "camera"),
    ("📺", "tv television"),
    ("🎮", "game controller gaming"),
    ("🎵", "music audio"),
    ("🧠", "brain ai"),
    ("🤖", "robot bot automation"),
    ("👾", "alien game"),
    ("⭐", "star favorite"),
    ("❤️", "heart love"),
    ("✅", "check ok done"),
    ("⚠️", "warning caution"),
    ("❌", "cross error"),
    ("🔴", "red circle"),
    ("🟠", "orange circle"),
    ("🟡", "yellow circle"),
    ("🟢", "green circle"),
    ("🔵", "blue circle"),
    ("🟣", "purple circle"),
    ("⚫", "black circle"),
    ("⚪", "white circle"),
    ("🟥", "red square"),
    ("🟧", "orange square"),
    ("🟨", "yellow square"),
    ("🟩", "green square"),
    ("🟦", "blue square"),
    ("🟪", "purple square"),
];

/// The icon the button shows while the field is empty, unless the caller picks
/// one with [`button_with_placeholder`]. It is drawn muted, so an empty field
/// reads as "no icon chosen" and not as a second menu button.
const PLACEHOLDER: &str = "image-x-generic-symbolic";

/// Changes the muted icon a [`button_with_placeholder`] button shows while its
/// field is empty.
pub type SetPlaceholder = std::rc::Rc<dyn Fn(&str)>;

/// A menu button that edits `field` through the icon picker.
///
/// Put it in the field's row as a suffix. It previews the field's current
/// value and follows it as the user types.
#[must_use]
pub fn button(field: &impl IsA<gtk4::Editable>) -> MenuButton {
    button_with_placeholder(field, PLACEHOLDER).0
}

/// Like [`button`], with a chosen placeholder icon.
///
/// `placeholder` (a theme icon name, for example the icon of the connection
/// type) is shown muted while the field is empty. The returned setter changes
/// it later; a name the theme lacks falls back to the generic placeholder.
#[must_use]
pub fn button_with_placeholder(
    field: &impl IsA<gtk4::Editable>,
    placeholder: &str,
) -> (MenuButton, SetPlaceholder) {
    let placeholder = std::rc::Rc::new(std::cell::RefCell::new(placeholder.to_string()));
    let field: gtk4::Editable = field.clone().upcast();
    let menu_button = MenuButton::builder()
        .valign(Align::Center)
        .tooltip_text(i18n("Choose Icon"))
        .build();
    menu_button.add_css_class("flat");
    menu_button.update_property(&[gtk4::accessible::Property::Label(&i18n("Choose Icon"))]);

    show_preview(&menu_button, &field.text(), &placeholder.borrow());
    {
        let menu_button = menu_button.downgrade();
        let placeholder = placeholder.clone();
        field.connect_changed(move |field| {
            if let Some(menu_button) = menu_button.upgrade() {
                show_preview(&menu_button, &field.text(), &placeholder.borrow());
            }
        });
    }
    let set_placeholder: SetPlaceholder = {
        let menu_button = menu_button.downgrade();
        let field = field.downgrade();
        std::rc::Rc::new(move |icon: &str| {
            *placeholder.borrow_mut() = icon.to_string();
            if let (Some(menu_button), Some(field)) = (menu_button.upgrade(), field.upgrade()) {
                show_preview(&menu_button, &field.text(), icon);
            }
        })
    };

    // The popover is built on first open: most dialogs are closed again
    // without anyone touching the icon.
    {
        let field = field.downgrade();
        menu_button.set_create_popup_func(move |menu_button| {
            if menu_button.popover().is_some() {
                return;
            }
            if let Some(field) = field.upgrade() {
                menu_button.set_popover(Some(&build_popover(menu_button, &field)));
            }
        });
    }
    (menu_button, set_placeholder)
}

/// Shows `value` on the button: the emoji, the named icon, or the muted
/// placeholder.
fn show_preview(menu_button: &MenuButton, value: &str, placeholder: &str) {
    let value = value.trim();
    if value.is_empty() {
        let image =
            Image::from_icon_name(crate::icon_render::theme_icon_or(placeholder, PLACEHOLDER));
        image.add_css_class("dim-label");
        menu_button.set_child(Some(&image));
    } else if rustconn_core::dialog_utils::is_glyph_icon(value) {
        menu_button.set_child(Some(&Label::new(Some(value))));
    } else {
        menu_button.set_child(Some(&Image::from_icon_name(
            crate::icon_render::theme_icon_or(value, PLACEHOLDER),
        )));
    }
}

fn build_popover(menu_button: &MenuButton, field: &gtk4::Editable) -> Popover {
    let popover = Popover::new();
    let content = GtkBox::new(Orientation::Vertical, 6);
    content.set_margin_top(6);
    content.set_margin_bottom(6);
    content.set_margin_start(6);
    content.set_margin_end(6);

    let stack = Stack::new();
    stack.set_hhomogeneous(true);
    stack.set_vhomogeneous(true);
    let switcher = StackSwitcher::builder()
        .stack(&stack)
        .halign(Align::Center)
        .build();
    let search = SearchEntry::builder()
        .placeholder_text(i18n("Search"))
        .build();
    // The entry consumes Escape, so the popover would stay open.
    {
        let popover = popover.downgrade();
        search.connect_stop_search(move |_| {
            if let Some(popover) = popover.upgrade() {
                popover.popdown();
            }
        });
    }

    let pick: std::rc::Rc<dyn Fn(&str)> = {
        let field = field.downgrade();
        let popover = popover.downgrade();
        std::rc::Rc::new(move |value: &str| {
            if let Some(field) = field.upgrade() {
                field.set_text(value);
            }
            if let Some(popover) = popover.upgrade() {
                popover.popdown();
            }
        })
    };

    let themed: Vec<(&str, &str)> = ICONS
        .iter()
        .copied()
        .filter(|(name, _)| crate::icon_render::theme_has_icon(name))
        .collect();
    let (icons_page, icons_model) = grid(&themed, &search, &pick, |name| {
        let image = Image::from_icon_name(name);
        image.set_pixel_size(24);
        image.upcast()
    });
    let (emoji_page, emoji_model) = grid(EMOJI, &search, &pick, |emoji| {
        let label = Label::new(Some(emoji));
        label.add_css_class("title-2");
        label.upcast()
    });
    stack.add_titled(&icons_page, Some("icons"), &i18n("Icons"));
    stack.add_titled(&emoji_page, Some("emoji"), &i18n("Emoji"));
    let fontawesome_model = crate::fontawesome::available().then(|| {
        let (page, model) = fontawesome_grid(&search, &pick);
        // A product name: not translated.
        stack.add_titled(&page, Some("fontawesome"), "Font Awesome");
        model
    });
    // The page the field's value comes from opens first.
    let current = field.text();
    if rustconn_core::dialog_utils::is_glyph_icon(&current) {
        stack.set_visible_child_name("emoji");
    } else if current.starts_with("fa-") && fontawesome_model.is_some() {
        stack.set_visible_child_name("fontawesome");
    }

    // Enter picks the first match on the visible page.
    {
        let stack = stack.clone();
        let pick = pick.clone();
        search.connect_activate(move |_| {
            let model = match stack.visible_child_name().as_deref() {
                Some("emoji") => &emoji_model,
                Some("fontawesome") => fontawesome_model.as_ref().unwrap_or(&icons_model),
                _ => &icons_model,
            };
            if let Some(value) = model
                .item(0)
                .and_downcast::<StringObject>()
                .map(|item| value_of(&item.string()).to_string())
            {
                pick(&value);
            }
        });
    }

    let more = Button::with_label(&i18n("More…"));
    {
        let menu_button = menu_button.downgrade();
        let field = field.downgrade();
        let popover = popover.downgrade();
        more.connect_clicked(move |_| {
            let (Some(menu_button), Some(field)) = (menu_button.upgrade(), field.upgrade()) else {
                return;
            };
            if let Some(popover) = popover.upgrade() {
                popover.popdown();
            }
            open_emoji_chooser(&menu_button, &field);
        });
    }
    let clear = Button::with_label(&i18n("Clear"));
    {
        let pick = pick.clone();
        clear.connect_clicked(move |_| pick(""));
    }
    let actions = GtkBox::new(Orientation::Horizontal, 6);
    more.set_hexpand(true);
    more.set_halign(Align::Start);
    actions.append(&more);
    actions.append(&clear);

    content.append(&switcher);
    content.append(&search);
    content.append(&stack);
    content.append(&actions);
    popover.set_child(Some(&content));
    {
        let search = search.clone();
        popover.connect_show(move |_| {
            search.set_text("");
            search.grab_focus();
        });
    }
    popover
}

/// A scrollable grid of `entries`, filtered by `search`, and its filtered model.
///
/// Each model item holds `value\tkeywords`, so one string carries both what is
/// written into the field and what the search matches.
fn grid(
    entries: &[(&str, &str)],
    search: &SearchEntry,
    pick: &std::rc::Rc<dyn Fn(&str)>,
    render: fn(&str) -> gtk4::Widget,
) -> (ScrolledWindow, FilterListModel) {
    let items: Vec<String> = entries
        .iter()
        .map(|(value, keywords)| format!("{value}\t{keywords}"))
        .collect();
    let model = filtered(&items, search);

    let flow = FlowBox::builder()
        .selection_mode(gtk4::SelectionMode::None)
        .homogeneous(true)
        .min_children_per_line(8)
        .max_children_per_line(8)
        .row_spacing(2)
        .column_spacing(2)
        .valign(Align::Start)
        .build();
    let pick = pick.clone();
    flow.bind_model(Some(&model), move |item| {
        let entry = item
            .downcast_ref::<StringObject>()
            .map(|item| item.string().to_string())
            .unwrap_or_default();
        let value = value_of(&entry).to_string();
        let button = Button::builder().child(&render(&value)).build();
        button.add_css_class("flat");
        button.set_tooltip_text(Some(&value));
        button.update_property(&[gtk4::accessible::Property::Label(&value)]);
        let pick = pick.clone();
        button.connect_clicked(move |_| pick(&value));
        button.upcast()
    });

    let scrolled = ScrolledWindow::builder()
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .min_content_height(240)
        .max_content_height(240)
        .min_content_width(300)
        .child(&flow)
        .build();
    (scrolled, model)
}

/// `items` (`value\tkeywords` strings) as a model that `search` filters.
fn filtered(items: &[String], search: &SearchEntry) -> FilterListModel {
    let strings = StringList::new(&items.iter().map(String::as_str).collect::<Vec<_>>());

    let query = std::rc::Rc::new(std::cell::RefCell::new(String::new()));
    let filter = {
        let query = query.clone();
        CustomFilter::new(move |item| {
            let query = query.borrow();
            query.is_empty()
                || item
                    .downcast_ref::<StringObject>()
                    .is_some_and(|item| matches(&item.string(), &query))
        })
    };
    let model = FilterListModel::new(Some(strings), Some(filter.clone()));
    search.connect_search_changed(move |search| {
        *query.borrow_mut() = search.text().trim().to_lowercase();
        filter.changed(gtk4::FilterChange::Different);
    });
    model
}

/// The Font Awesome page: every bundled icon in a grid that builds widgets for
/// the visible rows only, filtered by `search`, and its filtered model.
///
/// Each model item holds `icon-name\tLabel (style)\tsearch words`.
fn fontawesome_grid(
    search: &SearchEntry,
    pick: &std::rc::Rc<dyn Fn(&str)>,
) -> (ScrolledWindow, FilterListModel) {
    let items: Vec<String> = crate::fontawesome::icons()
        .iter()
        .map(|icon| {
            format!(
                "{}\t{} ({})\t{} {}",
                icon.icon_name(),
                icon.label,
                icon.style,
                icon.name.replace('-', " "),
                icon.terms
            )
        })
        .collect();
    let model = filtered(&items, search);

    let factory = gtk4::SignalListItemFactory::new();
    factory.connect_setup(|_, item| {
        let Some(item) = item.downcast_ref::<gtk4::ListItem>() else {
            return;
        };
        let image = Image::new();
        image.set_pixel_size(24);
        image.set_margin_top(8);
        image.set_margin_bottom(8);
        item.set_child(Some(&image));
    });
    factory.connect_bind(|_, item| {
        let Some(item) = item.downcast_ref::<gtk4::ListItem>() else {
            return;
        };
        let (Some(image), Some(entry)) = (
            item.child().and_downcast::<Image>(),
            item.item().and_downcast::<StringObject>(),
        ) else {
            return;
        };
        let entry = entry.string();
        let mut fields = entry.split('\t');
        let name = fields.next().unwrap_or_default();
        let label = fields.next().unwrap_or(name);
        image.set_icon_name(Some(name));
        image.set_tooltip_text(Some(label));
        image.update_property(&[gtk4::accessible::Property::Label(label)]);
    });

    let view = gtk4::GridView::builder()
        .model(&gtk4::NoSelection::new(Some(model.clone())))
        .factory(&factory)
        .min_columns(8)
        .max_columns(8)
        .single_click_activate(true)
        .build();
    {
        let model = model.clone();
        let pick = pick.clone();
        view.connect_activate(move |_, position| {
            if let Some(entry) = model.item(position).and_downcast::<StringObject>() {
                pick(value_of(&entry.string()));
            }
        });
    }

    let scrolled = ScrolledWindow::builder()
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .min_content_height(240)
        .max_content_height(240)
        .min_content_width(300)
        .child(&view)
        .build();
    (scrolled, model)
}

/// Opens GTK's full emoji chooser on the button, writing the pick to `field`.
fn open_emoji_chooser(menu_button: &MenuButton, field: &gtk4::Editable) {
    let chooser = EmojiChooser::new();
    chooser.set_parent(menu_button);
    {
        let field = field.downgrade();
        chooser.connect_emoji_picked(move |_, emoji| {
            if let Some(field) = field.upgrade() {
                field.set_text(emoji);
            }
        });
    }
    // A popover set on a widget by hand has to be unparented by hand; do it
    // after the close has finished, not from inside the signal.
    chooser.connect_closed(|chooser| {
        let chooser = chooser.clone();
        glib::idle_add_local_once(move || {
            if chooser.parent().is_some() {
                chooser.unparent();
            }
        });
    });
    // A dialog destroyed while the chooser is still parented would finalise
    // the button with a child attached.
    {
        let chooser = chooser.downgrade();
        menu_button.connect_destroy(move |_| {
            if let Some(chooser) = chooser.upgrade()
                && chooser.parent().is_some()
            {
                chooser.unparent();
            }
        });
    }
    chooser.popup();
}

/// The part of a model item written into the field.
fn value_of(entry: &str) -> &str {
    entry.split('\t').next().unwrap_or(entry)
}

/// Whether a `value\tkeywords` item matches a lower-case search query: every
/// word of the query has to start a word of the item.
fn matches(entry: &str, query: &str) -> bool {
    let entry = entry.to_lowercase();
    let words: Vec<&str> = entry
        .split(|c: char| c.is_whitespace() || c == '-')
        .filter(|word| !word.is_empty())
        .collect();
    query
        .split_whitespace()
        .all(|term| words.iter().any(|word| word.starts_with(term)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_matches_word_starts_in_names_and_keywords() {
        let server = "network-server-symbolic\tserver host rack";
        assert!(matches(server, "serv"));
        assert!(matches(server, "net"));
        assert!(matches(server, "rack host"));
        assert!(!matches(server, "erver"));
        assert!(!matches(server, "rack disk"));
        assert!(matches("🐧\tpenguin linux", "lin"));
    }

    #[test]
    fn value_is_the_part_before_the_keywords() {
        assert_eq!(value_of("🐧\tpenguin linux"), "🐧");
        assert_eq!(value_of("folder-symbolic"), "folder-symbolic");
    }

    #[test]
    fn every_offered_value_renders_as_what_it_is() {
        for (emoji, _) in EMOJI {
            assert!(
                rustconn_core::dialog_utils::is_glyph_icon(emoji),
                "{emoji} would be taken for an icon name"
            );
        }
        for (name, _) in ICONS {
            assert!(
                !rustconn_core::dialog_utils::is_glyph_icon(name),
                "{name} would be drawn as text"
            );
        }
    }
}
