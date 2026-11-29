import type { ReactNode } from "react";
import type { ParityStatus } from "../api/generated/ParityStatus";

export function Card({ title, actions, children }: { title: string; actions?: ReactNode; children: ReactNode }) {
  return (
    <section className="overflow-hidden rounded-xl border border-zinc-200 bg-white shadow-card dark:border-zinc-800 dark:bg-zinc-900/80">
      <header className="flex items-center justify-between border-b border-zinc-200 bg-gradient-to-b from-zinc-50 to-white px-4 py-2.5 dark:border-zinc-800 dark:from-zinc-800/40 dark:to-zinc-900/0">
        <h2 className="text-sm font-semibold tracking-tight">{title}</h2>
        {actions}
      </header>
      <div className="p-4">{children}</div>
    </section>
  );
}

type Tone = "green" | "amber" | "red" | "zinc" | "blue";

const TONES: Record<Tone, string> = {
  green:
    "bg-emerald-50 text-emerald-700 ring-emerald-600/20 dark:bg-emerald-500/10 dark:text-emerald-300 dark:ring-emerald-400/25",
  amber:
    "bg-amber-50 text-amber-800 ring-amber-600/25 dark:bg-amber-500/10 dark:text-amber-300 dark:ring-amber-400/25",
  red: "bg-rose-50 text-rose-700 ring-rose-600/20 dark:bg-rose-500/10 dark:text-rose-300 dark:ring-rose-400/25",
  zinc: "bg-zinc-100 text-zinc-700 ring-zinc-500/20 dark:bg-zinc-800 dark:text-zinc-300 dark:ring-zinc-400/20",
  blue: "bg-sky-50 text-sky-700 ring-sky-600/20 dark:bg-sky-500/15 dark:text-sky-300 dark:ring-sky-400/30",
};

const DOTS: Record<Tone, string> = {
  green: "bg-emerald-500",
  amber: "bg-amber-500",
  red: "bg-rose-500",
  zinc: "bg-zinc-400",
  blue: "bg-sky-500",
};

export function Badge({
  tone = "zinc",
  children,
  title,
  dot,
}: {
  tone?: Tone;
  children: ReactNode;
  title?: string;
  /** Show a leading status dot (used for VM states). */
  dot?: boolean;
}) {
  return (
    <span
      title={title}
      className={`inline-flex items-center gap-1.5 rounded-full px-2 py-0.5 text-xs font-medium whitespace-nowrap ring-1 ring-inset ${TONES[tone]}`}
    >
      {dot && <span className={`h-1.5 w-1.5 rounded-full ${DOTS[tone]}`} />}
      {children}
    </span>
  );
}

const PARITY_TONE: Record<ParityStatus, Tone> = {
  native: "green",
  degraded: "amber",
  "needs-setup": "blue",
  impossible: "red",
  unverified: "zinc",
};

export function ParityBadge({ status }: { status: ParityStatus }) {
  return <Badge tone={PARITY_TONE[status]}>{status}</Badge>;
}

export function Button({
  children,
  onClick,
  disabled,
  variant = "default",
  title,
  type = "button",
}: {
  children: ReactNode;
  onClick?: () => void;
  disabled?: boolean;
  variant?: "default" | "ghost" | "danger";
  title?: string;
  type?: "button" | "submit";
}) {
  const base =
    "inline-flex items-center gap-1.5 rounded-md px-2.5 py-1 text-xs font-medium transition-colors disabled:cursor-not-allowed disabled:opacity-50";
  const v =
    variant === "ghost"
      ? "text-zinc-700 hover:bg-zinc-100 dark:text-zinc-300 dark:hover:bg-zinc-800"
      : variant === "danger"
        ? "bg-rose-600 text-white shadow-sm hover:bg-rose-500"
        : "bg-accent text-white shadow-sm shadow-sky-900/20 hover:bg-accent-strong";
  return (
    <button type={type} className={`${base} ${v}`} onClick={onClick} disabled={disabled} title={title}>
      {children}
    </button>
  );
}

export const inputCls =
  "rounded-md border border-zinc-300 bg-white px-2 py-1 text-sm shadow-sm transition-colors focus:border-sky-500 dark:border-zinc-700 dark:bg-zinc-950/60 disabled:opacity-50";

export function Field({ label, hint, children }: { label: string; hint?: ReactNode; children: ReactNode }) {
  return (
    <label className="flex flex-col gap-1 text-xs">
      <span className="font-medium text-zinc-600 dark:text-zinc-400">{label}</span>
      {children}
      {hint && <span className="text-zinc-500">{hint}</span>}
    </label>
  );
}

/** A friendly placeholder for lists with nothing in them yet. */
export function EmptyState({ icon, title, children }: { icon?: ReactNode; title: string; children?: ReactNode }) {
  return (
    <div className="flex flex-col items-center gap-2 rounded-xl border border-dashed border-zinc-300 px-6 py-10 text-center dark:border-zinc-700">
      {icon && (
        <div className="rounded-full bg-sky-50 p-3 text-sky-600 dark:bg-sky-500/10 dark:text-sky-300">{icon}</div>
      )}
      <div className="text-sm font-medium">{title}</div>
      {children && <div className="max-w-md text-xs text-zinc-500">{children}</div>}
    </div>
  );
}
