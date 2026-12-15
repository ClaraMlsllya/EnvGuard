import {
  ArrowUpCircle,
  History,
  Minus,
  Pin,
  Settings,
  X,
} from "lucide-react";
import { OwlBadge } from "./OwlBadge";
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
  onOpenSettings: () => void;
  onHideToTaskbar: () => void;
  onClose: () => void;
}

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
  onOpenSettings,
  onHideToTaskbar,
  onClose,
}: TitleBarProps) {
  return (
    <header
      data-tauri-drag-region
      className="h-10 shrink-0 flex items-center justify-between gap-2 px-3.5 border-b border-hairline bg-surface/90 dark:bg-canvas/90 select-none"
    >
      {/* Left: Sentinel Owl Brand & Project pill (draggable) */}
      <div
        data-tauri-drag-region
        className="flex items-center gap-2 min-w-0 pointer-events-none"
      >
        <OwlBadge level={level} size={20} />
        <span className="text-[13px] font-semibold tracking-tight text-ink shrink-0">
          EnvGuard
        </span>
        {initialized && projectName && (
          <span className="text-[12px] text-ink-secondary truncate max-w-[180px] px-2 py-0.5 rounded-md bg-subtle border border-hairline">
            {projectName}
          </span>
        )}
      </div>

      {/* Right: Window & Quick Actions */}
      <div className="flex items-center gap-0.5 shrink-0">
        {updateVersion && (
          <button
            type="button"
            onClick={onOpenUpdate}
            disabled={busy}
            title={`发现新版本 v${updateVersion}，点击查看更新`}
            className="pressable h-7 px-2 mr-0.5 rounded-md bg-sky-500/10 hover:bg-sky-500/18 dark:bg-sky-500/18 dark:hover:bg-sky-500/28 disabled:opacity-45 border border-sky-500/30 dark:border-sky-400/35 text-sky-700 dark:text-sky-200 flex items-center gap-1 text-[11px] font-medium tabular-nums cursor-pointer shrink-0 whitespace-nowrap"
          >
            <ArrowUpCircle className="w-3.5 h-3.5 shrink-0" />
            <span>v{updateVersion}</span>
          </button>
        )}
        {initialized && (
          <>
            <button
              type="button"
              onClick={onToggleTopmost}
              title={topmost ? "已置顶（点击取消）" : "窗口置顶"}
              className={`pressable h-7 px-2 rounded-md flex items-center gap-1 text-[12px] whitespace-nowrap shrink-0 cursor-pointer ${
                topmost
                  ? level === "prod"
                    ? "bg-rose-500/10 dark:bg-rose-500/18 text-rose-700 dark:text-rose-300 border border-rose-500/30 dark:border-rose-400/35"
                    : "bg-emerald-500/10 dark:bg-emerald-500/15 text-emerald-700 dark:text-emerald-300 border border-emerald-500/30 dark:border-emerald-400/35"
                  : "text-ink-muted hover:text-ink hover:bg-hover border border-transparent"
              }`}
            >
              <Pin className="w-3.5 h-3.5 shrink-0" />
              <span>{topmost ? "已置顶" : "置顶"}</span>
            </button>

            <button
              type="button"
              onClick={onOpenBackups}
              disabled={busy}
              title="自动备份与一键回滚"
              className="pressable relative h-7 w-8 rounded-md flex items-center justify-center shrink-0 text-ink-muted hover:text-ink hover:bg-hover disabled:opacity-40 cursor-pointer"
            >
              <History className="w-4 h-4" />
              {backupCount > 0 && (
                <span className="absolute -top-0.5 -right-0.5 min-w-[15px] h-[15px] px-1 rounded-full bg-recessed dark:bg-elevated border border-hairline text-[10px] leading-[13px] text-center text-ink-secondary font-medium tabular-nums">
                  {backupCount > 99 ? "99" : backupCount}
                </span>
              )}
            </button>

            <button
              type="button"
              onClick={onOpenSettings}
              disabled={busy}
              title="设置"
              className="pressable h-7 w-8 rounded-md flex items-center justify-center shrink-0 text-ink-muted hover:text-ink hover:bg-hover disabled:opacity-40 cursor-pointer"
            >
              <Settings className="w-4 h-4" />
            </button>

            <div className="w-px h-4 bg-hairline-strong mx-1 shrink-0" />
          </>
        )}

        <button
          type="button"
          onClick={onHideToTaskbar}
          title="收起到任务栏 / 托盘"
          className="pressable h-7 w-8 rounded-md flex items-center justify-center shrink-0 text-ink-muted hover:text-ink hover:bg-hover cursor-pointer"
        >
          <Minus className="w-4 h-4" />
        </button>

        <button
          type="button"
          onClick={onClose}
          title={
            closeAction === "minimize"
              ? "收起到任务栏 / 托盘（可在设置中修改）"
              : "彻底退出 EnvGuard（可在设置中修改）"
          }
          className="pressable h-7 w-8 rounded-md flex items-center justify-center shrink-0 text-ink-muted hover:text-white hover:bg-rose-600 cursor-pointer"
        >
          <X className="w-4 h-4" />
        </button>
      </div>
    </header>
  );
}
