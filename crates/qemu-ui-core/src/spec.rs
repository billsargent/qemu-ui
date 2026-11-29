//! VM spec v1 (plan.md §5.1): the declarative, versioned desired state of a
//! VM. Compiled to argv by [`crate::compile`].
//!
//! The spec never holds host paths: images are referenced by pool + name,
//! firmware by descriptor id. The only exception is `passthrough`, which is
//! an expert surface (plan.md §5.3).

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Current spec format version.
pub const SPEC_VERSION: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, TS, JsonSchema)]
#[ts(export)]
pub struct VmSpec {
    pub spec_version: u32,
    /// `[A-Za-z0-9][A-Za-z0-9._-]{0,62}`; also used in `-name`.
    pub name: String,
    /// Target architecture in QEMU naming.
    pub arch: String,
    /// Versioned machine type; aliases are pinned at creation (§5.2).
    pub machine: MachineSpec,
    /// `auto`, or an accelerator name (`kvm`, `whpx`, `hvf`, `tcg`).
    #[serde(default = "auto")]
    pub accel: String,
    pub cpu: CpuSpec,
    pub memory: MemorySpec,
    #[serde(default)]
    pub firmware: FirmwareSpec,
    #[serde(default)]
    pub disks: Vec<DiskSpec>,
    #[serde(default)]
    pub nics: Vec<NicSpec>,
    #[serde(default)]
    pub display: DisplaySpec,
    #[serde(default)]
    pub input: InputSpec,
    /// Host folders shared into the guest (Linux hosts; plan.md §9.6).
    #[serde(default)]
    pub shares: Vec<ShareSpec>,
    /// Host USB devices passed through to the guest (M2-12).
    #[serde(default)]
    pub usb: Vec<UsbPassthrough>,
    /// Devices added from the palette (M4-05); ids `qui-xdev<N>`.
    #[serde(default)]
    pub devices: Vec<crate::devices::DeviceSpec>,
    /// CPU, memory and disk IO limits (M6-07).
    #[serde(default)]
    pub limits: crate::limits::ResourceLimits,
    /// Guest agent channel and cloud-init seed (M7-02/03).
    #[serde(default)]
    pub guest: crate::guest::GuestSpec,
    /// An emulated TPM 2.0 backed by an `swtpm` sidecar (M7-07). Only
    /// available where the probe finds a TPM backend.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tpm: Option<TpmSpec>,
    /// Raw argv tokens appended after generated options (§5.3).
    #[serde(default)]
    pub passthrough: Vec<String>,
}

fn auto() -> String {
    "auto".into()
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, TS, JsonSchema)]
#[ts(export)]
pub struct MachineSpec {
    #[serde(rename = "type")]
    pub type_name: String,
    /// Extra `-machine` properties, e.g. `smm=on`.
    #[serde(default)]
    pub props: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, TS, JsonSchema)]
#[ts(export)]
pub struct CpuSpec {
    /// CPU model; `None` uses the machine default.
    #[serde(default)]
    pub model: Option<String>,
    /// Extra CPU properties, e.g. `hv-passthrough=on`.
    #[serde(default)]
    pub props: BTreeMap<String, String>,
    /// Total vCPUs.
    pub count: u32,
    #[serde(default)]
    pub topology: Option<Topology>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, TS, JsonSchema)]
#[ts(export)]
pub struct Topology {
    pub sockets: u32,
    pub cores: u32,
    pub threads: u32,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, TS, JsonSchema)]
#[ts(export)]
pub struct MemorySpec {
    #[ts(type = "number")]
    pub size_mib: u64,
}

/// An emulated TPM 2.0 (plan.md §5.1). State lives with the VM; the daemon
/// runs `swtpm` for it on every start.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, TS, JsonSchema)]
#[ts(export)]
pub struct TpmSpec {
    /// `tpm-crb` (UEFI guests, Windows 11) or `tpm-tis`.
    pub model: String,
}

