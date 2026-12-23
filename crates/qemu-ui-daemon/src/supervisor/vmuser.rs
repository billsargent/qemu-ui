//! Per-VM users (M6-05, Linux): when the helper's `[isolation] vm_users`
//! is on, QEMU is started by the helper as the VM's own uid, with access to
//! the VM's directories and exactly the images its disks use (including
//! their backing chains) and the host files its passthrough options name.
//! The daemon cannot signal another uid's process,
//! so stopping such a QEMU goes through the helper too.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{LazyLock, Mutex};

use anyhow::{Context, Result};
use qemu_ui_core::helper::{FileGrant, Request};
use qemu_ui_core::spec::{Media, VmSpec};

use super::Supervisor;
use crate::procs::{self, ProcId};

/// Image grants of the VMs running as their own users, to withdraw at exit.
static GRANTS: LazyLock<Mutex<HashMap<String, Vec<FileGrant>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

fn path_str(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

impl Supervisor {
    /// The image files `spec` opens: disks writable unless read-only or
    /// CD-ROM, backing files read-only.
    async fn image_grants(&self, id: &str, spec: &VmSpec) -> Vec<FileGrant> {
        let qemu_img = self.qemu_img().await;
        let mut out: Vec<FileGrant> = Vec::new();
        let mut add = |path: String, writable: bool| match out.iter_mut().find(|g| g.path == path) {
            Some(g) => g.writable |= writable,
            None => out.push(FileGrant { path, writable }),
        };
        for d in &spec.disks {
            let Ok(path) = self.pools.resolve(&d.image) else {
                continue; // the compiler already refused a missing image
            };
            add(path_str(&path), !d.readonly && d.media != Media::Cdrom);
            if let Some(img) = &qemu_img
                && let Ok((_, chain)) = self.pools.detail(img, &d.image).await
            {
                for link in chain.iter().filter(|l| !l.missing) {
                    if let Ok(p) = std::fs::canonicalize(&link.filename) {
                        add(path_str(&p), false);
                    }
                }
            }
        }
        // Host files named in expert passthrough options. The helper grants
        // those of the daemon user and refuses others the VM user cannot
        // already open; paths that do not exist are left to QEMU to report.
        for g in qemu_ui_core::helper::passthrough_files(&spec.passthrough) {
            if let Ok(p) = std::fs::canonicalize(&g.path)
                && p.is_file()
            {
                add(path_str(&p), g.writable);
            }
        }
        // Files already in the VM's directory (UEFI NVRAM): new ones get the
        // directory's default ACL, existing ones need their own grant.
        if let Ok(entries) = std::fs::read_dir(self.vm_dir(id)) {
            for e in entries.flatten() {
                if e.file_type().is_ok_and(|t| t.is_file())
                    && let Ok(p) = std::fs::canonicalize(e.path())
                {
                    add(path_str(&p), true);
                }
            }
        }
        out
    }

    /// Start QEMU, as the VM's own user when the helper is set up for it.
    /// Returns the child only when the daemon is its parent.
    pub(super) async fn spawn_qemu(
        &self,
        id: &str,
        spec: &VmSpec,
        program: &str,
        args: &[String],
        run_dir: &Path,
        log: &Path,
    ) -> Result<(Option<procs::QemuChild>, ProcId)> {
        let helper = self.helper();
        if !helper.vm_users_enabled().await {
            let restricted = self
                .restricted_qemu
                .load(std::sync::atomic::Ordering::Relaxed);
            let (child, p) = procs::spawn_qemu(program, args, log, restricted)?;
            return Ok((Some(child), p));
        }
        let grants = self.image_grants(id, spec).await;
        // The helper only opens an existing, daemon-owned log.
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(log)
            .with_context(|| format!("creating {}", log.display()))?;
        let canon = |p: &Path| std::fs::canonicalize(p).map(|p| path_str(&p));
        let pid = helper
            .spawn_vm(Request::SpawnVm {
                vm_id: id.into(),
                program: canon(Path::new(program)).unwrap_or_else(|_| program.into()),
                args: args.to_vec(),
                run_dir: canon(run_dir)?,
                vm_dir: canon(&self.vm_dir(id))?,
                log: canon(log)?,
                grants: grants.clone(),
            })
            .await
            .context("starting QEMU as the VM's user (helper)")?;
        GRANTS.lock().unwrap().insert(id.into(), grants);
        let start_time = procs::info(pid).map(|i| i.start_time).unwrap_or(0);
        tracing::info!(vm = %id, pid, "QEMU started as the VM's own user");
        Ok((None, ProcId { pid, start_time }))
    }

    /// Stop a VM's QEMU: directly, or through the helper when it runs as
    /// another user.
    pub(super) async fn kill_qemu(&self, id: &str, proc_id: ProcId, force: bool) {
        if procs::terminate(proc_id, force) || !procs::alive(proc_id) {
            return;
        }
        let helper = self.helper();
        if cfg!(target_os = "linux")
            && helper.present()
            && let Err(e) = helper.signal_vm(id, proc_id.pid, force).await
        {
            tracing::warn!(vm = %id, "cannot stop QEMU: {e:#}");
        }
    }

    /// Withdraw the VM user's access to its images once QEMU has exited.
    pub(super) fn release_vm_user(&self, id: &str) {
        let Some(grants) = GRANTS.lock().unwrap().remove(id) else {
            return;
        };
        let helper = self.helper();
        let vm = id.to_string();
        tokio::spawn(async move {
            if let Err(e) = helper.release_vm(&vm, grants).await {
                tracing::warn!(vm = %vm, "withdrawing image access: {e:#}");
            }
        });
    }
}
