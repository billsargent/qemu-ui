//! Resource sparklines (plan.md §18): per-VM CPU, memory, disk and network
//! samples.
//!
//! The daemon reads cumulative counters for every running VM once per
//! [`SAMPLE_INTERVAL_MS`] (host process CPU time and resident memory, QMP
//! `query-blockstats`, tap interface counters) and turns consecutive reads
//! into rates here. Samples live in a fixed-size ring in memory only: about
//! five minutes per VM, dropped when the run ends. A series the host or QEMU
//! cannot measure is `null` in every sample and named in
//! [`VmStats::unavailable`], never estimated.

use std::collections::VecDeque;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use ts_rs::TS;

/// Time between samples.
pub const SAMPLE_INTERVAL_MS: u64 = 2_000;
/// Samples kept per VM (five minutes at the sample interval).
pub const SAMPLE_CAPACITY: usize = 150;

/// One point of every series, as rates over the preceding interval.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct StatsSample {
    /// Milliseconds since the Unix epoch.
    #[ts(type = "number")]
    pub at_ms: u64,
    /// QEMU process CPU use in percent of one host core (a VM with four
    /// busy vCPUs reads about 400).
    pub cpu_percent: Option<f64>,
    /// Resident memory of the QEMU process on the host, in bytes.
    #[ts(type = "number | null")]
    pub mem_bytes: Option<u64>,
    /// Guest disk reads and writes summed over all drives, bytes/second.
    pub disk_read_bps: Option<f64>,
    pub disk_write_bps: Option<f64>,
    /// Guest network traffic summed over all NICs, bytes/second, as the
    /// guest sees it (rx = received by the guest).
    pub net_rx_bps: Option<f64>,
    pub net_tx_bps: Option<f64>,
}

/// A group of series that is measured (or not) together.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "kebab-case")]
#[ts(export)]
pub enum StatsSeries {
    Cpu,
    Memory,
    Disk,
    Net,
}

/// Why a series has no data for this VM.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct SeriesNote {
    pub series: StatsSeries,
    pub reason: String,
}

/// `GET /vms/{id}/stats`: the samples of one VM, oldest first.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct VmStats {
    pub vm_id: String,
    /// False when the VM has no running QEMU; `samples` is then empty.
    pub running: bool,
    #[ts(type = "number")]
    pub interval_ms: u64,
    /// The most samples kept; older ones are dropped.
    pub capacity: u32,
    /// vCPUs of the running configuration, to scale the CPU graph.
    pub vcpus: Option<u32>,
    /// Guest RAM of the running configuration, in bytes.
    #[ts(type = "number | null")]
    pub mem_limit_bytes: Option<u64>,
    pub unavailable: Vec<SeriesNote>,
    pub samples: Vec<StatsSample>,
}

impl VmStats {
    pub fn stopped(vm_id: &str) -> Self {
        VmStats {
            vm_id: vm_id.into(),
            running: false,
            interval_ms: SAMPLE_INTERVAL_MS,
            capacity: SAMPLE_CAPACITY as u32,
            vcpus: None,
            mem_limit_bytes: None,
            unavailable: vec![],
            samples: vec![],
        }
    }
}

/// Cumulative counters read in one tick; `None` = not measurable.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Counters {
    pub at_ms: u64,
    /// Total CPU time of the QEMU process, milliseconds.
    pub cpu_time_ms: Option<u64>,
    pub mem_bytes: Option<u64>,
    pub disk_read: Option<u64>,
    pub disk_write: Option<u64>,
    pub net_rx: Option<u64>,
    pub net_tx: Option<u64>,
}

/// Change per second between two cumulative counters. `None` when either is
/// missing, no time passed, or the counter went backwards (a device was
/// removed or the counter reset) — a gap is honest, a negative rate is not.
pub fn rate(prev: Option<u64>, now: Option<u64>, dt_ms: u64) -> Option<f64> {
    let (p, n) = (prev?, now?);
    if dt_ms == 0 || n < p {
        return None;
    }
    Some((n - p) as f64 * 1000.0 / dt_ms as f64)
}

/// A VM's recent samples and the counters the next rate is computed from.
#[derive(Debug, Clone)]
pub struct Ring {
    prev: Option<Counters>,
    samples: VecDeque<StatsSample>,
    cap: usize,
}

impl Default for Ring {
    fn default() -> Self {
        Ring::new(SAMPLE_CAPACITY)
    }
}

impl Ring {
    pub fn new(cap: usize) -> Self {
        Ring {
            prev: None,
            samples: VecDeque::with_capacity(cap),
            cap: cap.max(1),
        }
    }