/// TPM device models the compiler accepts.
pub const TPM_MODELS: &[&str] = &["tpm-crb", "tpm-tis"];

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, TS, JsonSchema)]
#[serde(tag = "kind", rename_all = "kebab-case")]
#[ts(export)]
pub enum FirmwareSpec {
    /// Whatever the machine boots by default (SeaBIOS on x86, built-in elsewhere).
    #[default]
    Default,
    /// Firmware from a descriptor, e.g. UEFI. The daemon keeps the per-VM
    /// NVRAM copy (as qcow2, so internal snapshots work).
    Descriptor { id: String },
}

#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, TS, JsonSchema,
)]
#[ts(export)]
pub struct ImageRef {
    pub pool: String,
    /// File name inside the pool. No path separators.
    pub name: String,
}

#[derive(
    Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord, Hash, TS, JsonSchema,
)]
#[serde(rename_all = "kebab-case")]
#[ts(export)]
pub enum DiskBus {
    /// virtio-blk on PCI (or virtio-mmio machines).
    Virtio,
    /// virtio-scsi controller + scsi-hd / scsi-cd.
    Scsi,
    /// NVMe controller per disk.
    Nvme,
    /// IDE / AHCI (q35 has AHCI built in).
    Ide,
    /// usb-storage on an xHCI controller.
    Usb,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq, TS, JsonSchema)]
#[serde(rename_all = "kebab-case")]
#[ts(export)]
pub enum Media {
    #[default]
    Disk,
    Cdrom,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq, TS, JsonSchema)]
#[serde(rename_all = "kebab-case")]
#[ts(export)]
pub enum CacheMode {
    /// O_DIRECT, flushes honoured. Best default for most guests.
    #[default]
    None,
    Writeback,
    Writethrough,
    Directsync,
    /// Ignores flushes: fast, loses data on host crash.
    Unsafe,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, TS, JsonSchema)]
#[ts(export)]
pub struct DiskSpec {
    pub image: ImageRef,
    pub bus: DiskBus,
    #[serde(default)]
    pub media: Media,
    #[serde(default)]
    pub readonly: bool,
    #[serde(default)]
    pub boot_index: Option<u32>,
    #[serde(default)]
    pub cache: CacheMode,
    /// `threads`, `native`, `io_uring`; `None` picks a platform default.
    #[serde(default)]
    pub aio: Option<String>,
    #[serde(default = "yes")]
    pub discard: bool,
    /// Index used in this disk's QEMU ids (`qui-disk<N>`, `qui-dev<N>`).
    /// Absent: the disk's position in `disks`. Hotplug pins it so a disk
    /// keeps its ids when others are added or removed while the VM runs
    /// (and across restarts). Must be unique within a spec.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub slot: Option<u32>,
}

impl DiskSpec {
    /// The index in this disk's QEMU ids, given its position in `disks`.
    pub fn node_index(&self, position: usize) -> usize {
        self.slot.map_or(position, |s| s as usize)
    }
}

/// QEMU format node name of the disk at `position` (`qui-disk<N>`).
pub fn disk_node(spec: &VmSpec, position: usize) -> String {
    format!("qui-disk{}", spec.disks[position].node_index(position))
}

/// Position in `disks` of the disk whose ids use index `n`.
pub fn disk_position(spec: &VmSpec, n: usize) -> Option<usize> {
    spec.disks
        .iter()
        .enumerate()
        .position(|(i, d)| d.node_index(i) == n)
}

/// The next index no disk of `spec` uses, for a disk added while running.
pub fn next_disk_index(specs: &[&VmSpec]) -> usize {
    specs
        .iter()
        .flat_map(|s| s.disks.iter().enumerate().map(|(i, d)| d.node_index(i) + 1))
        .max()
        .unwrap_or(0)
}

/// Pin every disk's slot to its current node index (no change to any id).
pub fn pin_disk_slots(spec: &mut VmSpec) {
    for (i, d) in spec.disks.iter_mut().enumerate() {
        d.slot = Some(d.node_index(i) as u32);
    }
}

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, TS, JsonSchema)]
#[ts(export)]
pub struct PortForward {
    /// `tcp` or `udp`.
    pub proto: String,
    /// Host address to bind; loopback unless deliberately widened.
    pub host_addr: String,
    pub host_port: u16,
    pub guest_port: u16,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, TS, JsonSchema)]
