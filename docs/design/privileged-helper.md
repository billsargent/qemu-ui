# Privileged helper (M2-10) and physical disks (M2-11)

Status: design, for review. Implementation follows in the same work items.

## Why a helper

The daemon is root-equivalent through what it lets users configure, but it
should not *run* with privileges: a bug in a web-facing process with root
rights is a host compromise. A few operations do need privileges:

| Operation | Linux | Windows |
|---|---|---|
| Open a physical disk | root or `disk` group | Administrator |
| Create a tap device and attach it to a bridge | `CAP_NET_ADMIN` | (TAP-Windows adapters are created by its installer; opening one needs no admin) |
| Per-VM user and cgroup (M6-05) | root | n/a |

`qemu-ui-helper` is a small, separately installed process that performs only
these operations, for the daemon only, after validating every request
against an administrator-owned configuration. A compromised daemon can make
the helper do exactly what the configuration already allows, and nothing else.

## Physical disks: export, don't hand over

The obvious design on Linux is to open the device in the helper and pass the
file descriptor to QEMU (`SCM_RIGHTS`, then QMP `add-fd`). Windows has no
equivalent: QEMU cannot be handed an open disk handle, so it would have to run
elevated to open `\\.\PhysicalDriveN` itself, which defeats the point.

Instead, on **both** platforms the helper runs a privileged
`qemu-storage-daemon` (part of every QEMU install) that opens the device and
exports it over NBD on an AF_UNIX socket. The VM's QEMU stays unprivileged and
attaches the export as an ordinary block node:

```
helper (privileged) ─spawns─► qemu-storage-daemon (privileged)
                                --blockdev host_device|file  /dev/disk/by-id/… | \\.\PhysicalDriveN
                                --nbd-server addr.type=unix,addr.path=<exports>/<id>.sock
                                --export type=nbd,name=<id>,writable=off|on
qemu-system-* (unprivileged) ── -blockdev {"driver":"nbd","server":{"type":"unix","path":…},"export":<id>}
```

Verified on a Windows host with QEMU 11.1: `qemu-storage-daemon` serves an
export on an AF_UNIX socket and an unprivileged `qemu-system-x86_64` attaches
it; a wrong export name is refused ("Requested export not available").
(`qemu-nbd` on Windows rejects drive-letter socket paths as "not absolute",
which is another reason to use the storage daemon.)

Consequences:

- One code path for both platforms; no `unsafe` and no fd passing.
- The storage daemon only ever opens the one allowlisted device it was started for.
- Read-only is enforced by the export (`writable=off`), not just by QEMU.
- The cost is an NBD hop over a local socket; for passthrough of removable
  media, forensics images and installers that is acceptable. Raw throughput
  workloads should use images in pools.
- Exports survive daemon restarts (the helper owns them) and are re-attached
  like VMs: by recorded pid + start time, then QMP to the storage daemon.

## Transport and authentication

- **Linux**: AF_UNIX socket `/run/qemu-ui-helper/helper.sock`, mode `0660`,
  group `qemu-ui`. The helper checks the peer's uid (`SO_PEERCRED`, available
  safely through tokio's `UnixStream::peer_cred`) against the configured daemon
  user and rejects anything else.
