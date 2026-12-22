import { getCurrentWindow } from "@tauri-apps/api/window";
import { useEffect, useState } from "react";

/** "system" follows macOS; the other two force a palette (see tokens.css). */
export type Theme = "system" | "light" | "dark";

const KEY = "muninn.theme";

function isTheme(v: unknown): v is Theme {
  return v === "system" || v === "light" || v === "dark";
}

/** A UI preference only, so it lives in localStorage (shared by every Muninn window), not in Rust. */
export function readTheme(): Theme {
  try {
    const v = localStorage.getItem(KEY);
    return isTheme(v) ? v : "system";
  } catch {
    return "system"; // storage unavailable: follow macOS
  }
}

export function applyTheme(theme: Theme): void {
  const root = document.documentElement;
  if (theme === "system") root.removeAttribute("data-theme");
  else root.setAttribute("data-theme", theme);
  // The native title bar (Meetings, Settings) does not read CSS; `null` follows the system.
  void getCurrentWindow()
    .setTheme(theme === "system" ? null : theme)
    .catch((e: unknown) => console.warn("window theme not set", e));
}

/** Apply the saved theme now and follow changes made in other windows. Call once per window. */
export function initTheme(): void {
  applyTheme(readTheme());
  window.addEventListener("storage", (e) => {
    if (e.key === KEY) applyTheme(readTheme());
  });
}

export function useTheme(): [Theme, (t: Theme) => void] {
  const [theme, setThemeState] = useState<Theme>(readTheme);

  useEffect(() => {
    const onStorage = (e: StorageEvent) => {
      if (e.key === KEY) setThemeState(readTheme());
    };
    window.addEventListener("storage", onStorage);
    return () => window.removeEventListener("storage", onStorage);
  }, []);

  const setTheme = (t: Theme) => {
    try {
      localStorage.setItem(KEY, t); // fires "storage" in the other windows
    } catch {
      // not saved: still applies to this window until it reloads
    }
    applyTheme(t);
    setThemeState(t);
  };

  return [theme, setTheme];
}
