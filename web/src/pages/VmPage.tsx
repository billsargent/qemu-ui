import { ConnectCards } from "../components/ConnectCards";
import { DisksCard } from "../components/DisksCard";
import { ForwardsCard } from "../components/ForwardsCard";
import { GuestInfoCard } from "../components/GuestCard";
import { useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { ApiError, api } from "../api/client";
import type { VmDetail } from "../api/generated/VmDetail";
import { SerialConsole } from "../components/SerialConsole";
import { RecordingsTab } from "../components/RecordingsTab";
import { SnapshotsTab } from "../components/SnapshotsTab";
import { UsbShelf } from "../components/UsbShelf";
import { VncConsole } from "../components/VncConsole";
import { VmEditor } from "../components/VmEditor";
import { Badge, Button, Card, Field, inputCls } from "../components/ui";
import { ExportCard } from "../components/ImportExport";
import { BackupCard } from "../components/Backups";
import { DisplayCard } from "../components/Screens";
import { QmpConsole } from "../components/QmpConsole";
import { ResourceCard } from "../components/ResourceGraphs";
import { AccelBadge, StateBadge, VmActions, explainPause, useUptime } from "../components/vm";
import { navigate } from "../router";

const TABS = ["overview", "console", "recordings", "snapshots", "settings", "events"] as const;

export default function VmPage({ id, tab }: { id: string; tab: string }) {
  const vm = useQuery({ queryKey: ["vm", id], queryFn: () => api.vm(id) });
  if (vm.isPending) return <p className="text-sm text-zinc-500">Loading…</p>;
  if (vm.isError) return <p className="text-sm text-rose-600">{vm.error.message}</p>;
  const d = vm.data;
  const active = !["stopped", "crashed", "suspended"].includes(d.summary.state);
  const current = (TABS as readonly string[]).includes(tab) ? tab : "overview";

  return (
    <div className="flex h-full max-w-7xl flex-col gap-4">
      <Header d={d} />
      <nav className="flex gap-1 border-b border-zinc-200 dark:border-zinc-800">
        {TABS.map((t) => (
          <a
            key={t}
            href={`#/vms/${id}/${t}`}
            className={`-mb-px border-b-2 px-3 py-2 text-sm capitalize transition-colors ${
              current === t ? "border-sky-500 font-medium text-sky-700 dark:text-sky-200" : "border-transparent text-zinc-500 hover:border-zinc-300 hover:text-zinc-800 dark:hover:border-zinc-700 dark:hover:text-zinc-200"
            }`}
          >
            {t}
          </a>
        ))}
      </nav>
      {current === "overview" && <Overview d={d} />}
      {current === "overview" && <QmpConsole vmId={id} running={active} />}
      {current === "console" && (
        <div className="grid h-[calc(100vh-11rem)] min-h-[30rem] grid-cols-1 grid-rows-[minmax(0,3fr)_minmax(0,2fr)] gap-4 2xl:grid-cols-[3fr_2fr] 2xl:grid-rows-1">
          <VncConsole vmId={id} running={active && (d.spec.display.vnc || d.spec.display.spice)} />
          <SerialConsole vmId={id} running={active} />
        </div>
      )}
      {current === "recordings" && <RecordingsTab d={d} />}
      {current === "snapshots" && <SnapshotsTab vm={d.summary} />}
      {current === "settings" && <Settings d={d} />}
      {current === "events" && <Events id={id} />}
    </div>
  );
}

function Header({ d }: { d: VmDetail }) {
  const s = d.summary;
  const uptime = useUptime(s.started_at);
  return (
    <div className="flex flex-wrap items-center gap-3">
      <a href="#/dashboard" className="text-sm text-zinc-500 hover:underline">
        VMs /
      </a>
      <h1 className="text-2xl font-semibold tracking-tight">{s.name}</h1>
      <StateBadge vm={s} />
      {s.state !== "stopped" && <AccelBadge accel={s.accel} />}
      {uptime && <span className="text-xs text-zinc-500">up {uptime}</span>}
      {s.restart_pending && <Badge tone="blue">restart to apply changes</Badge>}
      {s.qemu_update && (
        <Badge tone="blue" title="QEMU was upgraded while this VM runs; it keeps the old build until it restarts.">
          restarts on QEMU {s.qemu_update}
        </Badge>
      )}
      <div className="ml-auto">
        <VmActions vm={s} />
      </div>
    </div>
  );
}

function Overview({ d }: { d: VmDetail }) {
  const s = d.summary;
  const spec = d.spec;
  const images = useQuery({ queryKey: ["images", "all"], queryFn: api.allImages });
  const backingOf = (pool: string, name: string) => images.data?.find((i) => i.pool === pool && i.name === name)?.backing;
  return (
    <div className="grid grid-cols-1 gap-4 lg:grid-cols-2">
      {s.state === "suspended" && (
        <div className="lg:col-span-2">
          <Card title="Suspended to disk">
            <p className="text-sm">
              Memory and device state are saved on disk. Resume continues where the VM left off. Until then its settings,
              disks and snapshots can't be changed.
            </p>
            {s.last_error && <pre className="mt-2 text-xs whitespace-pre-wrap text-rose-600">{s.last_error}</pre>}
          </Card>
        </div>
      )}
      {(s.state === "crashed" || (s.state === "paused" && s.pause_reason !== "user")) && (
        <div className="lg:col-span-2">
          <Card title={s.state === "crashed" ? "Last run failed" : "Paused"}>
            {s.state === "paused" ? (
              <>
                <p className="text-sm">{explainPause(s.pause_reason)}</p>
                {s.last_error && <p className="mt-1 text-sm text-amber-700 dark:text-amber-400">{s.last_error}</p>}
                <p className="mt-1 text-xs text-zinc-500">Use Resume above once the cause is fixed.</p>
              </>
            ) : (
              <pre className="text-xs whitespace-pre-wrap text-rose-600">{s.last_error}</pre>
            )}
          </Card>
        </div>
      )}
      {(s.state === "running" || s.state === "paused") && (
        <div className="lg:col-span-2">
          <ResourceCard vm={s} />
        </div>
      )}
      <AutostartCard s={s} />
      <Card title="Hardware">
        <dl className="grid grid-cols-[8rem_1fr] gap-y-1 text-sm">
          <dt className="text-zinc-500">Architecture</dt>
          <dd className="font-mono">{spec.arch}</dd>
          <dt className="text-zinc-500">Machine</dt>
          <dd className="font-mono">{spec.machine.type}</dd>
          <dt className="text-zinc-500">CPU</dt>
          <dd>
            {spec.cpu.count} × <span className="font-mono">{spec.cpu.model ?? "default"}</span>
          </dd>
          <dt className="text-zinc-500">Memory</dt>
          <dd>{spec.memory.size_mib} MiB</dd>
          <dt className="text-zinc-500">Firmware</dt>
          <dd className="font-mono">{spec.firmware.kind === "descriptor" ? spec.firmware.id : "default"}</dd>
          <dt className="text-zinc-500">Display</dt>
          <dd className="font-mono">{spec.display.device ?? "none"}</dd>
        </dl>
      </Card>
      <div className="lg:col-span-2">
        <DisksCard vm={d} />
      </div>
      <Card title="Storage and network">
        <ul className="space-y-1 text-sm">
          {spec.disks.map((x, i) => (
            <li key={i}>
              <span className="font-mono">{x.image.name}</span>{" "}
              {backingOf(x.image.pool, x.image.name) && (
                <Badge tone="blue" title="qcow2 overlay on a template">
                  linked clone of {backingOf(x.image.pool, x.image.name)}
                </Badge>
              )}{" "}
              <span className="text-xs text-zinc-500">
                {x.media} on {x.bus}
                {x.boot_index != null ? ` · boot ${x.boot_index}` : ""}
                {x.readonly ? " · read-only" : ""}
              </span>
            </li>
          ))}
          {spec.nics.map((n, i) => (
            <li key={`n${i}`}>
              NAT · <span className="font-mono">{n.model}</span>{" "}
              <span className="font-mono text-xs text-zinc-500">{n.mac}</span>
              {n.backend.forwards.map((f, j) => (
                <span key={j} className="ml-2 text-xs text-zinc-500">
                  {f.host_addr}:{f.host_port} → {f.guest_port}/{f.proto}
                </span>
              ))}
            </li>
          ))}
        </ul>
      </Card>
      <GuestInfoCard vm={d} />
      <ConnectCards vm={d} />
      <DisplayCard vm={d} />
      <div className="lg:col-span-2">
        <ForwardsCard vm={d} />
      </div>
      <div className="lg:col-span-2">
        <UsbShelf vm={d} />
      </div>
    </div>
  );
}

function AutostartCard({ s }: { s: VmDetail["summary"] }) {
  const qc = useQueryClient();
  const [error, setError] = useState<string | null>(null);
  const m = useMutation({
    mutationFn: (on: boolean) => api.setAutostart(s.id, on),
    onMutate: () => setError(null),
    onError: (e: Error) => setError(e.message),
    onSettled: () => {
      qc.invalidateQueries({ queryKey: ["vm", s.id] });
      qc.invalidateQueries({ queryKey: ["vms"] });
    },
  });
  return (
    <div className="lg:col-span-2">
      <Card title="Autostart">
        <label className="flex items-center gap-2 text-sm">
          <input
            type="checkbox"
            checked={s.autostart}
            disabled={m.isPending}
            onChange={(e) => m.mutate(e.target.checked)}
          />
          Start with qemu-ui and restart after a crash
        </label>
        <p className="mt-1 text-xs text-zinc-500">
          Restarts back off (2 s, 4 s, 8 s … up to 5 min). After 5 crashes within 10 minutes autostart gives up until
          you start the VM yourself.
        </p>
        {s.restart_at && (
          <p className="mt-2 text-sm text-blue-600">
            Crashed; restarting at {new Date(s.restart_at * 1000).toLocaleTimeString()}.
          </p>
        )}
        {s.crash_loop && (
          <p className="mt-2 text-sm text-rose-600">Crash loop: autostart gave up. Start the VM to try again.</p>
        )}
        {error && <p className="mt-2 text-xs text-rose-600">{error}</p>}
      </Card>
    </div>
  );
}

function Settings({ d }: { d: VmDetail }) {
  const qc = useQueryClient();
  const [saving, setSaving] = useState(false);
  const [deleting, setDeleting] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const stopped = d.summary.state === "stopped" || d.summary.state === "crashed";
  return (
    <div className="space-y-4">
      {d.summary.state === "suspended" && (
        <p className="text-sm text-zinc-600 dark:text-zinc-400">
          The VM is suspended to disk: resume it or discard the saved state before changing its settings.
        </p>
      )}
      {!stopped && d.summary.state !== "suspended" && (
        <p className="text-sm text-zinc-600 dark:text-zinc-400">
          The VM is running. Saved changes apply the next time it starts.
        </p>
      )}
      <VmEditor
        initial={d.spec}
        vmId={d.summary.id}
        lastRunArgs={d.last_run_args}
        saving={saving}
        saveLabel="Save changes"
        onSave={async (spec) => {
          setSaving(true);
          try {
            await api.updateVm(d.summary.id, spec);
            qc.invalidateQueries({ queryKey: ["vm", d.summary.id] });
            qc.invalidateQueries({ queryKey: ["vms"] });
          } finally {
            setSaving(false);
          }
        }}
      />
      <CloneCard d={d} stopped={stopped} />
      <ExportCard id={d.summary.id} />
      <BackupCard id={d.summary.id} active={!stopped} />
      <Card title="Danger zone">
        <div className="flex items-center gap-3">
          <Button
            variant="danger"
            disabled={!stopped || deleting}
            onClick={async () => {
              if (!window.confirm(`Delete ${d.summary.name}? Its disk images stay in the pool.`)) return;
              setDeleting(true);
              try {
                await api.deleteVm(d.summary.id);
                qc.invalidateQueries({ queryKey: ["vms"] });
                navigate("/dashboard");
              } catch (e) {
                setError((e as Error).message);
              } finally {
                setDeleting(false);
              }
            }}
          >
            Delete VM
          </Button>
          <span className="text-xs text-zinc-500">
            {stopped ? "Disk images are kept in the pool." : "Stop the VM before deleting it."}
          </span>
          {error && <span className="text-xs text-rose-600">{error}</span>}
        </div>
      </Card>
    </div>
  );
}

function CloneCard({ d, stopped }: { d: VmDetail; stopped: boolean }) {
  const qc = useQueryClient();
  const pools = useQuery({ queryKey: ["pools"], queryFn: api.pools });
  const [name, setName] = useState(`${d.summary.name}-clone`);
  const [mode, setMode] = useState<"linked" | "full">("linked");
  const [pool, setPool] = useState("default");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [started, setStarted] = useState(false);
  return (
    <Card title="Clone VM">
      <form
        className="flex flex-wrap items-end gap-2"
        onSubmit={async (e) => {
          e.preventDefault();
          setBusy(true);
          setError(null);
          try {
            const r = await api.cloneVm(d.summary.id, name, mode, pool);
            qc.invalidateQueries({ queryKey: ["vms"] });
            if (r.vm) navigate(`/vms/${r.vm.summary.id}`);
            else setStarted(true);
          } catch (err) {
            const ex = err as ApiError;
            setError(ex.diagnostics?.length ? ex.diagnostics.map((x) => x.message).join(" ") : ex.message);
          } finally {
            setBusy(false);
          }
        }}
      >
        <Field label="Name">
          <input className={inputCls} value={name} onChange={(e) => setName(e.target.value)} />
        </Field>
        <Field label="Kind" hint={mode === "linked" ? "Instant; shares template disks (needs template disks)" : "Independent copy of every disk (a job)"}>
          <select className={inputCls} value={mode} onChange={(e) => setMode(e.target.value as "linked" | "full")}>
            <option value="linked">Linked clone</option>
            <option value="full">Full copy</option>
          </select>
        </Field>
        <Field label="Disks in pool">
          <select className={inputCls} value={pool} onChange={(e) => setPool(e.target.value)}>
            {pools.data?.filter((p) => !p.readonly).map((p) => (
              <option key={p.name}>{p.name}</option>
            ))}
          </select>
        </Field>
        <Button type="submit" disabled={!stopped || busy || !name}>
          {busy ? "Cloning…" : "Clone"}
        </Button>
        {!stopped && <span className="text-xs text-zinc-500">Stop the VM to clone it.</span>}
        {started && <span className="text-xs text-zinc-500">Copying disks — see Jobs.</span>}
      </form>
      {error && <p className="mt-2 text-xs text-rose-600">{error}</p>}
    </Card>
  );
}

function Events({ id }: { id: string }) {
  const ev = useQuery({ queryKey: ["vm-events", id], queryFn: () => api.vmEvents(id) });
  if (ev.isPending) return <p className="text-sm text-zinc-500">Loading…</p>;
  if (ev.isError) return <p className="text-sm text-rose-600">{ev.error.message}</p>;
  return (
    <Card title="Recent events">
      <table className="w-full text-xs">
        <tbody>
          {[...ev.data].reverse().map((e) => (
            <tr key={e.seq} className="align-top">
              <td className="py-0.5 pr-3 whitespace-nowrap text-zinc-500">{new Date(e.at_us / 1000).toLocaleString()}</td>
              <td className="py-0.5 pr-3 font-mono">{e.kind}</td>
              <td className="py-0.5 font-mono break-all text-zinc-500">
                {e.data && Object.keys(e.data as object).length ? JSON.stringify(e.data) : ""}
              </td>
            </tr>
          ))}
        </tbody>
      </table>
    </Card>
  );
}
