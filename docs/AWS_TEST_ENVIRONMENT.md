# Testing RustConn against AWS test hosts

A runbook for building, using and removing a two-host test bed in AWS: one Linux host and one Windows host, each serving every protocol RustConn supports, plus the saved connections that point at them. Written for the maintainer and for an AI agent doing the job again, so it records the decisions already made and the traps already hit. It is not a guide to AWS or to RustConn's protocols.

First used for the 0.27.0 release (2026-12-05). The account, address and host names below are placeholders. The scripts of the first run lived in `.agents/tasks/` and `.agents/aws-test/` (gitignored, so they may be gone); everything needed to redo the work is in this file, including the connection set (Appendix C).

## What the test bed gives

| | Linux (Ubuntu 24.04, t3.medium) | Windows (Server 2022, t3.medium) |
|---|---|---|
| Login | `ubuntu` (SSH key), `rustconn` (password) | `Administrator` and `rustconn`, both local administrators, one password |
| Remote access | SSH 22, telnet 23, xrdp 3389 (Xfce), TigerVNC 5901, SPICE 5930, mosh (UDP 60000-61000) | RDP 3389 (NLA on), OpenSSH 22 (PowerShell), TightVNC 5900 |
| Management | k3s API 6443, Session Manager | WinRM 5985 and HTTPS 5986 (self-signed), Session Manager |
| Web | nginx 80, 443 (self-signed), 8080 | IIS 80 |

The two hosts share one security group that lets them talk to each other on every port. That is what makes "reach host B through host A" tests possible: the Windows connections that go through the Linux host use the Windows **private** address, which nothing else can reach.

Cost: about 3 USD a day while both run. Stopped instances cost almost nothing, but the two Elastic IPs keep costing about 0.01 USD an hour together (every public IPv4 address is billed) and the disks stay.

Stop and start instead of terminating between sessions: the user-data runs only on the first boot, the services are enabled and come back by themselves, the Elastic IPs keep every saved connection valid, and setting up from scratch takes about 10 minutes. `aws ec2 stop-instances --region $R --instance-ids $LINUX_ID $WINDOWS_ID` and `start-instances` do it; the Session Manager agent re-registers within a minute.

## Decisions already made

Do not reopen these unless something broke.

- **Region and network:** one region held in `R` (`us-east-1` for 0.27.0, `eu-west-1` for 0.27.10; the user-data and the connection commands take it from there), default VPC, one subnet for both hosts, a public address on each (Elastic IPs, so saved connections survive a stop and start).
- **Access control:** one security group. Inbound is the admin address (a `/32`; see the first trap if the provider rotates addresses) on the protocol ports, plus a self-referencing rule that allows all traffic between the two hosts. Nothing is open to `0.0.0.0/0`.
- **Images:** looked up through the public SSM parameters, never hard-coded:
  - `/aws/service/canonical/ubuntu/server/24.04/stable/current/amd64/hvm/ebs-gp3/ami-id`
  - `/aws/service/ami-windows-latest/Windows_Server-2022-English-Full-Base`
- **Passwords:** generated locally, stored as SSM Parameter Store `SecureString` parameters under `/rustconn-test/`, read by each host at first boot through its instance role. They are **not** in user-data, which anyone with `ec2:DescribeInstanceAttribute` can read. A copy sits in a mode-600 file on the maintainer's machine.
- **Keys:** an `ed25519` key pair for Linux and a separate **RSA** pair for Windows (Windows AMIs reject ed25519 at launch).
- **Role:** one IAM role and instance profile with `AmazonSSMManagedInstanceCore` and a read-only inline policy for `/rustconn-test/*`.
- **Verification without opening the network:** every server-side check goes through SSM Run Command, so it works when the admin address has changed.
- **Saved connections:** one group, added with `rustconn-cli`, **without passwords** (RustConn asks). Storing them with `--password-stdin` writes to the platform keyring, which on macOS prompts.
- **Everything is tagged** `Project=rustconn-<release>-test`, so teardown can find it.
- **Plain text on purpose:** telnet, VNC password authentication and password SSH and RDP are part of what is tested, so the hosts are only as private as the security group. When the allowed range is a provider block shared with strangers, keep the session short and terminate afterwards.

## Procedure

Use `bash`, not zsh, for these scripts: `${var^^}` and similar fail in zsh. Variables: `R=us-east-1`, `VPC` (the default VPC id), `ME` (the admin address with `/32`), `SG`, `LINUX_ID`, `WINDOWS_ID`, `LINUX_EIP`, `WINDOWS_EIP`, `LINUX_PRIV`, `WINDOWS_PRIV`. Keep them in a file (`ids.env`) as you go.

### 0. Preflight

```bash
export AWS_PAGER=""
aws sts get-caller-identity                        # the account you expect
curl -s https://checkip.amazonaws.com              # the address to allow; compare with what the user gave
aws ec2 describe-vpcs --region $R --filters Name=isDefault,Values=true --query 'Vpcs[].VpcId' --output text
aws ec2 describe-instances --region $R --filters Name=instance-state-name,Values=pending,running,stopped --query 'Reservations[].Instances[].InstanceId'
aws service-quotas get-service-quota --region $R --service-code ec2 --quota-code L-1216C47A --query Quota.Value
```

If the address reported by `checkip` differs from the one the user named, stop and ask before allowing either: the hosts are only reachable from the allowed address, and a second address is the user's decision.

### 1. Secrets and keys

