//! Resource sampling for sparklines (plan.md §18).
//!
//! A loop reads every running VM's counters each
//! [`SAMPLE_INTERVAL_MS`](qemu_ui_core::stats::SAMPLE_INTERVAL_MS):
//!
//! * **CPU and memory** — the QEMU process's accumulated CPU time and
//!   resident set, from the host (`sysinfo`), checked against the run's
//!   recorded process identity so a reused pid is never measured;
//! * **disk** — QMP `query-blockstats` on the supervisor's monitor;
//! * **network** — QEMU has no per-NIC byte counters in QMP, so only taps
//!   are measured, from the host side (Linux `/sys/class/net`), and only
//!   when every NIC of the VM has one; otherwise the series is unavailable.
//!
//! Each new sample goes out as a live-only `stats` event (not stored, not
//! replayed), and the last five minutes stay in memory for
//! `GET /vms/{id}/stats`. A VM's ring is dropped on the first tick after
//! its run ends, and replaced when it starts again.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use qemu_ui_core::spec::VmSpec;
use qemu_ui_core::stats::{
    Counters, Ring, SAMPLE_CAPACITY, SAMPLE_INTERVAL_MS, SeriesNote, StatsSeries, VmStats,
    parse_blockstats,
};
use qemu_ui_qmp::Qmp;
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};

use super::Supervisor;
use crate::procs::ProcId;

/// A QMP query that takes longer than this is skipped for the tick.
const QUERY_TIMEOUT: Duration = Duration::from_millis(1500);

/// One VM's samples for its current run.
pub(crate) struct VmSeries {
    run_id: i64,
    ring: Ring,
    vcpus: Option<u32>,
    mem_limit_bytes: Option<u64>,
    nics: usize,
    unavailable: Vec<SeriesNote>,
}

/// Samples of every running VM.
#[derive(Default)]
pub(crate) struct StatsStore {
    series: std::sync::Mutex<HashMap<String, VmSeries>>,
}

impl StatsStore {
    #[cfg(test)]
    pub(crate) fn tracked(&self) -> usize {
        self.series.lock().unwrap().len()
    }
}

struct Target {
    id: String,
    run_id: i64,
    qmp: Option<Qmp>,
    proc_id: ProcId,
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn note(series: StatsSeries, reason: impl Into<String>) -> SeriesNote {
    SeriesNote {
        series,
        reason: reason.into(),
    }
}

/// Bytes received and sent by the guest over these taps. The host side of
/// a tap counts the opposite direction: what the host transmits, the guest
/// receives.
fn tap_counters(taps: &[String]) -> Option<(u64, u64)> {
    if !cfg!(target_os = "linux") || taps.is_empty() {
        return None;
    }
    let read = |ifname: &str, f: &str| -> Option<u64> {
        // Interface names come from our own records; refuse anything that
        // could leave the directory.
        if ifname.contains('/') || ifname.contains("..") {
            return None;
        }
        std::fs::read_to_string(format!("/sys/class/net/{ifname}/statistics/{f}"))
            .ok()?
            .trim()
            .parse()
            .ok()
    };
    let (mut rx, mut tx) = (0u64, 0u64);
    for t in taps {
        rx = rx.saturating_add(read(t, "tx_bytes")?);
        tx = tx.saturating_add(read(t, "rx_bytes")?);
    }
    Some((rx, tx))
}

async fn blockstats(qmp: &Qmp) -> Result<(u64, u64), String> {
    let v = qmp
        .execute_with_timeout("query-blockstats", None, QUERY_TIMEOUT)
        .await
        .map_err(|e| format!("query-blockstats failed: {e}"))?;
    parse_blockstats(&v).ok_or_else(|| "query-blockstats reply not understood".to_string())
}

impl Supervisor {
    /// Sample every running VM forever. Spawned once by the daemon.
    pub async fn sample_stats(self: Arc<Self>) {
        let mut tick = tokio::time::interval(Duration::from_millis(SAMPLE_INTERVAL_MS));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tick.tick().await;
            self.stats_tick().await;
        }
    }

