import { useCallback, useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import {
  AlertTriangle,
  Bell,
  BellOff,
  Check,
  Copy,
  Database,
  FolderOpen,
  Lock,
  RefreshCw,
  ShieldAlert,
  Sparkles,
} from "lucide-react";
import { api } from "./api";
import { BackupDrawer } from "./components/BackupDrawer";
import { ConfirmModal, type ConfirmModalData } from "./components/ConfirmModal";
import { SettingsDrawer } from "./components/SettingsDrawer";
import { TitleBar } from "./components/TitleBar";
import { UpdateModal } from "./components/UpdateModal";
import type {
  BackupItem,
  EnvSnapshot,
  ToastPayload,
  UpdateInfo,
  UpdateProgressPayload,
} from "./types";

function truncateMiddle(text: string, maxLen = 54): string {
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
  const toastTimer = useRef<number | null>(null);

  const showToast = useCallback((text: string, kind: ToastPayload["kind"] = "info") => {
    setToast({ text, kind });
    if (toastTimer.current) {
      window.clearTimeout(toastTimer.current);
    }
    toastTimer.current = window.setTimeout(() => {
      setToast(null);
      toastTimer.current = null;
    }, 4500);
  }, []);

  useEffect(() => {
    let disposed = false;

    const bootstrap = async () => {
      try {
        const initial = await api.getInitialState();
        if (disposed) return;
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
          // Reveal window only after first React render commit to eliminate white flash
          requestAnimationFrame(() => {
            void getCurrentWindow().show();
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
        setUpdateInfo(event.payload);
      }
    });
    const unlistenUpdateProgress = listen<UpdateProgressPayload>(
      "update-progress",
      (event) => {
        setUpdateProgress(event.payload);
      }
    );

    return () => {
      disposed = true;
      void unlistenState.then((fn) => fn());
      void unlistenToast.then((fn) => fn());
      void unlistenUpdate.then((fn) => fn());
      void unlistenUpdateProgress.then((fn) => fn());
    };
  }, [showToast]);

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
      setUpdateError(String(err));
      setInstallingUpdate(false);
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

      // Dev switch executes directly without password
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
          subtitle: `备份快照 ${item.created_at}`,
          currentDb: prep.current_db,
          targetDb: prep.target_db,
          snapshotHash: prep.snapshot_hash,
          rollbackFilename: item.filename,
        });
        return;
      }

      // Non-prod rollback executes immediately (current .env is auto-backed up first)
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
      setTimeout(() => setCopied(false), 1600);
    } catch {
      showToast("复制失败", "error");
    }
  };

  if (!snapshot) {
    return <div className="w-full h-full bg-[#121417]" />;
  }

  const isProd = snapshot.level === "prod";
  const isDev = snapshot.level === "dev";
  const isError = snapshot.level === "error";
  const canSwitch = snapshot.initialized && !snapshot.busy && !isError;

  const ambientBg = isProd
    ? "radial-gradient(ellipse 90% 55% at 50% 0%, rgba(255, 45, 45, 0.24), transparent 72%)"
    : isDev
      ? "radial-gradient(ellipse 90% 55% at 50% 0%, rgba(182, 255, 59, 0.14), transparent 72%)"
      : snapshot.level === "unknown"
        ? "radial-gradient(ellipse 90% 55% at 50% 0%, rgba(255, 183, 77, 0.15), transparent 72%)"
        : "radial-gradient(ellipse 90% 55% at 50% 0%, rgba(144, 164, 174, 0.14), transparent 72%)";

  const rootBg = isProd ? "bg-[#190C0E]" : "bg-[#121417]";

  return (
    <div
      className={`relative w-full h-full flex flex-col ${rootBg} text-white overflow-hidden transition-colors duration-300`}
      style={{ backgroundImage: ambientBg }}
    >
      {/* Top Hazard Stripe in Production */}
      {isProd && <div className="h-1 w-full hazard-stripe shrink-0" />}

      {/* Custom Frameless TitleBar */}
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
          setUpdateModalOpen(true);
        }}
        onToggleTopmost={() => void api.toggleTopmost()}
        onOpenBackups={() => setBackupsOpen(true)}
        onCollapse={() => void api.collapseToOrb()}
        onOpenSettings={() => setSettingsOpen(true)}
        onMinimize={() => void api.hideToTray()}
        onClose={() => void api.handleCloseButton()}
      />

      {/* Main Content */}
      <main className="flex-1 flex flex-col p-4 gap-3 min-h-0">
        {/* Core Status Card */}
        <section
          className={`flex-1 rounded-2xl p-4 flex flex-col justify-between gap-3 border transition-all duration-300 min-h-0 ${
            isProd
              ? "bg-[#221114]/90 border-[#FF4D4D]/60 prod-card-pulse"
              : "bg-[#1A1D22]/90 border-white/[0.08]"
          }`}
        >
          {/* Card Header */}
          <div className="flex items-start justify-between gap-3">
            <div className="min-w-0 flex-1">
              <div className="flex items-center gap-2">
                {isProd && (
                  <ShieldAlert className="w-5 h-5 text-[#FF5252] shrink-0" />
                )}
                <h1
                  className={`text-[22px] font-bold tracking-tight leading-tight ${
                    isProd
                      ? "text-[#FF5A5A]"
                      : isDev
                        ? "text-white"
                        : snapshot.level === "unknown"
                          ? "text-[#FFB74D]"
                          : "text-[#B0BEC5]"
                  }`}
                >
                  {snapshot.badge}
                </h1>
              </div>
              <p className="mt-1 text-[11px] text-white/45 flex flex-wrap items-center gap-x-1.5 gap-y-1">
                <span className="whitespace-nowrap">监听 {snapshot.env_field}</span>
                <span aria-hidden="true">·</span>
                <span className="whitespace-nowrap">
                  {snapshot.watch_mode === "notify"
                    ? "实时文件监听"
                    : `每 ${snapshot.poll_ms}ms 轮询`}
                </span>
                {snapshot.is_wsl && (
                  <span className="whitespace-nowrap px-1.5 py-0.5 rounded bg-sky-500/15 text-sky-300 border border-sky-400/25 text-[10px] leading-none">
                    WSL{snapshot.wsl_distro ? ` · ${snapshot.wsl_distro}` : ""}
                  </span>
                )}
              </p>
            </div>

            {isProd &&
              (snapshot.alert_border_enabled || snapshot.alert_watermark_enabled) && (
              <button
                type="button"
                onClick={() => void api.toggleAlertMute()}
                title={
                  snapshot.alert_muted
                    ? "恢复生产全屏红框与水印警示"
                    : "临时暂停生产全屏红框与水印警示"
                }
                className={`h-7 px-2.5 rounded-lg text-[11px] flex items-center gap-1.5 border transition-colors cursor-pointer shrink-0 whitespace-nowrap ${
                  snapshot.alert_muted
                    ? "bg-white/[0.06] border-white/15 text-white/60 hover:text-white"
                    : "bg-[#FF4D4D]/15 border-[#FF4D4D]/40 text-[#FF8A80] hover:bg-[#FF4D4D]/25"
                }`}
              >
                {snapshot.alert_muted ? (
                  <BellOff className="w-3.5 h-3.5 shrink-0" />
                ) : (
                  <Bell className="w-3.5 h-3.5 shrink-0" />
                )}
                <span>
                  {snapshot.alert_muted
                    ? "警示已暂停"
                    : snapshot.alert_border_enabled && snapshot.alert_watermark_enabled
                      ? "红框+水印"
                      : snapshot.alert_border_enabled
                        ? "仅红框"
                        : "仅水印"}
                </span>
              </button>
            )}
          </div>

          {/* Segmented Switcher */}
          <div className="grid grid-cols-2 gap-2.5 my-2">
            <button
              type="button"
              disabled={!canSwitch}
              onClick={() => void handleSwitchClick("dev")}
              className={`h-12 rounded-full font-semibold text-[15px] flex items-center justify-center gap-1.5 transition-all duration-200 cursor-pointer disabled:opacity-40 disabled:cursor-not-allowed ${
                isDev
                  ? "bg-[#B6FF3B] text-[#0B0D0E] shadow-[0_6px_20px_-4px_rgba(182,255,59,0.55)]"
                  : "bg-white/[0.06] hover:bg-white/[0.12] text-white/65 hover:text-white border border-white/[0.06]"
              }`}
            >
              <span>开发</span>
            </button>

            <button
              type="button"
              disabled={!canSwitch}
              onClick={() => void handleSwitchClick("prod")}
              className={`h-12 rounded-full font-semibold text-[15px] flex items-center justify-center gap-1.5 transition-all duration-200 cursor-pointer disabled:opacity-40 disabled:cursor-not-allowed ${
                isProd
                  ? "bg-[#FF4D4D] text-[#0E0505] shadow-[0_6px_22px_-4px_rgba(255,77,77,0.65)]"
                  : "bg-white/[0.06] hover:bg-[#FF4D4D]/20 text-white/65 hover:text-[#FF8A80] border border-white/[0.06]"
              }`}
            >
              <Lock className="w-3.5 h-3.5 opacity-80" />
              <span>生产</span>
            </button>
          </div>

          {/* DB Value Pill */}
          <div className="rounded-xl bg-black/30 border border-white/[0.06] px-3 py-2.5 flex items-center justify-between gap-2">
            <div className="flex items-center gap-2 min-w-0">
              <Database className="w-4 h-4 text-white/40 shrink-0" />
              <span className="text-[11px] font-mono-code text-white/45 shrink-0">
                DB:
              </span>
              <span
                className={`font-mono-code text-[16px] font-bold truncate ${
                  isProd
                    ? "text-[#FF6B6B]"
                    : isDev
                      ? "text-[#B6FF3B]"
                      : snapshot.level === "unknown"
                        ? "text-[#FFB74D]"
                        : "text-white/50"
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
                className="h-7 px-2 rounded-lg text-[11px] text-white/50 hover:text-white hover:bg-white/[0.08] flex items-center gap-1 shrink-0 transition-colors cursor-pointer"
              >
                {copied ? (
                  <>
                    <Check className="w-3.5 h-3.5 text-[#B6FF3B]" />
                    <span className="text-[#B6FF3B]">已复制</span>
                  </>
                ) : (
                  <Copy className="w-3.5 h-3.5" />
                )}
              </button>
            )}
          </div>

          {/* Read-only Safety Context Chips (APP_ENV / DB_HOST / APP_DEBUG) */}
          {!isError &&
            (snapshot.meta.app_env ||
              snapshot.meta.db_host ||
              snapshot.meta.app_debug) && (
              <div className="flex flex-wrap items-center gap-1.5 mt-2">
                {snapshot.meta.db_host && (
                  <span
                    className={`px-2 py-0.5 rounded-md font-mono-code text-[10px] border truncate max-w-[200px] ${
                      snapshot.risk_warnings.some((r) => r.includes("DB_HOST"))
                        ? "bg-orange-500/20 border-orange-400/50 text-orange-200 font-semibold"
                        : "bg-white/[0.04] border-white/[0.07] text-white/55"
                    }`}
                    title={`DB_HOST=${snapshot.meta.db_host}${
                      snapshot.meta.db_port ? `:${snapshot.meta.db_port}` : ""
                    }`}
                  >
                    HOST: {snapshot.meta.db_host}
                    {snapshot.meta.db_port ? `:${snapshot.meta.db_port}` : ""}
                  </span>
                )}
                {snapshot.meta.app_env && (
                  <span
                    className={`px-2 py-0.5 rounded-md font-mono-code text-[10px] border ${
                      snapshot.risk_warnings.some((r) => r.includes("APP_ENV"))
                        ? "bg-orange-500/20 border-orange-400/50 text-orange-200 font-semibold"
                        : "bg-white/[0.04] border-white/[0.07] text-white/55"
                    }`}
                  >
                    ENV: {snapshot.meta.app_env}
                  </span>
                )}
                {snapshot.meta.app_debug && (
                  <span
                    className={`px-2 py-0.5 rounded-md font-mono-code text-[10px] border ${
                      snapshot.risk_warnings.some((r) => r.includes("APP_DEBUG"))
                        ? "bg-[#FF4D4D]/25 border-[#FF5252]/60 text-[#FF9E9E] font-semibold"
                        : "bg-white/[0.04] border-white/[0.07] text-white/55"
                    }`}
                  >
                    DEBUG: {snapshot.meta.app_debug}
                  </span>
                )}
              </div>
            )}

          {/* Multi-field Risk Warnings + Cache Alert + Error Action */}
          {(snapshot.risk_warnings.length > 0 ||
            snapshot.warnings.length > 0 ||
            isError) && (
            <div className="space-y-1.5 max-h-[140px] overflow-y-auto pr-0.5">
              {snapshot.risk_warnings.map((rw, idx) => (
                <div
                  key={`risk-${idx}`}
                  className="rounded-lg px-2.5 py-1.5 text-[11px] leading-snug flex items-start gap-1.5 bg-orange-500/18 border border-orange-400/45 text-orange-200 font-medium"
                  title={rw}
                >
                  <ShieldAlert className="w-3.5 h-3.5 shrink-0 text-orange-300 mt-0.5" />
                  <span className="break-words min-w-0">{rw.replace(/^⚠\s*/, "")}</span>
                </div>
              ))}
              {snapshot.warnings.map((w, idx) => (
                <div
                  key={`${w}-${idx}`}
                  className={`rounded-lg px-2.5 py-1.5 text-[11px] leading-snug flex items-center justify-between gap-2 ${
                    isProd && idx === 0
                      ? "bg-[#FF4D4D]/15 border border-[#FF4D4D]/35 text-[#FF9E9E]"
                      : "bg-amber-500/12 border border-amber-400/25 text-amber-200"
                  }`}
                >
                  <span className="flex items-start gap-1.5 min-w-0">
                    <AlertTriangle className="w-3.5 h-3.5 shrink-0 mt-0.5" />
                    <span className="break-words min-w-0">{w}</span>
                  </span>

                  {snapshot.config_cached && w.includes("配置已缓存") && (
                    <button
                      type="button"
                      onClick={() => void api.runConfigClear()}
                      className="px-2 py-0.5 rounded bg-amber-400/20 hover:bg-amber-400/35 text-amber-100 text-[10px] font-medium shrink-0 whitespace-nowrap cursor-pointer flex items-center gap-1"
                    >
                      <Sparkles className="w-3 h-3" />
                      <span>立即清除</span>
                    </button>
                  )}

                  {isError && (
                    <button
                      type="button"
                      onClick={() => setSettingsOpen(true)}
                      className="px-2 py-0.5 rounded bg-white/10 hover:bg-white/20 text-white text-[10px] shrink-0 whitespace-nowrap cursor-pointer"
                    >
                      去设置
                    </button>
                  )}
                </div>
              ))}
            </div>
          )}
        </section>

        {/* Footer Info & Sync Bar */}
        <footer className="shrink-0 flex items-center justify-between gap-2 px-1 text-[11px] text-white/45">
          <button
            type="button"
            onClick={() => void api.openFolder("project")}
            title={`打开项目目录：${snapshot.project_path}`}
            className="flex items-center gap-1.5 min-w-0 hover:text-white/80 transition-colors cursor-pointer"
          >
            <FolderOpen className="w-3.5 h-3.5 shrink-0" />
            <span className="font-mono-code truncate">
              {snapshot.project_path
                ? truncateMiddle(snapshot.project_path, 56)
                : "未选择项目目录"}
            </span>
          </button>

          <div className="flex items-center gap-2 shrink-0">
            {snapshot.shortcut_active && snapshot.global_shortcut && (
              <span
                title="全局呼出/收起快捷键（可在设置中修改）"
                className="px-1.5 py-0.5 rounded bg-white/[0.05] border border-white/[0.08] font-mono-code text-[9.5px] text-white/50"
              >
                {snapshot.global_shortcut}
              </span>
            )}
            <button
              type="button"
              onClick={() => void api.refreshNow()}
              title="点击立即同步"
              className="flex items-center gap-1 shrink-0 hover:text-white/80 transition-colors cursor-pointer"
            >
              <RefreshCw
                className={`w-3 h-3 ${snapshot.busy ? "animate-spin text-[#B6FF3B]" : ""}`}
              />
              <span>{snapshot.synced_at}</span>
            </button>
          </div>
        </footer>
      </main>

      {/* Floating Toast Notification */}
      {toast && (
        <div className="pointer-events-none fixed bottom-10 left-1/2 -translate-x-1/2 z-50 max-w-[380px]">
          <div
            className={`px-3.5 py-1.5 rounded-full text-[11px] font-medium shadow-lg border backdrop-blur-md truncate ${
              toast.kind === "error"
                ? "bg-[#3A1416]/95 border-[#FF5252]/50 text-[#FF9E9E]"
                : toast.kind === "warning"
                  ? "bg-[#332710]/95 border-amber-400/45 text-amber-200"
                  : toast.kind === "success"
                    ? "bg-[#192A14]/95 border-[#B6FF3B]/45 text-[#D2FF8A]"
                    : "bg-[#1D2128]/95 border-white/15 text-white/90"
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
        onClose={() => setBackupsOpen(false)}
        onRequestRollback={(item) => void handleRequestRollback(item)}
      />

      <SettingsDrawer
        open={settingsOpen}
        firstRun={!snapshot.initialized}
        escapeDisabled={updateModalOpen}
        snapshot={snapshot}
        checkingUpdate={checkingUpdate}
        onCheckUpdate={() => void handleManualCheckUpdate()}
        onSaved={(next) => {
          setSnapshot(next);
          setSettingsOpen(false);
        }}
        onClose={() => setSettingsOpen(false)}
        onExitApp={() => void api.exitApp()}
      />

      <UpdateModal
        info={updateModalOpen ? updateInfo : null}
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
