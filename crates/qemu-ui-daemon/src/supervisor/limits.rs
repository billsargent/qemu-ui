//! Resource limits for running VMs (M6-05/06/07).
//!
//! * Disk IO: the throttle group the compiler adds; changed live with
//!   `qom-set` on `/objects/qui-throttle0`.
//! * CPU and memory: a job object on Windows (never kill-on-close),
//!   a cgroup v2 group through the privileged helper on Linux. Neither is
//!   required: without them the limits are saved but not enforced, and the
//!   start event and API say so.

use qemu_ui_core::limits::{self, LimitsChange, LimitsSupport, ResourceLimits, THROTTLE_GROUP};
use serde_json::json;

use super::*;

/// The active Linux security module, if any.
fn lsm() -> Option<String> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    if std::path::Path::new("/sys/kernel/security/apparmor").exists() {
        Some("apparmor".into())
    } else if std::path::Path::new("/sys/fs/selinux/enforce").exists() {
        Some("selinux".into())
    } else {
        None
    }
}

/// Windows: each running VM's job object, kept open so its limits can be
/// changed live (a job's name disappears with its last handle). Dropped when
/// the run ends; after a daemon restart a live change nests a new job, and
/// nested limits only ever tighten.
static JOBS: std::sync::LazyLock<Mutex<HashMap<String, qemu_ui_winsec::Job>>> =
    std::sync::LazyLock::new(Mutex::default);

fn win_limits(l: &ResourceLimits) -> qemu_ui_winsec::JobLimits {
    let jl = limits::job_limits(l, host_cpus());
    qemu_ui_winsec::JobLimits {
        memory_bytes: jl.memory_bytes,
        cpu_rate: jl.cpu_rate,
    }
}

/// Room left above QEMU's current commit charge for thread stacks, TCG
/// buffers and device state. A job memory limit is a commit limit: once QEMU
/// can't commit memory, its next new thread dies with STATUS_STACK_OVERFLOW
/// (#154), so a limit must never be set at or below what it already uses.
const JOB_HEADROOM_MIB: u64 = 128;

/// The lowest job memory limit QEMU process `pid` survives right now, in MiB.
fn job_memory_floor_mib(pid: u32) -> std::io::Result<u64> {
    let used = qemu_ui_winsec::process_commit_bytes(pid)?;
    Ok(used.div_ceil(1 << 20) + JOB_HEADROOM_MIB)
}

/// Refuse a memory limit QEMU would not survive.
fn check_job_memory(pid: u32, l: &ResourceLimits) -> Result<(), String> {
    let Some(m) = l.memory_max_mib else {
        return Ok(());
    };
    let floor = job_memory_floor_mib(pid).map_err(|e| e.to_string())?;
    if m < floor {
        return Err(format!(
            "QEMU already uses {} MiB, so a {m} MiB memory limit would crash the VM;              use at least {floor} MiB, or set it while the VM is stopped",
            floor - JOB_HEADROOM_MIB
        ));
    }
    Ok(())
}

/// Create (or re-limit) the VM's job.
fn set_job(vm_id: &str, pid: u32, l: &ResourceLimits) -> std::io::Result<()> {
    check_job_memory(pid, l).map_err(std::io::Error::other)?;
    let mut jobs = JOBS.lock().unwrap();
    if let Some(j) = jobs.get(vm_id) {
        return j.set_limits(win_limits(l));
    }
    let j = qemu_ui_winsec::Job::assign(pid, win_limits(l))?;
    jobs.insert(vm_id.to_string(), j);
    Ok(())
}

fn host_cpus() -> u32 {
    std::thread::available_parallelism().map_or(1, |n| n.get() as u32)
}

impl Supervisor {
    pub fn limits_support(&self) -> LimitsSupport {
        if cfg!(windows) {
            LimitsSupport {
                cpu_memory: "job-object".into(),
                reason: None,
                io: true,
                lsm: lsm(),
            }
        } else if cfg!(target_os = "linux") {
            let h = self.helper();
            LimitsSupport {
                cpu_memory: if h.present() { "cgroup" } else { "none" }.into(),
                reason: (!h.present()).then(|| {
                    "CPU and memory limits need the qemu-ui helper with [isolation] cgroups = true".into()
                }),
                io: true,
                lsm: lsm(),
            }
        } else {
            LimitsSupport {
                cpu_memory: "none".into(),
                reason: Some("CPU and memory limits are not supported on this OS".into()),
                io: true,
                lsm: lsm(),
            }
        }
    }

