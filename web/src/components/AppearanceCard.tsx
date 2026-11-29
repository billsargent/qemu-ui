import { Check, Monitor, Moon, Sun } from "lucide-react";
import { ACCENTS, type Accent, type ThemePref, setAccent, setTheme, useAppearance } from "../appearance";
import { Badge, Button, Card } from "./ui";

/** Swatch colours (the preset's 500), for the picker only. */
const SWATCH: Record<Accent, string> = {
  violet: "#7552ee",
  blue: "#2563eb",
  teal: "#0f766e",
  green: "#15803d",
  amber: "#b45309",
  rose: "#e11d48",
  slate: "#475569",
};

const THEMES: { value: ThemePref; label: string; icon: typeof Sun }[] = [
  { value: "system", label: "System", icon: Monitor },
  { value: "light", label: "Light", icon: Sun },
  { value: "dark", label: "Dark", icon: Moon },
];

/** Theme and accent colour, per browser. */
export function AppearanceCard() {
  const { theme, accent } = useAppearance();
  return (
    <Card title="Appearance">
      <div className="grid gap-6 md:grid-cols-[1fr_1fr_minmax(14rem,auto)]">
        <div className="space-y-2">
          <div className="text-xs font-medium text-zinc-600 dark:text-zinc-400">Theme</div>
          <div role="radiogroup" aria-label="Theme" className="inline-flex rounded-lg border border-zinc-300 p-0.5 dark:border-zinc-700">
            {THEMES.map((t) => (
              <button
                key={t.value}
                type="button"
                role="radio"
                aria-checked={theme === t.value}
                onClick={() => setTheme(t.value)}
                className={`inline-flex h-7 items-center gap-1.5 rounded-md px-3 text-xs font-medium transition-colors ${
                  theme === t.value
                    ? "bg-sky-500/15 text-sky-700 ring-1 ring-inset ring-sky-500/30 dark:text-sky-200"
                    : "text-zinc-600 hover:bg-zinc-100 dark:text-zinc-400 dark:hover:bg-zinc-800"
                }`}
              >
                <t.icon size={13} />
                {t.label}
              </button>
            ))}
          </div>
          <p className="text-xs text-zinc-500">System follows your operating system's light or dark setting.</p>
        </div>

        <div className="space-y-2">
          <div className="text-xs font-medium text-zinc-600 dark:text-zinc-400">Accent colour</div>
          <div role="radiogroup" aria-label="Accent colour" className="flex flex-wrap gap-2">
            {ACCENTS.map((a) => (
              <button
                key={a}
                type="button"
                role="radio"
                aria-checked={accent === a}
                aria-label={a}
                title={a}
                onClick={() => setAccent(a)}
                style={{ backgroundColor: SWATCH[a] }}
                className={`grid h-8 w-8 place-items-center rounded-full text-white shadow-sm transition-transform hover:scale-110 ${
                  accent === a ? "ring-2 ring-zinc-900 ring-offset-2 ring-offset-white dark:ring-white dark:ring-offset-zinc-900" : ""
                }`}
              >
                {accent === a && <Check size={15} strokeWidth={3} />}
              </button>
            ))}
          </div>
          <p className="text-xs text-zinc-500">Saved in this browser only.</p>
        </div>

        <div className="space-y-2">
          <div className="text-xs font-medium text-zinc-600 dark:text-zinc-400">Preview</div>
          <div className="space-y-3 rounded-lg border border-zinc-200 p-3 dark:border-zinc-800">
            <div className="flex flex-wrap items-center gap-2">
              <Button icon={null}>Primary</Button>
              <Button variant="secondary" icon={null}>
                Secondary
              </Button>
            </div>
            <div className="flex flex-wrap items-center gap-2 text-xs">
              <Badge tone="blue">accent badge</Badge>
              <a className="text-sky-700 underline dark:text-sky-300" href="#/system">
                a link
              </a>
            </div>
          </div>
        </div>
      </div>
    </Card>
  );
}