    /// One round: drop rings of runs that ended, read counters of the
    /// running ones, publish new samples.
    pub(crate) async fn stats_tick(&self) {
        let targets: Vec<Target> = self
            .live
            .lock()
            .unwrap()
            .iter()
            .map(|(id, l)| Target {
                id: id.clone(),
                run_id: l.run_id,
                qmp: l.qmp.clone(),
                proc_id: l.proc_id,
            })
            .collect();
        {
            let mut series = self.stats.series.lock().unwrap();
            series.retain(|id, s| targets.iter().any(|t| &t.id == id && t.run_id == s.run_id));
            for t in &targets {
                if !series.contains_key(&t.id) {
                    series.insert(t.id.clone(), self.new_series(&t.id, t.run_id));
                }
            }
        }
        if targets.is_empty() {
            return;
        }

        // Host side: one process table refresh for all VMs.
        let pids: Vec<Pid> = targets
            .iter()
            .map(|t| Pid::from_u32(t.proc_id.pid))
            .collect();
        let sys = System::new().ok().map(|mut sys| {
            sys.refresh_processes_specifics(
                ProcessesToUpdate::Some(&pids),
                true,
                ProcessRefreshKind::nothing().with_cpu().with_memory(),
            );
            sys
        });

        // QEMU side: the monitors are independent, ask them all at once.
        let disks = futures::future::join_all(targets.iter().map(|t| async {
            match &t.qmp {
                Some(q) => blockstats(q).await,
                None => Err("the VM's monitor is not connected".to_string()),
            }
        }))
        .await;

        let at_ms = now_ms();
        for (t, disk) in targets.iter().zip(disks) {
            let proc = sys
                .as_ref()
                .and_then(|s| s.process(Pid::from_u32(t.proc_id.pid)))
                // Same identity check as `procs::alive`: a pid alone may
                // have been reused by now.
                .filter(|p| p.start_time().abs_diff(t.proc_id.start_time) <= 1);
            let taps = self.recorded_taps(&t.id);
            let mut c = Counters {
                at_ms,
                cpu_time_ms: proc.map(|p| p.accumulated_cpu_time()),
                mem_bytes: proc.map(|p| p.memory()).filter(|m| *m > 0),
                ..Counters::default()
            };
            let mut unavailable = Vec::new();
            if proc.is_none() {
                let why = "the QEMU process could not be read on the host";
                unavailable.push(note(StatsSeries::Cpu, why));
                unavailable.push(note(StatsSeries::Memory, why));
            }
            match disk {
                Ok((rd, wr)) => {
                    c.disk_read = Some(rd);
                    c.disk_write = Some(wr);
                }
                Err(e) => unavailable.push(note(StatsSeries::Disk, e)),
            }
            let sample = {
                let mut series = self.stats.series.lock().unwrap();
                let Some(s) = series.get_mut(&t.id).filter(|s| s.run_id == t.run_id) else {
                    continue;
                };
                match net_source(s.nics, &taps) {
                    Ok(()) => match tap_counters(&taps) {
                        Some((rx, tx)) => {
                            c.net_rx = Some(rx);
                            c.net_tx = Some(tx);
                        }
                        None => unavailable.push(note(
                            StatsSeries::Net,
                            "the tap interface counters could not be read",
                        )),
                    },
                    Err(why) => unavailable.push(note(StatsSeries::Net, why)),
                }
                s.unavailable = unavailable;
                s.ring.push(c)
            };
            if let Some(sample) = sample {
                self.notify(
                    &t.id,
                    "stats",
                    serde_json::to_value(&sample).unwrap_or_default(),
                );
            }
        }
    }

    fn new_series(&self, id: &str, run_id: i64) -> VmSeries {
        let spec: Option<VmSpec> = self
            .store
            .last_run(id)
            .ok()
            .flatten()
            .filter(|r| r.id == run_id)
            .and_then(|r| serde_json::from_str(&r.spec_json).ok());
        VmSeries {
            run_id,
            ring: Ring::new(SAMPLE_CAPACITY),
            vcpus: spec.as_ref().map(|s| s.cpu.count),
            mem_limit_bytes: spec.as_ref().map(|s| s.memory.size_mib << 20),
            nics: spec.as_ref().map_or(0, |s| s.nics.len()),
            unavailable: vec![],
        }
    }

    /// The samples of one VM (empty and `running: false` when stopped).
    pub fn vm_stats(&self, id: &str) -> VmStats {
        let series = self.stats.series.lock().unwrap();
        match series.get(id) {
            Some(s) => VmStats {
                vm_id: id.into(),
                running: true,
                vcpus: s.vcpus,
                mem_limit_bytes: s.mem_limit_bytes,
                unavailable: s.unavailable.clone(),
                samples: s.ring.samples(),
                ..VmStats::stopped(id)
            },
            None => VmStats {
                running: self.live.lock().unwrap().contains_key(id),
                ..VmStats::stopped(id)
            },
        }
    }

