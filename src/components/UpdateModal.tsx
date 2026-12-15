import { useEffect } from "react";
import {
  ArrowRight,
  Download,
  ExternalLink,
  Sparkles,
  X,
} from "lucide-react";
import type { UpdateInfo, UpdateProgressPayload } from "../types";

interface UpdateModalProps {
  info: UpdateInfo | null;
  installing: boolean;
  progress: UpdateProgressPayload | null;
  errorText: string;
  onInstall: () => void;
  onOpenRelease: () => void;
  onClose: () => void;
}

function formatMb(bytes: number): string {
  return `${(bytes / (1024 * 1024)).toFixed(2)} MB`;
}

export function UpdateModal({
  info,
  installing,
  progress,
  errorText,
  onInstall,
  onOpenRelease,
  onClose,
}: UpdateModalProps) {
  useEffect(() => {
    if (!info) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !installing) {
        onClose();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [info, installing, onClose]);

  if (!info || !info.available || !info.latest_version) return null;

  const pct = progress?.percent ?? null;
  const isVerifyingPhase = progress?.phase === "verifying";
  const isInstallingPhase = progress?.phase === "installing";
  const isPostDownload = isVerifyingPhase || isInstallingPhase;

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-[#0d0f15]/45 dark:bg-black/70 backdrop-blur-sm p-4">
      <div className="w-full max-w-[430px] rounded-[14px] bg-elevated border border-emerald-300 dark:border-emerald-400/35 shadow-modal overflow-hidden">
        {/* Header */}
        <div
          data-tauri-drag-region
          className="px-4 py-3 border-b border-hairline flex items-center justify-between select-none"
        >
          <div
            data-tauri-drag-region
            className="flex items-center gap-2 pointer-events-none"
          >
            <div className="w-7 h-7 rounded-lg bg-emerald-50 border border-emerald-200 dark:bg-emerald-500/15 dark:border-emerald-400/35 flex items-center justify-center text-emerald-600 dark:text-emerald-400">
              <Sparkles className="w-4 h-4" />
            </div>
            <div>
              <h2 className="text-[15px] font-bold text-ink leading-tight">
                发现新版本
              </h2>
              <p className="text-[12px] text-ink-muted">
                下载后自动执行 Ed25519 签名校验
              </p>
            </div>
          </div>
          <button
            type="button"
            onClick={onClose}
            disabled={installing}
            className="pressable h-7 w-7 rounded-md text-ink-muted hover:text-ink hover:bg-hover disabled:opacity-35 flex items-center justify-center cursor-pointer"
          >
            <X className="w-4 h-4" />
          </button>
        </div>

        {/* Body */}
        <div className="p-4 space-y-3">
          {/* Version Pill */}
          <div className="rounded-xl bg-recessed border border-hairline px-3 py-2.5 flex items-center justify-between gap-2">
            <div className="flex items-center gap-2 font-mono-code text-[13px] tabular-nums">
              <span className="px-2 py-0.5 rounded-md bg-surface border border-hairline text-ink-secondary">
                v{info.current_version}
              </span>
              <ArrowRight className="w-3.5 h-3.5 text-emerald-600 dark:text-emerald-400" />
              <span className="px-2 py-0.5 rounded-md bg-emerald-50 border border-emerald-300 text-emerald-700 dark:bg-emerald-500/15 dark:border-emerald-400/40 dark:text-emerald-300 font-semibold">
                v{info.latest_version}
              </span>
            </div>
            <span className="text-[11px] px-2 py-0.5 rounded-md bg-surface border border-hairline text-ink-muted">
              {info.can_auto_install ? "安装版" : "便携版"}
            </span>
          </div>

          {/* Release Notes */}
          {info.notes && info.notes.trim() && (
            <div className="rounded-xl bg-recessed border border-hairline p-3 space-y-1.5">
              <div className="text-[12px] font-medium text-ink-muted">
                更新说明
              </div>
              <div className="text-[12px] text-ink-secondary leading-relaxed whitespace-pre-wrap max-h-[150px] overflow-y-auto pr-1">
                {info.notes.trim()}
              </div>
            </div>
          )}

          {/* Portable edition hint */}
          {!info.can_auto_install && (
            <div className="rounded-xl bg-sky-50 border border-sky-200 dark:bg-sky-500/10 dark:border-sky-400/25 px-3 py-2 text-[12px] text-sky-800 dark:text-sky-200/90 leading-snug">
              当前运行在绿色便携模式，不支持应用内自动覆盖安装。请前往 GitHub Release 下载新版便携单文件替换即可（配置与备份自动保留）。
            </div>
          )}

          {/* Download / Install Progress */}
          {installing && (
            <div className="space-y-1.5">
              <div className="flex items-center justify-between text-[12px] text-ink-secondary">
                <span>
                  {isInstallingPhase
                    ? "签名校验通过，正在启动安装程序…"
                    : isVerifyingPhase
                      ? "下载完成，正在校验 Ed25519 签名…"
                      : "正在下载更新包…"}
                </span>
                <span className="font-mono-code tabular-nums text-emerald-700 dark:text-emerald-300">
                  {isPostDownload
                    ? "100%"
                    : pct !== null
                      ? `${pct}%`
                      : progress
                        ? formatMb(progress.downloaded)
                        : "准备中…"}
                </span>
              </div>
              <div className="h-1.5 w-full rounded-full bg-recessed overflow-hidden">
                <div
                  className="h-full bg-emerald-500 dark:bg-emerald-400 transition-all duration-200"
                  style={{
                    width: isPostDownload
                      ? "100%"
                      : pct !== null
                        ? `${Math.max(4, pct)}%`
                        : "35%",
                  }}
                />
              </div>
              {progress?.total ? (
                <div className="text-[11px] font-mono-code tabular-nums text-ink-subtle text-right">
                  {formatMb(progress.downloaded)} / {formatMb(progress.total)}
                </div>
              ) : null}
            </div>
          )}

          {errorText && (
            <div className="rounded-lg bg-rose-50 border border-rose-300 dark:bg-rose-500/15 dark:border-rose-400/35 px-3 py-2 text-[12px] text-rose-700 dark:text-rose-200 break-words">
              {errorText}
            </div>
          )}

          {/* Actions */}
          <div className="flex items-center justify-between gap-2 pt-1">
            <button
              type="button"
              onClick={onOpenRelease}
              disabled={installing}
              className="pressable h-9 px-2.5 rounded-lg text-[12px] text-ink-muted hover:text-ink hover:bg-hover disabled:opacity-40 flex items-center gap-1.5 cursor-pointer"
            >
              <ExternalLink className="w-3.5 h-3.5" />
              <span>Release 页面</span>
            </button>

            <div className="flex items-center gap-2">
              <button
                type="button"
                onClick={onClose}
                disabled={installing}
                className="pressable h-9 px-3.5 rounded-lg bg-recessed hover:bg-hover border border-hairline disabled:opacity-40 text-[13px] text-ink-secondary hover:text-ink cursor-pointer"
              >
                稍后
              </button>
              {info.can_auto_install ? (
                <button
                  type="button"
                  onClick={onInstall}
                  disabled={installing}
                  className="pressable h-9 px-4 rounded-lg bg-emerald-600 hover:bg-emerald-500 dark:bg-emerald-500 dark:hover:bg-emerald-400 disabled:opacity-45 text-white dark:text-[#05130E] text-[13px] font-semibold flex items-center gap-1.5 cursor-pointer"
                >
                  <Download className="w-3.5 h-3.5" />
                  <span>{installing ? "更新中…" : "立即下载并更新"}</span>
                </button>
              ) : (
                <button
                  type="button"
                  onClick={onOpenRelease}
                  className="pressable h-9 px-4 rounded-lg bg-emerald-600 hover:bg-emerald-500 dark:bg-emerald-500 dark:hover:bg-emerald-400 text-white dark:text-[#05130E] text-[13px] font-semibold flex items-center gap-1.5 cursor-pointer"
                >
                  <ExternalLink className="w-3.5 h-3.5" />
                  <span>前往下载新版</span>
                </button>
              )}
            </div>
          </div>
        </div>
      </div>
    </div>
  );
}