- **Windows**: AF_UNIX socket in a directory whose ACL grants access only to
  `SYSTEM`, Administrators and the daemon's account. Windows AF_UNIX has no
  peer credentials, so a shared secret (written by the installer into a file
  readable only by the daemon's account) is required on every connection as
  well.
- Export sockets live in a directory writable only by the helper and readable
  by the daemon's account, so other local users cannot attach exports.

## Protocol

JSON lines with request ids, like QMP. Requests are a **closed enum**; there is
no "run a command" or "open a path" request.

| Request | Effect | Validation |
|---|---|---|
| `hello {version, secret?}` | Version handshake | Peer uid (Linux) / secret (Windows) |
| `list_disks` | Disks with model, size, bus, removable, partitions, mounted/online volumes, system-disk flag | — (read-only) |
| `export_disk {disk_id, writable}` | Start a storage daemon exporting the disk | Disk is in the allowlist; not the system/boot disk; Linux: no mounted partition and no holders (`/sys/block/*/holders`, LVM/MD/dm); Windows: every volume offline; `writable` only if the allowlist entry permits it |
| `unexport {export_id}` | Stop it | Export exists and was created by this daemon |
| `list_exports` | Current exports | — |
| `create_tap {vm_id, nic, network, multi_queue}` (M3-05) | `ip tuntap add dev qui-<vm_id>-<nic> mode tap user <daemon uid> [multi_queue]`, `ip link set … master <bridge>`, `up` | Linux only; `network` is `{kind: "bridge", bridge}` (bridge in the allowlist and present) or `{kind: "host-only"}` (enabled in the config; the bridge is created on first use); the name is derived, never supplied; the owner is the configured daemon user, never a uid from the request; an existing interface with that name is refused unless the helper created it |
| `delete_tap {ifname}` (M3-05) | `ip link delete dev <ifname>` | Only taps this helper created (recorded in its state directory, so it survives restarts) |
| `network_policy` (M3-05) | The allowlisted bridges and whether host-only is enabled | — (read-only) |

Disk ids are stable identifiers, never paths supplied by the daemon: Linux
`/dev/disk/by-id/<id>`, Windows the disk's unique id (`Get-Disk` `UniqueId`)
mapped to `\\.\PhysicalDriveN` by the helper at export time, so renumbering
after a reboot cannot redirect an export to a different disk.

## Configuration (administrator-owned)

`/etc/qemu-ui/helper.toml` (Linux, root-owned `0644`) or
`%ProgramData%\qemu-ui\helper.toml` (Windows, Administrators-writable):

```toml
daemon_user = "qemu-ui"          # Linux: only this uid may connect

[disks]
allow_removable = true           # USB sticks, card readers
allow_writable = false           # default: exports are read-only
allow = ["usb-SanDisk_Ultra_4C53…", "wwn-0x5000c500…"]   # explicit ids
deny_system_disk = true          # cannot be turned off

[network]                        # M3-05 (Linux)
bridges = ["br0"]                # existing bridges VMs may join

[network.host_only]              # optional: a private bridge with the host on it
bridge = "qui-hostonly"          # default
address = "10.213.0.1/24"        # the host's address on it (default)
```

Nothing is allowed by default: a fresh install can list disks but export
none until the administrator adds an id or enables removable media.

## Windows offline volumes

Windows locks online volumes, so a disk with mounted volumes cannot be opened
for writing (and reading it while Windows writes is unsafe). The helper does
**not** take disks offline itself. The UI explains the requirement and shows the
exact command for the user to run in an elevated shell
(`Set-Disk -Number N -IsOffline $true`), with a warning when the disk holds the
system or any in-use volume. The "USB attach" alternative (M2-12) is offered for
removable devices.

## Audit

Every request is logged by the helper (requesting uid or "secret ok", request,
validation result, outcome) to its own log, which the daemon cannot modify. The
daemon also records helper calls in its audit log (M6-04).

## Packaging

- Linux: `qemu-ui-helper.service` (system unit, `User=root`,
  `ProtectSystem=strict`, `ProtectHome=yes`, `PrivateTmp=yes`,
  `RestrictAddressFamilies=AF_UNIX AF_NETLINK`, `CapabilityBoundingSet=
  CAP_NET_ADMIN CAP_SYS_ADMIN CAP_DAC_OVERRIDE CAP_SETUID CAP_SETGID`).
- Windows: a service running as `LocalSystem` (M6-09). For development, the
  helper can be run from an elevated shell.
- The daemon works without the helper; features that need it are shown as
  "needs setup: install the helper" through the parity ledger.

## Tap networks (M3-05, M3-06)

- **Linux, bridged and host-only.** On each start the daemon asks for one tap
  per NIC on such a network, records the names, and asks for their deletion
  when the run ends or the start fails. QEMU (unprivileged) opens the tap by
  name (`-netdev tap,ifname=…,script=no,downscript=no`), which works because
  the helper made the daemon user its owner; `vhost=on` is added when
  `/dev/vhost-net` is usable, and `queues=N` for multiqueue NICs (the tap is
  then created with `multi_queue`). The helper never configures addresses on
  existing bridges; the host-only bridge is the only interface it creates,
  with the address from its own configuration.
- **Windows, TAP.** TAP-Windows adapters are created by the driver's
  installer, and opening one needs no privileges, so the helper is not
  involved: a TAP network names the adapter and QEMU attaches with
  `-netdev tap,ifname=<adapter>`. Putting guests on the LAN is a one-time
  administrator step (bridge the TAP adapter with the physical adapter in
  Network Connections), which the UI explains. TAP-Windows has a single
  queue, so multiqueue is refused there.
- Guest addresses on tap-backed networks come from the host's neighbour table
  (`ip neigh` / `Get-NetNeighbor`), matched by the NIC's MAC.

## Per-VM cgroups (M6-05)

CPU and memory limits for a running VM are a cgroup v2 group per VM,
`<mount>/<parent>/vm-<id>` (`parent` defaults to `qemu-ui`). Off unless the
administrator enables it:

```toml
[isolation]
cgroups = true
# cgroup_parent = "qemu-ui"
```

- `apply_vm_limits { vm_id, pid, cpu_max_percent, cpu_weight, memory_max_mib }`
  creates or updates the group and moves `pid` into it. The request never
  names a file: the helper writes only `cpu.max`, `cpu.weight`,
  `memory.max` and `memory.swap.max` (derived by
  `qemu_ui_core::limits::cgroup_v2_settings`), plus `cgroup.subtree_control`
  on the parents to enable the `cpu` and `memory` controllers.
- The pid must be a `qemu-system-*` process (`/proc/<pid>/exe`) whose real
  uid is the daemon user. A daemon that asks for any other process is
  refused, so the request cannot be used to throttle or move arbitrary
  processes.
- `release_vm_limits { vm_id }` removes the group after QEMU exits.
- Disk IO limits do not need the helper: QEMU throttle groups enforce them
  on every platform.

### Per-VM users

Off unless the administrator enables it; needs a system-installed QEMU
(root-owned, writable only by root), the `acl` package (`setfacl`) and
util-linux `setpriv`:

```toml
[isolation]
vm_users = true
# vm_uid_base = 200000          # first uid of the per-VM range
# vm_uid_count = 1000           # uids already used by an account are skipped
# vm_groups = ["kvm"]           # supplementary groups QEMU keeps (default: kvm if it exists)
# apparmor_profile = "qemu-ui-vm"            # confine QEMU (optional)
# apparmor_profile_file = "/etc/apparmor.d/qemu-ui-vm"
```

The daemon asks `isolation_status` before each start. When per-VM users are
on, it sends `spawn_vm { vm_id, program, args, run_dir, vm_dir, log,
grants }` instead of starting QEMU itself:

- The helper allocates the VM a uid from the range (recorded in its state
  directory, so the VM keeps it) and never one a passwd entry uses.
- **Nothing is chowned.** The daemon keeps owning every file; the helper
  adds POSIX ACL entries for the VM's uid: `rwx` (plus default entries for
  the VM and the daemon user) on the VM's run and data directories, `rw` or
  `r` on each granted image, and `x` on the daemon-owned directories above
  them. Sockets QEMU creates inherit the default entries, so the daemon
  still reaches QMP and VNC.
