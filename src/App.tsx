import { useCallback, useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import {
  AlertTriangle,
  Check,
  Copy,
  Database,
  FolderOpen,
  Lock,
  RefreshCw,
  ShieldAlert,
  ShieldCheck,
  Sparkles,
} from "lucide-react";
import { api } from "./api";
import { AlertQuickControl } from "./components/AlertQuickControl";
import { BackupDrawer } from "./components/BackupDrawer";
import { ConfirmModal, type ConfirmModalData } from "./components/ConfirmModal";
import { FlyoutView } from "./components/FlyoutView";
import { SettingsDrawer } from "./components/SettingsDrawer";
import { TitleBar } from "./components/TitleBar";
import { UpdateModal } from "./components/UpdateModal";
import { applyThemeMode, normalizeThemeMode } from "./theme";
import type {
  BackupItem,
  EnvSnapshot,
  ThemeMode,
  ToastPayload,
  UpdateInfo,
  UpdateProgressPayload,
  WindowMode,
} from "./types";

function truncateMiddle(text: string, maxLen = 50): string {
  if (text.length <= maxLen) return text;
  const keep = Math.floor((maxLen - 1) / 2);
  return `${text.slice(0, keep)}…${text.slice(text.length - keep)}`;
}

export function App() {
  const [snapshot, setSnapshot] = useState<EnvSnapshot | null>(null);
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [backupsOpen, setBackupsOpen] = useState(false);
  const [confirmData, setConfirmData] = useState<ConfirmModalData | null>(null);
  const [confirmSubmitting, setConfirmSubmitting] = useState(false);
  const [confirmError, setConfirmError] = useState("");
  const [shakeKey, setShakeKey] = useState(0);
  const [copied, setCopied] = useState(false);
  const [toast, setToast] = useState<ToastPayload | null>(null);
  const [updateInfo, setUpdateInfo] = useState<UpdateInfo | null>(null);
  const [updateModalOpen, setUpdateModalOpen] = useState(false);
  const [checkingUpdate, setCheckingUpdate] = useState(false);
  const [installingUpdate, setInstallingUpdate] = useState(false);
  const [updateProgress, setUpdateProgress] =
    useState<UpdateProgressPayload | null>(null);
  const [updateError, setUpdateError] = useState("");
  const [pageHidden, setPageHidden] = useState(() => document.hidden);
  const [themePreview, setThemePreview] = useState<ThemeMode | null>(null);
  const [isDarkTheme, setIsDarkTheme] = useState(() =>
    document.documentElement.classList.contains("dark")
  );
  const toastTimer = useRef<number | null>(null);
  const prevWindowModeRef = useRef<WindowMode | null>(null);
  const installingUpdateRef = useRef(false);
  installingUpdateRef.current = installingUpdate;
  const updateInfoRef = useRef<UpdateInfo | null>(null);
  updateInfoRef.current = updateInfo;

  const showToast = useCallback(
    (text: string, kind: ToastPayload["kind"] = "info") => {
      setToast({ text, kind });
      if (toastTimer.current) {
        window.clearTimeout(toastTimer.current);
      }
      toastTimer.current = window.setTimeout(() => {
        setToast(null);
        toastTimer.current = null;
      }, 4500);
    },
    []
  );

  useEffect(() => {
    let disposed = false;

    const bootstrap = async () => {
      try {
        const initial = await api.getInitialState();
        if (disposed) return;
        const dark = applyThemeMode(normalizeThemeMode(initial.theme_mode), {
          systemDark: initial.system_dark,
          persistStorage: true,
          syncNative: true,
        });
        setIsDarkTheme(dark);
        setSnapshot(initial);
        if (!initial.initialized) {
          setSettingsOpen(true);
        }
        try {
          const cachedUpdate = await api.getPendingUpdate();
          if (!disposed && cachedUpdate?.available) {
            setUpdateInfo(cachedUpdate);
          }
        } catch {
          // Ignore startup cache read errors
        }
      } finally {
        if (!disposed) {
          // Hand off first-frame reveal to backend lifecycle lock (eliminates white flash & race)
          requestAnimationFrame(() => {
            void api.frontendReady();
          });
        }
      }
    };

    void bootstrap();

    const unlistenState = listen<EnvSnapshot>("env-state-changed", (event) => {
      setSnapshot(event.payload);
    });
    const unlistenToast = listen<ToastPayload>("toast-message", (event) => {
      showToast(event.payload.text, event.payload.kind);
    });
    const unlistenUpdate = listen<UpdateInfo>("update-available", (event) => {
      if (event.payload.available) {
        updateInfoRef.current = event.payload;
        setUpdateInfo(event.payload);
      } else {
        updateInfoRef.current = null;
        setUpdateInfo(null);
        setUpdateModalOpen(false);
      }
    });
    const unlistenUpdateProgress = listen<UpdateProgressPayload>(
      "update-progress",
      (event) => {
        setUpdateProgress(event.payload);
      }
    );

    const onVisibilityChange = () => {
      setPageHidden(document.hidden);
    };
    document.addEventListener("visibilitychange", onVisibilityChange);

    return () => {
      disposed = true;
      if (toastTimer.current) {
        window.clearTimeout(toastTimer.current);
      }
      document.removeEventListener("visibilitychange", onVisibilityChange);
      void unlistenState.then((fn) => fn());
      void unlistenToast.then((fn) => fn());
      void unlistenUpdate.then((fn) => fn());
      void unlistenUpdateProgress.then((fn) => fn());
    };
  }, [showToast]);

  // Clear Dashboard transient overlays when transitioning from Dashboard into Flyout
  useEffect(() => {
    const mode = snapshot?.window_mode ?? null;
    if (prevWindowModeRef.current === "dashboard" && mode === "flyout") {
      setConfirmData(null);
      setBackupsOpen(false);
      if (!installingUpdateRef.current) {
        setUpdateModalOpen(false);
      }
      setThemePreview(null);
      if (snapshot?.initialized) {
        setSettingsOpen(false);
      }
    }
    prevWindowModeRef.current = mode;
  }, [snapshot?.window_mode, snapshot?.initialized]);

  // Synchronize effective Light/Dark theme with config + authoritative Windows system theme
  const effectiveThemeMode: ThemeMode =
    themePreview ?? normalizeThemeMode(snapshot?.theme_mode);
  const authoritativeSystemDark = snapshot?.system_dark;
  const snapshotReady = snapshot !== null;

  useEffect(() => {
    if (!snapshotReady) return;
    const dark = applyThemeMode(effectiveThemeMode, {
      systemDark: authoritativeSystemDark,
      persistStorage: themePreview === null,
      syncNative: true,
      // Re-sync native window when OS theme flips during an active SettingsDrawer preview
      forceSync: themePreview !== null,
    });
    setIsDarkTheme(dark);
  }, [snapshotReady, effectiveThemeMode, authoritativeSystemDark, themePreview]);

  const handleManualCheckUpdate = async () => {
    if (checkingUpdate) return;
    setCheckingUpdate(true);
    setUpdateError("");
    try {
      const info = await api.checkUpdate();
      if (info.available && info.latest_version) {
        setUpdateInfo(info);
        setUpdateProgress(null);
        setUpdateModalOpen(true);
      } else {
        setUpdateInfo(null);
        showToast(`当前已是最新版本 (v${info.current_version})`, "success");
      }
    } catch (err) {
      showToast(String(err), "warning");
    } finally {
      setCheckingUpdate(false);
    }
  };

  const handleInstallUpdate = async () => {
    if (installingUpdate) return;
    setInstallingUpdate(true);
    setUpdateError("");
    setUpdateProgress({
      downloaded: 0,
      total: null,
      percent: 0,
      phase: "downloading",
    });
    try {
      await api.installUpdate();
    } catch (err) {
      const msg = String(err);
      setUpdateError(msg);
      setInstallingUpdate(false);
      if (!updateInfoRef.current?.available) {
        showToast(msg, "info");
      }
    }
  };

  const handleSwitchClick = async (kind: "dev" | "prod") => {
    if (!snapshot || snapshot.busy || snapshot.level === "error") return;
    try {
      const prep = await api.prepareSwitch(kind);
      if (prep.already_current) {
        showToast("已是该环境", "info");
        return;
      }
      if (prep.missing_password_config) {
        showToast(prep.message || "请先在设置中配置生产切换密码", "warning");
        setSettingsOpen(true);
        return;
      }
      if (!prep.ok) {
        showToast(prep.message || "无法切换环境", "error");
        return;
      }

      if (prep.needs_password && prep.preview) {
        setConfirmError("");
        setShakeKey(0);
        setConfirmData({
          mode: "switch",
          title: "切换到生产环境",
          subtitle: `${prep.preview.project_name} · 高危操作需密码验证`,
          currentDb: prep.preview.current_value,
          targetDb: prep.preview.target_value,
          snapshotHash: prep.snapshot_hash,
          targetKind: "prod",
        });
        return;
      }

      const res = await api.executeSwitch("dev", null, prep.snapshot_hash);
      if (!res.ok) {
        showToast(`切换失败：${res.message}`, "error");
      }
    } catch (err) {
      showToast(`切换失败：${String(err)}`, "error");
    }
  };

  const handleRequestRollback = async (item: BackupItem) => {
    try {
      const prep = await api.prepareRollback(item.filename);
      if (prep.already_same) {
        showToast("当前 .env 已与该备份一致", "info");
        return;
      }
      if (prep.missing_password_config) {
        showToast(prep.message, "warning");
        setBackupsOpen(false);
        setSettingsOpen(true);
        return;
      }
      if (!prep.ok) {
        showToast(prep.message || "无法回滚", "error");
        return;
      }

      if (prep.needs_password) {
        setConfirmError("");
        setShakeKey(0);
        setConfirmData({
          mode: "rollback",
          title: "回滚至生产环境备份",
          subtitle: item.note
            ? `${item.note} · ${item.created_at}`
            : `备份快照 ${item.created_at}`,
          currentDb: prep.current_db,
          targetDb: prep.target_db,
          snapshotHash: prep.snapshot_hash,
          rollbackFilename: item.filename,
        });
        return;
      }

      const res = await api.executeRollback(
        item.filename,
        null,
        prep.snapshot_hash
      );
      if (res.ok) {
        setBackupsOpen(false);
      } else {
        showToast(res.message || "回滚失败", "error");
      }
    } catch (err) {
      showToast(`回滚失败：${String(err)}`, "error");
    }
  };

  const handleConfirmSubmit = async (password: string) => {
    if (!confirmData) return;
    setConfirmSubmitting(true);
    setConfirmError("");
    try {
      if (confirmData.mode === "switch") {
        const res = await api.executeSwitch(
          "prod",
          password,
          confirmData.snapshotHash
        );
        if (res.ok) {
          setConfirmData(null);
        } else if (res.invalid_password) {
          setConfirmError(res.message || "密码错误");
          setShakeKey((k) => k + 1);
        } else {
          setConfirmData(null);
          showToast(`切换失败：${res.message}`, "error");
        }
      } else if (confirmData.rollbackFilename) {
        const res = await api.executeRollback(
          confirmData.rollbackFilename,
          password,
          confirmData.snapshotHash
        );
        if (res.ok) {
          setConfirmData(null);
          setBackupsOpen(false);
        } else if (res.invalid_password) {
          setConfirmError(res.message || "密码错误");
          setShakeKey((k) => k + 1);
        } else {
          setConfirmData(null);
          showToast(`回滚失败：${res.message}`, "error");
        }
      }
    } catch (err) {
      setConfirmError(String(err));
      setShakeKey((k) => k + 1);
    } finally {
      setConfirmSubmitting(false);
    }
  };

  const handleCopyDb = async () => {
    if (!snapshot?.db_value) return;
    try {
      await navigator.clipboard.writeText(snapshot.db_value);
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1600);
    } catch {
      showToast("复制失败", "error");
    }
  };

  if (!snapshot) {
    return <div className="w-full h-full bg-canvas" />;
  }

  const animationsPaused = pageHidden || !snapshot.main_visible;

  // Compact Taskbar Flyout View (Single-WebView2 Dual-Mode)
  if (snapshot.window_mode === "flyout") {
    return (
      <div
        className={`w-full h-full ${animationsPaused ? "animations-paused" : ""}`}
      >
        <FlyoutView
          snapshot={snapshot}
          toast={toast}
          updateVersion={
            updateInfo?.available ? updateInfo.latest_version : null
          }
          onSnapshotUpdated={setSnapshot}
          onShowToast={showToast}
          onOpenUpdateInDashboard={() => {
            setUpdateError("");
            if (!installingUpdate) {
              setUpdateProgress(null);
            }
            setUpdateModalOpen(true);
            void api.showDashboard();
          }}
          onExpandDashboard={() => void api.showDashboard()}
          onOpenSettingsInDashboard={() => {
            setSettingsOpen(true);
            void api.showDashboard();
          }}
          onOpenBackupsInDashboard={() => {
            setBackupsOpen(true);
            void api.showDashboard();
          }}
        />
      </div>
    );
  }

  const isProd = snapshot.level === "prod";
  const isDev = snapshot.level === "dev";
  const isError = snapshot.level === "error";
  const canSwitch = snapshot.initialized && !snapshot.busy && !isError;
  const updateModalVisible =
    updateModalOpen &&
    Boolean(updateInfo?.available && updateInfo.latest_version);

  const ambientBg = isDarkTheme
    ? isProd
      ? "radial-gradient(ellipse 90% 52% at 50% 0%, rgba(244, 63, 94, 0.22), transparent 72%)"
      : isDev
        ? "radial-gradient(ellipse 90% 52% at 50% 0%, rgba(16, 185, 129, 0.14), transparent 72%)"
        : snapshot.level === "unknown"
          ? "radial-gradient(ellipse 90% 52% at 50% 0%, rgba(245, 158, 11, 0.15), transparent 72%)"
          : "radial-gradient(ellipse 90% 52% at 50% 0%, rgba(148, 163, 184, 0.12), transparent 72%)"
    : isProd
      ? "radial-gradient(ellipse 90% 52% at 50% 0%, rgba(244, 63, 94, 0.12), transparent 72%)"
      : isDev
        ? "radial-gradient(ellipse 90% 52% at 50% 0%, rgba(16, 185, 129, 0.08), transparent 72%)"
        : snapshot.level === "unknown"
          ? "radial-gradient(ellipse 90% 52% at 50% 0%, rgba(245, 158, 11, 0.10), transparent 72%)"
          : "radial-gradient(ellipse 90% 52% at 50% 0%, rgba(148, 163, 184, 0.10), transparent 72%)";

  const rootBg = isProd ? "bg-canvas-prod" : "bg-canvas";
  const hostWarn = snapshot.risk_warnings.some((r) => r.includes("DB_HOST"));
  const envWarn = snapshot.risk_warnings.some((r) => r.includes("APP_ENV"));
  const debugWarn = snapshot.risk_warnings.some((r) => r.includes("APP_DEBUG"));
  const hostValue = snapshot.meta.db_host
    ? `${snapshot.meta.db_host}${snapshot.meta.db_port ? `:${snapshot.meta.db_port}` : ""}`
    : "—";

  return (
    <div
      className={`relative w-full h-full flex flex-col ${rootBg} text-ink overflow-hidden transition-colors duration-200 ${
        animationsPaused ? "animations-paused" : ""
      }`}
      style={{ backgroundImage: ambientBg }}
    >
      {/* Refined Top Hazard Accent in Production (absolute overlay so toggling never shifts layout) */}
      {isProd && (
        <div
          aria-hidden="true"
          className="pointer-events-none absolute top-0 left-0 right-0 z-20 h-[3px] hazard-stripe"
        />
      )}

      {/* Minimalist Frameless TitleBar */}
      <TitleBar
        level={snapshot.level}
        projectName={snapshot.project_name}
        topmost={snapshot.topmost}
        closeAction={snapshot.close_action}
        backupCount={snapshot.backup_count}
        busy={snapshot.busy}
        initialized={snapshot.initialized}
        updateVersion={
          updateInfo?.available ? updateInfo.latest_version : null
        }
        onOpenUpdate={() => {
          setUpdateError("");
          if (!installingUpdate) {
            setUpdateProgress(null);
          }
          setUpdateModalOpen(true);
        }}
        onToggleTopmost={() => void api.toggleTopmost()}
        onOpenBackups={() => setBackupsOpen(true)}
        onOpenSettings={() => setSettingsOpen(true)}
        onHideToTaskbar={() => void api.hideToTaskbar()}
        onClose={() => void api.handleCloseButton()}
      />

      {/* Main Bento Dashboard */}
      <main className="flex-1 flex flex-col p-3.5 gap-2.5 min-h-0">
        {/* Bento 1: Hero Status & Recessed Dual-DB Switcher */}
        <section
          className={`rounded-[14px] p-4 border transition-[background-color,border-color,box-shadow] duration-200 space-y-3.5 shrink-0 ${
            isProd
              ? "bg-surface-prod border-rose-500/40 dark:border-rose-500/50 prod-card-pulse"
              : "bg-surface border-transparent shadow-card dark:border-hairline"
          }`}
        >
          {/* Header Row */}
          <div className="flex items-start justify-between gap-3">
            <div className="min-w-0 flex-1">
              <div className="flex items-center gap-2">
                {isProd ? (
                  <ShieldAlert className="w-5 h-5 text-rose-600 dark:text-rose-400 shrink-0" />
                ) : isDev ? (
                  <ShieldCheck className="w-5 h-5 text-emerald-600 dark:text-emerald-400 shrink-0" />
                ) : (
                  <AlertTriangle className="w-5 h-5 text-amber-500 dark:text-amber-400 shrink-0" />
                )}
                <h1
                  className={`text-[22px] font-bold tracking-tight leading-tight ${
                    isProd
                      ? "text-rose-600 dark:text-rose-400"
                      : isDev
                        ? "text-ink"
                        : snapshot.level === "unknown"
                          ? "text-amber-700 dark:text-amber-300"
                          : "text-ink-secondary"
                  }`}
                >
                  {snapshot.badge}
                </h1>
              </div>

              <p className="mt-1.5 text-[12px] text-ink-muted flex flex-wrap items-center gap-x-1.5 gap-y-1">
                <span className="whitespace-nowrap">
                  监听 {snapshot.env_field}
                </span>
                <span aria-hidden="true">·</span>
                <span className="whitespace-nowrap tabular-nums">
                  {snapshot.watch_mode === "notify"
                    ? "实时文件监听"
                    : `每 ${snapshot.poll_ms}ms 轮询`}
                </span>
                {snapshot.is_wsl && (
                  <span className="whitespace-nowrap px-1.5 py-0.5 rounded-md bg-sky-500/10 text-sky-700 border border-sky-500/25 dark:bg-sky-500/15 dark:text-sky-300 dark:border-sky-400/25 text-[11px] leading-none">
                    WSL{snapshot.wsl_distro ? ` · ${snapshot.wsl_distro}` : ""}
                  </span>
                )}
              </p>
            </div>

            <AlertQuickControl
              snapshot={snapshot}
              disabled={snapshot.busy}
              popoverDisabled={
                settingsOpen ||
                backupsOpen ||
                updateModalVisible ||
                Boolean(confirmData)
              }
              onSnapshotUpdated={setSnapshot}
              onError={(msg) => showToast(msg, "error")}
            />
          </div>

          {/* Recessed Dual-DB Segmented Switcher (concentric 12px outer / 8px inner) */}
          <div
            className={`rounded-xl p-1 border grid grid-cols-2 gap-1 ${
              isProd
                ? "bg-recessed-prod border-rose-500/15 dark:border-hairline"
                : "bg-recessed border-hairline"
            }`}
          >
            <button
              type="button"
              disabled={!canSwitch}
              onClick={() => void handleSwitchClick("dev")}
              className={`rounded-lg px-3 py-2.5 text-left transition-[background-color,border-color,color,box-shadow] duration-150 cursor-pointer disabled:opacity-40 disabled:cursor-not-allowed ${
                isDev
                  ? "bg-surface border border-emerald-500/40 shadow-control dark:bg-emerald-500/16 dark:border-emerald-400/45 dark:shadow-[0_6px_18px_-8px_rgba(16,185,129,0.5),inset_0_1px_0_rgba(52,211,153,0.2)]"
                  : "bg-transparent border border-transparent hover:bg-surface/70 dark:hover:bg-hover"
              }`}
            >
              <div className="flex items-center justify-between gap-1.5">
                <span
                  className={`text-[14px] font-semibold ${
                    isDev
                      ? "text-emerald-700 dark:text-emerald-300"
                      : "text-ink-secondary"
                  }`}
                >
                  开发环境
                </span>
                <span
                  className={`w-2 h-2 rounded-full transition-opacity duration-150 ${
                    isDev
                      ? "bg-emerald-500 dark:bg-emerald-400 shadow-[0_0_8px_rgba(16,185,129,0.7)] opacity-100"
                      : "bg-ink-subtle/40 opacity-40"
                  }`}
                />
              </div>
              <div
                title={snapshot.dev_db}
                className={`mt-1 font-mono-code text-[12px] truncate ${
                  isDev
                    ? "text-emerald-700/85 dark:text-emerald-200/90"
                    : "text-ink-subtle"
                }`}
              >
                {snapshot.dev_db || "未配置开发库"}
              </div>
            </button>

            <button
              type="button"
              disabled={!canSwitch}
              onClick={() => void handleSwitchClick("prod")}
              className={`rounded-lg px-3 py-2.5 text-left transition-[background-color,border-color,color,box-shadow] duration-150 cursor-pointer disabled:opacity-40 disabled:cursor-not-allowed ${
                isProd
                  ? "bg-gradient-to-br from-rose-500 to-rose-600 border border-rose-600/85 shadow-[0_6px_18px_-6px_rgba(225,29,72,0.48)] dark:from-rose-500/24 dark:to-rose-500/18 dark:border-rose-400/50 dark:shadow-[0_6px_20px_-8px_rgba(244,63,94,0.58),inset_0_1px_0_rgba(251,113,133,0.22)]"
                  : "bg-transparent border border-transparent hover:bg-rose-500/[0.08] dark:hover:bg-rose-500/10"
              }`}
            >
              <div className="flex items-center justify-between gap-1.5">
                <span
                  className={`text-[14px] font-semibold flex items-center gap-1.5 ${
                    isProd
                      ? "text-white dark:text-rose-300"
                      : "text-ink-secondary"
                  }`}
                >
                  <Lock className="w-3.5 h-3.5 opacity-85" />
                  <span>生产环境</span>
                </span>
                <span
                  className={`w-2 h-2 rounded-full transition-opacity duration-150 ${
                    isProd
                      ? "bg-white dark:bg-rose-400 shadow-[0_0_8px_rgba(255,255,255,0.85)] dark:shadow-[0_0_8px_rgba(244,63,94,0.9)] opacity-100"
                      : "bg-ink-subtle/40 opacity-40"
                  }`}
                />
              </div>
              <div
                title={snapshot.prod_db}
                className={`mt-1 font-mono-code text-[12px] truncate ${
                  isProd
                    ? "text-rose-100 dark:text-rose-200/90"
                    : "text-ink-subtle"
                }`}
              >
                {snapshot.prod_db || "未配置生产库"}
              </div>
            </button>
          </div>
        </section>

        {/* Bento 2: Active Database & Runtime Context Metrics */}
        <section
          className={`rounded-[14px] p-3.5 border space-y-2.5 shrink-0 ${
            isProd
              ? "bg-surface-prod border-rose-500/22 shadow-card"
              : "bg-surface border-transparent shadow-card dark:border-hairline"
          }`}
        >
          {/* Active DB Row */}
          <div className="rounded-lg bg-recessed border border-hairline px-3 py-2.5 flex items-center justify-between gap-2">
            <div className="flex items-center gap-2 min-w-0">
              <Database
                className={`w-4 h-4 shrink-0 ${
                  isProd
                    ? "text-rose-500 dark:text-rose-400/80"
                    : isDev
                      ? "text-emerald-600 dark:text-emerald-400/80"
                      : "text-ink-subtle"
                }`}
              />
              <span className="text-[11px] font-mono-code uppercase tracking-wider text-ink-subtle shrink-0">
                DB
              </span>
              <span
                className={`font-mono-code text-[16px] font-bold truncate ${
                  isProd
                    ? "text-rose-700 dark:text-rose-300"
                    : isDev
                      ? "text-emerald-700 dark:text-emerald-300"
                      : snapshot.level === "unknown"
                        ? "text-amber-700 dark:text-amber-300"
                        : "text-ink-secondary"
                }`}
                title={snapshot.db_display}
              >
                {snapshot.db_display}
              </span>
            </div>

            {snapshot.db_value && (
              <button
                type="button"
                onClick={() => void handleCopyDb()}
                title="复制当前库名"
                className="pressable h-7 px-2.5 rounded-md text-[12px] text-ink-muted hover:text-ink hover:bg-hover flex items-center gap-1 shrink-0 cursor-pointer"
              >
                {copied ? (
                  <>
                    <Check className="w-3.5 h-3.5 text-emerald-600 dark:text-emerald-400" />
                    <span className="text-emerald-700 dark:text-emerald-300">已复制</span>
                  </>
                ) : (
                  <>
                    <Copy className="w-3.5 h-3.5" />
                    <span>复制</span>
                  </>
                )}
              </button>
            )}
          </div>

          {/* 3-Column Runtime Meta Cards */}
          {!isError && (
            <div className="grid grid-cols-3 gap-2">
              <div
                title={`DB_HOST=${hostValue}`}
                className={`rounded-lg px-3 py-2 border min-w-0 ${
                  hostWarn
                    ? "bg-amber-50 border-amber-300 dark:bg-amber-500/14 dark:border-amber-400/45"
                    : "bg-recessed border-hairline"
                }`}
              >
                <div className="text-[11px] uppercase tracking-wider text-ink-subtle">
                  DB_HOST
                </div>
                <div
                  className={`mt-0.5 font-mono-code text-[13px] font-medium truncate ${
                    hostWarn
                      ? "text-amber-800 dark:text-amber-200"
                      : "text-ink"
                  }`}
                >
                  {hostValue}
                </div>
              </div>

              <div
                className={`rounded-lg px-3 py-2 border min-w-0 ${
                  envWarn
                    ? "bg-amber-50 border-amber-300 dark:bg-amber-500/14 dark:border-amber-400/45"
                    : "bg-recessed border-hairline"
                }`}
              >
                <div className="text-[11px] uppercase tracking-wider text-ink-subtle">
                  APP_ENV
                </div>
                <div
                  className={`mt-0.5 font-mono-code text-[13px] font-medium truncate ${
                    envWarn
                      ? "text-amber-800 dark:text-amber-200"
                      : "text-ink"
                  }`}
                >
                  {snapshot.meta.app_env || "—"}
                </div>
              </div>

              <div
                className={`rounded-lg px-3 py-2 border min-w-0 ${
                  debugWarn
                    ? "bg-rose-50 border-rose-300 dark:bg-rose-500/18 dark:border-rose-400/50"
                    : "bg-recessed border-hairline"
                }`}
              >
                <div className="text-[11px] uppercase tracking-wider text-ink-subtle">
                  APP_DEBUG
                </div>
                <div
                  className={`mt-0.5 font-mono-code text-[13px] font-medium truncate ${
                    debugWarn
                      ? "text-rose-700 dark:text-rose-200 font-semibold"
                      : "text-ink"
                  }`}
                >
                  {snapshot.meta.app_debug || "—"}
                </div>
              </div>
            </div>
          )}
        </section>

        {/* Bento 3: Scrollable Warnings / Cache / Errors */}
        <div className="flex-1 min-h-0 overflow-y-auto space-y-2 pr-0.5">
          {snapshot.risk_warnings.map((rw, idx) => (
            <div
              key={`risk-${idx}`}
              className="rounded-xl px-3 py-2.5 text-[12px] leading-snug flex items-start gap-2 bg-amber-50 border border-amber-300 text-amber-900 dark:bg-amber-500/12 dark:border-amber-400/35 dark:text-amber-200 font-medium"
              title={rw}
            >
              <ShieldAlert className="w-4 h-4 shrink-0 text-amber-600 dark:text-amber-300 mt-0.5" />
              <span className="break-words min-w-0">
                {rw.replace(/^⚠\s*/, "")}
              </span>
            </div>
          ))}

          {snapshot.warnings.map((w, idx) => (
            <div
              key={`${w}-${idx}`}
              className={`rounded-xl px-3 py-2.5 text-[12px] leading-snug flex items-center justify-between gap-2 ${
                isProd && idx === 0
                  ? "bg-rose-50 border border-rose-300 text-rose-800 dark:bg-rose-500/14 dark:border-rose-400/35 dark:text-rose-200"
                  : "bg-amber-50 border border-amber-300/80 text-amber-900 dark:bg-amber-500/10 dark:border-amber-400/25 dark:text-amber-200"
              }`}
            >
              <span className="flex items-start gap-2 min-w-0">
                <AlertTriangle className="w-4 h-4 shrink-0 mt-0.5" />
                <span className="break-words min-w-0">{w}</span>
              </span>

              {snapshot.config_cached && w.includes("配置已缓存") && (
                <button
                  type="button"
                  onClick={() => void api.runConfigClear()}
                  className="pressable h-7 px-2.5 rounded-md bg-amber-200/85 hover:bg-amber-300 text-amber-950 dark:bg-amber-400/20 dark:hover:bg-amber-400/35 dark:text-amber-100 text-[12px] font-medium shrink-0 whitespace-nowrap cursor-pointer flex items-center gap-1"
                >
                  <Sparkles className="w-3.5 h-3.5" />
                  <span>立即清除</span>
                </button>
              )}

              {isError && (
                <button
                  type="button"
                  onClick={() => setSettingsOpen(true)}
                  className="pressable h-7 px-2.5 rounded-md bg-hover hover:bg-recessed text-ink text-[12px] shrink-0 whitespace-nowrap cursor-pointer"
                >
                  去设置
                </button>
              )}
            </div>
          ))}
        </div>

        {/* Sleek Footer Bar */}
        <footer className="shrink-0 flex items-center justify-between gap-2 pt-2 border-t border-hairline text-[12px] text-ink-muted">
          <button
            type="button"
            onClick={() => void api.openFolder("project")}
            title={`打开项目目录：${snapshot.project_path}`}
            className="pressable flex items-center gap-1.5 min-w-0 hover:text-ink cursor-pointer"
          >
            <FolderOpen className="w-4 h-4 shrink-0" />
            <span className="font-mono-code truncate">
              {snapshot.project_path
                ? truncateMiddle(snapshot.project_path, 52)
                : "未选择项目目录"}
            </span>
          </button>

          <div className="flex items-center gap-2 shrink-0">
            {snapshot.shortcut_active && snapshot.global_shortcut && (
              <span
                title="全局呼出/收起快捷键（可在设置中修改）"
                className="px-1.5 py-0.5 rounded-md bg-recessed border border-hairline font-mono-code text-[11px] text-ink-secondary"
              >
                {snapshot.global_shortcut}
              </span>
            )}
            <button
              type="button"
              onClick={() => void api.refreshNow()}
              title="点击立即同步"
              className="pressable flex items-center gap-1 shrink-0 hover:text-ink cursor-pointer"
            >
              <RefreshCw
                className={`w-3.5 h-3.5 ${snapshot.busy ? "animate-spin text-emerald-600 dark:text-emerald-400" : ""}`}
              />
              <span className="font-mono-code text-[12px] tabular-nums">
                {snapshot.synced_at}
              </span>
            </button>
          </div>
        </footer>
      </main>

      {/* Floating Toast Notification */}
      {toast && (
        <div className="pointer-events-none fixed bottom-12 left-1/2 -translate-x-1/2 z-50 max-w-[420px]">
          <div
            className={`px-3.5 py-1.5 rounded-full text-[12px] font-medium shadow-popover border backdrop-blur-md truncate ${
              toast.kind === "error"
                ? "bg-rose-50/95 border-rose-300 text-rose-800 dark:bg-[#2C1217]/95 dark:border-rose-400/50 dark:text-rose-200"
                : toast.kind === "warning"
                  ? "bg-amber-50/95 border-amber-300 text-amber-900 dark:bg-[#2A2010]/95 dark:border-amber-400/45 dark:text-amber-200"
                  : toast.kind === "success"
                    ? "bg-emerald-50/95 border-emerald-300 text-emerald-800 dark:bg-[#0F261D]/95 dark:border-emerald-400/45 dark:text-emerald-200"
                    : "bg-[#0d0f15]/94 border-white/10 text-white dark:bg-elevated/96 dark:border-hairline-strong dark:text-ink"
            }`}
          >
            {toast.text}
          </div>
        </div>
      )}

      {/* Drawers & Modals */}
      <BackupDrawer
        open={backupsOpen}
        busy={snapshot.busy}
        escapeDisabled={Boolean(confirmData) || updateModalVisible}
        onClose={() => setBackupsOpen(false)}
        onRequestRollback={(item) => void handleRequestRollback(item)}
        onNotify={(text, kind) => showToast(text, kind)}
      />

      <SettingsDrawer
        open={settingsOpen}
        firstRun={!snapshot.initialized}
        escapeDisabled={updateModalVisible}
        snapshot={snapshot}
        checkingUpdate={checkingUpdate}
        onCheckUpdate={() => void handleManualCheckUpdate()}
        onPreviewTheme={setThemePreview}
        onSaved={(next) => {
          setThemePreview(null);
          setSnapshot(next);
          setSettingsOpen(false);
        }}
        onClose={() => {
          setThemePreview(null);
          setSettingsOpen(false);
        }}
        onExitApp={() => void api.exitApp()}
      />

      <UpdateModal
        info={updateModalVisible ? updateInfo : null}
        installing={installingUpdate}
        progress={updateProgress}
        errorText={updateError}
        onInstall={() => void handleInstallUpdate()}
        onOpenRelease={() =>
          void api
            .openReleasePage(updateInfo?.latest_version)
            .catch((err) => showToast(String(err), "error"))
        }
        onClose={() => {
          if (!installingUpdate) setUpdateModalOpen(false);
        }}
      />

      <ConfirmModal
        data={confirmData}
        submitting={confirmSubmitting}
        errorText={confirmError}
        shakeKey={shakeKey}
        onConfirm={(pwd) => void handleConfirmSubmit(pwd)}
        onCancel={() => {
          if (!confirmSubmitting) setConfirmData(null);
        }}
      />
    </div>
  );
}
