//! Proxmox VE guest discovery over SSH.
//!
//! A Proxmox host already knows every virtual machine and container in its
//! cluster: `pvesh get /cluster/resources --type vm` lists them as JSON. This
//! module turns that listing into dynamic-folder entries, so a guest is one
//! double-click away:
//!
//! - a container is an SSH session to the host that runs `pct enter`, a root
//!   shell in the container that needs no credentials of its own;
//! - a running virtual machine whose QEMU guest agent reports an address is an
//!   SSH connection to that address, with the host as its jump host, so it logs
//!   in with the VM's own user and password (set once on the connection); when
//!   the host cannot reach the address (VLANs, firewalls) but this computer
//!   can, the connection goes there directly;
//! - a virtual machine with no address to reach falls back to `qm terminal`,
//!   its serial console on the host, which logs in by itself; one with no
//!   serial port either gets a connection that says why it cannot be opened;
//! - the host itself is a connection too: a shell on the node, and the jump
//!   host of the virtual machines. So is every other node of the cluster,
//!   through the host, at the address in `/etc/pve/.members`.
//!
//! # Why SSH and not the Proxmox HTTP API
//!
//! The API would also give the listing, and a graphical console, but needs an
//! HTTP client, API tokens or ticket logins with optional TOTP, and handling of
//! the self-signed certificate every fresh install ships with. The SSH route
//! reuses what RustConn already has for the host (key, agent, stored password,
//! jump host, known_hosts) and adds no dependency. The second alternative,
//! listing guests with `pct list` and `qm list` on each node, sees only the
//! node it runs on; `pvesh` sees the whole cluster in one call.
//!
//! [`discover`] runs [`DISCOVERY_COMMAND`] on the host over SSH; the reading
//! of its output ([`parse_discovery_output`]) and the building of the entries
//! ([`discovery_to_entries`]) run no process and are tested on their own.

use std::collections::{BTreeMap, HashMap};
use std::net::IpAddr;
use std::time::{Duration, Instant};

use secrecy::SecretString;
use serde::Deserialize;
use thiserror::Error;

use crate::automation::{ELEVATED_RESPONSE_TEMPLATE, ExpectRule};
use crate::dynamic_folder::DynamicFolderError;
use crate::models::{
    AutomationConfig, DynamicConnectionEntry, DynamicFolderResult, ProtocolConfig, ProxmoxSource,
    SshConfig, SshKeySource,
};

/// The command run on the Proxmox host to discover its guests.
///
/// The first line of the output is the host's own node name, so the console
/// commands can tell a local guest from one on another cluster node; the next
/// is the cluster resource list as JSON. Then, for each running VM whose QEMU
/// guest agent answers within ten seconds (all asked in parallel):
///
/// - `@@agent <vmid>` and, on the next line, the agent's
///   `network-get-interfaces` JSON;
/// - `@@ssh <vmid> <address>…` with the IPv4 addresses of that answer whose
///   port 22 the host could open within two seconds, if any.
///
/// and, for each running VM whose configuration it could read, `@@serial
/// <vmid> yes` or `no`: whether the VM has a serial port (`serial0`), the one
/// `qm terminal` opens. The configuration is read from the cluster file system
/// (`/etc/pve/nodes/<node>/qemu-server/<vmid>.conf`, up to its first snapshot
/// section) rather than through `pvesh`: every `pvesh` call starts a Perl
/// interpreter, about half a second of CPU, and a host with many VMs asked
/// twice per VM at once let some calls run past their time limit.
///
/// The running VMs are picked out of the listing with Perl's core `JSON::PP`,
/// which every Proxmox host has (its tools are written in Perl). Without it the
/// output has no agent lines, and every VM gets its serial console.
pub const DISCOVERY_COMMAND: &str = concat!(
    "hostname -s && r=$(pvesh get /cluster/resources --type vm --output-format json) || exit 1\n",
    "printf '%s\\n' \"$r\"\n",
    "d=$(mktemp -d) || exit 0\n",
    "printf '%s' \"$r\" | perl -MJSON::PP -0777 -ne 'for (@{decode_json($_)}) { print \"$_->{node} $_->{vmid}\\n\" if ($_->{type} // \"\") eq \"qemu\" && ($_->{status} // \"\") eq \"running\" && !$_->{template} }' 2>/dev/null",
    " | { while read -r n i; do {",
    " c=/etc/pve/nodes/$n/qemu-server/$i.conf; [ -r \"$c\" ]",
    " && { sed '/^\\[/q' \"$c\" | grep -q '^serial0:' && echo yes || echo no; } > \"$d/$i.serial\";",
    " timeout 10 pvesh get \"/nodes/$n/qemu/$i/agent/network-get-interfaces\" --output-format json > \"$d/$i.agent\" 2>/dev/null;",
    " for a in $(grep -o '\"ip-address\":\"[0-9.]*\"' \"$d/$i.agent\" 2>/dev/null | cut -d'\"' -f4); do",
    " timeout 2 bash -c \": </dev/tcp/$a/22\" 2>/dev/null && printf '%s ' \"$a\" >> \"$d/$i.ssh\";",
    " done; } & done; wait; }\n",
    "for f in \"$d\"/*.agent; do [ -s \"$f\" ] || continue; i=${f##*/}; i=${i%.agent};",
    " printf '@@agent %s\\n%s\\n' \"$i\" \"$(cat \"$f\")\";",
    " [ -s \"$d/$i.ssh\" ] && printf '@@ssh %s %s\\n' \"$i\" \"$(cat \"$d/$i.ssh\")\"; done\n",
    "for f in \"$d\"/*.serial; do [ -s \"$f\" ] || continue; i=${f##*/}; i=${i%.serial};",
    " printf '@@serial %s %s\\n' \"$i\" \"$(cat \"$f\")\"; done\n",
    "rm -rf \"$d\"\n",
    "[ -r /etc/pve/.members ] && perl -MJSON::PP -0777 -ne '$m = decode_json($_)->{nodelist} || {}; print \"\\@\\@node $_ $m->{$_}{ip}\\n\" for sort keys %$m' /etc/pve/.members 2>/dev/null && echo '@@nodes ok'\n",
    // The guests are already printed: a node list that cannot be read only
    // leaves the marker out, it does not fail the refresh.
    "exit 0\n",
);

/// Starts a line with one VM's guest agent answer in the discovery output.
const AGENT_MARKER: &str = "@@agent ";

/// Starts a line with the addresses of a VM whose SSH port the host reached.
const SSH_MARKER: &str = "@@ssh ";

/// Starts a line saying whether a VM has a serial port (`yes` or `no`).
const SERIAL_MARKER: &str = "@@serial ";

/// Starts a line with a cluster node's name and address, from
/// `/etc/pve/.members`.
const NODE_MARKER: &str = "@@node ";

/// The line after the `@@node` lines when the node list was read in full.
/// Without it a refresh does not know which nodes are gone, so it deletes no
/// node connection.
const NODES_OK_MARKER: &str = "@@nodes ok";

/// Starts the line, before the node name, that says the discovery ran through
/// `sudo`: `@@sudo nopasswd` or `@@sudo password`.
const SUDO_MARKER: &str = "@@sudo ";

/// The command a refresh runs on the host: [`DISCOVERY_COMMAND`], as root.
///
/// `pvesh`, `pct` and `qm` work for root only. A login as root runs the
/// discovery as it is. Any other user runs it through `sudo`, first without a
/// password (`sudo -n`) and otherwise with the folder's password, which the
/// refresh writes to the command's standard input for `sudo -S` (never on the
/// command line). Either way a line before the node name says so, and the
/// guests' consoles go through `sudo` in the same way.
#[must_use]
pub fn discovery_command() -> String {
    // sshd hands the command to the login's own shell, which may not be POSIX
    // (fish and csh read `s=...` and `$(...)` as errors, and fish reads
    // backslashes inside single quotes). So the script travels as base64,
    // which has no character any shell treats specially, and runs in `sh`.
    // Standard input stays the ssh channel, which `sudo -S` reads.
    let encoded = data_encoding::BASE64.encode(discovery_script().as_bytes());
    format!("exec sh -c 'eval \"$(printf %s {encoded} | base64 -d)\"'")
}

/// The POSIX shell script behind [`discovery_command`]: the wrapper that
/// picks root, `sudo -n` or `sudo -S`, around [`DISCOVERY_COMMAND`].
fn discovery_script() -> String {
    let script = shell_words::quote(DISCOVERY_COMMAND);
    format!(
        "s={script}\n\
         if [ \"$(id -u)\" -eq 0 ]; then exec bash -c \"$s\"; fi\n\
         if sudo -n true 2>/dev/null; then echo '{SUDO_MARKER}nopasswd'; exec sudo -n bash -c \"$s\"; fi\n\
         echo '{SUDO_MARKER}password'; exec sudo -S -p '' bash -c \"$s\"\n"
    )
}

/// How a non-root login reached root for the discovery, and so how the
/// guests' consoles will.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sudo {
    /// `sudo` asks for no password.
    NoPassword,
    /// `sudo` asks for the user's password: the consoles answer its prompt
    /// once with the folder's password.
    Password,
}

/// Errors from reading the discovery output.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum ProxmoxError {
    /// The output was empty: the command printed nothing at all.
    #[error("The Proxmox host returned no output")]
    EmptyOutput,

    /// The first line, the node name, is not a valid host name.
    #[error("The Proxmox host returned an invalid node name: {0}")]
    InvalidNodeName(String),

    /// The resource list was not the JSON `pvesh` prints.
    #[error("Could not read the guest list from the Proxmox host: {0}")]
    Parse(String),
}

/// Whether a guest is a QEMU virtual machine or an LXC container.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GuestKind {
    /// A QEMU/KVM virtual machine, reached over SSH or with `qm terminal`.
    Vm,
    /// An LXC container, reached with `pct enter`.
    Container,
}

