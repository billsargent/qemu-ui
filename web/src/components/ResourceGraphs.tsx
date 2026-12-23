// Resource sparklines (dashboard cards) and graphs (VM Overview), drawn as
// inline SVG in the accent colour. Series the daemon cannot measure show
// "n/a" with the reason, never a made-up line.
import { useState, type ReactNode } from "react";
import type { StatsSample } from "../api/generated/StatsSample";
import type { StatsSeries } from "../api/generated/StatsSeries";
import type { VmStats } from "../api/generated/VmStats";
import type { VmSummary } from "../api/generated/VmSummary";
import { useVmStats } from "../api/stats";
import { Card } from "./ui";

type Pt = { t: number; v: number | null };

const KIB = 1024;

export function fmtBytes(n: number): string {
  if (n < KIB) return `${Math.round(n)} B`;
  const units = ["KiB", "MiB", "GiB", "TiB"];
  let v = n / KIB;
  let i = 0;
  while (v >= KIB && i < units.length - 1) {
    v /= KIB;
    i++;
  }
  return `${v < 10 ? v.toFixed(1) : Math.round(v)} ${units[i]}`;
}

const fmtRate = (n: number) => `${fmtBytes(n)}/s`;
const fmtPct = (n: number) => `${n < 10 ? n.toFixed(1) : Math.round(n)}%`;

/** A round axis maximum at or above `v` (1, 2 or 5 × a power of two/ten). */
function niceMax(v: number, floor: number): number {
  const x = Math.max(v, floor);
  const p = Math.pow(10, Math.floor(Math.log10(x)));
  for (const m of [1, 2, 5, 10]) if (m * p >= x) return m * p;
  return 10 * p;
}

const sum = (a: number | null, b: number | null) => (a == null || b == null ? null : a + b);

type Metric = {
  key: StatsSeries;
  label: string;
  /** One or two lines: [primary, secondary]. */
  lines: { name: string; pick: (s: StatsSample) => number | null }[];
  /** Combined value for the compact sparkline. */
  total: (s: StatsSample) => number | null;
  fmt: (n: number) => string;
  max: (st: VmStats, observed: number) => number;
};

const METRICS: Metric[] = [
  {
    key: "cpu",
    label: "CPU",
    lines: [{ name: "CPU", pick: (s) => s.cpu_percent }],
    total: (s) => s.cpu_percent,
    fmt: fmtPct,
    max: (st, o) => Math.max(100 * (st.vcpus ?? 1), o),
  },
  {
    key: "memory",
    label: "Memory",
    lines: [{ name: "Resident", pick: (s) => s.mem_bytes }],
    total: (s) => s.mem_bytes,
    fmt: fmtBytes,
    max: (st, o) => Math.max(st.mem_limit_bytes ?? 0, o) || 1,
  },
  {
    key: "disk",
    label: "Disk",
    lines: [
      { name: "Read", pick: (s) => s.disk_read_bps },
      { name: "Write", pick: (s) => s.disk_write_bps },
    ],
    total: (s) => sum(s.disk_read_bps, s.disk_write_bps),
    fmt: fmtRate,
    max: (_st, o) => niceMax(o, 64 * KIB),
  },
  {
    key: "net",
    label: "Network",
    lines: [
      { name: "Received", pick: (s) => s.net_rx_bps },
      { name: "Sent", pick: (s) => s.net_tx_bps },
    ],
    total: (s) => sum(s.net_rx_bps, s.net_tx_bps),
    fmt: fmtRate,
    max: (_st, o) => niceMax(o, 16 * KIB),
  },
];

/** SVG path of a series in a 0..w × 0..h box; nulls break the line. */
function paths(pts: Pt[], t0: number, span: number, max: number, w: number, h: number) {
  let line = "";
  let area = "";
  let run: [number, number][] = [];
  const flush = () => {
    if (run.length === 0) return;
    line += run.map(([x, y], i) => `${i ? "L" : "M"}${x.toFixed(2)},${y.toFixed(2)}`).join("");
    area += `M${run[0][0].toFixed(2)},${h}` + run.map(([x, y]) => `L${x.toFixed(2)},${y.toFixed(2)}`).join("") + `L${run[run.length - 1][0].toFixed(2)},${h}Z`;
    run = [];
  };
  for (const p of pts) {
    if (p.v == null) {
      flush();
      continue;
    }
    const x = ((p.t - t0) / span) * w;
    const y = h - Math.min(1, p.v / max) * (h - 1);
    run.push([x, y]);
  }
  flush();
  return { line, area };
}

function windowOf(st: VmStats) {
  const span = st.capacity * st.interval_ms;
  const last = st.samples.at(-1)?.at_ms ?? Date.now();
  return { t0: last - span, span };
}

