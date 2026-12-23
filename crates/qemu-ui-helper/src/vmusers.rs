//! Per-VM users (M6-05): each VM's QEMU runs as its own uid, so a guest
//! that escapes into QEMU can reach only that VM's files.
//!
//! Nothing is chowned. The daemon keeps owning every file and directory;
//! the helper adds POSIX ACL entries for the VM's uid on exactly the paths
//! the request names, after checking each one:
//!
//! - `run_dir` and `vm_dir` end in the VM id, are directories owned by the
//!   daemon user, and get `u:<vm>:rwx` plus default entries for both the VM
//!   and the daemon user, so sockets and files QEMU creates stay usable by
//!   the daemon.
//! - each grant is a regular file with no symlink anywhere in its path; its
//!   parent directories owned by the daemon get `u:<vm>:x` so the VM can
//!   reach it, any others must already be searchable. Files of the daemon
//!   user get an ACL entry; another user's file is never changed: it is
//!   used as it is when others may already open it that way (a shared,
//!   world-readable ISO) and refused otherwise.
//! - QEMU starts with umask 007: `bind()` applies the umask on top of the
//!   run directory's default ACL, and 022 would leave the daemon unable to
//!   connect to the QMP and VNC sockets.
//! - the program is a root-owned `qemu-system-*` that only root can modify,
//!   so a daemon cannot substitute its own binary.
//! - the log is an existing, daemon-owned regular file inside `vm_dir`,
//!   opened without following symlinks and checked again after opening.
//!
//! Uids come from the configured range, are never ones a real account
//! uses, and stay assigned to a VM (recorded in the state directory).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::{Context, Result, bail};
use qemu_ui_core::helper::{
    FileGrant, IsolationPolicy, allocate_vm_uid, valid_profile_name, valid_vm_id,
};

/// What a path is, as far as the checks care.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    File,
    Dir,
    #[cfg_attr(not(unix), allow(dead_code))]
    Other,
}

/// Owner and type of a path, without following a final symlink.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Meta {
    pub uid: u32,
    pub kind: Kind,
    /// Permission bits (`mode & 0o7777`).
    pub mode: u32,
}

impl Meta {
    /// Group or others may write it.
    pub fn writable_by_others(&self) -> bool {
        self.mode & 0o022 != 0
    }
}

/// How the VM user gets at a requested file.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Access {
    /// The daemon's file: an ACL entry for the VM user (writable or not).
    Grant(PathBuf, bool),
    /// Another user's file that others may already open as needed.
    AsIs(PathBuf),
}

/// A fully checked spawn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    pub uid: u32,
    /// Supplementary groups QEMU keeps (e.g. `kvm` for `/dev/kvm`).
    pub groups: Vec<u32>,
    pub program: PathBuf,
    pub args: Vec<String>,
    pub log: PathBuf,
    pub apparmor: Option<String>,
}

/// The host operations per-VM users need; faked in tests.
pub trait Host: Send + Sync {
    fn linux(&self) -> bool;
    /// A real account (passwd entry) has this uid.
    fn account_exists(&self, uid: u32) -> bool;
    /// The gid of a group (from /etc/group).
    fn group_gid(&self, name: &str) -> Option<u32>;
    fn meta(&self, p: &Path) -> Result<Meta>;
    fn canonical(&self, p: &Path) -> Result<PathBuf>;
    /// `setfacl args` on exactly the object at `p`, which must still be a
    /// `kind` owned by `owner` and not a symlink *when it is changed*: the
    /// object is opened without following symlinks, checked on the open
    /// handle, and the ACL applied through that handle, so a path swapped
    /// after the earlier checks cannot redirect the change.
    fn acl(&self, args: &[&str], p: &Path, kind: Kind, owner: u32) -> Result<()>;
    /// Real uid and executable name of a process.
    fn process(&self, pid: u32) -> Result<(u32, String)>;
    fn signal(&self, pid: u32, force: bool) -> Result<()>;
    fn apparmor_enabled(&self) -> bool;
    fn apparmor_loaded(&self, profile: &str) -> bool;
    fn load_apparmor(&self, file: &Path) -> Result<()>;
    /// Start the plan; returns the pid. The process is reaped by the host.
    fn spawn(&self, plan: &Plan, daemon_uid: u32) -> Result<u32>;
}

pub struct VmUsers {
    host: Box<dyn Host>,
    state: PathBuf,
    assigned: Mutex<BTreeMap<String, u32>>,
}

impl VmUsers {
    pub fn open(state: PathBuf, host: Box<dyn Host>) -> VmUsers {
        let assigned = std::fs::read_to_string(&state)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        VmUsers {
            host,
            state,
            assigned: Mutex::new(assigned),
        }
    }

    /// The uid this VM runs as, if it has one.
    pub fn uid_of(&self, vm_id: &str) -> Option<u32> {
        self.assigned.lock().unwrap().get(vm_id).copied()
    }

    pub fn apparmor_active(&self, policy: &IsolationPolicy) -> bool {
        policy.apparmor_profile.is_some() && self.host.apparmor_enabled()
    }

    fn enabled(&self, policy: &IsolationPolicy, vm_id: &str) -> Result<()> {
        if !self.host.linux() {
            bail!("per-VM users are Linux-only");
        }
        if !policy.vm_users {
            bail!("per-VM users are disabled; set [isolation] vm_users = true in helper.toml");
        }
        if !valid_vm_id(vm_id) {
            bail!("invalid VM id");
        }
        Ok(())
    }

