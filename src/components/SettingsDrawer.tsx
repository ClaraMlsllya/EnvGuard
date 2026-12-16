import { useCallback, useEffect, useRef, useState } from "react";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import {
  Check,
  Eye,
  EyeOff,
  FolderSearch,
  Keyboard,
  LayoutPanelTop,
  Monitor,
  Moon,
  Power,
  RefreshCw,
  RotateCcw,
  Search,
  Settings,
  Sun,
  Terminal,
  X,
} from "lucide-react";
import { api } from "../api";
import { normalizeThemeMode } from "../theme";
import type {
  DetectedProject,
  EnvSnapshot,
  TaskbarDensity,
  TaskbarPosition,
  ThemeMode,
  WidgetMode,
} from "../types";

interface WidgetPreviewState {
  mode: WidgetMode;
  position: TaskbarPosition;
  density: TaskbarDensity;
  offset_x: number;
}

interface SettingsDrawerProps {
  open: boolean;
  firstRun: boolean;
  escapeDisabled?: boolean;
  snapshot: EnvSnapshot;
  checkingUpdate: boolean;
  onCheckUpdate: () => void;
  onPreviewTheme?: (mode: ThemeMode | null) => void;
  onSaved: (next: EnvSnapshot) => void;
  onClose: () => void;
  onExitApp: () => void;
}

function normalizePos(pos: string | undefined): TaskbarPosition {
  return pos === "left" ? "left" : "right";
}

function normalizeDensity(density: string | undefined): TaskbarDensity {
  return density === "compact" ? "compact" : "standard";
}

function normalizeWidgetMode(
  mode: string | undefined,
  enabled: boolean | undefined
): WidgetMode {
  if (mode === "orb" || mode === "none" || mode === "taskbar") return mode;
  return enabled === false ? "none" : "taskbar";
}

const MODIFIER_KEYS = new Set([
  "Control",
  "Shift",
  "Alt",
  "Meta",
  "AltGraph",
  "OS",
]);

const SPECIAL_CODE_MAP: Record<string, string> = {
  Space: "Space",
  Tab: "Tab",
  Home: "Home",
  End: "End",
  PageUp: "PageUp",
  PageDown: "PageDown",
  Insert: "Insert",
  ArrowUp: "Up",
  ArrowDown: "Down",
  ArrowLeft: "Left",
  ArrowRight: "Right",
  Minus: "Minus",
  Equal: "Equal",
  BracketLeft: "BracketLeft",
  BracketRight: "BracketRight",
  Backslash: "Backslash",
  Semicolon: "Semicolon",
  Quote: "Quote",
  Comma: "Comma",
  Period: "Period",
  Slash: "Slash",
  Backquote: "Backquote",
};

function mapEventCodeToShortcutKey(code: string): string | null {
  if (/^Key[A-Z]$/.test(code)) return code.slice(3);
  if (/^Digit[0-9]$/.test(code)) return code.slice(5);
  if (/^F([1-9]|1[0-2])$/.test(code)) return code;
  return SPECIAL_CODE_MAP[code] ?? null;
}

