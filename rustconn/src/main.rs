//! `RustConn` - Modern Connection Manager for Linux
//!
//! A GTK4/libadwaita connection manager supporting SSH, RDP, VNC, SPICE,
//! Telnet, and Zero Trust protocols with embedded Rust implementations.
//! with Wayland-native support and `KeePassXC` integration.
//!
//! # GTK Widget Lifecycle Pattern
//!
//! Throughout this crate, you'll see struct fields marked with `#[allow(dead_code)]`.
//! These are **intentionally kept alive** for GTK widget lifecycle management:
//!
//! - **Signal handlers**: `connect_clicked()`, `connect_changed()`, etc. hold references
//! - **Event controllers**: Motion, key, and scroll controllers need widget references
//! - **Widget tree ownership**: Parent-child relationships require keeping references
//!
//! **⚠️ WARNING**: Removing these "unused" fields will cause **segmentation faults**
//! when GTK signals fire, because the signal handler closures capture these references.
//!
//! ## Example
//!
//! ```ignore
//! pub struct MyDialog {
//!     window: adw::Window,
//!     #[allow(dead_code)] // Kept alive for connect_clicked() handler
//!     save_button: gtk4::Button,
//! }
//! ```
//!
//! The `save_button` field appears unused, but removing it would cause the button's
//! click handler to crash when invoked.

// Global clippy lint configuration for GUI code
// Only truly necessary suppressions are kept globally; others should be applied per-function
#![allow(
    clippy::too_many_lines,
    reason = "GUI setup functions are inherently long"
)]
#![allow(
    clippy::type_complexity,
    reason = "GTK callback types are complex by design"
)]
#![allow(
    clippy::significant_drop_tightening,
    reason = "GTK widget drops are managed by GTK"
)]
#![allow(
    clippy::missing_errors_doc,
    reason = "Internal GUI functions don't need error docs"
)]
#![allow(
    clippy::missing_panics_doc,
    reason = "Internal GUI functions don't need panic docs"
)]
// Binary crate: pub items are internal helpers shared between modules, not a public API.
#![allow(
    unreachable_pub,
    reason = "binary crate — pub is for inter-module visibility only"
)]

pub mod activity_coordinator;
pub mod alert;
mod app;
pub mod async_utils;
#[cfg(feature = "rdp-audio")]
pub mod audio;
pub mod automation;
pub mod cairo_buffer;
pub mod command_macros;
pub mod detached_window;
pub mod dialogs;
pub mod display;
pub mod embedded;
pub mod embedded_rdp;
pub mod embedded_toolbar_overflow;
pub mod embedded_trait;
pub mod embedded_vnc;
pub mod embedded_vnc_types;
#[cfg(feature = "web-embedded")]
pub mod embedded_web;
pub mod external_session;
pub mod i18n;
mod i18n_markers;
pub mod icon_render;
pub mod monitor_mode;
pub mod monitoring;
#[cfg(not(target_os = "macos"))]
mod portal_check;
mod renderer;
pub mod script_runner;
pub mod session;
pub mod session_group_window;
mod shutdown;
mod sidebar;
mod sidebar_types;
mod sidebar_ui;
pub mod smart_folder_ui;
pub mod spinner;
pub mod split_view;
mod startup_config;
mod state;
mod terminal;
pub mod toast;
pub mod tray;
pub mod utils;
pub mod validation;
mod vault_miss_cache;
mod vault_ops;
mod window;

// CLI startup override, set in `main()` and consumed in `build_ui()`.
// Uses `RefCell` because GTK is single-threaded and the value
// is written once before `app.run()` and read once inside `connect_activate`.
std::thread_local! {
    static CLI_STARTUP_OVERRIDE: std::cell::RefCell<Option<rustconn_core::config::StartupAction>> =
        const { std::cell::RefCell::new(None) };
}

/// Stores a CLI-provided startup action for `build_ui` to consume.
pub fn set_cli_startup_override(action: rustconn_core::config::StartupAction) {
    CLI_STARTUP_OVERRIDE.with(|cell| {
        *cell.borrow_mut() = Some(action);
    });
}

/// Takes the CLI startup override (if any), leaving `None` behind.
pub fn take_cli_startup_override() -> Option<rustconn_core::config::StartupAction> {
    CLI_STARTUP_OVERRIDE.with(|cell| cell.borrow_mut().take())
}

