//! Build script for RustConn GUI crate.
//!
//! Compiles `.po` translation files into `.mo` files so that
//! `cargo run` picks up translations without a manual install step.
//! The compiled locale tree is placed under `OUT_DIR/locale/`.
//!
//! Also compiles the bundled Font Awesome icons into a GResource
//! (`OUT_DIR/fontawesome.gresource`), which the binary embeds.

use std::path::Path;
use std::process::Command;

#[expect(
    clippy::print_stderr,
    reason = "a build script reports through stdout and stderr; the locale count is read with cargo -vv"
)]
fn main() {
    let out_dir = std::env::var("OUT_DIR").expect("OUT_DIR must be set by Cargo");
    compile_fontawesome(Path::new(&out_dir));
    let locale_out = Path::new(&out_dir).join("locale");
    let po_dir = Path::new("../po");

    // Re-run if any .po file changes
    println!("cargo:rerun-if-changed=../po");

    // Check if msgfmt is available
    let has_msgfmt = Command::new("msgfmt").arg("--version").output().is_ok();
    if !has_msgfmt {
        println!(
            "cargo:warning=msgfmt not found — translations will not be compiled. \
             Install gettext: sudo apt install gettext"
        );
        // Still export an empty locale dir so env!() doesn't fail
        println!("cargo:rustc-env=RUSTCONN_LOCALE_DIR=");
        return;
    }

    let mut count = 0u32;
    if let Ok(entries) = std::fs::read_dir(po_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("po") {
                continue;
            }
            let lang = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or_default();
            if lang.is_empty() {
                continue;
            }

            let dest = locale_out.join(lang).join("LC_MESSAGES");
            std::fs::create_dir_all(&dest).ok();

            let mo_path = dest.join("rustconn.mo");
            let status = Command::new("msgfmt")
                .arg("-o")
                .arg(&mo_path)
                .arg(&path)
                .status();

            match status {
                Ok(s) if s.success() => count += 1,
                Ok(s) => {
                    println!(
                        "cargo:warning=msgfmt failed for {lang}.po (exit {})",
                        s.code().unwrap_or(-1)
                    );
                }
                Err(e) => {
                    println!("cargo:warning=msgfmt error for {lang}.po: {e}");
                }
            }
        }
    }

    // Informational only — not a warning. Use DEP_* or just skip.
    // cargo:warning= would show as a build warning, which is misleading.
    if count > 0 {
        eprintln!("  Compiled {count} locale(s) into {}", locale_out.display());
    }

    // Export the locale path so i18n.rs can find it at runtime
    println!(
        "cargo:rustc-env=RUSTCONN_LOCALE_DIR={}",
        locale_out.display()
    );
}

/// Where the Font Awesome icons sit in the resource, under the icon theme's
/// layout (`scalable/actions/`); the app adds this path to the icon theme.
/// Keep in step with `rustconn/src/fontawesome.rs`.
const FONTAWESOME_PREFIX: &str = "/io/github/totoshko88/RustConn/fontawesome";

/// Compiles `assets/fontawesome/<style>/<name>.svg` into one GResource, each
/// icon as `scalable/actions/fa-<style>-<name>-symbolic.svg`, and exports its
/// path as `RUSTCONN_FONTAWESOME_GRESOURCE`. RustConn's own symbolic icons,
/// `assets/icons/symbolic/<name>-symbolic.svg`, go in the same resource as
/// `scalable/actions/<name>-symbolic.svg`.
///
/// Without `glib-compile-resources` (it ships with GLib's development files,
/// which building GTK needs anyway) the file is left empty: the app then
/// starts without the Font Awesome icons rather than failing to build.
#[expect(
    clippy::print_stderr,
    reason = "a build script reports through stdout and stderr"
)]
fn compile_fontawesome(out_dir: &Path) {
    let source = Path::new("assets/fontawesome");
    let own_icons = Path::new("assets/icons/symbolic");
    let target = out_dir.join("fontawesome.gresource");
    println!("cargo:rerun-if-changed=assets/fontawesome");
    println!("cargo:rerun-if-changed=assets/icons/symbolic");
    println!("cargo:rerun-if-env-changed=RUSTCONN_REQUIRE_FONTAWESOME");
    println!(
        "cargo:rustc-env=RUSTCONN_FONTAWESOME_GRESOURCE={}",
        target.display()
    );

    let mut files = Vec::new();
    // Only the brands set ships (logos of systems, clouds and vendors); the
    // theme's own icons cover what solid and regular would add.
    for style in ["brands"] {
        let Ok(entries) = std::fs::read_dir(source.join(style)) else {
            continue;
        };
        let mut names: Vec<String> = entries
            .flatten()
            .filter_map(|entry| entry.file_name().into_string().ok())
            .filter_map(|file| file.strip_suffix(".svg").map(str::to_owned))
            .collect();
        names.sort();
        for name in names {
            files.push(format!(
                "    <file alias=\"scalable/actions/fa-{style}-{name}-symbolic.svg\" \
                 compressed=\"true\">{style}/{name}.svg</file>"
            ));
        }
    }
    if let Ok(entries) = std::fs::read_dir(own_icons) {
        let mut names: Vec<String> = entries
            .flatten()
            .filter_map(|entry| entry.file_name().into_string().ok())
            .filter(|file| file.ends_with("-symbolic.svg"))
            .collect();
        names.sort();
        for name in names {
            files.push(format!(
                "    <file alias=\"scalable/actions/{name}\" compressed=\"true\">{name}</file>"
            ));
        }
    }
    let xml = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<gresources>\n  \
         <gresource prefix=\"{FONTAWESOME_PREFIX}\">\n{}\n  </gresource>\n</gresources>\n",
        files.join("\n")
    );
    let xml_path = out_dir.join("fontawesome.gresource.xml");
    std::fs::write(&xml_path, xml).expect("write fontawesome.gresource.xml");

    let built = !files.is_empty()
        && Command::new("glib-compile-resources")
            .arg(format!("--sourcedir={}", source.display()))
            .arg(format!("--sourcedir={}", own_icons.display()))
            .arg(format!("--target={}", target.display()))
            .arg(&xml_path)
            .status()
            .is_ok_and(|status| status.success());
    if built {
        eprintln!("  Compiled {} Font Awesome icons", files.len());
    } else {
        // A release build must not ship without the icons: the CI and release
        // workflows and the packaging recipes set this, a developer's build does not.
        assert!(
            std::env::var_os("RUSTCONN_REQUIRE_FONTAWESOME")
                .is_none_or(|v| v.is_empty() || v == "0"),
            "RUSTCONN_REQUIRE_FONTAWESOME is set but glib-compile-resources failed or is missing \
             (Debian: libglib2.0-dev-bin, Fedora/openSUSE: glib2-devel)"
        );
        println!(
            "cargo:warning=glib-compile-resources failed or is missing — \
             the Font Awesome icons are left out of this build"
        );
        std::fs::write(&target, []).expect("write empty fontawesome.gresource");
    }
}
