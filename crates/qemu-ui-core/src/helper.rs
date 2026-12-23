//! Privileged-helper protocol and the pure parts of disk handling
//! (docs/design/privileged-helper.md, M2-10/M2-11).
//!
//! Requests are a closed enum: there is deliberately no way to ask the helper
//! to run a command or open an arbitrary path.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Protocol version; bumped on incompatible changes.
pub const PROTOCOL_VERSION: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Request {
    Hello {
        version: u32,
        secret: Option<String>,
    },
    ListDisks,
    ExportDisk {
        disk_id: String,
        writable: bool,
    },
    Unexport {
        export_id: String,
    },
    ListExports,
    /// Linux (M3-05): create the tap for NIC `nic` of VM `vm_id`, owned by
    /// the daemon user, on an allowlisted bridge or the host-only bridge.
    CreateTap {
        vm_id: String,
        nic: u32,
        network: TapNetwork,
        /// Open with several queues (virtio-net multiqueue).
        #[serde(default)]
        multi_queue: bool,
    },
    /// Remove a tap this helper created.
    DeleteTap {
        ifname: String,
    },
    /// What the configuration allows for tap networks.
    NetworkPolicy,
    /// Linux (M6-05): put a running QEMU (`pid`, which must be a
    /// `qemu-system-*` process of the daemon user) into its own cgroup v2
    /// group with these limits, or update them. The helper derives the
    /// cgroup files itself; the request never names files or paths.
    ApplyVmLimits {
        vm_id: String,
        pid: u32,
        #[serde(default)]
        cpu_max_percent: Option<u32>,
        #[serde(default)]
        cpu_weight: Option<u32>,
        #[serde(default)]
        memory_max_mib: Option<u64>,
    },
    /// Remove a VM's cgroup once its QEMU has exited.
    ReleaseVmLimits {
        vm_id: String,
    },
    /// What `[isolation]` enables (per-VM users, AppArmor).
    IsolationStatus,
    /// Linux (M6-05): start a VM's QEMU as that VM's own user. The helper
    /// allocates the uid, grants it access to exactly `grants` and the VM's
    /// directories, and runs `program args…` with that uid (and, when
    /// configured, under the AppArmor profile).
    SpawnVm {
        vm_id: String,
        program: String,
        args: Vec<String>,
        /// The VM's runtime dir (QMP/VNC sockets): handed to the VM user,
        /// with access kept for the daemon user.
        run_dir: String,
        /// The VM's data dir (NVRAM, TPM state, logs).
        vm_dir: String,
        /// Append-only log for QEMU's stdout/stderr, inside `vm_dir`.
        log: String,
        /// Image files the VM may open.
        #[serde(default)]
        grants: Vec<FileGrant>,
    },
    /// Signal a QEMU the helper started as a VM user (the daemon cannot
    /// signal another uid's process).
    SignalVm {
        vm_id: String,
        pid: u32,
        force: bool,
    },
    /// Withdraw a VM user's access once its QEMU has exited.
    ReleaseVm {
        vm_id: String,
        #[serde(default)]
        grants: Vec<FileGrant>,
    },
}

/// An image file a VM user may open.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FileGrant {
    pub path: String,
    pub writable: bool,
}

/// Where a tap goes.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum TapNetwork {
    Bridge { bridge: String },
    HostOnly,
}

/// A tap the helper created.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TapInfo {
    pub ifname: String,
    pub bridge: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Envelope<T> {
    pub id: u64,
    #[serde(flatten)]
    pub body: T,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum Response {
    Hello {
        version: u32,
    },
    Disks {
        disks: Vec<HostDisk>,
    },
    Exported {
        export: DiskExport,
    },
    Unexported,
    Exports {
        exports: Vec<DiskExport>,
    },
    TapCreated {
        tap: TapInfo,
    },
    TapDeleted,
    NetworkPolicy {
        bridges: Vec<String>,
        host_only: bool,
    },
    LimitsApplied {
        /// The cgroup's path, for diagnostics.
        cgroup: String,
    },
    LimitsReleased,
    Isolation {
        vm_users: bool,
        apparmor: bool,
    },
    VmSpawned {
        pid: u32,
        start_time: u64,
        uid: u32,
    },
    VmSignalled,
    VmReleased,
    Error {
        message: String,
    },
}

/// A host disk as the helper sees it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, TS)]
#[ts(export)]
pub struct HostDisk {
    /// Stable id: Linux `/dev/disk/by-id` name, Windows `UniqueId`.
    pub id: String,
    /// Human label: model / friendly name.
    pub label: String,
    #[ts(type = "number")]
    pub size_bytes: u64,
    /// `usb`, `nvme`, `sata`, `iscsi`, …
    pub bus: String,
    pub removable: bool,
    /// Holds the running OS (root, boot or system partition).
    pub system: bool,
    pub read_only: bool,
    /// Mounted partitions (Linux) or online volumes with access paths (Windows).
    pub in_use: Vec<String>,
    /// Windows: the disk is offline (its volumes are not mounted).
    pub offline: bool,
    /// Device path the helper opens (never supplied by the daemon).
    pub device_path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, TS)]
