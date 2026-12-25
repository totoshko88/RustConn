# Security Policy

## Reporting a Vulnerability

Please report security issues privately via GitHub Security Advisories
(<https://github.com/totoshko88/RustConn/security/advisories/new>) rather than
in public issues. We aim to acknowledge reports within a few days.

## Release Artifact Provenance

The `.deb`, `.rpm`, AppImage and Flatpak bundle attached to a GitHub release from
0.20.0 onwards carry a signed [SLSA build provenance](https://slsa.dev/) attestation,
issued through Sigstore to the release workflow itself:

```bash
gh attestation verify <file> --repo totoshko88/RustConn
```

**What a pass proves.** The file's digest and filename match a statement GitHub
holds, signed with a short-lived certificate bound to a specific workflow run in
this repository, naming the commit it was built from. An artifact rebuilt elsewhere,
tampered with after the run, or renamed will not verify.

**What it does not prove.** Nothing about the *contents* being free of defects or
malicious code — provenance answers "who built this, from what source", not "is this
source trustworthy". It also does not cover the snap (signed by the Snap Store) or
packages installed from Flathub, OBS, AUR, nixpkgs or Homebrew, which are signed by
whichever repository serves them.

See [docs/INSTALL.md](docs/INSTALL.md#verifying-a-file-downloaded-from-a-github-release)
for the offline variant and further detail.

## Credential Storage — Threat Model

RustConn supports several backends for storing connection credentials. They
differ in the level of protection they provide; choose the one that matches
your threat model.

### Recommended: keyring / vault backends

For real secrets, use one of the integrated secret backends:

- **System keyring**: the Secret Service (GNOME Keyring, KWallet) on Linux and
  BSD, which RustConn talks to in process over D-Bus through `oo7`, with no
  `secret-tool` binary involved; the Keychain on macOS
- **Vault managers**: Bitwarden, KeePassXC, 1Password, Passbolt, Pass
  (passwordstore.org), Proton Pass

These keep secrets encrypted at rest under a key that is **not** stored next to
the data, and (for the system keyring) unlocked together with your login
session. This is the appropriate choice when defending against an attacker who
can read your files.

The **Portable encrypted file** backend sits in between. Its file can move
between machines because its key is derived (Argon2id) from a passphrase you
choose, not from the machine. It is as strong as that passphrase, and if you let
RustConn remember the passphrase, as safe as the place it is remembered in.

### Machine-key encryption — obfuscation at rest, not strong protection

Two stores are encrypted with AES-256-GCM under a **machine key** kept in
RustConn's data directory (`~/.local/share/rustconn/.machine-key` on a native
install, file mode `0600`):

- the **Encrypted file** backend (`credentials.enc`), which holds connection
  passwords when you select it or when you answer **Save to This Computer**
  after a vault refused a save, and which RustConn also reads while **Also read
  from the encrypted file** is on;
- the `*_encrypted` fields in `config.toml`, which hold a vault's master
  password, token or passphrase when you choose **Encrypted file
  (machine-specific)** to remember it.

If the key file cannot be created, the key is derived from `/etc/machine-id`,
which every local user can read.

**What this protects against:** casual disk inspection, shoulder-surfing the
plaintext config, and secrets leaking into backups or synced dotfiles that do
not include the key file.

**What this does NOT protect against:** an attacker who can read files as the
**same user** — the decryption key sits next to the data by design, so anyone
with read access to your home directory can decrypt these fields. Treat
machine-key encryption as **obfuscation at rest**, not as a security boundary.

> If you store sensitive credentials, use a keyring or vault backend instead of
> relying on machine-key encryption.

## Configuration Files — App Lock Encryption

By default the configuration files (host names, user names, settings) are plain
text with mode `0600`. **App Lock** can encrypt them under a password; both are
off by default. See [App Lock](docs/USER_GUIDE.md#app-lock) for the list of files.

**What this protects against:** someone who reads the files without the
password: a stolen disk, a backup, synced dotfiles, another session under the
same account while RustConn is not running. It is as strong as the password; the
Argon2id parameters are 64 MiB and 3 passes.

**What this does NOT protect against:** an attacker who runs code as the **same
user** while RustConn is running or being unlocked (the key is in its memory, and
the password can be captured; GTK keeps a copy of the typed text that
RustConn cannot wipe), or who replaces files: encryption keeps the
content secret, it does not prove who wrote it. A plain file put in place of an
encrypted one is still read (so that an interrupted switch-over stays readable),
only with a warning. Changing the password does not change
the data key, so an old copy of `app_lock.toml` with the old password still opens the
files; turning encryption off and on again makes a new key. App Lock *without* encryption is a
lock on the RustConn windows and `rustconn-cli` only. Locking clears the cached
credentials and takes the SSH keys out of the agent, but a portable file
passphrase that is already unlocked stays in memory until you lock the store
from Settings > Secrets or quit.

## Known Issues

### Passbolt: resource password passed as a command-line argument

The Passbolt backend shells out to the community `go-passbolt-cli` tool. Since
0.25.0 the GPG account passphrase is passed through the child's environment
(`USERPASSWORD`), which only the same user can read. The *resource* password
is still passed as the `--password` argument when RustConn creates or updates
a Passbolt entry, because the CLI offers no stdin or environment input for it.
While that command runs, the password is visible in `/proc/<pid>/cmdline`.

- **Scope:** only during the short-lived `passbolt create/update resource`
  call, which is killed if it outlives its timeout. The password is never
  written to logs or to disk by RustConn, and the CLI's stderr is redacted.
- **Upstream limitation:** we will switch once `go-passbolt-cli` accepts the
  resource password from stdin or the environment.
- **Mitigation:** on a multi-user host, mount `/proc` with `hidepid=2`, or
  prefer another vault backend for saving passwords from RustConn.

### Secret variables in Zero Trust custom commands and connection tasks

A Zero Trust connection with a custom (Generic) command receives `${password}`
through the environment (`RUSTCONN_PASSWORD`), not on its command line. Any
other secret variable, for example `${AD_PASSWORD}`, used in that command or in
a pre-connect or post-disconnect task is substituted into the `sh -c` argument
that runs it, so it is visible in the process list while the command runs. Only
the copy of the command echoed in the terminal is masked.

- **Mitigation:** keep secret variables out of these commands, or mount `/proc`
  with `hidepid=2` on a multi-user host.

### `rustconn-cli secret set --password`

The `--password <value>` flag puts the password on `rustconn-cli`'s own command
line, where the process list and your shell history can see it. It is
deprecated and prints a warning when used. Use `--password-stdin` or the
interactive prompt instead.

### VNC password file for external TigerVNC-family viewers

RustConn gives a TigerVNC-family viewer the stored password in a file: mode
`0600`, in `$XDG_RUNTIME_DIR` (`$TMPDIR` on macOS), in the `vncpasswd` format,
whose DES obfuscation is not encryption. The file is
removed when the viewer exits. A file left behind by a crash is removed at the
next start, and on Linux `$XDG_RUNTIME_DIR` is cleared at logout.