    /// Record a read. Returns the new sample, or `None` for the first read
    /// (rates need two) and for reads that are not newer than the last.
    pub fn push(&mut self, c: Counters) -> Option<StatsSample> {
        let prev = self.prev.replace(c.clone())?;
        if c.at_ms <= prev.at_ms {
            self.prev = Some(prev);
            return None;
        }
        let dt = c.at_ms - prev.at_ms;
        let sample = StatsSample {
            at_ms: c.at_ms,
            // CPU-ms per wall-second / 10 = percent of one core.
            cpu_percent: rate(prev.cpu_time_ms, c.cpu_time_ms, dt).map(|r| r / 10.0),
            mem_bytes: c.mem_bytes,
            disk_read_bps: rate(prev.disk_read, c.disk_read, dt),
            disk_write_bps: rate(prev.disk_write, c.disk_write, dt),
            net_rx_bps: rate(prev.net_rx, c.net_rx, dt),
            net_tx_bps: rate(prev.net_tx, c.net_tx, dt),
        };
        if self.samples.len() == self.cap {
            self.samples.pop_front();
        }
        self.samples.push_back(sample.clone());
        Some(sample)
    }

    pub fn samples(&self) -> Vec<StatsSample> {
        self.samples.iter().cloned().collect()
    }

    pub fn len(&self) -> usize {
        self.samples.len()
    }

    pub fn is_empty(&self) -> bool {
        self.samples.is_empty()
    }
}

/// Total bytes read and written by the guest, from a `query-blockstats`
/// reply. Only top-level entries count (each is one guest drive); their
/// `parent`/`backing` nodes describe the same I/O again.
pub fn parse_blockstats(reply: &Value) -> Option<(u64, u64)> {
    let entries = reply.as_array()?;
    let mut rd = 0u64;
    let mut wr = 0u64;
    for e in entries {
        let s = e.get("stats")?;
        rd = rd.saturating_add(s.get("rd_bytes")?.as_u64()?);
        wr = wr.saturating_add(s.get("wr_bytes")?.as_u64()?);
    }
    Some((rd, wr))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn c(at_ms: u64, cpu: u64, disk: u64) -> Counters {
        Counters {
            at_ms,
            cpu_time_ms: Some(cpu),
            mem_bytes: Some(100 << 20),
            disk_read: Some(disk),
            disk_write: Some(disk / 2),
            net_rx: None,
            net_tx: None,
        }
    }

    #[test]
    fn rates_from_consecutive_counters() {
        let mut r = Ring::new(10);
        assert_eq!(r.push(c(1_000, 0, 0)), None, "first read only primes");
        let s = r.push(c(3_000, 1_000, 4_096)).unwrap();
        // 1000 CPU-ms over 2 s = half a core.
        assert_eq!(s.cpu_percent, Some(50.0));
        assert_eq!(s.disk_read_bps, Some(2_048.0));
        assert_eq!(s.disk_write_bps, Some(1_024.0));
        assert_eq!(s.mem_bytes, Some(100 << 20));
        assert_eq!(s.net_rx_bps, None, "unmeasured stays null");
        assert_eq!(r.len(), 1);
    }

    #[test]
    fn counter_going_backwards_is_a_gap() {
        assert_eq!(rate(Some(10), Some(5), 1000), None);
        assert_eq!(rate(Some(5), Some(5), 0), None);
        assert_eq!(rate(None, Some(5), 1000), None);
        assert_eq!(rate(Some(0), Some(500), 500), Some(1000.0));
    }

    #[test]
    fn stale_read_is_ignored() {
        let mut r = Ring::new(10);
        r.push(c(5_000, 0, 0));
        assert_eq!(r.push(c(5_000, 10, 10)), None);
        assert_eq!(r.push(c(4_000, 10, 10)), None);
        assert!(r.is_empty());
        assert!(r.push(c(7_000, 20, 20)).is_some());
    }

    #[test]
    fn ring_keeps_the_newest_samples() {
        let mut r = Ring::new(3);
        for i in 0..10u64 {
            r.push(c(i * 1000, i * 100, 0));
        }
        let s = r.samples();
        assert_eq!(s.len(), 3);
        assert_eq!(
            s.iter().map(|s| s.at_ms).collect::<Vec<_>>(),
            [7000, 8000, 9000]
        );
    }

    #[test]
    fn blockstats_sum_top_level_drives() {
        let reply = json!([
            {"device": "", "qdev": "/machine/peripheral/qui-disk0/virtio-backend",
             "stats": {"rd_bytes": 1000, "wr_bytes": 10, "rd_operations": 3},
             "parent": {"stats": {"rd_bytes": 99999, "wr_bytes": 99999}}},
            {"device": "", "qdev": "qui-cd0", "stats": {"rd_bytes": 24, "wr_bytes": 0}}
        ]);
        assert_eq!(parse_blockstats(&reply), Some((1024, 10)));
        assert_eq!(parse_blockstats(&json!([])), Some((0, 0)));
        assert_eq!(parse_blockstats(&json!({"x": 1})), None);
        assert_eq!(parse_blockstats(&json!([{"stats": {}}])), None);
    }

    #[test]
    fn sample_serialises_nulls() {
        let v = serde_json::to_value(StatsSample::default()).unwrap();
        assert!(v["net_rx_bps"].is_null());
        assert_eq!(v["at_ms"], 0);
    }
}
