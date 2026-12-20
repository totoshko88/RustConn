# RustConn Zero Trust Providers

**Version 0.28.3** | Identity-aware proxy integrations for RustConn

RustConn supports connecting through identity-aware proxy services (Zero Trust). Instead of direct SSH/RDP to a host, the connection is tunneled through a provider's CLI tool that handles authentication and authorization.

For the main user guide, see [USER_GUIDE.md](USER_GUIDE.md). For CLI usage, see [CLI_REFERENCE.md](CLI_REFERENCE.md).

---

## Setup

1. Create or edit a connection (Ctrl+N or Ctrl+E)
2. On the **Basic** tab, set **Protocol** to **Zero Trust**
3. On the **Protocol** tab, select your provider in **Provider**
4. Fill in the provider-specific fields
5. Optionally add extra CLI options in **Custom Arguments** (the **Advanced** group of the same tab)

Zero Trust is a protocol of its own (`--protocol zt` in `rustconn-cli`). RustConn constructs the provider's CLI command and runs it in a terminal tab.

The editor does not check whether the provider's CLI is installed. When you connect and it is missing, RustConn shows a toast such as *Teleport requires 'tsh' CLI tool*. In the Flatpak and the Snap the toast has an **Install** button that opens the **Components** dialog; outside a sandbox install the CLI with your package manager or the vendor's installer (Teleport, Boundary and Hoop.dev are also in **Components** on a native Linux package).

> **Sandbox note (Flatpak & Snap):** In both sandboxed distributions, host binaries are not directly accessible. CLI tools are downloaded on demand into the app's writable data directory via the Components dialog. Cloud credential directories are reached through sandbox permissions:
> - **Flatpak:** the manifest mounts `~/.aws` (read-write, for the SSO token cache) and `~/.config/gcloud`, `~/.azure` and `~/.kube` read-only. `~/.oci`, `~/.tsh` and `~/.hoop` are not mounted.
> - **Snap:** `personal-files` plugs, connected by hand: `sudo snap connect rustconn:aws-credentials` (`~/.aws`, writable `~/.aws/sso/cache`), and `gcloud-credentials`, `azure-credentials`, `oci-credentials`, `kube-credentials` (read-only).
>
> Both sandboxes point gcloud (`CLOUDSDK_CONFIG`), the Azure CLI (`AZURE_CONFIG_DIR`), Teleport (`TELEPORT_HOME`) and the OCI CLI (`OCI_CLI_CONFIG_FILE`) at a writable directory of their own: `~/.var/app/io.github.totoshko88.RustConn/config/<tool>/` in the Flatpak and `~/snap/rustconn/current/.config/<tool>/` in the Snap. In the Flatpak, the gcloud and Azure credential files are copied from the host mount when that directory is first created.

