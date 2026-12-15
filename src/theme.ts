import { api } from "./api";
import type { ThemeMode } from "./types";

const STORAGE_KEY = "envguard_theme_mode";
const LAST_SYSTEM_DARK_KEY = "envguard_last_system_dark";

export function normalizeThemeMode(raw: string | undefined | null): ThemeMode {
  if (raw === "light" || raw === "dark" || raw === "system") return raw;
  return "system";
}

export function getStoredThemeMode(): ThemeMode {
  try {
    return normalizeThemeMode(window.localStorage.getItem(STORAGE_KEY));
  } catch {
    return "system";
  }
}

function getStoredSystemDark(): boolean | undefined {
  try {
    const raw = window.localStorage.getItem(LAST_SYSTEM_DARK_KEY);
    if (raw === "1") return true;
    if (raw === "0") return false;
  } catch {
    // Ignore storage read errors
  }
  return undefined;
}

export function resolveIsDark(mode: ThemeMode, systemDark?: boolean): boolean {
  if (mode === "dark") return true;
  if (mode === "light") return false;
  if (typeof systemDark === "boolean") return systemDark;
  const cached = getStoredSystemDark();
  if (typeof cached === "boolean") return cached;
  return (
    typeof window !== "undefined" &&
    window.matchMedia("(prefers-color-scheme: dark)").matches
  );
}

let lastSyncedKey: string | null = null;

export function applyThemeMode(
  mode: ThemeMode,
  options: {
    systemDark?: boolean;
    persistStorage?: boolean;
    syncNative?: boolean;
    forceSync?: boolean;
  } = {}
): boolean {
  const {
    systemDark,
    persistStorage = true,
    syncNative = true,
    forceSync = false,
  } = options;
  const isDark = resolveIsDark(mode, systemDark);
  const followSystem = mode === "system";
  const root = document.documentElement;
  root.classList.toggle("dark", isDark);
  root.dataset.theme = isDark ? "dark" : "light";

  if (typeof systemDark === "boolean") {
    try {
      window.localStorage.setItem(LAST_SYSTEM_DARK_KEY, systemDark ? "1" : "0");
    } catch {
      // Ignore storage write errors
    }
  }

  if (persistStorage) {
    try {
      window.localStorage.setItem(STORAGE_KEY, mode);
    } catch {
      // Ignore storage write errors
    }
  }

  const syncKey = `${isDark ? "1" : "0"}:${followSystem ? "1" : "0"}`;
  if (syncNative && (forceSync || lastSyncedKey !== syncKey)) {
    lastSyncedKey = syncKey;
    void api.syncWindowTheme(isDark, followSystem).catch(() => {
      // Non-fatal in pure browser preview
    });
  }

  return isDark;
}
