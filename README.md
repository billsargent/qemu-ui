# qemu-ui

**A browser-based control plane for QEMU.** Every architecture, every machine type,
every command-line option, real disk, network and display management, and VM sessions
that survive closing the browser or restarting the daemon.

![Dashboard with running VMs and live console thumbnails](docs/images/dashboard.png)

<details><summary>Light theme</summary>

![Dashboard in the light theme](docs/images/dashboard-light.png)

</details>

> **Status: pre-release.** Milestones M0–M7 of [plan.md](plan.md) have landed. There are
> no binary releases yet; build from source (below). Expect rough edges.

## Why

QEMU can emulate almost anything, but driving it means hand-writing long command lines,
remembering which options a given binary and machine type accept, and keeping a terminal
open for every VM. Existing front ends either hide most of QEMU (to stay simple) or tie
you to one platform and one hypervisor stack.

qemu-ui takes the other route: it **discovers what each installed QEMU binary can
actually do**, lets you use all of it from a browser, checks your configuration against
that real capability model before anything starts, and shows you the exact command line
it will run. VMs are ordinary detached QEMU processes, so they keep running when you
close the tab or restart qemu-ui.

## Features

### VMs
- Create VMs for **any architecture QEMU ships** (x86_64, i386, aarch64, arm, riscv64,
  ppc64, s390x, loongarch64, …) with any machine type the binary reports.
- A structured editor (CPU, memory, firmware, disks, NICs, display, USB, TPM, devices)
  next to a live view of the **exact QEMU command line**, plus raw passthrough
  arguments behind expert mode.
- Start, shut down, pause, reset, force-stop, **suspend to disk** and resume.
- **Autostart** with backoff and a crash-loop breaker.
- VMs survive daemon restarts and upgrades. A restarted daemon reattaches to the
  running QEMU processes ([process survival](docs/process-survival.md)).
- Import from a QEMU command line or a libvirt domain XML. Export to libvirt XML.

![VM editor with the generated QEMU command line](docs/images/vm-settings.png)

### Templates
- A template gallery: Linux server and desktop, Linux with Secure Boot, Alpine, Windows 11,
  Windows 10, Windows Server, FreeBSD and a blank VM.
- **Windows 11 lane:** UEFI with Secure Boot, an emulated TPM 2.0 via `swtpm` where the
  host provides one, and virtio-win driver ISO handling. When something is missing, the
  gallery says so ("Needs TPM — unavailable here") instead of failing later.
- **cloud-init:** a NoCloud seed generator for users, SSH keys, hostname and user-data.
- **QEMU guest agent** integration: guest IPs and hostname, graceful shutdown, file-system
  freeze for consistent snapshots and backups.

![Template gallery](docs/images/templates.png)

### Compatibility engine
- Every spec is checked before it runs. Structural rules come from the capability probe,
  and data-driven rules come from [`data/rules`](data/rules) (guest OS, firmware, buses,
  devices).
- Findings are pinned to the field they concern. Many come with **one-click fixes**.
- "Check with QEMU" starts the VM paused (`-S`), asks QEMU itself, and stops it again.
- A golden spec corpus runs through real QEMU in CI on Linux and Windows.
- Every diagnostic id is documented in [docs/rules](docs/rules/README.md).

### Storage
- Storage pools, disk images (qcow2, raw and more), uploads with resume, and downloads
  from URLs with checksum verification (public addresses only).
- Resize, compact and rename images, clone VMs (linked or full), hot-plug disks and change
  media.
- **Snapshots:** internal and external (overlay) snapshots, with a tree view, plus
  automatic snapshots before risky operations.
- **Backups:** export a VM, with its disks, UEFI variables and TPM state, to a single
  checksummed bundle, live or offline, and import it elsewhere.
- Shared folders (virtiofs where available) and USB passthrough.

### Networking
- Named networks: NAT with a chosen subnet, passt (Linux), isolated switches between
  VMs, bridged, host-only and TAP.
- Per-NIC port forwards, checked for conflicts.

![Networks](docs/images/networks.png)

### Displays
- **In-browser console** (noVNC) with multiple viewers. Only one viewer controls the
  keyboard and mouse; the others watch.
- **SPICE** handoff to a native viewer (`.vv` file).
- **guacd** engine (`vnc:guacd`, `spice:guacd`) as an alternative browser client
  ([docs/guacd.md](docs/guacd.md)). On Windows, guacd runs inside WSL.
- Live thumbnails, screenshots, and session recording with WebM export.

![In-browser console](docs/images/vm-console.png)

### Security (for LAN exposure)
- First-run setup creates an admin account. Passwords use argon2id. Sessions are
  server-side with CSRF protection and login rate limiting. Scripts and the CLI use API
  tokens.
- The daemon **refuses to listen beyond loopback until setup is done**. On the network it
  serves **HTTPS** with its own CA (or your certificate) and HSTS.
- WebSockets use single-use tickets and Origin checks.
- An append-only **audit log** with CSV and JSON export.
- **Expert mode** gates root-equivalent features (raw passthrough, the QMP console). It is
  off by default, and every use is audited.
- Read [docs/security.md](docs/security.md) before exposing qemu-ui to a network.

![Security and system settings](docs/images/system.png)

### Isolation and limits
- Per-VM CPU, memory and disk I/O limits.
- **Linux:** `-sandbox` (seccomp), cgroup v2 limits, optional **per-VM users** (each
  QEMU runs as its own uid, with access granted by ACL through a small privileged
  helper), and an AppArmor profile.