#[ts(export)]
pub struct DiskExport {
    pub export_id: String,
    pub disk_id: String,
    pub writable: bool,
    /// AF_UNIX socket of the NBD server.
    pub socket: String,
    /// NBD export name.
    pub export_name: String,
}

/// Administrator-owned helper configuration (`helper.toml`).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct HelperConfig {
    /// Linux: only this user may connect.
    #[serde(default)]
    pub daemon_user: Option<String>,
    #[serde(default)]
    pub disks: DiskPolicy,
    #[serde(default)]
    pub network: NetworkPolicy,
    #[serde(default)]
    pub isolation: IsolationPolicy,
}

/// `[isolation]` in helper.toml (M6-05).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct IsolationPolicy {
    /// Put each VM's QEMU in its own cgroup v2 group with its CPU and memory
    /// limits. Off unless the admin enables it.
    #[serde(default)]
    pub cgroups: bool,
    /// Parent group under the cgroup v2 mount (default `qemu-ui`).
    #[serde(default)]
    pub cgroup_parent: Option<String>,
    /// Run each VM's QEMU as its own uid from `vm_uid_base..+vm_uid_count`.
    /// Off unless the admin enables it.
    #[serde(default)]
    pub vm_users: bool,
    /// First uid of the per-VM range (default 200000). The range must not
    /// overlap real accounts; the helper refuses uids that have one.
    #[serde(default)]
    pub vm_uid_base: Option<u32>,
    /// Size of the range (default 1000).
    #[serde(default)]
    pub vm_uid_count: Option<u32>,
    /// Supplementary groups QEMU keeps as the VM's user, by name. Default:
    /// `kvm` when the host has that group (`/dev/kvm` is often `0660
    /// root:kvm`); `[]` for none. Each named group must exist.
    #[serde(default)]
    pub vm_groups: Option<Vec<String>>,
    /// AppArmor profile to confine QEMU with (e.g. `qemu-ui-vm`), loaded
    /// from `apparmor_profile_file` when it is not loaded yet. Off when
    /// absent.
    #[serde(default)]
    pub apparmor_profile: Option<String>,
    /// Profile source for `apparmor_parser -r`; default
    /// `/etc/apparmor.d/qemu-ui-vm`.
    #[serde(default)]
    pub apparmor_profile_file: Option<String>,
}

pub const DEFAULT_VM_UID_BASE: u32 = 200_000;
pub const DEFAULT_VM_UID_COUNT: u32 = 1000;

impl IsolationPolicy {
    /// The per-VM uid range, or why it is unusable.
    pub fn uid_range(&self) -> Result<std::ops::Range<u32>, String> {
        let base = self.vm_uid_base.unwrap_or(DEFAULT_VM_UID_BASE);
        let count = self.vm_uid_count.unwrap_or(DEFAULT_VM_UID_COUNT);
        if base < 1000 {
            return Err("helper.toml: vm_uid_base must be at least 1000".into());
        }
        if count == 0 {
            return Err("helper.toml: vm_uid_count must be at least 1".into());
        }
        let end = base
            .checked_add(count)
            .filter(|e| *e < u32::MAX - 1)
            .ok_or("helper.toml: the vm uid range overflows")?;
        Ok(base..end)
    }
}

/// The AppArmor profile name, if it is one the helper will pass on.
pub fn valid_profile_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        && !name.starts_with('.')
}