/// One virtual machine or container found on the cluster.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProxmoxGuest {
    /// The numeric guest id (`vmid`), unique across the cluster.
    pub vmid: u32,
    /// The guest's name, if it has one.
    pub name: Option<String>,
    /// The cluster node the guest runs on.
    pub node: String,
    /// VM or container.
    pub kind: GuestKind,
    /// The state Proxmox reported (`running`, `stopped`, …).
    pub status: Option<String>,
    /// The address a virtual machine is reached at over SSH: one its QEMU guest
    /// agent reported and whose SSH port the host could open. `None` for a
    /// container, and for a VM the host cannot reach that way.
    pub address: Option<IpAddr>,
    /// The addresses the guest agent reported whose SSH port the host could
    /// not open, in the agent's order: the ones [`reach_directly`] tries from
    /// this computer. Empty when [`Self::address`] is set.
    pub unreached_addresses: Vec<IpAddr>,
    /// An address of [`Self::unreached_addresses`] whose SSH port this
    /// computer opened: the VM is reached there directly, without the host.
    /// Set by [`reach_directly`].
    pub direct_address: Option<IpAddr>,
    /// Whether the VM has a serial port, for `qm terminal`: `Some(false)` when
    /// its configuration was read and has none, `None` when it is not known
    /// (a stopped VM, a container, or an older host).
    pub has_serial: Option<bool>,
}

/// What [`parse_discovery_output`] found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Discovery {
    /// The node the discovery command ran on.
    pub local_node: String,
    /// The guests, ordered by `vmid`. Templates are left out.
    pub guests: Vec<ProxmoxGuest>,
    /// Resources that were skipped, one line each, for the user to read.
    pub warnings: Vec<String>,
    /// Which ways into a virtual machine the folder allows; see
    /// [`apply_routes`].
    pub routes: Routes,
    /// The address of each cluster node, by name, as the cluster knows it.
    /// A node's name need not resolve on another node, so the hop from the
    /// host to a guest on another node goes to this address.
    pub node_addresses: BTreeMap<String, IpAddr>,
    /// Whether [`Self::node_addresses`] is the cluster's whole node list
    /// (the output ended with `@@nodes ok`). When it is not, the refresh keeps
    /// the node connections it cannot account for.
    pub nodes_listed: bool,
    /// Whether the login is not root and reaches root through `sudo`.
    pub sudo: Option<Sudo>,
}

/// Which ways into a virtual machine a folder allows, from its
/// [`ProxmoxSource`]. Both are on by default.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Routes {
    /// SSH through the host as jump host, for a VM the host reaches.
    pub through_host: bool,
    /// The serial console, for a VM with no SSH route.
    pub serial_fallback: bool,
}

impl Default for Routes {
    fn default() -> Self {
        Self {
            through_host: true,
            serial_fallback: true,
        }
    }
}

impl From<&ProxmoxSource> for Routes {
    fn from(source: &ProxmoxSource) -> Self {
        Self {
            through_host: source.ssh_through_host,
            serial_fallback: source.serial_fallback,
        }
    }
}

/// Applies a folder's [`Routes`] to a discovery, before [`reach_directly`].
///
/// With SSH through the host off, the address the host reached becomes one to
/// try from this computer, so such a VM is opened directly when it can be.
pub fn apply_routes(discovery: &mut Discovery, routes: Routes) {
    discovery.routes = routes;
    if routes.through_host {
        return;
    }
    for guest in &mut discovery.guests {
        if let Some(address) = guest.address.take() {
            guest.unreached_addresses.insert(0, address);
        }
    }
}

/// One object of the `pvesh get /cluster/resources` array.
#[derive(Debug, Deserialize)]
struct RawResource {
    #[serde(rename = "type")]
    kind: String,
    vmid: Option<u32>,
    name: Option<String>,
    node: Option<String>,
    status: Option<String>,
    /// `1` for a template; absent or `0` otherwise.
    #[serde(default)]
    template: u8,
}

/// Reads the output of [`DISCOVERY_COMMAND`].
///
/// Templates cannot be started, so they are left out. A resource without a
/// `vmid` or with a node name that is not a plain host name is skipped with a
/// warning: the node name ends up in a shell command, and only a name made of
/// letters, digits, dots and hyphens is let through.
///
/// # Errors
///
/// Returns an error when the output is empty, the first line is not a node
/// name, or the rest is not the JSON array `pvesh` prints.
pub fn parse_discovery_output(output: &str) -> Result<Discovery, ProxmoxError> {
    let output = output.trim_start();
    if output.is_empty() {
        return Err(ProxmoxError::EmptyOutput);
    }
    let (mut first_line, mut rest) = output.split_once('\n').unwrap_or((output, ""));
    let mut sudo = None;
    if let Some(mode) = first_line.trim().strip_prefix(SUDO_MARKER.trim_end()) {
        sudo = Some(if mode.trim() == "nopasswd" {
            Sudo::NoPassword
        } else {
            Sudo::Password
        });
        (first_line, rest) = rest.split_once('\n').unwrap_or((rest, ""));
    }
    let local_node = first_line.trim();
    if !is_valid_node_name(local_node) {
        return Err(ProxmoxError::InvalidNodeName(local_node.to_string()));
    }
    let (json, mut agents) = split_agent_sections(rest);

    let raw: Vec<RawResource> =
        serde_json::from_str(json.trim()).map_err(|e| ProxmoxError::Parse(e.to_string()))?;

    let mut guests = Vec::with_capacity(raw.len());
    let mut warnings = Vec::new();
    for resource in raw {
        let kind = match resource.kind.as_str() {
            "qemu" => GuestKind::Vm,
            "lxc" => GuestKind::Container,
            _ => continue,
        };
        if resource.template != 0 {
            continue;
        }
        let Some(vmid) = resource.vmid else {
            warnings.push(format!("A {} without an id was skipped", resource.kind));
            continue;
        };
        let node = resource.node.unwrap_or_default();
        if !is_valid_node_name(&node) {
            warnings.push(format!("Guest {vmid}: skipped: invalid node name '{node}'"));
            continue;
        }
        guests.push(ProxmoxGuest {
            vmid,
            name: resource
                .name
                .map(|n| n.trim().to_string())
                .filter(|n| !n.is_empty()),
            node,
            kind,
            status: resource.status,
            address: match kind {
                GuestKind::Vm => agents.reached.get(&vmid).copied(),
                GuestKind::Container => None,
            },
            unreached_addresses: match kind {
                GuestKind::Vm => agents.unreached.remove(&vmid).unwrap_or_default(),
                GuestKind::Container => Vec::new(),
            },
            direct_address: None,
            has_serial: match kind {
                GuestKind::Vm => agents.serial.get(&vmid).copied(),
                GuestKind::Container => None,
            },
        });
    }
    guests.sort_by_key(|g| g.vmid);

    Ok(Discovery {
        local_node: local_node.to_string(),
        guests,
        warnings,
        routes: Routes::default(),
        node_addresses: agents.nodes,
        nodes_listed: agents.nodes_listed,
        sudo,
    })
}

/// What the discovery found out about the running VMs, by VM id.
#[derive(Debug, Default)]
struct AgentSections {
    /// The first address the guest agent reported whose SSH port the host
    /// reached.
    reached: HashMap<u32, IpAddr>,
    /// For a VM with no such address, the addresses the agent reported.
    unreached: HashMap<u32, Vec<IpAddr>>,
    /// Whether the VM has a serial port.
    serial: HashMap<u32, bool>,
    /// The cluster's nodes and their addresses.
    nodes: BTreeMap<String, IpAddr>,
    /// Whether the node list was read in full.
    nodes_listed: bool,
}

/// Splits the text after the node name into the resource list and what the
/// `@@` lines say about the running VMs: the addresses their guest agents
/// report (see [`agent_addresses`]), which of them the host reached, and
/// whether each VM has a serial port.
fn split_agent_sections(text: &str) -> (&str, AgentSections) {
    let start = if text.starts_with("@@") {
        Some(0)
    } else {
        text.find("\n@@").map(|at| at + 1)
    };
    let Some(start) = start else {
        return (text, AgentSections::default());
    };
    let mut reported: HashMap<u32, Vec<IpAddr>> = HashMap::new();
    let mut reachable: HashMap<u32, Vec<IpAddr>> = HashMap::new();
    let mut serial = HashMap::new();
    let mut nodes = BTreeMap::new();
    let mut nodes_listed = false;
    let mut lines = text[start..].lines().peekable();
    while let Some(line) = lines.next() {
        if let Some(vmid) = line.strip_prefix(AGENT_MARKER) {
            let mut body = String::new();
            while let Some(next) = lines.peek() {
                if next.starts_with("@@") {
                    break;
                }
                body.push_str(next);
                body.push('\n');
                lines.next();
            }
            if let Ok(vmid) = vmid.trim().parse::<u32>() {
                reported.insert(vmid, agent_addresses(&body));
            }
        } else if let Some(rest) = line.strip_prefix(SSH_MARKER) {
            let mut fields = rest.split_whitespace();
            if let Some(Ok(vmid)) = fields.next().map(str::parse::<u32>) {
                reachable.insert(
                    vmid,
                    fields.filter_map(|a| a.parse::<IpAddr>().ok()).collect(),
                );
            }
        } else if line.trim_end() == NODES_OK_MARKER {
            nodes_listed = true;
        } else if let Some(rest) = line.strip_prefix(NODE_MARKER) {
            let mut fields = rest.split_whitespace();
            if let (Some(name), Some(Ok(address))) =
                (fields.next(), fields.next().map(str::parse::<IpAddr>))
                && is_valid_node_name(name)
            {
                nodes.insert(name.to_string(), address);
            }
        } else if let Some(rest) = line.strip_prefix(SERIAL_MARKER) {
            let mut fields = rest.split_whitespace();
            if let (Some(Ok(vmid)), Some(answer)) =
                (fields.next().map(str::parse::<u32>), fields.next())
            {
                match answer {
                    "yes" => {
                        serial.insert(vmid, true);
                    }
                    "no" => {
                        serial.insert(vmid, false);
                    }
                    _ => {}
                }
            }
        }
    }
    let mut sections = AgentSections {
        serial,
        nodes,
        nodes_listed,
        ..AgentSections::default()
    };
    for (vmid, candidates) in reported {
        let open = reachable.get(&vmid);
        match candidates
            .iter()
            .find(|address| open.is_some_and(|open| open.contains(address)))
        {
            Some(address) => {
                sections.reached.insert(vmid, *address);
            }
            None if !candidates.is_empty() => {
                sections.unreached.insert(vmid, candidates);
            }
            None => {}
        }
    }
    (&text[..start], sections)
}

