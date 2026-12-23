// Resource samples for sparklines. The daemon keeps the last few minutes per
// running VM; this store loads them once and then appends the `stats` events
// from the shared event stream, so open pages cost no polling.
import { useEffect, useSyncExternalStore } from "react";
import { api } from "./client";
import { onVmEvent } from "./events";
import type { StatsSample } from "./generated/StatsSample";
import type { VmStats } from "./generated/VmStats";

const byVm = new Map<string, VmStats>();
const subscribers = new Set<() => void>();
const fetching = new Set<string>();
let started = false;
let unsubscribe: (() => void) | null = null;

function changed() {
  subscribers.forEach((s) => s());
}

function load(id: string) {
  if (fetching.has(id)) return;
  fetching.add(id);
  api
    .vmStats(id)
    .then((st) => {
      if (st.running) byVm.set(id, st);
      else byVm.delete(id);
      changed();
    })
    .catch(() => {})
    .finally(() => fetching.delete(id));
}

function start() {
  if (started) return;
  started = true;
  api
    .stats()
    .then((all) => {
      for (const st of all) byVm.set(st.vm_id, st);
      changed();
    })
    .catch(() => {});
  unsubscribe = onVmEvent((ev) => {
    if (ev.kind === "stats") {
      const sample = ev.data as StatsSample;
      const cur = byVm.get(ev.vm_id);
      if (!cur) {
        // A VM we have no history for (it just started): fetch its limits
        // and notes; the sample is in its history by then.
        load(ev.vm_id);
        return;
      }
      const samples = [...cur.samples, sample];
      if (samples.length > cur.capacity) samples.splice(0, samples.length - cur.capacity);
      byVm.set(ev.vm_id, { ...cur, samples });
      changed();
    } else if (["exited", "deleted", "started"].includes(ev.kind)) {
      // The run ended (or a new one began): its samples are gone daemon-side too.
      if (byVm.delete(ev.vm_id)) changed();
    } else if (ev.kind === "reattached" && !byVm.has(ev.vm_id)) {
      load(ev.vm_id);
    }
  });
}

function subscribe(cb: () => void) {
  start();
  subscribers.add(cb);
  return () => {
    subscribers.delete(cb);
  };
}

/** Recent samples of a running VM, or undefined while none have arrived. */
export function useVmStats(id: string, running: boolean): VmStats | undefined {
  const st = useSyncExternalStore(subscribe, () => byVm.get(id));
  useEffect(() => {
    if (running && !byVm.has(id)) load(id);
  }, [id, running]);
  return running ? st : undefined;
}

// Vite hot reload: drop the old event listener.
if (import.meta.hot) import.meta.hot.dispose(() => unsubscribe?.());
