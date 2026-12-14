import { useCallback, useEffect, useId, useRef, useState } from "react";
import { Bell, BellOff, ChevronDown, Pause, Play } from "lucide-react";
import { api } from "../api";
import type { AlertSettingsPayload, EnvSnapshot } from "../types";

export type AlertMode = "both" | "border" | "watermark" | "off";

interface AlertDraft {
  border_enabled: boolean;
  watermark_enabled: boolean;
  watermark_opacity: number;
  watermark_show_db: boolean;
}

interface AlertQuickControlProps {
  snapshot: EnvSnapshot;
  disabled?: boolean;
  popoverDisabled?: boolean;
  onSnapshotUpdated: (next: EnvSnapshot) => void;
  onError: (message: string) => void;
}

const MODE_OPTIONS: ReadonlyArray<{
  id: AlertMode;
  label: string;
  sublabel: string;
  hasBorder: boolean;
  hasWatermark: boolean;
}> = [
  {
    id: "both",
    label: "红框+水印",
    sublabel: "强防呆推荐",
    hasBorder: true,
    hasWatermark: true,
  },
  {
    id: "border",
    label: "仅红框",
    sublabel: "不挡屏幕文字",
    hasBorder: true,
    hasWatermark: false,
  },
  {
    id: "watermark",
    label: "仅水印",
    sublabel: "轻量斜纹提示",
    hasBorder: false,
    hasWatermark: true,
  },
  {
    id: "off",
    label: "关闭警示",
    sublabel: "仅主窗提示",
    hasBorder: false,
    hasWatermark: false,
  },
];

function deriveAlertMode(border: boolean, watermark: boolean): AlertMode {
  if (border && watermark) return "both";
  if (border) return "border";
  if (watermark) return "watermark";
  return "off";
}

function modeShortLabel(mode: AlertMode): string {
  switch (mode) {
    case "both":
      return "红框+水印";
    case "border":
      return "仅红框";
    case "watermark":
      return "仅水印";
    case "off":
      return "警示已关";
  }
}

function snapshotToDraft(s: EnvSnapshot): AlertDraft {
  return {
    border_enabled: s.alert_border_enabled ?? true,
    watermark_enabled: s.alert_watermark_enabled ?? true,
    watermark_opacity: s.alert_watermark_opacity ?? 15,
    watermark_show_db: s.alert_watermark_show_db ?? true,
  };
}

