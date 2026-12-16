import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import type { AlertMode } from "./AlertQuickControl";

export const QUICK_ALERT_MODES: ReadonlyArray<{
  id: AlertMode;
  label: string;
  border: boolean;
  watermark: boolean;
}> = [
  { id: "both", label: "红框+水印", border: true, watermark: true },
  { id: "border", label: "仅红框", border: true, watermark: false },
  { id: "watermark", label: "仅水印", border: false, watermark: true },
  { id: "off", label: "关闭", border: false, watermark: false },
];

interface AlertModeSegmentedBarProps {
  mode: AlertMode;
  isProd: boolean;
  disabled?: boolean;
  onChange: (next: AlertMode) => void;
  onDragStateChange?: (dragging: boolean) => void;
}

const DRAG_ACTIVATION_PX = 6;

export function AlertModeSegmentedBar({
  mode,
  isProd,
  disabled = false,
  onChange,
  onDragStateChange,
}: AlertModeSegmentedBarProps) {
  const trackRef = useRef<HTMLDivElement | null>(null);
  const btnRefs = useRef<Array<HTMLButtonElement | null>>([]);
  const pointerIdRef = useRef<number | null>(null);
  const startXRef = useRef(0);
  const draggingRef = useRef(false);
  const previewModeRef = useRef<AlertMode | null>(null);
  const lastDragEndAtRef = useRef(-Infinity);
  const windowCleanupRef = useRef<(() => void) | null>(null);
  const onDragStateChangeRef = useRef(onDragStateChange);
  onDragStateChangeRef.current = onDragStateChange;

  const [previewMode, setPreviewMode] = useState<AlertMode | null>(null);
  const [thumbRect, setThumbRect] = useState<{ left: number; width: number } | null>(
    null
  );

  const displayMode = previewMode ?? mode;
  const activeIdx = Math.max(
    0,
    QUICK_ALERT_MODES.findIndex((m) => m.id === displayMode)
  );

  const measureActiveThumb = useCallback(() => {
    const btn = btnRefs.current[activeIdx];
    if (!btn) return;
    const nextLeft = btn.offsetLeft;
    const nextWidth = btn.offsetWidth;
    if (nextWidth <= 0) return;
    setThumbRect((prev) =>
      prev && prev.left === nextLeft && prev.width === nextWidth
        ? prev
        : { left: nextLeft, width: nextWidth }
    );
  }, [activeIdx]);

  useLayoutEffect(() => {
    measureActiveThumb();
    const track = trackRef.current;
    if (!track) return;
    const observer = new ResizeObserver(() => {
      measureActiveThumb();
    });
    observer.observe(track);
    return () => observer.disconnect();
  }, [measureActiveThumb]);

  const detachWindowListeners = useCallback(() => {
    if (windowCleanupRef.current) {
      windowCleanupRef.current();
      windowCleanupRef.current = null;
    }
  }, []);

  const resetDrag = useCallback(() => {
    detachWindowListeners();
    const activePid = pointerIdRef.current;
    const track = trackRef.current;
    if (track && activePid !== null) {
      try {
        if (track.hasPointerCapture(activePid)) {
          track.releasePointerCapture(activePid);
        }
      } catch {
        // Ignore release errors
      }
    }
    const wasDragging = draggingRef.current;
    draggingRef.current = false;
    pointerIdRef.current = null;
    previewModeRef.current = null;
    setPreviewMode(null);
    if (wasDragging) {
      onDragStateChangeRef.current?.(false);
    }
  }, [detachWindowListeners]);

  useEffect(() => {
    resetDrag();
  }, [disabled, mode, resetDrag]);

  useEffect(() => {
    return () => {
      detachWindowListeners();
      if (draggingRef.current) {
        draggingRef.current = false;
        onDragStateChangeRef.current?.(false);
      }
    };
  }, [detachWindowListeners]);

  const modeAtClientX = (clientX: number): AlertMode => {
    let bestMode: AlertMode = QUICK_ALERT_MODES[0].id;
    let bestDist = Infinity;
    for (let i = 0; i < QUICK_ALERT_MODES.length; i++) {
      const btn = btnRefs.current[i];
      if (!btn) continue;
      const r = btn.getBoundingClientRect();
      if (clientX >= r.left && clientX <= r.right) {
        return QUICK_ALERT_MODES[i].id;
      }
      const center = (r.left + r.right) / 2;
      const dist = Math.abs(clientX - center);
      if (dist < bestDist) {
        bestDist = dist;
        bestMode = QUICK_ALERT_MODES[i].id;
      }
    }
    return bestMode;
  };

  const handlePointerDown = (e: React.PointerEvent<HTMLDivElement>) => {
    if (disabled || e.button !== 0 || pointerIdRef.current !== null) return;
    if (!trackRef.current) return;

    const pid = e.pointerId;
    pointerIdRef.current = pid;
    startXRef.current = e.clientX;

    const onWinEnd = (ev: PointerEvent) => {
      if (pointerIdRef.current === ev.pointerId && !draggingRef.current) {
        resetDrag();
      }
    };
    const onWinBlur = () => {
      if (pointerIdRef.current !== null) {
        resetDrag();
      }
    };
    window.addEventListener("pointerup", onWinEnd);
    window.addEventListener("pointercancel", onWinEnd);
    window.addEventListener("blur", onWinBlur);
    windowCleanupRef.current = () => {
      window.removeEventListener("pointerup", onWinEnd);
      window.removeEventListener("pointercancel", onWinEnd);
      window.removeEventListener("blur", onWinBlur);
    };
  };

  const handlePointerMove = (e: React.PointerEvent<HTMLDivElement>) => {
    if (pointerIdRef.current !== e.pointerId || disabled) return;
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
      onDragStateChangeRef.current?.(true);
    }

    const hovered = modeAtClientX(e.clientX);
    if (previewModeRef.current !== hovered) {
      previewModeRef.current = hovered;
      setPreviewMode(hovered);
    }
  };

  const finishPointer = (
    e: React.PointerEvent<HTMLDivElement>,
    cancelled: boolean
  ) => {
    if (pointerIdRef.current !== e.pointerId) return;
    const wasDragging = draggingRef.current;
    const chosen = previewModeRef.current;
    resetDrag();

    if (wasDragging) {
      lastDragEndAtRef.current = performance.now();
      if (!cancelled && chosen && chosen !== mode && !disabled) {
        onChange(chosen);
      }
    }
  };

  const handleLostPointerCapture = (e: React.PointerEvent<HTMLDivElement>) => {
    if (pointerIdRef.current === e.pointerId) {
      resetDrag();
    }
  };

  const handleClick = (next: AlertMode) => {
    if (disabled || performance.now() - lastDragEndAtRef.current < 120) return;
    if (next === mode) return;
    onChange(next);
  };

  const handleKeyDown = (e: React.KeyboardEvent<HTMLDivElement>) => {
    if (disabled) return;
    let delta = 0;
    if (e.key === "ArrowLeft" || e.key === "ArrowUp") delta = -1;
    else if (e.key === "ArrowRight" || e.key === "ArrowDown") delta = 1;
    if (delta === 0) return;
    e.preventDefault();
    const nextIdx =
      (activeIdx + delta + QUICK_ALERT_MODES.length) % QUICK_ALERT_MODES.length;
    btnRefs.current[nextIdx]?.focus();
    const nextMode = QUICK_ALERT_MODES[nextIdx].id;
    if (nextMode !== mode) {
      onChange(nextMode);
    }
  };

  const isRoseTone = isProd && displayMode !== "off";

  return (
    <div
      ref={trackRef}
      role="radiogroup"
      aria-label="生产全屏警示模式"
      onPointerDown={handlePointerDown}
      onPointerMove={handlePointerMove}
      onPointerUp={(e) => finishPointer(e, false)}
      onPointerCancel={(e) => finishPointer(e, true)}
      onLostPointerCapture={handleLostPointerCapture}
      onKeyDown={handleKeyDown}
      className={`relative grid grid-cols-[1.35fr_1fr_1fr_0.75fr] gap-0.5 p-[3px] min-w-0 flex-1 rounded-[9px] bg-recessed border border-hairline select-none touch-none ${
        disabled ? "opacity-50" : ""
      }`}
    >
      {/* Smooth Physical Sliding Pill */}
      {thumbRect && (
        <div
          aria-hidden="true"
          style={{
            width: `${thumbRect.width}px`,
            transform: `translate3d(${thumbRect.left}px, 0, 0)`,
          }}
          className={`pointer-events-none absolute top-[3px] bottom-[3px] left-0 rounded-[6px] z-[1] border transition-[transform,width,background-color,border-color,box-shadow] duration-[220ms] ease-[cubic-bezier(0.22,1,0.36,1)] ${
            isRoseTone
              ? "bg-surface border-rose-400/55 shadow-[0_1px_4px_rgba(225,29,72,0.16)] dark:bg-rose-500/22 dark:border-rose-400/45 dark:shadow-[0_2px_10px_-4px_rgba(244,63,94,0.45)]"
              : "bg-surface border-hairline-strong shadow-control dark:bg-elevated dark:border-hairline-strong"
          }`}
        />
      )}

      {QUICK_ALERT_MODES.map((m, idx) => {
        const active = displayMode === m.id;
        return (
          <button
            key={m.id}
            ref={(el) => {
              btnRefs.current[idx] = el;
            }}
            type="button"
            role="radio"
            aria-checked={mode === m.id}
            tabIndex={mode === m.id ? 0 : -1}
            disabled={disabled}
            onClick={() => handleClick(m.id)}
            className={`relative z-[2] h-[26px] px-1 min-w-0 overflow-hidden rounded-[6px] text-[11.5px] whitespace-nowrap text-center transition-colors duration-150 focus:outline-none focus-visible:ring-2 focus-visible:ring-emerald-500/50 disabled:cursor-not-allowed ${
              disabled ? "" : "cursor-pointer"
            } ${
              active
                ? isRoseTone
                  ? "text-rose-700 dark:text-rose-200 font-semibold"
                  : "text-ink font-semibold"
                : `text-ink-muted font-medium ${!disabled ? "hover:text-ink" : ""}`
            }`}
          >
            {m.label}
          </button>
        );
      })}
    </div>
  );
}