/// For each VM the host could not reach over SSH, the first address its guest
/// agent reported whose SSH port `reachable` opens from this computer.
///
/// On a network split by VLANs or firewalls the host often cannot reach a VM
/// that the user's own machine can. The addresses are tried in parallel, one thread
/// per VM, so a refresh waits for the slowest VM and not for their sum.
pub fn reach_directly<F>(discovery: &mut Discovery, reachable: F)
where
    F: Fn(IpAddr) -> bool + Sync,
{
    let reachable = &reachable;
    std::thread::scope(|scope| {
        for guest in discovery
            .guests
            .iter_mut()
            .filter(|g| g.address.is_none() && !g.unreached_addresses.is_empty())
        {
            scope.spawn(move || {
                guest.direct_address = guest
                    .unreached_addresses
                    .iter()
                    .copied()
                    .find(|address| reachable(*address));
            });
        }
    });
}

/// The addresses a VM's guest agent reports in its `network-get-interfaces`
/// answer that the host could reach: IPv4 only (the host only probes those),
/// not loopback, link-local or unspecified, and not on the interfaces of
/// containers and bridges inside the VM (`docker0`, `veth…`, `br-…`, …), in
/// the order the agent lists them. Anything that is not the expected JSON
/// gives none.
fn agent_addresses(body: &str) -> Vec<IpAddr> {
    const INNER: [&str; 6] = ["lo", "docker", "br-", "veth", "virbr", "cni"];
    let Ok(value) = serde_json::from_str::<serde_json::Value>(body.trim()) else {
        return Vec::new();
    };
    let Some(interfaces) = value.get("result").unwrap_or(&value).as_array() else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for interface in interfaces {
        let name = interface.get("name").and_then(|n| n.as_str()).unwrap_or("");
        if INNER.iter().any(|prefix| name.starts_with(prefix)) {
            continue;
        }
        let addresses = interface
            .get("ip-addresses")
            .and_then(|a| a.as_array())
            .into_iter()
            .flatten();
        for address in addresses {
            if let Some(IpAddr::V4(v4)) = address
                .get("ip-address")
                .and_then(|a| a.as_str())
                .and_then(|a| a.parse::<IpAddr>().ok())
                && !v4.is_loopback()
                && !v4.is_link_local()
                && !v4.is_unspecified()
            {
                found.push(IpAddr::V4(v4));
            }
        }
    }
    found
}

/// Whether `name` is a plain host name: letters, digits, dots and hyphens,
/// not starting with a hyphen or a dot. This is what keeps a node name safe to
/// put in a shell command.
fn is_valid_node_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 253
        && !name.starts_with(['-', '.'])
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.')
}

/// The shell command that opens the guest's console on the Proxmox host.
///
/// A guest on another node is reached through that node: cluster nodes trust
/// each other's root key, so the hop needs no password. Like Proxmox itself,
/// it goes to the node's address in the cluster, with the node's name as the
/// host key alias, since the name need not resolve on the host, and checks
/// the node's key against the cluster's own list,
/// `/etc/pve/nodes/<node>/ssh_known_hosts`, when the host has it. That list
/// is only read: a key missing from it fails the hop instead of being added
/// to the cluster's files. The command is
/// `exec`ed so that leaving the console ends the session instead of leaving
/// the user on the host's shell. A login that is not root (see
/// [`Discovery::sudo`]) runs it all through `sudo`.
#[must_use]
pub fn console_command(guest: &ProxmoxGuest, discovery: &Discovery) -> String {
    let command = root_console_command(guest, discovery);
    if discovery.sudo.is_some() {
        // The whole command runs as root, so the hop to another node uses
        // root's cluster key as it does for a root login.
        format!("exec sudo sh -c {}", shell_words::quote(&command))
    } else {
        command
    }
}

/// [`console_command`] for a login that is root already.
fn root_console_command(guest: &ProxmoxGuest, discovery: &Discovery) -> String {
    let console = match guest.kind {
        GuestKind::Container => format!("pct enter {}", guest.vmid),
        GuestKind::Vm => format!("qm terminal {}", guest.vmid),
    };
    if guest.node == discovery.local_node {
        return format!("exec {console}");
    }
    let node = &guest.node;
    let hop = format!("ssh -t -o HostKeyAlias={node}");
    let pinned = format!(
        "k=/etc/pve/nodes/{node}/ssh_known_hosts; [ -r $k ] && exec {hop} -o UserKnownHostsFile=$k -o GlobalKnownHostsFile=none -o StrictHostKeyChecking=yes"
    );
    if let Some(address) = discovery.node_addresses.get(node) {
        format!("{pinned} {address} {console}; exec {hop} {address} {console}")
    } else {
        // The node's address is not known, so its name has to resolve on the
        // host (the cluster needs that as well). The key is still checked
        // against the cluster's list, and a key it lacks fails the hop with
        // ssh's own message instead of asking "yes/no" in the console.
        format!(
            "{pinned} {node} {console}; exec {hop} -o StrictHostKeyChecking=yes {node} {console}"
        )
    }
}

/// The name a guest's connection shows in the sidebar, e.g. `web (101)`.
#[must_use]
pub fn display_name(guest: &ProxmoxGuest) -> String {
    match &guest.name {
        Some(name) => format!("{name} ({})", guest.vmid),
        None => match guest.kind {
            GuestKind::Container => format!("CT {}", guest.vmid),
            GuestKind::Vm => format!("VM {}", guest.vmid),
        },
    }
}

/// Icon of a node's sub-folder: the theme's server.
pub const NODE_ICON: &str = "network-server-symbolic";

/// Icon of a guest's connection: the theme's package for a container, its
/// computer for a virtual machine. Both are in Adwaita and the freedesktop
/// naming spec, so every icon theme has them.
#[must_use]
pub const fn guest_icon(kind: GuestKind) -> &'static str {
    match kind {
        GuestKind::Container => "package-x-generic-symbolic",
        GuestKind::Vm => "computer-symbolic",
    }
}

/// The connection variable a virtual machine's console login sends as the
/// user name. Its password is the connection's own password.
pub const VM_USER_VARIABLE: &str = "vm_user";

/// The rules that log in at a virtual machine's serial console.
///
/// They wake the console with Enter once `qm terminal` is up (a serial console prints nothing until then),
/// answer `login:` with [`VM_USER_VARIABLE`] and the password prompt with the
/// connection's password. A rule whose value is not set is skipped, which
/// leaves that prompt to the user.
#[must_use]
pub fn serial_login_automation() -> AutomationConfig {
    serial_login_rules(true)
}

/// The serial console rules, with the password rule or without it. Through
/// a `sudo` that asks for a password the connection's password is the folder
/// user's, for `sudo`, so the VM's own password is left to the user.
fn serial_login_rules(answer_password: bool) -> AutomationConfig {
    let mut wake = ExpectRule::new(r"press Ctrl\+O to exit", "\\n");
    wake.priority = 30;
    let mut user = ExpectRule::new(r"(?i)login: *$", format!("${{{VM_USER_VARIABLE}}}\\n"));
    user.priority = 20;
    let mut password = ExpectRule::new(r"(?i)password: *$", ELEVATED_RESPONSE_TEMPLATE);
    password.priority = 10;
    let mut expect_rules = vec![wake, user];
    if answer_password {
        expect_rules.push(password);
    }
    AutomationConfig {
        expect_rules,
        ..AutomationConfig::default()
    }
}

/// How long the rule that answers the host's `sudo` stays armed: long enough
/// for a slow login, short enough that it is gone before the guest's own
/// prompts appear.
const SUDO_RULE_TIMEOUT_MS: u32 = 20_000;

/// The rule that answers the host's `sudo` prompt with the folder's password,
/// for a console that goes through a `sudo` asking for one.
///
/// A one-shot rule rather than Inject Password at Escalation Prompts: that
/// would keep answering for the whole session, so a `sudo` or a `Password:`
/// prompt inside the guest would get the host user's password. This rule
/// answers `sudo`'s prompt once and is dropped after
/// [`SUDO_RULE_TIMEOUT_MS`] if it never fires.
fn sudo_password_rule(discovery: &Discovery) -> Option<ExpectRule> {
    (discovery.sudo == Some(Sudo::Password)).then(|| {
        let mut rule = ExpectRule::new(
            crate::models::ElevatedCredentials::sudo_prompt_pattern(),
            ELEVATED_RESPONSE_TEMPLATE,
        )
        .with_timeout(SUDO_RULE_TIMEOUT_MS);
        rule.priority = 40;
        rule.delay_ms = Some(100);
        rule
    })
}