function sameProjectPath(a: string, b: string): boolean {
  const norm = (raw: string) => {
    let s = raw.trim().replace(/\//g, "\\");
    while (s.length > 1 && s.endsWith("\\") && !s.endsWith(":\\")) {
      s = s.slice(0, -1);
    }
    return s.toLowerCase();
  };
  const na = norm(a);
  const nb = norm(b);
  return na.length > 0 && na === nb;
}

export function SettingsDrawer({
  open,
  firstRun,
  escapeDisabled = false,
  snapshot,
  checkingUpdate,
  onCheckUpdate,
  onPreviewTheme,
  onSaved,
  onClose,
  onExitApp,
}: SettingsDrawerProps) {
  const [projectPath, setProjectPath] = useState("");
  const [devDb, setDevDb] = useState("app_dev");
  const [prodDb, setProdDb] = useState("app_prod");
  const [trustedDevHosts, setTrustedDevHosts] = useState<string[]>([]);
  const trustedHostsDirtyRef = useRef(false);
  const [currentPassword, setCurrentPassword] = useState("");
  const [password, setPassword] = useState("");
  const [passwordConfirm, setPasswordConfirm] = useState("");
  const [showPwd, setShowPwd] = useState(false);
  const [closeAction, setCloseAction] = useState<"exit" | "minimize">("exit");
  const [topmost, setTopmost] = useState(true);
  const [autoHideAfterSwitch, setAutoHideAfterSwitch] = useState(false);
  const [autoCheckUpdates, setAutoCheckUpdates] = useState(true);
  const [autostart, setAutostart] = useState(false);
  const [globalShortcut, setGlobalShortcut] = useState("Alt+Shift+E");
  const [shortcutRecording, setShortcutRecording] = useState(false);
  const [shortcutHint, setShortcutHint] = useState("");
  const shortcutRecordingRef = useRef(false);
  shortcutRecordingRef.current = shortcutRecording;
  const [pollMs, setPollMs] = useState(500);
  const [phpBin, setPhpBin] = useState("php");

  // Appearance theme mode ("system" | "light" | "dark")
  const [themeMode, setThemeMode] = useState<ThemeMode>("system");

  // Resident native widget settings ("orb" | "taskbar" | "none")
  const [widgetMode, setWidgetMode] = useState<WidgetMode>("taskbar");
  const [taskbarPosition, setTaskbarPosition] =
    useState<TaskbarPosition>("right");
  const [taskbarDensity, setTaskbarDensity] =
    useState<TaskbarDensity>("standard");
  const [taskbarOffsetX, setTaskbarOffsetX] = useState(0);
  const [offsetBound, setOffsetBound] = useState(300);

  const [candidates, setCandidates] = useState<DetectedProject[]>([]);
  const [detectMsg, setDetectMsg] = useState("");
  const [detectOk, setDetectOk] = useState<boolean | null>(null);
  const [errorText, setErrorText] = useState("");
  const [saving, setSaving] = useState(false);
  const wasOpenRef = useRef(false);
  const mountedRef = useRef(true);
  const firstRunRef = useRef(firstRun);
  firstRunRef.current = firstRun;
  const savingRef = useRef(false);
  const detectSeqRef = useRef(0);
  const taskbarPreviewDirtyRef = useRef(false);
  const taskbarThrottleRef = useRef<number | null>(null);
  const throttledTaskbarRef = useRef<WidgetPreviewState | null>(null);
  const queuedTaskbarRef = useRef<WidgetPreviewState | null>(null);
  const taskbarQueueInFlightRef = useRef<Promise<void> | null>(null);

  const initialTaskbarRef = useRef<WidgetPreviewState>({
    mode: "taskbar",
    position: "right",
    density: "standard",
    offset_x: 0,
  });

  const clearTaskbarTimer = useCallback(() => {
    if (taskbarThrottleRef.current !== null) {
      window.clearTimeout(taskbarThrottleRef.current);
      taskbarThrottleRef.current = null;
    }
    throttledTaskbarRef.current = null;
  }, []);

  const drainTaskbarQueue = useCallback(() => {
    if (taskbarQueueInFlightRef.current) return;
    const runner = (async () => {
      try {
        while (queuedTaskbarRef.current) {
          const nextPayload = queuedTaskbarRef.current;
          queuedTaskbarRef.current = null;
          try {
            await api.updateTaskbarSettings({
              mode: nextPayload.mode,
              enabled: nextPayload.mode === "taskbar",
              position: nextPayload.position,
              density: nextPayload.density,
              offset_x: nextPayload.offset_x,
              persist: false,
            });
          } catch {
            // Non-fatal live preview / rollback error; surfaced if save fails
          }
        }
      } finally {
        taskbarQueueInFlightRef.current = null;
        if (queuedTaskbarRef.current) {
          drainTaskbarQueue();
        }
      }
    })();
    taskbarQueueInFlightRef.current = runner;
  }, []);

  const enqueueTaskbarPreview = useCallback(
    (payload: WidgetPreviewState) => {
      queuedTaskbarRef.current = payload;
      drainTaskbarQueue();
    },
    [drainTaskbarQueue]
  );

  const revertTaskbarPreviewIfDirty = useCallback(() => {
    clearTaskbarTimer();
    if (!firstRunRef.current && !savingRef.current && taskbarPreviewDirtyRef.current) {
      taskbarPreviewDirtyRef.current = false;
      enqueueTaskbarPreview({ ...initialTaskbarRef.current });
    }
  }, [clearTaskbarTimer, enqueueTaskbarPreview]);

  const previewTaskbar = useCallback(
    (next: WidgetPreviewState, immediate = false) => {
      if (firstRunRef.current || savingRef.current) return;
      taskbarPreviewDirtyRef.current = true;
      if (immediate) {
        clearTaskbarTimer();
        enqueueTaskbarPreview(next);
        return;
      }
      throttledTaskbarRef.current = next;
      if (taskbarThrottleRef.current === null) {
        taskbarThrottleRef.current = window.setTimeout(() => {
          taskbarThrottleRef.current = null;
          const payload = throttledTaskbarRef.current;
          throttledTaskbarRef.current = null;
          if (payload) {
            enqueueTaskbarPreview(payload);
          }
        }, 60);
      }
    },
    [clearTaskbarTimer, enqueueTaskbarPreview]
  );

  const handleCancel = useCallback(() => {
    revertTaskbarPreviewIfDirty();
    onPreviewTheme?.(null);
    onClose();
  }, [revertTaskbarPreviewIfDirty, onPreviewTheme, onClose]);

  useEffect(() => {
    const justOpened = open && !wasOpenRef.current;
    const justClosed = !open && wasOpenRef.current;
    wasOpenRef.current = open;
    if (justClosed) {
      detectSeqRef.current += 1;
      revertTaskbarPreviewIfDirty();
      onPreviewTheme?.(null);
      return;
    }
    if (justOpened) {
      detectSeqRef.current += 1;
      taskbarPreviewDirtyRef.current = false;
      setThemeMode(normalizeThemeMode(snapshot.theme_mode));
      setProjectPath(snapshot.project_path || "");
      setDevDb(snapshot.dev_db || "app_dev");
      setProdDb(snapshot.prod_db || "app_prod");
      setTrustedDevHosts(snapshot.trusted_dev_hosts ?? []);
      trustedHostsDirtyRef.current = false;
      setCurrentPassword("");
      setPassword("");
      setPasswordConfirm("");
      setShowPwd(false);
      setCloseAction(
        snapshot.close_action === "minimize" ? "minimize" : "exit"
      );
      setTopmost(snapshot.topmost);
      setAutoHideAfterSwitch(snapshot.auto_hide_after_switch ?? false);
      setAutoCheckUpdates(snapshot.auto_check_updates ?? true);
      setAutostart(snapshot.autostart);
      setGlobalShortcut(snapshot.global_shortcut ?? "Alt+Shift+E");
      setShortcutRecording(false);
      setShortcutHint("");
      setPollMs(snapshot.poll_ms || 500);
      setPhpBin(snapshot.php_bin || "php");

      const initMode = normalizeWidgetMode(
        snapshot.widget_mode,
        snapshot.taskbar_enabled
      );
      const initPos = normalizePos(snapshot.taskbar_position);
      const initDensity = normalizeDensity(snapshot.taskbar_density);
      const initOffset = Math.max(
        -600,
        Math.min(600, Math.round(snapshot.taskbar_offset_x ?? 0))
      );
      initialTaskbarRef.current = {
        mode: initMode,
        position: initPos,
        density: initDensity,
        offset_x: initOffset,
      };
      setWidgetMode(initMode);
      setTaskbarPosition(initPos);
      setTaskbarDensity(initDensity);
      setTaskbarOffsetX(initOffset);
      setOffsetBound(Math.max(300, Math.abs(initOffset)));

      setErrorText(snapshot.config_error || "");
      setCandidates([]);
      setDetectMsg("");
      setDetectOk(null);
      if (snapshot.project_path) {
        void runDetect(snapshot.project_path, true);
      }
    }
  }, [open, snapshot, revertTaskbarPreviewIfDirty, onPreviewTheme]);

  useEffect(() => {
    if (!open || trustedHostsDirtyRef.current) return;
    setTrustedDevHosts(snapshot.trusted_dev_hosts ?? []);
  }, [open, snapshot.trusted_dev_hosts]);

  useEffect(() => {
    if (!open || firstRun || escapeDisabled) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.defaultPrevented || shortcutRecordingRef.current) return;
      if (e.key === "Escape" && !saving) handleCancel();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [open, firstRun, escapeDisabled, saving, handleCancel]);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      revertTaskbarPreviewIfDirty();
    };
  }, [revertTaskbarPreviewIfDirty]);

  const runDetect = async (targetPath: string, silent = false) => {
    const trimmed = targetPath.trim();
    const seq = ++detectSeqRef.current;
    if (!trimmed) {
      if (!silent) {
        setDetectOk(false);
        setDetectMsg("请输入或选择目录。");
      }
      return;
    }
    try {
      const res = await api.detectLaravelProjects(trimmed);
      if (seq !== detectSeqRef.current) return;
      setDetectOk(res.ok);
      setDetectMsg(res.message);
      setCandidates(res.candidates);
      if (res.ok && res.candidates.length === 1) {
        setProjectPath(res.candidates[0].path);
        if (!silent) setErrorText("");
      }
    } catch (err) {
      if (seq !== detectSeqRef.current) return;
      if (!silent) {
        setDetectOk(false);
        setDetectMsg(String(err));
      }
    }
  };

  const handleBrowse = async () => {
    try {
      const selected = await openDialog({
        directory: true,
        multiple: false,
        title: "选择 Laravel 项目目录或工作区目录",
        defaultPath: projectPath || undefined,
      });
      if (typeof selected === "string" && selected) {
        setProjectPath(selected);
        await runDetect(selected);
      }
    } catch (err) {
      setErrorText(`打开目录选择器失败：${String(err)}`);
    }
  };

  const handleSave = async (e: React.FormEvent) => {
    e.preventDefault();
    if (savingRef.current) return;
    savingRef.current = true;
    clearTaskbarTimer();
    queuedTaskbarRef.current = null;
    setErrorText("");
    setSaving(true);
    try {
      // Wait for any in-flight live preview request to finish before saving so
      // an older preview can never acquire backend config_io_lock after saveSettings.
      if (taskbarQueueInFlightRef.current) {
        await taskbarQueueInFlightRef.current;
      }
      const updated = await api.saveSettings({
        project_path: projectPath.trim(),
        dev_db: devDb.trim(),
        prod_db: prodDb.trim(),
        current_password: currentPassword,
        password,
        password_confirm: passwordConfirm,
        close_action: closeAction,
        topmost,
        poll_ms: Math.max(100, Math.min(5000, Number(pollMs) || 500)),
        php_bin: phpBin.trim() || "php",
        auto_hide_after_switch: autoHideAfterSwitch,
        auto_check_updates: autoCheckUpdates,
        autostart,
        global_shortcut: globalShortcut.trim(),
        theme_mode: themeMode,
        widget_mode: widgetMode,
        taskbar_enabled: widgetMode === "taskbar",
        taskbar_position: taskbarPosition,
        taskbar_density: taskbarDensity,
        taskbar_offset_x: Math.max(-600, Math.min(600, taskbarOffsetX)),
        ...(sameProjectPath(projectPath, snapshot.project_path)
          ? { trusted_dev_hosts: trustedDevHosts }
          : {}),
      });
      taskbarPreviewDirtyRef.current = false;
      onSaved(updated);
    } catch (err) {
      savingRef.current = false;
      if (!mountedRef.current || !wasOpenRef.current) {
        revertTaskbarPreviewIfDirty();
      } else {
        setErrorText(String(err));
      }
    } finally {
      savingRef.current = false;
      if (mountedRef.current) {
        setSaving(false);
      }
    }
  };

  if (!open) return null;

  return (
    <div className="fixed inset-0 z-40 bg-canvas/98 backdrop-blur-md flex flex-col text-ink">
      {/* Header (draggable) */}
      <div
        data-tauri-drag-region
        className="h-12 shrink-0 px-4 border-b border-hairline bg-surface/90 dark:bg-canvas/90 flex items-center justify-between select-none"
      >
        <div
          data-tauri-drag-region
          className="flex items-center gap-2 pointer-events-none"
        >
          <Settings className="w-4 h-4 text-emerald-600 dark:text-emerald-400" />
          <span className="text-[14px] font-semibold text-ink">
            {firstRun ? "欢迎使用 EnvGuard · 首次配置" : "EnvGuard 设置"}
          </span>
        </div>
        {!firstRun && (
          <button
            type="button"
            onClick={handleCancel}
            disabled={saving}
            className="pressable h-8 w-8 rounded-md text-ink-muted hover:text-ink hover:bg-hover flex items-center justify-center cursor-pointer"
          >
            <X className="w-4 h-4" />
          </button>
        )}
      </div>

      {/* Form Wrapper with Sticky Footer */}
      <form
        onSubmit={handleSave}
        className="flex-1 flex flex-col min-h-0 text-[13px]"
      >
        <div className="flex-1 overflow-y-auto px-4 py-3.5 space-y-3">
          {/* Section 1: Laravel Path */}
          <section className="rounded-xl bg-surface border border-transparent shadow-card dark:border-hairline p-3.5 space-y-2.5">
            <div className="text-[12px] font-medium text-ink-secondary">
              Laravel 项目目录（支持本地与 WSL UNC 路径）
            </div>
            <div className="flex gap-1.5">
              <input
                type="text"
                value={projectPath}
                onChange={(e) => {
                  detectSeqRef.current += 1;
                  setProjectPath(e.target.value);
                }}
                placeholder="例如 \\wsl.localhost\Ubuntu-22.04\home\..."
                className="flex-1 min-w-0 h-9 px-3 rounded-lg bg-recessed border border-hairline-strong focus:border-emerald-500 dark:focus:border-emerald-400/60 focus:outline-none font-mono-code text-[12px] text-ink placeholder:text-ink-subtle"
              />
              <button
                type="button"
                onClick={() => void handleBrowse()}
                className="pressable h-9 px-3 rounded-lg bg-recessed hover:bg-hover border border-hairline text-[12px] text-ink-secondary hover:text-ink flex items-center gap-1.5 shrink-0 cursor-pointer"
              >
                <FolderSearch className="w-3.5 h-3.5" />
                <span>浏览</span>
              </button>
              <button
                type="button"
                onClick={() => void runDetect(projectPath)}
                className="pressable h-9 px-3 rounded-lg bg-emerald-50 hover:bg-emerald-100 text-emerald-700 border border-emerald-300 dark:bg-emerald-500/15 dark:hover:bg-emerald-500/25 dark:text-emerald-300 dark:border-emerald-400/35 text-[12px] font-medium flex items-center gap-1.5 shrink-0 cursor-pointer"
              >
                <Search className="w-3.5 h-3.5" />
                <span>检测</span>
              </button>
            </div>

            {detectMsg && !(detectOk && candidates.length === 1) && (
              <div
                className={`text-[12px] ${
                  detectOk
                    ? "text-emerald-700 dark:text-emerald-300/90"
                    : "text-amber-700 dark:text-amber-300/90"
                }`}
              >
                {detectMsg}
              </div>
            )}

            {candidates.length > 0 && (
              <div className="space-y-1.5 pt-0.5">
                {candidates.map((cand) => {
                  const selected = cand.path === projectPath;
                  return (
                    <button
                      key={cand.path}
                      type="button"
                      onClick={() => {
                        detectSeqRef.current += 1;
                        setProjectPath(cand.path);
                      }}
                      className={`pressable w-full text-left px-3 py-2 rounded-lg border cursor-pointer ${
                        selected
                          ? "bg-emerald-50 border-emerald-400/70 dark:bg-emerald-500/12 dark:border-emerald-400/45"
                          : "bg-recessed border-hairline hover:border-hairline-strong"
                      }`}
                    >
                      <div className="flex items-center justify-between gap-2">
                        <div className="flex items-center gap-1.5 min-w-0">
                          {selected && (
                            <Check className="w-3.5 h-3.5 text-emerald-600 dark:text-emerald-400 shrink-0" />
                          )}
                          <span className="text-[13px] font-medium text-ink truncate">
                            {cand.name}
                          </span>
                          {cand.is_wsl && (
                            <span className="text-[10px] px-1.5 py-0.5 rounded-md bg-sky-50 text-sky-700 border border-sky-200 dark:bg-sky-500/20 dark:text-sky-300 dark:border-sky-400/30">
                              WSL
                            </span>
                          )}
                        </div>
                        <span className="font-mono-code text-[12px] text-ink-secondary truncate max-w-[175px]">
                          DB: {cand.current_db}
                        </span>
                      </div>
                    </button>
                  );
                })}
              </div>
            )}
          </section>

          {/* Section 2: DB Names */}
          <section className="rounded-xl bg-surface border border-transparent shadow-card dark:border-hairline p-3.5 space-y-3">
            <div className="grid grid-cols-2 gap-3">
              <div className="space-y-1.5">
                <label className="text-[12px] font-medium text-emerald-700 dark:text-emerald-300/90">
                  开发库名 (DB_DATABASE)
                </label>
                <input
                  type="text"
                  value={devDb}
                  onChange={(e) => setDevDb(e.target.value)}
                  className="w-full h-9 px-3 rounded-lg bg-recessed border border-hairline-strong focus:border-emerald-500 dark:focus:border-emerald-400/60 focus:outline-none font-mono-code text-[12px] text-ink"
                />
              </div>
              <div className="space-y-1.5">
                <label className="text-[12px] font-medium text-rose-700 dark:text-rose-300">
                  生产库名 (DB_DATABASE)
                </label>
                <input
                  type="text"
                  value={prodDb}
                  onChange={(e) => setProdDb(e.target.value)}
                  className="w-full h-9 px-3 rounded-lg bg-recessed border border-hairline-strong focus:border-rose-500 dark:focus:border-rose-400/60 focus:outline-none font-mono-code text-[12px] text-ink"
                />
              </div>
            </div>

            {trustedDevHosts.length > 0 &&
              sameProjectPath(projectPath, snapshot.project_path) && (
                <div className="pt-2.5 border-t border-hairline space-y-1.5">
                  <div className="flex items-center justify-between gap-2 text-[12px]">
                    <span className="text-ink-secondary">
                      已信任的远程开发主机（不触发混配告警）
                    </span>
                    <span className="text-[11px] text-ink-muted tabular-nums">
                      {trustedDevHosts.length} 项
                    </span>
                  </div>
                  <div className="flex flex-wrap gap-1.5">
                    {trustedDevHosts.map((host) => (
                      <span
                        key={host}
                        className="inline-flex items-center gap-1 h-6 pl-2 pr-1 rounded-md bg-recessed border border-hairline font-mono-code text-[11px] text-ink-secondary"
                      >
                        <span>{host}</span>
                        <button
                          type="button"
                          onClick={() => {
                            trustedHostsDirtyRef.current = true;
                            setTrustedDevHosts((prev) =>
                              prev.filter((item) => item !== host)
                            );
                          }}
                          title={`移除信任主机 ${host}`}
                          className="h-4 w-4 rounded flex items-center justify-center text-ink-muted hover:text-rose-600 hover:bg-rose-500/12 cursor-pointer"
                        >
                          <X className="w-3 h-3" />
                        </button>
                      </span>
                    ))}
                  </div>
                </div>
              )}
          </section>

          {/* Section 3: Switch Password */}
          <section className="rounded-xl bg-surface border border-transparent shadow-card dark:border-hairline p-3.5 space-y-2.5">
            <div className="flex items-center justify-between">
              <span className="text-[12px] text-ink-secondary">
                {snapshot.has_password
                  ? "生产切换密码（已设置，留空保持不变）"
                  : "生产切换密码（首次必填，至少 4 位）"}
              </span>
              <button
                type="button"
                onClick={() => setShowPwd((v) => !v)}
                className="text-[12px] text-ink-muted hover:text-ink flex items-center gap-1 cursor-pointer"
              >
                {showPwd ? (
                  <EyeOff className="w-3.5 h-3.5" />
                ) : (
                  <Eye className="w-3.5 h-3.5" />
                )}
                <span>{showPwd ? "隐藏" : "显示"}</span>
              </button>
            </div>
            {snapshot.has_password && (
              <input
                type={showPwd ? "text" : "password"}
                value={currentPassword}
                onChange={(e) => setCurrentPassword(e.target.value)}
                placeholder="当前切换密码（修改密码时必填）"
                className="w-full h-9 px-3 rounded-lg bg-recessed border border-hairline-strong focus:border-ink-muted focus:outline-none text-[13px] text-ink placeholder:text-ink-subtle"
              />
            )}
            <div className="grid grid-cols-2 gap-2.5">
              <input
                type={showPwd ? "text" : "password"}
                value={password}
                onChange={(e) => setPassword(e.target.value)}
                placeholder={
                  snapshot.has_password ? "输入新密码（可选）" : "输入密码"
                }
                className="h-9 px-3 rounded-lg bg-recessed border border-hairline-strong focus:border-ink-muted focus:outline-none text-[13px] text-ink placeholder:text-ink-subtle"
              />
              <input
                type={showPwd ? "text" : "password"}
                value={passwordConfirm}
                onChange={(e) => setPasswordConfirm(e.target.value)}
                placeholder="再次确认密码"
                className="h-9 px-3 rounded-lg bg-recessed border border-hairline-strong focus:border-ink-muted focus:outline-none text-[13px] text-ink placeholder:text-ink-subtle"
              />
            </div>
          </section>

          {/* Section 3.5: Appearance Theme */}
          <section className="rounded-xl bg-surface border border-transparent shadow-card dark:border-hairline p-3.5 space-y-2.5">
            <div className="flex items-center justify-between gap-2">
              <span className="text-[13px] font-semibold text-ink">
                界面外观主题
              </span>
              <span className="text-[12px] text-ink-muted">
                默认跟随 Windows 浅/深主题
              </span>
            </div>
            <div className="grid grid-cols-3 gap-1 p-1 rounded-xl bg-recessed border border-hairline">
              {(
                [
                  { id: "system", label: "跟随系统", Icon: Monitor },
                  { id: "light", label: "瓷白浅色", Icon: Sun },
                  { id: "dark", label: "曜石暗色", Icon: Moon },
                ] as const
              ).map(({ id, label, Icon }) => {
                const active = themeMode === id;
                return (
                  <button
                    key={id}
                    type="button"
                    onClick={() => {
                      setThemeMode(id);
                      onPreviewTheme?.(id);
                    }}
                    className={`pressable h-9 rounded-lg px-2 flex items-center justify-center gap-1.5 text-[12px] font-medium cursor-pointer border ${
                      active
                        ? "bg-surface text-emerald-700 border-emerald-500/40 shadow-control font-semibold dark:bg-emerald-500/16 dark:border-emerald-400/45 dark:text-emerald-200"
                        : "bg-transparent border-transparent text-ink-secondary hover:bg-surface/65 hover:text-ink dark:hover:bg-hover"
                    }`}
                  >
                    <Icon className="w-3.5 h-3.5 shrink-0" />
                    <span>{label}</span>
                  </button>
                );
              })}
            </div>
          </section>

          {/* Section 4: Native Resident Widget */}
          <section className="rounded-xl bg-surface border border-transparent shadow-card dark:border-hairline p-3.5 space-y-2.5">
            <div className="flex items-center justify-between gap-2">
              <div className="flex items-center gap-2">
                <LayoutPanelTop className="w-4 h-4 text-emerald-600 dark:text-emerald-400" />
                <span className="text-[13px] font-semibold text-ink">
                  常驻状态组件
                </span>
                <span className="text-[11px] px-2 py-0.5 rounded-md bg-emerald-50 text-emerald-700 border border-emerald-200 dark:bg-emerald-500/12 dark:text-emerald-300 dark:border-emerald-400/25">
                  原生 Win32 · 零额外内存
                </span>
              </div>
            </div>

            {/* 3-Way Resident Mode Selector */}
            <div className="grid grid-cols-3 gap-1 p-1 rounded-xl bg-recessed border border-hairline">
              {(
                [
                  {
                    id: "orb",
                    title: "桌面小球",
                    desc: "自由拖拽，不占任务栏",
                  },
                  {
                    id: "taskbar",
                    title: "任务栏胶囊",
                    desc: "嵌入任务栏常驻显示",
                  },
                  {
                    id: "none",
                    title: "仅系统托盘",
                    desc: "单击托盘弹快捷面板",
                  },
                ] as const
              ).map((opt) => {
                const active = widgetMode === opt.id;
                return (
                  <button
                    key={opt.id}
                    type="button"
                    onClick={() => {
                      setWidgetMode(opt.id);
                      previewTaskbar(
                        {
                          mode: opt.id,
                          position: taskbarPosition,
                          density: taskbarDensity,
                          offset_x: taskbarOffsetX,
                        },
                        true
                      );
                    }}
                    className={`pressable rounded-lg px-2.5 py-2 text-left cursor-pointer border ${
                      active
                        ? "bg-surface border-emerald-500/40 text-emerald-700 shadow-control dark:bg-emerald-500/16 dark:border-emerald-400/45 dark:text-emerald-200"
                        : "bg-transparent border-transparent text-ink-secondary hover:bg-surface/65 hover:text-ink dark:hover:bg-hover"
                    }`}
                  >
                    <div className="text-[12px] font-semibold leading-tight">
                      {opt.title}
                    </div>
                    <div className="text-[11px] text-ink-muted mt-0.5 leading-snug">
                      {opt.desc}
                    </div>
                  </button>
                );
              })}
            </div>

            {widgetMode === "orb" && (
              <div className="text-[12px] text-ink-muted leading-relaxed pt-0.5">
                桌面小球采用原生 Win32 分层绘制（0 额外 WebView2 进程）。支持自由拖拽并自动记忆位置；单击弹出快捷切换面板，双击打开完整主窗口，右键可快捷操作。
              </div>
            )}

            {widgetMode === "none" && (
              <div className="text-[12px] text-ink-muted leading-relaxed pt-0.5">
                已隐藏桌面与任务栏组件。任何时候单击系统托盘图标即可弹出快捷管理面板，双击打开完整主窗口。
              </div>
            )}

            {widgetMode === "taskbar" && (
              <div className="space-y-2.5 pt-2 border-t border-hairline">
                <div className="grid grid-cols-2 gap-3">
                  <div className="space-y-1.5">
                    <label className="text-[12px] text-ink-muted">
                      停靠位置
                    </label>
                    <div className="grid grid-cols-2 gap-1 p-0.5 rounded-lg bg-recessed border border-hairline">
                      {(
                        [
                          { id: "right", label: "托盘左侧" },
                          { id: "left", label: "任务栏左侧" },
                        ] as const
                      ).map((opt) => (
                        <button
                          key={opt.id}
                          type="button"
                          onClick={() => {
                            setTaskbarPosition(opt.id);
                            previewTaskbar(
                              {
                                mode: widgetMode,
                                position: opt.id,
                                density: taskbarDensity,
                                offset_x: taskbarOffsetX,
                              },
                              true
                            );
                          }}
                          className={`pressable h-8 rounded-md text-[12px] font-medium cursor-pointer ${
                            taskbarPosition === opt.id
                              ? "bg-surface text-emerald-700 border border-emerald-500/40 shadow-control dark:bg-emerald-500/18 dark:text-emerald-200 dark:border-emerald-400/40"
                              : "text-ink-muted hover:text-ink border border-transparent"
                          }`}
                        >
                          {opt.label}
                        </button>
                      ))}
                    </div>
                  </div>

                  <div className="space-y-1.5">
                    <label className="text-[12px] text-ink-muted">
                      胶囊密度
                    </label>
                    <div className="grid grid-cols-2 gap-1 p-0.5 rounded-lg bg-recessed border border-hairline">
                      {(
                        [
                          { id: "standard", label: "标准" },
                          { id: "compact", label: "极简" },
                        ] as const
                      ).map((opt) => (
                        <button
                          key={opt.id}
                          type="button"
                          onClick={() => {
                            setTaskbarDensity(opt.id);
                            previewTaskbar(
                              {
                                mode: widgetMode,
                                position: taskbarPosition,
                                density: opt.id,
                                offset_x: taskbarOffsetX,
                              },
                              true
                            );
                          }}
                          className={`pressable h-8 rounded-md text-[12px] font-medium cursor-pointer ${
                            taskbarDensity === opt.id
                              ? "bg-surface text-emerald-700 border border-emerald-500/40 shadow-control dark:bg-emerald-500/18 dark:text-emerald-200 dark:border-emerald-400/40"
                              : "text-ink-muted hover:text-ink border border-transparent"
                          }`}
                        >
                          {opt.label}
                        </button>
                      ))}
                    </div>
                  </div>
                </div>

                {/* Horizontal Fine-tuning Offset Slider */}
                <div className="space-y-1.5">
                  <div className="flex items-center justify-between text-[12px] text-ink-muted">
                    <span>水平位置微调（避让任务栏其它组件）</span>
                    <div className="flex items-center gap-1.5">
                      <span className="font-mono-code tabular-nums text-emerald-700 dark:text-emerald-300">
                        {taskbarOffsetX > 0
                          ? `+${taskbarOffsetX}px`
                          : `${taskbarOffsetX}px`}
                      </span>
                      {taskbarOffsetX !== 0 && (
                        <button
                          type="button"
                          onClick={() => {
                            setTaskbarOffsetX(0);
                            previewTaskbar(
                              {
                                mode: widgetMode,
                                position: taskbarPosition,
                                density: taskbarDensity,
                                offset_x: 0,
                              },
                              true
                            );
                          }}
                          title="重置为默认居中偏移 (0px)"
                          className="pressable h-6 px-2 rounded-md bg-recessed hover:bg-hover border border-hairline text-ink-secondary text-[11px] flex items-center gap-1 cursor-pointer"
                        >
                          <RotateCcw className="w-3 h-3" />
                          <span>归零</span>
                        </button>
                      )}
                    </div>
                  </div>
                  <input
                    type="range"
                    min={-offsetBound}
                    max={offsetBound}
                    step={4}
                    value={taskbarOffsetX}
                    onChange={(e) => {
                      const val = Number(e.target.value);
                      setTaskbarOffsetX(val);
                      previewTaskbar(
                        {
                          mode: widgetMode,
                          position: taskbarPosition,
                          density: taskbarDensity,
                          offset_x: val,
                        },
                        false
                      );
                    }}
                    className="w-full accent-emerald-600 dark:accent-emerald-400 cursor-pointer h-1.5"
                  />
                </div>
              </div>
            )}
          </section>

          {/* Section 5: Window & Global Shortcut */}
          <section className="rounded-xl bg-surface border border-transparent shadow-card dark:border-hairline p-3.5 space-y-3">
            <div className="flex items-center gap-1.5 text-[13px] font-semibold text-ink">
              <Keyboard className="w-4 h-4 text-emerald-600 dark:text-emerald-400 shrink-0" />
              <span>窗口与快捷键</span>
            </div>

            <div className="space-y-1.5">
              <label className="text-[12px] text-ink-secondary">
                关闭按钮行为
              </label>
              <select
                value={closeAction}
                onChange={(e) =>
                  setCloseAction(
                    e.target.value === "minimize" ? "minimize" : "exit"
                  )
                }
                className="w-full h-9 px-2.5 rounded-lg bg-recessed border border-hairline-strong text-[12px] text-ink focus:outline-none"
              >
                <option value="exit">彻底退出</option>
                <option value="minimize">收起到任务栏 / 托盘</option>
              </select>
            </div>

            <div className="space-y-1.5">
              <div className="flex items-center justify-between gap-2">
                <label className="text-[12px] text-ink-secondary">
                  全局呼出 / 收起快捷键
                </label>
                {shortcutRecording ? (
                  <span className="text-[11px] text-emerald-700 dark:text-emerald-300">
                    请直接按下组合键（Esc 取消）
                  </span>
                ) : globalShortcut.trim() !==
                  (snapshot.global_shortcut ?? "").trim() ? (
                  <span className="text-[11px] text-ink-muted">
                    待保存生效
                  </span>
                ) : snapshot.shortcut_error ? (
                  <span
                    className="text-[11px] text-amber-700 dark:text-amber-300 truncate max-w-[200px]"
                    title={snapshot.shortcut_error}
                  >
                    未生效：{snapshot.shortcut_error}
                  </span>
                ) : snapshot.shortcut_active && globalShortcut.trim() ? (
                  <span className="text-[11px] text-emerald-700 dark:text-emerald-300/90">
                    已生效
                  </span>
                ) : null}
              </div>

              <input
                type="text"
                readOnly
                value={globalShortcut}
                onFocus={() => {
                  setShortcutRecording(true);
                  setShortcutHint("");
                }}
                onBlur={() => {
                  setShortcutRecording(false);
                  setShortcutHint("");
                }}
                onKeyDown={(e) => {
                  if (e.key === "Tab" && !e.ctrlKey && !e.altKey && !e.metaKey) {
                    return;
                  }
                  if (e.key === "Escape") {
                    e.preventDefault();
                    e.stopPropagation();
                    setShortcutRecording(false);
                    setShortcutHint("");
                    e.currentTarget.blur();
                    return;
                  }
                  if (
                    (e.key === "Backspace" || e.key === "Delete") &&
                    !e.ctrlKey &&
                    !e.altKey &&
                    !e.shiftKey &&
                    !e.metaKey
                  ) {
                    e.preventDefault();
                    setGlobalShortcut("");
                    setShortcutHint("");
                    return;
                  }
                  if (MODIFIER_KEYS.has(e.key)) {
                    e.preventDefault();
                    return;
                  }
                  e.preventDefault();
                  const key = mapEventCodeToShortcutKey(e.code);
                  if (!key) {
                    setShortcutHint("暂不支持此按键，请使用字母、数字或 F1-F12");
                    return;
                  }
                  const hasPrimaryModifier =
                    e.ctrlKey || e.altKey || e.metaKey;
                  const isFnKey = /^F([1-9]|1[0-2])$/.test(key);
                  if (!hasPrimaryModifier && !isFnKey) {
                    setShortcutHint("请搭配 Ctrl / Alt / Win 组合键使用");
                    return;
                  }
                  const parts: string[] = [];
                  if (e.ctrlKey) parts.push("Ctrl");
                  if (e.altKey) parts.push("Alt");
                  if (e.shiftKey) parts.push("Shift");
                  if (e.metaKey) parts.push("Super");
                  parts.push(key);
                  setGlobalShortcut(parts.join("+"));
                  setShortcutHint("");
                  setShortcutRecording(false);
                  e.currentTarget.blur();
                }}
                placeholder={
                  shortcutRecording
                    ? "请按下组合键（如 Alt+Shift+E），Backspace 清空"
                    : "点击此处按下组合键录制（留空关闭）"
                }
                className={`w-full h-9 px-3 rounded-lg bg-recessed border text-[12px] font-mono-code text-ink placeholder:text-ink-subtle focus:outline-none cursor-pointer transition-colors ${
                  shortcutRecording
                    ? "border-emerald-500 ring-2 ring-emerald-500/20 dark:border-emerald-400 dark:ring-emerald-400/20"
                    : "border-hairline-strong hover:border-ink-subtle"
                }`}
              />

              {shortcutHint && (
                <p className="text-[11px] text-amber-700 dark:text-amber-300">
                  {shortcutHint}
                </p>
              )}

              <div className="flex flex-wrap items-center gap-1.5">
                <span className="text-[11px] text-ink-subtle">快捷预设：</span>
                {["Alt+Shift+E", "Ctrl+Alt+E", ""].map((preset) => (
                  <button
                    key={preset || "off"}
                    type="button"
                    onClick={() => {
                      setGlobalShortcut(preset);
                      setShortcutHint("");
                    }}
                    className={`pressable h-6 px-2 rounded-md text-[11px] border cursor-pointer shrink-0 ${
                      globalShortcut.trim() === preset
                        ? "bg-emerald-50 border-emerald-400 text-emerald-700 font-medium dark:bg-emerald-500/18 dark:border-emerald-400/45 dark:text-emerald-300"
                        : "bg-recessed border-hairline text-ink-secondary hover:text-ink hover:bg-hover"
                    }`}
                  >
                    {preset || "清空"}
                  </button>
                ))}
              </div>
            </div>

            <div className="space-y-2 pt-2 border-t border-hairline">
              <label className="flex items-center gap-2 text-[12px] text-ink-secondary cursor-pointer">
                <input
                  type="checkbox"
                  checked={topmost}
                  onChange={(e) => setTopmost(e.target.checked)}
                  className="accent-emerald-600 dark:accent-emerald-400"
                />
                <span>主面板保持置顶</span>
              </label>
              <label className="flex items-center gap-2 text-[12px] text-ink-secondary cursor-pointer">
                <input
                  type="checkbox"
                  checked={autoHideAfterSwitch}
                  onChange={(e) => setAutoHideAfterSwitch(e.target.checked)}
                  className="accent-emerald-600 dark:accent-emerald-400"
                />
                <span>切换后自动收起到任务栏</span>
              </label>
            </div>
          </section>

          {/* Section 6: Runtime Environment & Updates */}
          <section className="rounded-xl bg-surface border border-transparent shadow-card dark:border-hairline p-3.5 space-y-3">
            <div className="flex items-center gap-1.5 text-[13px] font-semibold text-ink">
              <Terminal className="w-4 h-4 text-emerald-600 dark:text-emerald-400 shrink-0" />
              <span>运行环境与更新</span>
            </div>

            <div className="grid grid-cols-2 gap-3">
              <div className="space-y-1.5">
                <label className="text-[12px] text-ink-secondary">
                  WSL 轮询周期 (ms)
                </label>
                <input
                  type="number"
                  min={100}
                  max={5000}
                  step={50}
                  value={pollMs}
                  onChange={(e) => setPollMs(Number(e.target.value))}
                  className="w-full h-9 px-3 rounded-lg bg-recessed border border-hairline-strong text-[12px] font-mono-code tabular-nums text-ink focus:outline-none"
                />
              </div>
              <div className="space-y-1.5">
                <label className="text-[12px] text-ink-secondary">
                  PHP 可执行文件
                </label>
                <input
                  type="text"
                  value={phpBin}
                  onChange={(e) => setPhpBin(e.target.value)}
                  title="WSL 路径将自动通过 wsl.exe 执行"
                  placeholder="php"
                  className="w-full h-9 px-3 rounded-lg bg-recessed border border-hairline-strong text-[12px] font-mono-code text-ink focus:outline-none"
                />
              </div>
            </div>
            <p className="text-[11px] text-ink-subtle -mt-1">
              WSL 路径项目将自动通过 wsl.exe 调用 PHP 执行清缓存。
            </p>

            <div className="space-y-2 pt-2 border-t border-hairline">
              <label className="flex items-center gap-2 text-[12px] text-ink-secondary cursor-pointer">
                <input
                  type="checkbox"
                  checked={autostart}
                  onChange={(e) => setAutostart(e.target.checked)}
                  className="accent-emerald-600 dark:accent-emerald-400"
                />
                <span>开机自动启动 EnvGuard（随 Windows 登录启动）</span>
              </label>
              <label className="flex items-center gap-2 text-[12px] text-ink-secondary cursor-pointer">
                <input
                  type="checkbox"
                  checked={autoCheckUpdates}
                  onChange={(e) => setAutoCheckUpdates(e.target.checked)}
                  className="accent-emerald-600 dark:accent-emerald-400"
                />
                <span>自动检查 GitHub 新版本（启动及每小时静默复查）</span>
              </label>
            </div>

            <div className="pt-2.5 border-t border-hairline flex items-center justify-between gap-2">
              <div className="flex items-center gap-2 text-[12px] text-ink-muted">
                <span>当前版本</span>
                <span className="font-mono-code tabular-nums text-ink">
                  v{snapshot.app_version}
                </span>
                <span className="text-[11px] px-1.5 py-0.5 rounded-md bg-recessed border border-hairline text-ink-secondary">
                  {snapshot.is_portable ? "便携版" : "安装版"}
                </span>
              </div>
              <button
                type="button"
                disabled={checkingUpdate}
                onClick={onCheckUpdate}
                className="pressable h-8 px-3 rounded-lg bg-recessed hover:bg-hover border border-hairline disabled:opacity-45 text-[12px] text-ink-secondary hover:text-ink flex items-center gap-1.5 cursor-pointer shrink-0"
              >
                <RefreshCw
                  className={`w-3.5 h-3.5 ${checkingUpdate ? "animate-spin text-emerald-600 dark:text-emerald-400" : ""}`}
                />
                <span>{checkingUpdate ? "检查中…" : "检查更新"}</span>
              </button>
            </div>
          </section>

          {errorText && (
            <div className="rounded-lg bg-rose-50 border border-rose-300 dark:bg-rose-500/15 dark:border-rose-400/35 px-3 py-2 text-[12px] text-rose-700 dark:text-rose-200">
              {errorText}
            </div>
          )}
        </div>

        {/* Sticky Footer Buttons */}
        <div className="shrink-0 px-4 py-3 border-t border-hairline bg-surface/95 dark:bg-canvas/95 flex items-center justify-between">
          <div>
            {!firstRun && (
              <button
                type="button"
                onClick={onExitApp}
                className="pressable h-9 px-3.5 rounded-lg bg-rose-50 hover:bg-rose-100 border border-rose-200 text-rose-700 dark:bg-rose-950/85 dark:hover:bg-rose-900 dark:border-rose-500/30 text-[12px] dark:text-rose-100 flex items-center gap-1.5 cursor-pointer"
              >
                <Power className="w-3.5 h-3.5" />
                <span>退出 EnvGuard</span>
              </button>
            )}
          </div>
          <div className="flex items-center gap-2">
            {!firstRun && (
              <button
                type="button"
                onClick={handleCancel}
                disabled={saving}
                className="pressable h-9 px-4 rounded-lg bg-recessed hover:bg-hover border border-hairline text-[13px] text-ink-secondary hover:text-ink cursor-pointer"
              >
                取消
              </button>
            )}
            <button
              type="submit"
              disabled={saving}
              className="pressable h-9 px-4 rounded-lg bg-emerald-600 hover:bg-emerald-500 dark:bg-emerald-500 dark:hover:bg-emerald-400 disabled:opacity-40 text-[13px] text-white dark:text-[#05130E] font-semibold cursor-pointer"
            >
              {saving ? "保存中…" : "保存配置"}
            </button>
          </div>
        </div>
      </form>
    </div>
  );
}