```bash
python3 - <<'PY' > secrets.env            # chmod 600 it, never print it
import secrets, string
a = string.ascii_letters + string.digits
def pw():
    while True:
        p = ''.join(secrets.choice(a) for _ in range(20))
        if any(c.islower() for c in p) and any(c.isupper() for c in p) and any(c.isdigit() for c in p):
            return p
print(f"WINDOWS_PASSWORD={pw()}\nLINUX_PASSWORD={pw()}\nVNC_PASSWORD={pw()[:8]}")   # VNC passwords stop at 8 characters
PY
aws ec2 create-key-pair --region $R --key-name rustconn-test         --key-type ed25519 --query KeyMaterial --output text > ~/.ssh/rustconn-test.pem
aws ec2 create-key-pair --region $R --key-name rustconn-test-windows --key-type rsa     --query KeyMaterial --output text > ~/.ssh/rustconn-test-windows.pem
chmod 400 ~/.ssh/rustconn-test*.pem
```

### 2. Security group and addresses

```bash
SG=$(aws ec2 create-security-group --region $R --vpc-id $VPC --group-name rustconn-test-sg \
     --description "RustConn protocol tests" --query GroupId --output text)
for p in 22 23 80 443 3389 5900-5901 5930 5985-5986 6443 8080; do
  aws ec2 authorize-security-group-ingress --region $R --group-id $SG --protocol tcp --port $p --cidr $ME
done
aws ec2 authorize-security-group-ingress --region $R --group-id $SG --protocol udp  --port 60000-61000 --cidr $ME   # mosh
aws ec2 authorize-security-group-ingress --region $R --group-id $SG --protocol icmp --port -1 --cidr $ME
aws ec2 authorize-security-group-ingress --region $R --group-id $SG \
  --ip-permissions "IpProtocol=-1,UserIdGroupPairs=[{GroupId=$SG}]"                                                # the hosts reach each other
aws ec2 allocate-address --region $R --domain vpc --query '[AllocationId,PublicIp]' --output text                  # twice; the output is TAB-separated
```

Allocate the addresses **before** launching: the user-data needs them (the WinRM certificate and the k3s API certificate name the public address).

**A security group the user already owns:** when the user names one (0.27.10 used `sg-04027d3a43cd2bb3d`, which allows all traffic from the admin addresses and from itself), skip the group creation and the `authorize-security-group-ingress` loop. Check only that it is in the default VPC and that the address from `checkip` is among its sources, then pass it to `run-instances`. Teardown must not delete a group you did not create.

### 3. Role and password parameters

```bash
aws iam create-role --role-name rustconn-test-ssm --assume-role-policy-document file://trust.json      # ec2.amazonaws.com may assume it
aws iam attach-role-policy --role-name rustconn-test-ssm --policy-arn arn:aws:iam::aws:policy/AmazonSSMManagedInstanceCore
aws iam put-role-policy --role-name rustconn-test-ssm --policy-name read-test-passwords --policy-document file://params-policy.json
aws iam create-instance-profile --instance-profile-name rustconn-test-ssm
aws iam add-role-to-instance-profile --instance-profile-name rustconn-test-ssm --role-name rustconn-test-ssm
```

`params-policy.json`: `ssm:GetParameter(s)` on `arn:aws:ssm:<region>:<account>:parameter/rustconn-test/*`, and `kms:Decrypt` on `*` with the condition `kms:ViaService = ssm.<region>.amazonaws.com`.

```bash
printf '%s' "$WINDOWS_PASSWORD" > .pw.tmp          # file:// keeps the value out of the process list
aws ssm put-parameter --region $R --name /rustconn-test/windows-password --type SecureString --value file://.pw.tmp --tags Key=Project,Value=rustconn-test
rm .pw.tmp                                          # repeat for linux-password and vnc-password
```

`put-parameter` refuses `--tags` together with `--overwrite`: tag on create, use `add-tags-to-resource` afterwards.

### 4. Launch

Render the user-data from the appendices (substitute the two public addresses), then:

```bash
aws ec2 run-instances --region $R --image-id $UBUNTU_AMI --instance-type t3.medium --key-name rustconn-test \
  --security-group-ids $SG --subnet-id $SUBNET --iam-instance-profile Name=rustconn-test-ssm \
  --metadata-options HttpTokens=required,HttpEndpoint=enabled \
  --block-device-mappings 'DeviceName=/dev/sda1,Ebs={VolumeSize=30,VolumeType=gp3,DeleteOnTermination=true}' \
  --user-data file://linux-userdata.sh --tag-specifications 'ResourceType=instance,Tags=[{Key=Project,Value=rustconn-test},{Key=Name,Value=rustconn-test-linux}]'
# Windows: the same with $WINDOWS_AMI, --key-name rustconn-test-windows, a 50 GB disk and file://windows-userdata.ps1
aws ec2 associate-address --region $R --instance-id $LINUX_ID --allocation-id $LINUX_EIP_ALLOC       # and the Windows one
aws ec2 wait instance-status-ok --region $R --instance-ids $LINUX_ID $WINDOWS_ID
```

The Linux host finishes setting itself up about 4 minutes after the status checks pass; Windows about the same. Setup is done when `/home/rustconn/READY` (Linux) or `C:\rustconn-ready.txt` (Windows) exists.

### 5. Verify through SSM