/// Why a virtual machine cannot be opened, and what would fix it: no address
/// of it was reached over SSH, and it has no serial port or the folder does
/// not fall back to it. Made of the VM id and addresses only, with no single
/// quote, so it is safe inside single quotes in a shell command.
fn no_way_in(guest: &ProxmoxGuest, routes: Routes) -> String {
    let vmid = guest.vmid;
    let reason = if guest.unreached_addresses.is_empty() {
        "its QEMU guest agent reports no address".to_string()
    } else {
        let addresses: Vec<String> = guest
            .unreached_addresses
            .iter()
            .map(ToString::to_string)
            .collect();
        let who = if routes.through_host {
            "neither the Proxmox host nor this computer can"
        } else {
            "this computer cannot"
        };
        format!("{who} open port 22 on {}", addresses.join(", "))
    };
    let from = if routes.through_host {
        "from the host or from this computer"
    } else {
        "from this computer"
    };
    let (no_console, console_fix) = if routes.serial_fallback {
        (
            "it has no serial port",
            format!(
                "or add a serial port with qm set {vmid} --serial0 socket and stop and start the VM"
            ),
        )
    } else {
        (
            "the serial console fallback is off for this folder",
            "or turn on Serial Console Fallback in the folder settings".to_string(),
        )
    };
    format!(
        "VM {vmid} cannot be opened: {reason}, and {no_console}. Make its SSH port reachable {from} (with the QEMU guest agent running), {console_fix}; then refresh the folder."
    )
}

/// Points a virtual machine's entry at the way into it (see
/// [`discovery_to_entries`]) and returns its description.
fn route_vm(
    entry: &mut DynamicConnectionEntry,
    guest: &ProxmoxGuest,
    discovery: &Discovery,
    description: &str,
) -> String {
    let local_node = discovery.local_node.as_str();
    let ssh_to = |entry: &mut DynamicConnectionEntry, address: IpAddr| {
        entry.tags.extend(["vm".to_string(), "ssh".to_string()]);
        entry.host = address.to_string();
        entry.port = Some(22);
        entry.username = Some(format!("${{{VM_USER_VARIABLE}}}"));
    };
    let login_hint = format!(
        "set the VM's user in the {VM_USER_VARIABLE} variable and its password on this connection"
    );
    if let Some(address) = guest.address {
        ssh_to(entry, address);
        entry.jump_host = Some(local_node.to_string());
        return format!("{description}. SSH to {address} through {local_node}; {login_hint}");
    }
    if let Some(address) = guest.direct_address {
        ssh_to(entry, address);
        return format!(
            "{description}. SSH to {address} directly ({local_node} cannot reach it); {login_hint}"
        );
    }
    if guest.has_serial == Some(false) || !discovery.routes.serial_fallback {
        entry
            .tags
            .extend(["vm".to_string(), "unreachable".to_string()]);
        let message = no_way_in(guest, discovery.routes);
        entry.protocol_config = Some(ProtocolConfig::Ssh(SshConfig {
            key_source: SshKeySource::Inherit,
            startup_command: Some(format!("printf '%s\\n' '{message}'")),
            ..SshConfig::default()
        }));
        return format!("{description}. {message}");
    }
    entry.tags.extend(["vm".to_string(), "serial".to_string()]);
    let sudo_password = discovery.sudo == Some(Sudo::Password);
    // The folder's key logs in to the host; the connection's own password is
    // the VM's, typed at the console's prompt. Through a `sudo` that asks for
    // a password the connection takes the folder's password for it instead
    // (one rule answers the host's prompt once), and the VM's password is
    // typed by the user.
    entry.protocol_config = Some(ProtocolConfig::Ssh(SshConfig {
        key_source: SshKeySource::Inherit,
        startup_command: Some(console_command(guest, discovery)),
        ..SshConfig::default()
    }));
    entry.inherit_credentials = sudo_password;
    let mut automation = serial_login_rules(!sudo_password);
    automation
        .expect_rules
        .extend(sudo_password_rule(discovery));
    entry.automation = Some(automation);
    let login_hint = if sudo_password {
        format!(
            "set the VM's user in the {VM_USER_VARIABLE} variable and type its password at the console (the folder's password answers sudo)"
        )
    } else {
        login_hint
    };
    format!(
        "{description}. Serial console (the VM needs a serial port; Ctrl+O leaves it): {login_hint}"
    )
}

/// The SSH connection of a cluster node, with the folder's credentials, in
/// the node's sub-folder when the cluster has more than one node.
fn node_entry(
    name: &str,
    host: String,
    port: u16,
    username: Option<&str>,
    multi_node: bool,
    jump_host: Option<String>,
    description: String,
) -> DynamicConnectionEntry {
    DynamicConnectionEntry {
        name: name.to_string(),
        host,
        port: Some(port),
        protocol: "ssh".to_string(),
        username: username.map(str::to_string),
        group: multi_node.then(|| name.to_string()),
        tags: vec!["proxmox".to_string(), "node".to_string()],
        description: Some(description),
        protocol_config: Some(ProtocolConfig::Ssh(SshConfig {
            key_source: SshKeySource::Inherit,
            ..SshConfig::default()
        })),
        inherit_credentials: true,
        icon: Some(NODE_ICON.to_string()),
        group_icon: multi_node.then(|| NODE_ICON.to_string()),
        offer_as_jump_host: None,
        stable_id: Some(format!("proxmox-node:{name}")),
        jump_host,
        automation: None,
        standalone: true,
    }
}

/// Turns a discovery into dynamic-folder entries.
///
/// - The host itself: an SSH connection with the folder's credentials, a shell
///   on the node and the jump host of the virtual machines below.
/// - Every other node in [`Discovery::node_addresses`]: the same, at that
///   address, with the host as jump host.
/// - A container: an SSH connection to the host, with the folder's
///   credentials, whose startup command is `pct enter`.
/// - A virtual machine the host reaches over SSH ([`ProxmoxGuest::address`]):
///   an SSH connection to that address through the host, which logs in with
///   the user in [`VM_USER_VARIABLE`] and the connection's own password.
/// - A virtual machine this computer reaches but the host does not
///   ([`ProxmoxGuest::direct_address`]): the same, without the jump host.
/// - A virtual machine with neither and no serial port
///   ([`ProxmoxGuest::has_serial`] is `Some(false)`), or with neither when the
///   folder's [`Routes::serial_fallback`] is off: a connection to the host
///   that only prints why the VM cannot be opened and what would fix it.
/// - Any other virtual machine: an SSH connection to the host, with the
///   folder's key, whose startup command is `qm terminal`, logged in at the
///   serial console by [`serial_login_automation`] with the same user and
///   password.
///
/// Every guest keeps its connection across refreshes through its VM id
/// (`stable_id`), so the credentials set on it stay. When the guests run on
/// more than one node, each node gets its own sub-folder.
#[must_use]
pub fn discovery_to_entries(
    discovery: &Discovery,
    host: &str,
    port: u16,
    username: Option<&str>,
) -> Vec<DynamicConnectionEntry> {
    let multi_node = discovery
        .guests
        .iter()
        .map(|g| &g.node)
        .chain(discovery.node_addresses.keys())
        .any(|n| *n != discovery.local_node);
    let node_group = |node: &str| multi_node.then(|| node.to_string());
    let node_icon = multi_node.then(|| NODE_ICON.to_string());

    let node = node_entry(
        &discovery.local_node,
        host.to_string(),
        port,
        username,
        multi_node,
        None,
        format!(
            "Proxmox VE node {}: the jump host of the virtual machines",
            discovery.local_node
        ),
    );

    let guests = discovery.guests.iter().map(|guest| {
        let mut description = match guest.kind {
            GuestKind::Container => format!("Container {} on node {}", guest.vmid, guest.node),
            GuestKind::Vm => format!("Virtual machine {} on node {}", guest.vmid, guest.node),
        };
        if let Some(status) = &guest.status {
            description = format!("{description} ({status})");
        }
        let mut entry = DynamicConnectionEntry {
            name: display_name(guest),
            host: host.to_string(),
            port: Some(port),
            protocol: "ssh".to_string(),
            username: username.map(str::to_string),
            group: node_group(&guest.node),
            tags: vec!["proxmox".to_string()],
            description: None,
            protocol_config: None,
            inherit_credentials: false,
            icon: Some(guest_icon(guest.kind).to_string()),
            group_icon: node_icon.clone(),
            // A guest is no gateway to anything else.
            offer_as_jump_host: Some(false),
            stable_id: Some(format!("proxmox:{}", guest.vmid)),
            standalone: false,
            jump_host: None,
            automation: None,
        };
        let console = |key_source| {
            Some(ProtocolConfig::Ssh(SshConfig {
                key_source,
                startup_command: Some(console_command(guest, discovery)),
                ..SshConfig::default()
            }))
        };
        match guest.kind {
            GuestKind::Container => {
                entry.tags.push("container".to_string());
                entry.protocol_config = console(SshKeySource::Inherit);
                entry.inherit_credentials = true;
                entry.automation = sudo_password_rule(discovery).map(|rule| AutomationConfig {
                    expect_rules: vec![rule],
                    ..AutomationConfig::default()
                });
            }
            GuestKind::Vm => {
                description = route_vm(&mut entry, guest, discovery, &description);
            }
        }
        entry.description = Some(description);
        entry
    });

    // The other nodes of the cluster, each in its own sub-folder next to its
    // guests, reached through the host at their cluster address.
    let peers = discovery
        .node_addresses
        .iter()
        .filter(|(name, _)| **name != discovery.local_node)
        .map(|(name, address)| {
            node_entry(
                name,
                address.to_string(),
                port,
                username,
                multi_node,
                Some(discovery.local_node.clone()),
                format!("Proxmox VE node {name}, through {}", discovery.local_node),
            )
        })
        .collect::<Vec<_>>();

    std::iter::once(node).chain(peers).chain(guests).collect()
}

/// The credentials a discovery logs in with, resolved from the folder.
#[derive(Debug, Default)]
pub struct SshLogin {
    /// Private key file
    pub identity_file: Option<String>,
    /// Password, handed to ssh through `SSH_ASKPASS`
    pub password: Option<SecretString>,
    /// Jump host chain, target-first, comma-separated
    pub jump_host: Option<String>,
    /// The ssh-agent socket to use, if not the default one
    pub agent_socket: Option<String>,
}

