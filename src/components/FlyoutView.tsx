import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import {
  AlertTriangle,
  ArrowRight,
  ArrowUp,
  Bell,
  BellOff,
  Check,
  Copy,
  Database,
  Eye,
  EyeOff,
  History,
  Power,
  RefreshCw,
  Server,
  Settings,
  ShieldAlert,
  ShieldCheck,
  Sparkles,
  X,
} from "lucide-react";
import { api } from "../api";
import {
  AlertModeSegmentedBar,
  QUICK_ALERT_MODES,
} from "./AlertModeSegmentedBar";
import type { AlertMode } from "./AlertQuickControl";
import { EnvSegmentedSwitch } from "./EnvSegmentedSwitch";
import { OwlBadge } from "./OwlBadge";
import type {
  EnvLevel,
  EnvSnapshot,
  TaskbarDensity,
  TaskbarPosition,
  ToastPayload,
  WidgetMode,
} from "../types";

interface InlineProdConfirm {
  currentDb: string;
  targetDb: string;
  snapshotHash: string;
}

interface FlyoutViewProps {
  snapshot: EnvSnapshot;
  toast: ToastPayload | null;
  updateVersion: string | null;
  onSnapshotUpdated: (next: EnvSnapshot) => void;
  onShowToast: (text: string, kind?: ToastPayload["kind"]) => void;
  onOpenUpdateInDashboard: () => void;
  onExpandDashboard: () => void;
  onOpenSettingsInDashboard: () => void;
  onOpenBackupsInDashboard: () => void;
}

const TOP_BAR_STYLES: Record<EnvLevel, string> = {
  dev: "h-[3px] bg-emerald-500/75 dark:bg-emerald-400/70",
  prod: "h-[3px] hazard-stripe",
  unknown: "h-[3px] bg-amber-500/80 dark:bg-amber-400/75",
  error: "h-[3px] bg-slate-400/60 dark:bg-white/25",
};

const WIDGET_MODE_ITEMS: ReadonlyArray<{ id: WidgetMode; label: string }> = [
  { id: "orb", label: "小球" },
  { id: "taskbar", label: "任务栏" },
  { id: "none", label: "仅托盘" },
];

function deriveAlertMode(border: boolean, watermark: boolean): AlertMode {
  if (border && watermark) return "both";
  if (border) return "border";
  if (watermark) return "watermark";
  return "off";
}

function normalizeWidgetMode(mode: string | undefined, enabled: boolean): WidgetMode {
  if (mode === "orb" || mode === "none" || mode === "taskbar") return mode;
  return enabled ? "taskbar" : "none";
}