- Every ACL change is made on the object that was checked: the helper
  opens it with `O_PATH | O_NOFOLLOW`, re-checks type and owner on the
  handle, and runs `setfacl` on `/proc/<helper>/fd/<n>`, so a path the
  daemon swaps for a symlink after the checks is refused rather than
  followed. Files with more than one hard link are refused, so a grant
  cannot reach the same inode under another name. Grants are never recursive: existing files in the VM's
  directory (NVRAM) are granted one by one, new ones inherit the defaults.
- Checks: both directories end in the VM id and belong to the daemon user;
  every path is absolute and canonical (no symlink, no `..`); grants are
  regular files; directories above them that the daemon does not own must
  already be searchable by others; the log is an existing
  daemon-owned file inside the VM's directory, opened without following
  symlinks and re-checked after opening (owner, single link); the program
  is a root-owned `qemu-system-*` that only root can modify.
- QEMU runs with the VM's uid and gid and only the `vm_groups`
  supplementary groups (by default `kvm` when the host has it, since
  `/dev/kvm` is often `0660 root:kvm`), set by util-linux `setpriv`, in its
  own process group, under `aa-exec -p <profile>` when an AppArmor profile
  is configured and AppArmor is enabled (the profile is loaded with
  `apparmor_parser -r` the first time it is needed).
- The daemon is not QEMU's parent and cannot signal another uid, so forced
  stops go through `signal_vm { vm_id, pid, force }`, which only signals a
  `qemu-system-*` process running as that VM's uid. Exits are noticed the
  way a reattached VM's are.
- `release_vm { vm_id, grants }` removes the image ACL entries when the run
  ends; the run directory is deleted by the daemon as before.
- What is granted: each disk image (read-only for read-only disks and
  CD-ROMs), its backing files read-only (wherever they live, also outside
  pools), files already in the VM's directory, and host files named in
  expert passthrough options (`-drive file=`, `-blockdev …filename=`,
  `-cdrom`, `-hda`…`-hdd`, `-fda`, `-pflash`, `-kernel`, `-initrd`, `-dtb`,
  `-bios`, `-device loader,file=`, `-fw_cfg file=`), read-only when the
  option says so. Name passthrough files by their real path: the grant is
  made on the canonical path. NBD exports of host disks are sockets in the
  helper's directory and need no grant.