/// Returns `true` if a CLI startup override is pending (non-destructive peek).
pub fn has_cli_startup_override() -> bool {
    CLI_STARTUP_OVERRIDE.with(|cell| cell.borrow().is_some())
}

/// Parses CLI arguments for the GUI binary.
///
/// Supported flags:
/// - `--shell` — open a local shell on startup
/// - `--connect <name-or-uuid>` — connect to a saved connection
/// - `--help` / `-h` — print usage and exit
/// - `--version` / `-V` — print version and exit
///
/// The `println!`/`eprintln!` calls here (and in [`print_usage`]) are the
/// intended terminal interface of a CLI invocation: `--version` and `--help`
/// write to stdout, argument errors to stderr, and the process then exits
/// before any window opens. This is the one place the M-LOG-STRUCTURED
/// "use tracing, not println!" rule does not apply — a terminal user expects
/// output on the terminal, not in a tracing sink. The GUI crate's lint table
/// warns on `clippy::print_stdout`/`print_stderr`, so these functions carry an
/// `#[expect]` for them.
#[expect(
    clippy::print_stdout,
    clippy::print_stderr,
    reason = "--version and argument errors are the terminal interface of a CLI invocation, printed before any window opens"
)]
fn parse_cli_args() -> Option<rustconn_core::config::StartupAction> {
    use rustconn_core::config::StartupAction;

    let args: Vec<String> = std::env::args().collect();
    let mut i = 1; // skip binary name
    while i < args.len() {
        match args[i].as_str() {
            "--shell" => return Some(StartupAction::LocalShell),
            "--connect" => {
                i += 1;
                if i >= args.len() {
                    eprintln!("Error: --connect requires a connection name or UUID");
                    std::process::exit(1);
                }
                let value = &args[i];
                // Try UUID first, then search by name
                if let Ok(uuid) = uuid::Uuid::parse_str(value) {
                    return Some(StartupAction::Connection(uuid));
                }
                // Defer name lookup — config isn't loaded yet. Store the name
                // and resolve in build_ui after state is created.
                // We use a special marker: store name in a second thread-local.
                set_cli_connect_name(value.clone());
                return None; // Signal that name resolution is needed
            }
            "--help" | "-h" => {
                print_usage();
                std::process::exit(0);
            }
            "--version" | "-V" => {
                println!("RustConn {}", env!("CARGO_PKG_VERSION"));
                std::process::exit(0);
            }
            _ => {
                // Check if argument is an .rdp file path
                if std::path::Path::new(&args[i])
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("rdp"))
                {
                    let path = std::path::PathBuf::from(&args[i]);
                    if path.exists() {
                        return Some(StartupAction::RdpFile(path));
                    }
                    eprintln!("Error: RDP file not found: {}", args[i]);
                    std::process::exit(1);
                }
                // Check if argument is a .vv file path (virt-viewer)
                if std::path::Path::new(&args[i])
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("vv"))
                {
                    let path = std::path::PathBuf::from(&args[i]);
                    if path.exists() {
                        return Some(StartupAction::VvFile(path));
                    }
                    eprintln!("Error: Virt-viewer file not found: {}", args[i]);
                    std::process::exit(1);
                }
                // Ignore unknown args (GTK may pass its own)
            }
        }
        i += 1;
    }
    None
}

// Thread-local for `--connect <name>` that needs deferred resolution.
std::thread_local! {
    static CLI_CONNECT_NAME: std::cell::RefCell<Option<String>> =
        const { std::cell::RefCell::new(None) };
}

/// Stores a connection name from `--connect` for deferred resolution.
pub fn set_cli_connect_name(name: String) {
    CLI_CONNECT_NAME.with(|cell| {
        *cell.borrow_mut() = Some(name);
    });
}

/// Takes the CLI connect name (if any).
pub fn take_cli_connect_name() -> Option<String> {
    CLI_CONNECT_NAME.with(|cell| cell.borrow_mut().take())
}

#[expect(
    clippy::print_stdout,
    reason = "--help is the terminal interface of a CLI invocation, printed before any window opens"
)]
fn print_usage() {
    println!(
        "Usage: rustconn [OPTIONS] [FILE.rdp|FILE.vv]\n\n\
         Options:\n  \
           --shell              Open a local shell on startup\n  \
           --connect <NAME|UUID> Connect to a saved connection\n  \
           -h, --help           Print this help message\n  \
           -V, --version        Print version\n\n\
         Arguments:\n  \
           FILE.rdp             Open and connect from an .rdp file\n  \
           FILE.vv              Open and connect from a virt-viewer .vv file"
    );
}