function noteFor(st: VmStats, key: StatsSeries): string | undefined {
  return st.unavailable.find((n) => n.series === key)?.reason;
}

// --------------------------------------------------------------- dashboard

/** Four small sparklines for a dashboard card; nothing while stopped. */
export function VmSparklines({ vm }: { vm: VmSummary }) {
  const running = vm.state === "running" || vm.state === "paused";
  const st = useVmStats(vm.id, running);
  if (!running) return null;
  return (
    <div className="grid grid-cols-4 gap-3" aria-label="Resource use, last 5 minutes">
      {METRICS.map((m) => (
        <MiniSpark key={m.key} m={m} st={st} />
      ))}
    </div>
  );
}

function MiniSpark({ m, st }: { m: Metric; st: VmStats | undefined }) {
  const W = 100;
  const H = 24;
  const note = st && noteFor(st, m.key);
  const samples = st?.samples ?? [];
  const pts = samples.map((s) => ({ t: s.at_ms, v: m.total(s) }));
  const observed = Math.max(0, ...pts.map((p) => p.v ?? 0));
  const last = pts.at(-1)?.v;
  const unmeasured = note != null && last == null;
  const { line, area } =
    st && !unmeasured && pts.length > 0
      ? paths(pts, windowOf(st).t0, windowOf(st).span, m.max(st, observed), W, H)
      : { line: "", area: "" };
  return (
    <div className="min-w-0" title={unmeasured ? `${m.label}: not measured. ${note}` : `${m.label}, last 5 minutes`}>
      <div className="flex items-baseline justify-between gap-1 text-[10px] leading-tight">
        <span className="text-zinc-500">{m.label}</span>
        <span className="truncate font-mono text-zinc-700 dark:text-zinc-300">
          {unmeasured ? "n/a" : last != null ? m.fmt(last) : "…"}
        </span>
      </div>
      <svg viewBox={`0 0 ${W} ${H}`} preserveAspectRatio="none" className="mt-0.5 block h-6 w-full text-sky-500 dark:text-sky-400" aria-hidden>
        <line x1="0" x2={W} y1={H - 0.5} y2={H - 0.5} className="stroke-zinc-200 dark:stroke-zinc-800" strokeWidth="1" vectorEffect="non-scaling-stroke" />
        {area && <path d={area} fill="currentColor" fillOpacity="0.15" />}
        {line && <path d={line} fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinejoin="round" vectorEffect="non-scaling-stroke" />}
      </svg>
    </div>
  );
}

// ---------------------------------------------------------------- overview

/** CPU, memory, disk and network graphs for the VM Overview tab. */
export function ResourceCard({ vm }: { vm: VmSummary }) {
  const running = vm.state === "running" || vm.state === "paused";
  const st = useVmStats(vm.id, running);
  return (
    <Card title="Resources · last 5 minutes">
      {!running ? (
        <p className="text-sm text-zinc-500">Graphs appear while the VM runs. Samples are kept in memory only, for the last 5 minutes of the current run.</p>
      ) : !st || st.samples.length === 0 ? (
        <p className="text-sm text-zinc-500">Collecting samples…</p>
      ) : (
        <div className="grid grid-cols-1 gap-x-6 gap-y-4 sm:grid-cols-2">
          {METRICS.map((m) => (
            <Graph key={m.key} m={m} st={st} />
          ))}
        </div>
      )}
    </Card>
  );
}

const LINE_CLS = ["text-sky-500 dark:text-sky-400", "text-zinc-400 dark:text-zinc-500"];

