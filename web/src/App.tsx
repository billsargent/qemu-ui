import { useQuery } from "@tanstack/react-query";
import { api } from "./api/client";
import { useLiveInvalidation, useEventStreamConnected } from "./api/events";
import JobsPage from "./pages/JobsPage";
import NetworksPage from "./pages/NetworksPage";
import AuditPage from "./pages/AuditPage";
import StoragePage from "./pages/StoragePage";
import DashboardPage from "./pages/DashboardPage";
import NewVmPage from "./pages/NewVmPage";
import SystemPage from "./pages/SystemPage";
import VmPage from "./pages/VmPage";
import { useRoute } from "./router";
import { AuthGate, SetupBanner } from "./components/Auth";
import { useEffect, useState } from "react";
import { Cpu, HardDrive, Network, ScrollText, ListChecks, Settings2, Moon, Sun, type LucideIcon } from "lucide-react";

const THEME_KEY = "qemu-ui-theme";

/** Light/dark toggle; the initial class is set by /theme-init.js. */
function useTheme(): [boolean, () => void] {
  const [dark, setDark] = useState(() => document.documentElement.classList.contains("dark"));
  useEffect(() => {
    document.documentElement.classList.toggle("dark", dark);
  }, [dark]);
  const toggle = () =>
    setDark((d) => {
      try {
        localStorage.setItem(THEME_KEY, d ? "light" : "dark");
      } catch {
        // Storage can be unavailable (private mode); the toggle still works.
      }
      return !d;
    });
  return [dark, toggle];
}

function Shell() {
  const route = useRoute();
  useLiveInvalidation();
  const live = useEventStreamConnected();
  const jobs = useQuery({ queryKey: ["jobs"], queryFn: api.jobs });
  const activeJobs = (jobs.data ?? []).filter((j) => j.status === "queued" || j.status === "running").length;

  const [dark, toggleTheme] = useTheme();
  const nav: { href: string; label: string; icon: LucideIcon; active: boolean }[] = [
    { href: "#/dashboard", label: "Virtual machines", icon: Cpu, active: route.page === "dashboard" || route.page === "vm" || route.page === "new-vm" },
    { href: "#/storage", label: "Storage", icon: HardDrive, active: route.page === "storage" },
    { href: "#/networks", label: "Networks", icon: Network, active: route.page === "networks" },
    { href: "#/audit", label: "Audit log", icon: ScrollText, active: route.page === "audit" },
    { href: "#/jobs", label: activeJobs ? `Jobs (${activeJobs})` : "Jobs", icon: ListChecks, active: route.page === "jobs" },
    { href: "#/system", label: "System", icon: Settings2, active: route.page === "system" },
  ];

  return (
    <div className="app-bg flex min-h-screen text-zinc-900 dark:text-zinc-100">
      <nav className="sticky top-0 flex h-screen w-56 shrink-0 flex-col border-r border-zinc-200 bg-[var(--sidebar)] p-4 dark:border-zinc-800">
        <a href="#/dashboard" className="mb-7 flex items-center gap-2.5 px-1">
          <span className="grid h-8 w-8 place-items-center rounded-lg bg-gradient-to-br from-sky-400 to-sky-700 text-white shadow-md shadow-sky-900/30">
            <Cpu size={17} strokeWidth={2.2} />
          </span>
          <span className="font-mono text-lg font-semibold tracking-tight text-zinc-900 dark:text-white">qemu<span className="text-sky-600 dark:text-sky-300">-</span>ui</span>
        </a>
        <ul className="space-y-1 text-sm">
          {nav.map((n) => (
            <li key={n.href}>
              <a
                href={n.href}
                aria-current={n.active ? "page" : undefined}
                className={`flex items-center gap-2.5 rounded-lg px-2.5 py-2 transition-colors ${
                  n.active
                    ? "bg-sky-500/15 font-medium text-sky-700 ring-1 ring-inset ring-sky-500/25 dark:text-sky-200"
                    : "text-zinc-600 hover:bg-zinc-100 hover:text-zinc-900 dark:text-zinc-400 dark:hover:bg-zinc-800/70 dark:hover:text-zinc-100"
                }`}
              >
                <n.icon size={16} className={n.active ? "text-sky-600 dark:text-sky-300" : ""} />
                {n.label}
              </a>
            </li>
          ))}
        </ul>
        <div className="mt-auto flex items-center justify-between gap-2 text-xs text-zinc-500">
          <span className="flex items-center gap-2" title="Live updates from the daemon">
            <span className={`inline-block h-2 w-2 rounded-full ${live ? "bg-emerald-500 shadow-[0_0_6px] shadow-emerald-500/70" : "bg-zinc-400"}`} />
            {live ? "live" : "reconnecting…"}
          </span>
          <button
            type="button"
            onClick={toggleTheme}
            title={dark ? "Switch to light theme" : "Switch to dark theme"}
            aria-label={dark ? "Switch to light theme" : "Switch to dark theme"}
            className="rounded-md p-1.5 text-zinc-500 hover:bg-zinc-100 hover:text-zinc-900 dark:hover:bg-zinc-800 dark:hover:text-zinc-100"
          >
            {dark ? <Sun size={15} /> : <Moon size={15} />}
          </button>
        </div>
      </nav>
      <main className="min-w-0 flex-1 px-8 py-7">
        <SetupBanner />
        {route.page === "dashboard" && <DashboardPage />}
        {route.page === "system" && <SystemPage />}
        {route.page === "storage" && <StoragePage pool={route.pool} image={route.image} />}
        {route.page === "jobs" && <JobsPage />}
        {route.page === "networks" && <NetworksPage />}
        {route.page === "audit" && <AuditPage />}
        {route.page === "new-vm" && <NewVmPage />}
        {route.page === "vm" && <VmPage key={route.id} id={route.id} tab={route.tab} />}
      </main>
    </div>
  );
}

export default function App() {
  const route = useRoute();
  return (
    <AuthGate setupRoute={route.page === "setup"}>
      <Shell />
    </AuthGate>
  );
}