```bash
run() {   # run <instance-id> <document> <script-file>
  CID=$(aws ssm send-command --region $R --instance-ids "$1" --document-name "$2" --timeout-seconds 600 \
        --parameters "commands=$(python3 -c 'import json,sys;print(json.dumps(open(sys.argv[1]).read().splitlines()))' "$3")" \
        --query Command.CommandId --output text)
  aws ssm wait command-executed --region $R --command-id $CID --instance-id "$1"
  aws ssm get-command-invocation --region $R --command-id $CID --instance-id "$1" --query '[Status,StandardOutputContent,StandardErrorContent]' --output text
}
run $LINUX_ID   AWS-RunShellScript      check-linux.sh     # cat READY; ss -ltnu; systemctl is-active ...; k3s kubectl get nodes,pods -A
run $WINDOWS_ID AWS-RunPowerShellScript check-windows.ps1  # Test-Path ready file; Get-NetTCPConnection -State Listen; Get-Service sshd,WinRM,TermService,W3SVC,tvnserver
```

Also check, from the Linux host, that each Windows port answers on `$WINDOWS_PRIV` (`bash -c '</dev/tcp/HOST/PORT'` with a 4 s `timeout`), and that the passwords work (`apt-get install sshpass`, read the parameter on the host, `sshpass -e ssh Administrator@$WINDOWS_PRIV hostname`). The password never leaves the host.

SSM output is capped at 24,000 characters; read long files in pieces. A `sleep` of 5 seconds or more inside a script that goes through this tool is rejected by the shell guard even when it is only text in a heredoc; use `perl -e 'select(undef,undef,undef,N)'` on the remote side.

### 5a. What an agent can and cannot verify

From a terminal session with no desktop an agent can prove the **servers**: ports listening, services active, passwords accepted, the hosts reaching each other. It cannot prove anything about RustConn's GUI clients (embedded RDP and VNC, tabs, dialogs, link handlers): the desktop portals and display are not available there. State that limit in the report, and leave the client side to a manual test plan (see "The manual test plan" below). From the local machine, `nc -z -G 4 HOST PORT` is a quick reachability probe on macOS.

### 6. Kubernetes

Fetch the kubeconfig over SSM into a mode-600 file, never to the terminal:

```bash
run $LINUX_ID AWS-RunShellScript <(echo 'cat /etc/rancher/k3s/k3s.yaml') | sed "s#https://127.0.0.1:6443#https://$LINUX_EIP:6443#; s#: default#: rustconn-test#" > ~/.kube/rustconn-test-k3s.yaml
```

Keep the `rustconn-test` name for the cluster, user and context: `default` clashes with the user's own kubeconfig.

### 7. Saved connections

Work in a copy of the CLI built from the release under test (the installed one may be older), and copy the binary out of any shared build directory first: `scripts/verify.sh` cleans the workspace crates and deletes binaries other runs built there. Back up `connections.toml`, `groups.toml` and `config.toml` from RustConn's configuration directory before adding anything.

Patterns that worked (all with `--group "AWS <release> test" --tags aws,<release>-test`):

```bash
rustconn-cli add -n aws-linux-ssh-key  -P ssh -H $LINUX_EIP -u ubuntu --key ~/.ssh/rustconn-test.pem --auth-method publickey --offer-as-jump-host true
rustconn-cli add -n aws-win-rdp        -P rdp -H $WINDOWS_EIP -p 3389 -u Administrator --ignore-certificate
rustconn-cli add -n aws-win-rdp-via-linux -P rdp -H $WINDOWS_PRIV -p 3389 -u Administrator --ignore-certificate --jump-host aws-linux-ssh-key
rustconn-cli add -n aws-win-winrm-https -P winrm -H $WINDOWS_EIP -p 5986 -u Administrator --winrm-ssl --winrm-accept-invalid-certs
rustconn-cli add -n aws-win-web-iis-via-linux -P web -H "http://$WINDOWS_PRIV/" --tunnel-via aws-linux-ssh-key
rustconn-cli add -n aws-linux-k8s-exec -P kubernetes --kubeconfig ~/.kube/rustconn-test-k3s.yaml --context rustconn-test --namespace default --pod rustconn-busybox
rustconn-cli add -n aws-linux-ssm      -P zerotrust --provider aws_ssm -H $LINUX_ID --aws-profile default --aws-region $R
rustconn-cli add -n aws-win-rdp-share-collision -P rdp -H $WINDOWS_EIP -u Administrator --ignore-certificate --shared-folder "Docs:$HOME/share/one" --shared-folder "docs:$HOME/share/two"
```

Add the jump-host connection **first**: `--jump-host` and `--tunnel-via` take the name of a saved connection. Web connections take a URL as the host and fill in the port from the scheme. Wrap every call in `perl -e 'alarm 60; exec @ARGV' ...`, because a call that reaches a keyring can block on a prompt.

After adding, compare `rustconn-cli list` before and after (a short script that diffs by id): the existing connections must be unchanged.

### 8. Teardown

