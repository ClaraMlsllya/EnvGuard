import { useCallback, useEffect, useRef, useState } from "react";

interface FluidOpacitySliderProps {
  value: number;
  min?: number;
  max?: number;
  disabled?: boolean;
  onChange: (next: number) => void;
  onCommit: () => void;
  onDragStateChange?: (dragging: boolean) => void;
}

export function FluidOpacitySlider({
  value,
  min = 5,
  max = 35,
  disabled = false,
  onChange,
  onCommit,
  onDragStateChange,
}: FluidOpacitySliderProps) {
  const trackRef = useRef<HTMLDivElement | null>(null);
  const pointerIdRef = useRef<number | null>(null);
  const draggingRef = useRef(false);
  const windowCleanupRef = useRef<(() => void) | null>(null);
  const onChangeRef = useRef(onChange);
  const onCommitRef = useRef(onCommit);
  const onDragStateChangeRef = useRef(onDragStateChange);
  onChangeRef.current = onChange;
  onCommitRef.current = onCommit;
  onDragStateChangeRef.current = onDragStateChange;

  const [dragging, setDragging] = useState(false);

  const safeMax = Math.max(min + 1, max);
  const clamped = Math.max(min, Math.min(safeMax, value));
  const clampedRef = useRef(clamped);
  clampedRef.current = clamped;
  const boundsRef = useRef({ min, safeMax });
  boundsRef.current = { min, safeMax };
  const ratio = (clamped - min) / (safeMax - min);
  // Keep a small minimum visible energy capsule at the lowest stop (16%..100%)
  const fillPct = 16 + ratio * 84;

  const detachWindowListeners = useCallback(() => {
    if (windowCleanupRef.current) {
      windowCleanupRef.current();
      windowCleanupRef.current = null;
    }
  }, []);

  const endInteraction = useCallback(
    (shouldCommit: boolean) => {
      detachWindowListeners();
      const pid = pointerIdRef.current;
      const track = trackRef.current;
      if (track && pid !== null) {
        try {
          if (track.hasPointerCapture(pid)) {
            track.releasePointerCapture(pid);
          }
        } catch {
          // Ignore release failure
        }
      }
      const wasDragging = draggingRef.current;
      draggingRef.current = false;
      pointerIdRef.current = null;
      setDragging(false);
      if (wasDragging) {
        onDragStateChangeRef.current?.(false);
        if (shouldCommit) {
          onCommitRef.current();
        }
      }
    },
    [detachWindowListeners]
  );

  useEffect(() => {
    if (disabled) {
      endInteraction(false);
    }
  }, [disabled, endInteraction]);

  useEffect(() => {
    return () => {
      detachWindowListeners();
      if (draggingRef.current) {
        draggingRef.current = false;
        pointerIdRef.current = null;
        onDragStateChangeRef.current?.(false);
        onCommitRef.current();
      }
    };
  }, [detachWindowListeners]);

  const valueFromClientX = useCallback((clientX: number): number => {
    const track = trackRef.current;
    const { min: lo, safeMax: hi } = boundsRef.current;
    if (!track) return clampedRef.current;
    const rect = track.getBoundingClientRect();
    const raw = (clientX - rect.left) / Math.max(1, rect.width);
    const pct = Math.max(0, Math.min(1, raw));
    return Math.round(lo + pct * (hi - lo));
  }, []);

  const handlePointerDown = (e: React.PointerEvent<HTMLDivElement>) => {
    if (disabled || e.button !== 0 || pointerIdRef.current !== null) return;
    const track = trackRef.current;
    if (!track) return;

    pointerIdRef.current = e.pointerId;
    draggingRef.current = true;
    setDragging(true);
    onDragStateChangeRef.current?.(true);

    let captured = false;
    try {
      track.setPointerCapture(e.pointerId);
      captured = true;
    } catch {
      captured = false;
    }

    const onWinPointerEnd = (ev: PointerEvent) => {
      if (pointerIdRef.current === ev.pointerId) {
        endInteraction(true);
      }
    };
    const onWinBlur = () => endInteraction(true);
    const onWinMove = (ev: PointerEvent) => {
      if (pointerIdRef.current !== ev.pointerId || !draggingRef.current) return;
      if ((ev.buttons & 1) === 0) {
        endInteraction(true);
        return;
      }
      const next = valueFromClientX(ev.clientX);
      if (next !== clampedRef.current) {
        onChangeRef.current(next);
      }
    };

    window.addEventListener("pointerup", onWinPointerEnd);
    window.addEventListener("pointercancel", onWinPointerEnd);
    window.addEventListener("blur", onWinBlur);
    if (!captured) {
      window.addEventListener("pointermove", onWinMove);
    }
    windowCleanupRef.current = () => {
      window.removeEventListener("pointerup", onWinPointerEnd);
      window.removeEventListener("pointercancel", onWinPointerEnd);
      window.removeEventListener("blur", onWinBlur);
      if (!captured) {
        window.removeEventListener("pointermove", onWinMove);
      }
    };

    const next = valueFromClientX(e.clientX);
    if (next !== clampedRef.current) {
      onChangeRef.current(next);
    }
  };

  const handlePointerMove = (e: React.PointerEvent<HTMLDivElement>) => {
    if (pointerIdRef.current !== e.pointerId || !draggingRef.current || disabled) {
      return;
    }
    if ((e.buttons & 1) === 0) {
      endInteraction(true);
      return;
    }
    const next = valueFromClientX(e.clientX);
    if (next !== clampedRef.current) {
      onChangeRef.current(next);
    }
  };

  const handleKeyDown = (e: React.KeyboardEvent<HTMLDivElement>) => {
    if (disabled) return;
    let next: number | null = null;
    if (e.key === "ArrowLeft" || e.key === "ArrowDown") {
      next = Math.max(min, clamped - 1);
    } else if (e.key === "ArrowRight" || e.key === "ArrowUp") {
      next = Math.min(safeMax, clamped + 1);
    } else if (e.key === "Home") {
      next = min;
    } else if (e.key === "End") {
      next = safeMax;
    }
    if (next !== null) {
      e.preventDefault();
      if (next !== clamped) {
        onChange(next);
      }
    }
  };

  const fillToneClass =
    ratio < 0.35
      ? "eg-opacity-fill-low"
      : ratio < 0.72
        ? "eg-opacity-fill-med"
        : "eg-opacity-fill-high";

  return (
    <div
      ref={trackRef}
      role="slider"
      tabIndex={disabled ? -1 : 0}
      aria-label="水印透明度"
      aria-valuemin={min}
      aria-valuemax={safeMax}
      aria-valuenow={clamped}
      aria-valuetext={`${clamped}%`}
      onPointerDown={handlePointerDown}
      onPointerMove={handlePointerMove}
      onPointerUp={(e) => {
        if (pointerIdRef.current === e.pointerId) endInteraction(true);
      }}
      onPointerCancel={(e) => {
        if (pointerIdRef.current === e.pointerId) endInteraction(true);
      }}
      onLostPointerCapture={(e) => {
        if (pointerIdRef.current === e.pointerId) endInteraction(true);
      }}
      onKeyDown={handleKeyDown}
      className={`relative h-8 w-full rounded-full bg-surface dark:bg-canvas border border-hairline-strong shadow-[inset_0_1px_2px_rgba(12,41,126,0.08)] dark:shadow-[inset_0_2px_4px_rgba(0,0,0,0.5)] overflow-hidden select-none touch-none focus:outline-none focus-visible:ring-2 focus-visible:ring-rose-500/60 ${
        disabled ? "opacity-45 cursor-not-allowed" : "cursor-ew-resize"
      }`}
    >
      {/* Subtle Progressive Detent Dots */}
      <div
        aria-hidden="true"
        className="pointer-events-none absolute inset-y-0 left-3.5 right-3.5 z-[2] flex items-center justify-between"
      >
        {[0, 0.25, 0.5, 0.75, 1].map((stop) => (
          <span
            key={stop}
            className={`w-[3px] h-[3px] rounded-full transition-colors duration-150 ${
              ratio >= stop ? "bg-white/55" : "bg-ink-subtle/40"
            }`}
          />
        ))}
      </div>

      {/* GPU-Composited Fluid Energy Fill */}
      <div
        aria-hidden="true"
        style={{
          width: fillPct >= 99 ? "calc(100% - 4px)" : `${fillPct.toFixed(1)}%`,
        }}
        className={`eg-fluid-thumb pointer-events-none absolute top-[2px] bottom-[2px] left-[2px] rounded-full z-[1] ${
          dragging
            ? "transition-none"
            : "transition-[width,box-shadow] duration-150 ease-out"
        } ${fillToneClass}`}
      />

      {/* Centered Frosted Value Pill */}
      <div
        aria-hidden="true"
        className={`pointer-events-none absolute left-1/2 top-1/2 -translate-x-1/2 -translate-y-1/2 z-[3] h-[22px] px-2.5 rounded-full bg-slate-950/72 dark:bg-black/75 border border-white/15 backdrop-blur-md shadow-xs inline-flex items-center gap-1.5 text-[11px] text-white whitespace-nowrap transition-transform duration-150 ${
          dragging ? "scale-[1.03]" : ""
        }`}
      >
        <span className="font-medium opacity-90">水印透明度</span>
        <span className="opacity-40">·</span>
        <span className="font-mono-code font-bold tabular-nums">{clamped}%</span>
      </div>
    </div>
  );
}
