# RustConn CLI Reference

**Version 0.31.2** | Command-line interface for RustConn connection management

The `rustconn-cli` binary provides headless connection management from the terminal. It shares the same configuration files as the GUI (`~/.config/rustconn/`), so changes made in either tool are immediately visible to the other. The default build is the minimal headless path; desktop/client-launch and secret-management commands are enabled with optional features.

For the main user guide, see [USER_GUIDE.md](USER_GUIDE.md).

---

## Installation

| Install Method | How to Run |
|----------------|------------|
| Native (deb/rpm/AUR) | `rustconn-cli` is installed alongside `rustconn` |
| Flatpak | `flatpak run --command=rustconn-cli io.github.totoshko88.RustConn [command]` |
| Snap | `rustconn.rustconn-cli [command]` |
| macOS (Homebrew) | `rustconn-cli` is installed alongside `rustconn` |

For Flatpak, create a shell alias to save typing (see [Flatpak Usage](#flatpak-usage) below).

## Build Feature Sets

| Feature set | Includes |
|-------------|----------|
| `--no-default-features` | Headless management commands only: config, list/show, add/update/delete, import/export, groups, tags, templates, clusters, variables, sync metadata, stats, shell completions |
| Default (`keepass-verify`) | The headless commands above **plus** `secret verify-keepass` (including `--yubikey`), which only shells out to `keepassxc-cli` and needs no system keyring |
| `client-launch` | Optional launch paths: `connect`, `report`, and the desktop file-manager mode of `sftp` |
| `secret-management` | The keyring-backed `secret` commands (`get`/`set`/`delete`/`status`) and system keyring support (`oo7` / Keychain); implies `keepass-verify` |
| `full` (same as `desktop-integration`) | `client-launch` + `secret-management`; what the packaged builds use |

---

## GUI Startup Flags

The GUI binary (`rustconn`) accepts startup flags, files and links:

```bash
rustconn --shell                        # Open local shell on startup
rustconn --connect "My Server"          # Connect by name (case-insensitive)
rustconn --connect 550e8400-...         # Connect by UUID
rustconn --quick-connect                # Open the Quick Connect dialog
rustconn --minimized                    # Start with the window minimised (autostart)
rustconn --config-dir ~/rc-test         # Use another configuration directory (also RUSTCONN_CONFIG_DIR)
rustconn file.rdp                       # Open and connect from an .rdp file
rustconn file.vv                        # Open a virt-viewer .vv file
rustconn telnet://192.0.2.10:32769      # Open a link in Quick Connect (also vnc://, rdp://)
rustconn --version                      # Print version (also -V)
rustconn --help                         # Print usage (also -h)
```

These flags override the startup action configured in Settings. If RustConn is already running, `--shell`, `--connect`, `--quick-connect`, `--minimized`, files and links open in its window instead of starting a second instance; `--version`, `--help` and argument errors (a missing file, `--connect` without a name) still print in the terminal that ran the command, the errors with exit status 1.

`--config-dir <DIR>` (or the `RUSTCONN_CONFIG_DIR` environment variable, the same one `rustconn-cli` reads) starts a separate instance on its own configuration directory: connections, groups, settings, scripts, custom themes and the RDP certificate store live there, and nothing is read from or written to `~/.config/rustconn/`. Such a launch never hands its arguments to a RustConn already running on the default directory. Only the configuration directory moves: logs, recordings and other data directories keep their usual places. That includes the credential stores (`credentials.enc`, `credentials-portable.enc`) and the machine key (`.machine-key`) in the data directory, and the system keyring, so an instance on its own directory shares secrets, and the keys it writes (`rustconn/{name}`), with the default instance. Use a different secret backend, or a portable file at a path of its own, when the two must not share.

A link opens Quick Connect with the protocol, host, port and user name filled in and connects only when you press **Connect**. The link forms, default ports and how to make RustConn the handler for them are in the User Guide's [Opening Links](USER_GUIDE.md#opening-links).

---

## Global Options

Every `rustconn-cli` command accepts these flags:

| Flag | Short | Description |
|------|-------|-------------|
| `--config <PATH>` | — | Path to configuration directory (overrides default and `RUSTCONN_CONFIG_DIR`). Long form only since 0.25.0: `-c` is the subcommands' `--connection` / `--command` |
| `--verbose` | `-v` | Increase log verbosity (`-v` info, `-vv` debug, `-vvv` trace) |
| `--quiet` | `-q` | Suppress all output except errors |
| `--no-color` | — | Disable colored output (also respects `NO_COLOR` env var) |

---

## Environment Variables

| Variable | Description |
|----------|-------------|
| `RUSTCONN_CONFIG_DIR` | Override the default configuration directory (`~/.config/rustconn/`) |
| `NO_COLOR` | Disable colored output when set to any value (see [no-color.org](https://no-color.org)) |
| `RUST_LOG` | Override log level filter (e.g. `RUST_LOG=debug rustconn-cli list`) |

---

## App Lock

When [App Lock](USER_GUIDE.md#app-lock) is on, every command asks for its password before it reads anything, up to three times. The question goes to the terminal rather than to stdin and stdout, so `--password-stdin` and redirected output are not affected. Nothing is remembered: the next command asks again.

Without a terminal (cron, a systemd service, CI) the command fails with exit code `1` (`4` with `--detailed-exit-codes`), as it does for a wrong password or a damaged lock file. There is no option to pass the password: turn App Lock off for an account whose scripts run unattended.

`completions`, `man-page`, `--help` and `--version` read none of your data and never ask. The lock belongs to a configuration directory, so `--config` with another directory follows that directory's lock.

When App Lock also [encrypts the files](USER_GUIDE.md#app-lock), the same password opens them for that one command, and what it saves is encrypted again. Turning encryption on or off, like every App Lock setting, is done in the RustConn window. If the window turns encryption on, or sets another password, while a command runs, that command cannot save: it fails with `The configuration is encrypted` and writes nothing. Run it again.

---

## Connection Lookup

Most commands accept a connection by name or UUID. The lookup order is:

1. Exact name match
2. UUID match
3. Case-insensitive name match
4. Prefix match, case-insensitive (e.g. `"Prod"` matches `"Production DB"`). A prefix that matches more than one connection is an error that lists the matches
5. If nothing matches, up to five connections whose names contain the text are suggested. The text must appear in the name as typed (case aside), so a misspelling gets no suggestion

`run-command` and `run-script --on` run something on the connection, so they stop after step 3: a prefix is not accepted there, and `run-command web` with no `web` fails with the suggestions instead of running on `web-prod`.

```
$ rustconn-cli show "db"
Error: Connection not found: 'db'. Did you mean: Production DB, Staging DB?
```

---

## Output Formats

Commands that list or display data support three output formats:

| Format | Flag | Description |
|--------|------|-------------|
| `table` | `--format table` | Human-readable table (default in terminal) |
| `json` | `--format json` | Machine-readable JSON (default when piped) |
| `csv` | `--format csv` | Comma-separated values |

When stdout is not a terminal (piped or redirected) **and no `--format` was given**, the format automatically switches from `table` to `json` for scripting convenience. An **explicit** `--format` value is always honoured verbatim: `--format table` stays a table even in a pipe (so `rustconn-cli list --format table | grep` keeps working), and `--format json`/`--format csv` are emitted as asked. Long table output is paged through `less` when available.

Commands supporting `--format`: `list`, `show`, `test`, `report`, `stats`, `group list`, `group show`, `snippet list`, `template list`, `cluster list`, `var list`, `smart-folder list`, `dynamic-folder list`, `recording list`, `sync list`, `history list`, `tag list`, `monitor metrics`. (`export` and `import` take `--format` too, but there it names the file format.)

### JSON schema of `list` and `show`

The JSON of `list` and `show` is a stable interface for scripts and wrappers: a key is never renamed or given another type within a release series, and a new key can be added (ignore keys you do not know). Key order is not significant. A key's meaning is checked by tests in `rustconn-cli`.

`list --format json` prints an array of objects, `[]` when nothing matches:

| Key | Type | Present |
|-----|------|---------|
| `id` | string (UUID) | always |
| `name`, `host`, `protocol` | string | always (`protocol` is lower case: `ssh`, `rdp`, `vnc`, `spice`, `telnet`, ...) |
| `port` | number or `null` | always (`null` for a connection without a port of its own, such as Zero Trust) |
| `username`, `description`, `group_id`, `icon`, `last_connected` (RFC 3339) | string | only when set |
| `tags` | array of strings | only when not empty |
| `auth_method` | string: `password`, `publickey`, `keyboard-interactive`, `agent`, `security-key` | SSH connections |
| `device`, `baud_rate` | string | Serial connections |

`show <name> --format json` prints one object. These keys are always present, with `null` for a value that is not set: `id`, `name`, `host`, `port`, `protocol`, `username`, `description`, `group_id`, `group_name`, `tags` (array), `icon`, `is_pinned`, `created_at`, `updated_at`, `last_connected`, `password_source` (the kind only, such as `Vault` or `Prompt`), `kdbx_path`, `secret_backend` (`{"id", "name"}` of the credential backend the connection chose with **Use a different backend**, `null` for the default backend), `vault_entry` (`{"id", "name"}` of the vault entry it reads its password from, `null` when it keeps its own), `domain`, `environment` (`Production`, `Staging`, `Development`, a custom label, or `null` when the connection sets none), `window_mode`, `skip_port_check`, `offer_as_jump_host`, `session_recording_enabled`, `is_dynamic`, `protocol_config`. Further keys depend on the protocol and appear only when they apply (for SSH `auth_method`, `key_path`, `proxy_jump`, `jump_host`, `ssh_agent_socket`, `port_forwards`, `mptcp`; `fallback_jump_hosts` for any protocol). The document never holds a password, a passphrase or a token.

`list --format json` does not carry `secret_backend` or `vault_entry`.

`test --format json` and `monitor metrics --format json` print their own documents; the `details` object of `test` is an unordered map of strings.

---

## Exit Codes

| Code | Meaning |
|------|---------|
| `0` | Success |
| `1` | General error (configuration, validation, I/O, export, import) |
| `2` | Connection failure (test failed, connection not found, connection error, nothing to test in `test --group`) |

### Detailed exit codes

By default nothing about the codes above changes. With the global flag `--detailed-exit-codes` (or the environment variable `RUSTCONN_DETAILED_EXIT_CODES` set to `1`, `true`, `yes` or `on`; `0`, `false`, `no` and `off` leave it off) three cases that share `1` or `2` get codes of their own, so a wrapper can tell them apart:

| Code | With `--detailed-exit-codes` | Without it |
|------|------------------------------|------------|
| `3` | A connection asked for by name or ID does not exist | `2` |
| `4` | RustConn refused to start the command: App Lock was not opened, `run-script` (and `run-command`) without `--yes` and without a terminal to ask on, or a connection whose host or user name starts with a dash (`connect`, `sftp`, `run-script`, `run-command`) | `1` for App Lock and the missing `--yes`, `2` for the dash |
| `5` | The script or command ran and failed: a non-zero exit status, a failed script step or the time limit, on every host that failed. A failure to reach a host (connection failed, client not started, host left out) stays `2` | `2` |

`0`, `1` and every other `2` are the same in both modes: a usage error, a configuration or I/O error, a failed `test`, an unreachable host. A group that does not exist is still `1`, not `3`. `run-script` and `run-command` exit `5` only when no failed host was unreachable; with a mix of both it exits `2`.

---

## Commands Reference

### list — List connections

```bash
rustconn-cli list [-f table|json|csv] [-p protocol] [-g group [-r]] [-t tag]
```

```bash
rustconn-cli list                                    # All connections (table)
rustconn-cli list --format json                      # JSON output
rustconn-cli list --format csv                       # CSV output
rustconn-cli list --protocol ssh                     # Filter by protocol
rustconn-cli list --group "Production"               # Filter by group name (its own connections)
rustconn-cli list --group "Production" --recursive   # ... and those of its sub-groups
rustconn-cli list --tag "web"                        # Filter by tag
rustconn-cli list --group "Production" --tag "web"   # Combine filters
```

### add — Add a new connection

```bash
rustconn-cli add -n <name> -H <host> [-P protocol] [-p port] [-u user] [-k key] [options...]
```

Options:

| Flag | Short | Description |
|------|-------|-------------|
| `--name` | `-n` | Connection name (required, unless `--from-file`) |
| `--host` | `-H` | Hostname, IP, or device path; for `-P k8s` the pod name (required, unless `--from-file`, `--pod` or `--busybox`) |
| `--from-file` | — | Bulk-add connections from a YAML or JSON file, or `-` for stdin (see [Bulk add](#bulk-add-from-a-file)). Mutually exclusive with `--name`/`--host` |
| `--print-id` | — | Print only the new connection's UUID and a newline on stdout, for scripts (`id=$(rustconn-cli add … --print-id)`); the confirmation and the group feedback go to stderr. Not with `--from-file` |
| `--port` | `-p` | Port number (defaults: SSH=22, RDP=3389, VNC=5900, Telnet=23, WinRM=5985). A Web connection takes its port from the URL (`http` 80, `https` 443 unless the URL names one); `--port` only counts for a URL without a scheme or port. A Zero Trust connection has no port: the provider's CLI reaches the resource |
| `--protocol` | `-P` | Protocol: `ssh`, `rdp`, `vnc`, `spice`, `sftp`, `telnet`, `winrm`, `serial`, `mosh`, `kubernetes`/`k8s`, `zerotrust`/`zt`, `web` (default: `ssh`) |
| `--user` | `-u` | Username |
| `--password-stdin` | — | Read a password from stdin (one line) and store it in the configured secret backend — the same vault the GUI uses — not in the connections file. For headless/CI provisioning. The value never appears in argv, output or logs. Requires a build with the `secret-management` feature |
| `--key` | `-k` | Path to SSH private key file |
| `--auth-method` | — | SSH auth: `password`, `publickey`, `keyboard-interactive`, `agent`, `security-key` |
| `--device` | — | Serial device path (alias for `--host` with serial protocol) |
| `--baud-rate` | — | Serial baud rate (default: 115200) |
| `--icon` | — | Custom icon: an emoji (`"🏢"`), an icon theme name (`"starred-symbolic"`) or one of the Font Awesome brand icons the GUI bundles, `fa-brands-<name>-symbolic` (`"fa-brands-ubuntu-symbolic"`, `"fa-brands-windows-symbolic"`). A value that is neither an emoji nor an icon name is refused, as in the GUI's Icon field; an `fa-…` name that is not bundled is stored with a warning, because the GUI would show no icon. Stored as given, including an emoji's variation selector U+FE0F, which asks for the colour form (`"☸️"`) |
| `--ssh-agent-socket` | — | Custom SSH agent socket path |
| `--kdbx-path` | — | KeePass database (`.kdbx`) for this connection's password, instead of its group's or the global one. Sets the password source to `Vault`; with `--password-stdin` the password is stored there. Local-only, never synced |
| `--jump-host` | — | SSH jump host (connection name or UUID, for SSH/SFTP/RDP/VNC/SPICE) |
| `--fallback-jump-host` | — | Saved SSH connection to try when the jump host is unreachable. Repeat in failover order. Needs a jump host on the connection; `update` replaces the list, and `--clear-fallback-jump-hosts` removes it |
| `--keep-alive-interval` | — | SSH keep-alive interval in seconds (`ServerAliveInterval`) |
| `--keep-alive-count` | — | SSH keep-alive count max (`ServerAliveCountMax`) |
| `--ssh-verbose` | — | Enable SSH verbose/debug output (`-v` flag) |
| `--mptcp` | — | Enable Multipath TCP (SSH: `mptcpize run` wrapper; RDP/VNC embedded: MPTCP socket via `socket2`). Requires Linux 5.6+ kernel and `mptcpize` (mptcpd package) for SSH. Falls back to regular TCP transparently |
| `--ignore-certificate` | — | Accept any RDP server certificate (skip TOFU verification) |
| `--tags` | — | Comma-separated tags (e.g. `"production,linux,critical"`) |
| `--description` | — | Description text for the connection |
| `--group` | — | Group name (creates the group if missing). The success line reports whether the group was `created` or an `existing group`, with its ID — so a typo does not silently create a second group |
| `--environment` | — | Environment label: `production` (`prod`), `staging` (`stage`), `development` (`dev`), `inherit` (take it from the group, clears the label) or a custom label up to 24 characters. `group create` and `group edit` accept it too, and connections under the group inherit it. `search`-style queries accept `env:prod` |
| `--domain` | — | Windows domain for RDP/SPICE authentication |
| `--window-mode` | — | Window mode: `embedded`, `external`, or `fullscreen` (RDP/VNC only) |
| `--skip-port-check` | — | Skip pre-connect TCP port check |
| `--x11-forwarding` | — | Enable X11 forwarding (`-X` flag, SSH/SFTP only) |
| `--agent-forwarding` | — | Enable SSH agent forwarding (`-A` flag, SSH/SFTP only) |
| `--compression` | — | Enable compression (`-C` flag, SSH/SFTP only) |
| `--startup-command` | — | Command to execute on SSH connection startup |
| `--proxy-command` | — | SSH ProxyCommand (e.g. `"ncat --proxy 127.0.0.1:9050 --proxy-type socks5 %h %p"`). The GUI's QUIC (quicssh) button is just a preset for this field — pass `"quicssh client --addr %h:%p"` here for the same SSH-over-QUIC setup (quicssh must be installed separately and on PATH) |
| `--network-mode` | — | Where the bastion comes from: `inherit` (group chain, then the global network settings) or `direct` (ignore any inherited bastion) |
| `--ssh-option` | — | Custom SSH option `K=V` (repeatable, e.g. `--ssh-option StrictHostKeyChecking=no`) |
| `--local-forward` | — | Local port forwarding `L:H:P` (repeatable, e.g. `8080:localhost:80`) |
| `--remote-forward` | — | Remote port forwarding `R:H:P` (repeatable, e.g. `9090:localhost:3000`) |
| `--dynamic-forward` | — | Dynamic SOCKS forwarding port (repeatable, e.g. `1080`) |
| `--gateway` | — | RDP gateway hostname |
| `--gateway-port` | — | RDP gateway port (default: 443) |
| `--gateway-username` | — | RDP gateway username (if different from connection user) |
| `--remote-app-program` | — | RemoteApp program path or alias (RDP only) |
| `--remote-app-args` | — | RemoteApp command-line arguments (RDP only) |
| `--remote-app-name` | — | RemoteApp display name (RDP only) |
| `--resolution` | — | RDP resolution (e.g. `1920x1080`) |
| `--color-depth` | — | RDP color depth: 8, 15, 16, 24, or 32 |
| `--disable-nla` | — | Disable Network Level Authentication (RDP only) |
| `--kerberos` | — | Sign in to NLA (CredSSP) with Kerberos instead of NTLM, as Active Directory *Protected Users* accounts require (RDP only). Needs NLA and the server's DNS name, not an IP address; see [Kerberos Authentication](USER_GUIDE.md#kerberos-authentication-protected-users) |
| `--kdc-address` | — | KDC for `--kerberos`: a domain controller or an MS-KKDCP proxy, e.g. `dc1.example.com`, `tcp://dc1.example.com:88` or `https://gw.example.com/KdcProxy`. Empty leaves it to the KDC discovery order. Checked when the connection is saved |
| `--keyboard-layout` | — | RDP keyboard layout override (Windows KLID) |
| `--audio-redirect` | — | Enable audio redirection (RDP only; shorthand for `--audio-mode local`) |
| `--audio-mode` | — | Where RDP session audio is played: `local`, `remote`, or `none` (RDP only). Preferred over `--audio-redirect` |
| `--printer` | — | Enable printer redirection, mapping the local CUPS printer into the session (RDP only) |
| `--shared-folder` | — | Shared folder `NAME:PATH` (repeatable, RDP only) |
| `--vnc-client-mode` | — | VNC client mode: `embedded` (default) or `external` |
| `--vnc-performance` | — | VNC performance mode: `quality`, `balanced` (default), or `speed` |
| `--vnc-encoding` | — | VNC encoding: `tight`, `zrle`, or `hextile` |
| `--vnc-compression` | — | VNC compression level (0-9) |
| `--vnc-quality` | — | VNC quality level (0-9) |
| `--vnc-view-only` | — | VNC view-only mode (no keyboard/mouse input) |
| `--vnc-no-scaling` | — | Disable VNC scaling |
| `--vnc-no-clipboard` | — | Disable VNC clipboard sharing |
| `--vnc-toolbar` | — | Floating session toolbar in the embedded viewer: `true` (default) or `false`; bare `--vnc-toolbar` = `false`. Off removes the toolbar, its reveal arrow and the split panel's corner buttons |
| `--vnc-custom-arg` | — | Custom VNC client argument (repeatable) |
| `--vnc-viewer` | — | Explicit VNC viewer binary for the external client, e.g. `vncviewer`, `remmina`, `gvncviewer` (VNC only). Default: auto-detect. An unavailable choice falls back to auto-detection; pass an empty string on `update` to clear it |
| `--vnc-desktop-size` | — | How the embedded VNC client sizes the server's desktop: `fit-window` (default, follows the window), `fixed` (needs `--vnc-resolution`) or `server` (never asked). VNC only; an external viewer sizes itself |
| `--vnc-resolution` | — | Fixed VNC desktop size as `WIDTHxHEIGHT`, e.g. `720x1280` for portrait. Implies `--vnc-desktop-size fixed` |
| `--spice-tls` | — | Enable SPICE TLS encryption |
| `--spice-ca-cert` | — | SPICE CA certificate path for TLS verification |
| `--spice-skip-cert-verify` | — | Skip SPICE certificate verification (insecure) |
| `--spice-usb-redirection` | — | Enable SPICE USB redirection |
| `--spice-no-clipboard` | — | Disable SPICE clipboard sharing |
| `--spice-image-compression` | — | SPICE image compression: `auto`, `off`, `glz`, `lz`, `quic` |
| `--spice-proxy` | — | SPICE proxy URL (e.g. `http://proxy:3128`) |
| `--spice-shared-folder` | — | SPICE shared folder `NAME:PATH` (repeatable) |
| `--mosh-ssh-port` | — | SSH port for MOSH initial handshake |
| `--mosh-port-range` | — | MOSH UDP port range (e.g. `60000:60010`) |
| `--mosh-server-binary` | — | Path to remote mosh-server binary |
| `--mosh-predict` | — | MOSH prediction mode: `adaptive` (default), `always`, `never` |
| `--mosh-custom-arg` | — | Custom MOSH client argument (repeatable) |
| `--serial-data-bits` | — | Serial data bits: `5`, `6`, `7`, `8` (default) |
| `--serial-stop-bits` | — | Serial stop bits: `1` (default), `2` |
| `--serial-parity` | — | Serial parity: `none` (default), `odd`, `even` |
| `--serial-flow-control` | — | Serial flow control: `none` (default), `hardware`, `software` |
| `--serial-custom-arg` | — | Custom serial client argument (repeatable) |
| `--backspace-sends` | — | What Backspace sends on an SSH, Telnet, MOSH or Serial terminal: `automatic` (default), `backspace` (`^H`), `delete` (`^?`) |
| `--delete-sends` | — | What Delete sends on the same terminals: `automatic` (default, `\e[3~`), `backspace` (`^H`), `delete` (`^?`) |
| `--offer-as-jump-host` | — | `true` (default) or `false`: whether the GUI's Jump Host pickers list this SSH connection. `false` only shortens the lists; connections that already use it keep working |
| `--rdp-display-mode` | — | How an external RDP window is sized: `fit` (default, fills the monitor), `fullscreen`, `custom` (needs `--rdp-resolution`), `multimon` (span all monitors). Also governs the window an embedded session falls back to |
| `--rdp-resolution` | — | Fixed RDP resolution as `WIDTHxHEIGHT`, e.g. `2560x1440`. Implies `--rdp-display-mode custom` |
| `--rdp-no-dynamic-resolution` | — | Disable dynamic desktop resizing on the external client (RDP only, `add`). For legacy servers (e.g. Windows 2008 R2) that do not support MS-RDPEDISP |
| `--rdp-dynamic-resolution` | — | Dynamic desktop resizing on the external client: `true` (default) or `false`; bare flag = `true` (RDP only, `update`) |
| `--rdp-smart-sizing` | — | Scale the remote screen to the window on the external client (RDP only). Mutually exclusive with dynamic resolution; when both are set, smart sizing wins. On `update` takes an optional `true`/`false` |
| `--rdp-view-only` | — | Start the embedded RDP session in View Only mode: keyboard and mouse input are not sent, and the tab shows the View Only eye. The external client does not gate input, so it ignores this (RDP only). On `update` takes an optional `true`/`false` |
| `--rdp-freerdp-client` | — | Explicit FreeRDP client binary for the external client, e.g. `sdl-freerdp3`, `xfreerdp3` (RDP only). Default: auto-detect. An unavailable choice falls back to auto-detection; pass an empty string on `update` to clear it |
| `--browser-mode` | — | Web browser mode: `embedded` (default on Linux), `system`, `custom` |
| `--javascript` | — | Enable/disable JavaScript: `true` (default) or `false`; bare `--javascript` = `false` |
| `--user-agent` | — | Custom user agent string (max 512 Unicode characters) |
| `--accept-invalid-certs` | — | Accept invalid TLS certificates: `true`/`false`; bare flag = `true` |
| `--web-toolbar` | — | Floating navigation toolbar in the embedded browser: `true` (default) or `false`; bare `--web-toolbar` = `false`. Off removes the toolbar and its reveal arrow; the keyboard routes (Alt+←/→, Ctrl+R, Ctrl+L, Ctrl+±/0) keep working |
| `--private-mode` | — | Open in private/incognito mode (custom browser) |
| `--zoom-level` | — | Zoom level for embedded browser (0.3–3.0, default: 1.0) |
| `--socks-proxy` | — | Existing SOCKS5 proxy for a Web connection (`host:port`). `update` removes it, and its login, with an empty value. Not together with `--tunnel-via`. A browser that cannot use it is not opened |
| `--socks-proxy-user` | — | Username for a proxy that needs a login. `connect` can't relay one; open it from the GUI |
| `--socks-proxy-password-var` | — | Name of the global variable holding that login's password, which must already exist and be secret; `add` and `update` refuse a missing or plain one. Create it in the GUI (Menu → Tools → Variables, with **Secret (mask value)** on): `rustconn-cli var set <name> <value> --secret` puts the password on the command line, where other local processes and your shell history can read it |
| `--browser` | — | Browser command for `--browser-mode custom` (Chromium-based or Firefox to use a proxy) |
| `--winrm-ssl` | — | Use HTTPS for a WinRM connection |
| `--winrm-accept-invalid-certs` | — | Accept a self-signed HTTPS certificate when running scripts over WinRM |
| `--kubeconfig` | — | Kubeconfig file (Kubernetes only). Default: `$KUBECONFIG`, then `~/.kube/config`. Stored as an absolute path; an empty value on `update` restores the default |
| `--context` | — | Kubernetes context (default: the kubeconfig's `current-context`) |
| `--namespace` | — | Kubernetes namespace (default: the context's namespace) |
| `--pod` | — | Pod to exec into. `-H` names the pod as well; giving both with different names is refused. Required unless `--busybox` |
| `--container` | — | Container within the pod (optional for single-container pods) |
| `--shell` | — | Shell inside the container: `/bin/sh` (default), `/bin/bash`, `/bin/ash`, `/bin/zsh` |
| `--busybox` | — | Run a temporary pod (`kubectl run --rm`) instead of exec into an existing one. Cannot be combined with `--pod`, `-H` or `--container` in the same call |
| `--busybox-image` | — | Image for the temporary pod (default: `busybox:latest`); needs busybox mode |
| `--k8s-custom-arg` | — | Additional `kubectl` argument (repeatable; values may start with `-`, e.g. `--k8s-custom-arg --request-timeout=30s`) |
| `--provider` | — | Zero Trust provider (see [Zero Trust examples](#zero-trust-examples) below) |

**Protocol examples:**

```bash
# SSH (default protocol)
rustconn-cli add -n "Server" -H 10.0.0.1 -P ssh -u admin -k ~/.ssh/id_rsa

# SFTP
rustconn-cli add -n "Files" -H 10.0.0.1 -P sftp -u admin -k ~/.ssh/id_rsa

# RDP
rustconn-cli add -n "Windows" -H 10.0.0.1 -P rdp -u Administrator

# VNC
rustconn-cli add -n "Desktop" -H 10.0.0.1 -P vnc

# SPICE
rustconn-cli add -n "VM" -H 10.0.0.1 -P spice

# Telnet
rustconn-cli add -n "Switch" -H 10.0.0.1 -P telnet

# WinRM (needs the evil-winrm client, see USER_GUIDE.md#winrm-windows-powershell)
rustconn-cli add -n "Windows" -H 10.0.0.5 -P winrm -u alice --domain CORP

# Serial
rustconn-cli add -n "Router" -H /dev/ttyUSB0 -P serial --baud-rate 9600

# MOSH
rustconn-cli add -n "Mobile" -H 10.0.0.1 -P mosh -u admin

# VNC with advanced settings
rustconn-cli add -n "Desktop" -H 10.0.0.1 -P vnc --vnc-performance speed \
    --vnc-encoding zrle --vnc-compression 9 --vnc-quality 3

# SPICE with TLS and USB redirection
rustconn-cli add -n "VM" -H 10.0.0.1 -P spice --spice-tls \
    --spice-ca-cert /etc/pki/ca.pem --spice-usb-redirection

# MOSH with custom port range and prediction
rustconn-cli add -n "Mobile" -H 10.0.0.1 -P mosh -u admin \
    --mosh-port-range 60000:60010 --mosh-predict always

# Serial with full configuration
rustconn-cli add -n "Router" -H /dev/ttyUSB0 -P serial --baud-rate 9600 \
    --serial-data-bits 8 --serial-parity none --serial-flow-control hardware

# RDP in a fullscreen external window (useful on a 4K display, where the
# default fit-to-screen window is still a window)
rustconn-cli add -n "Workstation" -H 10.0.0.5 -P rdp -u admin \
    --rdp-display-mode fullscreen

# RDP pinned to a fixed resolution
rustconn-cli add -n "Legacy App" -H 10.0.0.6 -P rdp -u admin \
    --rdp-resolution 1280x1024

# Web (embedded browser with self-signed cert)
rustconn-cli add -n "Proxmox" -H "https://pve.local:8006" -P web --accept-invalid-certs

# Web (system browser, JavaScript disabled)
rustconn-cli add -n "Docs" -H "file:///usr/share/doc/index.html" -P web \
    --browser-mode system --javascript false

# Web (custom user agent, specific zoom)
rustconn-cli add -n "Grafana" -H "https://grafana.internal" -P web \
    --user-agent "RustConn/0.19 Dashboard Monitor" --zoom-level 0.8

# Kubernetes: exec into a pod (-H is the pod name, same as --pod)
rustconn-cli add -n "Pod" -H pod-name -P k8s
rustconn-cli add -n "API pod" -P k8s --pod api-7d9f --container app \
    --kubeconfig ~/.kube/prod.yaml --context prod --namespace api --shell /bin/bash

# Kubernetes: temporary busybox pod (no -H/--pod)
rustconn-cli add -n "Debug pod" -P k8s --busybox --busybox-image busybox:1.36 --namespace demo
```

A Kubernetes connection has no network host, so `-H` names the pod and the stored
host stays empty. The rules are the GUI editor's: without `--busybox` a pod is
required, and `--busybox` cannot be combined with `--pod`, `-H` or `--container`.
A Kubernetes flag on any other protocol is an error.

#### Zero Trust examples

```bash
# AWS SSM (the --host must be an EC2 instance ID, validated at add time)
rustconn-cli add -n "EC2" -H i-0123456789abcdef0 -P zt --provider aws_ssm --aws-region eu-west-1

# GCP IAP
rustconn-cli add -n "GCE" -H instance-1 -P zt --provider gcp_iap --gcp-zone us-central1-a

# Azure Bastion
rustconn-cli add -n "AzVM" -H /subscriptions/.../vm -P zt \
    --provider azure_bastion --resource-group myRG --bastion-name myBastion

# Cloudflare Access
rustconn-cli add -n "CF" -H app.example.com -P zt --provider cloudflare_access -u admin

# Teleport
rustconn-cli add -n "Tele" -H node-1 -P zt --provider teleport

# Tailscale SSH
rustconn-cli add -n "Tail" -H myhost -P zt --provider tailscale_ssh

# HashiCorp Boundary
rustconn-cli add -n "Bound" -H target-host -P zt --provider boundary --boundary-target ttcp_1234

# Hoop.dev
rustconn-cli add -n "Hoop" -H gateway -P zt --provider hoop_dev --hoop-connection-name myconn

# Generic (custom command template)
rustconn-cli add -n "Custom" -H host -P zt --provider generic \
    --custom-command "ssh -o ProxyCommand='...' {host}"
```

Each provider's required fields are validated at `add` time, before the connection is written, rather than at connect time. In particular `--provider aws_ssm` requires `--host` to be an EC2 instance ID (`i-` followed by hex, e.g. `i-0123456789abcdef0`); a plain hostname is rejected with exit code 1. The other providers reject a missing required flag (for example `--gcp-zone` for `gcp_iap`, or `--boundary-target` for `boundary`) the same way.

Zero Trust provider flags:

| Flag | Providers | Description |
|------|-----------|-------------|
| `--provider` | all | Provider name (required for `-P zt`). One of: `aws_ssm`, `gcp_iap`, `azure_bastion`, `azure_ssh`, `oci_bastion`, `cloudflare_access`, `teleport`, `tailscale_ssh`, `boundary`, `hoop_dev`, `generic` |
| `--aws-profile` | `aws_ssm` | AWS CLI profile |
| `--aws-region` | `aws_ssm` | AWS region |
| `--gcp-zone` | `gcp_iap` | GCP zone |
| `--gcp-project` | `gcp_iap` | GCP project |
| `--resource-group` | `azure_bastion`, `azure_ssh` | Azure resource group |
| `--bastion-name` | `azure_bastion` | Azure Bastion host name |
| `--vm-name` | `azure_ssh` | Azure VM name |
| `--bastion-id` | `oci_bastion` | OCI Bastion OCID |
| `--target-resource-id` | `oci_bastion` | OCI target resource OCID |
| `--target-private-ip` | `oci_bastion` | OCI target private IP |
| `--teleport-cluster` | `teleport` | Teleport cluster name |
| `--boundary-target` | `boundary` | Boundary target ID |
| `--boundary-addr` | `boundary` | Boundary controller URL |
| `--hoop-connection-name` | `hoop_dev` | Hoop.dev connection name |
| `--hoop-gateway-url` | `hoop_dev` | Hoop.dev gateway URL |
| `--hoop-grpc-url` | `hoop_dev` | Hoop.dev gRPC URL |
| `--custom-command` | `generic` | Command template with `{host}`, `{user}`, `{port}` placeholders |
| `--keep-shell` | `generic` | `true` keeps a local shell open after the command ends; `false` (default) closes the tab with it |

#### Setting a password without an interactive prompt

`--password-stdin` reads one line from stdin and stores it in the configured secret backend — the same vault the GUI uses — so a connection can be provisioned headlessly without typing a password and without ever putting the secret in the connections file or in `argv`. The value is never echoed, logged, or passed as a command-line argument.

```bash
echo "s3cret" | rustconn-cli add -n "Prod" -H prod.example.com -u admin --password-stdin
```

The connection's password source is set to `Vault`, so a later connect reads the credential back. This flag requires a build with the `secret-management` feature (the `full`/`desktop-integration` feature sets enable it); without it the command fails and names the feature rather than dropping the password. With the Bitwarden backend, export `BW_SESSION` first (see [Bitwarden: unlock in the shell first](#bitwarden-unlock-in-the-shell-first)). To set or change a password on an existing connection, use [`secret set`](#secret--manage-secret-backends).

#### Bulk add from a file

`--from-file PATH` adds many connections in one invocation, reading a YAML or JSON document; pass `-` to read the document from stdin. The file is either a top-level object with a `connections` list (and an optional `groups` list), or a bare list of connection objects. The command reports how many connections were added and names each entry it skipped, with the reason (a name that already exists, a failed validation, a jump host it cannot find), without aborting the whole batch. A document that does not fit the model is rejected as a whole, nothing is written, and the error names the field by its path, e.g. ``connections[0].protocol_config: missing field `type` ``.

```bash
rustconn-cli add --from-file servers.json        # JSON document
rustconn-cli add --from-file servers.yaml        # YAML document
cat servers.json | rustconn-cli add --from-file -  # from stdin
```

Each entry uses the field names of the connections file. Only `name` and `protocol_config` are required:

| Key | If omitted |
|-----|------------|
| `name` | required |
| `protocol_config` | required: an object tagged by `type` (`Ssh`, `Rdp`, `Vnc`, `Spice`, `Telnet`, `ZeroTrust`, `Serial`, `Sftp`, `Kubernetes`, `Mosh`, `Web`, `WinRm`); its other keys are the protocol settings, each with a default |
| `protocol` | taken from `protocol_config.type` |
| `host` | empty, which only Kubernetes and Serial accept |
| `port` | the protocol's default port |
| `id` | a new UUID. A given `id` already in use is replaced by a new one and reported under `Reassigned` |
| `created_at`, `updated_at` | the current time |
| `group` | no group. A group name, resolved like `add --group`: case-insensitive, created when missing. Use it or `group_id` (a UUID), not both |
| `jump_host` | no jump host. A connection name or UUID, resolved like `add --jump-host` against saved connections and the entries above it in the same file (SSH, SFTP, RDP, VNC, SPICE, WinRM). `protocol_config.jump_host_id` takes a UUID directly |

Any other key of the connection model (`username`, `description`, `tags`, `domain`, `window_mode`, …) is accepted as the connections file stores it. `rustconn-cli show <name> --format json` prints an existing connection's `protocol_config` in exactly this shape, so it can be copied into an entry; the flat keys around it in `show` output are for reading and are not needed here.

Example JSON: an SSH bastion, an SSH host in a group, an RDP host reached through the bastion by name, and a Kubernetes pod shell:

<!-- bulk-add-example:json -->
```json
{
  "connections": [
    { "name": "bastion", "host": "bastion.example.com", "username": "admin",
      "protocol_config": { "type": "Ssh" } },
    { "name": "web1", "host": "web1.example.com", "port": 2222, "group": "Web",
      "protocol_config": { "type": "Ssh", "auth_method": "agent" } },
    { "name": "win-desktop", "host": "10.0.0.20", "username": "Administrator",
      "jump_host": "bastion",
      "protocol_config": { "type": "Rdp" } },
    { "name": "api-pod",
      "protocol_config": { "type": "Kubernetes", "namespace": "prod",
                           "pod": "api-0", "container": "app" } }
  ]
}
```

The same document as YAML:

<!-- bulk-add-example:yaml -->
```yaml
connections:
  - name: bastion
    host: bastion.example.com
    username: admin
    protocol_config:
      type: Ssh
  - name: web1
    host: web1.example.com
    port: 2222
    group: Web
    protocol_config:
      type: Ssh
      auth_method: agent
  - name: win-desktop
    host: 10.0.0.20
    username: Administrator
    jump_host: bastion
    protocol_config:
      type: Rdp
  - name: api-pod
    protocol_config:
      type: Kubernetes
      namespace: prod
      pod: api-0
      container: app
```

Both examples are parsed and added by the `rustconn-cli` integration tests, so they stay valid as the model changes. `--from-file` is mutually exclusive with the single-connection flags (`--name`, `--host`, …).

### connect — Initiate a connection

Available only when `rustconn-cli` is built with `--features client-launch` or
`--features full`.

```bash
rustconn-cli connect "Server" [--dry-run]
```

```bash
rustconn-cli connect "My Server"
rustconn-cli connect "My Server" --dry-run   # Show command without executing
```

The `--dry-run` flag prints the exact command that would be executed (e.g. `ssh -p 22 admin@192.168.1.10`), useful for debugging or scripting. For SFTP connections, `connect` prints a hint to use `rustconn-cli sftp` instead.

### show — Show connection details

```bash
rustconn-cli show "Server" [-f table|json|csv]
```

Displays all fields for a connection, including every protocol setting, so the effect of an `update` can be checked. No format prints a secret: only `password_source` (where the password comes from) is shown.

```bash
rustconn-cli show "My Server"
rustconn-cli show "My Server" --format json          # Full structured JSON (no secrets)
rustconn-cli show "My Server" --format csv           # Key-value CSV pairs
rustconn-cli show 550e8400-e29b-41d4-a716-446655440000   # By UUID
```

The JSON output includes: `id`, `name`, `host`, `port`, `protocol`, `username`, `description`, `group_id`, `group_name`, `tags`, `icon`, `is_pinned`, `created_at`, `updated_at`, `last_connected`, `password_source` (type only, not the value), `domain`, `window_mode`, `skip_port_check`, `session_recording_enabled`, `is_dynamic`, plus protocol-specific fields (`auth_method`, `key_path`, `jump_host`, `resolution`, `device`, `baud_rate`, `provider`, etc.), plus `protocol_config`.

`protocol_config` holds every protocol setting in the shape the connections file
stores it: an object tagged by `type` (`Ssh`, `Rdp`, `Vnc`, `Spice`, `Telnet`,
`ZeroTrust`, `Serial`, `Sftp`, `Kubernetes`, `Mosh`, `Web`, `WinRm`) whose other
keys are the model's field names, e.g. `view_only`, `scaling`, `clipboard_enabled`
and `encoding` for VNC, `tls_enabled`, `usb_redirection` and `shared_folders` for
SPICE, `pod`, `namespace`, `use_busybox` for Kubernetes. A key whose value is unset
is omitted. Jump hosts appear there as `jump_host_id` (the UUID); the flat
`jump_host` key gives the name. The flat keys are kept unchanged for existing
scripts. A WinRM `custom_args` list shows what the client is given, so a secret
option in a hand-edited list is not printed.

The table output ends with `Password Source` and a `Protocol Settings:` block, one
`key: value` line per setting (nested values as dotted keys, e.g.
`elevated.enabled`). The CSV output adds `password_source` and one
`protocol_config.<key>,<value>` row per setting.

```bash
rustconn-cli update "Linux VNC" --vnc-view-only false
rustconn-cli show "Linux VNC" --format json | jq .protocol_config.view_only   # false
```

When piped (non-TTY stdout), output defaults to JSON automatically.

`port` is the port the connection really uses: the URL's for a Web connection, and
none for a Zero Trust one (`null` in JSON, an empty cell in the table and CSV). The
same holds for `list` and `group show`.

### update — Update an existing connection

```bash
rustconn-cli update "Server" [--new-name "New Name"] [--host H] [--port P] [--user U] [options...]
```

```bash
rustconn-cli update "My Server" --host 192.168.1.20 --port 2222
rustconn-cli update "My Server" --new-name "Renamed Server"
rustconn-cli update "My Server" --auth-method security-key --key ~/.ssh/id_ed25519_sk
rustconn-cli update "My Server" --icon "⭐"
rustconn-cli update "My Server" --jump-host "Bastion"
rustconn-cli update "db-1" --offer-as-jump-host false
rustconn-cli update "Router" --backspace-sends backspace
rustconn-cli update "My Server" --keep-alive-interval 60 --keep-alive-count 3
rustconn-cli update "My Server" --ssh-verbose
rustconn-cli update "My Server" --mptcp
rustconn-cli update "My Server" --x11-forwarding --agent-forwarding --compression
rustconn-cli update "My Server" --local-forward 8080:localhost:80 --dynamic-forward 1080
rustconn-cli update "My Server" --proxy-command "ncat --proxy 127.0.0.1:9050 --proxy-type socks5 %h %p"
rustconn-cli update "My Server" --ssh-option StrictHostKeyChecking=no
rustconn-cli update "My Server" --tags "production,web" --group "Production"
rustconn-cli update "My Server" --add-tag critical --remove-tag staging
rustconn-cli update "Windows" --ignore-certificate
rustconn-cli update "Windows" --gateway gw.example.com --gateway-port 443
rustconn-cli update "Windows" --resolution 1920x1080 --color-depth 32
rustconn-cli update "Windows" --audio-mode remote --printer
rustconn-cli update "Windows" --shared-folder docs:/home/user/Documents
rustconn-cli update "Windows" --remote-app-program "||calc" --remote-app-name "Calculator"
rustconn-cli update "Desktop" --vnc-performance speed --vnc-compression 9 --vnc-view-only
rustconn-cli update "Desktop" --vnc-client-mode external --vnc-custom-arg "-FullScreen"
rustconn-cli update "VM" --spice-tls --spice-ca-cert /etc/pki/ca.pem --spice-usb-redirection
rustconn-cli update "VM" --spice-image-compression glz --spice-shared-folder share:/mnt/data
rustconn-cli update "Mobile" --mosh-port-range 60000:60010 --mosh-predict always
rustconn-cli update "Mobile" --mosh-server-binary /usr/local/bin/mosh-server
rustconn-cli update "Router" --serial-data-bits 7 --serial-parity even --serial-flow-control hardware
```

All flags from `add` are available (except `--protocol`), plus:
- `--new-name` to rename. `--name` is `add`'s flag for the new connection's own
  name and is not accepted here; the error points at `--new-name`
- `--add-tag` / `--remove-tag` for incremental tag editing
- `--skip-port-check=false` to clear the flag
- `--kdbx-path ""` to clear the connection's own KeePass database, so it inherits its group's or the global one again

On `update` every on/off setting takes an optional value, `--flag [<BOOL>]`, so it
can be turned off as well as on. The bare flag means `true`, as on `add`;
`--flag false` (or `--flag=false`) is the opposite. A flag whose name says *no* or
*disable* keeps its meaning: `--vnc-no-scaling false` turns scaling back on,
`--disable-nla false` turns NLA back on. The switches:

- SSH/SFTP: `--ssh-verbose`, `--x11-forwarding`, `--agent-forwarding`, `--compression`, `--mptcp`, `--elevated-enabled` (keeps the patterns and delay when off)
- RDP: `--ignore-certificate`, `--disable-nla`, `--kerberos`, `--rdp-dynamic-resolution`, `--rdp-smart-sizing`, `--rdp-view-only`, `--printer`, `--mptcp`, `--audio-redirect` (`false` sets the audio mode to `none` when it was `local`; a `remote` mode is left alone)
- VNC: `--ignore-certificate`, `--vnc-view-only`, `--vnc-no-scaling`, `--vnc-no-clipboard`, `--vnc-toolbar`, `--mptcp`
- SPICE: `--spice-tls`, `--spice-skip-cert-verify`, `--spice-usb-redirection`, `--spice-no-clipboard`
- Web: `--javascript`, `--accept-invalid-certs`, `--web-toolbar`, `--private-mode`
- WinRM: `--winrm-ssl`, `--winrm-accept-invalid-certs`
- Kubernetes: `--busybox` (`false` goes back to exec into the stored pod)
- Any protocol: `--skip-port-check`, `--postpend-enabled` (keeps the command when off)

`--vnc-toolbar`, `--web-toolbar` and `--javascript` are the exception to "bare
means `true`": bare, they turn the feature *off*, as they always have.

Put the connection name before the switches, or use the `=` form: an optional
value takes the next word, so `update --vnc-view-only "Linux VNC"` reads
`Linux VNC` as the value and fails.

`update`-only flags:

| Flag | Description |
|------|-------------|
| `--postpend-command` | Output filter: pipe terminal output through this command (`chromaterm`, `ccze`, `pv`). An empty string removes the filter. Terminal protocols only |
| `--postpend-arg` | One argument for the output filter; repeatable. Replaces the whole argument list |
| `--elevated-prompt` | An anchored regex matching a privilege-escalation prompt; repeatable. Replaces the built-in set. SSH only |
| `--elevated-delay` | Milliseconds to wait after an escalation prompt before answering (0–5000). SSH only |

```bash
# Output filter: colourise a session through ChromaTerm
rustconn-cli update "My Server" --postpend-command chromaterm \
    --postpend-arg --config --postpend-arg ~/.chromaterm.yml
rustconn-cli update "My Server" --postpend-enabled false
rustconn-cli update "My Server" --postpend-command ""

# Answer sudo prompts with the connection password
rustconn-cli update "My Server" --elevated-enabled
rustconn-cli update "Switch" --elevated-enabled \
    --elevated-prompt '^Enable [Pp]assword:\s*$' --elevated-delay 500
```

A custom `--elevated-prompt` replaces the built-in patterns and gives up their
anchoring. Anchor yours with `^` and `$` too: an unanchored `Password:` also matches
OpenSSH's own `user@host's password:`, and behind a jump host that prompt can be the
bastion's.

Only specified fields are changed; unspecified fields remain unchanged.

### delete — Delete a connection

```bash
rustconn-cli delete "Server" [--force]
```

```bash
rustconn-cli delete "My Server"              # Prompts for confirmation
rustconn-cli delete "My Server" --force      # Skip confirmation
```

In non-interactive mode (piped stdin) without `--force`, the command aborts
and deletes nothing — the safe default for scripts. Pass `--force` to delete
unattended.

### duplicate — Duplicate a connection

```bash
rustconn-cli duplicate "Server" [--new-name|--name "Server Copy"]
```

```bash
rustconn-cli duplicate "My Server"                          # Creates "My Server (copy)"
rustconn-cli duplicate "My Server" --new-name "Staging"     # Custom name
rustconn-cli duplicate "My Server" --name "Staging"         # Same, as with add
```

The duplicate gets a new UUID, fresh timestamps, and no `last_connected` value.

To create several copies at once, give a number range. Quote it so the shell leaves the brackets alone:

```bash
rustconn-cli duplicate "host01" --range 'host[02-10]'                                # host02 … host10
rustconn-cli duplicate "host1" --range 'host[2-10]'                                  # host2 … host10
rustconn-cli duplicate "web01" --range 'web[02-10]' --host-range '10.0.0.[2-10]'     # explicit addresses
```

The width of the first number sets the zero padding. `--host-range` is optional when the source's host contains its name (`host01.example.com` becomes `host02.example.com`), and otherwise required. It must cover the same count as `--range`. A range can create up to 256 connections, and names that already exist are skipped. Unlike the GUI, the CLI does not copy a password stored in a vault to the new connections.

### run-script — Run a local script on SSH or WinRM connections

```bash
rustconn-cli run-script ./check.sh --on web1 --on web2       # Named connections
rustconn-cli run-script ./check.sh --group Production --yes  # A group and its subgroups
rustconn-cli run-script ./patch.sh --group DB --parallel 2 --timeout 1800
rustconn-cli run-script ./check.sh --on private-vm --yes --accept-new-host-keys   # First run through a bastion
```

| Option | Default | Description |
|--------|---------|-------------|
| `--on` | — | Connection name or UUID (repeatable) |
| `--group` | — | Group name or UUID, including subgroups (repeatable) |
| `--parallel` | 8 | Hosts at once (1–64) |
| `--timeout` | 600 | Time limit per host, in seconds |
| `--yes`, `-y` | — | Skip the confirmation; required when stdin is not a terminal. When some of the hosts are Production (by their own [environment label](USER_GUIDE.md#environment-labels) or their group's), the prompt names them; `--yes` is the explicit way past it |
| `--same-password` | — | Ask once and use that password for every connection set to ask at connect. An answer belongs to the connection, so a host that is also another host's jump host uses it there too; a jump host that is not itself a target is asked on its own |
| `--accept-new-host-keys` | — | Record a host key seen for the first time instead of refusing it (`StrictHostKeyChecking=accept-new`), on the target and on every jump host RustConn routes through its own `ProxyCommand` or WinRM tunnel. A changed key is still refused. Off by default |
| `--format`, `-f` | text | `json` prints one JSON document at the end, in place of the hosts' output lines (below). `table` is the default text output; `csv` is refused |

**`--format json`.** The hosts' output lines are not printed; one document goes to stdout when every host has finished (progress, warnings and the closing count still go to stderr, and `--quiet` still silences them). The text output and the exit status are the same as without `--format`. Shape:

```json
{
  "hosts": [
    {
      "name": "web1",
      "outcome": "script_failed",
      "exit_code": 3,
      "timed_out": false,
      "stdout": "line 1\nline 2",
      "stderr": "boom",
      "output_truncated": false,
      "error": null
    }
  ],
  "succeeded": 0,
  "total": 1,
  "left_out": 0
}
```

`exit_code` is the script's own exit status: `0` on success, `null` when it never ran to an exit (connection failed, timed out, cancelled, not started, or killed by a signal). `outcome` is one of `succeeded`, `script_failed`, `step_failed`, `connection_failed`, `timed_out`, `cancelled`, `not_started`. `timed_out` is `true` when the host exceeded `--timeout`. `stdout` and `stderr` are the lines RustConn read joined with `\n`, control characters removed; `stderr` also holds `ssh`'s own messages, such as a refused host key. `output_truncated` is `true` when the host passed 4 MiB of output and the rest was dropped. `error` says why a host's client could not start (`null` otherwise). `total` counts the hosts left out too (`left_out`). They are listed in `hosts` after the hosts that ran, with `outcome` `left_out` (a host that asks for a variable at connect) or `refused` (a host or user name starting with a dash) and `exit_code` `null`.

Output is prefixed with `[connection name]`. The exit status is non-zero unless the script succeeded on every host. A `.ps1` file runs in PowerShell on WinRM connections (needs the `pywinrm` Python library); any other file runs with bash on SSH connections. A `.rsc` session script is refused: it waits for prompts and asks questions, which needs the GUI's per-host sessions; run it from **Run Local Script** instead. Saved passwords are read from the configured secret backend (the system keyring needs a build with `secret-management`), for the hosts and their jump hosts. A host whose key is not in `known_hosts` is refused (`StrictHostKeyChecking=yes`) unless `--accept-new-host-keys` is given; the refusal prints a hint naming that option. So is every jump host of an SSH host: RustConn reaches it through its own `ProxyCommand`, which refuses an unknown key too. A WinRM host is reached through an `ssh -L` tunnel to its nearest jump host, which gets `StrictHostKeyChecking=yes` as well. The jump hosts past that one go through `-J` and follow your ssh configuration, unless the tunnel sends the nearest jump host's password: then they go through RustConn's own `ProxyCommand`, which keeps that password from them and refuses an unknown key. A jump host with no key of its own still offers `~/.ssh/id_*` and the agent's keys there, unless a password is sent along the route. In the CLI, three cases go through `-J` instead and follow your ssh configuration: a chain of several jump hosts whose first one has an SSH key of its own (set on it or its group) and that sends no password and uses no PKCS#11 provider, because `-J` is the only way to carry that key past the first jump host; a jump host address RustConn cannot pass to a shell safely, that is anything but letters, digits and `.-_:@[]`, such as a comma-separated chain in a ProxyJump or SSH Proxy Jump field (the CLI then sends no password along that route); and the jump hosts past the first of a WinRM tunnel that sends no password. The GUI can put such an address into a `ProxyCommand` of its own instead; [Run Local Script](USER_GUIDE.md#run-local-script) in the user guide says when. Connections set to ask at connect are each asked once, unless `--same-password` asks a single time for all of them; an empty answer sends no password, so that host uses its keys. With no terminal they use their keys. Global variables in a host or user name (`${name}`) are filled in; one set to ask at connect (`@ask:`) leaves that host out with a warning, since run-script cannot ask for it, and that host counts as not succeeded. A secret variable is not read from the secret backend, so one whose value is not in the configuration file counts as undefined. `--quiet` leaves out the progress lines (connections left out, hosts that succeeded, the closing count) and keeps the script's own output, hosts that did not succeed, warnings and prompts.


### run-command — Run one command on one SSH connection

```bash
rustconn-cli run-command web1 --yes -- uptime -p
rustconn-cli run-command web1 --yes --format json -- 'df -h /; free -m'
rustconn-cli run-command router1 --yes --accept-new-host-keys -- hostname
```

A non-interactive way for a script or a wrapper to run one command on one host, without writing a script file. It is [`run-script`](#run-script--run-a-local-script-on-ssh-or-winrm-connections) for a one-line bash script, and it takes its rules from it, not around it: the host key must already be in `known_hosts` unless `--accept-new-host-keys` is given, the same ssh options and jump hosts apply, a saved password is read from the configured secret backend and handed to `ssh` through the askpass helper exactly as `run-script` does, and without a terminal `--yes` is required (otherwise the command is refused, exit `1`, or `4` with `--detailed-exit-codes`). Only SSH connections qualify; a name that is not an SSH connection gives an error.

| Argument or option | Default | Description |
|--------------------|---------|-------------|
| `NAME\|UUID` | required | The connection |
| `-- COMMAND...` | required | The command; the words are joined with spaces and run by bash on the host, as `ssh host command` does, so quote what the host's shell must see as one word |
| `--timeout` | 600 | Time limit, in seconds |
| `--yes`, `-y` | — | Skip the confirmation; required when stdin is not a terminal |
| `--accept-new-host-keys` | — | As in `run-script` |
| `--format`, `-f` | text | `json` prints the `run-script` JSON document (one entry in `hosts`) |

Output and exit status are `run-script`'s: lines prefixed with `[connection name]`, exit `0` when the command exited with status 0 and `2` (`5` with `--detailed-exit-codes`) when it did not. The command's own exit status is `hosts[0].exit_code` in the JSON. The command is not stored anywhere by RustConn; it appears in the confirmation prompt and in the process list of the machine for the time `ssh` runs.

### diagnose — Find out why a connection does not work

```bash
rustconn-cli diagnose "Server" [--timeout 10] [--detailed] [-f table|json]
```

`test` is the quick probe: one line per connection, fit for a batch. `diagnose` takes one connection through five steps and says which one breaks and what to do about it:

1. **Configuration**: host and port, whether the host uses a variable, the jump hosts and where they are set (the connection or inherited), and settings that put the route out of reach of a probe (ProxyCommand, RD Gateway, SOCKS).
2. **Required components**: the client program the protocol needs (OpenSSH, FreeRDP 3 or the embedded RDP client, a VNC viewer, a browser, `kubectl`, the AWS CLI) and how to install it for the way RustConn was installed.
3. **Credentials**: where the credentials come from, without reading them. A vault is asked whether it is reachable and has an entry; a credential script is never run. The command line cannot tell whether the application has unlocked a vault, so that case is reported as a warning.
4. **Local checks**: DNS, `known_hosts`, and for SSH the key file (present, readable, not open to other users) and the agent.
5. **Route checks**: a dial to the target and the first bytes it sends (the SSH banner, the VNC `RFB` banner, a TLS handshake for an HTTPS Web connection), or the first jump host and then the target through it with `ssh -W` in batch mode, which never sends a password. Failover gateways are dialled one by one.

A failed check does not stop the run: the steps that do not depend on the network still report. A check that needs what a failed one did not give is skipped, and says so. Nothing is changed (no connection, `known_hosts`, vault or setting) and no password is read or sent. `Ctrl+C` cancels; what finished is still printed.

```bash
rustconn-cli diagnose "My Server"                  # Safe report
rustconn-cli diagnose "My Server" --detailed       # Adds host names and key file names
rustconn-cli diagnose "My Server" --format json    # The same data, structured
```

The default report is meant to be pasted into an issue: hosts appear as `target` and `jump-1`, and the report holds no user name, path or identifier. `--detailed` adds host names and key file names, still no user name, path or secret. The text is English whatever the locale.

Exit code `0` when no check failed (warnings and skipped checks do not count), `2` when one failed or the run was cancelled, `1` when the configuration could not be loaded.

### test — Test connectivity

```bash
rustconn-cli test "Server" [--timeout 10] [-f table|json|csv]
rustconn-cli test all [--timeout 10] [-f table|json|csv]
rustconn-cli test --group "Group" [--recursive] [--timeout 10] [-f table|json|csv]
```

```bash
rustconn-cli test "My Server"                # Test single connection
rustconn-cli test all                        # Test all connections
rustconn-cli test all --timeout 5            # Custom timeout (seconds, default: 10)
rustconn-cli test all --format json          # Structured JSON with pass_rate and latency
rustconn-cli test "My Server" --format csv   # CSV output
rustconn-cli test --group "Production"       # Test the connections of one group
rustconn-cli test -g "Production" -r         # ... and of all its sub-groups, the tree Connect All opens
```

`--group` (`-g`) takes the place of the connection name; give one or the other. It selects the connections the way `list --group` does: the first group whose name matches, case-insensitively, and the connections directly in it; with `--recursive` (`-r`) also those of every sub-group below it. The output, `--timeout`, `--format` and the exit codes are those of `test all`. A group that does not exist, or that has no connections to test, is an error with exit code `2`, as for an unknown connection; when the group's connections are all in sub-groups, the message suggests `--recursive`.

What `test` probes depends on the connection:

| Connection | Probe |
|------------|-------|
| SSH, RDP, VNC, SPICE, WinRM with a jump host (its own, inherited from a group or the global one) | `ssh -W host:port` to the jump host nearest the target, which opens the target. Fallback jump hosts are tried in order, as `run-script` does |
| SSH with no jump host | TCP connect, then the SSH banner exchange |
| Web | TCP connect to the host and port of the URL (`http` 80, `https` 443 unless the URL names a port) |
| Kubernetes | `kubectl get pod <pod>` with the connection's kubeconfig, context and namespace; `kubectl auth can-i create pods` in busybox mode |
| Zero Trust, AWS Session Manager | `aws ssm describe-instance-information`, which must report `PingStatus` `Online` |
| Everything else | TCP connect to host and port |

The jump host probe never sends a password. It runs `ssh` with `BatchMode=yes` and `StrictHostKeyChecking=yes`, as `run-script` treats jump hosts: it logs in with an SSH key or the agent, and refuses a host key that is not in `known_hosts`. A jump host past the nearest one goes through the same `ProxyCommand` or `-J` route `run-script` builds. A failure names the part that failed, `Jump host … unreachable` or `Target … unreachable from jump host …`, with `jump_host_status` and `target_status` in the details. The target counts as reachable once the jump host confirms the forwarded channel, which it does only after it has connected to the target; a server that waits for the client to speak first (RDP, HTTP, WinRM) therefore passes as soon as the jump host reaches it, instead of running into the timeout. `--timeout` bounds the probe itself, the jump host login included. Choosing a reachable gateway among fallback jump hosts happens before it and can take up to about twice `--timeout` for each fallback that does not answer.

A probe of a VNC server, direct or through a jump host, is a connection that ends before authentication, which TigerVNC counts toward its blacklist (`BlacklistThreshold`, 5 by default), so repeated tests can lock the client address out for a while.

A test that cannot run is **skipped**, which is neither a pass nor a failure. That happens for a serial device, a Zero Trust provider other than AWS Session Manager, a Kubernetes connection with no pod, a Web connection that browses through an SSH tunnel or a SOCKS proxy, an SSH connection routed by its own ProxyCommand or ProxyJump option, a jump host route that is not a plain `[user@]host[:port]` list, a jump host that wants a password, a passphrase, a PIN or a host key confirmation, and a missing `ssh`, `kubectl` or `aws`. The reason is printed: `SKIPPED: …` in the table, the `skipped` detail in JSON, the `skip_reason` column in CSV. When a jump host stops the test, `skip_kind` (a `details` key in JSON, the last CSV column) says which: `jump_host_needs_password` (the jump host also accepts a password or keyboard-interactive login, which a non-interactive test cannot give), `jump_host_auth_failed` (it rejected the key and offers nothing else), `jump_host_needs_passphrase` or `jump_host_key_unconfirmed`.

Output shows colored pass/fail indicators with latency measurements. When testing all connections, a summary with pass rate is printed at the end; the pass rate counts only the tests that ran. Exit code is `2` if any test fails. A skipped test does not change it, so a run where nothing failed exits `0`.

Each result has a `status` field: `ok`, `failed` or `skipped`. `success` stays for older scripts and is `true` only for `ok`, so a skipped test has `"success": false` and no `error`. JSON output for `test all` includes:

```json
{
  "total": 5,
  "passed": 3,
  "failed": 1,
  "skipped": 1,
  "pass_rate": 75.0,
  "results": [
    {"connection_id": "...", "connection_name": "Server", "status": "ok", "success": true, "latency_ms": 42},
    {"connection_id": "...", "connection_name": "SSM host", "status": "skipped", "success": false,
     "latency_ms": null, "error": null, "details": {"skipped": "the aws CLI is not installed"}},
    ...
  ]
}
```

CSV columns: `connection,success,latency_ms,error,status,skip_reason,skip_kind`.

When piped (non-TTY stdout), output defaults to JSON automatically.

### sftp — Open SFTP session

```bash
rustconn-cli sftp "Server" [--mc] [--cli]
```

Three modes are available:

```bash
rustconn-cli sftp "My Server"                # Open in file manager (Dolphin/Nautilus/xdg-open)
rustconn-cli sftp "My Server" --cli          # Interactive sftp CLI session
rustconn-cli sftp "My Server" --mc           # Open in Midnight Commander
```

The command automatically manages SSH agent keys before connecting. Only SSH connections are supported; other protocols return an error.

The `sftp` command itself is available in every build, including the minimal
headless one — `--cli` and `--mc` need no features. Only the default file-manager
mode (opening the SFTP location in Dolphin/Nautilus/`xdg-open`) requires the
`client-launch` feature; without it, use `--cli` or `--mc`.

### export — Export connections

```bash
rustconn-cli export -f <format> -o <path> [--group <NAME|UUID>] [--tag <TAG>] [--csv-delimiter <delim>] [--csv-fields <fields>]
```

```bash
rustconn-cli export -f native -o backup.rcn
rustconn-cli export -f ansible -o inventory.yml
rustconn-cli export -f ssh-config -o config
rustconn-cli export -f remmina -o ~/remmina-export/
rustconn-cli export -f royal-ts -o connections.rtsz
rustconn-cli export -f moba-xterm -o sessions.mxtsessions
rustconn-cli export -f asbru -o asbru.yml
rustconn-cli export -f secure-crt -o ~/securecrt-sessions/
rustconn-cli export -f rdp-file -o ~/rdp-exports/
rustconn-cli export -f csv -o connections.csv
rustconn-cli export -f csv -o connections.csv --csv-delimiter semicolon
rustconn-cli export -f csv -o connections.csv --csv-fields "name,host,port,protocol"
rustconn-cli export -f ssh-config -o prod.conf --group Production   # A group and its subgroups
rustconn-cli export -f ansible -o db.yml --tag db                   # Connections tagged db
```

`--group` selects the connections in a group and its subgroups, `--tag` those with
a tag (case-insensitive); both together select connections that match both. A
selection that matches nothing is an error, so the output file is not replaced by
an empty export. Groups, templates and the other data of a `native` archive are
exported whole.

A format that cannot hold some connections skips them and prints one line,
`Skipped N connection(s) not supported by <format>`; `-v` lists them one by one.

| Format | Description |
|--------|-------------|
| `native` | RustConn native format (`.rcn`) — preserves all fields |
| `ansible` | Ansible inventory (YAML) |
| `ssh-config` | OpenSSH config format |
| `remmina` | Remmina `.remmina` files |
| `asbru` | Asbru-CM YAML |
| `royal-ts` | Royal TS XML document (`.rtsz`) — SSH, RDP and VNC; other protocols are skipped |
| `moba-xterm` | MobaXterm sessions (`.mxtsessions`) — exports SSH, SFTP, RDP, VNC, Telnet, Serial, MOSH and Web (as a Browser session); SPICE, Zero Trust and Kubernetes are skipped |
| `secure-crt` | SecureCRT session format (`.ini` directory) |
| `rdp-file` | Microsoft Remote Desktop files (`.rdp` directory, one file per connection) — RDP connections only, everything else is skipped |
| `csv` | CSV format (`.csv`) |

**CSV options** (only valid with `--format csv`):

| Flag | Description |
|------|-------------|
| `--csv-delimiter` | Delimiter: `comma` (default), `semicolon`, `tab` |
| `--csv-fields` | Comma-separated list of fields to include |

### import — Import connections

```bash
rustconn-cli import -f <format> [<file>] [--auto] [--update] [--dry-run]
```

```bash
rustconn-cli import -f ssh-config ~/.ssh/config
rustconn-cli import -f remmina ~/remmina/
rustconn-cli import -f native backup.rcn
rustconn-cli import -f ansible inventory.yml
rustconn-cli import -f royal-ts connections.rtsz
rustconn-cli import -f moba-xterm sessions.mxtsessions
rustconn-cli import -f rdp session.rdp
rustconn-cli import -f virt-viewer vm.vv
rustconn-cli import -f libvirt domain.xml
rustconn-cli import -f secure-crt ~/securecrt-sessions/
rustconn-cli import -f csv connections.csv
rustconn-cli import -f putty sessions.reg          # PuTTY / KiTTY Registry export
rustconn-cli import -f mremoteng confCons.xml
rustconn-cli import -f ssh-config --auto             # Auto-detect sources
rustconn-cli import -f ssh-config --dry-run file     # Preview without saving
rustconn-cli import -f native --update --dry-run backup.rcn  # List the updates
```

| Flag | Description |
|------|-------------|
| `--auto` | Auto-detect available import sources (Asbru-CM, Remmina, SSH config) and import all found |
| `--update` | Also update the saved connections that the import holds; see below for what it leaves alone |
| `--dry-run` | Show what would be imported without saving changes |

`--update` changes a saved connection only if the import holds an exact duplicate: the same name, host, port, protocol and user, as on the **Review Import** page. It prints every change, `before → after`, with or without `--dry-run`. Passwords and tokens in client arguments are masked, and commands and SSH options are not shown: such a change reads `changed, value hidden`. Before it changes anything, it keeps a copy of `connections.toml` next to it as `connections.toml.pre-import-update.bak` (an older copy is kept as it is), and `--dry-run` lists the changes without saving.

- **Updated:** the protocol settings, a jump host included, and the description. A setting that the import leaves out, or that is at its default there, replaces nothing. Tags are added to the saved ones.
- **Not updated, only listed:** a connection with only the name or only the address in common. So **a server whose address, port or user changed is not updated**. If its name and address are the same as a saved one, the imported entry is skipped as a duplicate, as without `--update`; otherwise it is added. Also a connection whose address is part of the protocol settings (Zero Trust, Kubernetes, Serial), and one that a dynamic folder or Group Sync supplies.
- **Never changed:** the name, group, user names, stored password and where it is stored, environment, variables, tasks, automation, and everything else. Saved groups and snippets are not changed either.

An entry that fails validation (no name or host, port 0, a jump host missing from the import, a group with no name, a snippet with no name or command) is still imported unchanged and printed as a warning. The warnings carry no host, user or password.

The `--auto` flag scans default locations (`~/.config/asbru/` and the older `~/.config/pac/`, `~/.local/share/remmina/`, `~/.ssh/config` and `~/.ssh/config.d/`) and imports from all detected sources. `-f` is still required with `--auto`, but its value is not used. Duplicates (same name + host) are skipped, with or without `--auto`, unless `--update` updates them.

Imported groups are merged into the saved ones, with or without `--auto`. An imported group becomes the saved group with the same id (a native export imported again) or, failing that, the saved group with the same name under the same parent: two top-level groups match by name, two subgroups only inside the same group, so the SecureCRT folders `SiteA/Routers` and `SiteB/Routers` stay two groups. Any other group is added; `New groups added` counts only these. A matched group is not changed, and its settings apply to the imported connections placed in it as to its other members: an imported connection with no jump host of its own goes through the group's jump host unless its **Network Mode** is *Direct* (see [Network Mode and Where a Jump Host Comes From](USER_GUIDE.md#network-mode-and-where-a-jump-host-comes-from) and [SSH Key Inheritance](USER_GUIDE.md#ssh-key-inheritance)). The summary lists, under `Saved groups that received imported connections`, each saved group that imported connections went to, by its path and with how many it received. A connection placed in a group that the import added inside a saved group counts for that saved group, since it inherits from it too. `--dry-run` prints the same list and saves nothing, so you can see which saved groups, and so which jump hosts, the sessions of a file would join before you import it.

Before 0.27.0, `rustconn-cli import` skipped an imported group whenever a group with the same name was already saved or imported, wherever it was. The connections of a skipped group then show as ungrouped and its subgroups as top-level groups, and importing the same file again does not repair this: the connections are skipped as duplicates, and the missing groups are added empty. Delete the groups and connections of the old import, then import the file again.

Additional import formats: `rdp` (Microsoft RDP files), `rdm` (Remote Desktop Manager), `virt-viewer` (`.vv` files), `libvirt` (GNOME Boxes / virsh XML), `secure-crt` (SecureCRT `.ini` session directory), `putty` (PuTTY / KiTTY sessions exported from the Windows Registry as `.reg`), `mremoteng` (mRemoteNG `confCons.xml`; a fully encrypted file is refused with an error), `asbru` (an Asbru-CM YAML file). Saved passwords that a file carries (Ásbrú-CM, whose passwords are decrypted, a Remote Desktop Manager export with credentials, `.vv` and libvirt files) go to the configured secret backend, as in the GUI, and the connections read them from there (password source Vault); the summary says how many were stored, and `--dry-run` how many would be. Each password goes to the backend of the connection's backend profile (its own, or its group's), as `secret set` does; a profile that rustconn-cli cannot open gets no password, with a warning. A password the backend refuses is printed as a warning and its connection asks for one on connect. Nor does an import replace a stored password: a connection whose vault key already belongs to a saved connection or to one earlier in the import (a re-imported connection whose host changed keys like the saved one with the same name and group; on backends other than the keyring and KeePass the name alone is the key) gets no password stored, asks for one on connect, and a warning names both connections. The connections are saved before any password is stored. A build without the `secret-management` feature has no backend to store into: it says how many passwords it left out, and those connections ask for theirs. Exports never contain a password.

MobaXterm import maps SSH, SFTP, RDP, VNC, Telnet, Serial, MOSH and Browser (→ Web) session types. Rsh/Rlogin is imported as Telnet, and FTP as SFTP (RustConn has no FTP client, so check the port — SFTP uses 22 — and credentials before connecting). Session types with no RustConn equivalent (XDMCP, file browser, local shell, AWS S3, WSL) are reported as skipped. A Serial session keeps its baud rate and framing but carries the Windows COM port name verbatim, so retarget it to a `/dev/tty*` path before connecting.

> Session sharing, the TFTP server, the remote file editor and script recording act on a live terminal and are GUI-only. `rustconn-cli` has no equivalent.

### wol — Wake-on-LAN

```bash
rustconn-cli wol "Server"
rustconn-cli wol AA:BB:CC:DD:EE:FF
```

```bash
rustconn-cli wol AA:BB:CC:DD:EE:FF                                  # Direct MAC address
rustconn-cli wol "Server Name"                                       # Uses MAC from connection config
rustconn-cli wol AA:BB:CC:DD:EE:FF --broadcast 192.168.1.255 --port 9
```

Three packets are sent with retry. Default broadcast address is `255.255.255.255`, default port is `9`.

### sync — Sync from external inventory

```bash
rustconn-cli sync inventory <file> --source <name> [--remove-stale] [--dry-run]
```

Synchronize connections from an external inventory source (JSON or YAML). Useful for keeping RustConn in sync with a CMDB, NetBox, or Ansible inventory.

```bash
rustconn-cli sync inventory inventory.json --source netbox
rustconn-cli sync inventory inventory.yml --source ansible --remove-stale
rustconn-cli sync inventory inventory.json --source netbox --dry-run
```

| Flag | Description |
|------|-------------|
| `--source` | Source identifier for tagging synced connections (required) |
| `--remove-stale` | Remove connections from this source that are no longer in the inventory |
| `--dry-run` | Show what would change without saving |

The sync report shows added, updated, removed, and skipped counts.

### sync — Cloud Sync operations

Manage Cloud Sync: export Master groups, import from cloud, check sync status.

| Subcommand | Description |
|------------|-------------|
| `sync status` | Show sync directory, device name, and per-group sync status |
| `sync list` | List all synced groups with mode (Master/Import) and last sync time |
| `sync export <group>` | Export a Master group to its sync file |
| `sync import <file>` | Import a `.rcn` sync file as an Import group |
| `sync now` | Export all Master groups and import all Import groups |
| `sync inventory <file>` | Sync from an external inventory source — see [sync — Sync from external inventory](#sync--sync-from-external-inventory) above |

```bash
rustconn-cli sync status
rustconn-cli sync list
rustconn-cli sync list --format json
rustconn-cli sync export "Production Servers"
rustconn-cli sync import ~/CloudSync/rustconn/qa-servers.rcn
rustconn-cli sync now
```

### snippet — Manage command snippets

Snippets are reusable command templates with variable substitution. Variables use `${var}` syntax.

| Subcommand | Description |
|------------|-------------|
| `snippet list` | List all snippets (`--format`, `--category`, `--tag`) |
| `snippet show <name>` | Show snippet details and variables |
| `snippet add` | Create a snippet (`--name`, `--command`, `--description`, `--category`, `--tags`, `--confirm`) |
| `snippet edit <name>` | Edit a snippet (`--new-name`, `--command`, `--description`, `--category`, `--tags`, `--confirm [<bool>]`) |
| `snippet delete <name>` | Delete a snippet |
| `snippet run <name>` | Execute with variable substitution (`--var key=value`, `--execute`, `--force`). `--var` has no short form: `-v` is `--verbose` |

```bash
rustconn-cli snippet list
rustconn-cli snippet list --category deploy --tag production
rustconn-cli snippet add --name "Restart" --command "sudo systemctl restart \${service}"
rustconn-cli snippet edit "Restart" --command "sudo systemctl restart \${service} --no-block"
rustconn-cli snippet run "Restart" --var service=nginx             # Preview only
rustconn-cli snippet run "Restart" --var service=nginx --execute   # Actually run
rustconn-cli snippet delete "Old Snippet"
```

The `run` subcommand without `--execute` only prints the expanded command (safe preview). With `--execute`, it runs the command via `sh -c`.

Variable values come from `--var name=value` and from each variable's default in the snippet; a variable with neither is an error naming what is missing. Global Variables are **not** resolved here — that is a GUI feature, because a global variable may be backed by the vault and the CLI has no session to unlock it with. A `${NAME}` the CLI cannot fill is left in the command text, so under `--execute` the shell expands it from the environment, usually to nothing.

**Confirmation flag.** `--confirm` on `add` marks a snippet as needing a second confirmation before it runs. On `edit` the value is optional: `--confirm` turns it on, `--confirm false` turns it off, and omitting the flag leaves the current setting alone. The GUI shows a dialog with the expanded command; the CLI prompts on stderr.

```bash
rustconn-cli snippet add --name "Wipe" --command "mkfs.ext4 /dev/sdb" --confirm
rustconn-cli snippet edit "Wipe" --confirm false          # stop asking
rustconn-cli snippet run "Wipe" --execute                 # prompts [y/N]
rustconn-cli snippet run "Wipe" --execute --force         # no prompt
```

With no terminal on stdin and no `--force`, `snippet run --execute` exits with an error instead of running the command — a snippet marked for confirmation is never executed unattended by default. `snippet show` reports the flag when it is set.

### group — Manage connection groups

| Subcommand | Description |
|------------|-------------|
| `group list` | List all groups (`--format`) |
| `group show <name>` | Show group details, child groups, and connections (`--format`) |
| `group create` | Create a group (`--name`, `--parent`, `--description`, `--icon`, `--offer-as-jump-host`) |
| `group edit <name>` | Edit group properties (`--new-name`, `--parent`, `--description`, `--icon`, `--ssh-key-path`, `--ssh-auth-method`, `--ssh-proxy-jump`, `--ssh-agent-socket`, `--offer-as-jump-host`, `--kdbx-path`, `--add-expect-rule`, `--clear-expect-rules`, `--add-post-login-script`, `--clear-post-login-scripts`, `--username-prompt`, `--password-prompt`). Passing an empty value to `--ssh-proxy-jump` or `--ssh-agent-socket` clears the setting. |
| `group delete <name>` | Delete a group (`--cascade`, `--force`); see below |
| `group add-connection` | Add connection to group (`-g group -c connection`) |
| `group remove-connection` | Remove connection from group (`-g group -c connection`) |

```bash
rustconn-cli group list
rustconn-cli group show "Production"                     # Table view
rustconn-cli group show "Production" --format json       # JSON with child groups and connections
rustconn-cli group create --name "Staging"
rustconn-cli group create --name "EU" --parent "Production" --icon "🇪🇺"
rustconn-cli group edit "Staging" --new-name "Staging EU" --icon "🇪🇺" --parent "Production"
rustconn-cli group edit "Production" --ssh-auth-method publickey --ssh-key-path ~/.ssh/id_ed25519
rustconn-cli group edit "Production" --add-expect-rule '{"pattern":"\\[sudo\\] password for \\w+:","response":"${password}\\n","priority":10}'
rustconn-cli group edit "Production" --add-post-login-script "cd /app" --add-post-login-script "source .env"
rustconn-cli group edit "Production" --clear-expect-rules --clear-post-login-scripts
# Automatic-login prompt wording for a folder of identical devices (issue #254).
# Inherited by every connection in the group; pass "" to clear a field.
rustconn-cli group edit "Huawei OLT" --username-prompt ">>User name:" --password-prompt ">>User password:"
# Jump Host pickers (issue #465): true, false or inherit. The nearest group that
# sets it decides; a connection's own --offer-as-jump-host false still hides it.
rustconn-cli group edit "Production" --offer-as-jump-host false
rustconn-cli group edit "Bastions" --offer-as-jump-host true
rustconn-cli group add-connection -g "Production" -c "Web-01"
rustconn-cli group remove-connection -g "Production" -c "Web-01"
rustconn-cli group delete "Old Group"
rustconn-cli group delete "Old Group" --cascade           # Asks, then trashes the whole tree
rustconn-cli group delete "Old Group" --cascade --force   # No prompt, for scripts
```

Groups support hierarchical nesting via `--parent`.

`group delete <name>` moves the group to the trash. Its connections stay and become ungrouped, and its child groups move up to the group's parent (to the top level when it has none). With `--cascade` the group, every group beneath it and every connection in those groups go to the trash. The command first prints how many sub-groups and connections that is and asks for confirmation; `--force` skips the question. Without a terminal and without `--force`, `--cascade` refuses with an error and deletes nothing. `--force` is accepted only together with `--cascade`.

When Simple Sync is on, `delete`, `group delete` and `group delete --cascade` also record Simple Sync tombstones (the group, and with `--cascade` its sub-groups and removed connections), so the deletion reaches the other devices. A tombstone that cannot be written prints a warning and the delete stays.

### template — Manage connection templates

Templates define reusable connection presets.

| Subcommand | Description |
|------------|-------------|
| `template list` | List all templates (`--format`, `--protocol`) |
| `template show <name>` | Show template details |
| `template create` | Create a template (`--name`, `--protocol`, `--host`, `--port`, `--user`, `--description`) |
| `template edit <name>` | Edit a template (`--new-name`, `--host`, `--port`, `--user`, `--description`) |
| `template delete <name>` | Delete a template |
| `template apply <template>` | Create connection from template (`--name`, `--host`, `--port`, `--user`) |

```bash
rustconn-cli template list
rustconn-cli template create --name "SSH Bastion" --protocol ssh --port 2222 --user ops
rustconn-cli template edit "SSH Bastion" --port 2200 --user admin
rustconn-cli template apply "SSH Bastion" --name "Prod Bastion" --host bastion.example.com
rustconn-cli template delete "Old Template"
```

### cluster — Manage connection clusters

Clusters group connections for broadcast command execution (send the same input to all sessions simultaneously).

| Subcommand | Description |
|------------|-------------|
| `cluster list` | List all clusters (`--format`); the table and CSV count resolved members — explicit plus auto-membership matches |
| `cluster show <name>` | Show cluster, its auto-membership pattern and its resolved connections; pattern matches are marked `(auto)` |
| `cluster create` | Create a cluster (`--name`, `--connections`; `--broadcast` is a hidden no-op since 0.14.8) |
| `cluster edit <name>` | Edit a cluster (`--new-name`; `--broadcast` is a hidden no-op since 0.14.8) |
| `cluster delete <name>` | Delete a cluster |
| `cluster add-connection` | Add connection (`-C cluster -c connection`) |
| `cluster remove-connection` | Remove connection (`-C cluster -c connection`) |

```bash
rustconn-cli cluster list
rustconn-cli cluster create --name "DB Cluster"
rustconn-cli cluster create --name "Mixed" --connections "DB-01,DB-02,Web-01"
rustconn-cli cluster edit "DB Cluster" --new-name "Database Cluster"
rustconn-cli cluster add-connection -C "DB Cluster" -c "DB-01"
rustconn-cli cluster delete "Old Cluster"
```

### var — Manage global variables

Global variables can be referenced in snippets and connection templates. Secret variables are masked in output.

| Subcommand | Description |
|------------|-------------|
| `var list` | List all variables (`--format`) |
| `var show <name>` | Show variable value |
| `var set <name> <value>` | Set a variable (`--secret`, `--description`). The value is a command-line argument, so a password set here is visible to other local processes and kept in your shell history; set secret values in the GUI (Menu → Tools → Variables) instead |
| `var delete <name>` | Delete a variable (leaves a Simple Sync tombstone when Simple Sync is on, as does `var set --secret` for the plain copy) |

```bash
rustconn-cli var list
rustconn-cli var set my_var "my_value"
rustconn-cli var set api_host "api.example.com"                  # Secret values: Menu → Tools → Variables
rustconn-cli var set deploy_env "staging" --description "Current deploy target"
rustconn-cli var delete "my_var"
```

### secret — Manage secret backends

Available only when `rustconn-cli` is built with `--features secret-management`
or `--features full`.

Manage credentials stored in secret backends (system keyring, KeePass, Bitwarden, 1Password, Passbolt, Pass, Proton Pass, encrypted file, portable encrypted file).

| Subcommand | Description |
|------------|-------------|
| `secret status` | Show available backends and their configuration status |
| `secret get <connection>` | Retrieve credentials (`--backend`) |
| `secret set <connection>` | Store credentials (`--user`, `--password`, `--password-stdin`, `--backend`) |
| `secret delete <connection>` | Delete credentials (`--backend`) |
| `secret verify-keepass` | Verify KeePass database (`--database`, `--key-file`, `--yubikey`) |

```bash
rustconn-cli secret status
rustconn-cli secret get "My Server" --backend keepass
rustconn-cli secret set "My Server" --user admin --backend keyring          # Interactive password prompt
echo "s3cret" | rustconn-cli secret set "My Server" --user admin --password-stdin
rustconn-cli secret delete "My Server"
rustconn-cli secret get "My Server" --backend proton-pass                   # needs a prior `pass-cli login`
rustconn-cli secret verify-keepass --database ~/vault.kdbx
rustconn-cli secret verify-keepass --database ~/vault.kdbx --yubikey 2       # YubiKey Challenge-Response slot (or 2:serial)
```

> **`secret set` marks the connection vault-backed.** When the connection's
> password source is still the default `None`, storing a secret promotes it to
> `Vault` so a later connect actually reads the backend. A source you set
> deliberately (`Prompt`, `Variable`, `Inherit`, `Script`) is left unchanged. So
> `rustconn-cli add` followed by `secret set` produces a connection that resolves
> its own credential, with no extra step.

> **KeePass uses the connection's own database.** With the KeePass backend,
> `secret get/set/delete` open the `.kdbx` the connection resolves to: its own
> `--kdbx-path`, else the nearest group's (`group edit --kdbx-path`), else the
> global database from Settings → Secrets — the order the GUI uses. The
> database's password, key file and YubiKey slot are the global ones from
> Settings. `secret get` and `secret set` print which file they used.
>
> ```bash
> rustconn-cli add -n web -H web.example.com -u admin --kdbx-path ~/work.kdbx
> echo "s3cret" | rustconn-cli secret set web --password-stdin   # stored in ~/work.kdbx
> rustconn-cli group edit Production --kdbx-path ~/prod.kdbx     # inherited by the group's connections
> ```

> **A connection's backend profile is used.** When a connection, or a group
> above it, picks a backend profile (**Use a different backend** in its dialog),
> `secret get/set/delete`, `add --password-stdin`, `run-script` and the clean-up
> after `delete` use that profile, not the default backend. rustconn-cli opens
> profiles of type KeePass, system keyring, encrypted file and `pass`; for a
> Bitwarden, 1Password, Passbolt, Proton Pass or portable-file profile it stops
> with an error naming the profile, since those need a session only RustConn
> asks for. A profile that is not set up on this computer (removed, or chosen
> on another one) is replaced by the default backend, with a warning, for a
> read, a write and a delete alike, as in RustConn. `show` and `group show` print the
> profile a connection or group picks, and `--format json` adds it as
> `secret_backend`. Renaming or moving a connection in the CLI leaves a
> password kept in a profile at its old path if the address changes. The CLI warns for
> affected connections and groups. Move the entry manually in the vault, or save the
> password again under the new path. A native export (`.rcn`) leaves the
> choice out; importing a file that has one keeps it.

> **A chosen vault entry is left to RustConn.** A connection set to read its
> password from an existing vault entry (**Use an existing vault entry** in its
> dialog) is refused by `secret get` and `secret set` with an error naming the
> entry, and `run-script` goes on without its password, since rustconn-cli does
> not read those entries. `show` prints the entry, and `--format json` adds it
> as `vault_entry`.

> **`secret get` honours "Search from vault root".** When that option is on in
> Settings → Secrets for the backend in use (KeePass, Bitwarden, 1Password,
> Passbolt or pass) and RustConn's own entry is missing, the command widens to a
> whole-vault search for an entry titled by the connection's name or host — the
> same fallback the GUI uses at connect — so `secret get` reports exactly what a
> connect would find. Root search widens reads only; `set` and `delete` touch
> RustConn's own entry and nothing else.

> **Keys are the GUI's.** `secret get/set/delete` address a credential under the
> key the GUI saves it under: `rustconn/<name>` for Bitwarden, 1Password,
> Passbolt, pass and the encrypted files, and
> `RustConn/<group path>/<name> (<protocol>)` for the system keyring. Before
> 0.23.17 the CLI used `<name> (<protocol>)` (and the connection UUID for
> 1Password and Passbolt); `get` still reads those keys and `delete` still
> removes them. `rustconn/<name>` carries no group or protocol, so connections
> with the same name share one credential — `set` and `delete` list the others
> they affect on stderr (KeePass entries carry the group and protocol, so they
> are not shared and no warning is printed).

Backend aliases:

| Backend | Aliases |
|---------|---------|
| System keyring (libsecret on Linux, Keychain on macOS) | `keyring`, `libsecret` |
| KeePass KDBX | `keepass`, `kdbx`, `keepassxc` |
| Bitwarden | `bitwarden`, `bw` |
| 1Password | `1password`, `onepassword`, `op` |
| Passbolt | `passbolt` |
| Pass (passwordstore.org) | `pass` |
| Proton Pass | `proton-pass`, `protonpass`, `pass-cli` |
| Encrypted file (machine-bound) | `encrypted-file`, `file` |
| Portable encrypted file | `portable`, `portable-file` |

> **Security note:** Prefer `--password-stdin` (pipe the password via stdin) or the interactive password prompt (omit both flags) over `--password`, which is deprecated because the value is visible in process listings (`/proc/cmdline`).

#### Bitwarden: unlock in the shell first

The CLI does not unlock a Bitwarden vault. Unlocking in Settings → Secrets
applies to the running GUI only, and the master password saved there is not
used by `rustconn-cli`. Every command that reads or writes a Bitwarden secret
(`secret get/set/delete`, `add --password-stdin`) passes the session key in
`BW_SESSION` to the `bw` it starts, so export it in the same shell:

```bash
export BW_SESSION="$(bw unlock --raw)"   # prompts for the master password
printf '%s\n' "$PASSWORD" | rustconn-cli add -n "Prod" -H prod.example.com -u admin --password-stdin
rustconn-cli secret get "Prod"
bw lock                                  # when done; the key stops working
```

Without it the command fails with `Bitwarden vault is locked. Please unlock
with 'bw unlock'` and nothing is stored. The key is a secret: it travels in the
child's environment, never on its command line, and is readable by the same
user and root. Do not put it in shell history or a script; `bw lock` revokes it.

#### Portable encrypted file

This backend is protected by a passphrase rather than a machine key, so the CLI
has to obtain it. It looks, in order, at the machine-local encrypted copy, the
system keyring, and finally an interactive prompt:

```bash
rustconn-cli secret get "My Server" --backend portable
# Enter passphrase for /home/you/Dropbox/credentials-portable.enc:
```

The passphrase is verified before use, so a typo reports "Incorrect passphrase"
rather than writing a second key into a file that already has one.

In a script or any shell without a terminal, and with nothing saved locally, the
command reports that it cannot ask instead of hanging. To use it unattended,
store the passphrase first via Settings ▸ Secrets ▸ **Save passphrase**.

### smart-folder — Manage smart folders

Smart folders dynamically group connections based on filter criteria.

| Subcommand | Description |
|------------|-------------|
| `smart-folder list` | List all smart folders (`--format`) |
| `smart-folder show <name>` | Show matching connections |
| `smart-folder create` | Create a smart folder (`--name`, `--icon`, `--protocol`, `--host-pattern`, `--tags`) |
| `smart-folder edit <name>` | Edit a smart folder (`--new-name`, `--icon`, `--protocol`, `--host-pattern`, `--tags`; use `"none"` to clear a filter) |
| `smart-folder delete <name>` | Delete a smart folder |

```bash
rustconn-cli smart-folder list
rustconn-cli smart-folder create --name "Production SSH" --protocol ssh --host-pattern "*.prod.*"
rustconn-cli smart-folder create --name "Tagged Web" --tags "web,frontend"
rustconn-cli smart-folder create --name "Rockets" --icon "🚀" --protocol ssh
rustconn-cli smart-folder edit "Production SSH" --host-pattern "*.production.*"
rustconn-cli smart-folder edit "Tagged Web" --tags "none"          # Clear tag filter
rustconn-cli smart-folder edit "Rockets" --icon "none"             # Clear custom icon
rustconn-cli smart-folder show "Production SSH"
rustconn-cli smart-folder delete "Old Folder"
```

### dynamic-folder — Manage dynamic folders

Dynamic folders generate connections by executing a user-defined script.

| Subcommand | Description |
|------------|-------------|
| `dynamic-folder list` | List groups with dynamic folder configuration (`--format`) |
| `dynamic-folder show <name>` | Show configuration and generated connections |
| `dynamic-folder refresh <name>` | Execute the script (or list the Proxmox guests) and update connections |
| `dynamic-folder set <name>` | Create or update dynamic folder (`--script`, `--workdir`, `--timeout`, `--refresh-interval`), or make it list the VMs and containers of a Proxmox VE host (`--proxmox-host`, `--proxmox-port`, `--proxmox-user`; the folder's key or password logs in) |
| `dynamic-folder remove <name>` | Remove dynamic folder and its generated connections |

```bash
rustconn-cli dynamic-folder list
rustconn-cli dynamic-folder list --format json
rustconn-cli dynamic-folder show "AWS Servers"
rustconn-cli dynamic-folder set "AWS Servers" --script 'aws ec2 describe-instances ...' --timeout 60
rustconn-cli dynamic-folder set "K8s Nodes" --script 'kubectl get nodes -o json | jq ...' --refresh-interval 300
rustconn-cli dynamic-folder set "Proxmox" --proxmox-host pve.example.lan
rustconn-cli dynamic-folder refresh "AWS Servers"
rustconn-cli dynamic-folder remove "AWS Servers"
```

A Proxmox refresh reads the folder's saved password from its backend profile. If the CLI cannot open that profile, it warns and continues with SSH key or agent authentication without reading a password from the default backend. A profile missing on this computer uses the default backend with a warning. After a miss, parent groups are searched only within the same backend profile and KeePass database.

`dynamic-folder list --format json` prints an array with one object per dynamic folder. The keys `id`, `name`, `script`, `proxmox`, `working_directory`, `timeout_secs`, `refresh_interval_secs`, `last_refreshed_at` and `last_error` are always present; `working_directory`, `refresh_interval_secs`, `last_refreshed_at` and `last_error` may be `null`. For a Proxmox VE folder `script` is empty and `proxmox` is an object with `host`, `port`, `ssh_through_host` and `serial_fallback`; for a script folder `proxmox` is `null`. The login name of a Proxmox VE folder is left out of this output and of `show`, because the output may end up in logs. `--format csv` has the columns `group,script,timeout_secs,refresh_interval_secs,last_refreshed_at`; for a Proxmox VE folder the `script` column reads `proxmox:<host>:<port>`.

### recording — Manage session recordings

| Subcommand | Description |
|------------|-------------|
| `recording list` | List all recordings with metadata (`--format`) |
| `recording delete <name>` | Delete a recording (`--force`) |
| `recording import <data_file> <timing_file>` | Import external scriptreplay files |

```bash
rustconn-cli recording list
rustconn-cli recording list --format json
rustconn-cli recording delete "My Session" --force
rustconn-cli recording import session.data session.timing
```

### completions — Generate shell completions

```bash
rustconn-cli completions <shell>
```

```bash
# Bash
rustconn-cli completions bash > ~/.local/share/bash-completion/completions/rustconn-cli

# Zsh
rustconn-cli completions zsh > ~/.local/share/zsh/site-functions/_rustconn-cli

# Fish
rustconn-cli completions fish > ~/.config/fish/completions/rustconn-cli.fish
```

Supported shells: `bash`, `zsh`, `fish`, `elvish`, `powershell`.

### codec — Manage optional media codecs

| Subcommand | Description |
|------------|-------------|
| `codec download-h264` | Download Cisco's OpenH264 binary for H.264 RDP GFX decoding (`--accept-cisco-license`) |

```bash
rustconn-cli codec download-h264                          # Prints URL, target path and licence; downloads nothing
rustconn-cli codec download-h264 --accept-cisco-license   # Downloads, verifies SHA-256, stores it
```

The embedded RDP client only accepts Cisco's own published OpenH264 binary, so a
distribution's `libopenh264` is refused. Without `--accept-cisco-license` the
command only explains what it would do. With it, the pinned binary is downloaded
from `ciscobinary.openh264.org`, checked against its SHA-256 and stored in the
user data directory (`~/.local/share/rustconn/openh264/`, on macOS
`~/Library/Application Support/rustconn/openh264/`), where a cache cleaner does
not remove it. If a valid copy is already there,
nothing is downloaded. Supported on x86_64, aarch64 and armv7 Linux and on
x86_64 and aarch64 macOS; other platforms exit with an error. The GUI has the
same action under **Settings → Connection → Media Codecs**.

### man-page — Generate the man page

```bash
rustconn-cli man-page
```

Writes a roff-formatted man page for `rustconn-cli` to stdout; redirect it to the
appropriate `man` directory to install it:

```bash
rustconn-cli man-page > ~/.local/share/man/man1/rustconn-cli.1
```

Takes no arguments and is available in every build.

### stats — Show connection statistics

```bash
rustconn-cli stats [-f table|json|csv]
```

Shows a summary: total connections by protocol, groups, templates, clusters, snippets, variables, recently used connections (last 7 days), and ever-connected count.

```bash
rustconn-cli stats                   # Human-readable table
rustconn-cli stats --format json     # Structured JSON for scripting
rustconn-cli stats --format csv      # CSV key-value pairs
```

JSON output:
```json
{
  "connections": 42,
  "groups": 5,
  "templates": 3,
  "clusters": 2,
  "snippets": 8,
  "variables": 4,
  "by_protocol": {"ssh": 30, "rdp": 8, "vnc": 4},
  "recently_used_7d": 12,
  "ever_connected": 35
}
```

When piped (non-TTY stdout), output defaults to JSON automatically.

### history — View connection history

```bash
rustconn-cli history list [-f table|json|csv] [-l limit] [-c connection]
rustconn-cli history show <id>
rustconn-cli history clear [--force]
```

| Subcommand | Description |
|------------|-------------|
| `list` | List recent connection history entries |
| `show <id>` | Show details of a specific history entry (by UUID) |
| `clear` | Clear all connection history (prompts for confirmation) |

```bash
rustconn-cli history list                            # Last 20 entries
rustconn-cli history list --limit 50                 # Last 50 entries
rustconn-cli history list --connection "Prod"        # Filter by name
rustconn-cli history list --format json              # JSON output
rustconn-cli history show 550e8400-e29b-...          # Entry details
rustconn-cli history clear --force                   # Clear without prompt
```

### pin / unpin — Pin connections to favorites

```bash
rustconn-cli pin <name>
rustconn-cli unpin <name>
```

Pinned connections appear at the top of the sidebar in the GUI. Pin order is preserved (new pins go to the end).

```bash
rustconn-cli pin "Production DB"                     # Pin to favorites
rustconn-cli unpin "Production DB"                   # Remove from favorites
```

### tag — Manage connection tags

```bash
rustconn-cli tag list [-f table|json|csv]
rustconn-cli tag add <connection> -t <tag>
rustconn-cli tag remove <connection> -t <tag>
```

The connection is a positional argument, as for `pin`, `move` and `show`;
`-c/--connection` still works.

| Subcommand | Description |
|------------|-------------|
| `list` | List all tags with usage counts |
| `add` | Add a tag to a connection |
| `remove` | Remove a tag from a connection |

```bash
rustconn-cli tag list                                # All tags with counts
rustconn-cli tag list --format json                  # JSON: {"linux": 5, "prod": 3}
rustconn-cli tag add "Server" -t "production"        # Add tag
rustconn-cli tag remove "Server" -t "staging"        # Remove tag
rustconn-cli tag add -c "Server" -t "linux"          # Same, with --connection
```

### move — Move connection to a group

```bash
rustconn-cli move <name> --group <group>
```

Moves a connection to the specified group. Creates the group if it doesn't exist.

```bash
rustconn-cli move "Old Server" --group "Archive"     # Move to existing group
rustconn-cli move "New VM" --group "Cloud"           # Creates "Cloud" if missing
```

A connection whose password is stored in the vault keeps it. The vault key holds the connection's name everywhere, and its group path on the system keyring, the macOS Keychain and KeePass, so `move`, `update --new-name` or `--group`, `group add-connection`, `group remove-connection` and `group edit --new-name` or `--parent` move the stored entry to the new key, as the GUI does. A key that another connection still uses is copied, not moved. If the move fails, the command still succeeds, prints a warning and leaves the password under its old key. When the change makes a connection (or a group's own password) use another `.kdbx`, the KeePass entry is copied to the new database and deleted from the old one only after the copy succeeded. A password already at the new path is kept: when it equals the old one the old entry is deleted, and when it differs both stay and a warning says two different passwords exist. The same holds for the other backends. If the new database cannot be opened with the global password, key file and YubiKey slot, or is read-only, the entry stays in the old database and a warning says so. The GUI still leaves the entry in the old file. `group edit --new-name` or `--parent` also renames the group's own KeePass password (`RustConn/Groups/...`), and those of its descendant groups, in the database the group uses; other backends key a group's password by UUID, so nothing moves there. Builds without `secret-management` only print a warning.

### monitor — Manage per-connection monitoring

```bash
rustconn-cli monitor enable <name> [--interval <secs>]
rustconn-cli monitor disable <name>
rustconn-cli monitor reset <name> | --all
rustconn-cli monitor metrics <name> [-f table|json|csv]
```

| Subcommand | Description |
|------------|-------------|
| `enable` | Enable monitoring for a connection even when the global switch is off (optional interval override) |
| `disable` | Disable monitoring for a connection |
| `reset` | Remove a connection's own on/off value, or every connection's with `--all`, so it follows the global switch again; an interval override is kept |
| `metrics` | Show whether monitoring runs for a connection and with which interval, resolved against the global settings |

Monitoring runs for SSH connections only. A connection without its own on/off value follows the global switch in the GUI's **Settings → Monitoring** page.

`metrics` reports `monitoring_enabled` as an SSH session would resolve it, so a connection without its own value shows the global switch. Before 0.22.13 it reported `false` for such a connection whatever the global switch said. Its JSON and CSV output carry these fields; the last two were added in 0.22.13, at the end of the CSV row:

| Field | Meaning |
|-------|---------|
| `monitoring_enabled` | Whether monitoring runs for this connection |
| `interval_secs` | The connection's own interval override, or empty/`null` |
| `config_source` | `per-connection` when the connection sets its own on/off value, `global` when it follows the global switch |
| `override` | `inherit`, `enabled` or `disabled` |
| `effective_interval_secs` | The interval a session uses: the override, or the global interval |

```bash
rustconn-cli monitor enable "Server" --interval 30   # Enable with 30s interval
rustconn-cli monitor disable "Server"                # Disable monitoring
rustconn-cli monitor reset "Server"                  # Follow the global switch again
rustconn-cli monitor reset --all                     # Same, for every connection
rustconn-cli monitor metrics "Server"                # Show current config
rustconn-cli monitor metrics "Server" --format json  # JSON output
```

### report — Collect a read-only device report over SSH

Available only when `rustconn-cli` is built with `--features client-launch` or
`--features full`.

`rustconn-cli report <kind> [CONNECTION…] [--tag TAG] [--group GROUP] [--format table|json|csv]`
runs one read-only `show` command on every selected SSH connection, parses
each host's output into rows and prints all hosts as one document. The first
column is always `connection`. Name the connections (names, UUIDs or name
prefixes; duplicates collapse), or give `--tag` or `--group` instead, which
are used only when no names are given. Available kinds:

| Kind | Command | Rows |
|------|---------|------|
| `inventory` | `show version` | version, model, serial, uptime |
| `cdp` | `show cdp neighbors detail` | device id, local/remote port, platform, IP |
| `arp` / `merged-arp` | `show ip arp` | protocol, address, age, hardware address, type, interface |
| `mac` / `macs-by-vlan` | `show mac address-table` | VLAN, MAC, type, ports |
| `vlan` | `show vlan` | VLAN, name, status, ports |
| `interface-stats` | `show interfaces` | interface, status, input/output rate, input errors, CRC, output errors |
| `next-hop` | `show ip route` | next hop, route count, protocols |
| `eigrp-topology` / `eigrp-summary` | `show ip eigrp topology` | network/successor/FD, or successor/network count |
| `switchport` | `show interface status` | port, name, status, VLAN |
| `document-device` | `show version` | same fields as `inventory` |
| `aireos-ap-detail`, `aireos-ap-summary` | `show ap summary` | AP name, slots, model, MAC, location |
| `aireos-auth-list` | `show auth-list` | setting, value (dotted AireOS key/value output) |
| `aireos-interface-detail` | `show interface summary` | interface, port, VLAN, IP, type |
| `aireos-mobility-group` | `show mobility summary` | member MAC, IP, group, multicast IP, status |
| `aireos-wlan-detail` | `show wlan summary` | WLAN id, profile, SSID, status, interface |
| `cisco-bgp` | `show ip bgp summary` | neighbor, remote AS, uptime, state/prefix count |
| `huawei-bgp` | `display bgp peer` | peer, remote AS, uptime, state |
| `juniper-bgp` | `show bgp summary` | peer, remote AS, uptime, state/prefix counts |

```bash
rustconn-cli report inventory --tag core --format csv
rustconn-cli report cdp SW1 SW2
rustconn-cli report next-hop --group branch --format json
```

A host whose command fails is named on stderr (with `--quiet` as a short `failed: <name>` line) and skipped; the remaining rows are still printed and the exit code is non-zero. The command uses the connection's own SSH options plus `-o BatchMode=yes -o ConnectTimeout=10` and runs with stdin closed, so **password and passphrase prompts are never shown**: a password-only host is reported as failed; use key/agent authentication. BatchMode also refuses to ask whether to trust an unknown host key, so a device you have never connected to fails with `Host key verification failed`. Connect to it once with `ssh`, or set `StrictHostKeyChecking=accept-new` in the connection's SSH options, before running a report. ConnectTimeout bounds only the connection, not the command, so do not use a target whose command may hang. A saved host that starts with `-` is refused, and the destination is passed after `--`. Output that does not look like a known table is ignored, never half-parsed. The AireOS collectors assume AireOS `show … summary` tables; they have not been verified against a WLC.

---

## Shell Completions

Install tab completions for your shell:

**Bash:**
```bash
rustconn-cli completions bash > ~/.local/share/bash-completion/completions/rustconn-cli
```

**Zsh:**
```bash
rustconn-cli completions zsh > ~/.local/share/zsh/site-functions/_rustconn-cli
```

**Fish:**
```bash
rustconn-cli completions fish > ~/.config/fish/completions/rustconn-cli.fish
```

**Man page:**
```bash
rustconn-cli man-page > ~/.local/share/man/man1/rustconn-cli.1
```

---

## Flatpak Usage

When running RustConn as a Flatpak, the CLI requires the full Flatpak invocation prefix:

```bash
flatpak run --command=rustconn-cli io.github.totoshko88.RustConn list
flatpak run --command=rustconn-cli io.github.totoshko88.RustConn add -n "Server" -H 10.0.0.1
```

Create a shell alias to simplify this:

```bash
# Add to ~/.bashrc, ~/.zshrc, or ~/.config/fish/config.fish
alias rcli='flatpak run --command=rustconn-cli io.github.totoshko88.RustConn'
```

Then use it like the native binary:

```bash
rcli list
rcli add -n "Server" -H 10.0.0.1
```

For shell completions in Flatpak:

```bash
flatpak run --command=rustconn-cli io.github.totoshko88.RustConn completions bash \
    > ~/.local/share/bash-completion/completions/rcli
```

> **Note:** The Flatpak config directory is `~/.var/app/io.github.totoshko88.RustConn/config/rustconn/` instead of `~/.config/rustconn/`.

---

## Scripting Examples

```bash
# Backup all connections to JSON
rustconn-cli list --format json > connections-backup.json

# Test all connections and fail CI if any are unreachable
rustconn-cli test all --timeout 5 || echo "Some connections failed"

# Get structured test results for monitoring
rustconn-cli test all --format json | jq '.results[] | select(.status == "failed")'

# Show connection details as JSON (useful for AI agents and automation)
rustconn-cli show "Production DB" --format json | jq '{host, port, protocol, username}'

# Get statistics as JSON
rustconn-cli stats --format json | jq '.by_protocol'

# List SSH connections as CSV for processing
rustconn-cli list --format csv --protocol ssh | tail -n +2 | while IFS=, read -r name host port _; do
    echo "Checking $name at $host:$port"
done

# Dry-run a connection to see the command (requires `client-launch` or `full`)
rustconn-cli connect "Production DB" --dry-run

# Get all connections in a group with their details
rustconn-cli group show "Production" --format json | jq '.connections[]'

# Pipe-friendly: auto-JSON when not in terminal
rustconn-cli list | jq '.[].name'                    # Auto-JSON, extract names
rustconn-cli show "Server" | jq '.tags'              # Auto-JSON, extract tags

# Sync from inventory with dry-run first
rustconn-cli sync inventory inventory.yml --source ansible --dry-run
rustconn-cli sync inventory inventory.yml --source ansible --remove-stale
```