    /// Apply CPU/memory limits to a freshly started QEMU. Never fails the
    /// start: returns what happened, for the start event.
    pub(super) async fn enforce_limits(
        &self,
        vm_id: &str,
        pid: u32,
        l: &ResourceLimits,
    ) -> Option<String> {
        if !l.needs_host_enforcement() {
            return None;
        }
        let r: Result<String, String> = if cfg!(windows) {
            JOBS.lock().unwrap().remove(vm_id); // a stale job from an earlier run
            set_job(vm_id, pid, l)
                .map(|_| "CPU and memory limits applied (job object)".to_string())
                .map_err(|e| e.to_string())
        } else if cfg!(target_os = "linux") {
            self.helper()
                .apply_vm_limits(vm_id, pid, l)
                .await
                .map(|g| format!("CPU and memory limits applied (cgroup {g})"))
                .map_err(|e| format!("{e:#}"))
        } else {
            Err("not supported on this OS".into())
        };
        Some(match r {
            Ok(m) => m,
            Err(e) => {
                tracing::warn!(vm = %vm_id, "CPU/memory limits not enforced: {e}");
                format!("CPU and memory limits are saved but not enforced: {e}")
            }
        })
    }

    /// The run ended: give back the VM's cgroup (Linux). Job objects go
    /// away on their own when their last process exits.
    pub(super) fn release_limits(&self, vm_id: &str) {
        JOBS.lock().unwrap().remove(vm_id);
        if !cfg!(target_os = "linux") {
            return;
        }
        let helper = self.helper();
        if !helper.present() {
            return;
        }
        let vm = vm_id.to_string();
        tokio::spawn(async move {
            if let Err(e) = helper.release_vm_limits(&vm).await {
                tracing::debug!(vm = %vm, "releasing cgroup: {e:#}");
            }
        });
    }

    /// Change a VM's limits: saved always, and live where possible.
    pub async fn set_limits(&self, id: &str, new: ResourceLimits) -> OpResult<LimitsChange> {
        let _g = self.ops.lock().await;
        let row = self.store.get_vm(id)?.ok_or(OpError::NotFound)?;
        let mut saved: VmSpec =
            serde_json::from_str(&row.spec_json).map_err(|e| OpError::Failed(e.into()))?;
        let errs = limits::validate(&new, saved.cpu.count, saved.memory.size_mib);
        if !errs.is_empty() {
            return Err(OpError::Invalid(errs));
        }
        saved.limits = new.clone();
        let saved_json = serde_json::to_string(&saved).map_err(|e| OpError::Failed(e.into()))?;

        let Some(run) = self.active_run(id) else {
            self.store
                .update_vm_spec(id, &saved.name, &saved_json, now())?;
            return Ok(LimitsChange {
                live: false,
                message: "Limits saved; they apply at the next start".into(),
                vm: self.detail(id)?,
            });
        };

        let mut live: VmSpec =
            serde_json::from_str(&run.spec_json).map_err(|e| OpError::Failed(e.into()))?;
        let mut notes = Vec::new();
        let mut all_live = true;

        // Disk IO: only when the run has a throttle group to change.
        if new.io != live.limits.io {
            if live.limits.io.is_set() {
                let qmp = self
                    .live_qmp(id)
                    .ok_or_else(|| OpError::Conflict("the VM is not running".into()))?;
                qmp.execute(
                    "qom-set",
                    Some(json!({
                        "path": format!("/objects/{THROTTLE_GROUP}"),
                        "property": "limits",
                        "value": new.io.qemu_limits(),
                    })),
                )
                .await
                .map_err(|e| OpError::Failed(anyhow!("updating the IO limits: {e}")))?;
                live.limits.io = new.io.clone();
                notes.push("disk IO limits updated".to_string());
            } else {
                all_live = false;
                notes.push("disk IO limits apply at the next start".to_string());
            }
        }

        // CPU and memory.
        let cpu_mem_changed = (new.cpu_max_percent, new.cpu_weight, new.memory_max_mib)
            != (
                live.limits.cpu_max_percent,
                live.limits.cpu_weight,
                live.limits.memory_max_mib,
            );
        if cpu_mem_changed && cfg!(windows) && new.memory_max_mib != live.limits.memory_max_mib {
            check_job_memory(run.pid, &new).map_err(|m| {
                OpError::Invalid(vec![Diagnostic {
                    severity: qemu_ui_core::compile::Severity::Error,
                    field: "limits.memory_max_mib".into(),
                    rule: "limits.memory-below-use".into(),
                    message: m,
                }])
            })?;
        }
        if cpu_mem_changed {
            let r: Result<(), String> = if cfg!(windows) {
                set_job(id, run.pid, &new).map_err(|e| e.to_string())
            } else if cfg!(target_os = "linux") {
                self.helper()
                    .apply_vm_limits(id, run.pid, &new)
                    .await
                    .map(|_| ())
                    .map_err(|e| format!("{e:#}"))
            } else {
                Err("not supported on this OS".into())
            };
            match r {
                Ok(()) => {
                    live.limits.cpu_max_percent = new.cpu_max_percent;
                    live.limits.cpu_weight = new.cpu_weight;
                    live.limits.memory_max_mib = new.memory_max_mib;
                    notes.push("CPU and memory limits updated".into());
                }
                Err(e) => {
                    all_live = false;
                    notes.push(format!("CPU and memory limits saved but not enforced: {e}"));
                }
            }
        }

        let live_json = serde_json::to_string(&live).map_err(|e| OpError::Failed(e.into()))?;
        self.store.update_run_spec(run.id, &live_json)?;
        self.store
            .update_vm_spec(id, &saved.name, &saved_json, now())?;
        self.emit(
            id,
            "limits-changed",
            json!({"limits": new, "live": all_live}),
        );
        Ok(LimitsChange {
            live: all_live,
            message: if notes.is_empty() {
                "No change".into()
            } else {
                notes.join("; ")
            },
            vm: self.detail(id)?,
        })
    }
}