/// Detects if running inside a macOS .app bundle and returns the
/// bundle's Resources path for programmatic configuration.
///
/// Unlike the previous `setup_macos_bundle_env()` which used `exec()` to
/// re-launch with environment variables, this approach configures each
/// subsystem programmatically without re-exec. This preserves the macOS
/// LaunchServices "scene" registration which is required for NSStatusItem
/// (tray icon) to display correctly.
///
/// Environment variables that were previously set via re-exec:
/// - `LOCALEDIR` → now detected by `i18n::locale_dir()` via bundle path
/// - `XDG_DATA_DIRS` → icon paths added programmatically in `register_app_icon()`
/// - `GSETTINGS_SCHEMA_DIR` → schemas loaded via `configure_gsettings_schemas()`
/// - `PATH` → `get_extended_path()` already adds Homebrew paths per-spawn
#[cfg(target_os = "macos")]
fn configure_macos_bundle() {
    use std::env;

    // Detect bundle: executable is at .app/Contents/MacOS/rustconn
    let exe_path = match env::current_exe() {
        Ok(p) => p,
        Err(_) => return,
    };

    let macos_dir = exe_path.parent().unwrap_or(&exe_path);
    let contents_dir = macos_dir.parent().unwrap_or(macos_dir);
    let bundle_dir = contents_dir.parent().unwrap_or(contents_dir);

    // Verify this looks like a .app bundle
    let is_bundle = bundle_dir
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("app"));
    if !is_bundle {
        return;
    }

    // Store the bundle Resources path for use by other subsystems.
    // GSettings schemas: loaded later in app.rs via configure_gsettings_schemas().
    // LOCALEDIR: i18n::locale_dir() detects the bundle path automatically.
    // Icon paths: register_app_icon() in window/mod.rs already handles this.
    let resources_dir = contents_dir.join("Resources");
    MACOS_BUNDLE_RESOURCES.with(|cell| {
        *cell.borrow_mut() = Some(resources_dir);
    });

    tracing::debug!(
        bundle = %bundle_dir.display(),
        "Detected macOS .app bundle (no re-exec needed)"
    );
}

// Thread-local storage for the macOS bundle Resources path.
// Set by `configure_macos_bundle()` at startup, consumed by
// `configure_gsettings_schemas()` and other subsystems.
#[cfg(target_os = "macos")]
std::thread_local! {
    static MACOS_BUNDLE_RESOURCES: std::cell::RefCell<Option<std::path::PathBuf>> =
        const { std::cell::RefCell::new(None) };
}

/// Returns the macOS bundle Resources path if running inside a .app bundle.
#[cfg(target_os = "macos")]
pub fn macos_bundle_resources_dir() -> Option<std::path::PathBuf> {
    MACOS_BUNDLE_RESOURCES.with(|cell| cell.borrow().clone())
}

/// The application icon, embedded for the macOS Dock tile.
///
/// 256×256 is the largest raster in the icon tree and matches what the Dock
/// draws at its 128pt maximum on a Retina display, so nothing is upscaled. The
/// scalable SVG next to it would need a rasteriser, and the only one in the
/// dependency graph (`resvg`) arrives with the optional tray features — the Dock
/// icon must not depend on whether a tray was compiled in.
#[cfg(target_os = "macos")]
const DOCK_ICON_PNG: &[u8] =
    include_bytes!("../assets/icons/hicolor/256x256/apps/io.github.totoshko88.RustConn.png");

/// Grey Dock tiles for the macOS 26 "Clear" and "Tinted" icon styles, which turn
/// every other app's icon monochrome. Rendered from the tray glyph.
#[cfg(target_os = "macos")]
const DOCK_ICON_MONO_DARK_PNG: &[u8] =
    include_bytes!("../assets/icons/macos-dock/RustConn-dock-mono-dark.png");
#[cfg(target_os = "macos")]
const DOCK_ICON_MONO_LIGHT_PNG: &[u8] =
    include_bytes!("../assets/icons/macos-dock/RustConn-dock-mono-light.png");