function Graph({ m, st }: { m: Metric; st: VmStats }) {
  const W = 300;
  const H = 72;
  const [hover, setHover] = useState<number | null>(null);
  const note = noteFor(st, m.key);
  const series = m.lines.map((l) => st.samples.map((s) => ({ t: s.at_ms, v: l.pick(s) })));
  const measured = series.some((pts) => pts.some((p) => p.v != null));
  const observed = Math.max(0, ...series.flat().map((p) => p.v ?? 0));
  const max = m.max(st, observed);
  const { t0, span } = windowOf(st);
  const latest = st.samples.at(-1)!;
  const hs = hover != null ? st.samples[hover] : null;

  const onMove = (e: React.PointerEvent<SVGSVGElement>) => {
    const r = e.currentTarget.getBoundingClientRect();
    const t = t0 + ((e.clientX - r.left) / r.width) * span;
    let best = 0;
    st.samples.forEach((s, i) => {
      if (Math.abs(s.at_ms - t) < Math.abs(st.samples[best].at_ms - t)) best = i;
    });
    setHover(best);
  };

  const header: ReactNode = (
    <div className="mb-1 flex flex-wrap items-baseline gap-x-3 text-xs">
      <span className="font-medium text-zinc-700 dark:text-zinc-200">{m.label}</span>
      {measured &&
        m.lines.map((l, i) => {
          const v = l.pick(latest);
          return (
            <span key={l.name} className="flex items-baseline gap-1 text-zinc-500">
              {m.lines.length > 1 && <Swatch i={i} />}
              {m.lines.length > 1 && <span>{l.name}</span>}
              <span className="font-mono text-zinc-700 dark:text-zinc-300">{v != null ? m.fmt(v) : "–"}</span>
            </span>
          );
        })}
      {measured && <span className="ml-auto font-mono text-[10px] text-zinc-500">max {m.fmt(max)}</span>}
    </div>
  );

  if (!measured) {
    return (
      <div>
        {header}
        <div className="flex h-[72px] items-center rounded-md border border-dashed border-zinc-300 px-3 text-xs text-zinc-500 dark:border-zinc-700">
          Not measured{note ? `: ${note}` : "."}
        </div>
      </div>
    );
  }

  const summary = m.lines
    .map((l) => {
      const v = l.pick(latest);
      return `${l.name} ${v != null ? m.fmt(v) : "unknown"}`;
    })
    .join(", ");
  return (
    <div>
      {header}
      <div className="relative">
        <svg
          viewBox={`0 0 ${W} ${H}`}
          preserveAspectRatio="none"
          className="block h-[72px] w-full touch-none"
          role="img"
          aria-label={`${m.label} over the last 5 minutes; now ${summary}`}
          onPointerMove={onMove}
          onPointerLeave={() => setHover(null)}
        >
          {[0.5, 0].map((f) => (
            <line key={f} x1="0" x2={W} y1={f * (H - 1) + 0.5} y2={f * (H - 1) + 0.5} className="stroke-zinc-200 dark:stroke-zinc-800" strokeDasharray="2 3" vectorEffect="non-scaling-stroke" />
          ))}
          <line x1="0" x2={W} y1={H - 0.5} y2={H - 0.5} className="stroke-zinc-300 dark:stroke-zinc-700" vectorEffect="non-scaling-stroke" />
          {series
            .map((pts, i) => ({ i, ...paths(pts, t0, span, max, W, H) }))
            .reverse()
            .map(({ i, line, area }) => (
              <g key={i} className={LINE_CLS[i]}>
                {i === 0 && <path d={area} fill="currentColor" fillOpacity="0.12" />}
                <path
                  d={line}
                  fill="none"
                  stroke="currentColor"
                  strokeWidth="2"
                  strokeDasharray={i === 1 ? "4 3" : undefined}
                  strokeLinejoin="round"
                  vectorEffect="non-scaling-stroke"
                />
              </g>
            ))}
          {hs && (
            <line
              x1={((hs.at_ms - t0) / span) * W}
              x2={((hs.at_ms - t0) / span) * W}
              y1="0"
              y2={H}
              className="stroke-zinc-400 dark:stroke-zinc-500"
              vectorEffect="non-scaling-stroke"
            />
          )}
        </svg>
        {hs && (
          <div
            className="pointer-events-none absolute top-1 z-10 rounded-md border border-zinc-200 bg-white px-2 py-1 text-[11px] shadow-card dark:border-zinc-700 dark:bg-zinc-900"
            style={((hs.at_ms - t0) / span) > 0.6 ? { right: `${(1 - (hs.at_ms - t0) / span) * 100 + 2}%` } : { left: `${((hs.at_ms - t0) / span) * 100 + 2}%` }}
          >
            <div className="text-zinc-500">{ago(latest.at_ms - hs.at_ms)}</div>
            {m.lines.map((l, i) => {
              const v = l.pick(hs);
              return (
                <div key={l.name} className="flex items-center gap-1.5 whitespace-nowrap">
                  {m.lines.length > 1 && <Swatch i={i} />}
                  <span className="text-zinc-500">{l.name}</span>
                  <span className="ml-auto pl-2 font-mono">{v != null ? m.fmt(v) : "–"}</span>
                </div>
              );
            })}
          </div>
        )}
      </div>
      <div className="mt-0.5 flex justify-between text-[10px] text-zinc-500">
        <span>5 min ago</span>
        <span>now</span>
      </div>
      {note && <p className="mt-1 text-[11px] text-zinc-500">{note}</p>}
    </div>
  );
}

function Swatch({ i }: { i: number }) {
  return (
    <svg width="14" height="6" className={`${LINE_CLS[i]} shrink-0 self-center`} aria-hidden>
      <line x1="0" x2="14" y1="3" y2="3" stroke="currentColor" strokeWidth="2" strokeDasharray={i === 1 ? "4 3" : undefined} />
    </svg>
  );
}

function ago(ms: number): string {
  const s = Math.round(ms / 1000);
  if (s <= 1) return "now";
  if (s < 60) return `${s} s ago`;
  return `${Math.floor(s / 60)} min ${s % 60} s ago`;
}