#[cfg(test)]
mod real {
    use super::super::test_support::*;
    use super::*;
    use qemu_ui_core::limits::IoLimits;

    async fn throttle_limits(sv: &Supervisor, id: &str) -> serde_json::Value {
        sv.live_qmp(id)
            .unwrap()
            .execute(
                "qom-get",
                Some(json!({"path": format!("/objects/{THROTTLE_GROUP}"), "property": "limits"})),
            )
            .await
            .unwrap()
    }

    #[test]
    fn io_limits_are_applied_at_start_and_changed_live() {
        let (Some(qemu), Some(img)) = (find("qemu-system-x86_64"), find("qemu-img")) else {
            eprintln!("skipping: QEMU not found");
            return;
        };
        let data = short_data_dir("lim");
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let caps = host_caps(&qemu, &img).await;
            let sv = make(&data, &caps).await;
            let id = small_vm(&sv, &caps, "limited").await;
            let mut l = ResourceLimits {
                io: IoLimits {
                    read_bytes_per_sec: Some(8 << 20),
                    ..IoLimits::default()
                },
                ..ResourceLimits::default()
            };
            // Stopped: saved only.
            let c = sv
                .set_limits(&id, l.clone())
                .await
                .map_err(|e| format!("{e:?}"))
                .unwrap();
            assert!(!c.live);

            let scenario = async {
                sv.start(&id).await.map_err(|e| format!("{e:?}"))?;
                let v = throttle_limits(&sv, &id).await;
                if v["bps-read"] != 8 << 20 {
                    return Err(format!("at start: {v}"));
                }
                l.io.read_bytes_per_sec = Some(2 << 20);
                l.io.write_iops = Some(300);
                let c = sv
                    .set_limits(&id, l.clone())
                    .await
                    .map_err(|e| format!("{e:?}"))?;
                if !c.live {
                    return Err(format!("not live: {}", c.message));
                }
                let v = throttle_limits(&sv, &id).await;
                if v["bps-read"] != 2 << 20 || v["iops-write"] != 300 {
                    return Err(format!("after update: {v}"));
                }
                // Invalid limits are refused and change nothing.
                let bad = ResourceLimits {
                    memory_max_mib: Some(1),
                    ..l.clone()
                };
                if sv.set_limits(&id, bad).await.is_ok() {
                    return Err("accepted a memory limit below guest RAM".into());
                }
                Ok(())
            };
            let out = tokio::time::timeout(Duration::from_secs(180), scenario).await;
            let _ = sv.force_stop(&id).await;
            out.expect("timed out").unwrap();
            wait_state(&sv, &id, VmState::Stopped).await;
        });
        drop(rt);
        let _ = std::fs::remove_dir_all(&data);
    }

    #[cfg(windows)]
    fn job_limits_of(id: &str) -> Result<qemu_ui_winsec::JobLimits, String> {
        JOBS.lock()
            .unwrap()
            .get(id)
            .ok_or("no job for the VM")?
            .limits()
            .map_err(|e| e.to_string())
    }

    /// Windows: `--restricted-qemu` starts QEMU with a restricted token; the
    /// VM runs, answers QMP and stops normally (M6-06).
    #[cfg(windows)]
    #[test]
    fn restricted_qemu_runs_a_vm() {
        let (Some(qemu), Some(img)) = (find("qemu-system-x86_64"), find("qemu-img")) else {
            eprintln!("skipping: QEMU not found");
            return;
        };
        let data = short_data_dir("rtok");
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let caps = host_caps(&qemu, &img).await;
            let sv = make(&data, &caps).await;
            sv.restricted_qemu
                .store(true, std::sync::atomic::Ordering::Relaxed);
            let id = small_vm(&sv, &caps, "restricted").await;
            let scenario = async {
                let s = sv.start(&id).await.map_err(|e| format!("{e:?}"))?;
                if s.state != VmState::Running {
                    return Err(format!("state {:?}", s.state));
                }
                let st = sv
                    .live_qmp(&id)
                    .ok_or("no qmp")?
                    .execute("query-status", None)
                    .await
                    .map_err(|e| e.to_string())?;
                if st["running"] != true {
                    return Err(format!("query-status {st}"));
                }
                Ok(())
            };
            let out = tokio::time::timeout(Duration::from_secs(180), scenario).await;
            let _ = sv.force_stop(&id).await;
            out.expect("timed out").unwrap();
            wait_state(&sv, &id, VmState::Stopped).await;
        });
        drop(rt);
        let _ = std::fs::remove_dir_all(&data);
    }

    /// Windows: CPU/memory limits put QEMU in a job; the VM keeps running.
    #[cfg(windows)]
    #[test]
    fn cpu_memory_limits_use_a_job_object() {
        let (Some(qemu), Some(img)) = (find("qemu-system-x86_64"), find("qemu-img")) else {
            eprintln!("skipping: QEMU not found");
            return;
        };
        let data = short_data_dir("job");
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let caps = host_caps(&qemu, &img).await;
            let sv = make(&data, &caps).await;
            let id = small_vm(&sv, &caps, "jobbed").await;
            let l = ResourceLimits {
                memory_max_mib: Some(2048),
                cpu_max_percent: Some(100),
                ..ResourceLimits::default()
            };
            sv.set_limits(&id, l.clone())
                .await
                .map_err(|e| format!("{e:?}"))
                .unwrap();
            let scenario = async {
                sv.start(&id).await.map_err(|e| format!("{e:?}"))?;
                let got = job_limits_of(&id)?;
                if got.memory_bytes != Some(2048 << 20) || got.cpu_rate.is_none() {
                    return Err(format!("job limits {got:?}"));
                }
                // Below what QEMU already commits: refused, job unchanged (#154).
                let floor = job_memory_floor_mib(sv.active_run(&id).ok_or("no run")?.pid)
                    .map_err(|e| e.to_string())?;
                let too_low = ResourceLimits {
                    memory_max_mib: Some(floor - JOB_HEADROOM_MIB),
                    ..l.clone()
                };
                match sv.set_limits(&id, too_low).await {
                    Err(OpError::Invalid(d)) if d[0].message.contains("would crash") => {}
                    other => return Err(format!("too-low limit not refused: {other:?}")),
                }
                if job_limits_of(&id)?.memory_bytes != Some(2048 << 20) {
                    return Err("refused change altered the job".into());
                }
                // At the floor: applied live, and QEMU keeps running.
                let lower = ResourceLimits {
                    memory_max_mib: Some(floor.max(2048 - 512)),
                    ..l.clone()
                };
                let want = lower.memory_max_mib.unwrap();
                let c = sv
                    .set_limits(&id, lower)
                    .await
                    .map_err(|e| format!("{e:?}"))?;
                let got = job_limits_of(&id)?;
                if !c.live || got.memory_bytes != Some(want << 20) {
                    return Err(format!("live update: {} {got:?}", c.message));
                }
                tokio::time::sleep(Duration::from_secs(3)).await;
                let st = sv.detail(&id).map_err(|e| format!("{e:?}"))?.summary.state;
                if st != VmState::Running {
                    return Err(format!("VM is {st:?} after lowering its limit"));
                }
                Ok(())
            };
            let out = tokio::time::timeout(Duration::from_secs(180), scenario).await;
            let _ = sv.force_stop(&id).await;
            out.expect("timed out").unwrap();
            wait_state(&sv, &id, VmState::Stopped).await;
        });
        drop(rt);
        let _ = std::fs::remove_dir_all(&data);
    }
}