export function AlertQuickControl({
  snapshot,
  disabled = false,
  popoverDisabled = false,
  onSnapshotUpdated,
  onError,
}: AlertQuickControlProps) {
  const [open, setOpen] = useState(false);
  const [draft, setDraft] = useState<AlertDraft>(() => snapshotToDraft(snapshot));
  const popoverId = useId();

  const containerRef = useRef<HTMLDivElement>(null);
  const draftRef = useRef<AlertDraft>(draft);
  const latestSnapshotRef = useRef<EnvSnapshot>(snapshot);
  const inFlightRef = useRef(false);
  const pendingRef = useRef<Required<AlertSettingsPayload> | null>(null);
  const unpersistedRef = useRef(false);
  const isDraggingRef = useRef(false);
  const pointerCleanupRef = useRef<(() => void) | null>(null);
  const throttleTimerRef = useRef<number | null>(null);
  const commitTimerRef = useRef<number | null>(null);
  const unmountedRef = useRef(false);

  latestSnapshotRef.current = snapshot;

  const clearTimers = useCallback(() => {
    if (throttleTimerRef.current !== null) {
      window.clearTimeout(throttleTimerRef.current);
      throttleTimerRef.current = null;
    }
    if (commitTimerRef.current !== null) {
      window.clearTimeout(commitTimerRef.current);
      commitTimerRef.current = null;
    }
  }, []);

  const drainQueue = useCallback(async () => {
    if (inFlightRef.current) return;
    inFlightRef.current = true;
    try {
      while (pendingRef.current) {
        const nextPayload = pendingRef.current;
        pendingRef.current = null;
        try {
          const updated = await api.updateAlertSettings(nextPayload);
          if (!unmountedRef.current) {
            onSnapshotUpdated(updated);
          }
        } catch (err) {
          pendingRef.current = null;
          unpersistedRef.current = false;
          isDraggingRef.current = false;
          if (!unmountedRef.current) {
            const reverted = snapshotToDraft(latestSnapshotRef.current);
            draftRef.current = reverted;
            setDraft(reverted);
            onError(String(err));
          }
          break;
        }
      }
    } finally {
      inFlightRef.current = false;
    }
  }, [onError, onSnapshotUpdated]);

  const enqueueUpdate = useCallback(
    (payload: Required<AlertSettingsPayload>) => {
      if (pendingRef.current) {
        // Never downgrade a queued persist or unmute intent during coalescing
        pendingRef.current = {
          ...payload,
          persist: pendingRef.current.persist || payload.persist,
          unmute_if_enabled:
            pendingRef.current.unmute_if_enabled || payload.unmute_if_enabled,
        };
      } else {
        pendingRef.current = payload;
      }
      void drainQueue();
    },
    [drainQueue]
  );

  const flushPersist = useCallback(() => {
    clearTimers();
    isDraggingRef.current = false;
    if (pointerCleanupRef.current) {
      pointerCleanupRef.current();
      pointerCleanupRef.current = null;
    }
    if (!unpersistedRef.current) return;
    unpersistedRef.current = false;
    const cur = draftRef.current;
    enqueueUpdate({
      ...cur,
      persist: true,
      unmute_if_enabled: false,
    });
  }, [clearTimers, enqueueUpdate]);

  const closePopover = useCallback(() => {
    flushPersist();
    setOpen(false);
  }, [flushPersist]);

  // Sync draft from authoritative backend snapshot when no local edit is in progress
  useEffect(() => {
    if (
      !inFlightRef.current &&
      !pendingRef.current &&
      !isDraggingRef.current &&
      !unpersistedRef.current
    ) {
      const next = snapshotToDraft(snapshot);
      draftRef.current = next;
      setDraft(next);
    }
  }, [
    snapshot.alert_border_enabled,
    snapshot.alert_watermark_enabled,
    snapshot.alert_watermark_opacity,
    snapshot.alert_watermark_show_db,
  ]);

  // Close popover when a modal/drawer takes over or control is disabled
  useEffect(() => {
    if ((popoverDisabled || disabled) && open) {
      closePopover();
    }
  }, [popoverDisabled, disabled, open, closePopover]);

  // Click outside & Escape key dismissal
  useEffect(() => {
    if (!open) return;
    const onMouseDown = (e: MouseEvent) => {
      if (
        containerRef.current &&
        e.target instanceof Node &&
        !containerRef.current.contains(e.target)
      ) {
        closePopover();
      }
    };
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.stopPropagation();
        closePopover();
      }
    };
    document.addEventListener("mousedown", onMouseDown);
    window.addEventListener("keydown", onKeyDown);
    return () => {
      document.removeEventListener("mousedown", onMouseDown);
      window.removeEventListener("keydown", onKeyDown);
    };
  }, [open, closePopover]);

  // Ensure any unpersisted opacity preview is flushed if component unmounts
  useEffect(() => {
    unmountedRef.current = false;
    return () => {
      unmountedRef.current = true;
      clearTimers();
      if (pointerCleanupRef.current) {
        pointerCleanupRef.current();
        pointerCleanupRef.current = null;
      }
      if (unpersistedRef.current) {
        unpersistedRef.current = false;
        void api.updateAlertSettings({
          ...draftRef.current,
          persist: true,
          unmute_if_enabled: false,
        });
      }
    };
  }, [clearTimers]);

  if (!snapshot.initialized) {
    return null;
  }

  const isProd = snapshot.level === "prod";
  const alertMode = deriveAlertMode(draft.border_enabled, draft.watermark_enabled);
  const hasAnyAlert = alertMode !== "off";
  const showQuickMute =
    (isProd || snapshot.alert_active || snapshot.alert_muted) && hasAnyAlert;
  const isActivelyWarning = showQuickMute && !snapshot.alert_muted;

  const pillLabel =
    showQuickMute && snapshot.alert_muted
      ? "警示已暂停"
      : !isProd && !showQuickMute
        ? hasAnyAlert
          ? `警示: ${modeShortLabel(alertMode)}`
          : "警示已关"
        : modeShortLabel(alertMode);

  const handleSelectMode = (mode: AlertMode) => {
    if (disabled) return;
    clearTimers();
    isDraggingRef.current = false;
    unpersistedRef.current = false;
    const next: AlertDraft = {
      ...draftRef.current,
      border_enabled: mode === "both" || mode === "border",
      watermark_enabled: mode === "both" || mode === "watermark",
    };
    draftRef.current = next;
    setDraft(next);
    enqueueUpdate({
      ...next,
      persist: true,
      unmute_if_enabled: mode !== "off",
    });
  };

  const handleOpacityChange = (val: number) => {
    if (disabled) return;
    const clamped = Math.max(5, Math.min(40, Math.round(val)));
    const next: AlertDraft = {
      ...draftRef.current,
      watermark_opacity: clamped,
    };
    draftRef.current = next;
    setDraft(next);
    unpersistedRef.current = true;

    if (throttleTimerRef.current === null) {
      throttleTimerRef.current = window.setTimeout(() => {
        throttleTimerRef.current = null;
        if (unpersistedRef.current) {
          enqueueUpdate({
            ...draftRef.current,
            persist: false,
            unmute_if_enabled: false,
          });
        }
      }, 65);
    }

    // Fallback auto-commit for keyboard / scroll wheel adjustments without pointerup
    if (commitTimerRef.current !== null) {
      window.clearTimeout(commitTimerRef.current);
    }
    commitTimerRef.current = window.setTimeout(() => {
      commitTimerRef.current = null;
      if (!isDraggingRef.current && unpersistedRef.current) {
        flushPersist();
      }
    }, 450);
  };

  const handleToggleShowDb = () => {
    if (disabled) return;
    clearTimers();
    isDraggingRef.current = false;
    unpersistedRef.current = false;
    const next: AlertDraft = {
      ...draftRef.current,
      watermark_show_db: !draftRef.current.watermark_show_db,
    };
    draftRef.current = next;
    setDraft(next);
    enqueueUpdate({
      ...next,
      persist: true,
      unmute_if_enabled: false,
    });
  };

  const handleToggleMute = () => {
    if (disabled) return;
    flushPersist();
    void api.toggleAlertMute();
  };

  const pillContainerTone = isActivelyWarning
    ? "bg-[#FF4D4D]/15 border-[#FF5252]/45 shadow-[0_0_14px_-4px_rgba(255,77,77,0.45)]"
    : showQuickMute && snapshot.alert_muted
      ? "bg-white/[0.06] border-white/18"
      : "bg-white/[0.05] border-white/12";

  const pillOpenRing = open
    ? isProd
      ? "border-[#FF6E6E]/85 ring-2 ring-[#FF4D4D]/20"
      : "border-[#B6FF3B]/65 ring-2 ring-[#B6FF3B]/15"
    : "";

  return (
    <div ref={containerRef} className="relative shrink-0">
      {/* Split Status Pill Trigger */}
      <div
        className={`inline-flex items-stretch h-7 rounded-[9px] overflow-hidden border transition-all duration-150 ${pillContainerTone} ${pillOpenRing}`}
      >
        <button
          type="button"
          disabled={disabled}
          aria-expanded={open}
          aria-haspopup="dialog"
          aria-controls={open ? popoverId : undefined}
          onClick={() => (open ? closePopover() : setOpen(true))}
          title="快速设置生产环境全屏警示方式"
          className={`px-2.5 flex items-center gap-1.5 text-[11px] font-medium whitespace-nowrap transition-colors cursor-pointer disabled:opacity-45 disabled:cursor-not-allowed ${
            isActivelyWarning
              ? "text-[#FF948C] hover:bg-white/[0.07] hover:text-white"
              : "text-white/75 hover:bg-white/[0.07] hover:text-white"
          }`}
        >
          {!hasAnyAlert || (showQuickMute && snapshot.alert_muted) ? (
            <BellOff className="w-3.5 h-3.5 shrink-0" />
          ) : (
            <Bell className="w-3.5 h-3.5 shrink-0" />
          )}
          <span>{pillLabel}</span>
          <ChevronDown
            className={`w-3 h-3 shrink-0 opacity-75 transition-transform duration-150 ${
              open ? "rotate-180" : ""
            }`}
          />
        </button>

        {showQuickMute && (
          <>
            <span
              className={`w-px ${
                isActivelyWarning ? "bg-[#FF5252]/35" : "bg-white/12"
              }`}
            />
            <button
              type="button"
              disabled={disabled}
              onClick={handleToggleMute}
              title={
                snapshot.alert_muted
                  ? "立即恢复生产全屏警示"
                  : "一键临时暂停本次警示（不改偏好）"
              }
              className={`w-7 flex items-center justify-center transition-colors cursor-pointer disabled:opacity-45 disabled:cursor-not-allowed ${
                isActivelyWarning
                  ? "text-[#FF8A80] hover:bg-white/[0.10] hover:text-white"
                  : "text-white/65 hover:bg-white/[0.10] hover:text-white"
              }`}
            >
              {snapshot.alert_muted ? (
                <Play className="w-3 h-3 fill-current" />
              ) : (
                <Pause className="w-3 h-3" />
              )}
            </button>
          </>
        )}
      </div>

      {/* Floating Quick-Settings Popover */}
      {open && (
        <div
          id={popoverId}
          role="dialog"
          aria-label="生产全屏警示方式设置"
          className={`absolute right-0 top-[34px] z-30 w-[276px] max-h-[calc(100vh-120px)] overflow-y-auto rounded-[13px] p-2.5 border border-white/15 backdrop-blur-xl shadow-[0_20px_44px_-8px_rgba(0,0,0,0.8)] flex flex-col gap-2.5 ${
            isProd
              ? "bg-[#1A1416]/97 ring-1 ring-[#FF4D4D]/15"
              : "bg-[#171A20]/97"
          }`}
        >
          {/* Header */}
          <div className="flex items-center justify-between gap-2 px-0.5">
            <span className="text-[11.5px] font-semibold text-white/92">
              生产全屏警示方式
            </span>
            <span
              className={`inline-flex items-center gap-1 text-[10px] px-1.5 py-0.5 rounded-full border leading-none ${
                isProd
                  ? "text-[#B6FF3B] bg-[#B6FF3B]/12 border-[#B6FF3B]/25"
                  : "text-white/60 bg-white/[0.06] border-white/12"
              }`}
            >
              <span
                className={`w-1.5 h-1.5 rounded-full ${
                  isProd ? "bg-[#B6FF3B]" : "bg-white/45"
                }`}
              />
              <span>{isProd ? "即时生效" : "切生产生效"}</span>
            </span>
          </div>

          {/* 2x2 Visual Mode Cards */}
          <div className="grid grid-cols-2 gap-1.5">
            {MODE_OPTIONS.map((opt) => {
              const active = alertMode === opt.id;
              const isOff = opt.id === "off";
              return (
                <button
                  key={opt.id}
                  type="button"
                  disabled={disabled}
                  onClick={() => handleSelectMode(opt.id)}
                  className={`rounded-[9px] px-2 py-[7px] border flex items-center gap-2 text-left transition-all cursor-pointer disabled:opacity-45 ${
                    active
                      ? isOff
                        ? "bg-white/12 border-white/35"
                        : "bg-[#FF4D4D]/16 border-[#FF5252]/70 shadow-[inset_0_0_0_1px_rgba(255,82,82,0.22)]"
                      : "bg-white/[0.03] border-white/[0.09] hover:bg-white/[0.07] hover:border-white/20"
                  }`}
                >
                  {/* Mini Screen Glyph */}
                  <span
                    aria-hidden="true"
                    className={`w-7 h-[19px] rounded-[4px] bg-black/45 relative overflow-hidden shrink-0 border-[1.5px] ${
                      opt.hasBorder
                        ? "border-[#FF4D4D] shadow-[inset_0_0_0_1px_rgba(255,77,77,0.55)]"
                        : "border-white/20"
                    }`}
                  >
                    {opt.hasWatermark && (
                      <span className="absolute inset-0 flex items-center justify-center text-[6.5px] font-extrabold tracking-wider text-[#FF5C5C]/80 -rotate-[18deg] select-none">
                        PROD
                      </span>
                    )}
                    {isOff && (
                      <span className="absolute left-1 right-1 top-[7.5px] h-[1.5px] bg-white/40 -rotate-[28deg]" />
                    )}
                  </span>

                  <span className="flex flex-col min-w-0">
                    <span
                      className={`text-[11px] font-semibold leading-tight truncate ${
                        active && !isOff ? "text-[#FFA49E]" : "text-white/90"
                      }`}
                    >
                      {opt.label}
                    </span>
                    <span className="text-[9.5px] text-white/42 leading-tight mt-0.5 truncate">
                      {opt.sublabel}
                    </span>
                  </span>
                </button>
              );
            })}
          </div>

          {/* Watermark Fine-Tuning Box */}
          {draft.watermark_enabled && (
            <div className="rounded-[9px] bg-black/30 border border-white/[0.07] px-2.5 py-2 space-y-2">
              <div className="flex items-center justify-between gap-2 text-[10.5px] text-white/68">
                <span className="shrink-0">水印透明度</span>
                <div className="flex items-center gap-1.5 flex-1 max-w-[155px]">
                  <input
                    type="range"
                    min={5}
                    max={Math.max(35, draft.watermark_opacity)}
                    step={1}
                    value={draft.watermark_opacity}
                    onPointerDown={() => {
                      isDraggingRef.current = true;
                      if (pointerCleanupRef.current) {
                        pointerCleanupRef.current();
                      }
                      const onUp = () => {
                        flushPersist();
                      };
                      window.addEventListener("pointerup", onUp, { once: true });
                      window.addEventListener("pointercancel", onUp, { once: true });
                      pointerCleanupRef.current = () => {
                        window.removeEventListener("pointerup", onUp);
                        window.removeEventListener("pointercancel", onUp);
                      };
                    }}
                    onChange={(e) => handleOpacityChange(Number(e.target.value))}
                    onPointerUp={flushPersist}
                    onMouseUp={flushPersist}
                    onKeyUp={flushPersist}
                    onBlur={flushPersist}
                    className="flex-1 accent-[#FF4D4D] cursor-pointer h-1"
                  />
                  <span className="font-mono-code text-[10.5px] text-[#FF8A80] w-8 text-right shrink-0">
                    {draft.watermark_opacity}%
                  </span>
                </div>
              </div>

              <div className="flex items-center justify-between gap-2 text-[10.5px] text-white/75">
                <span
                  onClick={handleToggleShowDb}
                  className="cursor-pointer select-none"
                >
                  水印下方附带生产库名
                </span>
                <button
                  type="button"
                  role="switch"
                  aria-checked={draft.watermark_show_db}
                  aria-label="水印下方附带生产库名"
                  disabled={disabled}
                  onClick={handleToggleShowDb}
                  className={`w-[30px] h-[17px] rounded-full relative transition-colors duration-150 shrink-0 cursor-pointer disabled:opacity-45 ${
                    draft.watermark_show_db ? "bg-[#FF4D4D]" : "bg-white/15"
                  }`}
                >
                  <span
                    className={`block w-[13px] h-[13px] rounded-full bg-white absolute top-[2px] left-[2px] transition-transform duration-150 ${
                      draft.watermark_show_db ? "translate-x-[13px]" : "translate-x-0"
                    }`}
                  />
                </button>
              </div>
            </div>
          )}

          {/* Footer Quick Pause/Resume Action (when in Prod or active alert) */}
          {showQuickMute && (
            <button
              type="button"
              disabled={disabled}
              onClick={handleToggleMute}
              className={`w-full h-[29px] rounded-[8px] border text-[11px] font-medium flex items-center justify-center gap-1.5 transition-colors cursor-pointer disabled:opacity-45 ${
                snapshot.alert_muted
                  ? "bg-[#FF4D4D]/18 border-[#FF5252]/45 text-[#FFA49E] hover:bg-[#FF4D4D]/28"
                  : "bg-white/[0.05] border-white/10 text-white/78 hover:bg-white/[0.10] hover:text-white"
              }`}
            >
              {snapshot.alert_muted ? (
                <>
                  <Bell className="w-3.5 h-3.5 shrink-0" />
                  <span>立即恢复生产全屏警示</span>
                </>
              ) : (
                <>
                  <BellOff className="w-3.5 h-3.5 shrink-0" />
                  <span>临时暂停本次警示（不改偏好）</span>
                </>
              )}
            </button>
          )}
        </div>
      )}
    </div>
  );
}