#[serde(tag = "kind", rename_all = "kebab-case")]
#[ts(export)]
pub enum NicBackend {
    /// This VM's own slirp NAT.
    User {
        #[serde(default)]
        forwards: Vec<PortForward>,
    },
    /// Attached to a network object by id (M3-01). Forwards apply only to
    /// network kinds that take them (NAT).
    Network {
        network: String,
        #[serde(default)]
        forwards: Vec<PortForward>,
    },
}

impl NicBackend {
    pub fn forwards(&self) -> &[PortForward] {
        match self {
            NicBackend::User { forwards } | NicBackend::Network { forwards, .. } => forwards,
        }
    }

    pub fn forwards_mut(&mut self) -> &mut Vec<PortForward> {
        match self {
            NicBackend::User { forwards } | NicBackend::Network { forwards, .. } => forwards,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, TS, JsonSchema)]
#[ts(export)]
pub struct NicSpec {
    pub backend: NicBackend,
    /// Device model, e.g. `virtio-net-pci`, `e1000e`.
    pub model: String,
    /// Locally administered MAC; assigned at creation when absent.
    #[serde(default)]
    pub mac: Option<String>,
    /// Queue pairs (multiqueue). Needs a virtio-net model and a tap-style
    /// backend; absent means one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub queues: Option<u16>,
    /// virtio-net offload toggles; absent leaves QEMU's defaults.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub virtio: Option<VirtioNetOptions>,
}

/// virtio-net feature toggles (M3-07). Each `None` keeps QEMU's default (on).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, TS, JsonSchema)]
#[ts(export)]
pub struct VirtioNetOptions {
    /// Checksum offload, host and guest (`csum`, `guest_csum`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub csum: Option<bool>,
    /// TCP segmentation offload, IPv4 and IPv6 (`host_tso*`, `guest_tso*`).
    /// Needs checksum offload.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub tso: Option<bool>,
    /// Mergeable receive buffers (`mrg_rxbuf`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub mrg_rxbuf: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, TS, JsonSchema)]
#[ts(export)]
pub struct DisplaySpec {
    /// Graphics device (`virtio-vga`, `VGA`, `virtio-gpu-pci`, …); `None` = headless.
    #[serde(default)]
    pub device: Option<String>,
    /// Serve the console over VNC (proxied; never exposed directly).
    #[serde(default = "yes")]
    pub vnc: bool,
    /// qemu-vdagent: clipboard + absolute pointer (needs guest agent).
    #[serde(default)]
    pub vdagent: bool,
    /// Also serve SPICE on loopback for a native client (remote-viewer):
    /// USB redirection and smoother video than VNC (M5-05).
    #[serde(default)]
    pub spice: bool,
    /// Preferred display engine id (`vnc:novnc`, `vnc:guacd`, …); `None` =
    /// the default order. Each viewer can still pick another (M5-04).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine: Option<String>,
}

impl Default for DisplaySpec {
    fn default() -> Self {
        DisplaySpec {
            engine: None,
            device: None,
            vnc: true,
            vdagent: false,
            spice: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, TS, JsonSchema)]
#[ts(export)]
pub struct InputSpec {
    /// USB tablet for absolute pointing without guest agent.
    #[serde(default = "yes")]
    pub usb_tablet: bool,
}

impl Default for InputSpec {
    fn default() -> Self {
        InputSpec { usb_tablet: true }
    }
}

/// A host USB device to pass through, matched the way QEMU's `usb-host`
/// matches: by vendor and product, optionally narrowed to a bus and port so
/// two identical devices can be told apart. The guest sees the device
/// whenever it is plugged in; QEMU waits for it otherwise.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, TS, JsonSchema)]
#[ts(export)]
pub struct UsbPassthrough {
    /// 4 hex digits, e.g. `046d`.
    pub vendor_id: String,
    /// 4 hex digits, e.g. `c52b`.
    pub product_id: String,
    /// Linux bus number (`hostbus`); not available on Windows hosts.
    #[serde(default)]
    pub host_bus: Option<u32>,
    /// Linux port path such as `1.2` (`hostport`); stable per physical port.
    #[serde(default)]
    pub host_port: Option<String>,
    /// Display name remembered from the host (e.g. "Logitech USB Receiver").
    #[serde(default)]
    pub label: Option<String>,
}

/// A host folder shared into the guest (M2-13).
///
/// Like images, shares never hold host paths: they name a registered
/// *share root* and a folder relative to it, which the daemon canonicalises
/// and confines to that root. The guest mounts the share by its tag:
/// `mount -t 9p -o trans=virtio <tag> /mnt` or `mount -t virtiofs <tag> /mnt`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, TS, JsonSchema)]
#[ts(export)]
pub struct ShareSpec {
    /// Name of a registered share root.
    pub root: String,
    /// Folder inside the root, `/`-separated; empty for the root itself.
    #[serde(default)]
    pub path: String,
    /// Mount tag the guest uses (letters, digits, `-`, `_`; up to 31).
    pub tag: String,
    /// The guest cannot write. Read-only shares always use 9p.
    #[serde(default)]
    pub readonly: bool,
}

/// Is `tag` usable as a 9p/virtiofs mount tag?
pub fn valid_share_tag(tag: &str) -> bool {
    let mut c = tag.chars();
    matches!(c.next(), Some(x) if x.is_ascii_alphanumeric())
        && tag.len() <= 31
        && c.all(|x| x.is_ascii_alphanumeric() || x == '-' || x == '_')
}

/// Is `path` a safe relative folder path (`a/b`, or empty for the root)?
/// Every component must be a plain name: no `..`, `.`, separators, drive
/// letters, device names or hidden components.
pub fn valid_share_path(path: &str) -> bool {
    path.is_empty() || (path.len() <= 1024 && path.split('/').all(valid_image_name))
}

/// Is `name` an acceptable VM name?
pub fn valid_name(name: &str) -> bool {
    let mut chars = name.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_alphanumeric())
        && name.len() <= 63
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

/// Pseudo-pool for physical host disks (M2-11): `ImageRef { pool: "@host",
/// name: <helper disk id> }`. The privileged helper exports the disk over
/// NBD; QEMU never opens the device itself (docs/design/privileged-helper.md).
pub const HOST_DISK_POOL: &str = "@host";

/// Is this a reference to a physical host disk?
pub fn is_host_disk(r: &ImageRef) -> bool {
    r.pool == HOST_DISK_POOL
}

/// Helper disk ids are opaque (`/dev/disk/by-id` names, Windows UniqueIds
/// with `\` and `&`); they are only ever sent to the helper, never used as
/// paths, so only basic sanity is checked.
pub fn valid_host_disk_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 256 && !id.chars().any(|c| c.is_control())
}

/// Is `name` acceptable as a file name inside a pool?
pub fn valid_image_name(name: &str) -> bool {
    // Windows device names resolve to devices in any directory ("nul.qcow2"
    // is NUL), so they are refused on every platform for portability.
    const RESERVED: &[&str] = &[
        "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
        "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
    ];
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    !name.is_empty()
        && name.len() <= 255
        && name != "."
        && name != ".."
        && !name.starts_with('.')
        && !name.ends_with(['.', ' '])
        && !name.contains(['/', '\\', ':', '\0', '<', '>', '"', '|', '?', '*'])
        && !name.chars().any(|c| c.is_control())
        && !RESERVED.contains(&stem.as_str())
}

/// Is `mac` a unicast `xx:xx:xx:xx:xx:xx`?
pub fn valid_mac(mac: &str) -> bool {
    let parts: Vec<&str> = mac.split(':').collect();
    parts.len() == 6
        && parts
            .iter()
            .all(|p| p.len() == 2 && p.chars().all(|c| c.is_ascii_hexdigit()))
        && u8::from_str_radix(parts[0], 16).is_ok_and(|b| b & 1 == 0)
}

/// JSON Schema for the current spec version (for editors and config-as-code).
pub fn json_schema() -> serde_json::Value {
    serde_json::to_value(schemars::schema_for!(VmSpec)).expect("schema serialises")
}

/// Upgrade an older spec document to [`SPEC_VERSION`]. v1 is the first
/// version, so this only rejects unknown future versions for now.
pub fn migrate(mut doc: serde_json::Value) -> Result<VmSpec, String> {
    let version = doc
        .get("spec_version")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    if version > SPEC_VERSION as u64 {
        return Err(format!(
            "spec_version {version} is newer than this build supports ({SPEC_VERSION})"
        ));
    }
    if version == 0 {
        return Err("missing spec_version".into());
    }
    // Future migrations: `if version < 2 { doc = v1_to_v2(doc) }` …
    doc["spec_version"] = SPEC_VERSION.into();
    serde_json::from_value(doc).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert!(valid_name("win11-dev"));
        assert!(valid_name("a"));
        assert!(!valid_name("-x"));
        assert!(!valid_name("a b"));
        assert!(!valid_name("a,b"));
        assert!(!valid_name(&"a".repeat(64)));
    }

