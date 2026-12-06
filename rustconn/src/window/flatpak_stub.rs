//! Test support: runs a `flatpak-spawn` script under `/bin/sh` with a stub
//! `flatpak-spawn` first on `PATH`, so the quoting of the Flatpak host commands
//! can be checked end to end without GTK, a Flatpak or a real host.

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

/// Strings every quoting round trip has to survive.
pub(super) const ADVERSARIAL: &[&str] = &[
    "",
    "it's",
    "'",
    "''",
    "a\nb",
    "trailing newline\n",
    "$(touch /tmp/rustconn-must-not-exist)",
    "`x`",
    "say \"hi\" \\ done",
    "a  b\ttab",
    "héllo ✓",
];

/// Writes an executable `#!/bin/sh` script named `name` into `dir`.
pub(super) fn write_stub(dir: &Path, name: &str, body: &str) {
    let path = dir.join(name);
    std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).expect("write stub");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).expect("chmod stub");
}

/// Runs `script` with `sh -c` and a `flatpak-spawn` stub first on `PATH`, and
/// returns the last argument the stub received, byte for byte.
pub(super) fn last_argument_reaching_flatpak_spawn(dir: &Path, script: &str) -> Vec<u8> {
    let out = dir.join("last-arg");
    write_stub(
        dir,
        "flatpak-spawn",
        "for a; do last=$a; done\nprintf '%s' \"$last\" > \"$STUB_OUT\"",
    );
    let path = format!("{}:/usr/bin:/bin", dir.display());
    let status = Command::new("/bin/sh")
        .args(["-c", script])
        .env("PATH", path)
        .env("STUB_OUT", &out)
        .status()
        .expect("run /bin/sh");
    assert!(status.success(), "script failed: {script}");
    std::fs::read(out).expect("stub wrote its argument")
}
