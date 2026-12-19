//! The Font Awesome Free icons RustConn bundles: the brands set only, the
//! logos of operating systems, clouds and vendors that no icon theme has.
//!
//! `build.rs` compiles `assets/fontawesome/<style>/<name>.svg` into a GResource
//! that the binary embeds, each icon as `fa-<style>-<name>-symbolic` in the
//! icon theme's layout. [`register`] adds it to the icon theme, so these names
//! work wherever an icon name does (the **Icon** fields, the sidebar, tab
//! marks) and, being symbolic, take the theme's colour. [`icons`] lists them
//! with their search words for the icon picker.
//!
//! Font Awesome Free is by Fonticons, Inc.; its icons are licensed under
//! CC BY 4.0 (`assets/fontawesome/LICENSE.txt`). Refresh them with
//! `scripts/update-fontawesome.py`.

use std::sync::OnceLock;

use gtk4::gio;
use gtk4::glib;

/// Where the icons sit in the resource. Keep in step with `build.rs`.
const PREFIX: &str = "/io/github/totoshko88/RustConn/fontawesome";

/// The compiled resource; empty when the build had no `glib-compile-resources`.
static RESOURCE: &[u8] = include_bytes!(env!("RUSTCONN_FONTAWESOME_GRESOURCE"));

/// Style, name, label and search terms of every icon, tab-separated.
const INDEX: &str = include_str!("../assets/fontawesome/index.tsv");

/// One bundled icon.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Icon {
    /// The Font Awesome style; only `brands` is bundled.
    pub style: &'static str,
    /// Font Awesome's name, such as `server`.
    pub name: &'static str,
    /// Font Awesome's English label, such as `Server`.
    pub label: &'static str,
    /// Words to search by, space-separated.
    pub terms: &'static str,
}

impl Icon {
    /// The icon name to store and draw: `fa-<style>-<name>-symbolic`.
    #[must_use]
    pub fn icon_name(&self) -> String {
        format!("fa-{}-{}-symbolic", self.style, self.name)
    }
}

/// Every bundled icon, in index order (by name).
pub fn icons() -> &'static [Icon] {
    static ICONS: OnceLock<Vec<Icon>> = OnceLock::new();
    ICONS.get_or_init(|| {
        INDEX
            .lines()
            .filter_map(|line| {
                let mut fields = line.split('\t');
                Some(Icon {
                    style: fields.next()?,
                    name: fields.next()?,
                    label: fields.next()?,
                    terms: fields.next().unwrap_or_default(),
                })
            })
            .collect()
    })
}

/// Whether the icons were registered: the build compiled them and [`register`]
/// loaded them.
pub fn available() -> bool {
    REGISTERED.get().copied().unwrap_or(false)
}

static REGISTERED: OnceLock<bool> = OnceLock::new();

/// Registers the icons and adds them to `theme`. Safe to call more than once;
/// the resource is registered once per process.
pub fn register(theme: &gtk4::IconTheme) {
    let loaded = *REGISTERED.get_or_init(|| {
        if RESOURCE.is_empty() {
            tracing::debug!("Font Awesome icons were not compiled into this build");
            return false;
        }
        match gio::Resource::from_data(&glib::Bytes::from_static(RESOURCE)) {
            Ok(resource) => {
                gio::resources_register(&resource);
                true
            }
            Err(e) => {
                tracing::warn!(error = %e, "Font Awesome icons could not be loaded");
                false
            }
        }
    });
    if loaded && !theme.resource_path().iter().any(|path| path == PREFIX) {
        theme.add_resource_path(PREFIX);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_indexed_icon_has_its_svg() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/fontawesome");
        let icons = icons();
        assert!(icons.len() > 500, "{} icons indexed", icons.len());
        assert!(icons.iter().all(|icon| icon.style == "brands"));
        for icon in icons {
            assert!(
                root.join(icon.style)
                    .join(format!("{}.svg", icon.name))
                    .is_file(),
                "{}/{} is indexed but has no SVG",
                icon.style,
                icon.name
            );
        }
        let files = std::fs::read_dir(root.join("brands")).map_or(0, Iterator::count);
        assert_eq!(files, icons.len(), "every SVG is indexed");
        for style in ["solid", "regular"] {
            assert!(!root.join(style).exists(), "{style}/ is not bundled");
        }
    }

    #[test]
    fn icon_names_are_plain_symbolic_names() {
        for icon in icons() {
            let name = icon.icon_name();
            assert!(
                name.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'),
                "{name}"
            );
            assert!(
                !rustconn_core::dialog_utils::is_glyph_icon(&name),
                "{name} would be drawn as text"
            );
        }
        let ubuntu = icons()
            .iter()
            .find(|icon| icon.name == "ubuntu")
            .expect("ubuntu");
        assert_eq!(ubuntu.icon_name(), "fa-brands-ubuntu-symbolic");
        assert!(ubuntu.terms.split(' ').any(|term| term == "linux"));
    }

    #[test]
    fn the_build_compiled_every_icon() {
        if RESOURCE.is_empty() {
            // No glib-compile-resources on this build host: fine for a developer,
            // a failure where the build was told to require the icons.
            assert!(
                std::env::var_os("RUSTCONN_REQUIRE_FONTAWESOME")
                    .is_none_or(|v| v.is_empty() || v == "0"),
                "the Font Awesome resource is empty"
            );
            return;
        }
        let resource = gio::Resource::from_data(&glib::Bytes::from_static(RESOURCE))
            .expect("the resource loads");
        let listed = resource
            .enumerate_children(
                &format!("{PREFIX}/scalable/actions/"),
                gio::ResourceLookupFlags::NONE,
            )
            .expect("the icons are listed");
        // The resource also carries RustConn's own icons (build.rs); only the
        // fa- ones are Font Awesome's.
        let font_awesome = listed.iter().filter(|file| file.starts_with("fa-")).count();
        assert_eq!(font_awesome, icons().len());
        assert!(
            listed
                .iter()
                .any(|file| file == "fa-brands-ubuntu-symbolic.svg")
        );
        assert!(
            listed
                .iter()
                .any(|file| file == "rustconn-proxmox-symbolic.svg")
        );
    }
}