- **Windows:** job objects for CPU and memory limits, and an optional restricted token
  for QEMU (no privileges, Administrators deny-only).
- A small privileged helper with a fixed request set handles the few operations that need
  root or admin rights ([design](docs/design/privileged-helper.md)).

### Operations
- Run as a service: `qemu-ui service install` writes systemd units on Linux and registers
  a Windows service on Windows.
- After a QEMU upgrade, VMs still on the old binary are flagged. Clocks are resynced after
  host sleep. When the host disk fills up, VMs pause instead of failing. Logs rotate.
  See [docs/operations.md](docs/operations.md).

### CLI and config as code
- `qemu-ui` covers the main API: VMs, snapshots, networks, pools, backups, jobs, tokens,
  the audit log and service install.
- `qemu-ui export` writes your networks and VMs as a JSON or TOML manifest. `qemu-ui apply`
  makes a daemon match one. It is idempotent, matches by name, and supports `--dry-run`
  and `--prune`. See [docs/cli.md](docs/cli.md).
- An OpenAPI document of the HTTP API is served by the daemon and checked against the
  routes in CI.

## Platforms

| Host | Status | Hardware acceleration |
|---|---|---|
| Linux | Supported, in CI | KVM |
| Windows 10/11 | Supported, in CI | WHPX (Windows Hypervisor Platform) |
| macOS | Not excluded by design, but untested and not in CI | (HVF) |

Guests of other architectures run under TCG (software emulation) on any host. The System
page shows which accelerators each installed QEMU binary offers, and a
[parity ledger](data/parity.toml) records what works natively, what needs setup and what
is impossible on each OS.

## Quick start

Everything the build needs is installed into the project folder under `.tools/`
(gitignored); nothing is installed system-wide.

```sh
scripts/bootstrap.sh          # Rust, a C toolchain (Windows), QEMU (Windows), web deps
source scripts/env.sh         # put .tools on PATH for this shell

cargo build --release -p qemu-ui-daemon -p qemu-ui-cli
(cd web && npm run build)     # the daemon serves web/dist

target/release/qemu-uid       # http://127.0.0.1:7480
```

Open http://127.0.0.1:7480 and complete first-run setup. On Windows, run these commands
from Git Bash. On Linux, install QEMU from your distribution, for example
`apt install qemu-system qemu-utils ovmf`; add `swtpm`, `passt` and `virtiofsd` if you
want TPM, passt networking or shared folders.

For development, run `cargo run -p qemu-ui-daemon` and `cd web && npm run dev`. The UI is
then on http://127.0.0.1:5173, proxied to the daemon.

Full instructions, including service install and options:
[docs/install.md](docs/install.md).

## Architecture

```
 browser (React UI)        qemu-ui CLI
        │  HTTPS / WebSocket    │  HTTP API + API token
        └──────────┬────────────┘
                   ▼
           qemu-uid (daemon)  ── store (SQLite), probe, compiler, rules, jobs
             │        │
     QMP over │        │ fixed request set
   AF_UNIX    ▼        ▼
     qemu-system-*   qemu-ui-helper (root / admin: taps, cgroups, per-VM users)
     (one detached
      process per VM)
```

| Path | What |
|---|---|
| `crates/qemu-ui-core` | Pure logic: spec model, capability model, compiler (spec → argv), lint rules, importers and exporters |
| `crates/qemu-ui-qmp` | Async QMP client |
| `crates/qemu-ui-daemon` | `qemu-uid`: discovery and probe, store, supervisor, HTTP API, consoles |
| `crates/qemu-ui-cli` | `qemu-ui`: CLI and config-as-code over the HTTP API |
| `crates/qemu-ui-helper` | Small privileged helper for operations that need root or admin |
| `crates/qemu-ui-winsec` | Windows job objects and restricted tokens (the only crate with `unsafe`) |
| `web/` | React + TypeScript UI. API types in `src/api/generated` are generated from Rust |
| `data/` | Data-driven behaviour: rules, templates, parity ledger, schema, OpenAPI, corpus |
| `docs/` | Documentation, built into a static site by `docs/site` |

## Documentation

- [docs/index.md](docs/index.md): the start page of the docs site (built in CI from
  `docs/`)
- [Install](docs/install.md) · [Security model](docs/security.md) ·
  [Caveats](docs/caveats.md) · [CLI](docs/cli.md) · [Operations](docs/operations.md) ·
  [Process survival](docs/process-survival.md) · [guacd](docs/guacd.md) ·
  [Validation rules](docs/rules/README.md)
- [plan.md](plan.md): the full specification and roadmap

## Roadmap

Milestones M0–M7 (foundations, single-VM lifecycle, storage, networking, compatibility
engine, rich display, hardening for LAN exposure, power features) and the cross-cutting
items are in. Remaining and future work is tracked in
[open issues](https://github.com/billsargent/qemu-ui/issues). Ideas such as migration
between hosts, a GDB stub panel and record/replay debugging are labelled `[idea]`.

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md). Work items map to issues, and every change goes
through a pull request with CI on Linux and Windows.

## Licence

qemu-ui is free software, licensed under the
[GNU Affero General Public License v3.0 or later](LICENSE) (AGPL-3.0-or-later).
You may use, modify and share it; if you run a modified version as a network
service, you must offer its source to the people who use it.

QEMU and the other tools qemu-ui runs are separate programs under their own
licences; bundled third-party code (such as guacamole-common-js, Apache-2.0)
keeps its own licence.