/// A stand-in for the connections of the folder `group_id`.
///
/// It is an SSH connection to the Proxmox host placed in the folder, set to
/// inherit its key and password, as the generated guest connections are. The
/// usual resolvers then give the credentials the discovery should log in with.
#[must_use]
pub fn folder_probe(source: &ProxmoxSource, group_id: uuid::Uuid) -> crate::models::Connection {
    let mut conn =
        crate::models::Connection::new_ssh(source.host.clone(), source.host.clone(), source.port);
    conn.group_id = Some(group_id);
    conn.username.clone_from(&source.username);
    conn.password_source = crate::models::PasswordSource::Inherit;
    if let ProtocolConfig::Ssh(ref mut ssh) = conn.protocol_config {
        ssh.key_source = SshKeySource::Inherit;
    }
    conn
}

/// The key, agent and jump host the folder's connections inherit, for the
/// discovery. The password is left out: it comes from the secret backend,
/// which the caller reads with [`folder_probe`].
///
/// A jump host chosen as a saved connection is reached as `user@host:port`;
/// one that needs its own password is not supported here.
#[must_use]
pub fn folder_login(
    probe: &crate::models::Connection,
    groups: &[crate::models::ConnectionGroup],
    connections: &[crate::models::Connection],
    network: &crate::config::NetworkSettings,
) -> SshLogin {
    use crate::connection::ssh_inheritance as inherit;

    let identity_file = inherit::resolve_ssh_key_path(probe, groups)
        .and_then(|p| crate::resolve_key_path(&p))
        .map(|p| p.to_string_lossy().into_owned());
    let jump_host = inherit::resolve_ssh_proxy_jump(probe, groups, network).or_else(|| {
        let id = inherit::resolve_ssh_jump_host_id(probe, groups, network)?;
        let jump = connections.iter().find(|c| c.id == id)?;
        let user = jump
            .username
            .as_deref()
            .map(|u| format!("{u}@"))
            .unwrap_or_default();
        Some(format!("{user}{}:{}", jump.host, jump.port))
    });
    SshLogin {
        identity_file,
        password: None,
        jump_host,
        agent_socket: inherit::resolve_ssh_agent_socket(probe, groups),
    }
}

/// How long a refresh waits for a VM's SSH port when it tries the VM from this
/// computer, as the host does for its own probes.
const DIRECT_PROBE_TIMEOUT_SECS: u32 = 2;

/// What `discover` writes to the command's standard input: the folder's
/// password for `sudo -S`, except for a login that is `root`, which never
/// meets `sudo`.
///
/// ponytail: the client cannot know whether `sudo` will ask. A login that is
/// not named `root` but is root, or whose `sudo -n` passes, still sends the
/// password into the encrypted channel, where nothing reads it. Two ssh calls
/// (probe `sudo -n`, then retry) would close that; not worth a second login.
fn sudo_input<'a>(source: &ProxmoxSource, login: &'a SshLogin) -> Option<&'a SecretString> {
    if source.username.as_deref() == Some("root") {
        None
    } else {
        login.password.as_ref()
    }
}

/// Lists the guests of `source` over SSH and turns them into entries.
///
/// # Errors
///
/// Returns [`DynamicFolderError::ProxmoxHostKeyChanged`] when the key of the
/// host or a jump host changed, and [`DynamicFolderError::Proxmox`] with a
/// message saying what to do when the host cannot be reached, refuses the login, does not know
/// `pvesh` or returns something else than its guest list.
pub async fn discover(
    source: &ProxmoxSource,
    login: &SshLogin,
    timeout: Duration,
) -> Result<DynamicFolderResult, DynamicFolderError> {
    let start = Instant::now();
    source
        .validate()
        .map_err(|e| DynamicFolderError::Proxmox(e.to_string()))?;
    let target = crate::monitoring::ExecTarget {
        host: source.host.clone(),
        port: source.port,
        username: source.username.clone(),
        identity_file: login.identity_file.clone(),
        jump_host: login.jump_host.clone(),
        agent_socket: login.agent_socket.clone(),
    };
    let output = crate::monitoring::ssh_exec_once(
        &target,
        login.password.as_ref(),
        &discovery_command(),
        timeout,
        sudo_input(source, login),
    )
    .await
    .map_err(|e| match e {
        crate::monitoring::SshExecError::HostKeyChanged { change, output } => {
            DynamicFolderError::ProxmoxHostKeyChanged {
                change,
                message: explain_ssh_failure(&source.host, &output),
            }
        }
        crate::monitoring::SshExecError::Failed(output) => {
            DynamicFolderError::Proxmox(explain_ssh_failure(&source.host, &output))
        }
    })?;

    let mut discovery =
        parse_discovery_output(&output).map_err(|e| DynamicFolderError::Proxmox(e.to_string()))?;
    apply_routes(&mut discovery, Routes::from(source));
    // A VM the host could not reach may still be reachable from here; the
    // probes block, so they run off the async runtime.
    if discovery
        .guests
        .iter()
        .any(|g| g.address.is_none() && !g.unreached_addresses.is_empty())
    {
        discovery = tokio::task::spawn_blocking(move || {
            reach_directly(&mut discovery, |address| {
                matches!(
                    crate::connection::check_port(
                        &address.to_string(),
                        22,
                        DIRECT_PROBE_TIMEOUT_SECS
                    ),
                    Ok(crate::connection::PortCheckResult::Open)
                )
            });
            discovery
        })
        .await
        .map_err(|e| DynamicFolderError::Proxmox(e.to_string()))?;
    }
    let entries = discovery_to_entries(
        &discovery,
        &source.host,
        source.port,
        source.username.as_deref(),
    );
    let mut warnings = discovery.warnings;
    if !discovery.nodes_listed {
        warnings.push(
            "The cluster's node list could not be read, so no node connection was removed"
                .to_string(),
        );
    }
    Ok(DynamicFolderResult {
        entries,
        warnings,
        duration: start.elapsed(),
        keep_unlisted_standalone: !discovery.nodes_listed,
    })
}