    fn allocate(&self, policy: &IsolationPolicy, vm_id: &str) -> Result<u32> {
        let range = policy.uid_range().map_err(anyhow::Error::msg)?;
        let mut a = self.assigned.lock().unwrap();
        let uid = allocate_vm_uid(&a, vm_id, range.clone(), &|u| self.host.account_exists(u))
            .map_err(anyhow::Error::msg)?;
        if !range.contains(&uid) || self.host.account_exists(uid) {
            // An assignment from an older range, or an account appeared.
            bail!(
                "uid {uid} recorded for this VM is no longer usable; remove it from the helper state"
            );
        }
        if a.insert(vm_id.to_string(), uid).is_none() {
            let _ = std::fs::write(&self.state, serde_json::to_string(&*a)?);
        }
        Ok(uid)
    }

    /// `p` exactly as given: absolute, no symlinks, no `..`.
    fn exact(&self, p: &str) -> Result<PathBuf> {
        let path = PathBuf::from(p);
        // `has_root`: the protocol speaks Linux paths (also in tests on
        // other hosts).
        if !path.has_root() {
            bail!("'{p}' is not an absolute path");
        }
        let canon = self
            .host
            .canonical(&path)
            .with_context(|| format!("'{p}' does not exist"))?;
        if canon != path {
            bail!("'{p}' is not a canonical path (symlink or '..' in it)");
        }
        Ok(path)
    }

    fn owned_by(&self, p: &Path, daemon: u32, kind: Kind) -> Result<()> {
        let m = self.host.meta(p)?;
        if m.kind != kind {
            bail!(
                "'{}' is not a {}",
                p.display(),
                if kind == Kind::Dir {
                    "directory"
                } else {
                    "regular file"
                }
            );
        }
        if m.uid != daemon {
            bail!("'{}' does not belong to the daemon user", p.display());
        }
        Ok(())
    }

    fn vm_directory(&self, p: &str, vm_id: &str, daemon: u32) -> Result<PathBuf> {
        let path = self.exact(p)?;
        if path.file_name().and_then(|n| n.to_str()) != Some(vm_id) {
            bail!("'{p}' is not this VM's directory");
        }
        self.owned_by(&path, daemon, Kind::Dir)?;
        self.reachable(&path, daemon)?;
        Ok(path)
    }

    /// Every directory above `p` the VM user must pass through: those of
    /// the daemon get `x`; any other must already be searchable by others.
    fn reachable(&self, p: &Path, daemon: u32) -> Result<()> {
        for a in p.ancestors().skip(1).filter(|a| a.parent().is_some()) {
            let m = self.host.meta(a)?;
            if m.uid != daemon && m.mode & 0o001 == 0 {
                bail!(
                    "the VM's user cannot reach '{}': '{}' is not searchable by others and does not belong to the daemon user",
                    p.display(),
                    a.display()
                );
            }
        }
        Ok(())
    }

    /// Check each requested file. Files of the daemon user are granted;
    /// a file of another user is never changed: it is used as it is when it
    /// is the VM user's own (logs QEMU created in the VM's directory on an
    /// earlier run) or others may already open it that way, and refused
    /// otherwise.
    fn checked_grants(
        &self,
        grants: &[FileGrant],
        daemon: u32,
        vm_uid: Option<u32>,
    ) -> Result<Vec<Access>> {
        grants
            .iter()
            .map(|g| {
                let p = self.exact(&g.path)?;
                let m = self.host.meta(&p)?;
                if m.kind != Kind::File {
                    bail!("'{}' is not a regular file", p.display());
                }
                self.reachable(&p, daemon)?;
                if m.uid == daemon {
                    return Ok(Access::Grant(p, g.writable));
                }
                let need = if g.writable { 0o006 } else { 0o004 };
                if Some(m.uid) == vm_uid || m.mode & need == need {
                    return Ok(Access::AsIs(p));
                }
                bail!(
                    "'{}' is not owned by the daemon user, so it cannot be granted to the VM's user; make the daemon user its owner{}",
                    p.display(),
                    if g.writable {
                        ""
                    } else {
                        " or make it readable by others"
                    }
                )
            })
            .collect()
    }

    /// Parent directories of `p` the daemon owns: the VM needs `x` on them.
    fn daemon_parents(&self, p: &Path, daemon: u32) -> Vec<PathBuf> {
        p.ancestors()
            .skip(1)
            .filter(|a| a.parent().is_some())
            .filter(|a| {
                self.host
                    .meta(a)
                    .is_ok_and(|m| m.kind == Kind::Dir && m.uid == daemon)
            })
            .map(Path::to_path_buf)
            .collect()
    }

    fn program(&self, p: &str) -> Result<PathBuf> {
        let path = self.exact(p)?;
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default();
        if !name.starts_with("qemu-system-") {
            bail!("'{p}' is not a QEMU system emulator");
        }
        let m = self.host.meta(&path)?;
        if m.kind != Kind::File || m.uid != 0 || m.writable_by_others() {
            bail!(
                "'{p}' must be a root-owned file only root can modify; per-VM users need a system-installed QEMU"
            );
        }
        Ok(path)
    }