/// Allocate a uid for `vm_id` given existing assignments: the VM's own if it
/// has one, else the lowest free uid in `range` not in `taken_by_accounts`.
pub fn allocate_vm_uid(
    assigned: &std::collections::BTreeMap<String, u32>,
    vm_id: &str,
    range: std::ops::Range<u32>,
    taken_by_accounts: &dyn Fn(u32) -> bool,
) -> Result<u32, String> {
    if let Some(uid) = assigned.get(vm_id) {
        return Ok(*uid);
    }
    let used: std::collections::BTreeSet<u32> = assigned.values().copied().collect();
    range
        .clone()
        .find(|u| !used.contains(u) && !taken_by_accounts(*u))
        .ok_or_else(|| {
            format!(
                "no free uid left in {}..{}; raise vm_uid_count in helper.toml",
                range.start, range.end
            )
        })
}

/// VM ids the helper accepts in cgroup names: what the daemon generates.
pub fn valid_vm_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

/// Host files that expert passthrough options make QEMU open, as grants for
/// a per-VM user: `-drive file=`, `-blockdev …filename=`, `-cdrom`, `-hda`,
/// `-kernel` and the like. Only absolute paths count (not `nbd:`, `json:`
/// or other protocols); writable unless the option makes them read-only.
/// The daemon canonicalizes them and the helper checks each one again.
pub fn passthrough_files(tokens: &[String]) -> Vec<FileGrant> {
    use crate::import_argv::parse_opts;
    let mut out: Vec<FileGrant> = Vec::new();
    let mut add = |path: &str, writable: bool| {
        if !path.starts_with('/') {
            return;
        }
        match out.iter_mut().find(|g| g.path == path) {
            Some(g) => g.writable |= writable,
            None => out.push(FileGrant {
                path: path.into(),
                writable,
            }),
        }
    };
    let on = |v: &str| matches!(v, "on" | "true" | "yes" | "1" | "");
    let mut it = tokens.iter();
    while let Some(tok) = it.next() {
        if !tok.starts_with('-') {
            continue;
        }
        // `-opt value`, or `-opt=value` / `--opt=value`.
        let (opt, inline) = match tok.split_once('=') {
            Some((o, v)) => (o, Some(v.to_string())),
            None => (tok.as_str(), None),
        };
        let name = opt.trim_start_matches('-');
        let mut value = || inline.clone().or_else(|| it.next().cloned());
        match name {
            "cdrom" | "kernel" | "initrd" | "dtb" | "bios" => {
                if let Some(v) = value() {
                    add(&v, false);
                }
            }
            "hda" | "hdb" | "hdc" | "hdd" | "fda" | "fdb" | "mtdblock" | "sd" | "pflash" => {
                if let Some(v) = value() {
                    add(&v, true);
                }
            }
            "drive" | "blockdev" | "device" | "fw_cfg" => {
                let Some(v) = value() else { continue };
                let implied = (name == "device").then_some("driver");
                let kv = parse_opts(&v, implied);
                let get = |k: &str| kv.iter().find(|(key, _)| key == k).map(|(_, v)| v.as_str());
                let readonly = name == "device"
                    || name == "fw_cfg"
                    || get("media") == Some("cdrom")
                    || kv.iter().any(|(k, v)| {
                        (k == "readonly" || k == "read-only" || k.ends_with(".read-only")) && on(v)
                    });
                for (k, v) in &kv {
                    let file_key = match name {
                        "drive" => k == "file" || k.ends_with(".filename"),
                        "blockdev" => k == "filename" || k.ends_with(".filename"),
                        // `-device loader,file=` and `-fw_cfg name=…,file=`.
                        _ => k == "file",
                    };
                    if file_key {
                        add(v, !readonly);
                    }
                }
            }
            _ => {}
        }
    }
    out
}

/// `[network]` in helper.toml (M3-05).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct NetworkPolicy {
    /// Existing host bridges VMs may join, e.g. `["br0"]`.
    #[serde(default)]
    pub bridges: Vec<String>,
    /// The helper-managed host-only bridge; absent = disabled.
    #[serde(default)]
    pub host_only: Option<HostOnlyPolicy>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HostOnlyPolicy {
    #[serde(default = "default_host_only_bridge")]
    pub bridge: String,
    /// The host's address on it (CIDR).
    #[serde(default = "default_host_only_address")]
    pub address: String,
}