/// Turns ssh's error output into a sentence that says what to do.
///
/// The raw message is kept at the end, so nothing ssh said is lost.
#[must_use]
pub fn explain_ssh_failure(host: &str, error: &str) -> String {
    // The line the discovery prints before sudo runs is for the parser, not
    // for the user; a failed command's output carries it along.
    let error = &error
        .replace(&format!("{SUDO_MARKER}nopasswd"), "")
        .replace(&format!("{SUDO_MARKER}password"), "");
    // A changed key also prints "Host key verification failed", so it is
    // tested first.
    let hint = if crate::ssh_host_key::is_changed_host_key(error) {
        format!("The host key of {host} has changed. Check the host, then update known_hosts")
    } else if error.contains("Host key verification failed") {
        format!(
            "The host key of {host} is not known yet. Connect to {host} once over SSH and accept its key, then refresh"
        )
    } else if error.contains("Permission denied") {
        format!(
            "{host} refused the login. Set a key or a stored password on this folder, and log in as root or as a user that may use sudo"
        )
    } else if error.contains("incorrect password attempt")
        || error.contains("incorrect authentication attempt")
        || error.contains("Sorry, try again")
    {
        // Before the missing-password check: sudo -S asks again after a wrong
        // password, finds no more input and says that too.
        format!(
            "sudo on {host} refused the folder's password. Check the password stored on this folder"
        )
    } else if error.contains("a password is required") || error.contains("no password was provided")
    {
        format!(
            "sudo on {host} asks for a password and this folder has none. Store the user's password on this folder, allow the user to run sudo without one, or log in as root"
        )
    } else if error.contains("is not in the sudoers file")
        || error.contains("is not allowed to run sudo")
        || error.contains("may not run sudo")
    {
        format!(
            "The user may not use sudo on {host}, and pct and qm need root. Log in as root or as a user that may use sudo"
        )
    } else if error.contains("pvesh: command not found") || error.contains("pvesh: not found") {
        format!("{host} has no pvesh command: it does not look like a Proxmox VE node")
    } else if error.contains("Could not resolve hostname") {
        format!("The host name {host} cannot be resolved")
    } else if error.contains("timed out after") {
        // The folder's own timeout, not the network's: the host may well be
        // reachable and only slow to list its guests.
        format!(
            "Listing the guests of {host} took longer than this folder's timeout. Raise the timeout in the folder settings, or check that {host} answers over SSH"
        )
    } else if error.contains("Connection refused")
        || error.contains("Connection timed out")
        || error.contains("No route to host")
    {
        format!("{host} cannot be reached over SSH")
    } else {
        format!("Listing the guests of {host} failed")
    };
    format!("{hint} ({})", error.trim())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"pve1
[{"id":"lxc/101","type":"lxc","vmid":101,"name":"web","node":"pve1","status":"running","template":0},
 {"id":"qemu/100","type":"qemu","vmid":100,"name":"db","node":"pve2","status":"stopped"},
 {"id":"qemu/9000","type":"qemu","vmid":9000,"name":"tpl","node":"pve1","template":1},
 {"id":"storage/pve1/local","type":"storage","node":"pve1"}]
"#;

    #[test]
    fn parses_guests_and_skips_templates_and_storage() {
        let d = parse_discovery_output(SAMPLE).unwrap();
        assert_eq!(d.local_node, "pve1");
        assert_eq!(d.guests.len(), 2);
        assert_eq!(d.guests[0].vmid, 100);
        assert_eq!(d.guests[0].kind, GuestKind::Vm);
        assert_eq!(d.guests[0].node, "pve2");
        assert_eq!(d.guests[1].vmid, 101);
        assert_eq!(d.guests[1].kind, GuestKind::Container);
        assert!(d.warnings.is_empty());
    }

    #[test]
    fn empty_cluster_is_not_an_error() {
        let d = parse_discovery_output("pve\n[]\n").unwrap();
        assert!(d.guests.is_empty());
    }

    #[test]
    fn rejects_empty_output_and_bad_json() {
        assert_eq!(
            parse_discovery_output("  \n"),
            Err(ProxmoxError::EmptyOutput)
        );
        assert!(matches!(
            parse_discovery_output("pve\nbash: pvesh: command not found"),
            Err(ProxmoxError::Parse(_))
        ));
    }

    #[test]
    fn rejects_a_node_name_that_is_not_a_host_name() {
        assert!(matches!(
            parse_discovery_output("pve; rm -rf /\n[]"),
            Err(ProxmoxError::InvalidNodeName(_))
        ));
    }

    #[test]
    fn skips_a_guest_whose_node_name_would_be_unsafe_in_a_shell() {
        let out = r#"pve
[{"type":"lxc","vmid":5,"node":"x;reboot"},{"type":"lxc","vmid":6,"node":"-oProxyCommand=x"}]"#;
        let d = parse_discovery_output(out).unwrap();
        assert!(d.guests.is_empty());
        assert_eq!(d.warnings.len(), 2);
    }

    #[test]
    fn console_commands_for_local_and_remote_guests() {
        let d = parse_discovery_output(SAMPLE).unwrap();
        let vm_remote = &d.guests[0];
        let ct_local = &d.guests[1];
        assert_eq!(console_command(ct_local, &d), "exec pct enter 101");
        assert_eq!(
            console_command(vm_remote, &d),
            "k=/etc/pve/nodes/pve2/ssh_known_hosts; [ -r $k ] && exec ssh -t -o HostKeyAlias=pve2 -o UserKnownHostsFile=$k -o GlobalKnownHostsFile=none -o StrictHostKeyChecking=yes pve2 qm terminal 100; exec ssh -t -o HostKeyAlias=pve2 -o StrictHostKeyChecking=yes pve2 qm terminal 100",
            "no cluster address known"
        );
        let on_pve2 = Discovery {
            local_node: "pve2".into(),
            ..d.clone()
        };
        assert_eq!(console_command(vm_remote, &on_pve2), "exec qm terminal 100");
    }

    const CLUSTER: &str = r#"pve1
[{"type":"lxc","vmid":101,"name":"web","node":"pve1","status":"running"},
 {"type":"lxc","vmid":110,"name":"mon","node":"pve2","status":"running"}]
@@node pve1 198.51.100.1
@@node pve2 198.51.100.2
@@node pve3 198.51.100.3
@@node bad;name 198.51.100.9
@@node pve4 not-an-address
"#;

    #[test]
    fn only_a_node_list_that_ends_with_its_marker_is_complete() {
        assert!(
            !parse_discovery_output(CLUSTER).unwrap().nodes_listed,
            "no marker: the list may be cut short"
        );
        let full = format!("{CLUSTER}{NODES_OK_MARKER}\n");
        let d = parse_discovery_output(&full).unwrap();
        assert!(d.nodes_listed);
        assert_eq!(d.node_addresses.len(), 3);

        // A host whose list names no other node: complete, and empty of peers.
        let alone = format!("pve1\n[]\n{NODES_OK_MARKER}\n");
        let d = parse_discovery_output(&alone).unwrap();
        assert!(d.nodes_listed);
        assert!(d.node_addresses.is_empty());
        let entries = discovery_to_entries(&d, "pve", 22, Some("root"));
        assert_eq!(entries.len(), 1, "the host only");
        assert!(entries[0].standalone);
    }

    #[test]
    fn the_discovery_marks_the_end_of_the_node_list() {
        assert!(DISCOVERY_COMMAND.contains("/etc/pve/.members 2>/dev/null && echo '@@nodes ok'"));
        assert!(
            DISCOVERY_COMMAND.ends_with("\nexit 0\n"),
            "an unreadable node list must not fail the refresh"
        );
    }

    #[test]
    fn a_guest_on_another_node_is_reached_at_its_cluster_address() {
        let d = parse_discovery_output(CLUSTER).unwrap();
        assert_eq!(
            d.node_addresses.keys().collect::<Vec<_>>(),
            ["pve1", "pve2", "pve3"],
            "an invalid name or address is left out"
        );
        let mon = d.guests.iter().find(|g| g.vmid == 110).unwrap();
        assert_eq!(
            console_command(mon, &d),
            "k=/etc/pve/nodes/pve2/ssh_known_hosts; [ -r $k ] && exec ssh -t -o HostKeyAlias=pve2 \
             -o UserKnownHostsFile=$k -o GlobalKnownHostsFile=none -o StrictHostKeyChecking=yes \
             198.51.100.2 pct enter 110; exec ssh -t -o HostKeyAlias=pve2 198.51.100.2 pct enter 110"
        );
    }

    #[test]
    fn every_cluster_node_gets_a_connection_through_the_host() {
        let d = parse_discovery_output(CLUSTER).unwrap();
        let entries = discovery_to_entries(&d, "pve.example", 22, Some("root"));
        let nodes: Vec<_> = entries
            .iter()
            .filter(|e| e.tags.contains(&"node".to_string()))
            .map(|e| {
                (
                    e.name.as_str(),
                    e.host.as_str(),
                    e.group.as_deref(),
                    e.jump_host.as_deref(),
                )
            })
            .collect();
        assert_eq!(
            nodes,
            [
                ("pve1", "pve.example", Some("pve1"), None),
                ("pve2", "198.51.100.2", Some("pve2"), Some("pve1")),
                ("pve3", "198.51.100.3", Some("pve3"), Some("pve1")),
            ]
        );
    }

    #[test]
    fn display_names() {
        let mut g = ProxmoxGuest {
            vmid: 7,
            name: Some("web".into()),
            node: "pve".into(),
            kind: GuestKind::Container,
            status: None,
            address: None,
            unreached_addresses: Vec::new(),
            direct_address: None,
            has_serial: None,
        };
        assert_eq!(display_name(&g), "web (7)");
        g.name = None;
        assert_eq!(display_name(&g), "CT 7");
        g.kind = GuestKind::Vm;
        assert_eq!(display_name(&g), "VM 7");
    }

    /// A cluster where the host reaches VM 100 over SSH on its second
    /// address, and VM 102's agent answers but the host reaches no address.
    const WITH_AGENTS: &str = r#"pve1
[{"type":"lxc","vmid":101,"name":"web","node":"pve1","status":"running"},
 {"type":"qemu","vmid":100,"name":"db","node":"pve2","status":"running"},
 {"type":"qemu","vmid":102,"name":"lab","node":"pve1","status":"running"},
 {"type":"qemu","vmid":103,"name":"off","node":"pve1","status":"stopped"}]
@@agent 100
{"result":[{"name":"lo","ip-addresses":[{"ip-address":"127.0.0.1","ip-address-type":"ipv4"}]},{"name":"docker0","ip-addresses":[{"ip-address":"172.17.0.1","ip-address-type":"ipv4"}]},{"name":"eth0","ip-addresses":[{"ip-address":"fe80::1","ip-address-type":"ipv6"},{"ip-address":"10.9.0.4","ip-address-type":"ipv4"},{"ip-address":"10.0.0.5","ip-address-type":"ipv4"}]}]}
@@ssh 100 127.0.0.1 172.17.0.1 10.0.0.5
@@agent 102
{"result":[{"name":"eth0","ip-addresses":[{"ip-address":"192.0.2.7","ip-address-type":"ipv4"}]}]}
"#;

    #[test]
    fn a_vm_gets_the_first_reported_address_the_host_reached() {
        let d = parse_discovery_output(WITH_AGENTS).unwrap();
        let address = |vmid| d.guests.iter().find(|g| g.vmid == vmid).unwrap().address;
        assert_eq!(address(100), Some("10.0.0.5".parse().unwrap()));
        assert_eq!(address(102), None, "reported but not reached");
        assert_eq!(address(103), None, "no agent answer");
        assert_eq!(address(101), None, "a container has none");
    }

    #[test]
    fn without_the_host_route_a_reached_vm_is_tried_from_this_computer() {
        let mut d = parse_discovery_output(WITH_AGENTS).unwrap();
        apply_routes(
            &mut d,
            Routes {
                through_host: false,
                serial_fallback: true,
            },
        );
        let db = d.guests.iter().find(|g| g.vmid == 100).unwrap();
        assert_eq!(db.address, None);
        assert_eq!(
            db.unreached_addresses[0],
            "10.0.0.5".parse::<IpAddr>().unwrap()
        );

        reach_directly(&mut d, |address| address.to_string() == "10.0.0.5");
        let entries = discovery_to_entries(&d, "pve", 22, Some("root"));
        let db = entries.iter().find(|e| e.name == "db (100)").unwrap();
        assert_eq!(db.host, "10.0.0.5");
        assert_eq!(db.jump_host, None, "never through the host");

        let lab = entries.iter().find(|e| e.name == "lab (102)").unwrap();
        assert!(
            lab.tags.contains(&"serial".to_string()),
            "still falls back to the console"
        );
    }

    #[test]
    fn without_the_serial_fallback_a_vm_with_no_ssh_route_says_so() {
        let mut d = parse_discovery_output(SPLIT_NETWORK).unwrap();
        apply_routes(
            &mut d,
            Routes {
                through_host: false,
                serial_fallback: false,
            },
        );
        reach_directly(&mut d, |_| false);
        let entries = discovery_to_entries(&d, "pve", 22, Some("root"));
        let lab = entries.iter().find(|e| e.name == "lab (102)").unwrap();
        assert!(
            lab.tags.contains(&"unreachable".to_string()),
            "has a serial port, unused"
        );
        assert!(lab.automation.is_none());
        let Some(ProtocolConfig::Ssh(ssh)) = &lab.protocol_config else {
            panic!("expected an SSH config");
        };
        let command = ssh.startup_command.as_deref().unwrap();
        assert!(
            command.contains("this computer cannot open port 22 on 192.0.2.7"),
            "{command}"
        );
        assert!(!command.contains("Proxmox host"), "{command}");
        assert!(
            command.contains("serial console fallback is off"),
            "{command}"
        );
        assert!(command.contains("Serial Console Fallback"), "{command}");
        assert_eq!(
            command.matches('\'').count(),
            4,
            "no quote in the message: {command}"
        );
    }

    #[test]
    fn routes_are_on_unless_the_folder_turns_them_off() {
        let source: ProxmoxSource = serde_json::from_str(r#"{"host":"pve"}"#).unwrap();
        assert_eq!(Routes::from(&source), Routes::default());
        assert_eq!(
            serde_json::to_string(&source).unwrap(),
            r#"{"host":"pve","port":22}"#,
            "defaults stay out of the file"
        );
        let off: ProxmoxSource = serde_json::from_str(
            r#"{"host":"pve","ssh_through_host":false,"serial_fallback":false}"#,
        )
        .unwrap();
        assert_eq!(
            Routes::from(&off),
            Routes {
                through_host: false,
                serial_fallback: false
            }
        );
    }

    /// A cluster on a split network: the host reaches no VM over SSH. VM 102
    /// and VM 104 report addresses, VM 105 none; only VM 102 has a serial
    /// port, and VM 106's configuration could not be read.
    const SPLIT_NETWORK: &str = r#"pve1
[{"type":"qemu","vmid":102,"name":"lab","node":"pve1","status":"running"},
 {"type":"qemu","vmid":104,"name":"pbs","node":"pve1","status":"running"},
 {"type":"qemu","vmid":105,"name":"bare","node":"pve1","status":"running"},
 {"type":"qemu","vmid":106,"name":"old","node":"pve1","status":"running"}]
@@agent 102
{"result":[{"name":"eth0","ip-addresses":[{"ip-address":"192.0.2.7","ip-address-type":"ipv4"}]}]}
@@agent 104
{"result":[{"name":"nic0","ip-addresses":[{"ip-address":"198.51.100.4","ip-address-type":"ipv4"},{"ip-address":"198.51.100.5","ip-address-type":"ipv4"}]}]}
@@serial 102 yes
@@serial 104 no
@@serial 105 no
@@serial 106 maybe
"#;

    #[test]
    fn the_host_reports_serial_ports_and_unreached_addresses() {
        let d = parse_discovery_output(SPLIT_NETWORK).unwrap();
        let guest = |vmid| d.guests.iter().find(|g| g.vmid == vmid).unwrap();
        assert_eq!(guest(102).has_serial, Some(true));
        assert_eq!(guest(104).has_serial, Some(false));
        assert_eq!(guest(106).has_serial, None, "an answer it cannot read");
        assert_eq!(
            guest(104).unreached_addresses,
            [
                "198.51.100.4".parse::<IpAddr>().unwrap(),
                "198.51.100.5".parse().unwrap()
            ]
        );
        assert!(guest(105).unreached_addresses.is_empty());
    }

    #[test]
    fn a_vm_the_host_cannot_reach_is_tried_from_this_computer() {
        let mut d = parse_discovery_output(SPLIT_NETWORK).unwrap();
        let probed = std::sync::Mutex::new(Vec::new());
        reach_directly(&mut d, |address| {
            probed.lock().unwrap().push(address);
            address.to_string() == "192.0.2.7"
        });
        let mut probed = probed.into_inner().unwrap();
        probed.sort();
        assert_eq!(probed.len(), 3, "each unreached address, once: {probed:?}");

        let entries = discovery_to_entries(&d, "pve", 22, Some("root"));
        let entry = |name: &str| entries.iter().find(|e| e.name == name).unwrap();

        let lab = entry("lab (102)");
        assert_eq!(lab.host, "192.0.2.7");
        assert_eq!(lab.port, Some(22));
        assert_eq!(lab.username.as_deref(), Some("${vm_user}"));
        assert_eq!(lab.jump_host, None, "straight from this computer");
        assert!(lab.tags.contains(&"ssh".to_string()));

        let pbs = entry("pbs (104)");
        assert_eq!(pbs.host, "pve");
        assert!(pbs.tags.contains(&"unreachable".to_string()));
        assert!(pbs.automation.is_none());
        let Some(ProtocolConfig::Ssh(ssh)) = &pbs.protocol_config else {
            panic!("expected an SSH config");
        };
        let command = ssh.startup_command.as_deref().unwrap();
        assert!(
            command.starts_with("printf '%s\\n' 'VM 104 cannot be opened"),
            "{command}"
        );
        assert!(command.contains("198.51.100.4, 198.51.100.5"), "{command}");
        assert!(command.contains("qm set 104 --serial0 socket"), "{command}");
        assert_eq!(
            command.matches('\'').count(),
            4,
            "no quote in the message: {command}"
        );

        let bare = entry("bare (105)");
        let Some(ProtocolConfig::Ssh(ssh)) = &bare.protocol_config else {
            panic!("expected an SSH config");
        };
        assert!(
            ssh.startup_command
                .as_deref()
                .unwrap()
                .contains("its QEMU guest agent reports no address")
        );

        let old = entry("old (106)");
        assert!(
            old.tags.contains(&"serial".to_string()),
            "unknown means try the console"
        );
        assert!(old.automation.is_some());
    }

    #[test]
    fn agent_answers_that_are_not_json_give_no_address() {
        let out = "pve\n[{\"type\":\"qemu\",\"vmid\":1,\"node\":\"pve\"}]\n@@agent 1\nQEMU guest agent is not running\n@@ssh 1 10.0.0.1\n";
        let d = parse_discovery_output(out).unwrap();
        assert_eq!(d.guests[0].address, None);
    }

    #[test]
    fn entries_cover_the_node_containers_and_both_kinds_of_vm() {
        let d = parse_discovery_output(WITH_AGENTS).unwrap();
        let entries = discovery_to_entries(&d, "pve.example", 2222, Some("root"));
        let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(
            names,
            ["pve1", "db (100)", "web (101)", "lab (102)", "off (103)"]
        );

        let node = &entries[0];
        assert_eq!(node.host, "pve.example");
        assert_eq!(node.port, Some(2222));
        assert!(node.inherit_credentials);
        assert_eq!(node.group.as_deref(), Some("pve1"));
        assert_eq!(node.icon.as_deref(), Some(NODE_ICON));
        assert_eq!(node.offer_as_jump_host, None, "the node is a gateway");

        let ct = &entries[2];
        assert_eq!(ct.host, "pve.example");
        assert_eq!(ct.username.as_deref(), Some("root"));
        assert!(ct.inherit_credentials);
        let Some(ProtocolConfig::Ssh(ssh)) = &ct.protocol_config else {
            panic!("expected an SSH config");
        };
        assert_eq!(ssh.key_source, SshKeySource::Inherit);
        assert_eq!(ssh.startup_command.as_deref(), Some("exec pct enter 101"));
        assert_eq!(ct.icon.as_deref(), Some("package-x-generic-symbolic"));
        assert_eq!(ct.group_icon.as_deref(), Some(NODE_ICON));
        assert_eq!(ct.offer_as_jump_host, Some(false));
        assert_eq!(ct.stable_id.as_deref(), Some("proxmox:101"));

        let ssh_vm = &entries[1];
        assert_eq!(ssh_vm.host, "10.0.0.5");
        assert_eq!(ssh_vm.port, Some(22));
        assert_eq!(ssh_vm.username.as_deref(), Some("${vm_user}"));
        assert_eq!(ssh_vm.jump_host.as_deref(), Some("pve1"));
        assert!(!ssh_vm.inherit_credentials, "the VM's own password");
        assert_eq!(ssh_vm.group.as_deref(), Some("pve2"));
        assert_eq!(ssh_vm.icon.as_deref(), Some("computer-symbolic"));

        let serial_vm = &entries[3];
        assert_eq!(serial_vm.host, "pve.example");
        assert_eq!(serial_vm.username.as_deref(), Some("root"));
        assert!(!serial_vm.inherit_credentials, "the password is the VM's");
        let Some(ProtocolConfig::Ssh(ssh)) = &serial_vm.protocol_config else {
            panic!("expected an SSH config");
        };
        assert_eq!(
            ssh.key_source,
            SshKeySource::Inherit,
            "the folder's key logs in to the host"
        );
        assert_eq!(ssh.startup_command.as_deref(), Some("exec qm terminal 102"));
        let rules = &serial_vm.automation.as_ref().unwrap().expect_rules;
        let responses: Vec<&str> = rules.iter().map(|r| r.response.as_str()).collect();
        assert_eq!(responses, ["\\n", "${vm_user}\\n", "${password}\\n"]);
        assert!(rules.iter().all(|r| r.validate_pattern().is_ok()));

        let single = parse_discovery_output(
            r#"pve
[{"type":"lxc","vmid":1,"node":"pve"}]"#,
        )
        .unwrap();
        let entries = discovery_to_entries(&single, "pve", 22, None);
        assert!(entries.iter().all(|e| e.group.is_none()));
        assert!(
            entries.iter().all(|e| e.group_icon.is_none()),
            "no node folder, no node icon"
        );
    }

    #[test]
    fn entries_become_connections_and_vms_jump_through_the_node() {
        let d = parse_discovery_output(WITH_AGENTS).unwrap();
        let entries = discovery_to_entries(&d, "pve", 22, Some("root"));
        let plan = crate::dynamic_folder::plan_dynamic_refresh(uuid::Uuid::new_v4(), &entries);
        assert_eq!(plan.subgroups.len(), 2);
        let node_id = plan.connections[0].id;
        let ProtocolConfig::Ssh(ssh) = &plan.connections[1].protocol_config else {
            panic!("expected SSH");
        };
        assert_eq!(ssh.jump_host_id, Some(node_id));
        assert_eq!(
            plan.connections[3].automation.expect_rules.len(),
            3,
            "the serial console logs in by itself"
        );
        assert!(
            !plan.connections[0].is_dynamic,
            "a node is an ordinary connection the user can edit"
        );
        for conn in &plan.connections {
            assert_eq!(conn.is_dynamic, !conn.tags.iter().any(|t| t == "node"));
            assert_eq!(
                conn.protocol_config.protocol_type(),
                crate::models::ProtocolType::Ssh
            );
        }
        assert_eq!(
            plan.connections[2].password_source,
            crate::models::PasswordSource::Inherit,
            "a container logs in with the folder's credentials"
        );
    }

    #[test]
    fn a_discovery_through_sudo_is_recognised() {
        for (line, sudo) in [
            ("@@sudo nopasswd", Sudo::NoPassword),
            ("@@sudo password", Sudo::Password),
        ] {
            let d = parse_discovery_output(&format!("{line}\n{WITH_AGENTS}")).unwrap();
            assert_eq!(d.sudo, Some(sudo));
            assert_eq!(d.local_node, "pve1");
            assert_eq!(
                d.guests,
                parse_discovery_output(WITH_AGENTS).unwrap().guests
            );
        }
        assert_eq!(parse_discovery_output(WITH_AGENTS).unwrap().sudo, None);
    }

    #[test]
    fn the_discovery_command_runs_the_script_intact_as_root() {
        // `id` says root, so the wrapper runs the script with no sudo: the
        // node name it prints first shows the quoting kept the script whole.
        let wrapped = format!("id() {{ echo 0; }}; export -f id\n{}", discovery_script());
        let out = std::process::Command::new("bash")
            .arg("-c")
            .arg(&wrapped)
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .output()
            .unwrap();
        let first = String::from_utf8_lossy(&out.stdout);
        let host = std::process::Command::new("hostname")
            .arg("-s")
            .output()
            .unwrap();
        assert_eq!(
            first.lines().next().unwrap_or_default(),
            String::from_utf8_lossy(&host.stdout).trim()
        );
        assert!(!first.contains("@@sudo"));
    }

    #[test]
    fn the_discovery_command_survives_any_login_shell() {
        let cmd = discovery_command();
        // Only characters fish, csh and POSIX shells all read the same way.
        let outer = cmd.replace(
            &data_encoding::BASE64.encode(discovery_script().as_bytes()),
            "B",
        );
        assert_eq!(outer, "exec sh -c 'eval \"$(printf %s B | base64 -d)\"'");
        assert!(!outer.contains('\\'));
        // And it decodes to the script the root test above runs.
        let b64 = cmd.split_whitespace().nth(6).unwrap();
        let script = data_encoding::BASE64.decode(b64.as_bytes()).unwrap();
        assert_eq!(script, discovery_script().into_bytes());
    }

    #[test]
    fn the_password_is_not_sent_for_sudo_to_a_root_login() {
        let login = SshLogin {
            identity_file: None,
            password: Some(SecretString::from("pw".to_string())),
            jump_host: None,
            agent_socket: None,
        };
        let root = ProxmoxSource::new("pve", 22, Some("root".to_string()));
        let admin = ProxmoxSource::new("pve", 22, Some("admin".to_string()));
        let unnamed = ProxmoxSource::new("pve", 22, None);
        assert!(sudo_input(&root, &login).is_none());
        assert!(sudo_input(&admin, &login).is_some());
        assert!(sudo_input(&unnamed, &login).is_some());
    }

    #[test]
    fn consoles_go_through_sudo_when_the_login_is_not_root() {
        let mut d = parse_discovery_output(CLUSTER).unwrap();
        d.sudo = Some(Sudo::Password);
        let local = d.guests.iter().find(|g| g.node == d.local_node).unwrap();
        let other = d.guests.iter().find(|g| g.node != d.local_node).unwrap();
        let cmd = console_command(local, &d);
        assert!(cmd.starts_with("exec sudo sh -c "), "{cmd}");
        assert_eq!(
            shell_words::split(&cmd).unwrap().last().unwrap(),
            &root_console_command(local, &d)
        );
        let hop = console_command(other, &d);
        assert!(hop.starts_with("exec sudo sh -c "), "{hop}");
        assert!(hop.contains("HostKeyAlias"), "{hop}");
    }

    #[test]
    fn a_sudo_that_asks_for_a_password_is_answered_with_the_folders() {
        let mut d = parse_discovery_output(WITH_AGENTS).unwrap();
        d.sudo = Some(Sudo::Password);
        let entries = discovery_to_entries(&d, "pve", 22, Some("admin"));
        let ssh = |e: &DynamicConnectionEntry| match &e.protocol_config {
            Some(ProtocolConfig::Ssh(ssh)) => ssh.clone(),
            _ => panic!("expected SSH"),
        };
        let tagged = |entries: &[DynamicConnectionEntry], tag: &str| {
            entries
                .iter()
                .find(|e| e.tags.iter().any(|t| t == tag))
                .unwrap()
                .clone()
        };
        let sudo_rule = |e: &DynamicConnectionEntry| {
            e.automation
                .as_ref()
                .and_then(|a| a.expect_rules.iter().find(|r| r.priority == 40).cloned())
        };

        let ct = tagged(&entries, "container");
        // Answered once, and only at sudo's prompt: never for the session.
        assert!(ssh(&ct).elevated.is_none());
        let rule = sudo_rule(&ct).expect("the container answers sudo");
        assert!(rule.one_shot);
        assert_eq!(rule.timeout_ms, Some(SUDO_RULE_TIMEOUT_MS));
        assert_eq!(rule.response, ELEVATED_RESPONSE_TEMPLATE);
        let prompt = regex::Regex::new(&rule.pattern).unwrap();
        assert!(prompt.is_match("[sudo] password for admin: "));
        assert!(
            !prompt.is_match("Password: "),
            "a guest's login is not sudo"
        );
        assert!(ct.inherit_credentials);

        let serial = tagged(&entries, "serial");
        assert!(ssh(&serial).elevated.is_none());
        assert!(sudo_rule(&serial).is_some());
        assert!(
            serial.inherit_credentials,
            "the folder's password answers sudo"
        );
        let rules = &serial.automation.as_ref().unwrap().expect_rules;
        assert!(
            !rules
                .iter()
                .any(|r| r.response == ELEVATED_RESPONSE_TEMPLATE && r.priority != 40),
            "the VM's password is left to the user"
        );

        d.sudo = Some(Sudo::NoPassword);
        let entries = discovery_to_entries(&d, "pve", 22, Some("admin"));
        let serial = tagged(&entries, "serial");
        assert!(sudo_rule(&serial).is_none());
        assert!(!serial.inherit_credentials);
        assert_eq!(serial.automation.as_ref().unwrap().expect_rules.len(), 3);
        assert!(tagged(&entries, "container").automation.is_none());
        assert!(
            ssh(&serial)
                .startup_command
                .unwrap()
                .starts_with("exec sudo sh -c ")
        );
    }

    #[test]
    fn ssh_failures_get_a_hint() {
        let cases = [
            ("Host key verification failed.", "not known yet"),
            (
                "@    WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED!     @\nHost key for pve has changed and you have requested strict checking.\nHost key verification failed.",
                "has changed",
            ),
            (
                "root@pve: Permission denied (publickey,password).",
                "refused the login",
            ),
            ("bash: line 1: pvesh: command not found", "no pvesh command"),
            (
                "ssh: Could not resolve hostname pve: nodename nor servname",
                "cannot be resolved",
            ),
            (
                "ssh: connect to host pve port 22: Connection refused",
                "cannot be reached",
            ),
            (
                "SSH command timed out after 30s",
                "took longer than this folder's timeout",
            ),
            (
                "sudo: a password is required",
                "asks for a password and this folder has none",
            ),
            (
                "Sorry, try again.\nsudo: no password was provided\nsudo: 1 incorrect password attempt",
                "refused the folder's password",
            ),
            ("admin is not in the sudoers file.", "may not use sudo"),
            ("something else", "Listing the guests of pve failed"),
        ];
        let msg = explain_ssh_failure(
            "pve",
            "SSH command failed (exit 1): sudo: a password is required @@sudo password",
        );
        assert!(!msg.contains("@@sudo"), "{msg}");
        assert!(msg.contains("sudo: a password is required"), "{msg}");
        for (error, hint) in cases {
            let msg = explain_ssh_failure("pve", error);
            assert!(msg.contains(hint), "{msg}");
            assert!(msg.contains(error.trim()), "{msg}");
        }
    }

    #[test]
    fn the_probe_inherits_the_folder_key_and_jump_host() {
        let mut folder = crate::models::ConnectionGroup::new("pve".into());
        let key = tempfile::NamedTempFile::new().unwrap();
        folder.ssh_key_path = Some(key.path().to_path_buf());
        let mut bastion = crate::models::Connection::new_ssh("b".into(), "bastion".into(), 2200);
        bastion.username = Some("ops".into());
        folder.ssh_jump_host_id = Some(bastion.id);
        let source = ProxmoxSource::new("pve.lan", 22, Some("root".into()));
        let probe = folder_probe(&source, folder.id);
        assert_eq!(
            probe.password_source,
            crate::models::PasswordSource::Inherit
        );
        let login = folder_login(
            &probe,
            &[folder],
            &[bastion],
            &crate::config::NetworkSettings::default(),
        );
        assert_eq!(login.identity_file.as_deref(), key.path().to_str());
        assert_eq!(login.jump_host.as_deref(), Some("ops@bastion:2200"));
    }

    #[test]
    fn the_probe_reads_the_password_from_the_folders_backend_profile() {
        let mut parent = crate::models::ConnectionGroup::new("work".into());
        let profile = uuid::Uuid::new_v4();
        parent.secret_backend = Some(profile);
        let mut folder = crate::models::ConnectionGroup::new("pve".into());
        folder.parent_id = Some(parent.id);
        let source = ProxmoxSource::new("pve.lan", 22, Some("root".into()));
        let probe = folder_probe(&source, folder.id);
        let groups = [parent, folder.clone()];
        assert_eq!(
            crate::secret::resolve_secret_backend(&probe, &groups),
            Some(profile)
        );
        // No profile on the chain: the default backend.
        let groups = [crate::models::ConnectionGroup::new("x".into()), folder];
        assert_eq!(crate::secret::resolve_secret_backend(&probe, &groups), None);
    }
}