    #[test]
    fn image_names() {
        assert!(valid_image_name("debian-12.qcow2"));
        assert!(valid_image_name("disk, with comma.qcow2"));
        assert!(!valid_image_name("../etc/passwd"));
        assert!(!valid_image_name("a/b"));
        assert!(!valid_image_name("C:x"));
        assert!(!valid_image_name(".hidden"));
        assert!(!valid_image_name("nul.qcow2"), "Windows device name");
        assert!(!valid_image_name("COM1"));
        assert!(!valid_image_name("a|b.iso"));
        assert!(!valid_image_name("trailing."));
        assert!(
            valid_image_name("console.iso"),
            "only exact device names are reserved"
        );
    }

    #[test]
    fn share_tags_and_paths() {
        assert!(valid_share_tag("data"));
        assert!(valid_share_tag("host_src-2"));
        assert!(!valid_share_tag(""));
        assert!(!valid_share_tag("-x"));
        assert!(!valid_share_tag("a b"));
        assert!(!valid_share_tag(&"a".repeat(32)));
        assert!(valid_share_path(""));
        assert!(valid_share_path("projects/web"));
        for bad in [
            "..", "a/../b", "/abs", "a//b", "a/", "C:/x", "a\\b", ".git", "a/nul", "a/./b",
        ] {
            assert!(!valid_share_path(bad), "{bad}");
        }
    }