fn default_host_only_bridge() -> String {
    "qui-hostonly".into()
}

fn default_host_only_address() -> String {
    "10.213.0.1/24".into()
}

/// The bridge a tap request resolves to, or why it is refused.
pub fn check_tap(policy: &NetworkPolicy, network: &TapNetwork) -> Result<String, String> {
    match network {
        TapNetwork::Bridge { bridge } => {
            if !crate::hostnet::valid_bridge(bridge) {
                return Err(format!("'{bridge}' is not an interface name"));
            }
            if !policy.bridges.iter().any(|b| b == bridge) {
                return Err(format!(
                    "bridge '{bridge}' is not in the helper's allowlist; an administrator must add it to                      [network] bridges in helper.toml"
                ));
            }
            Ok(bridge.clone())
        }
        TapNetwork::HostOnly => {
            let h = policy.host_only.as_ref().ok_or(
                "host-only networking is disabled; an administrator must add [network.host_only] to helper.toml",
            )?;
            if !crate::hostnet::valid_bridge(&h.bridge) {
                return Err(format!(
                    "helper.toml: host-only bridge '{}' is not an interface name",
                    h.bridge
                ));
            }
            if !crate::hostnet::valid_host_address(&h.address) {
                return Err(format!(
                    "helper.toml: host-only address '{}' must be a host address in CIDR form, e.g. 10.213.0.1/24",
                    h.address
                ));
            }
            Ok(h.bridge.clone())
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct DiskPolicy {
    /// Allow any removable disk (USB sticks, card readers).
    #[serde(default)]
    pub allow_removable: bool,
    /// Allow writable exports at all (default: read-only only).
    #[serde(default)]
    pub allow_writable: bool,
    /// Explicitly allowed disk ids.
    #[serde(default)]
    pub allow: Vec<String>,
}

/// Why a disk may not be exported, or `Ok` if it may.
pub fn check_export(
    disk: &HostDisk,
    policy: &DiskPolicy,
    writable: bool,
    windows: bool,
) -> Result<(), String> {
    // Never configurable: the running OS's own disk.
    if disk.system {
        return Err(format!(
            "'{}' holds the running operating system and can never be attached",
            disk.label
        ));
    }
    if !(policy.allow.iter().any(|a| a == &disk.id) || (policy.allow_removable && disk.removable)) {
        return Err(format!(
            "'{}' is not in the helper's allowlist; an administrator must add its id ({}) to helper.toml",
            disk.label, disk.id
        ));
    }
    if writable && !policy.allow_writable {
        return Err("writable disk exports are disabled in helper.toml (allow_writable)".into());
    }
    if writable && disk.read_only {
        return Err(format!("'{}' is read-only", disk.label));
    }
    if windows {
        if !disk.offline {
            return Err(format!(
                "'{}' is online; Windows locks online volumes. Take it offline first (elevated PowerShell: \
                 Set-Disk -UniqueId '{}' -IsOffline $true)",
                disk.label, disk.id
            ));
        }
    } else if !disk.in_use.is_empty() {
        return Err(format!(
            "'{}' is in use ({}); unmount it first",
            disk.label,
            disk.in_use.join(", ")
        ));
    }
    Ok(())
}

// --------------------------------------------------------------- parsers

/// Parse Windows `Get-Disk | ConvertTo-Json` plus `Get-Partition` output.
/// `ConvertTo-Json` emits an object instead of an array for a single item.
pub fn parse_windows_disks(
    disks_json: &str,
    partitions_json: &str,
) -> Result<Vec<HostDisk>, String> {
    fn items(s: &str) -> Result<Vec<serde_json::Value>, String> {
        let s = s.trim();
        if s.is_empty() {
            return Ok(vec![]);
        }
        let v: serde_json::Value = serde_json::from_str(s).map_err(|e| e.to_string())?;
        Ok(match v {
            serde_json::Value::Array(a) => a,
            other => vec![other],
        })
    }
    let parts = items(partitions_json)?;
    let mut out = Vec::new();
    for d in items(disks_json)? {
        let number = d["Number"].as_u64().ok_or("disk without Number")?;
        let bus = d["BusType"]
            .as_str()
            .unwrap_or("unknown")
            .to_ascii_lowercase();
        let in_use: Vec<String> = parts
            .iter()
            .filter(|p| p["DiskNumber"].as_u64() == Some(number))
            .filter_map(|p| {
                let letter = p["DriveLetter"]
                    .as_str()
                    .filter(|l| !l.trim().is_empty() && *l != "\u{0}");
                letter.map(|l| format!("{l}:"))
            })
            .collect();
        out.push(HostDisk {
            id: d["UniqueId"].as_str().unwrap_or_default().to_string(),
            label: d["FriendlyName"]
                .as_str()
                .unwrap_or("disk")
                .trim()
                .to_string(),
            size_bytes: d["Size"].as_u64().unwrap_or(0),
            removable: matches!(bus.as_str(), "usb" | "sd" | "mmc"),
            bus,
            system: d["IsSystem"].as_bool().unwrap_or(false)
                || d["IsBoot"].as_bool().unwrap_or(false),
            read_only: d["IsReadOnly"].as_bool().unwrap_or(false),
            in_use,
            offline: d["IsOffline"].as_bool().unwrap_or(false),
            device_path: format!(r"\\.\PhysicalDrive{number}"),
        });
    }
    out.retain(|d| !d.id.is_empty());
    Ok(out)
}

/// Parse `lsblk --json --bytes -o NAME,PATH,SIZE,TYPE,TRAN,RM,RO,MODEL,MOUNTPOINTS`
/// and map disks to their `/dev/disk/by-id` names (`by_id`: (link name, target path)).
pub fn parse_lsblk(json: &str, by_id: &[(String, String)]) -> Result<Vec<HostDisk>, String> {
    let v: serde_json::Value = serde_json::from_str(json).map_err(|e| e.to_string())?;
    fn mounts(dev: &serde_json::Value, acc: &mut Vec<String>) {
        if let Some(m) = dev["mountpoints"].as_array() {
            acc.extend(
                m.iter()
                    .filter_map(|x| x.as_str())
                    .filter(|s| !s.is_empty())
                    .map(String::from),
            );
        }
        if let Some(m) = dev["mountpoint"].as_str() {
            acc.push(m.to_string());
        }
        for c in dev["children"].as_array().into_iter().flatten() {
            mounts(c, acc);
        }
    }
    let truthy = |x: &serde_json::Value| {
        x.as_bool().unwrap_or(false) || x.as_str() == Some("1") || x.as_u64() == Some(1)
    };
    let mut out = Vec::new();
    for dev in v["blockdevices"].as_array().into_iter().flatten() {
        if dev["type"].as_str() != Some("disk") {
            continue;
        }
        let path = dev["path"]
            .as_str()
            .map(String::from)
            .unwrap_or_else(|| format!("/dev/{}", dev["name"].as_str().unwrap_or_default()));
        // Prefer a wwn-/nvme-eui ids? Any stable id works; take the shortest
        // non-partition link for readability, preferring usb-/ata-/nvme- names.
        let mut ids: Vec<&String> = by_id
            .iter()
            .filter(|(name, target)| target == &path && !name.contains("-part"))
            .map(|(name, _)| name)
            .collect();
        ids.sort_by_key(|n| (n.starts_with("wwn-") || n.contains("eui."), n.len()));
        let Some(id) = ids.first().map(|s| s.to_string()) else {
            continue;
        };
        let mut in_use = Vec::new();
        mounts(dev, &mut in_use);
        let system = in_use
            .iter()
            .any(|m| matches!(m.as_str(), "/" | "/boot" | "/boot/efi" | "/usr" | "[SWAP]"));
        out.push(HostDisk {
            label: dev["model"].as_str().unwrap_or("disk").trim().to_string(),
            size_bytes: dev["size"].as_u64().unwrap_or(0),
            bus: dev["tran"].as_str().unwrap_or("unknown").to_string(),
            removable: truthy(&dev["rm"]),
            system,
            read_only: truthy(&dev["ro"]),
            in_use,
            offline: false,
            device_path: format!("/dev/disk/by-id/{id}"),
            id,
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passthrough_files_finds_host_paths() {
        let toks: Vec<String> = [
            "-drive",
            "file=/srv/a.qcow2,if=virtio",
            "-drive",
            "file=/srv/b.raw,readonly=on",
            "-drive",
            "file=/srv/c.iso,media=cdrom",
            "-drive",
            "file=nbd:localhost:1234",
            "-blockdev",
            r#"{"driver":"qcow2","node-name":"x","file":{"driver":"file","filename":"/srv/d.qcow2"}}"#,
            "-blockdev",
            "driver=file,node-name=y,filename=/srv/e.img,read-only=on",
            "-cdrom",
            "/srv/f.iso",
            "-hdb",
            "/srv/g.img",
            "-kernel",
            "/boot/vmlinuz",
            "-device",
            "loader,file=/srv/h.bin",
            "-device",
            "virtio-rng-pci",
            "-cdrom=/srv/i.iso",
            "-snapshot",
            "-drive",
            "file=relative.img",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let got: Vec<(String, bool)> = passthrough_files(&toks)
            .into_iter()
            .map(|g| (g.path, g.writable))
            .collect();
        let want = [
            ("/srv/a.qcow2", true),
            ("/srv/b.raw", false),
            ("/srv/c.iso", false),
            ("/srv/d.qcow2", true),
            ("/srv/e.img", false),
            ("/srv/f.iso", false),
            ("/srv/g.img", true),
            ("/boot/vmlinuz", false),
            ("/srv/h.bin", false),
            ("/srv/i.iso", false),
        ];
        let want: Vec<(String, bool)> = want.iter().map(|(p, w)| (p.to_string(), *w)).collect();
        assert_eq!(got, want);
        // The same file named twice is writable if either use writes.
        let twice: Vec<String> = ["-cdrom", "/x", "-hda", "/x"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(
            passthrough_files(&twice),
            vec![FileGrant {
                path: "/x".into(),
                writable: true
            }]
        );
    }

    #[test]
    fn vm_uids_are_stable_unique_and_skip_accounts() {
        let policy = IsolationPolicy {
            vm_users: true,
            vm_uid_base: Some(5000),
            vm_uid_count: Some(3),
            ..Default::default()
        };
        let range = policy.uid_range().unwrap();
        let mut assigned = std::collections::BTreeMap::new();
        let account = |u: u32| u == 5000; // a real user already has 5000
        let a = allocate_vm_uid(&assigned, "a", range.clone(), &account).unwrap();
        assert_eq!(a, 5001);
        assigned.insert("a".to_string(), a);
        assert_eq!(
            allocate_vm_uid(&assigned, "a", range.clone(), &account),
            Ok(5001)
        );
        let b = allocate_vm_uid(&assigned, "b", range.clone(), &account).unwrap();
        assert_eq!(b, 5002);
        assigned.insert("b".to_string(), b);
        assert!(
            allocate_vm_uid(&assigned, "c", range, &account).is_err(),
            "range full"
        );

        for bad in [
            IsolationPolicy {
                vm_uid_base: Some(0),
                ..Default::default()
            },
            IsolationPolicy {
                vm_uid_count: Some(0),
                ..Default::default()
            },
            IsolationPolicy {
                vm_uid_base: Some(u32::MAX - 2),
                ..Default::default()
            },
        ] {
            assert!(bad.uid_range().is_err(), "{bad:?}");
        }
        assert!(valid_profile_name("qemu-ui-vm"));
        for bad in ["", ".hidden", "a/b", "x y", "unconfined;rm"] {
            assert!(!valid_profile_name(bad), "{bad}");
        }
    }

    #[test]
    fn spawn_requests_round_trip() {
        let r = Request::SpawnVm {
            vm_id: "v1".into(),
            program: "/usr/bin/qemu-system-x86_64".into(),
            args: vec!["-nodefaults".into()],
            run_dir: "/run/qemu-ui/v1".into(),
            vm_dir: "/var/lib/qemu-ui/vms/v1".into(),
            log: "/var/lib/qemu-ui/vms/v1/logs/run-1.log".into(),
            grants: vec![FileGrant {
                path: "/pool/a.qcow2".into(),
                writable: true,
            }],
        };
        let j = serde_json::to_string(&r).unwrap();
        assert!(j.contains(r#""op":"spawn_vm""#), "{j}");
        assert_eq!(serde_json::from_str::<Request>(&j).unwrap(), r);
    }

    // Synthetic fixtures shaped like real tool output (no real ids or serials).
    const WIN_DISKS: &str = r#"[
      {"Number":0,"UniqueId":"eui.0000AAAA0000BBBB","FriendlyName":"Example NVMe SSD","BusType":"NVMe",
       "IsSystem":true,"IsBoot":true,"IsOffline":false,"IsReadOnly":false,"Size":500107862016},
      {"Number":2,"UniqueId":"USBSTOR\\DISK&VEN_EXAMPLE&PROD_STICK\\0001","FriendlyName":"Example USB Stick",
       "BusType":"USB","IsSystem":false,"IsBoot":false,"IsOffline":false,"IsReadOnly":false,"Size":16008609792},
      {"Number":3,"UniqueId":"6002248000000000000000000000AAAA","FriendlyName":"Spare SATA","BusType":"SATA",
       "IsSystem":false,"IsBoot":false,"IsOffline":true,"IsReadOnly":false,"Size":1000204886016}
    ]"#;
    const WIN_PARTS: &str = r#"[
      {"DiskNumber":0,"PartitionNumber":3,"DriveLetter":"C"},
      {"DiskNumber":2,"PartitionNumber":1,"DriveLetter":"E"},
      {"DiskNumber":3,"PartitionNumber":1,"DriveLetter":"\u0000"}
    ]"#;

    const LSBLK: &str = r#"{"blockdevices":[
      {"name":"nvme0n1","path":"/dev/nvme0n1","size":512110190592,"type":"disk","tran":"nvme","rm":false,"ro":false,
       "model":"Example NVMe","mountpoints":[null],
       "children":[{"name":"nvme0n1p1","path":"/dev/nvme0n1p1","type":"part","mountpoints":["/boot/efi"]},
                   {"name":"nvme0n1p2","path":"/dev/nvme0n1p2","type":"part","mountpoints":["/"]}]},
      {"name":"sdb","path":"/dev/sdb","size":16008609792,"type":"disk","tran":"usb","rm":true,"ro":false,
       "model":"Example Stick","mountpoints":[null],
       "children":[{"name":"sdb1","path":"/dev/sdb1","type":"part","mountpoints":["/media/stick"]}]},
      {"name":"sdc","path":"/dev/sdc","size":1000204886016,"type":"disk","tran":"sata","rm":false,"ro":false,
       "model":"Spare SATA","mountpoints":[null]},
      {"name":"loop0","path":"/dev/loop0","size":1,"type":"loop","mountpoints":["/snap/x"]}
    ]}"#;

    fn by_id() -> Vec<(String, String)> {
        [
            ("nvme-Example_NVMe_1234", "/dev/nvme0n1"),
            ("nvme-eui.0000aaaa", "/dev/nvme0n1"),
            ("nvme-Example_NVMe_1234-part2", "/dev/nvme0n1p2"),
            ("usb-Example_Stick_0001-0:0", "/dev/sdb"),
            ("ata-Spare_SATA_XYZ", "/dev/sdc"),
            ("wwn-0x5000c500aaaa", "/dev/sdc"),
        ]
        .into_iter()
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .collect()
    }

    #[test]
    fn windows_parsing() {
        let d = parse_windows_disks(WIN_DISKS, WIN_PARTS).unwrap();
        assert_eq!(d.len(), 3);
        assert!(d[0].system);
        assert_eq!(d[0].device_path, r"\\.\PhysicalDrive0");
        assert!(d[1].removable && !d[1].offline);
        assert_eq!(d[1].in_use, ["E:"]);
        assert!(
            d[2].offline && d[2].in_use.is_empty(),
            "NUL drive letter is no letter"
        );
        // A single disk serialises as an object, not an array.
        let one = parse_windows_disks(
            r#"{"Number":5,"UniqueId":"X","FriendlyName":"Solo","BusType":"USB","Size":1}"#,
            "",
        )
        .unwrap();
        assert_eq!(one.len(), 1);
    }

    #[test]
    fn lsblk_parsing() {
        let d = parse_lsblk(LSBLK, &by_id()).unwrap();
        assert_eq!(d.len(), 3, "loop devices are skipped");
        assert!(d[0].system, "root is mounted from it");
        assert_eq!(
            d[0].id, "nvme-Example_NVMe_1234",
            "readable id preferred over eui"
        );
        assert!(d[1].removable);
        assert_eq!(d[1].in_use, ["/media/stick"]);
        assert_eq!(d[2].id, "ata-Spare_SATA_XYZ");
        assert_eq!(d[2].device_path, "/dev/disk/by-id/ata-Spare_SATA_XYZ");
    }

    #[test]
    fn export_policy() {
        let win = parse_windows_disks(WIN_DISKS, WIN_PARTS).unwrap();
        let lin = parse_lsblk(LSBLK, &by_id()).unwrap();
        let none = DiskPolicy::default();
        let removable = DiskPolicy {
            allow_removable: true,
            ..Default::default()
        };
        let spare = DiskPolicy {
            allow: vec![win[2].id.clone(), lin[2].id.clone()],
            ..Default::default()
        };

        // Nothing by default; the system disk never, even if listed.
        assert!(
            check_export(&win[2], &none, false, true)
                .unwrap_err()
                .contains("allowlist")
        );
        let sys = DiskPolicy {
            allow: vec![win[0].id.clone()],
            allow_removable: true,
            allow_writable: true,
        };
        assert!(
            check_export(&win[0], &sys, false, true)
                .unwrap_err()
                .contains("operating system")
        );

        // Windows: online removable stick refused until offline; offline spare allowed read-only.
        assert!(
            check_export(&win[1], &removable, false, true)
                .unwrap_err()
                .contains("Set-Disk")
        );
        assert!(check_export(&win[2], &spare, false, true).is_ok());
        assert!(
            check_export(&win[2], &spare, true, true)
                .unwrap_err()
                .contains("allow_writable")
        );

        // Linux: mounted stick refused; unmounted spare allowed.
        assert!(
            check_export(&lin[1], &removable, false, false)
                .unwrap_err()
                .contains("unmount")
        );
        assert!(check_export(&lin[2], &spare, false, false).is_ok());
    }

    #[test]
    fn tap_policy() {
        let none = NetworkPolicy::default();
        let br = TapNetwork::Bridge {
            bridge: "br0".into(),
        };
        assert!(check_tap(&none, &br).unwrap_err().contains("allowlist"));
        assert!(
            check_tap(&none, &TapNetwork::HostOnly)
                .unwrap_err()
                .contains("disabled")
        );
        let cfg: HelperConfig = toml::from_str(
            "[network]
bridges = [\"br0\"]
[network.host_only]
",
        )
        .unwrap();
        assert_eq!(check_tap(&cfg.network, &br).unwrap(), "br0");
        assert_eq!(
            check_tap(&cfg.network, &TapNetwork::HostOnly).unwrap(),
            "qui-hostonly"
        );
        assert!(
            check_tap(
                &cfg.network,
                &TapNetwork::Bridge {
                    bridge: "br1".into()
                }
            )
            .is_err()
        );
        let bad = NetworkPolicy {
            bridges: vec![],
            host_only: Some(HostOnlyPolicy {
                bridge: "qui-hostonly".into(),
                address: "10.0.0.0/24".into(),
            }),
        };
        assert!(check_tap(&bad, &TapNetwork::HostOnly).is_err());
        let req = serde_json::to_string(&Request::CreateTap {
            vm_id: "0a1b2c3d".into(),
            nic: 0,
            network: TapNetwork::HostOnly,
            multi_queue: false,
        })
        .unwrap();
        assert!(
            req.contains(r#""op":"create_tap""#) && req.contains(r#""kind":"host-only""#),
            "{req}"
        );
    }

    #[test]
    fn protocol_is_tagged_json() {
        let r = Envelope {
            id: 7,
            body: Request::ExportDisk {
                disk_id: "x".into(),
                writable: false,
            },
        };
        let s = serde_json::to_string(&r).unwrap();
        assert_eq!(
            s,
            r#"{"id":7,"op":"export_disk","disk_id":"x","writable":false}"#
        );
        let back: Envelope<Request> = serde_json::from_str(&s).unwrap();
        assert_eq!(back, r);
        // Unknown operations are rejected by deserialisation.
        assert!(
            serde_json::from_str::<Envelope<Request>>(r#"{"id":1,"op":"run","cmd":"sh"}"#).is_err()
        );
    }
}