    /// The samples of every running VM.
    pub fn all_stats(&self) -> Vec<VmStats> {
        let mut ids: Vec<String> = self.stats.series.lock().unwrap().keys().cloned().collect();
        ids.sort();
        ids.iter().map(|id| self.vm_stats(id)).collect()
    }
}

/// Whether the network series can be measured: only taps have counters,
/// and a sum over some of the NICs would understate the traffic.
fn net_source(nics: usize, taps: &[String]) -> Result<(), String> {
    if nics == 0 {
        return Err("the VM has no network adapters".into());
    }
    if !cfg!(target_os = "linux") {
        return Err("QEMU does not report network byte counters; they are read from tap interfaces, on Linux hosts only".into());
    }
    if taps.len() < nics {
        return Err("QEMU does not report network byte counters; only NICs on bridged or host-only (tap) networks are measured".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn network_needs_a_tap_per_nic() {
        assert!(net_source(0, &[]).unwrap_err().contains("no network"));
        let one = vec!["qui-x-0".to_string()];
        if cfg!(target_os = "linux") {
            assert!(net_source(2, &one).is_err());
            assert!(net_source(1, &one).is_ok());
        } else {
            assert!(net_source(1, &one).unwrap_err().contains("Linux"));
        }
    }

    #[test]
    fn tap_names_cannot_escape_sysfs() {
        assert_eq!(tap_counters(&["../../etc".into()]), None);
        assert_eq!(tap_counters(&[]), None);
    }
}

/// Real QEMU: a running VM gets CPU, memory and disk samples, and its ring
/// is gone once it stops. Skipped without QEMU.
#[cfg(test)]
mod real_qemu {
    use super::super::test_support::*;
    use super::*;
    use qemu_ui_core::vm::VmState;

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn samples_running_vm_and_forgets_it_when_stopped() {
        let (Some(qemu), Some(img)) = (find("qemu-system-x86_64"), find("qemu-img")) else {
            eprintln!("skipping: qemu not found");
            return;
        };
        let data = short_data_dir("stats");
        let _kill = KillVmsOnDrop(data.clone());
        let caps = host_caps(&qemu, &img).await;
        let sv = make(&data, &caps).await;
        let id = small_vm(&sv, &caps, "stats").await;
        assert!(!sv.vm_stats(&id).running);

        sv.start(&id).await.map_err(|e| format!("{e:?}")).unwrap();
        let mut events = sv.subscribe();
        for _ in 0..3 {
            sv.stats_tick().await;
            tokio::time::sleep(Duration::from_millis(300)).await;
        }
        let st = sv.vm_stats(&id);
        assert!(st.running);
        assert_eq!(st.vcpus, Some(caps_vcpus(&sv, &id)));
        assert_eq!(st.mem_limit_bytes, Some(128 << 20));
        assert_eq!(st.samples.len(), 2, "first tick only primes: {st:?}");
        let last = st.samples.last().unwrap();
        assert!(last.cpu_percent.is_some(), "{st:?}");
        assert!(last.mem_bytes.unwrap() > 1 << 20, "{st:?}");
        assert!(last.disk_read_bps.is_some(), "{st:?}");
        assert!(
            !st.unavailable
                .iter()
                .any(|n| matches!(n.series, StatsSeries::Cpu | StatsSeries::Disk)),
            "{st:?}"
        );
        // User-mode networking has no counters: reported, not faked.
        assert!(last.net_rx_bps.is_none());
        assert!(
            st.unavailable.iter().any(|n| n.series == StatsSeries::Net),
            "{st:?}"
        );
        let mut saw_event = false;
        while let Ok(ev) = events.try_recv() {
            if ev.kind == "stats" && ev.vm_id == id {
                assert_eq!(ev.seq, 0, "stats events are not stored");
                saw_event = true;
            }
        }
        assert!(saw_event);
        assert_eq!(sv.all_stats().len(), 1);

        sv.force_stop(&id)
            .await
            .map_err(|e| format!("{e:?}"))
            .unwrap();
        wait_state(&sv, &id, VmState::Stopped).await;
        sv.stats_tick().await;
        assert_eq!(sv.stats.tracked(), 0, "ring dropped with the run");
        let st = sv.vm_stats(&id);
        assert!(!st.running && st.samples.is_empty());
        let _ = std::fs::remove_dir_all(&data);
    }

    fn caps_vcpus(sv: &Supervisor, id: &str) -> u32 {
        sv.detail(id).ok().unwrap().spec.cpu.count
    }
}
