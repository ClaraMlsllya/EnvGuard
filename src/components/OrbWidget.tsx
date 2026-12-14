import { useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { api } from "../api";
import type { EnvLevel, EnvSnapshot, OrbDockPayload } from "../types";

interface OrbTheme {
  label: string;
  subLabel: string;
  bodyGradient: string;
  ringStart: string;
  ringEnd: string;
  innerGlow: string;
  dotColor: string;
  dotShadow: string;
  textColor: string;
  subColor: string;
  dropShadow: string;
  rimHighlight: string;
}

const ORB_THEME: Record<EnvLevel, OrbTheme> = {
  dev: {
    label: "开发",
    subLabel: "DEV",
    bodyGradient:
      "radial-gradient(circle at 50% 18%, #202A24 0%, #131815 58%, #0B0E0C 100%)",
    ringStart: "#B6FF3B",
    ringEnd: "#1F9D55",
    innerGlow: "rgba(182, 255, 59, 0.22)",
    dotColor: "#B6FF3B",
    dotShadow: "0 0 6px #B6FF3B",
    textColor: "#F2FFE0",
    subColor: "rgba(182, 255, 59, 0.78)",
    dropShadow:
      "0 6px 14px rgba(0, 0, 0, 0.45), 0 0 10px rgba(182, 255, 59, 0.16)",
    rimHighlight: "rgba(218, 255, 160, 0.35)",
  },
  prod: {
    label: "生产",
    subLabel: "PROD",
    bodyGradient:
      "radial-gradient(circle at 50% 18%, #F03E48 0%, #BD1524 58%, #7A0914 100%)",
    ringStart: "#FF9B9B",
    ringEnd: "#D5001F",
    innerGlow: "rgba(255, 130, 130, 0.28)",
    dotColor: "#FFFFFF",
    dotShadow: "0 0 6px rgba(255, 255, 255, 0.9)",
    textColor: "#FFFFFF",
    subColor: "rgba(255, 224, 224, 0.85)",
    dropShadow:
      "0 6px 16px rgba(140, 10, 20, 0.55), 0 0 12px rgba(255, 56, 68, 0.35)",
    rimHighlight: "rgba(255, 205, 205, 0.45)",
  },
  unknown: {
    label: "未知",
    subLabel: "ENV",
    bodyGradient:
      "radial-gradient(circle at 50% 18%, #2B241B 0%, #191510 58%, #100D0A 100%)",
    ringStart: "#FFD54F",
    ringEnd: "#E65100",
    innerGlow: "rgba(255, 183, 77, 0.2)",
    dotColor: "#FFB74D",
    dotShadow: "0 0 6px #FFB74D",
    textColor: "#FFF0D6",
    subColor: "rgba(255, 198, 112, 0.75)",
    dropShadow: "0 6px 14px rgba(0, 0, 0, 0.45)",
    rimHighlight: "rgba(255, 224, 178, 0.3)",
  },
  error: {
    label: "错误",
    subLabel: "ERR",
    bodyGradient:
      "radial-gradient(circle at 50% 18%, #252D32 0%, #161B1F 58%, #0E1214 100%)",
    ringStart: "#B0BEC5",
    ringEnd: "#546E7A",
    innerGlow: "rgba(176, 190, 197, 0.16)",
    dotColor: "#CFD8DC",
    dotShadow: "0 0 5px #B0BEC5",
    textColor: "#ECEFF1",
    subColor: "rgba(176, 190, 197, 0.72)",
    dropShadow: "0 6px 14px rgba(0, 0, 0, 0.45)",
    rimHighlight: "rgba(220, 230, 235, 0.25)",
  },
};

export function OrbWidget() {
  const [ready, setReady] = useState(false);
  const [level, setLevel] = useState<EnvLevel>("unknown");
  const [dbDisplay, setDbDisplay] = useState("—");
  const [dockEdge, setDockEdge] = useState<string | null>(null);
  const [peeked, setPeeked] = useState(false);
  const [pageHidden, setPageHidden] = useState(() => document.hidden);

  const dragRef = useRef<{
    active: boolean;
    moved: boolean;
    startX: number;
    startY: number;
    pointerId: number;
  } | null>(null);

  useEffect(() => {
    let disposed = false;

    const syncState = () => {
      void api
        .getInitialState()
        .then((snap) => {
          if (disposed) return;
          setLevel(snap.level);
          setDbDisplay(snap.db_display);
          setDockEdge(snap.orb_dock);
          setPeeked(snap.orb_peeked);
        })
        .catch(() => {
          // Ensure the orb still becomes visible & clickable even if initial IPC fails
        })
        .finally(() => {
          if (!disposed) {
            setReady(true);
          }
        });
    };
    syncState();

    const handleVisibility = () => {
      setPageHidden(document.hidden);
      if (!document.hidden) {
        syncState();
      }
    };
    const handleWindowBlur = () => {
      const drag = dragRef.current;
      if (drag?.active) {
        const wasMoved = drag.moved;
        dragRef.current = null;
        if (wasMoved) {
          void api.orbDragEnd();
        }
      }
    };
    document.addEventListener("visibilitychange", handleVisibility);
    window.addEventListener("blur", handleWindowBlur);

    const unlistenState = listen<EnvSnapshot>("env-state-changed", (event) => {
      if (disposed) return;
      setLevel(event.payload.level);
      setDbDisplay(event.payload.db_display);
      setDockEdge(event.payload.orb_dock);
      setPeeked(event.payload.orb_peeked);
      setReady(true);
    });
    const unlistenDock = listen<OrbDockPayload>("orb-dock-changed", (event) => {
      if (disposed) return;
      setDockEdge(event.payload.dock_edge);
      setPeeked(event.payload.peeked);
    });

    return () => {
      disposed = true;
      document.removeEventListener("visibilitychange", handleVisibility);
      window.removeEventListener("blur", handleWindowBlur);
      void unlistenState.then((fn) => fn());
      void unlistenDock.then((fn) => fn());
    };
  }, []);

  const handlePointerDown = (e: React.PointerEvent<HTMLDivElement>) => {
    if (e.button !== 0) return;
    e.currentTarget.setPointerCapture(e.pointerId);
    dragRef.current = {
      active: true,
      moved: false,
      startX: e.screenX,
      startY: e.screenY,
      pointerId: e.pointerId,
    };
  };

  const handlePointerMove = (e: React.PointerEvent<HTMLDivElement>) => {
    const drag = dragRef.current;
    if (!drag || !drag.active) return;
    // Recover cleanly if mouse button was released outside the window without firing pointerup
    if ((e.buttons & 1) === 0) {
      const wasMoved = drag.moved;
      dragRef.current = null;
      if (wasMoved) {
        void api.orbDragEnd();
      }
      return;
    }
    const dx = Math.abs(e.screenX - drag.startX);
    const dy = Math.abs(e.screenY - drag.startY);
    if (!drag.moved && (dx > 4 || dy > 4)) {
      drag.moved = true;
      void api.orbDragStart();
      return;
    }
    if (drag.moved) {
      void api.orbDragMove();
    }
  };

  const handlePointerUp = (e: React.PointerEvent<HTMLDivElement>) => {
    const drag = dragRef.current;
    if (!drag || !drag.active) return;
    if (e.currentTarget.hasPointerCapture(drag.pointerId)) {
      e.currentTarget.releasePointerCapture(drag.pointerId);
    }
    const wasMoved = drag.moved;
    dragRef.current = null;
    if (wasMoved) {
      void api.orbDragEnd();
    } else {
      void api.expandFromOrb();
    }
  };

  const handleContextMenu = (e: React.MouseEvent) => {
    e.preventDefault();
    void api.orbContextMenu();
  };

  const theme = ORB_THEME[level];
  const isProd = level === "prod";
  const dockedHidden = Boolean(dockEdge) && !peeked;

  // Anchor the 54px sphere directly to the real viewport edge (`0px` / `100%`) so
  // even when Windows enforces a wider SM_CXMINTRACK window width (~136-142dp),
  // the sphere still docks flush into the screen edge as a crisp half-circle and
  // never leaks into an adjacent monitor across dual-display seams.
  const positionStyle: React.CSSProperties = (() => {
    if (dockEdge === "left") {
      return {
        position: "absolute",
        top: "50%",
        left: dockedHidden ? "-24px" : "8px",
        transform: "translateY(-50%)",
        transition: "left 200ms cubic-bezier(0.22, 1, 0.36, 1)",
      };
    }
    if (dockEdge === "right") {
      return {
        position: "absolute",
        top: "50%",
        right: dockedHidden ? "-24px" : "8px",
        transform: "translateY(-50%)",
        transition: "right 200ms cubic-bezier(0.22, 1, 0.36, 1)",
      };
    }
    if (dockEdge === "top") {
      return {
        position: "absolute",
        left: "50%",
        top: dockedHidden ? "-24px" : "8px",
        transform: "translateX(-50%)",
        transition: "top 200ms cubic-bezier(0.22, 1, 0.36, 1)",
      };
    }
    if (dockEdge === "bottom") {
      return {
        position: "absolute",
        left: "50%",
        bottom: dockedHidden ? "-24px" : "8px",
        transform: "translateX(-50%)",
        transition: "bottom 200ms cubic-bezier(0.22, 1, 0.36, 1)",
      };
    }
    return {
      position: "absolute",
      left: "50%",
      top: "50%",
      transform: "translate(-50%, -50%)",
    };
  })();

  if (!ready) {
    return null;
  }

  return (
    <div
      className={`relative w-full h-full bg-transparent select-none overflow-hidden ${
        pageHidden ? "animations-paused" : ""
      }`}
      style={{
        fontFamily:
          '"Microsoft YaHei UI", "Microsoft YaHei", "Segoe UI", sans-serif',
      }}
      onContextMenu={handleContextMenu}
    >
      <div style={positionStyle}>
      <div
        role="button"
        title={`EnvGuard · ${theme.label} (${dbDisplay}) · 左键展开 / 拖拽停靠 / 右键菜单`}
        onPointerDown={handlePointerDown}
        onPointerMove={handlePointerMove}
        onPointerUp={handlePointerUp}
        onPointerCancel={handlePointerUp}
        className={`group relative w-[54px] h-[54px] rounded-full cursor-pointer transition-all duration-200 hover:scale-[1.05] active:scale-[0.94] ${
          dockedHidden ? "opacity-90 hover:opacity-100" : "opacity-100"
        }`}
      >
        {/* Expanding radar ring for production alert */}
        {isProd && (
          <span
            className="pointer-events-none absolute inset-0 rounded-full border border-[#FF5252]/75 orb-radar-ring"
          />
        )}

        {/* Crisp SVG outer gradient ring + subtle top specular arc */}
        <svg
          className="pointer-events-none absolute inset-0 w-full h-full"
          viewBox="0 0 54 54"
          fill="none"
        >
          <defs>
            <linearGradient
              id={`orb-ring-${level}`}
              x1="6"
              y1="4"
              x2="48"
              y2="50"
              gradientUnits="userSpaceOnUse"
            >
              <stop offset="0%" stopColor={theme.ringStart} />
              <stop offset="100%" stopColor={theme.ringEnd} />
            </linearGradient>
          </defs>
          <circle
            cx="27"
            cy="27"
            r="25.6"
            stroke={`url(#orb-ring-${level})`}
            strokeWidth="1.6"
          />
        </svg>

        {/* Main Obsidian / Ruby Sphere Body */}
        <div
          className="relative w-full h-full rounded-full flex flex-col items-center justify-center overflow-hidden"
          style={{
            background: theme.bodyGradient,
            boxShadow: `${theme.dropShadow}, inset 0 1px 1px ${theme.rimHighlight}, inset 0 -6px 12px ${theme.innerGlow}`,
          }}
        >
          {/* Minimalist top glass rim sheen (modern subtle arc, no retro pill) */}
          <div
            className="pointer-events-none absolute top-[1px] left-1/2 -translate-x-1/2 w-[34px] h-[14px] rounded-full"
            style={{
              background:
                "linear-gradient(180deg, rgba(255,255,255,0.22) 0%, rgba(255,255,255,0) 100%)",
            }}
          />

          {/* Top tiny status dot */}
          <span
            className={`w-[5px] h-[5px] rounded-full mb-[2px] ${
              isProd ? "orb-dot-breathe" : ""
            }`}
            style={{
              backgroundColor: theme.dotColor,
              boxShadow: theme.dotShadow,
            }}
          />

          {/* Crisp Chinese label */}
          <span
            className="text-[12.5px] font-semibold leading-none tracking-[0.06em]"
            style={{
              color: theme.textColor,
              textShadow: isProd
                ? "0 1px 2px rgba(0, 0, 0, 0.38)"
                : "0 1px 2px rgba(0, 0, 0, 0.65)",
            }}
          >
            {theme.label}
          </span>

          {/* Subtle micro badge */}
          <span
            className="mt-[2px] text-[7.5px] font-mono-code font-medium leading-none tracking-[0.12em]"
            style={{ color: theme.subColor }}
          >
            {theme.subLabel}
          </span>
        </div>
      </div>
      </div>
    </div>
  );
}