When a session fails because the provider CLI's sign-in has expired, the bar under the terminal offers a **Log In to …** button that runs the provider's login command in the tab and reconnects afterwards. The commands per provider and the limitations are in the User Guide: [Signing In Again When Cloud Credentials Expire](USER_GUIDE.md#signing-in-again-when-cloud-credentials-expire).

---

## Providers

### AWS Session Manager

Connects via `aws ssm start-session`. Requires the AWS CLI and Session Manager plugin.

| Field | Description | Example |
|-------|-------------|---------|
| Instance ID | EC2 instance ID | `i-0abc123def456` |
| AWS Profile | Named profile from `~/.aws/credentials` | `default`, `production` |
| Region | AWS region | `us-east-1` |

**Prerequisites:** `aws` CLI, `session-manager-plugin`, configured AWS credentials.

**macOS installation:**
```bash
brew install awscli
brew install --cask session-manager-plugin
```

The Session Manager plugin is **not** bundled with the AWS CLI on macOS and must be installed separately. Without it, `aws ssm start-session` will fail silently or report that the plugin is not found.

### GCP IAP Tunnel

Connects via `gcloud compute ssh --tunnel-through-iap`. Requires the Google Cloud SDK.

| Field | Description | Example |
|-------|-------------|---------|
| Instance Name | Compute Engine VM name | `web-server-01` |
| Zone | GCP zone | `us-central1-a` |
| Project | GCP project ID | `my-project-123` |

**Prerequisites:** `gcloud` CLI, authenticated (`gcloud auth login`), IAP-enabled firewall rule.

**Flatpak:** The Flatpak sandbox mounts `~/.config/gcloud/` as read-only to share your host credentials. RustConn automatically redirects gcloud's writable config to `~/.var/app/io.github.totoshko88.RustConn/config/gcloud/` via the `CLOUDSDK_CONFIG` environment variable. On first use, credential files are bootstrapped from the host mount.

If you installed gcloud via Flatpak Components and haven't authenticated on the host, run inside a RustConn Local Shell:
```bash
gcloud auth login
gcloud config set project YOUR_PROJECT_ID
```

If gcloud was already configured on the host before installing the Flatpak, credentials are copied automatically and no extra steps are needed.

### Azure Bastion

Connects via `az network bastion ssh`. Requires the Azure CLI with bastion extension.

| Field | Description | Example |
|-------|-------------|---------|
| Target Resource ID | Full ARM resource ID of the target VM | `/subscriptions/.../vm-name` |
| Resource Group | Resource group containing the Bastion | `my-rg` |
| Bastion Name | Name of the Bastion host | `my-bastion` |

**Prerequisites:** `az` CLI, `az extension add --name bastion`, authenticated (`az login`).

**Flatpak:** The Flatpak sandbox mounts `~/.azure/` as read-only to share your host credentials. RustConn automatically redirects Azure CLI's writable config to `~/.var/app/io.github.totoshko88.RustConn/config/azure/` via the `AZURE_CONFIG_DIR` environment variable. On first use, credential files (`azureProfile.json`, `msal_token_cache.json`, etc.) are bootstrapped from the host mount.

### Azure SSH (AAD)

Connects via `az ssh vm` using Azure Active Directory authentication. No SSH keys needed.

| Field | Description | Example |
|-------|-------------|---------|
| VM Name | Azure VM name | `my-vm` |
| Resource Group | Resource group containing the VM | `my-rg` |

**Prerequisites:** `az` CLI, `az extension add --name ssh`, AAD-enabled VM, authenticated.

**Flatpak:** Same as Azure Bastion — `AZURE_CONFIG_DIR` is redirected automatically.

### OCI Bastion

Connects via Oracle Cloud Infrastructure Bastion service.

| Field | Description | Example |
|-------|-------------|---------|
| Bastion OCID | OCID of the Bastion resource | `ocid1.bastion.oc1...` |
| Target OCID | OCID of the target compute instance | `ocid1.instance.oc1...` |
| Target IP | Private IP of the target | `10.0.1.5` |
| SSH Public Key | Path to SSH public key for managed SSH session | `~/.ssh/id_rsa.pub` |
| Session TTL | Session duration in seconds (default: 1800) | `3600` |

**Prerequisites:** `oci` CLI, configured OCI credentials (`~/.oci/config`).

**Flatpak:** The host `~/.oci/` directory is not mounted. RustConn redirects the OCI config file to `~/.var/app/io.github.totoshko88.RustConn/config/oci/config` via the `OCI_CLI_CONFIG_FILE` environment variable. You need to configure OCI CLI from a RustConn Local Shell after installing it via Flatpak Components.

### Cloudflare Access

Connects through Cloudflare Zero Trust tunnel.

| Field | Description | Example |
|-------|-------------|---------|
| Hostname | Cloudflare Access hostname | `ssh.example.com` |

**Prerequisites:** `cloudflared` installed, Cloudflare Access application configured for the hostname.

**Flatpak:** Cloudflare Access SSH uses browser-based authentication with short-lived tokens — no persistent config directory is needed for the SSH proxy use case. Install `cloudflared` via Flatpak Components.

### Teleport

Connects via Gravitational Teleport.

| Field | Description | Example |
|-------|-------------|---------|
| Node Name | Teleport node name | `web-01` |
| Cluster | Teleport cluster name (optional) | `production` |

**Prerequisites:** `tsh` CLI, authenticated (`tsh login`).

**Flatpak:** The host `~/.tsh/` directory is not mounted. RustConn redirects Teleport's config directory to `~/.var/app/io.github.totoshko88.RustConn/config/tsh/` via the `TELEPORT_HOME` environment variable. Run `tsh login` from a RustConn Local Shell after installing Teleport via Flatpak Components.

### Tailscale SSH

Connects via Tailscale's built-in SSH.

| Field | Description | Example |
|-------|-------------|---------|
| Tailscale Host | Machine name or Tailscale IP | `my-server` or `100.64.0.1` |

**Prerequisites:** `tailscale` installed and connected (`tailscale up`), SSH enabled on the target node.

### HashiCorp Boundary

Connects via HashiCorp Boundary proxy.

| Field | Description | Example |
|-------|-------------|---------|
| Target ID | Boundary target identifier | `ttcp_1234567890` |
| Controller Address | Boundary controller URL | `https://boundary.example.com` |

**Prerequisites:** `boundary` CLI, authenticated (`boundary authenticate`).

**Flatpak:** Boundary uses system keyring via D-Bus for credential storage, which works natively in the Flatpak sandbox. Install Boundary via Flatpak Components.

### Hoop.dev

Connects via Hoop.dev zero-trust access gateway using `hoop connect`. Hoop.dev is an access gateway for databases and servers that provides secure, auditable access with SSO authentication and data masking capabilities.

| Field | Description | Example |
|-------|-------------|---------|
| Connection Name | Hoop.dev connection identifier (required) | `my-database` |
| Gateway URL | API gateway URL (optional, for self-hosted) | `https://app.hoop.dev` |
| gRPC URL | gRPC server URL (optional, for self-hosted) | `grpcs://app.hoop.dev:8443` |

**Generated command:** `hoop connect <connection-name> [--api-url <url>] [--grpc-url <url>]`

**Prerequisites:**

1. Install the `hoop` CLI:
   ```bash
   curl -s -L https://releases.hoop.dev/release/install-cli.sh | sh
   ```
   Or via Homebrew: `brew tap hoophq/brew https://github.com/hoophq/brew.git && brew install hoop`

2. Configure the gateway (once per machine):
   - Managed instance: `hoop login` (gateway URL defaults to `https://use.hoop.dev`)
   - Self-hosted: `hoop config create --api-url https://your-gateway.tld` then `hoop login`

3. Authenticate: `hoop login` opens your browser for SSO. The access token is stored in `$HOME/.hoop/config.toml`.

**Environment variables (alternative to config file):**

| Variable | Description |
|----------|-------------|
| `HOOP_APIURL` | Gateway API URL (e.g., `https://use.hoop.dev`) |
| `HOOP_GRPCURL` | gRPC URL (e.g., `grpcs://use.hoop.dev:8443`) |
| `HOOP_TOKEN` | Access token or API key |
| `HOOP_TLSCA` | TLS CA certificate path (for self-signed certs) |

**CLI usage:**

```bash
# GUI: create a ZeroTrust connection with provider "Hoop.dev"
# CLI:
rustconn-cli add --name "Production DB" --host localhost --protocol zt \
  --provider hoop_dev --hoop-connection-name my-database

# With self-hosted gateway:
rustconn-cli add --name "Staging DB" --host localhost --protocol zt \
  --provider hoop_dev --hoop-connection-name staging-db \
  --hoop-gateway-url https://hoop.internal.company.com \
  --hoop-grpc-url grpcs://hoop.internal.company.com:8443
```

**Flatpak:** The host `~/.hoop/` directory is **not** mounted by default (the permission was rejected by Flathub lint). To share Hoop.dev authentication tokens and configuration with the sandbox, grant access manually after installation:
```bash
flatpak override --user --filesystem=home/.hoop:ro io.github.totoshko88.RustConn
```
Alternatively, authenticate from a RustConn Local Shell, or pass credentials via the `HOOP_*` environment variables described above. Install `hoop` via Flatpak Components if not available on the host.

### Generic Command

For providers not listed above. Enter a custom command template that RustConn will execute.

| Field | Description | Example |
|-------|-------------|---------|
| Command Template | Full command to execute | `my-proxy connect my-host` |
| Keep Shell Open | Keep a local shell open after the command ends (off by default) | `aws sso login --profile dev` |
| Keep Shell Open | Keep a local shell open after the command ends (off by default) | `aws sso login --profile dev` |

The command template is run through a shell (`sh -c`), so standard shell syntax works (pipes, environment variables, quoting). Anything in **Custom Arguments** (the **Advanced** group) is appended to the template before execution.

#### Variable Placeholders

`${...}` references in the template are resolved before the command is handed to the shell:

| Placeholder | Source |
|-------------|--------|
| `${host}`, `${port}`, `${username}`, `${name}` | The connection's own fields |
| `${password}` | The connection's password (see below) |
| `${anything_else}` | Local variables of the connection (**Data** tab), then global variables (**Tools → Variables**) |

Local variables win over the connection fields and the global ones, so a local variable named `host` overrides the Host field. A reference with no matching variable is left untouched, which keeps genuine shell expansion (`${HOME}`, `${1}`) working.

Host, Port, Username and the password source are editable for Custom Command (they are hidden for the other Zero Trust providers, which authenticate through their own CLI).

**Example — RustDesk by ID:** add a local variable `id` = `123456789` on the Data tab, then use `rustdesk --connect ${id}` as the template.

Resolved values are validated: a value carrying shell metacharacters (`;`, `|`, `&`, backticks, `$(`) or control characters is refused with an "Invalid variable" error instead of being spliced into the shell command. Variables marked as secret are masked as `********` in the command line echoed into the terminal, but only there: apart from `${password}` (below), a secret variable's value is part of the `sh -c` argument, which other processes of your user can read through `/proc/<pid>/cmdline`. Use `${password}` for the secret that matters; [SECURITY.md](../SECURITY.md#known-issues) lists this among the known issues.

##### `${password}` and the command line

`${password}` is handled differently from every other placeholder: the password is **never written into the command line**. A command line is readable by any process of the same user through `/proc/<pid>/cmdline` and `ps`, so `${password}` is replaced by a reference to the `RUSTCONN_PASSWORD` environment variable and the value is passed to the child out of band.

The value comes from a local variable named `password` if you defined one, otherwise from the connection's password source (vault, variable or script). Write the placeholder unquoted or quoted — `--password ${password}` and `--password "${password}"` behave the same, because RustConn supplies the quoting itself.

**Example — RustDesk with a password:** set the password source on the **Basic** tab, then use `rustdesk --connect ${id} --password ${password}`.

Two limits are worth knowing:

- The launched program's own command line is outside RustConn's control. `rustdesk --password …` will show the value in that program's `/proc` entry — that is inherent to a tool that takes a password as an argument.
- In Flatpak the command runs on the host through `flatpak-spawn`, which does not forward the sandbox environment. RustConn hands the variable over a file descriptor (`--env-fd`, backed by a mode-0600 file in `$XDG_RUNTIME_DIR` that the shell unlinks immediately), so it stays out of every command line there too. The value does travel over the portal's D-Bus call, which is your own session bus.

> **Note:** A Custom Command tab closes itself when the command exits successfully — one-shot launchers such as RustDesk or WinBox return as soon as their own window is up, and an empty terminal with a reconnect banner is of no use. A command that fails keeps its tab so the output stays readable.

#### Running Local Programs

Generic Command can be used to launch **any program** on your local computer inside a RustConn terminal tab — not just network tunnels. This is useful for CLI tools that provide their own interactive TUI or shell session.

**Example — Kiro CLI:**

| Field | Value |
|-------|-------|
| Name | kiro-cli |
| Command Template | `kiro-cli` |

**Example — local Docker shell:**

| Field | Value |
|-------|-------|
| Name | Docker dev container |
| Command Template | `docker exec -it my-container /bin/bash` |

**Example — tmux session:**

| Field | Value |
|-------|-------|
| Name | tmux main |
| Command Template | `tmux new-session -A -s main` |

#### Flatpak Compatibility

When RustConn runs as a Flatpak, Generic commands are **automatically executed on the host** via `flatpak-spawn --host` with a proper PTY allocation (same mechanism as Local Shell). No manual `flatpak-spawn` prefixes are needed — simply enter the command as you would on a native install.

This means any program installed on your system (e.g., `kiro-cli`, `docker`, `tmux`, `htop`) works transparently regardless of whether RustConn is installed as a native package or Flatpak.

The Snap has no such route: there the command runs inside the snap's strict confinement and finds only the programs the snap contains and the CLIs installed through **Components**, not the ones installed on the host.

---

## Custom Arguments

All providers have a **Custom Arguments** field in the **Advanced** group of their settings. These arguments are appended to the generated command. Use this for provider-specific flags not covered by the UI fields.

---

## Secret Storage: Encrypted-File Backend (Threat Model)

The default secret backend is the system keyring: GNOME Keyring / KDE Wallet via the Secret Service on Linux, or the Keychain on macOS. For machines without a working keyring (headless servers, minimal desktops, some sandboxed environments) RustConn offers an **application-managed encrypted file**. You can choose it as the **Encrypted file** backend in Settings ▸ Secrets; with **Also read from the encrypted file** on, passwords stored there are still found while another backend is selected; and when a backend refuses a save, RustConn asks whether to keep the password there instead (**Save to This Computer**). It never moves a save there on its own. This section documents how that file stores data at rest and, importantly, how its security compares to a real keyring.

### Where credentials live

Credentials are written to `credentials.enc` in the app data directory (`dirs::data_dir()/rustconn/credentials.enc`). The file is a JSON map of `{ connection_id: base64(blob) }`, with each connection's secret independently encrypted. The file is written atomically (write to a temp file, then rename) and set to mode `0600` (owner read/write only) on Unix.

### How encryption works

Each entry is sealed with **AES-256-GCM**. The encryption key is derived with **Argon2id** (16 MiB memory, 2 iterations, 1 thread, version `0x13`) from a machine-specific key. Each blob is self-describing:

```
magic "RCSC" + version + 16-byte salt + 12-byte nonce + ciphertext + 16-byte GCM tag
```

The salt and nonce are unique per entry, and the GCM tag provides authenticated encryption (tampering is detected on decrypt).

### Where the at-rest key lives

The machine-specific key is a random value that RustConn writes, on first use, to an app-specific key file at `dirs::data_dir()/rustconn/.machine-key`, with mode `0600`. This path works inside Flatpak and Snap sandboxes, where `/etc/machine-id` is not always reachable. Only when that file can be neither read nor created does RustConn derive the key from `/etc/machine-id` with HKDF-SHA256 instead — a file every local user can read, so in that case the encryption does not stop another account on the same machine. In all cases the resulting key material lives **on the same disk as `credentials.enc`**, readable by any process running as the same user. [SECURITY.md](../SECURITY.md) describes the same machine key and the other store that uses it, the `*_encrypted` fields of `config.toml`.

### The trade-off versus a system keyring

This is the key point, and we want to be honest about it:

- A **system keyring** (GNOME Keyring, KDE Wallet, macOS Keychain) can keep the master key tied to your login session and protected in a separately-encrypted store, so the secrets are not trivially readable just because someone can read your files.
- The **encrypted-file backend** keeps its key on the same disk as the data it protects. It defends against **casual at-rest disclosure** — a backup, sync or copy that carries `credentials.enc` (or `config.toml`) but not `.machine-key`, or another user account on the same machine (unless the key came from `/etc/machine-id`, see above) — because without the key file the ciphertext is useless. A full image of the disk holds both files, so it is not protected. It does **not** defend against a **compromised user account or malware running as you**: anything that can read your data directory can read both `credentials.enc` and `.machine-key` and decrypt your secrets.

In short, the encrypted-file backend is the resilient fallback that guarantees credentials work on systems with no usable keyring. It is **not** a stronger alternative to a keyring — where a working keyring (or KeePassXC with its own master password) is available, prefer it.