/// Reads a global macOS preference as a string; `None` when it is unset.
///
/// ponytail: spawns `defaults` once at startup instead of binding
/// `NSUserDefaults` in `rustconn-dock-sys`; fine for two reads at launch, bind it
/// there if more preferences are needed or the style should follow live changes.
#[cfg(target_os = "macos")]
fn macos_global_default(key: &str) -> Option<String> {
    let output = std::process::Command::new("/usr/bin/defaults")
        .args(["read", "-g", key])
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

/// Picks the Dock tile that matches the user's icon style.
///
/// With the Clear or Tinted style (`AppleIconAppearanceTheme`, macOS 26) the
/// system draws icons monochrome, but a tile set at runtime bypasses that, so
/// the full-colour icon would stand out. In those styles use the grey tile, dark
/// or light following the theme (`...Automatic` follows the system appearance).
#[cfg(target_os = "macos")]
fn dock_icon_png() -> &'static [u8] {
    let theme = macos_global_default("AppleIconAppearanceTheme").unwrap_or_default();
    if !theme.starts_with("Clear") && !theme.starts_with("Tinted") {
        return DOCK_ICON_PNG;
    }
    let dark = if theme.ends_with("Dark") {
        true
    } else if theme.ends_with("Light") {
        false
    } else {
        macos_global_default("AppleInterfaceStyle").is_some_and(|s| s == "Dark")
    };
    if dark {
        DOCK_ICON_MONO_DARK_PNG
    } else {
        DOCK_ICON_MONO_LIGHT_PNG
    }
}

/// Gives the Dock tile RustConn's icon when no bundle can supply one.
///
/// macOS reads the Dock icon from the launched bundle's `Info.plist`, so a
/// process with no bundle behind it gets the generic Unix-executable tile, which
/// reads as a terminal window. `rustconn` started from a shell is the launch path
/// that lands there — the common case during development, and the one a user hits
/// after `brew install rustconn` if they run the binary rather than the `.app`.
/// Setting the tile image at runtime is the only fix available to a process
/// without a bundle.
///
/// Skipped inside a real bundle. There the `.icns` is strictly better: it carries
/// every representation from 16px to 1024px, and it preserves a custom icon a
/// user may have pasted onto the app in Finder. Only the tile is settable at
/// runtime anyway — the name under it and the Cmd-Tab entry still come from the
/// bundle.
///
/// Must run on the main thread after GTK initialisation, which is where
/// `app::run()` calls it: `NSApplication` is main-thread-only, and by then GDK
/// has created the singleton.
#[cfg(target_os = "macos")]
pub fn apply_macos_dock_icon() {
    if let Some(resources) = macos_bundle_resources_dir() {
        tracing::debug!(
            resources = %resources.display(),
            "Dock icon left to the bundle's CFBundleIconFile"
        );
        return;
    }

    let outcome = rustconn_dock_sys::set_dock_icon_png(dock_icon_png());
    if outcome.is_applied() {
        tracing::debug!("Set the Dock tile icon programmatically (running without a .app bundle)");
    } else {
        // Not a warning: a wrong Dock tile costs nothing at runtime, and the
        // launch paths that reach this branch are development runs. The reason is
        // logged so it does not have to be guessed at.
        tracing::debug!(
            reason = outcome.describe(),
            "Could not set the Dock tile icon"
        );
    }
}

