import type { ReactNode } from "react";
import {
  Camera, Check, Circle, Copy, Download, Eraser, Eye, Keyboard, LogOut, Maximize, Monitor, Pause, Pencil, Play,
  Plus, Power, RefreshCw, RotateCcw, Save, Square, Trash2, Undo2, Upload, X, Zap, type LucideIcon,
} from "lucide-react";
import type { ParityStatus } from "../api/generated/ParityStatus";

export function Card({ title, actions, children }: { title: string; actions?: ReactNode; children: ReactNode }) {
  return (
    <section className="overflow-hidden rounded-xl border border-zinc-200 bg-gradient-to-b from-white to-zinc-50/60 shadow-card dark:border-zinc-800 dark:from-zinc-900 dark:to-zinc-900/70">
      <header className="flex items-center justify-between border-b border-zinc-200 relative bg-gradient-to-r from-sky-500/[0.07] via-transparent to-transparent px-4 py-2.5 dark:border-zinc-800 dark:from-sky-500/10">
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

/**
 * Icons for common action labels, so every button with that label gets the
 * same icon without each call site importing one. Checked by prefix, so
 * "Starting…" matches "Start".
 */
const LABEL_ICONS: [string, LucideIcon][] = [
  ["Force stop", Zap],
  ["Shut down", Power],
  ["Suspend", Save],
  ["Pause", Pause],
  ["Resum", Play],
  ["Start", Play],
  ["Reset", RotateCcw],
  ["Console", Monitor],
  ["Copy", Copy],
  ["Edit", Pencil],
  ["Delete", Trash2],
  ["Remove", Trash2],
  ["Discard", Eraser],
  ["Log out", LogOut],
  ["Rescan", RefreshCw],
  ["Refresh", RefreshCw],
  ["Revert", Undo2],
  ["Screenshot", Camera],
  ["Record", Circle],
  ["Stop recording", Square],
  ["Fullscreen", Maximize],
  ["Ctrl+Alt", Keyboard],
  ["Download", Download],
  ["Export", Download],
  ["Import", Upload],
  ["Upload", Upload],
  ["Save", Check],
  ["Apply", Check],
  ["Check with QEMU", Check],
  ["Cancel", X],
  ["Close", X],
  ["Watch", Eye],
  ["Create", Plus],
  ["Add", Plus],
  ["New", Plus],
];

/** Labels whose action is destructive; shown in the danger style. */
const DANGER = ["Force stop", "Delete", "Remove", "Discard"];

function labelOf(children: ReactNode): string | null {
  if (typeof children === "string") return children;
  if (Array.isArray(children) && children.every((c) => typeof c === "string")) return children.join("");
  return null;
}

export type ButtonVariant = "default" | "ghost" | "secondary" | "danger";

export function Button({
  children,
  onClick,
  disabled,
  variant = "default",
  title,
  type = "button",
  icon,
  iconOnly,
}: {
  children: ReactNode;
  onClick?: () => void;
  disabled?: boolean;
  /** default: accent; secondary: accent tint; ghost: outline; danger: red. */
  variant?: ButtonVariant;
  title?: string;
  type?: "button" | "submit";
  /** Override the icon picked from the label; `null` for none. */
  icon?: LucideIcon | null;
  /** Show only the icon; the label becomes the tooltip and accessible name. */
  iconOnly?: boolean;
}) {
  const label = labelOf(children);
  const Icon =
    icon === null ? null : (icon ?? (label ? LABEL_ICONS.find(([k]) => label.startsWith(k))?.[1] : undefined));
  const danger = variant === "danger" || (variant === "ghost" && !!label && DANGER.some((d) => label.startsWith(d)));
  const base =
    "inline-flex h-7 items-center gap-1.5 rounded-md px-2.5 text-xs font-medium whitespace-nowrap transition-all " +
    "disabled:cursor-not-allowed disabled:shadow-none";
  const v = danger
    ? variant === "danger"
      ? "bg-rose-600 text-white shadow-sm hover:bg-rose-500 disabled:bg-zinc-200 disabled:text-zinc-500 dark:disabled:bg-zinc-800"
      : "border border-rose-300 bg-white text-rose-700 hover:border-rose-400 hover:bg-rose-50 disabled:opacity-50 dark:border-rose-500/40 dark:bg-rose-500/5 dark:text-rose-300 dark:hover:bg-rose-500/15"
    : variant === "ghost"
      ? "border border-zinc-300 bg-white text-zinc-700 shadow-sm hover:border-zinc-400 hover:bg-zinc-50 disabled:opacity-50 dark:border-zinc-700 dark:bg-zinc-800/60 dark:text-zinc-200 dark:hover:border-zinc-600 dark:hover:bg-zinc-800"
      : variant === "secondary"
        ? "border border-sky-300 bg-sky-50 text-sky-700 hover:bg-sky-100 disabled:opacity-50 dark:border-sky-500/40 dark:bg-sky-500/15 dark:text-sky-200 dark:hover:bg-sky-500/25"
        : "bg-gradient-to-b from-sky-500 to-sky-600 text-white shadow-sm shadow-sky-900/25 hover:from-sky-400 hover:to-sky-600 " +
          "disabled:from-zinc-200 disabled:to-zinc-200 disabled:text-zinc-500 dark:disabled:from-zinc-800 dark:disabled:to-zinc-800 dark:disabled:text-zinc-400";
  const compact = iconOnly && !!Icon;
  return (
    <button
      type={type}
      className={`${base} ${v} ${compact ? "w-7 justify-center px-0" : ""}`}
      onClick={onClick}
      disabled={disabled}
      title={compact ? (title ? `${label ?? ""}: ${title}` : (label ?? undefined)) : title}
      aria-label={compact ? (label ?? undefined) : undefined}
    >
      {Icon && <Icon size={13} strokeWidth={2.2} className="shrink-0" />}
      {!compact && children}
    </button>
  );
}

/** A row of related buttons. */
export function ButtonGroup({ children }: { children: ReactNode }) {
  return <div className="flex flex-wrap items-center gap-1.5">{children}</div>;
}

/** A small stat tile for summary rows. */
export function StatTile({ icon: Icon, label, value, tone = "zinc" }: { icon: LucideIcon; label: string; value: ReactNode; tone?: Tone }) {
  return (
    <div className="flex items-center gap-3 rounded-xl border border-zinc-200 bg-white px-4 py-3 shadow-card dark:border-zinc-800 dark:bg-zinc-900/80">
      <div className={`grid h-9 w-9 place-items-center rounded-lg ring-1 ring-inset ${TONES[tone]}`}>
        <Icon size={18} />
      </div>
      <div className="min-w-0">
        <div className="text-xs font-medium text-zinc-500 dark:text-zinc-400">{label}</div>
        <div className="truncate text-lg font-semibold tracking-tight">{value}</div>
      </div>
    </div>
  );
}

/** Page title with an icon. */
export function PageHeader({ icon: Icon, title, children }: { icon: LucideIcon; title: ReactNode; children?: ReactNode }) {
  return (
    <div className="flex flex-wrap items-center gap-3">
      <span className="grid h-9 w-9 place-items-center rounded-lg bg-sky-500/15 text-sky-600 ring-1 ring-inset ring-sky-500/25 dark:text-sky-300">
        <Icon size={18} />
      </span>
      <h1 className="text-2xl font-semibold tracking-tight">{title}</h1>
      {children}
    </div>
  );
}

export const inputCls =
  "min-h-8 rounded-md border border-zinc-300 bg-zinc-50 px-2.5 py-1 text-sm shadow-inner shadow-zinc-900/[0.03] transition-colors " +
  "hover:border-zinc-400 focus:border-sky-500 focus:bg-white dark:border-zinc-700 dark:bg-zinc-950/70 dark:hover:border-zinc-600 dark:focus:bg-zinc-950 " +
  "disabled:cursor-not-allowed disabled:opacity-60";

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