export function FlyoutView({
  snapshot,
  toast,
  updateVersion,
  onSnapshotUpdated,
  onShowToast,
  onOpenUpdateInDashboard,
  onExpandDashboard,
  onOpenSettingsInDashboard,
  onOpenBackupsInDashboard,
}: FlyoutViewProps) {
  const [inlineConfirm, setInlineConfirm] = useState<InlineProdConfirm | null>(
    null
  );
  const [password, setPassword] = useState("");
  const [showPwd, setShowPwd] = useState(false);
  const [submitting, setSubmitting] = useState(false);
  const [switching, setSwitching] = useState(false);
  const switchingRef = useRef(false);
  const [pwdError, setPwdError] = useState("");
  const [shakeKey, setShakeKey] = useState(0);
  const [copiedKey, setCopiedKey] = useState<string | null>(null);
  const [alertUpdating, setAlertUpdating] = useState(false);
  const [widgetUpdating, setWidgetUpdating] = useState(false);
  const [trustingHost, setTrustingHost] = useState(false);
  const [needsScroll, setNeedsScroll] = useState(false);
  const [switchDragging, setSwitchDragging] = useState(false);
  const [alertDragging, setAlertDragging] = useState(false);

  const contentRef = useRef<HTMLDivElement | null>(null);
  const inputRef = useRef<HTMLInputElement | null>(null);
  const lastReportedHeightRef = useRef<number>(0);
  const resizeSeqRef = useRef<number>(0);
  const copyTimerRef = useRef<number | null>(null);

  const isProd = snapshot.level === "prod";
  const isDev = snapshot.level === "dev";
  const isError = snapshot.level === "error";
  const canSwitch = snapshot.initialized && !snapshot.busy && !isError;
  const widgetMode = normalizeWidgetMode(
    snapshot.widget_mode,
    snapshot.taskbar_enabled
  );

  const alertMode = deriveAlertMode(
    snapshot.alert_border_enabled,
    snapshot.alert_watermark_enabled
  );
  const showQuickMute =
    (isProd || snapshot.alert_active || snapshot.alert_muted) &&
    alertMode !== "off";

  const closeInlineConfirm = useCallback(() => {
    setInlineConfirm(null);
    setPassword("");
    setShowPwd(false);
    setPwdError("");
    setShakeKey(0);
  }, []);

  // Keep native flyout blur lock synchronized across inline password prompt, drags, and async prepareSwitch
  useEffect(() => {
    const shouldLock =
      snapshot.main_visible &&
      (Boolean(inlineConfirm) || switchDragging || alertDragging || switching);
    void api.setFlyoutBlurLock(shouldLock);
  }, [snapshot.main_visible, inlineConfirm, switchDragging, alertDragging, switching]);

  // Auto-close inline password panel if environment already switched to prod externally
  useEffect(() => {
    if (isProd && inlineConfirm) {
      closeInlineConfirm();
    }
  }, [isProd, inlineConfirm, closeInlineConfirm]);

  // Reset transient state whenever flyout hides
  useEffect(() => {
    if (!snapshot.main_visible) {
      if (inlineConfirm) {
        closeInlineConfirm();
      }
      setSwitchDragging(false);
      setAlertDragging(false);
    }
  }, [snapshot.main_visible, inlineConfirm, closeInlineConfirm]);

  useEffect(() => {
    return () => {
      if (copyTimerRef.current !== null) {
        window.clearTimeout(copyTimerRef.current);
      }
      void api.setFlyoutBlurLock(false);
    };
  }, []);

  // Focus password input when inline confirm opens or shakes
  useEffect(() => {
    if (!inlineConfirm) return;
    const id = window.setTimeout(() => {
      inputRef.current?.focus();
      if (shakeKey > 0) {
        inputRef.current?.select();
      }
    }, 30);
    return () => window.clearTimeout(id);
  }, [inlineConfirm, shakeKey]);

  // Escape dismisses inline confirm first, then hides flyout
  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      if (inlineConfirm) {
        if (!submitting) {
          e.preventDefault();
          closeInlineConfirm();
        }
        return;
      }
      e.preventDefault();
      void api.hideToTaskbar();
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [inlineConfirm, submitting, closeInlineConfirm]);

  // Measure actual rendered height and keep native flyout window snapped cleanly.
  // Only enable scrolling when the Rust backend reports that the target monitor's real
  // work area clamped the flyout below measured content height (single source of truth).
  useLayoutEffect(() => {
    const el = contentRef.current;
    if (!el || !snapshot.main_visible) {
      lastReportedHeightRef.current = 0;
      resizeSeqRef.current += 1;
      setNeedsScroll(false);
      return;
    }

    let disposed = false;

    const reportHeight = () => {
      // +2px accounts for the outer shell's 1px top & 1px bottom border
      const measured =
        Math.ceil(Math.max(el.getBoundingClientRect().height, el.scrollHeight)) + 2;
      if (measured < 180) return;
      if (Math.abs(measured - lastReportedHeightRef.current) >= 1) {
        lastReportedHeightRef.current = measured;
        const seq = ++resizeSeqRef.current;
        void api
          .resizeFlyout(measured)
          .then((appliedH) => {
            if (disposed || seq !== resizeSeqRef.current || appliedH === null) {
              return;
            }
            setNeedsScroll(measured > appliedH + 1);
          })
          .catch(() => {
            if (disposed || seq !== resizeSeqRef.current) return;
            setNeedsScroll(measured > window.innerHeight + 2);
          });
      }
    };

    lastReportedHeightRef.current = 0;
    reportHeight();

    const observer = new ResizeObserver(() => {
      reportHeight();
    });
    observer.observe(el);
    return () => {
      disposed = true;
      observer.disconnect();
    };
  }, [snapshot.main_visible]);

  const handleSwitch = async (kind: "dev" | "prod") => {
    if (!canSwitch || submitting || switchingRef.current) return;
    switchingRef.current = true;
    setSwitching(true);
    try {
      const prep = await api.prepareSwitch(kind);
      if (prep.already_current) {
        onShowToast("已是当前环境", "info");
        return;
      }
      if (prep.missing_password_config) {
        onShowToast(prep.message || "请先在设置中配置生产切换密码", "warning");
        onOpenSettingsInDashboard();
        return;
      }
      if (!prep.ok) {
        onShowToast(prep.message || "无法切换环境", "error");
        return;
      }
      if (prep.needs_password && prep.preview) {
        setPwdError("");
        setPassword("");
        setShowPwd(false);
        setShakeKey(0);
        setInlineConfirm({
          currentDb: prep.preview.current_value,
          targetDb: prep.preview.target_value,
          snapshotHash: prep.snapshot_hash,
        });
        return;
      }
      const res = await api.executeSwitch("dev", null, prep.snapshot_hash);
      if (!res.ok) {
        onShowToast(`切换失败：${res.message}`, "error");
      }
    } catch (err) {
      onShowToast(`切换失败：${String(err)}`, "error");
    } finally {
      switchingRef.current = false;
      setSwitching(false);
    }
  };

  const handleInlineSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!inlineConfirm || !password || submitting) return;
    setSubmitting(true);
    setPwdError("");
    try {
      const res = await api.executeSwitch(
        "prod",
        password,
        inlineConfirm.snapshotHash
      );
      if (res.ok) {
        closeInlineConfirm();
      } else if (res.invalid_password) {
        setPwdError(res.message || "密码错误");
        setShakeKey((k) => k + 1);
      } else {
        closeInlineConfirm();
        onShowToast(`切换失败：${res.message}`, "error");
      }
    } catch (err) {
      setPwdError(String(err));
      setShakeKey((k) => k + 1);
    } finally {
      setSubmitting(false);
    }
  };

  const handleQuickAlertMode = async (mode: AlertMode) => {
    if (snapshot.busy || alertUpdating) return;
    const spec = QUICK_ALERT_MODES.find((m) => m.id === mode);
    if (!spec) return;
    setAlertUpdating(true);
    try {
      const updated = await api.updateAlertSettings({
        border_enabled: spec.border,
        watermark_enabled: spec.watermark,
        watermark_opacity: snapshot.alert_watermark_opacity,
        watermark_show_db: snapshot.alert_watermark_show_db,
        persist: true,
        unmute_if_enabled: mode !== "off",
      });
      onSnapshotUpdated(updated);
    } catch (err) {
      onShowToast(String(err), "error");
    } finally {
      setAlertUpdating(false);
    }
  };

  const handleQuickWidgetMode = async (nextMode: WidgetMode) => {
    if (snapshot.busy || widgetUpdating || nextMode === widgetMode) return;
    setWidgetUpdating(true);
    try {
      const pos: TaskbarPosition =
        snapshot.taskbar_position === "left" ? "left" : "right";
      const density: TaskbarDensity =
        snapshot.taskbar_density === "compact" ? "compact" : "standard";
      const updated = await api.updateTaskbarSettings({
        mode: nextMode,
        enabled: nextMode === "taskbar",
        position: pos,
        density,
        offset_x: snapshot.taskbar_offset_x ?? 0,
        persist: true,
      });
      onSnapshotUpdated(updated);
    } catch (err) {
      onShowToast(String(err), "error");
    } finally {
      setWidgetUpdating(false);
    }
  };

  const handleCopyText = async (key: string, text: string, label: string) => {
    if (!text) return;
    try {
      await navigator.clipboard.writeText(text);
      setCopiedKey(key);
      if (copyTimerRef.current !== null) {
        window.clearTimeout(copyTimerRef.current);
      }
      copyTimerRef.current = window.setTimeout(() => {
        copyTimerRef.current = null;
        setCopiedKey(null);
      }, 1400);
      onShowToast(`已复制${label}：${text}`, "info");
    } catch {
      onShowToast("复制失败", "error");
    }
  };

  const handleTrustHost = async (host: string) => {
    if (snapshot.busy || trustingHost) return;
    setTrustingHost(true);
    try {
      const updated = await api.trustDevHost(host);
      onSnapshotUpdated(updated);
    } catch (err) {
      onShowToast(String(err), "error");
    } finally {
      setTrustingHost(false);
    }
  };

  const hostWarn = snapshot.risk_warnings.some((r) => r.includes("DB_HOST"));
  const envWarn = snapshot.risk_warnings.some((r) => r.includes("APP_ENV"));
  const debugWarn = snapshot.risk_warnings.some((r) => r.includes("APP_DEBUG"));
  const hasRisk = snapshot.risk_warnings.length > 0;
  const isDevWithRisk = isDev && hasRisk;
  const hostDisplay = snapshot.meta.db_host
    ? `${snapshot.meta.db_host}${snapshot.meta.db_port ? `:${snapshot.meta.db_port}` : ""}`
    : "";
  const topBarClass = isDevWithRisk
    ? "h-[3px] bg-amber-500/85 dark:bg-amber-400/80"
    : TOP_BAR_STYLES[snapshot.level];
  const showHeaderStatusBadge = isProd || isDevWithRisk || !isDev;
  const headerStatusText = isDevWithRisk
    ? "高危混配"
    : snapshot.level === "unknown"
      ? "未识别"
      : snapshot.badge;

  return (
    <div
      className={`relative w-full h-full flex flex-col border text-ink overflow-x-hidden select-none ${
        needsScroll ? "overflow-y-auto" : "overflow-y-hidden"
      } ${
        isProd
          ? "bg-canvas-prod border-rose-500/32 dark:border-rose-500/42"
          : "bg-canvas border-hairline-strong"
      }`}
    >
      <div ref={contentRef} className="relative w-full flex flex-col shrink-0">
        {/* Top Status Accent (restrained emerald in clean dev, amber on dev hazard, stripe in prod) */}
        <div className={`w-full shrink-0 ${topBarClass}`} />

        {/* Magpie-Style Header Bar (quiet in normal dev; surfaces status badge only on prod/hazard/error) */}
        <div className="px-3.5 py-2.5 border-b border-hairline bg-surface/90 dark:bg-surface/65 flex items-center justify-between gap-2">
          <div className="flex items-center gap-1.5 min-w-0">
            <OwlBadge level={snapshot.level} size={20} />
            {!(updateVersion && showHeaderStatusBadge && snapshot.project_name) && (
              <span className="text-[14px] font-bold tracking-tight text-ink shrink-0">
                EnvGuard
              </span>
            )}
            {showHeaderStatusBadge && (
              <span
                className={`text-[11px] font-semibold px-2 py-0.5 rounded-md border shrink-0 whitespace-nowrap leading-none ${
                  isProd
                    ? "bg-rose-500/12 text-rose-700 border-rose-500/30 dark:bg-rose-500/18 dark:text-rose-300 dark:border-rose-400/40"
                    : isDevWithRisk || snapshot.level === "unknown"
                      ? "bg-amber-500/14 text-amber-800 border-amber-500/35 dark:bg-amber-500/16 dark:text-amber-300 dark:border-amber-400/35"
                      : "bg-recessed text-ink-secondary border-hairline"
                }`}
              >
                {headerStatusText}
              </span>
            )}
            {snapshot.project_name && (
              <span
                title={snapshot.project_name}
                className="text-[12px] text-ink-muted truncate"
              >
                {!showHeaderStatusBadge && <span className="mr-1 opacity-55">·</span>}
                {snapshot.project_name}
              </span>
            )}
          </div>

          <div className="flex items-center gap-0.5 shrink-0">
            {updateVersion && (
              <button
                type="button"
                onClick={onOpenUpdateInDashboard}
                disabled={snapshot.busy}
                title={`发现新版本 v${updateVersion}，点击查看更新`}
                className="pressable h-7 px-2 mr-0.5 rounded-full bg-sky-500/12 hover:bg-sky-500/20 dark:bg-sky-500/20 dark:hover:bg-sky-500/30 disabled:opacity-45 border border-sky-500/35 dark:border-sky-400/45 text-sky-700 dark:text-sky-200 flex items-center gap-1 text-[12px] font-medium shrink-0 whitespace-nowrap cursor-pointer"
              >
                <ArrowUp className="w-3.5 h-3.5 shrink-0" />
                <span>更新</span>
              </button>
            )}
            <button
              type="button"
              onClick={() => void api.refreshNow()}
              title={`立即刷新（上次同步 ${snapshot.synced_at}）`}
              className="pressable h-7 w-7 rounded-md text-ink-muted hover:text-ink hover:bg-hover flex items-center justify-center cursor-pointer"
            >
              <RefreshCw
                className={`w-4 h-4 ${snapshot.busy ? "animate-spin text-emerald-600 dark:text-emerald-400" : ""}`}
              />
            </button>
            {snapshot.initialized && (
              <button
                type="button"
                onClick={onOpenBackupsInDashboard}
                title={
                  snapshot.backup_count > 0
                    ? `备份与回滚（已保存 ${snapshot.backup_count} 份快照）`
                    : "备份与回滚"
                }
                className="pressable h-7 w-7 rounded-md text-ink-muted hover:text-ink hover:bg-hover flex items-center justify-center cursor-pointer"
              >
                <History className="w-4 h-4" />
              </button>
            )}
            <button
              type="button"
              onClick={onOpenSettingsInDashboard}
              title="打开设置"
              className="pressable h-7 w-7 rounded-md text-ink-muted hover:text-ink hover:bg-hover flex items-center justify-center cursor-pointer"
            >
              <Settings className="w-4 h-4" />
            </button>
          </div>
        </div>

        {/* Main Body */}
        <div className="p-3.5 space-y-3">
          {/* Fluid 2-State Segmented Switcher */}
          <EnvSegmentedSwitch
            level={snapshot.level}
            devDb={snapshot.dev_db}
            prodDb={snapshot.prod_db}
            hasRiskWarning={isDevWithRisk}
            disabled={!snapshot.main_visible || !canSwitch || submitting || switching}
            onSelect={(target) => void handleSwitch(target)}
            onDragStateChange={setSwitchDragging}
          />

          {/* Inline Production Password Confirmation */}
          {inlineConfirm && (
            <form
              onSubmit={(e) => void handleInlineSubmit(e)}
              className="rounded-xl bg-rose-50/95 dark:bg-surface-prod border border-rose-300 dark:border-rose-500/40 p-3 space-y-2.5 shadow-card"
            >
              <div className="flex items-center justify-between gap-1.5">
                <span className="text-[12px] font-semibold text-rose-700 dark:text-rose-300 flex items-center gap-1.5">
                  <ShieldAlert className="w-4 h-4 shrink-0" />
                  <span>验证生产切换密码</span>
                </span>
                <button
                  type="button"
                  disabled={submitting}
                  onClick={closeInlineConfirm}
                  className="pressable h-6 w-6 rounded-md text-ink-muted hover:text-ink hover:bg-hover flex items-center justify-center cursor-pointer"
                >
                  <X className="w-3.5 h-3.5" />
                </button>
              </div>

              <div className="space-y-1">
                <div className="flex items-center gap-1.5 text-[12px] font-mono-code bg-surface dark:bg-recessed rounded-lg px-2.5 py-1.5 border border-rose-200/80 dark:border-hairline">
                  <span className="truncate text-ink-muted">
                    {inlineConfirm.currentDb}
                  </span>
                  <ArrowRight className="w-3.5 h-3.5 text-rose-500 dark:text-rose-400 shrink-0" />
                  <span className="truncate text-rose-700 dark:text-rose-300 font-semibold">
                    {inlineConfirm.targetDb}
                  </span>
                </div>
                <p className="text-[11px] text-rose-700/85 dark:text-rose-300/85 leading-snug px-0.5">
                  仅修改 DB_DATABASE，将保留当前 APP_ENV 与 APP_DEBUG。
                </p>
              </div>

              <div
                key={shakeKey}
                className={`relative ${shakeKey > 0 ? "animate-shake" : ""}`}
              >
                <input
                  ref={inputRef}
                  type={showPwd ? "text" : "password"}
                  value={password}
                  onChange={(e) => setPassword(e.target.value)}
                  disabled={submitting}
                  placeholder="输入密码并按回车"
                  className="w-full h-9 pl-3 pr-9 rounded-lg bg-surface dark:bg-recessed border border-hairline-strong focus:border-rose-500 dark:focus:border-rose-400 focus:outline-none text-[13px] text-ink placeholder:text-ink-subtle"
                />
                <button
                  type="button"
                  tabIndex={-1}
                  onClick={() => setShowPwd((v) => !v)}
                  className="absolute right-2.5 top-1/2 -translate-y-1/2 text-ink-muted hover:text-ink cursor-pointer"
                >
                  {showPwd ? (
                    <EyeOff className="w-4 h-4" />
                  ) : (
                    <Eye className="w-4 h-4" />
                  )}
                </button>
              </div>

              {pwdError && (
                <p className="text-[12px] text-rose-600 dark:text-rose-300 leading-snug">
                  {pwdError}
                </p>
              )}

              <div className="flex items-center justify-end gap-2">
                <button
                  type="button"
                  disabled={submitting}
                  onClick={closeInlineConfirm}
                  className="pressable h-8 px-3 rounded-lg bg-surface hover:bg-hover border border-hairline text-[12px] text-ink-secondary cursor-pointer"
                >
                  取消
                </button>
                <button
                  type="submit"
                  disabled={!password || submitting}
                  className="pressable h-8 px-3.5 rounded-lg bg-rose-600 hover:bg-rose-500 dark:bg-rose-500 dark:hover:bg-rose-400 disabled:opacity-40 text-[12px] font-semibold text-white cursor-pointer"
                >
                  {submitting ? "切换中…" : "确认切生产"}
                </button>
              </div>
            </form>
          )}

          {/* Layer 2 & 3 collapse while inline password confirm is active to prevent height jump */}
          {!inlineConfirm && (
            <>
              {/* Layer 2: Compact Connection Context Card + Integrated Alert Footer (zero DB duplication) */}
              <div
            className={`rounded-xl border overflow-hidden ${
              isProd
                ? "bg-surface-prod border-rose-500/24 shadow-card"
                : isDevWithRisk || snapshot.config_cached
                  ? "bg-surface border-amber-400/50 shadow-card dark:border-amber-400/35"
                  : "bg-surface border-transparent shadow-card dark:border-hairline"
            }`}
          >
            {/* Primary Connection Row: Clickable Host:Port + Runtime Meta Chips */}
            <div className="px-3 py-2 flex items-center justify-between gap-2 min-w-0">
              {!isError && hostDisplay ? (
                <button
                  type="button"
                  onClick={() =>
                    void handleCopyText("host", hostDisplay, "主机地址")
                  }
                  title={`单击复制 DB_HOST:DB_PORT (${hostDisplay})`}
                  className={`group pressable min-w-0 flex items-center gap-1.5 px-2 py-1 -ml-1 rounded-lg border text-left cursor-pointer ${
                    hostWarn
                      ? "bg-amber-50 hover:bg-amber-100/80 border-amber-300 text-amber-900 dark:bg-amber-500/16 dark:hover:bg-amber-500/24 dark:border-amber-400/45 dark:text-amber-200"
                      : "bg-transparent hover:bg-hover border-transparent text-ink"
                  }`}
                >
                  <Server
                    className={`w-3.5 h-3.5 shrink-0 ${
                      hostWarn
                        ? "text-amber-600 dark:text-amber-300"
                        : "text-ink-subtle"
                    }`}
                  />
                  <span className="font-mono-code text-[12.5px] font-semibold truncate">
                    {hostDisplay}
                  </span>
                  {copiedKey === "host" ? (
                    <Check className="w-3 h-3 shrink-0 text-emerald-600 dark:text-emerald-400" />
                  ) : (
                    <Copy className="w-3 h-3 shrink-0 opacity-0 group-hover:opacity-70 transition-opacity" />
                  )}
                </button>
              ) : (
                <button
                  type="button"
                  disabled={!snapshot.db_value}
                  onClick={() =>
                    void handleCopyText("db", snapshot.db_value, "数据库名")
                  }
                  title={
                    snapshot.db_value
                      ? `单击复制当前库名 (${snapshot.db_value})`
                      : undefined
                  }
                  className="group pressable min-w-0 flex items-center gap-1.5 px-1.5 py-1 -ml-1 rounded-lg hover:bg-hover text-left cursor-pointer disabled:cursor-default disabled:hover:bg-transparent"
                >
                  <Database className="w-3.5 h-3.5 shrink-0 text-ink-subtle" />
                  <span className="font-mono-code text-[12.5px] font-semibold text-ink truncate">
                    {snapshot.db_display}
                  </span>
                  {snapshot.db_value &&
                    (copiedKey === "db" ? (
                      <Check className="w-3 h-3 shrink-0 text-emerald-600 dark:text-emerald-400" />
                    ) : (
                      <Copy className="w-3 h-3 shrink-0 opacity-0 group-hover:opacity-70 transition-opacity" />
                    ))}
                </button>
              )}

              {!isError &&
                (snapshot.meta.app_env || snapshot.meta.app_debug) && (
                  <div className="flex items-center gap-1 shrink-0">
                    {snapshot.meta.app_env && (
                      <button
                        type="button"
                        onClick={() =>
                          void handleCopyText(
                            "env",
                            `APP_ENV=${snapshot.meta.app_env}`,
                            "配置项"
                          )
                        }
                        title={`单击复制 APP_ENV=${snapshot.meta.app_env}`}
                        className={`pressable max-w-[96px] truncate px-1.5 py-0.5 rounded-md font-mono-code text-[11px] border whitespace-nowrap cursor-pointer ${
                          envWarn
                            ? "bg-amber-50 hover:bg-amber-100 border-amber-300 text-amber-800 dark:bg-amber-500/18 dark:border-amber-400/45 dark:text-amber-200"
                            : "bg-recessed hover:bg-hover border-hairline text-ink-secondary"
                        }`}
                      >
                        {copiedKey === "env"
                          ? "已复制"
                          : `ENV:${snapshot.meta.app_env}`}
                      </button>
                    )}
                    {snapshot.meta.app_debug && (
                      <button
                        type="button"
                        onClick={() =>
                          void handleCopyText(
                            "dbg",
                            `APP_DEBUG=${snapshot.meta.app_debug}`,
                            "配置项"
                          )
                        }
                        title={`单击复制 APP_DEBUG=${snapshot.meta.app_debug}`}
                        className={`pressable max-w-[70px] truncate px-1.5 py-0.5 rounded-md font-mono-code text-[11px] border whitespace-nowrap cursor-pointer ${
                          debugWarn
                            ? "bg-rose-50 hover:bg-rose-100 border-rose-300 text-rose-700 dark:bg-rose-500/20 dark:border-rose-400/50 dark:text-rose-200"
                            : "bg-recessed hover:bg-hover border-hairline text-ink-secondary"
                        }`}
                      >
                        {copiedKey === "dbg"
                          ? "已复制"
                          : `DBG:${snapshot.meta.app_debug}`}
                      </button>
                    )}
                  </div>
                )}
            </div>

            {/* Integrated Multi-line Alert Footer (full wrapped message + actionable outlet) */}
            {snapshot.config_cached ? (
              <div className="px-3 py-2 border-t border-amber-300/70 dark:border-amber-400/25 bg-amber-50/90 dark:bg-amber-500/12 flex items-center justify-between gap-2 text-[12px] text-amber-900 dark:text-amber-200">
                <span className="flex items-start gap-1.5 min-w-0 leading-snug">
                  <AlertTriangle className="w-3.5 h-3.5 shrink-0 text-amber-600 dark:text-amber-300 mt-0.5" />
                  <span className="break-words">
                    Laravel 配置已缓存，.env 修改暂不生效
                  </span>
                </span>
                <button
                  type="button"
                  disabled={snapshot.busy}
                  onClick={() => void api.runConfigClear()}
                  className="pressable h-6 px-2 rounded-md bg-amber-200/90 hover:bg-amber-300/90 text-amber-950 dark:bg-amber-400/20 dark:hover:bg-amber-400/35 dark:text-amber-100 text-[11px] font-medium shrink-0 whitespace-nowrap flex items-center gap-1 cursor-pointer disabled:opacity-40"
                >
                  <Sparkles className="w-3 h-3" />
                  <span>清除</span>
                </button>
              </div>
            ) : isError ? (
              <div className="px-3 py-2 border-t border-rose-300/70 dark:border-rose-400/25 bg-rose-50/90 dark:bg-rose-500/12 flex items-center justify-between gap-2 text-[12px] text-rose-800 dark:text-rose-200">
                <span className="break-words min-w-0 leading-snug">
                  {snapshot.error_reason || "读取 .env 失败"}
                </span>
                <button
                  type="button"
                  onClick={onOpenSettingsInDashboard}
                  className="pressable h-6 px-2 rounded-md bg-rose-600/12 hover:bg-rose-600/20 text-rose-800 dark:bg-white/12 dark:hover:bg-white/20 dark:text-white text-[11px] font-medium shrink-0 whitespace-nowrap cursor-pointer"
                >
                  去设置
                </button>
              </div>
            ) : hasRisk ? (
              (() => {
                const primaryRiskIsFatal =
                  snapshot.risk_warnings[0]?.includes("APP_DEBUG") ?? false;
                return (
                  <div
                    className={`px-3 py-2 border-t flex items-start justify-between gap-2 text-[12px] ${
                      primaryRiskIsFatal
                        ? "border-rose-300/80 dark:border-rose-400/35 bg-rose-50/95 dark:bg-rose-500/15 text-rose-800 dark:text-rose-200"
                        : "border-amber-300/75 dark:border-amber-400/25 bg-amber-50/90 dark:bg-amber-500/12 text-amber-900 dark:text-amber-200"
                    }`}
                  >
                    <span className="flex items-start gap-1.5 min-w-0 leading-snug">
                      <ShieldAlert
                        className={`w-3.5 h-3.5 shrink-0 mt-0.5 ${
                          primaryRiskIsFatal
                            ? "text-rose-600 dark:text-rose-300"
                            : "text-amber-600 dark:text-amber-300"
                        }`}
                      />
                      <span className="break-words min-w-0">
                        {snapshot.risk_warnings[0].replace(/^⚠\s*/, "")}
                        {snapshot.risk_warnings.length > 1 && (
                          <button
                            type="button"
                            onClick={onExpandDashboard}
                            className={`ml-1.5 underline text-[11px] cursor-pointer ${
                              primaryRiskIsFatal
                                ? "decoration-rose-500/55 hover:text-rose-950 dark:hover:text-rose-100"
                                : "decoration-amber-600/50 hover:text-amber-950 dark:hover:text-amber-100"
                            }`}
                          >
                            另有 {snapshot.risk_warnings.length - 1} 项
                          </button>
                        )}
                      </span>
                    </span>
                    {isDev && hostWarn && snapshot.meta.db_host && (
                      <button
                        type="button"
                        disabled={snapshot.busy || trustingHost}
                        onClick={() => void handleTrustHost(snapshot.meta.db_host!)}
                        title={`将 ${snapshot.meta.db_host} 加入当前项目的信任开发主机白名单`}
                        className="pressable h-6 px-2 rounded-md bg-amber-200/85 hover:bg-amber-300/90 text-amber-950 dark:bg-amber-400/20 dark:hover:bg-amber-400/35 dark:text-amber-100 text-[11px] font-medium shrink-0 whitespace-nowrap flex items-center gap-1 cursor-pointer disabled:opacity-45"
                      >
                        <ShieldCheck className="w-3 h-3 shrink-0" />
                        <span>{trustingHost ? "处理中…" : "信任此主机"}</span>
                      </button>
                    )}
                  </div>
                );
              })()
            ) : null}
          </div>

          {/* Layer 3: Restrained Alert Mode Sliding Bar with Explicit Prefix Label */}
          {snapshot.initialized && (
            <div className="flex items-center gap-1.5">
              <span className="text-[11px] font-medium text-ink-muted shrink-0 whitespace-nowrap pl-0.5">
                警示
              </span>
              <AlertModeSegmentedBar
                mode={alertMode}
                isProd={isProd}
                disabled={
                  !snapshot.main_visible || snapshot.busy || alertUpdating
                }
                onChange={(m) => void handleQuickAlertMode(m)}
                onDragStateChange={setAlertDragging}
              />

              {showQuickMute && (
                <button
                  type="button"
                  disabled={snapshot.busy}
                  onClick={() => void api.toggleAlertMute()}
                  title={
                    snapshot.alert_muted
                      ? "恢复生产全屏警示"
                      : "临时静音本次全屏警示"
                  }
                  aria-label={
                    snapshot.alert_muted
                      ? "恢复生产全屏警示"
                      : "临时静音本次全屏警示"
                  }
                  className={`pressable h-7 w-7 rounded-md flex items-center justify-center shrink-0 cursor-pointer disabled:opacity-45 ${
                    snapshot.alert_muted
                      ? "bg-rose-500/14 text-rose-700 hover:bg-rose-500/22 border border-rose-400/45 dark:bg-rose-500/20 dark:text-rose-300 dark:hover:bg-rose-500/30 dark:border-rose-400/40"
                      : "bg-surface text-ink-secondary hover:text-ink border border-hairline shadow-control dark:bg-elevated"
                  }`}
                >
                  {snapshot.alert_muted ? (
                    <Bell className="w-3.5 h-3.5" />
                  ) : (
                    <BellOff className="w-3.5 h-3.5" />
                  )}
                </button>
              )}
            </div>
          )}
            </>
          )}
        </div>

        {/* Restrained Bottom Action Footer (visually secondary + Power icon isolates Quit) */}
        <div className="px-3.5 py-2 border-t border-hairline bg-surface/85 dark:bg-surface/55 flex items-center justify-between gap-2">
          {/* Lightweight Resident Widget Mode Selector */}
          {snapshot.initialized ? (
            <div
              title="切换常驻显示方式"
              className="inline-flex items-center gap-0.5"
            >
              {WIDGET_MODE_ITEMS.map((item) => {
                const active = widgetMode === item.id;
                return (
                  <button
                    key={item.id}
                    type="button"
                    disabled={snapshot.busy || widgetUpdating}
                    onClick={() => void handleQuickWidgetMode(item.id)}
                    className={`pressable h-6 px-2 rounded-md text-[11.5px] whitespace-nowrap cursor-pointer disabled:opacity-45 ${
                      active
                        ? "bg-recessed text-ink font-semibold border border-hairline-strong dark:bg-elevated"
                        : "text-ink-muted hover:text-ink hover:bg-hover border border-transparent"
                    }`}
                  >
                    {item.label}
                  </button>
                );
              })}
            </div>
          ) : (
            <span className="font-mono-code text-[11px] text-ink-subtle tabular-nums">
              {snapshot.synced_at}
            </span>
          )}

          {/* Open Dashboard + Divider + Isolated Power Quit Icon */}
          <div className="flex items-center gap-1 shrink-0">
            <button
              type="button"
              onClick={onExpandDashboard}
              className="pressable h-7 px-2.5 rounded-md text-[12px] font-medium text-ink-secondary hover:text-ink hover:bg-hover whitespace-nowrap cursor-pointer"
            >
              打开主窗口
            </button>
            <div className="w-px h-3.5 bg-hairline-strong mx-0.5 shrink-0" />
            <button
              type="button"
              onClick={() => void api.exitApp()}
              title="彻底退出 EnvGuard"
              aria-label="彻底退出 EnvGuard"
              className="pressable h-7 w-7 rounded-md text-ink-muted hover:text-rose-600 hover:bg-rose-500/12 dark:hover:text-rose-300 dark:hover:bg-rose-500/18 flex items-center justify-center shrink-0 cursor-pointer"
            >
              <Power className="w-3.5 h-3.5" />
            </button>
          </div>
        </div>

        {/* Inline Toast Overlay (top-anchored under header so bottom alert bar is never occluded) */}
        {toast && (
          <div className="pointer-events-none absolute top-[46px] left-1/2 -translate-x-1/2 z-30 max-w-[340px]">
            <div
              className={`px-3 py-1.5 rounded-full text-[12px] font-medium shadow-popover border backdrop-blur-md truncate ${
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
      </div>
    </div>
  );
}