Order matters: instances, then addresses, then the group (it is referenced by the instances' network interfaces until they are gone), then keys, parameters, the role and, last, the saved connections.

```bash
aws ec2 terminate-instances --region $R --instance-ids $LINUX_ID $WINDOWS_ID
aws ec2 wait instance-terminated --region $R --instance-ids $LINUX_ID $WINDOWS_ID
aws ec2 release-address --region $R --allocation-id ...          # both
aws ec2 delete-security-group --region $R --group-id $SG
aws ec2 delete-key-pair --region $R --key-name rustconn-test; aws ec2 delete-key-pair --region $R --key-name rustconn-test-windows
aws ssm delete-parameters --region $R --names /rustconn-test/windows-password /rustconn-test/linux-password /rustconn-test/vnc-password
aws iam remove-role-from-instance-profile --instance-profile-name rustconn-test-ssm --role-name rustconn-test-ssm
aws iam delete-instance-profile --instance-profile-name rustconn-test-ssm
aws iam delete-role-policy --role-name rustconn-test-ssm --policy-name read-test-passwords
aws iam detach-role-policy --role-name rustconn-test-ssm --policy-arn arn:aws:iam::aws:policy/AmazonSSMManagedInstanceCore
aws iam delete-role --role-name rustconn-test-ssm
```

Check that nothing is left that costs money:

```bash
for q in 'describe-instances --filters Name=tag:Project,Values=rustconn-test Name=instance-state-name,Values=pending,running,stopping,stopped' \
         'describe-addresses --filters Name=tag:Project,Values=rustconn-test' 'describe-volumes --filters Name=tag:Project,Values=rustconn-test'; do aws ec2 $q --region $R --query '*[].[*]' --output text; done
aws iam get-role --role-name rustconn-test-ssm 2>&1 | head -1      # NoSuchEntity
```

Then delete the local key files, the kubeconfig and the saved connections (`rustconn-cli group delete "<group>" --cascade --force` trashes the group with its connections; before 0.27.0 it was `rustconn-cli delete --force <id>` for each, then `group delete`). A teardown script is the user's to run; do not run it unasked.

## Traps hit the first time

- **The admin address changed during the task.** `checkip` said `.74` when the task started and `.72` an hour later, and every probe from the local machine timed out. The provider rotates addresses inside one assigned block: `curl https://rdap.arin.net/registry/ip/<address>` shows it (here a `/27`, 32 addresses). The user chose to allow that whole block instead of a `/32`; ask before widening, prefer the assigned block to a `/24`, and keep telnet and the other plain-text ports in mind when the block is shared with strangers. Check the address again right before testing. Server-side checks through SSM do not depend on it.
- **Names that already exist in the account.** IAM roles are global and key pairs are per region: in 0.27.10 `rustconn-test-ssm` and a key named `rustconn-test` were left over from an earlier run (the private key file may be gone or belong to another pair). Look before creating. Name the key pairs after the release (`rustconn-<release>-linux`, `-windows`) and reuse the role, but write its parameter policy with a wildcard region (`arn:aws:ssm:*:<account>:parameter/rustconn-test/*`, `kms:ViaService` `StringLike` `ssm.*.amazonaws.com`) so a bed in another region keeps working. Parameter Store names are per region, so the passwords are stored again.
- **A Windows host registers with Session Manager late.** Linux appeared in `describe-instance-information` within a minute, Windows only after its first-boot user-data had run for several minutes; until then `send-command` answers "Instances not in a valid state". `rustconn-cli test` reports the same as "not registered with AWS Systems Manager" for the `aws_ssm` connection.
- **Mosh shows no listening UDP port** until a session starts; the 60000-61000 range is opened by `mosh-server` on demand, so a missing `ss` line is not a failure.
- **Telnet needs the user name on the connection.** Without `-u`, auto-fill has only a password; it does not answer `login:` and stops when the prompt comes back, so the session waits at the login prompt.
- **`--window-mode external` is not the external RDP client.** It opens the embedded viewer in a separate RustConn window. The RDP client (embedded IronRDP or FreeRDP) is the editor's **Client Mode**, which `rustconn-cli` 0.27.10 cannot set; set it in the GUI.
- **xrdp offers legacy RDP security by default.** The embedded client refuses it and RustConn falls back to FreeRDP; `security_layer=tls` in `/etc/xrdp/xrdp.ini` keeps the session embedded.
- **mosh:** "mosh-server needs a UTF-8 native locale" means the server has no locale for the client's `LANG` (here `uk_UA.UTF-8`). Generate `en_US.UTF-8` and `uk_UA.UTF-8`.
- **The RDP shared-folder test needs the folders.** Create `~/share/one` and `~/share/two` locally, or RDPDR logs "share root cannot be resolved".
- **Passwords from the CLI:** `printf '%s' "$PW" | rustconn-cli secret set NAME --password-stdin` stores into the preferred backend (KeePassXC here) and switches the connection's password source to Vault. With KeePassXC no prompt appears, so it scripts cleanly.
- **ed25519 on Windows:** `run-instances` fails with "ED25519 key pairs are not supported with Windows AMIs". Use an RSA pair.
- **zsh:** `${n^^}` is "bad substitution" and aborts the script half-way through, after resources were created. Use bash, and make each creation step safe to repeat (look up the group and addresses by tag before creating them).
- **`allocate-address` output is TAB-separated**, so `cut -d' '` returns the whole line. Use `read` or `cut -f`.
- **Linux, VNC:** Ubuntu 24.04's `vncserver` wrapper under `Type=forking` exits at once and leaves nothing on 5901. Run `Xtigervnc` itself from a `Type=simple` unit (`-rfbport 5901 -rfbauth ~/.vnc/passwd -SecurityTypes VncAuth -localhost=0`) and start the desktop in a second unit with `DISPLAY=:1`.
- **Linux, SPICE:** the Ubuntu `xserver-xspice` package is missing its X modules, and `Xspice --vdagent` wants `spice-vdagent`. A tiny QEMU VM with no disk serves SPICE well enough for a viewer test: `qemu-system-x86_64 -machine accel=tcg -m 128 -vga qxl -display none -spice port=5930,addr=0.0.0.0,disable-ticketing=on`. It needs `qemu-system-modules-spice`, or `-spice` is "no option group".
- **Linux, telnet:** `inetutils-telnetd` runs from `openbsd-inetd`; add the `telnet stream tcp nowait root /usr/sbin/telnetd telnetd` line to `/etc/inetd.conf` yourself. The first bytes are option negotiation, so a plain banner read looks empty even though the service works.
- **Windows WinRM:** a second local administrator needs `LocalAccountTokenFilterPolicy=1`, or WinRM refuses it. `Enable-PSRemoting -SkipNetworkProfileCheck` opens the firewall for the private profile only; add explicit "any profile" rules for 5985, 5986, 22, 80 and 5900.
- **Windows setup time:** `Add-WindowsCapability` for OpenSSH and the IIS feature take minutes; the ready file is written last.
- **TightVNC:** the MSI URL `https://www.tightvnc.com/download/2.8.85/tightvnc-2.8.85-gpl-setup-64bit.msi` worked on 2026-12-05. If the version has moved, the install fails inside a `try` and the rest of the script still runs; check port 5900.
- **`put-parameter`** rejects `--tags` with `--overwrite`.
- **Long waits need a long tool timeout.** `aws ec2 wait instance-status-ok` and `aws ssm wait command-executed` run for minutes; give those calls a timeout of 900000 ms or more, or the tool returns before they finish and the next call races them.
- **The shell tool's guard** rejects any command line containing `sleep N` (N of 5 or more) and any second `cargo`; keep waits inside `aws ... wait` calls and keep long local builds on their own lane.

## The manual test plan

The test bed is only useful with a list of what to check on it. For a release, build that list from the changelog and keep it next to the report:

1. Extract the headline of every entry: `awk '/^## \[<version>\]/{f=1;next} /^## \[/{f=0} f' CHANGELOG.md | grep '^- \*\*'`.
2. Keep the entries that need a real host or a real desktop (protocols, tunnels, links, dialogs, packaging, translations) and drop what unit tests already pin.
3. Write each as action, then expected result, grouped by feature, and mark every step **macOS**, **Linux** or **both** (and **Wayland** where it matters). Say which saved connection to use, and which defects are already known so that nobody files them again.
4. Put the host table, the credentials location (never the credentials), the network rule, the cost and the teardown command at the top.

The 0.27.0 plan was written in Ukrainian for the maintainer: `.agents/tasks/0.27.0-audit/manual-test-plan.md`.

## Not covered

- Serial (needs a device; a `socat` pseudo-terminal pair on the local machine does the job).
- Teleport, Tailscale, Boundary, Hoop.dev, Cloudflare, GCP IAP, Azure and OCI Zero Trust providers: each needs its own account.
- RD Gateway, RemoteApp and Kerberos RDP: need a Windows domain.
- Anything that needs a particular desktop (Wayland input methods, the notification area): test those on the machine they concern.

## Notes on `rustconn-cli` from this exercise

Checked against the code of 0.27.0 after the exercise; the first draft of these notes had two claims that were wrong.

What worked well:

- `add --group NAME` creates the group when it is missing, so no separate `group add` was needed.
- `add --jump-host NAME` resolved the name and stored the id; `show` prints both. `add` reported each new id in its summary line.
- `show` and `list` print JSON, which made the before-and-after comparison a ten-line script.
- All 30 `add` calls ran against the live configuration without touching the 28 existing connections. Since 0.27.0 they cannot undo each other's saves either.
- `test <name>` and `test all` return a status per connection (table, JSON or CSV), exit code 2 on failure, and go through a jump host where the connection has one. `test all` would have been the right smoke test for the new group; I did not know it existed.
- `add --from-file` reads a YAML or JSON document in the connection's own serde shape. The schema and two tested examples are in `docs/CLI_REFERENCE.md`, "Bulk add from a file". One call would have replaced the thirty.

What cost time or could be better:

- **No way to give a password without the platform keyring.** `--password-stdin` stores into the configured secret backend, which on macOS is the keychain and prompts. I left passwords out. Pointing `--config` at a directory whose settings choose the encrypted-file backend avoids the keychain, but it is a different configuration from the one the GUI uses.
- **Scripting the result was clumsy.** `add` prints one sentence with the id in the middle. Since 0.27.0, `add ... --print-id` writes only the UUID to stdout (the rest goes to stderr): `id=$(rustconn-cli add ... --print-id)`. It cannot be combined with `--from-file`.
- **Teardown needed a loop (fixed in 0.27.0: `group delete NAME --cascade [--force]`).** Before that, `delete` takes one connection. `group delete` leaves the group's connections in place, ungrouped, moves its child groups up and puts the group in the trash, so removing a test group with its contents means listing the connections and deleting them one by one. The core library already has a cascading delete that the CLI does not expose.
- **`test` took a name or `all`, not a group.** Since 0.27.0, `test --group NAME` tests the connections directly in that group (not its sub-groups), with the output and exit codes of `test all`. On the 0.27.10 bed it was the quick smoke test: it reports a connection behind a jump host as skipped, and each Zero Trust SSM connection by the instance's `ping_status`.
- **The installed command can be older than the app.** On the maintainer's machine the Homebrew `rustconn-cli` was 0.26.4 while the build under test reported 0.26.9 (the branch had not been bumped yet), so every task starts with checking `--version`.
- **`show` fills unused fields with placeholders:** `host: ""` and `port: 0` for a Kubernetes connection, `port: null` for Zero Trust. Harmless, but a consumer has to know them.

## Appendix A: Linux user-data (cloud-init)

Replace `__LINUX_EIP__` and `__REGION__`. The passwords come from Parameter Store.

```bash
#!/bin/bash
exec > >(tee -a /var/log/rustconn-setup.log) 2>&1
set -x
export DEBIAN_FRONTEND=noninteractive
EIP=__LINUX_EIP__
REGION=__REGION__
apt-get update
apt-get install -y awscli curl || snap install aws-cli --classic
getp() { aws ssm get-parameter --region "$REGION" --with-decryption --name "/rustconn-test/$1" --query Parameter.Value --output text; }
LPW=$(getp linux-password); VPW=$(getp vnc-password)
hostnamectl set-hostname rustconn-linux

id rustconn || useradd -m -s /bin/bash -G sudo rustconn
echo "rustconn:${LPW}" | chpasswd
install -d -m 700 -o rustconn -g rustconn /home/rustconn/.ssh
cp /home/ubuntu/.ssh/authorized_keys /home/rustconn/.ssh/authorized_keys
chown rustconn:rustconn /home/rustconn/.ssh/authorized_keys; chmod 600 /home/rustconn/.ssh/authorized_keys
printf 'PasswordAuthentication yes\nKbdInteractiveAuthentication yes\nAllowTcpForwarding yes\n' > /etc/ssh/sshd_config.d/10-rustconn-test.conf
systemctl restart ssh

apt-get install -y xfce4 xfce4-terminal dbus-x11 tigervnc-standalone-server tigervnc-common xrdp nginx mosh \
  inetutils-telnetd openbsd-inetd openssl socat qemu-system-x86 qemu-system-modules-spice
adduser xrdp ssl-cert || true
sed -i 's/^security_layer=.*/security_layer=tls/' /etc/xrdp/xrdp.ini   # the embedded client refuses legacy RDP security
echo startxfce4 > /home/rustconn/.xsession; chown rustconn:rustconn /home/rustconn/.xsession
systemctl enable --now xrdp
# mosh-server refuses to start without a UTF-8 locale matching the client's LANG
apt-get install -y locales
sed -i 's/^# *\(en_US.UTF-8\)/\1/; s/^# *\(uk_UA.UTF-8\)/\1/' /etc/locale.gen
locale-gen; update-locale LANG=en_US.UTF-8

grep -q '^telnet' /etc/inetd.conf 2>/dev/null || echo 'telnet stream tcp nowait root /usr/sbin/telnetd telnetd' >> /etc/inetd.conf
systemctl enable --now openbsd-inetd; systemctl restart openbsd-inetd

# VNC: Xtigervnc itself, not the vncserver wrapper
sudo -u rustconn bash -c "mkdir -p ~/.vnc && printf '%s' '${VPW}' | vncpasswd -f > ~/.vnc/passwd && chmod 600 ~/.vnc/passwd"
cat > /etc/systemd/system/rc-vnc.service <<'EOF'
[Unit]
Description=Xtigervnc :1 (VNC on 5901)
After=network.target
[Service]
User=rustconn
ExecStart=/usr/bin/Xtigervnc :1 -geometry 1600x900 -depth 24 -rfbport 5901 -rfbauth /home/rustconn/.vnc/passwd -SecurityTypes VncAuth -AlwaysShared -localhost=0
Restart=on-failure
[Install]
WantedBy=multi-user.target
EOF
cat > /etc/systemd/system/rc-vnc-desktop.service <<'EOF'
[Unit]
Description=Desktop on the VNC display
After=rc-vnc.service
Requires=rc-vnc.service
[Service]
User=rustconn
Environment=DISPLAY=:1
ExecStartPre=/usr/bin/perl -e 'select(undef,undef,undef,3)'
ExecStart=/usr/bin/dbus-launch --exit-with-session startxfce4
Restart=on-failure
[Install]
WantedBy=multi-user.target
EOF
# SPICE: a QEMU VM with no disk
cat > /etc/systemd/system/rc-spice.service <<'EOF'
[Unit]
Description=QEMU SPICE server on 5930
After=network.target
[Service]
ExecStart=/usr/bin/qemu-system-x86_64 -machine accel=tcg -m 128 -vga qxl -display none -spice port=5930,addr=0.0.0.0,disable-ticketing=on -boot menu=on
Restart=on-failure
[Install]
WantedBy=multi-user.target
EOF
systemctl daemon-reload
systemctl enable --now rc-vnc.service rc-vnc-desktop.service rc-spice.service

# web
mkdir -p /var/www/rustconn
echo '<!doctype html><title>RustConn Linux test</title><h1>RustConn Linux test host</h1>' > /var/www/rustconn/index.html
openssl req -x509 -nodes -newkey rsa:2048 -days 30 -subj "/CN=${EIP}" -keyout /etc/ssl/private/rustconn-test.key -out /etc/ssl/certs/rustconn-test.crt
cat > /etc/nginx/sites-available/rustconn <<EOF
server { listen 80 default_server; root /var/www/rustconn; }
server { listen 443 ssl default_server; ssl_certificate /etc/ssl/certs/rustconn-test.crt; ssl_certificate_key /etc/ssl/private/rustconn-test.key; root /var/www/rustconn; }
server { listen 8080; root /var/www/rustconn; }
EOF
ln -sf /etc/nginx/sites-available/rustconn /etc/nginx/sites-enabled/rustconn; rm -f /etc/nginx/sites-enabled/default
systemctl restart nginx

# Kubernetes: the API certificate must name the public address
curl -sfL https://get.k3s.io | INSTALL_K3S_EXEC="server --tls-san ${EIP} --write-kubeconfig-mode 644" sh -
for i in $(seq 1 60); do k3s kubectl get nodes 2>/dev/null | grep -q ' Ready' && break; perl -e 'select(undef,undef,undef,5)'; done
k3s kubectl run rustconn-busybox --image=busybox:latest --restart=Never -- sleep 86400 || true
k3s kubectl create deployment rustconn-nginx --image=nginx:alpine || true
echo "ready $(date -u +%FT%TZ)" > /home/rustconn/READY
```

This version was assembled from the first run plus the fixes found afterwards. The parts that changed (the VNC and SPICE units) were applied to the live host and verified there, but this exact file has not been run from a clean boot. Check it on the first use.

## Appendix B: Windows user-data

Replace `__WINDOWS_EIP__` and `__REGION__`. This is the script that ran, unchanged.

```powershell
<powershell>
Start-Transcript -Path C:\rustconn-setup.log -Append
$ErrorActionPreference = 'Continue'
$eip = '__WINDOWS_EIP__'
Import-Module AWSPowerShell
function Get-TestParam($n) { (Get-SSMParameter -Name "/rustconn-test/$n" -WithDecryption $true -Region __REGION__).Value }
$pw = Get-TestParam 'windows-password'
$vpw = Get-TestParam 'vnc-password'

net user Administrator $pw /active:yes
net user rustconn $pw /add /y
net localgroup Administrators rustconn /add
net localgroup "Remote Desktop Users" rustconn /add
New-ItemProperty -Path HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System -Name LocalAccountTokenFilterPolicy -Value 1 -PropertyType DWord -Force | Out-Null

Set-ItemProperty 'HKLM:\System\CurrentControlSet\Control\Terminal Server' -Name fDenyTSConnections -Value 0
Enable-NetFirewallRule -DisplayGroup 'Remote Desktop'

Enable-PSRemoting -Force -SkipNetworkProfileCheck
$cert = New-SelfSignedCertificate -DnsName $eip, $env:COMPUTERNAME -CertStoreLocation Cert:\LocalMachine\My
New-Item -Path WSMan:\LocalHost\Listener -Transport HTTPS -Address * -CertificateThumbPrint $cert.Thumbprint -HostName $eip -Force | Out-Null
New-NetFirewallRule -DisplayName 'WinRM HTTP any profile' -Direction Inbound -Protocol TCP -LocalPort 5985 -Action Allow -Profile Any | Out-Null
New-NetFirewallRule -DisplayName 'WinRM HTTPS any profile' -Direction Inbound -Protocol TCP -LocalPort 5986 -Action Allow -Profile Any | Out-Null

Add-WindowsCapability -Online -Name OpenSSH.Server~~~~0.0.1.0
Set-Service -Name sshd -StartupType Automatic
Start-Service sshd
New-ItemProperty -Path HKLM:\SOFTWARE\OpenSSH -Name DefaultShell -Value 'C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe' -PropertyType String -Force | Out-Null
New-NetFirewallRule -DisplayName 'OpenSSH any profile' -Direction Inbound -Protocol TCP -LocalPort 22 -Action Allow -Profile Any | Out-Null

Install-WindowsFeature -Name Web-Server -IncludeManagementTools | Out-Null
Set-Content -Path C:\inetpub\wwwroot\index.html -Value '<!doctype html><title>RustConn Windows test</title><h1>RustConn Windows test host</h1>'
New-NetFirewallRule -DisplayName 'HTTP any profile' -Direction Inbound -Protocol TCP -LocalPort 80 -Action Allow -Profile Any | Out-Null

try {
  $msi = 'C:\tightvnc.msi'
  Invoke-WebRequest -UseBasicParsing -Uri 'https://www.tightvnc.com/download/2.8.85/tightvnc-2.8.85-gpl-setup-64bit.msi' -OutFile $msi
  Start-Process msiexec.exe -Wait -ArgumentList @('/i', $msi, '/quiet', '/norestart', 'ADDLOCAL=Server', 'SERVER_REGISTER_AS_SERVICE=1', 'SERVER_ADD_FIREWALL_EXCEPTION=1',
    'SET_USEVNCAUTHENTICATION=1', 'VALUE_OF_USEVNCAUTHENTICATION=1', 'SET_PASSWORD=1', "VALUE_OF_PASSWORD=$vpw",
    'SET_USECONTROLAUTHENTICATION=1', 'VALUE_OF_USECONTROLAUTHENTICATION=1', 'SET_CONTROLPASSWORD=1', "VALUE_OF_CONTROLPASSWORD=$vpw")
  New-NetFirewallRule -DisplayName 'VNC any profile' -Direction Inbound -Protocol TCP -LocalPort 5900 -Action Allow -Profile Any | Out-Null
} catch { Write-Output "TightVNC failed: $_" }

Set-Content -Path C:\rustconn-ready.txt -Value (Get-Date -Format o)
Stop-Transcript
</powershell>
<persist>false</persist>
```

## Appendix C: the connection set

The thirty connections of the first run, in the order they must be added (the jump host first). `$LINUX_EIP`, `$WINDOWS_EIP` and `$WINDOWS_PRIV` come from the setup.

```bash
GROUP="AWS <release> test"
add() { local n=$1; shift; timeout 60 rustconn-cli add --name "$n" --group "$GROUP" --tags "aws,<release>-test" "$@"; }   # `timeout` is `perl -e 'alarm 60; exec @ARGV'` on macOS

add aws-linux-ssh-key        -P ssh  -H $LINUX_EIP -u ubuntu   --key ~/.ssh/rustconn-test.pem --auth-method publickey --offer-as-jump-host true --description "key login; also the jump host for the Windows connections"
add aws-linux-ssh-password   -P ssh  -H $LINUX_EIP -u rustconn --auth-method password --description "password login (the Linux password)"
add aws-linux-ssh-forwards   -P ssh  -H $LINUX_EIP -u ubuntu   --key ~/.ssh/rustconn-test.pem --auth-method publickey --local-forward 18080:127.0.0.1:80 --dynamic-forward 1080 --keep-alive-interval 30 --description "local forward 18080 -> nginx, SOCKS on 1080"
add aws-linux-sftp           -P sftp -H $LINUX_EIP -u ubuntu   --key ~/.ssh/rustconn-test.pem --auth-method publickey
add aws-linux-telnet         -P telnet -H $LINUX_EIP -p 23 -u rustconn --description "telnet login: rustconn + the Linux password"
add aws-linux-vnc-embedded   -P vnc  -H $LINUX_EIP -p 5901 --vnc-client-mode embedded --description "TigerVNC :1, VNC password only (the VNC password)"
add aws-linux-vnc-external   -P vnc  -H $LINUX_EIP -p 5901 --vnc-client-mode external
add aws-linux-rdp-xrdp       -P rdp  -H $LINUX_EIP -p 3389 -u rustconn --ignore-certificate --description "xrdp, Xfce session"
add aws-linux-spice          -P spice -H $LINUX_EIP -p 5930 --description "QEMU SPICE server, a VM with no disk"
add aws-linux-mosh           -P mosh -H $LINUX_EIP -u rustconn --description "UDP 60000-61000 are open to the admin address"
add aws-linux-web-http       -P web  -H "http://$LINUX_EIP/" --description "nginx page"
add aws-linux-web-https-selfsigned -P web -H "https://$LINUX_EIP/" --accept-invalid-certs true --description "self-signed certificate"
add aws-linux-k8s-exec       -P kubernetes --kubeconfig ~/.kube/rustconn-test-k3s.yaml --context rustconn-test --namespace default --pod rustconn-busybox --shell /bin/sh --description "k3s on the Linux host"
add aws-linux-k8s-temp-pod   -P kubernetes --kubeconfig ~/.kube/rustconn-test-k3s.yaml --context rustconn-test --namespace default --busybox --description "kubectl run --rm"
add aws-linux-ssm            -P zerotrust --provider aws_ssm -H $LINUX_ID --aws-profile default --aws-region $R --description "Session Manager shell"

# --- Windows Server 2022, public address
add aws-win-rdp              -P rdp  -H $WINDOWS_EIP -p 3389 -u Administrator --ignore-certificate --description "NLA on (the Windows password)"
add aws-win-rdp-share-collision -P rdp -H $WINDOWS_EIP -p 3389 -u Administrator --ignore-certificate --shared-folder "Docs:$HOME/share/one" --shared-folder "docs:$HOME/share/two" --description "two shared folders whose names collide (0.27.0)"
add aws-win-rdp-external     -P rdp  -H $WINDOWS_EIP -p 3389 -u Administrator --ignore-certificate --window-mode external --description "a separate RustConn window; switch Client Mode to External in the editor for FreeRDP"
add aws-win-rdp-second-admin -P rdp  -H $WINDOWS_EIP -p 3389 -u rustconn --ignore-certificate --description "second local administrator"
add aws-win-ssh              -P ssh  -H $WINDOWS_EIP -u Administrator --auth-method password --description "OpenSSH server on Windows, PowerShell"
add aws-win-sftp             -P sftp -H $WINDOWS_EIP -u Administrator --auth-method password
add aws-win-winrm-http       -P winrm -H $WINDOWS_EIP -p 5985 -u Administrator --description "evil-winrm, NTLM"
add aws-win-winrm-https      -P winrm -H $WINDOWS_EIP -p 5986 -u Administrator --winrm-ssl --winrm-accept-invalid-certs --description "self-signed certificate"
add aws-win-vnc              -P vnc  -H $WINDOWS_EIP -p 5900 --description "TightVNC (the VNC password)"
add aws-win-ssm              -P zerotrust --provider aws_ssm -H $WINDOWS_ID --aws-profile default --aws-region $R --description "Session Manager PowerShell"

# --- Windows through the Linux host (private address, jump host)
add aws-win-rdp-via-linux    -P rdp  -H $WINDOWS_PRIV -p 3389 -u Administrator --ignore-certificate --jump-host aws-linux-ssh-key --description "RDP through an SSH tunnel"
add aws-win-ssh-via-linux    -P ssh  -H $WINDOWS_PRIV -u Administrator --auth-method password --jump-host aws-linux-ssh-key
add aws-win-winrm-via-linux  -P winrm -H $WINDOWS_PRIV -p 5985 -u Administrator --jump-host aws-linux-ssh-key
add aws-win-vnc-via-linux    -P vnc  -H $WINDOWS_PRIV -p 5900 --jump-host aws-linux-ssh-key
add aws-win-web-iis-via-linux -P web -H "http://$WINDOWS_PRIV/" --tunnel-via aws-linux-ssh-key --description "IIS reached through a SOCKS proxy on the Linux host"
```
