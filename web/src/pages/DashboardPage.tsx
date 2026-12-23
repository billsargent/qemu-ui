import { useQuery } from "@tanstack/react-query";
import { api } from "../api/client";
import type { VmSummary } from "../api/generated/VmSummary";
import { Badge, Button, EmptyState, PageHeader, StatTile } from "../components/ui";
import { Activity, Cpu, Gauge, Server, Square } from "lucide-react";
import { AccelBadge, StateBadge, VmActions, explainPause, useUptime } from "../components/vm";
import { VmThumbnail } from "../components/Screens";
import { VmSparklines } from "../components/ResourceGraphs";

export default function DashboardPage() {
  const vms = useQuery({ queryKey: ["vms"], queryFn: api.vms });
  return (
    <div className="max-w-7xl space-y-6">
      <PageHeader icon={Server} title="Virtual machines">
        <div className="ml-auto">
          <a href="#/vms/new">
            <Button>New VM</Button>
          </a>
        </div>
      </PageHeader>
      {vms.data && vms.data.length > 0 && <Summary vms={vms.data} />}
      {vms.isPending ? (
        <p className="text-sm text-zinc-500">Loading…</p>
      ) : vms.isError ? (
        <p className="text-sm text-rose-600">Cannot reach the daemon: {vms.error.message}</p>
      ) : vms.data.length === 0 ? (
        <EmptyState icon={<Server size={22} />} title="No virtual machines yet">
          Create one with <a className="text-sky-600 underline dark:text-sky-300" href="#/vms/new">New VM</a>. Put
          installer ISOs and disks in a pool first: see{" "}
          <a className="text-sky-600 underline dark:text-sky-300" href="#/storage">Storage</a>.
        </EmptyState>
      ) : (
        <div className="grid grid-cols-1 gap-4 md:grid-cols-2 xl:grid-cols-3">
          {vms.data.map((vm) => (
            <VmCard key={vm.id} vm={vm} />
          ))}
        </div>
      )}
    </div>
  );
}

/** Stat tiles: how many VMs run, and the host's hardware accelerator. */
function Summary({ vms }: { vms: VmSummary[] }) {
  const caps = useQuery({ queryKey: ["capabilities"], queryFn: api.capabilities });
  const running = vms.filter((v) => v.state === "running" || v.state === "paused").length;
  const accel =
    caps.data?.caps?.binaries.flatMap((b) => b.accels).find((a) => a.available && a.hardware)?.name ?? "TCG only";
  return (
    <div className="grid grid-cols-2 gap-3 lg:grid-cols-4">
      <StatTile icon={Activity} label="Running" value={running} tone="green" />
      <StatTile icon={Square} label="Stopped" value={vms.length - running} />
      <StatTile icon={Cpu} label="Total VMs" value={vms.length} tone="blue" />
      <StatTile icon={Gauge} label="Accelerator" value={accel} tone={accel === "TCG only" ? "amber" : "green"} />
    </div>
  );
}

function VmCard({ vm }: { vm: VmSummary }) {
  const uptime = useUptime(vm.started_at);
  return (
    <div className="flex flex-col gap-2 group rounded-xl border border-zinc-200 bg-white p-3.5 shadow-card transition hover:-translate-y-0.5 hover:border-sky-300 hover:shadow-lg dark:border-zinc-800 dark:bg-zinc-900/80 dark:hover:border-sky-500/40">
      <div className="flex items-center gap-2">
        <a href={`#/vms/${vm.id}`} className="truncate font-semibold hover:text-sky-600 dark:hover:text-sky-300">
          {vm.name}
        </a>
        <StateBadge vm={vm} />
        <span className="ml-auto font-mono text-xs text-zinc-500">{vm.arch}</span>
      </div>
      <VmThumbnail vm={vm} />
      <VmSparklines vm={vm} />
      <div className="flex flex-wrap items-center gap-2 text-xs text-zinc-500">
        {vm.state !== "stopped" && <AccelBadge accel={vm.accel} />}
        {uptime && <span>up {uptime}</span>}
        {vm.restart_pending && (
          <Badge tone="blue" title="Settings changed since this run started">
            restart to apply changes
          </Badge>
        )}
      </div>
      {vm.state === "paused" && vm.pause_reason !== "user" && (
        <p className="text-xs text-amber-700 dark:text-amber-400">{explainPause(vm.pause_reason)}</p>
      )}
      {vm.last_error && vm.state === "crashed" && (
        <p className="line-clamp-3 font-mono text-xs whitespace-pre-wrap text-rose-600" title={vm.last_error}>
          {vm.last_error}
        </p>
      )}
      <div className="mt-auto flex items-center gap-1.5 pt-1">
        <VmActions vm={vm} compact />
        {vm.has_vnc && (
          <a href={`#/vms/${vm.id}/console`} className="ml-auto shrink-0">
            <Button variant="secondary">Console</Button>
          </a>
        )}
      </div>
    </div>
  );
}