/// Configures GSettings schema source from the macOS .app bundle.
///
/// GTK4/libadwaita on macOS needs compiled GSettings schemas for some
/// internal settings (cursor blink, font rendering hints). Without
/// `GSETTINGS_SCHEMA_DIR` or XDG_DATA_DIRS pointing to schemas, GTK
/// emits warnings but does NOT crash — it uses built-in defaults.
///
/// On macOS, the critical settings (dark mode, fonts) are handled by
/// native APIs (NSAppearance, CoreText) so missing GSettings schemas
/// only affects minor GTK internals like cursor-blink-time.
///
/// This function uses `gio::SettingsSchemaSource::from_directory()` to
/// validate schemas exist; the actual schema source initialization
/// relies on GTK's built-in XDG fallbacks. The bundle's `Resources/share`
/// is added to GTK's data path via `register_app_icon()` which also
/// helps GTK find schemas in `XDG_DATA_DIRS`-like locations.
///
/// Must be called AFTER `configure_macos_bundle()` and BEFORE GTK init.
#[cfg(target_os = "macos")]
pub fn configure_gsettings_schemas() {
    use gtk4::gio;

    let schema_dir = MACOS_BUNDLE_RESOURCES.with(|cell| {
        cell.borrow()
            .as_ref()
            .map(|resources| resources.join("share/glib-2.0/schemas"))
    });

    // Check if schemas are available somewhere
    let candidates = [
        schema_dir,
        Some(std::path::PathBuf::from(
            "/opt/homebrew/share/glib-2.0/schemas",
        )),
        Some(std::path::PathBuf::from(
            "/usr/local/share/glib-2.0/schemas",
        )),
    ];

    for candidate in candidates.into_iter().flatten() {
        if candidate.join("gschemas.compiled").exists() {
            // Verify schemas can be loaded from this directory.
            // Note: this creates a local schema source — GTK's internal
            // default source is initialized separately via XDG_DATA_DIRS.
            // On macOS this is acceptable: GTK uses native APIs for
            // critical settings, and GSettings is only used for minor
            // internal preferences that have sensible defaults.
            match gio::SettingsSchemaSource::from_directory(
                &candidate,
                gio::SettingsSchemaSource::default().as_ref(),
                false,
            ) {
                Ok(_source) => {
                    tracing::debug!(
                        path = %candidate.display(),
                        "GSettings schemas available at path"
                    );
                    return;
                }
                Err(e) => {
                    tracing::debug!(
                        path = %candidate.display(),
                        error = %e,
                        "Failed to load GSettings schemas (non-fatal)"
                    );
                }
            }
        }
    }

    tracing::debug!(
        "No GSettings schemas found — GTK will use defaults \
         (non-fatal on macOS: dark mode, fonts handled natively)"
    );
}

/// Installs a GLib log writer that drops the high-volume, harmless CSS
/// theme-parser warnings (libadwaita ≥1.9 stylesheet vs GTK4's CSS parser)
/// while forwarding every other GLib/GTK message to the default writer.
///
/// Set `RUSTCONN_CSS_WARNINGS=1` to keep them. That escape hatch is not a
/// convenience: this filter matched on the words "Theme parser" alone, so it also
/// silenced complaints about `assets/style.css`, and four real errors in it lived
/// there unseen — `margin-start`/`margin-end`, which GTK's CSS does not have, so
/// those margins never applied. Anyone editing the stylesheet should run with the
/// variable set, and `scripts/check-css.py` does the same thing without a display.
///
/// # Panics
///
/// Panics if a writer function was already installed; this is called exactly
/// once from `main`, so that cannot happen in practice.
fn install_glib_css_warning_filter() {
    use gtk4::glib;

    if std::env::var_os("RUSTCONN_CSS_WARNINGS").is_some() {
        tracing::info!("RUSTCONN_CSS_WARNINGS set; not filtering CSS parser messages");
        return;
    }

    glib::log_set_writer_func(|level, fields| {
        let is_css_noise = fields.iter().any(|field| {
            field.key() == "MESSAGE"
                && field
                    .value_str()
                    .is_some_and(|msg| msg.contains("Theme parser") || msg.contains("gtk.css"))
        });
        if is_css_noise {
            glib::LogWriterOutput::Handled
        } else {
            glib::log_writer_default(level, fields)
        }
    });
}