    /// `vm_groups` as gids; by default `kvm` when the host has it.
    fn groups(&self, policy: &IsolationPolicy) -> Result<Vec<u32>> {
        let gids: Vec<u32> = match &policy.vm_groups {
            None => self.host.group_gid("kvm").into_iter().collect(),
            Some(names) => names
                .iter()
                .map(|n| {
                    self.host
                        .group_gid(n)
                        .with_context(|| format!("helper.toml: vm_groups: no group '{n}'"))
                })
                .collect::<Result<_>>()?,
        };
        if gids.contains(&0) {
            bail!("helper.toml: vm_groups must not include the root group");
        }
        Ok(gids)
    }

    /// Check everything, grant access and start QEMU as the VM's user.
    #[allow(clippy::too_many_arguments)]
    pub fn spawn(
        &self,
        policy: &IsolationPolicy,
        daemon: Option<u32>,
        vm_id: &str,
        program: &str,
        args: &[String],
        run_dir: &str,
        vm_dir: &str,
        log: &str,
        grants: &[FileGrant],
    ) -> Result<(u32, u32)> {
        self.enabled(policy, vm_id)?;
        let Some(daemon) = daemon else {
            bail!("the daemon user is unknown; set daemon_user in helper.toml");
        };
        let program = self.program(program)?;
        let run_dir = self.vm_directory(run_dir, vm_id, daemon)?;
        let vm_dir = self.vm_directory(vm_dir, vm_id, daemon)?;
        let log = self.exact(log)?;
        if !log.starts_with(&vm_dir) {
            bail!("the log must be inside the VM's directory");
        }
        self.owned_by(&log, daemon, Kind::File)?;
        let files = self.checked_grants(grants, daemon, self.uid_of(vm_id))?;
        let apparmor = match &policy.apparmor_profile {
            Some(p) if !valid_profile_name(p) => bail!("helper.toml: invalid apparmor_profile"),
            Some(p) if self.host.apparmor_enabled() => {
                if !self.host.apparmor_loaded(p) {
                    let file = policy
                        .apparmor_profile_file
                        .clone()
                        .unwrap_or_else(|| format!("/etc/apparmor.d/{p}"));
                    self.host
                        .load_apparmor(Path::new(&file))
                        .with_context(|| format!("loading AppArmor profile {p}"))?;
                }
                Some(p.clone())
            }
            _ => None,
        };
        let groups = self.groups(policy)?;
        let uid = self.allocate(policy, vm_id)?;
        let vm = format!("u:{uid}");
        let rwx = format!("{vm}:rwx");
        // `o::---`: what QEMU creates (logs) stays private even where the
        // directories are readable by others.
        let defaults = format!("{vm}:rwx,u:{daemon}:rwx,o::---");
        // No recursive grants: existing files the VM needs (NVRAM) come as
        // explicit grants, new ones inherit the default entries.
        let x = format!("{vm}:x");
        for dir in [&run_dir, &vm_dir] {
            self.host.acl(&["-m", &rwx], dir, Kind::Dir, daemon)?;
            self.host
                .acl(&["-d", "-m", &defaults], dir, Kind::Dir, daemon)?;
            for parent in self.daemon_parents(dir, daemon) {
                self.host.acl(&["-m", &x], &parent, Kind::Dir, daemon)?;
            }
        }
        for access in &files {
            let file = match access {
                Access::Grant(file, writable) => {
                    let perm = if *writable { "rw" } else { "r" };
                    self.host
                        .acl(&["-m", &format!("{vm}:{perm}")], file, Kind::File, daemon)?;
                    file
                }
                Access::AsIs(file) => file,
            };
            for parent in self.daemon_parents(file, daemon) {
                self.host.acl(&["-m", &x], &parent, Kind::Dir, daemon)?;
            }
        }
        let pid = self.host.spawn(
            &Plan {
                uid,
                groups,
                program,
                args: args.to_vec(),
                log,
                apparmor,
            },
            daemon,
        )?;
        Ok((pid, uid))
    }

    /// Signal a QEMU running as this VM's user.
    pub fn signal(
        &self,
        policy: &IsolationPolicy,
        vm_id: &str,
        pid: u32,
        force: bool,
    ) -> Result<()> {
        self.enabled(policy, vm_id)?;
        let Some(uid) = self.uid_of(vm_id) else {
            bail!("this VM has no user");
        };
        let (owner, exe) = self.host.process(pid).context("no such process")?;
        if owner != uid || !exe.starts_with("qemu-system-") {
            bail!("process {pid} is not this VM's QEMU");
        }
        self.host.signal(pid, force)
    }

    /// Remove the VM user's ACL entries. Its uid stays assigned.
    pub fn release(
        &self,
        policy: &IsolationPolicy,
        daemon: Option<u32>,
        vm_id: &str,
        grants: &[FileGrant],
    ) -> Result<()> {
        self.enabled(policy, vm_id)?;
        let (Some(uid), Some(daemon)) = (self.uid_of(vm_id), daemon) else {
            return Ok(());
        };
        // Best effort, file by file: one image deleted or replaced since
        // the start must not keep the others granted.
        let entry = format!("u:{uid}");
        let mut failed = Vec::new();
        for g in grants {
            let Ok(file) = self.exact(&g.path) else {
                continue; // gone, or now a symlink: nothing of ours to remove
            };
            if !self
                .host
                .meta(&file)
                .is_ok_and(|m| m.kind == Kind::File && m.uid == daemon)
            {
                continue; // never granted: not the daemon's file
            }
            if let Err(e) = self.host.acl(&["-x", &entry], &file, Kind::File, daemon) {
                failed.push(format!("{e:#}"));
            }
        }
        if !failed.is_empty() {
            bail!("{}", failed.join("; "));
        }
        Ok(())
    }
}