    #[test]
    fn macs() {
        assert!(valid_mac("52:54:00:12:34:56"));
        assert!(!valid_mac("53:54:00:12:34:56"), "multicast");
        assert!(!valid_mac("52:54:00:12:34"));
        assert!(!valid_mac("52:54:00:12:34:zz"));
    }

    /// `data/schema/vm-spec.v1.json` must match the Rust types. Regenerate
    /// with `UPDATE_GOLDEN=1 cargo test -p qemu-ui-core`.
    #[test]
    fn json_schema_file_is_current() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../data/schema")
            .join(format!("vm-spec.v{SPEC_VERSION}.json"));
        let actual = serde_json::to_string_pretty(&json_schema()).unwrap() + "\n";
        if std::env::var_os("UPDATE_GOLDEN").is_some() {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, &actual).unwrap();
            return;
        }
        let expected = std::fs::read_to_string(&path)
            .unwrap_or_default()
            .replace("\r\n", "\n");
        assert_eq!(
            actual,
            expected,
            "stale {}; run with UPDATE_GOLDEN=1",
            path.display()
        );
    }

    #[test]
    fn migrate_rejects_future_and_missing() {
        assert!(migrate(serde_json::json!({"spec_version": 99})).is_err());
        assert!(migrate(serde_json::json!({})).is_err());
    }
}