#[expect(
    clippy::print_stderr,
    reason = "a runtime that cannot start leaves no window to report in; the terminal gets the reason and a hint"
)]
fn main() -> gtk4::glib::ExitCode {
    // Starts the clock for the `op="startup"` lines (logged once tracing is up).
    rustconn_core::tracing::perf::startup_phase("main");

    // macOS .app bundle: detect bundle Resources path for programmatic
    // configuration of i18n, GSettings schemas, and icon paths.
    // Unlike the old approach, this does NOT re-exec the process —
    // preserving the LaunchServices scene needed for NSStatusItem (tray icon).
    // This MUST happen before i18n::init() which uses bundle detection.
    #[cfg(target_os = "macos")]
    configure_macos_bundle();

    // Initialize internationalization (gettext). A failure is reported once
    // logging is up, below; the app then runs untranslated.
    let gettext_init = i18n::init();

    // Apply saved language from config BEFORE GTK starts.
    // This must happen early so that all gettext() calls during UI construction
    // use the correct locale. The LANGUAGE env var must be set before any
    // translatable string is evaluated.
    //
    // This is the first of the two startup environment writes, both guarded by
    // rustconn-env-sys; the renderer choice below is the second and seals the
    // window afterwards. Nothing between the two may spawn a thread — the guard
    // refuses the second write if anything does.
    i18n::apply_language_from_config();

    // Initialize logging with environment filter (RUST_LOG)
    // Filter out noisy zbus debug messages (ProvideXdgActivationToken errors from ksni)
    // and IronRDP internal debug spam (Non-32 bpp compressed RLE_BITMAP_STREAM etc.)
    //
    // Note: expect() is acceptable here because:
    // 1. These are compile-time constant directives that are always valid
    // 2. Runtime creation failure at startup is unrecoverable - the app cannot function
    let filter = tracing_subscriber::EnvFilter::from_default_env()
        .add_directive(
            "zbus=warn"
                .parse()
                .expect("compile-time constant directive"),
        )
        .add_directive(
            "ironrdp=warn"
                .parse()
                .expect("compile-time constant directive"),
        )
        .add_directive(
            "ironrdp_session=warn"
                .parse()
                .expect("compile-time constant directive"),
        )
        .add_directive(
            "ironrdp_tokio=warn"
                .parse()
                .expect("compile-time constant directive"),
        )
        // `sspi` logs the encoded CredSSP TSRequest at debug level, and field [2]
        // of TSPasswordCreds is the password as plain UTF-16LE. So
        // `RUST_LOG=debug` put the RDP account password in the log as a decodable
        // byte array — in the same line whose span fields politely print
        // `password: Secret`, which is what made it easy to miss. That log is
        // exactly what gets attached to a bug report.
        //
        // Deliberately not overridable: this is added after
        // `from_default_env()`, so it wins over an `sspi=debug` in RUST_LOG
        // rather than letting anyone re-enable a credential leak by accident.
        .add_directive(
            "sspi=warn"
                .parse()
                .expect("compile-time constant directive"),
        );

    tracing_subscriber::fmt().with_env_filter(filter).init();

    if let Err(error) = gettext_init {
        tracing::warn!(
            %error,
            "gettext could not be initialised; the interface stays untranslated"
        );
    }

    // Record a Rust panic to a local crash log the next launch can surface.
    // Installed right after the subscriber so the hook can also log through it,
    // and before anything spawns a thread that might panic. Rust panics only;
    // a SIGSEGV in a C library does not come through here.
    rustconn_core::crash_report::install_panic_hook();
    rustconn_core::tracing::perf::startup_phase("logging-ready");

    // Choose the GSK renderer before GTK reads it. Placed after the subscriber
    // so the choice — a heuristic, when the setting is Automatic — is visible in
    // the log, and before anything spawns a thread, which is what makes writing
    // the environment sound. Also seals the startup environment, which is why it
    // must stay after the language write above: the seal covers both.
    renderer::apply_renderer_preference();

    // Drop the flood of harmless CSS theme-parser warnings GTK4 emits when it
    // reads the libadwaita ≥1.9 stylesheet (it uses CSS syntax the older GTK4
    // parser does not fully understand). They are non-fatal — documented in
    // docs/MACOS_BUILD.md — but at debug level they bury every other log line.
    install_glib_css_warning_filter();

    // Ensure ssh-agent is running so that child processes (Dolphin,
    // mc, ssh-add) inherit SSH_AUTH_SOCK. On some DEs (KDE on
    // openSUSE Tumbleweed) ssh-agent is not started by default. Started on a
    // thread so spawning it does not delay the window; every launch path that
    // reads the agent waits for it. After the renderer choice above, which is
    // the last write to the startup environment.
    rustconn_core::sftp::start_ssh_agent_in_background();

    // Initialize Tokio runtime for async operations.
    // Runtime creation can fail in extremely constrained environments
    // (no spare PIDs, ulimit reached, no /proc); exit gracefully with a clear
    // user-facing message rather than panicking (M-PANIC-IS-STOP — runtime
    // failure at startup is recoverable for the user, not a programming bug).
    let runtime = match tokio::runtime::Runtime::new() {
        Ok(rt) => rt,
        Err(err) => {
            eprintln!("RustConn: failed to start async runtime: {err}");
            eprintln!(
                "Hint: this can happen if the process is hitting ulimits \
                 (file descriptors, threads) or if /proc is unavailable in \
                 a sandbox. Check `ulimit -a` and try again."
            );
            std::process::exit(2);
        }
    };
    let _guard = runtime.enter();

    // Parse CLI arguments for startup overrides (--shell, --connect)
    if let Some(action) = parse_cli_args() {
        set_cli_startup_override(action);
    }

    app::run()
}