// ------------------------------------------------------------------ host

pub struct HostOps;

impl Host for HostOps {
    fn linux(&self) -> bool {
        cfg!(target_os = "linux")
    }

    fn account_exists(&self, uid: u32) -> bool {
        std::fs::read_to_string("/etc/passwd").is_ok_and(|s| {
            s.lines()
                .filter_map(|l| l.split(':').nth(2))
                .any(|u| u.parse() == Ok(uid))
        })
    }

    fn group_gid(&self, name: &str) -> Option<u32> {
        std::fs::read_to_string("/etc/group")
            .ok()?
            .lines()
            .find_map(|l| {
                let mut f = l.split(':');
                (f.next()? == name).then(|| f.nth(1)?.parse().ok())?
            })
    }

    #[cfg(unix)]
    fn meta(&self, p: &Path) -> Result<Meta> {
        use std::os::unix::fs::MetadataExt;
        let m = std::fs::symlink_metadata(p).with_context(|| format!("{}", p.display()))?;
        let kind = if m.file_type().is_file() {
            Kind::File
        } else if m.file_type().is_dir() {
            Kind::Dir
        } else {
            Kind::Other
        };
        Ok(Meta {
            uid: m.uid(),
            kind,
            mode: m.mode() & 0o7777,
        })
    }

    #[cfg(not(unix))]
    fn meta(&self, _p: &Path) -> Result<Meta> {
        bail!("not supported on this OS")
    }

    fn canonical(&self, p: &Path) -> Result<PathBuf> {
        Ok(std::fs::canonicalize(p)?)
    }

