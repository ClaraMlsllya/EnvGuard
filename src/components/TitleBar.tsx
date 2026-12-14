import {
  ArrowUpCircle,
  History,
  Minimize2,
  Minus,
  Pin,
  Settings,
  X,
} from "lucide-react";
import type { EnvLevel } from "../types";

interface TitleBarProps {
  level: EnvLevel;
  projectName: string;
  topmost: boolean;
  closeAction: string;
  backupCount: number;
  busy: boolean;
  initialized: boolean;
  updateVersion: string | null;
  onOpenUpdate: () => void;
  onToggleTopmost: () => void;
  onOpenBackups: () => void;
  onCollapse: () => void;
  onOpenSettings: () => void;
  onMinimize: () => void;
  onClose: () => void;
}

const DOT_COLORS: Record<EnvLevel, string> = {
  dev: "bg-[#B6FF3B] shadow-[0_0_8px_#B6FF3B]",
  prod: "bg-[#FF4D4D] shadow-[0_0_8px_#FF4D4D] animate-pulse",
  unknown: "bg-[#FFB74D] shadow-[0_0_8px_#FFB74D]",
  error: "bg-[#90A4AE]",
};

export function TitleBar({
  level,
  projectName,
  topmost,
  closeAction,
  backupCount,
  busy,
  initialized,
  updateVersion,
  onOpenUpdate,
  onToggleTopmost,
  onOpenBackups,
  onCollapse,
  onOpenSettings,
  onMinimize,
  onClose,
}: TitleBarProps) {
  return (
    <header
      data-tauri-drag-region
      className="h-9 shrink-0 flex items-center justify-between px-3 border-b border-white/[0.06] bg-black/25 select-none"
    >
      {/* Left: Brand & Project pill (draggable) */}
      <div
        data-tauri-drag-region
        className="flex items-center gap-2 min-w-0 pointer-events-none"
      >
        <span className={`w-2 h-2 rounded-full shrink-0 ${DOT_COLORS[level]}`} />
        <span className="text-[12px] font-semibold tracking-wide text-white/90">
          EnvGuard
        </span>
        {initialized && (
          <span className="text-[11px] text-white/50 truncate max-w-[160px] px-1.5 py-0.5 rounded bg-white/[0.05] border border-white/[0.06]">
            {projectName}
          </span>
        )}
      </div>

      {/* Right: Window & Quick Actions */}
      <div className="flex items-center gap-0.5">
        {updateVersion && (
          <button
            type="button"
            onClick={onOpenUpdate}
            disabled={busy}
            title={`发现新版本 v${updateVersion}，点击查看更新`}
            className="h-6 px-1.5 mr-0.5 rounded-md bg-sky-500/20 hover:bg-sky-500/30 disabled:opacity-45 border border-sky-400/45 text-sky-200 flex items-center gap-1 text-[10.5px] font-medium transition-colors cursor-pointer shrink-0 whitespace-nowrap"
          >
            <ArrowUpCircle className="w-3 h-3 shrink-0" />
            <span>v{updateVersion}</span>
          </button>
        )}
        {initialized && (
          <>
            <button
              type="button"
              onClick={onToggleTopmost}
              title={topmost ? "已置顶（点击取消）" : "窗口置顶"}
              className={`h-6 px-1.5 rounded-md flex items-center gap-1 text-[11px] transition-colors cursor-pointer ${
                topmost
                  ? level === "prod"
                    ? "bg-[#FF4D4D]/20 text-[#FF8A80] border border-[#FF4D4D]/40"
                    : "bg-[#B6FF3B]/15 text-[#B6FF3B] border border-[#B6FF3B]/35"
                  : "text-white/50 hover:text-white/90 hover:bg-white/[0.07]"
              }`}
            >
              <Pin className="w-3 h-3" />
              <span>{topmost ? "已置顶" : "置顶"}</span>
            </button>

            <button
              type="button"
              onClick={onOpenBackups}
              disabled={busy}
              title="自动备份与一键回滚"
              className="relative h-6 w-7 rounded-md flex items-center justify-center text-white/55 hover:text-white hover:bg-white/[0.08] disabled:opacity-40 transition-colors cursor-pointer"
            >
              <History className="w-3.5 h-3.5" />
              {backupCount > 0 && (
                <span className="absolute -top-0.5 -right-0.5 min-w-[14px] h-[14px] px-0.5 rounded-full bg-white/15 text-[9px] leading-[14px] text-center text-white/90 font-medium">
                  {backupCount > 99 ? "99" : backupCount}
                </span>
              )}
            </button>

            <button
              type="button"
              onClick={onCollapse}
              disabled={busy}
              title="收起为悬浮球"
              className="h-6 w-7 rounded-md flex items-center justify-center text-white/55 hover:text-white hover:bg-white/[0.08] disabled:opacity-40 transition-colors cursor-pointer"
            >
              <Minimize2 className="w-3.5 h-3.5" />
            </button>

            <button
              type="button"
              onClick={onOpenSettings}
              disabled={busy}
              title="设置"
              className="h-6 w-7 rounded-md flex items-center justify-center text-white/55 hover:text-white hover:bg-white/[0.08] disabled:opacity-40 transition-colors cursor-pointer"
            >
              <Settings className="w-3.5 h-3.5" />
            </button>

            <div className="w-px h-3.5 bg-white/10 mx-1" />
          </>
        )}

        <button
          type="button"
          onClick={onMinimize}
          title="最小化到系统托盘"
          className="h-6 w-7 rounded-md flex items-center justify-center text-white/55 hover:text-white hover:bg-white/[0.08] transition-colors cursor-pointer"
        >
          <Minus className="w-3.5 h-3.5" />
        </button>

        <button
          type="button"
          onClick={onClose}
          title={
            closeAction === "minimize"
              ? "最小化到系统托盘（可在设置中修改）"
              : "彻底退出 EnvGuard（可在设置中修改）"
          }
          className="h-6 w-7 rounded-md flex items-center justify-center text-white/55 hover:text-white hover:bg-[#E53935] transition-colors cursor-pointer"
        >
          <X className="w-3.5 h-3.5" />
        </button>
      </div>
    </header>
  );
}
