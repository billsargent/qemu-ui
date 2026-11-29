// Per-browser appearance: theme (system/light/dark) and accent preset.
// Stored in localStorage; applied before first paint by /theme-init.js
// (same keys and values). Components share one store, so the sidebar toggle
// and the System page's Appearance card stay in step.
import { useSyncExternalStore } from "react";

export type ThemePref = "system" | "light" | "dark";
export const ACCENTS = ["violet", "blue", "teal", "green", "amber", "rose", "slate"] as const;
export type Accent = (typeof ACCENTS)[number];

const THEME_KEY = "qemu-ui-theme";
const ACCENT_KEY = "qemu-ui-accent";

function read(key: string): string | null {
  try {
    return localStorage.getItem(key);
  } catch {
    return null;
  }
}

function write(key: string, value: string | null) {
  try {
    if (value === null) localStorage.removeItem(key);
    else localStorage.setItem(key, value);
  } catch {
    // Storage unavailable (private mode): the choice lasts for this page.
  }
}

const media = window.matchMedia("(prefers-color-scheme: dark)");

let theme: ThemePref = (() => {
  const t = read(THEME_KEY);
  return t === "light" || t === "dark" ? t : "system";
})();
let accent: Accent = (() => {
  const a = read(ACCENT_KEY);
  return (ACCENTS as readonly string[]).includes(a ?? "") ? (a as Accent) : "violet";
})();

const listeners = new Set<() => void>();
let snapshot = { theme, accent, dark: isDark() };

function isDark() {
  return theme === "dark" || (theme === "system" && media.matches);
}

function apply() {
  const root = document.documentElement;
  root.classList.toggle("dark", isDark());
  root.setAttribute("data-accent", accent);
  snapshot = { theme, accent, dark: isDark() };
  listeners.forEach((l) => l());
}

media.addEventListener("change", () => theme === "system" && apply());

export function setTheme(t: ThemePref) {
  theme = t;
  write(THEME_KEY, t === "system" ? null : t);
  apply();
}

export function setAccent(a: Accent) {
  accent = a;
  write(ACCENT_KEY, a === "violet" ? null : a);
  apply();
}

/** Flip between light and dark (the sidebar toggle). */
export function toggleDark() {
  setTheme(isDark() ? "light" : "dark");
}

export function useAppearance() {
  return useSyncExternalStore(
    (l) => {
      listeners.add(l);
      return () => listeners.delete(l);
    },
    () => snapshot,
  );
}