    #[cfg(target_os = "linux")]
    fn acl(&self, args: &[&str], p: &Path, kind: Kind, owner: u32) -> Result<()> {
        use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
        use std::os::unix::io::AsRawFd;
        // O_PATH | O_NOFOLLOW: a symlink is opened as itself (and refused
        // below), never followed.
        let f = std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(O_PATH | O_NOFOLLOW)
            .open(p)
            .with_context(|| format!("opening {}", p.display()))?;
        let m = f.metadata()?;
        let is_kind = match kind {
            Kind::File => m.file_type().is_file(),
            Kind::Dir => m.file_type().is_dir(),
            Kind::Other => false,
        };
        if !is_kind || m.uid() != owner {
            bail!("'{}' changed while access was being granted", p.display());
        }
        // A second hard link means the same inode is reachable elsewhere
        // (e.g. another VM's image): granting on it would grant there too.
        if kind == Kind::File && m.nlink() != 1 {
            bail!(
                "'{}' has several hard links; access is granted only on single-link files",
                p.display()
            );
        }
        // The fd's /proc link resolves to the opened object itself, not to
        // whatever the path names now. setfacl follows symlink arguments by
        // default, which is what makes it reach that object.
        let handle = format!("/proc/{}/fd/{}", std::process::id(), f.as_raw_fd());
        let out = std::process::Command::new("setfacl")
            .args(args)
            .arg("--")
            .arg(&handle)
            .output()
            .context("running setfacl (install the acl package)")?;
        drop(f);
        if !out.status.success() {
            bail!(
                "setfacl {}: {}",
                p.display(),
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        Ok(())
    }

    #[cfg(not(target_os = "linux"))]
    fn acl(&self, _args: &[&str], _p: &Path, _kind: Kind, _owner: u32) -> Result<()> {
        bail!("per-VM users are Linux-only")
    }

    fn process(&self, pid: u32) -> Result<(u32, String)> {
        let dir = PathBuf::from("/proc").join(pid.to_string());
        let exe = std::fs::read_link(dir.join("exe"))?;
        let status = std::fs::read_to_string(dir.join("status"))?;
        let uid = status
            .lines()
            .find_map(|l| l.strip_prefix("Uid:"))
            .and_then(|v| v.split_whitespace().next())
            .and_then(|v| v.parse().ok())
            .context("no uid")?;
        let name = exe
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        Ok((uid, name))
    }

    fn signal(&self, pid: u32, force: bool) -> Result<()> {
        let sig = if force { "-KILL" } else { "-TERM" };
        let st = std::process::Command::new("kill")
            .args([sig, &pid.to_string()])
            .status()?;
        if !st.success() {
            bail!("kill {sig} {pid} failed");
        }
        Ok(())
    }

    fn apparmor_enabled(&self) -> bool {
        std::fs::read_to_string("/sys/module/apparmor/parameters/enabled")
            .is_ok_and(|s| s.trim() == "Y")
    }

    fn apparmor_loaded(&self, profile: &str) -> bool {
        std::fs::read_to_string("/sys/kernel/security/apparmor/profiles")
            .is_ok_and(|s| s.lines().any(|l| l.split(" (").next() == Some(profile)))
    }

    fn load_apparmor(&self, file: &Path) -> Result<()> {
        let out = std::process::Command::new("apparmor_parser")
            .arg("-r")
            .arg(file)
            .output()
            .context("running apparmor_parser")?;
        if !out.status.success() {
            bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
        }
        Ok(())
    }

    #[cfg(target_os = "linux")]
    fn spawn(&self, plan: &Plan, daemon_uid: u32) -> Result<u32> {
        use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
        use std::os::unix::process::CommandExt;
        let log = std::fs::OpenOptions::new()
            .append(true)
            .custom_flags(O_NOFOLLOW)
            .open(&plan.log)
            .with_context(|| format!("opening {}", plan.log.display()))?;
        // Checked again on the open file: a swapped-in hard link to
        // someone else's file is refused.
        let m = log.metadata()?;
        if !m.file_type().is_file() || m.uid() != daemon_uid || m.nlink() != 1 {
            bail!("the log file changed while it was being opened");
        }
        // setpriv (util-linux) sets the uid, gid and supplementary groups:
        // std can set the uid and gid but only clears the groups, and QEMU
        // may need `kvm` for /dev/kvm. Dropping from root to another uid
        // also drops every capability.
        //
        // Then /bin/sh sets umask 007 and execs QEMU (no unsafe pre_exec):
        // bind() applies the umask on top of the run directory's default
        // ACL, and with the usual 022 the ACL mask drops `w`, so the daemon
        // could not connect to the QMP or VNC sockets. The program and its
        // arguments are positional parameters, never parsed by the shell.
        // Each step execs the next, so the pid stays QEMU's.
        let setpriv = ["/usr/bin/setpriv", "/bin/setpriv"]
            .into_iter()
            .find(|p| Path::new(p).is_file())
            .context("setpriv not found (install util-linux)")?;
        let mut cmd = std::process::Command::new(setpriv);
        cmd.arg(format!("--reuid={}", plan.uid))
            .arg(format!("--regid={}", plan.uid));
        if plan.groups.is_empty() {
            cmd.arg("--clear-groups");
        } else {
            let list: Vec<String> = plan.groups.iter().map(u32::to_string).collect();
            cmd.arg(format!("--groups={}", list.join(",")));
        }
        cmd.args(["--", "/bin/sh", "-c", "umask 007 && exec \"$0\" \"$@\""]);
        if let Some(profile) = &plan.apparmor {
            cmd.args(["aa-exec", "-p", profile, "--"]);
        }
        cmd.arg(&plan.program);
        cmd.args(&plan.args)
            .stdin(std::process::Stdio::null())
            .stdout(log.try_clone()?)
            .stderr(log)
            .process_group(0);
        let mut child = cmd.spawn().context("starting QEMU as the VM user")?;
        let pid = child.id();
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        Ok(pid)
    }

    #[cfg(not(target_os = "linux"))]
    fn spawn(&self, _plan: &Plan, _daemon_uid: u32) -> Result<u32> {
        bail!("per-VM users are Linux-only")
    }
}

/// Open flags from libc: their values differ between architectures.
#[cfg(target_os = "linux")]
const O_PATH: i32 = libc::O_PATH;
#[cfg(target_os = "linux")]
const O_NOFOLLOW: i32 = libc::O_NOFOLLOW;

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    const DAEMON: u32 = 990;

    #[derive(Default)]
    struct Fake {
        metas: HashMap<PathBuf, Meta>,
        links: HashMap<PathBuf, PathBuf>,
        swapped: std::collections::HashSet<PathBuf>,
        accounts: Vec<u32>,
        groups: HashMap<String, u32>,
        procs: HashMap<u32, (u32, String)>,
        apparmor: bool,
        loaded: Mutex<Vec<String>>,
        acl: Mutex<Vec<String>>,
        spawned: Mutex<Vec<Plan>>,
        signalled: Mutex<Vec<(u32, bool)>>,
    }

    impl Fake {
        fn dir(mut self, p: &str, uid: u32) -> Self {
            self.metas.insert(
                p.into(),
                Meta {
                    uid,
                    kind: Kind::Dir,
                    mode: 0o755,
                },
            );
            self
        }
        fn with_mode(mut self, p: &str, uid: u32, kind: Kind, mode: u32) -> Self {
            self.metas.insert(p.into(), Meta { uid, kind, mode });
            self
        }
        fn file(mut self, p: &str, uid: u32, others: bool) -> Self {
            self.metas.insert(
                p.into(),
                Meta {
                    uid,
                    kind: Kind::File,
                    mode: if others { 0o666 } else { 0o600 },
                },
            );
            self
        }
    }

    impl Host for std::sync::Arc<Fake> {
        fn linux(&self) -> bool {
            true
        }
        fn account_exists(&self, uid: u32) -> bool {
            self.accounts.contains(&uid)
        }
        fn group_gid(&self, name: &str) -> Option<u32> {
            self.groups.get(name).copied()
        }
        fn meta(&self, p: &Path) -> Result<Meta> {
            self.metas.get(p).copied().context("missing")
        }
        fn canonical(&self, p: &Path) -> Result<PathBuf> {
            if let Some(t) = self.links.get(p) {
                return Ok(t.clone());
            }
            self.metas
                .get(p)
                .map(|_| p.to_path_buf())
                .context("missing")
        }
        fn acl(&self, args: &[&str], p: &Path, kind: Kind, owner: u32) -> Result<()> {
            // A path swapped for a symlink after the checks.
            if self.swapped.contains(p) {
                bail!("'{}' changed while access was being granted", p.display());
            }
            let m = self.metas.get(p).context("missing")?;
            if m.kind != kind || m.uid != owner {
                bail!("'{}' changed while access was being granted", p.display());
            }
            self.acl
                .lock()
                .unwrap()
                .push(format!("{} {}", args.join(" "), p.display()));
            Ok(())
        }
        fn process(&self, pid: u32) -> Result<(u32, String)> {
            self.procs.get(&pid).cloned().context("gone")
        }
        fn signal(&self, pid: u32, force: bool) -> Result<()> {
            self.signalled.lock().unwrap().push((pid, force));
            Ok(())
        }
        fn apparmor_enabled(&self) -> bool {
            self.apparmor
        }
        fn apparmor_loaded(&self, p: &str) -> bool {
            self.loaded.lock().unwrap().iter().any(|l| l == p)
        }
        fn load_apparmor(&self, f: &Path) -> Result<()> {
            let name = f.file_name().unwrap().to_string_lossy().into_owned();
            self.loaded.lock().unwrap().push(name);
            Ok(())
        }
        fn spawn(&self, plan: &Plan, _d: u32) -> Result<u32> {
            self.spawned.lock().unwrap().push(plan.clone());
            Ok(4242)
        }
    }

    fn world() -> Fake {
        Fake::default()
            .dir("/var", 0)
            .dir("/var/lib", 0)
            .dir("/var/lib/qemu-ui", DAEMON)
            .dir("/var/lib/qemu-ui/vms", DAEMON)
            .dir("/var/lib/qemu-ui/vms/v1", DAEMON)
            .dir("/var/lib/qemu-ui/vms/v1/logs", DAEMON)
            .file("/var/lib/qemu-ui/vms/v1/logs/run.log", DAEMON, false)
            .dir("/run", 0)
            .dir("/run/qemu-ui", DAEMON)
            .dir("/run/qemu-ui/v1", DAEMON)
            .dir("/pool", DAEMON)
            .file("/pool/a.qcow2", DAEMON, false)
            .file("/pool/base.qcow2", DAEMON, false)
            .file("/pool/root.qcow2", 0, false)
            .dir("/usr", 0)
            .dir("/usr/bin", 0)
            .file("/usr/bin/qemu-system-x86_64", 0, false)
            .file("/usr/bin/qemu-system-evil", 0, true)
            .file("/home/d/qemu-system-x86_64", DAEMON, false)
            .dir("/srv", 0)
            .with_mode("/srv/shared.iso", 0, Kind::File, 0o644)
            .with_mode("/locked", 0, Kind::Dir, 0o700)
            .file("/locked/x.img", DAEMON, false)
    }

    fn policy() -> IsolationPolicy {
        IsolationPolicy {
            vm_users: true,
            vm_uid_base: Some(300_000),
            vm_uid_count: Some(10),
            ..Default::default()
        }
    }

    fn grants(list: &[(&str, bool)]) -> Vec<FileGrant> {
        list.iter()
            .map(|(p, w)| FileGrant {
                path: (*p).into(),
                writable: *w,
            })
            .collect()
    }

    fn spawn(
        u: &VmUsers,
        policy: &IsolationPolicy,
        program: &str,
        g: &[FileGrant],
    ) -> Result<(u32, u32)> {
        u.spawn(
            policy,
            Some(DAEMON),
            "v1",
            program,
            &["-nodefaults".into()],
            "/run/qemu-ui/v1",
            "/var/lib/qemu-ui/vms/v1",
            "/var/lib/qemu-ui/vms/v1/logs/run.log",
            g,
        )
    }

    fn users(f: Fake) -> (std::sync::Arc<Fake>, VmUsers, PathBuf) {
        let f = std::sync::Arc::new(f);
        let state = std::env::temp_dir().join(format!(
            "qui-vmusers-{}-{}.json",
            std::process::id(),
            rand::random::<u32>()
        ));
        (f.clone(), VmUsers::open(state.clone(), Box::new(f)), state)
    }

    #[test]
    fn spawns_as_the_vm_user_with_exactly_the_granted_files() {
        let mut fake = world();
        fake.accounts = vec![300_000];
        let (f, u, state) = users(fake);
        let g = grants(&[("/pool/a.qcow2", true), ("/pool/base.qcow2", false)]);
        let (pid, uid) = spawn(&u, &policy(), "/usr/bin/qemu-system-x86_64", &g).unwrap();
        assert_eq!(
            (pid, uid),
            (4242, 300_001),
            "skips the uid a real account has"
        );
        let plan = &f.spawned.lock().unwrap()[0];
        assert_eq!(plan.uid, 300_001);
        assert_eq!(plan.apparmor, None);
        let acl = f.acl.lock().unwrap().join("\n");
        assert!(acl.contains("-m u:300001:rw /pool/a.qcow2"), "{acl}");
        assert!(acl.contains("-m u:300001:r /pool/base.qcow2"), "{acl}");
        assert!(
            acl.contains("-m u:300001:x /pool\n") || acl.ends_with("-m u:300001:x /pool"),
            "{acl}"
        );
        assert!(
            acl.contains("-d -m u:300001:rwx,u:990:rwx,o::--- /run/qemu-ui/v1"),
            "{acl}"
        );
        assert!(
            !acl.contains(" /run\n") && !acl.contains(" /usr"),
            "never root-owned dirs: {acl}"
        );
        // Stable across restarts of the helper.
        let again = VmUsers::open(state.clone(), Box::new(f.clone()));
        assert_eq!(again.uid_of("v1"), Some(300_001));
        let _ = std::fs::remove_file(state);
    }

    #[test]
    fn refuses_unsafe_requests() {
        let mut fake = world();
        fake.links
            .insert("/pool/link.qcow2".into(), "/pool/root.qcow2".into());
        let (f, u, state) = users(fake);
        let ok = "/usr/bin/qemu-system-x86_64";
        let cases: Vec<(IsolationPolicy, &str, Vec<FileGrant>, &str)> = vec![
            (IsolationPolicy::default(), ok, vec![], "disabled"),
            (policy(), "/home/d/qemu-system-x86_64", vec![], "root-owned"),
            (policy(), "/usr/bin/qemu-system-evil", vec![], "root-owned"),
            (policy(), "/pool/a.qcow2", vec![], "not a QEMU"),
            (
                policy(),
                ok,
                grants(&[("/pool/root.qcow2", true)]),
                "daemon user",
            ),
            (
                policy(),
                ok,
                grants(&[("/pool/link.qcow2", true)]),
                "canonical",
            ),
            (
                policy(),
                ok,
                grants(&[("relative.qcow2", true)]),
                "absolute",
            ),
            (policy(), ok, grants(&[("/pool", true)]), "regular file"),
            (
                policy(),
                ok,
                grants(&[("/srv/shared.iso", true)]),
                "not owned by the daemon user",
            ),
            (
                policy(),
                ok,
                grants(&[("/locked/x.img", false)]),
                "cannot reach '/locked/x.img'",
            ),
        ];
        for (p, program, g, why) in cases {
            let e = spawn(&u, &p, program, &g).unwrap_err();
            assert!(format!("{e:#}").contains(why), "{why}: {e:#}");
        }
        // A directory that is not this VM's.
        let e = u
            .spawn(
                &policy(),
                Some(DAEMON),
                "v1",
                ok,
                &[],
                "/run/qemu-ui",
                "/var/lib/qemu-ui/vms/v1",
                "/var/lib/qemu-ui/vms/v1/logs/run.log",
                &[],
            )
            .unwrap_err();
        assert!(format!("{e:#}").contains("this VM's directory"), "{e:#}");
        // A log outside the VM's directory.
        let e = u
            .spawn(
                &policy(),
                Some(DAEMON),
                "v1",
                ok,
                &[],
                "/run/qemu-ui/v1",
                "/var/lib/qemu-ui/vms/v1",
                "/pool/a.qcow2",
                &[],
            )
            .unwrap_err();
        assert!(
            format!("{e:#}").contains("inside the VM's directory"),
            "{e:#}"
        );
        assert!(f.spawned.lock().unwrap().is_empty());
        assert!(
            f.acl.lock().unwrap().is_empty(),
            "nothing granted for refused requests"
        );
        let _ = std::fs::remove_file(state);
    }

    #[test]
    fn another_users_file_is_used_as_is_when_others_may_read_it() {
        let (f, u, state) = users(world());
        let g = grants(&[("/srv/shared.iso", false), ("/pool/a.qcow2", true)]);
        spawn(&u, &policy(), "/usr/bin/qemu-system-x86_64", &g).unwrap();
        let acl = f.acl.lock().unwrap().join("\n");
        assert!(!acl.contains("/srv"), "never changed: {acl}");
        assert!(acl.contains("-m u:300000:rw /pool/a.qcow2"), "{acl}");
        // Release skips it too, and keeps going past files that are gone.
        f.acl.lock().unwrap().clear();
        let g = grants(&[
            ("/srv/shared.iso", false),
            ("/pool/gone.qcow2", true),
            ("/pool/a.qcow2", true),
        ]);
        u.release(&policy(), Some(DAEMON), "v1", &g).unwrap();
        assert_eq!(*f.acl.lock().unwrap(), ["-x u:300000 /pool/a.qcow2"]);
        let _ = std::fs::remove_file(state);
    }

    #[test]
    fn qemu_keeps_kvm_or_the_configured_groups() {
        let mut fake = world();
        fake.groups = [("kvm".to_string(), 36), ("root".to_string(), 0)].into();
        let (f, u, state) = users(fake);
        let qemu = "/usr/bin/qemu-system-x86_64";
        spawn(&u, &policy(), qemu, &[]).unwrap();
        let none = IsolationPolicy {
            vm_groups: Some(vec![]),
            ..policy()
        };
        spawn(&u, &none, qemu, &[]).unwrap();
        let groups: Vec<Vec<u32>> = f
            .spawned
            .lock()
            .unwrap()
            .iter()
            .map(|p| p.groups.clone())
            .collect();
        assert_eq!(groups, [vec![36], vec![]]);
        for (names, why) in [
            (vec!["nope"], "no group 'nope'"),
            (vec!["root"], "root group"),
        ] {
            let p = IsolationPolicy {
                vm_groups: Some(names.into_iter().map(String::from).collect()),
                ..policy()
            };
            let e = spawn(&u, &p, qemu, &[]).unwrap_err();
            assert!(format!("{e:#}").contains(why), "{e:#}");
        }
        let _ = std::fs::remove_file(state);
    }

    #[test]
    fn files_the_vm_user_created_need_no_grant() {
        // A log QEMU created in the VM's directory on an earlier run.
        let fake = world().file("/var/lib/qemu-ui/vms/v1/serial.log", 300_000, false);
        let (f, u, state) = users(fake);
        let g = grants(&[("/var/lib/qemu-ui/vms/v1/serial.log", true)]);
        let e = spawn(&u, &policy(), "/usr/bin/qemu-system-x86_64", &g).unwrap_err();
        assert!(format!("{e:#}").contains("not owned"), "no uid yet: {e:#}");
        spawn(&u, &policy(), "/usr/bin/qemu-system-x86_64", &[]).unwrap();
        spawn(&u, &policy(), "/usr/bin/qemu-system-x86_64", &g).unwrap();
        let acl = f.acl.lock().unwrap().join("\n");
        assert!(!acl.contains("serial.log"), "{acl}");
        let _ = std::fs::remove_file(state);
    }

    #[test]
    fn a_path_swapped_after_the_checks_is_refused() {
        for swapped in ["/pool/a.qcow2", "/pool", "/run/qemu-ui/v1"] {
            let mut fake = world();
            fake.swapped.insert(swapped.into());
            let (f, u, state) = users(fake);
            let e = spawn(
                &u,
                &policy(),
                "/usr/bin/qemu-system-x86_64",
                &grants(&[("/pool/a.qcow2", true)]),
            )
            .unwrap_err();
            assert!(
                format!("{e:#}").contains("changed while"),
                "{swapped}: {e:#}"
            );
            assert!(f.spawned.lock().unwrap().is_empty(), "{swapped}");
            let _ = std::fs::remove_file(state);
        }
    }

    #[test]
    fn apparmor_profile_is_loaded_once_and_applied() {
        let mut fake = world();
        fake.apparmor = true;
        let (f, u, state) = users(fake);
        let p = IsolationPolicy {
            apparmor_profile: Some("qemu-ui-vm".into()),
            ..policy()
        };
        spawn(&u, &p, "/usr/bin/qemu-system-x86_64", &[]).unwrap();
        spawn(&u, &p, "/usr/bin/qemu-system-x86_64", &[]).unwrap();
        assert_eq!(*f.loaded.lock().unwrap(), ["qemu-ui-vm"]);
        assert!(
            f.spawned
                .lock()
                .unwrap()
                .iter()
                .all(|s| s.apparmor.as_deref() == Some("qemu-ui-vm"))
        );
        let bad = IsolationPolicy {
            apparmor_profile: Some("x;y".into()),
            ..policy()
        };
        assert!(spawn(&u, &bad, "/usr/bin/qemu-system-x86_64", &[]).is_err());
        let _ = std::fs::remove_file(state);
    }

    #[test]
    fn signals_only_this_vms_qemu_and_releases_grants() {
        let mut fake = world();
        fake.procs
            .insert(10, (300_000, "qemu-system-x86_64".into()));
        fake.procs.insert(11, (DAEMON, "qemu-system-x86_64".into()));
        fake.procs.insert(12, (300_000, "bash".into()));
        let (f, u, state) = users(fake);
        assert!(u.signal(&policy(), "v1", 10, false).is_err(), "no user yet");
        spawn(&u, &policy(), "/usr/bin/qemu-system-x86_64", &[]).unwrap();
        u.signal(&policy(), "v1", 10, true).unwrap();
        assert!(u.signal(&policy(), "v1", 11, true).is_err(), "another uid");
        assert!(u.signal(&policy(), "v1", 12, true).is_err(), "not QEMU");
        assert_eq!(*f.signalled.lock().unwrap(), [(10, true)]);
        f.acl.lock().unwrap().clear();
        u.release(
            &policy(),
            Some(DAEMON),
            "v1",
            &grants(&[("/pool/a.qcow2", true)]),
        )
        .unwrap();
        assert_eq!(*f.acl.lock().unwrap(), ["-x u:300000 /pool/a.qcow2"]);
        let _ = std::fs::remove_file(state);
    }
}

/// The real host operations that work without root, on Linux CI: path
/// checks, ACL grants on files we own, and process lookup. Setting the uid
/// needs root and is covered by the fakes above.
#[cfg(all(test, target_os = "linux"))]
mod host_linux {
    use super::*;