- Only the daemon user's files get an ACL entry. Another user's file is
  never changed: it is used as it is when the VM user may already open it
  (owned by that VM's uid, e.g. a log QEMU created on an earlier run, or
  readable — and for writable use, writable — by others, like a shared ISO
  in a world-readable directory), and the start is refused otherwise with
  "… is not owned by the daemon user, so it cannot be granted to the VM's
  user". Change the file's owner to the daemon user (or, for read-only
  use, make it readable by others) to use it.
- QEMU starts with umask 007 (through `/bin/sh -c 'umask 007 && exec
  "$0" "$@"'`, so the helper needs no `unsafe`): `bind()` applies the
  umask on top of the run directory's default ACL, and the usual 022 would
  mask the daemon's `w` on the QMP and VNC sockets.
- The entries on the VM's directories and the `x` entries on parent
  directories stay after the run (the VM keeps its uid); image entries are
  removed file by file, skipping files that are gone or not the daemon's.

#### Testing on a real host

`scripts/vm-users-smoke.sh` runs the whole path for real and is what the
`Per-VM users (root)` CI job runs: the helper as root with `vm_users = true`
(a temporary helper.toml), the daemon as the invoking user (umask 077, as
the service unit), and a small TCG VM (`QEMU_UI_SMOKE_KVM=1`: KVM, with the
daemon given the `kvm` group) with a pool disk on a backing file and passthrough disks outside pools.
It checks that QEMU runs as the VM's uid with only the `kvm` group, the
VM's uid cannot read the daemon's database, the daemon still drives QMP and
connects to the VNC socket, every image carries the VM uid's ACL entry
(backing file and read-only drives `r--`), another user's world-readable
file is used unchanged, stop and force-stop go through `signal_vm`, the
grants are gone after each exit, and a root-only passthrough file is
refused. It needs Linux, passwordless `sudo`, `qemu-system-x86_64`,
`qemu-img`, `setfacl`/`getfacl`, `setpriv`, `jq`, `curl` and `python3`, and `/tmp` on
a file system with POSIX ACLs:

```sh
cargo build -p qemu-ui-helper -p qemu-ui-daemon
scripts/vm-users-smoke.sh target/debug
```

### LSM profiles

`data/apparmor/qemu-ui-vm` is an AppArmor profile template for QEMU
processes started by qemu-ui (run dirs, pools, firmware). With per-VM users
and `apparmor_profile` set, the helper loads it when needed and starts QEMU
under it; otherwise loading it is a manual administrator step
(`apparmor_parser -r`), documented in the template. The daemon detects
whether AppArmor or SELinux is active and reports it.

## Windows (M6-06)

QEMU is assigned to an unnamed job object when the VM has CPU or memory
limits: `JobMemoryLimit` and a hard-capped CPU rate. Unnamed, so no other
local process can pre-create the job and keep control of it. The job is
never kill-on-close, so VMs keep surviving daemon exit; the daemon holds
its handle to change limits live.
`qemu-ui-winsec` (the only crate allowed `unsafe`) wraps the Win32 calls.

A job memory limit caps QEMU's *commit charge*. Once QEMU cannot commit
memory, the next thread it starts dies with `STATUS_STACK_OVERFLOW`
(#154), and with TCG QEMU commits far more than guest RAM (its translation
buffer). So a live change that lowers the limit below what QEMU already
commits plus 128 MiB headroom is refused with the number to use instead;
the job keeps its old limit.

### Restricted QEMU (`--restricted-qemu`)

With `--restricted-qemu` (or `QEMU_UI_RESTRICTED_QEMU=1`) the daemon starts
QEMU with `CreateProcessAsUserW` and a restricted copy of its own token:
every privilege but `SeChangeNotifyPrivilege` removed and Administrators
deny-only. Only the log file's handle is inherited
(`PROC_THREAD_ATTRIBUTE_HANDLE_LIST`), and the process is detached exactly
like the normal spawn. It is off by default.

A restricted child must still open the window station and desktop of the
daemon's session. Under a service those grant Administrators and SYSTEM;
for an elevated account that access came only through Administrators, now
deny-only, so the child would fail with `STATUS_DLL_INIT_FAILED`. Before the
first restricted spawn the daemon therefore adds one entry to its *own*
window station and desktop granting its *own* user SID (which the
restricted token keeps). Nobody else gains access. Under the default
`NT SERVICE\qemu-ui` virtual account this is not needed, but harmless.

What a restricted QEMU can no longer do: anything that needs administrator
rights or privileges. Physical disks are unaffected because they go
through the helper's exports (M2-11), not QEMU. The file system still applies the token's user and groups, so
image and pool folders need the same grants as for the service account.

## Out of scope here
