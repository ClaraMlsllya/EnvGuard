import { useCallback, useEffect, useRef, useState } from "react";
import { Lock, ShieldAlert } from "lucide-react";
import type { EnvLevel } from "../types";

interface EnvSegmentedSwitchProps {
  level: EnvLevel;
  devDb: string;
  prodDb: string;
  devPlaceholder?: string;
  prodPlaceholder?: string;
  hasRiskWarning?: boolean;
  disabled?: boolean;
  onSelect: (target: "dev" | "prod") => void;
  onDragStateChange?: (dragging: boolean) => void;
}

const DRAG_ACTIVATION_PX = 8;

export function EnvSegmentedSwitch({
  level,
  devDb,
  prodDb,
  devPlaceholder = "—",
  prodPlaceholder = "—",
  hasRiskWarning = false,
  disabled = false,
  onSelect,
  onDragStateChange,
}: EnvSegmentedSwitchProps) {
  const isDev = level === "dev";
  const isProd = level === "prod";
  const hasActiveThumb = isDev || isProd;

  const trackRef = useRef<HTMLDivElement | null>(null);
  const devBtnRef = useRef<HTMLButtonElement | null>(null);
  const prodBtnRef = useRef<HTMLButtonElement | null>(null);

  const draggingRef = useRef(false);
  const pointerIdRef = useRef<number | null>(null);
  const startXRef = useRef(0);
  const startOffsetRef = useRef(0);
  const movedRef = useRef(false);
  const lastDragEndAtRef = useRef(-Infinity);
  const dragOffsetRef = useRef<number | null>(null);
  const windowCleanupRef = useRef<(() => void) | null>(null);
  const onDragStateChangeRef = useRef(onDragStateChange);
  onDragStateChangeRef.current = onDragStateChange;

  // 0..100 (% of one segment width: 0 = left/dev, 100 = right/prod)
  const [dragOffset, setDragOffset] = useState<number | null>(null);

  const detachWindowListeners = useCallback(() => {
    if (windowCleanupRef.current) {
      windowCleanupRef.current();
      windowCleanupRef.current = null;
    }
  }, []);

  const resetDrag = useCallback(() => {
    detachWindowListeners();
    const activePointerId = pointerIdRef.current;
    const track = trackRef.current;
    if (track && activePointerId !== null) {
      try {
        if (track.hasPointerCapture(activePointerId)) {
          track.releasePointerCapture(activePointerId);
        }
      } catch {
        // Ignore release failure if pointer already ended
      }
    }
    const wasDragging = draggingRef.current;
    draggingRef.current = false;
    pointerIdRef.current = null;
    movedRef.current = false;
    dragOffsetRef.current = null;
    setDragOffset(null);
    if (wasDragging) {
      onDragStateChangeRef.current?.(false);
    }
  }, [detachWindowListeners]);

  useEffect(() => {
    resetDrag();
  }, [disabled, hasActiveThumb, level, resetDrag]);

  useEffect(() => {
    return () => {
      detachWindowListeners();
      if (draggingRef.current) {
        draggingRef.current = false;
        onDragStateChangeRef.current?.(false);
      }
    };
  }, [detachWindowListeners]);

  const handlePointerDown = (e: React.PointerEvent<HTMLDivElement>) => {
    if (
      disabled ||
      !hasActiveThumb ||
      e.button !== 0 ||
      pointerIdRef.current !== null
    ) {
      return;
    }
    if (!trackRef.current) return;

    const pid = e.pointerId;
    pointerIdRef.current = pid;
    startXRef.current = e.clientX;
    startOffsetRef.current = isProd ? 100 : 0;
    movedRef.current = false;

    // Guard against press -> leave vertically (< 8px) -> release outside before capture
    const onWinPointerEnd = (ev: PointerEvent) => {
      if (pointerIdRef.current === ev.pointerId && !draggingRef.current) {
        resetDrag();
      }
    };
    const onWinBlur = () => {
      if (pointerIdRef.current !== null) {
        resetDrag();
      }
    };
    window.addEventListener("pointerup", onWinPointerEnd);
    window.addEventListener("pointercancel", onWinPointerEnd);
    window.addEventListener("blur", onWinBlur);
    windowCleanupRef.current = () => {
      window.removeEventListener("pointerup", onWinPointerEnd);
      window.removeEventListener("pointercancel", onWinPointerEnd);
      window.removeEventListener("blur", onWinBlur);
    };
  };

  const handlePointerMove = (e: React.PointerEvent<HTMLDivElement>) => {
    if (pointerIdRef.current !== e.pointerId || disabled || !hasActiveThumb) {
      return;
    }
    // Primary button released without a paired pointerup (e.g. released outside before capture)
    if ((e.buttons & 1) === 0) {
      resetDrag();
      return;
    }
    const track = trackRef.current;
    if (!track) return;

    const dx = e.clientX - startXRef.current;
    if (!draggingRef.current) {
      if (Math.abs(dx) < DRAG_ACTIVATION_PX) return;
      try {
        track.setPointerCapture(e.pointerId);
      } catch {
        resetDrag();
        return;
      }
      draggingRef.current = true;
      movedRef.current = true;
      onDragStateChangeRef.current?.(true);
    }

    const halfWidth = Math.max(1, (track.clientWidth - 8) / 2);
    const next = Math.max(
      0,
      Math.min(100, startOffsetRef.current + (dx / halfWidth) * 100)
    );
    dragOffsetRef.current = next;
    setDragOffset(next);
  };

  const finishPointer = (
    e: React.PointerEvent<HTMLDivElement>,
    cancelled: boolean
  ) => {
    if (pointerIdRef.current !== e.pointerId) return;

    const wasDragged = draggingRef.current && movedRef.current;
    const finalOffset = dragOffsetRef.current;
    resetDrag();

    if (wasDragged) {
      lastDragEndAtRef.current = performance.now();
      if (!cancelled && finalOffset !== null && !disabled) {
        const target: "dev" | "prod" = finalOffset >= 50 ? "prod" : "dev";
        if (target !== level) {
          onSelect(target);
        }
      }
    }
  };

  const handleLostPointerCapture = (e: React.PointerEvent<HTMLDivElement>) => {
    if (pointerIdRef.current === e.pointerId) {
      resetDrag();
    }
  };

  const handleSegmentClick = (target: "dev" | "prod") => {
    if (disabled || performance.now() - lastDragEndAtRef.current < 120) return;
    if (target === level) return;
    onSelect(target);
  };

  const handleKeyDown = (e: React.KeyboardEvent<HTMLDivElement>) => {
    if (disabled) return;
    if (e.key === "ArrowLeft" || e.key === "ArrowUp") {
      e.preventDefault();
      devBtnRef.current?.focus();
      if (level !== "dev") onSelect("dev");
    } else if (e.key === "ArrowRight" || e.key === "ArrowDown") {
      e.preventDefault();
      prodBtnRef.current?.focus();
      if (level !== "prod") onSelect("prod");
    }
  };

  const isDragging = dragOffset !== null;
  const thumbOffset = dragOffset ?? (isProd ? 100 : 0);
  const visualProd = hasActiveThumb && (isDragging ? thumbOffset >= 50 : isProd);
  const visualDev = hasActiveThumb && !visualProd;

  return (
    <div
      ref={trackRef}
      role="radiogroup"
      aria-label="运行环境切换"
      onPointerDown={handlePointerDown}
      onPointerMove={handlePointerMove}
      onPointerUp={(e) => finishPointer(e, false)}
      onPointerCancel={(e) => finishPointer(e, true)}
      onLostPointerCapture={handleLostPointerCapture}
      onKeyDown={handleKeyDown}
      className={`relative grid grid-cols-2 p-1 rounded-[13px] border select-none touch-none overflow-hidden transition-colors duration-200 ${
        visualProd
          ? "bg-recessed-prod border-rose-500/30 dark:border-rose-400/28 shadow-[inset_0_1px_3px_rgba(190,18,60,0.08)] dark:shadow-[inset_0_2px_5px_rgba(0,0,0,0.5)]"
          : "bg-recessed border-hairline shadow-[inset_0_1px_3px_rgba(12,41,126,0.06)] dark:shadow-[inset_0_2px_5px_rgba(0,0,0,0.5)]"
      } ${disabled ? "opacity-55" : ""}`}
    >
      {/* Single Fluid Sliding Thumb (shown only when Dev or Prod is active) */}
      {hasActiveThumb && (
        <div
          aria-hidden="true"
          style={{
            transform: `translate3d(${thumbOffset}%, 0, 0)`,
          }}
          className={`eg-fluid-thumb pointer-events-none absolute top-1 bottom-1 left-1 w-[calc(50%-4px)] rounded-[9px] z-[1] ${
            isDragging
              ? "transition-none"
              : "transition-[transform,box-shadow] duration-[240ms] ease-[cubic-bezier(0.22,1,0.36,1)]"
          } ${visualProd ? "eg-fluid-thumb-prod" : "eg-fluid-thumb-dev"}`}
        />
      )}

      {/* Dev Segment */}
      <button
        ref={devBtnRef}
        type="button"
        role="radio"
        aria-checked={isDev}
        tabIndex={isDev || !hasActiveThumb ? 0 : -1}
        disabled={disabled}
        onClick={() => handleSegmentClick("dev")}
        className={`group relative z-[2] min-w-0 px-2.5 py-2 rounded-[9px] flex flex-col items-center justify-center text-center transition-colors duration-150 focus:outline-none focus-visible:ring-2 focus-visible:ring-emerald-500/60 disabled:cursor-not-allowed ${
          isDragging
            ? "cursor-grabbing"
            : isDev
              ? "cursor-grab"
              : "cursor-pointer"
        } ${
          !hasActiveThumb && !disabled
            ? "hover:bg-surface/70 dark:hover:bg-hover"
            : ""
        }`}
      >
        <span
          className={`inline-flex items-center gap-1.5 text-[13px] whitespace-nowrap transition-colors duration-150 ${
            visualDev
              ? "font-bold text-white drop-shadow-[0_1px_1px_rgba(0,0,0,0.16)]"
              : `font-medium text-ink-muted ${!disabled ? "group-hover:text-ink" : ""}`
          }`}
        >
          <span
            className={`w-[7px] h-[7px] rounded-full shrink-0 transition-colors duration-150 ${
              visualDev
                ? hasRiskWarning
                  ? "bg-amber-300 ring-2 ring-white/95 shadow-[0_0_8px_rgba(251,191,36,0.95)]"
                  : "bg-white shadow-[0_0_6px_rgba(255,255,255,0.8)]"
                : `bg-ink-subtle/70 ${!disabled ? "group-hover:bg-emerald-500/75" : ""}`
            }`}
          />
          <span>开发环境</span>
        </span>
        <span
          title={devDb || devPlaceholder}
          className={`mt-1 h-[20px] px-2 max-w-full inline-flex items-center rounded-full font-mono-code text-[11px] leading-none transition-colors duration-150 ${
            visualDev
              ? "bg-slate-950/24 dark:bg-black/30 text-white/95"
              : `bg-transparent text-ink-muted ${!disabled ? "group-hover:text-ink-secondary" : ""}`
          }`}
        >
          <span className="truncate">{devDb || devPlaceholder}</span>
        </span>
      </button>

      {/* Prod Segment */}
      <button
        ref={prodBtnRef}
        type="button"
        role="radio"
        aria-checked={isProd}
        tabIndex={isProd ? 0 : -1}
        disabled={disabled}
        onClick={() => handleSegmentClick("prod")}
        className={`group relative z-[2] min-w-0 px-2.5 py-2 rounded-[9px] flex flex-col items-center justify-center text-center transition-colors duration-150 focus:outline-none focus-visible:ring-2 focus-visible:ring-rose-500/60 disabled:cursor-not-allowed ${
          isDragging
            ? "cursor-grabbing"
            : isProd
              ? "cursor-grab"
              : "cursor-pointer"
        } ${
          !hasActiveThumb && !disabled
            ? "hover:bg-surface/70 dark:hover:bg-hover"
            : ""
        }`}
      >
        <span
          className={`inline-flex items-center gap-1.5 text-[13px] whitespace-nowrap transition-colors duration-150 ${
            visualProd
              ? "font-bold text-white drop-shadow-[0_1px_1px_rgba(0,0,0,0.18)]"
              : `font-medium text-ink-muted ${!disabled ? "group-hover:text-ink" : ""}`
          }`}
        >
          {visualProd ? (
            <ShieldAlert className="w-3.5 h-3.5 shrink-0 text-white/95" />
          ) : (
            <Lock
              className={`w-3.5 h-3.5 shrink-0 opacity-80 ${
                !disabled ? "group-hover:opacity-100" : ""
              }`}
            />
          )}
          <span>生产环境</span>
        </span>
        <span
          title={prodDb || prodPlaceholder}
          className={`mt-1 h-[20px] px-2 max-w-full inline-flex items-center rounded-full font-mono-code text-[11px] leading-none transition-colors duration-150 ${
            visualProd
              ? "bg-slate-950/26 dark:bg-black/32 text-white/95"
              : `bg-transparent text-ink-muted ${!disabled ? "group-hover:text-ink-secondary" : ""}`
          }`}
        >
          <span className="truncate">{prodDb || prodPlaceholder}</span>
        </span>
      </button>
    </div>
  );
}