    #[test]
    fn host_checks_and_acls_work_unprivileged() {
        let h = HostOps;
        let dir = std::env::temp_dir().join(format!("qui-acl-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let dir = std::fs::canonicalize(&dir).unwrap();
        let file = dir.join("disk.img");
        std::fs::write(&file, b"x").unwrap();
        let me = h.meta(&file).unwrap();
        assert_eq!(me.kind, Kind::File);
        assert_eq!(h.meta(&dir).unwrap().kind, Kind::Dir);
        assert_eq!(h.canonical(&file).unwrap(), file);
        let link = dir.join("link.img");
        std::os::unix::fs::symlink(&file, &link).unwrap();
        assert_eq!(
            h.meta(&link).unwrap().kind,
            Kind::Other,
            "symlinks are not followed"
        );
        assert_ne!(h.canonical(&link).unwrap(), link);
        assert!(h.account_exists(0), "root has a passwd entry");
        let (uid, _exe) = h.process(std::process::id()).unwrap();
        assert_eq!(uid, me.uid);

        let has_setfacl = std::process::Command::new("setfacl")
            .arg("--version")
            .output()
            .is_ok_and(|o| o.status.success());
        if has_setfacl {
            let spec = "u:4000123:r";
            // A symlink is refused, never followed to its target.
            assert!(
                h.acl(&["-m", spec], &link, Kind::File, me.uid).is_err(),
                "symlink must be refused"
            );
            match h.acl(&["-m", spec], &file, Kind::File, me.uid) {
                Ok(()) => {
                    let out = std::process::Command::new("getfacl")
                        .arg("-n")
                        .arg(&file)
                        .output()
                        .unwrap();
                    let acl = String::from_utf8_lossy(&out.stdout);
                    assert!(acl.contains("user:4000123:r"), "{acl}");
                    h.acl(&["-x", "u:4000123"], &file, Kind::File, me.uid)
                        .unwrap();
                }
                // Some file systems (tmpfs without ACL support) refuse.
                Err(e) => eprintln!("skipping ACL check: {e:#}"),
            }
        } else {
            eprintln!("skipping ACL check: setfacl not installed");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
