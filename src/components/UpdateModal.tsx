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
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/70 backdrop-blur-sm p-4">
      <div className="w-full max-w-[430px] rounded-2xl bg-[#161A1E] border border-[#B6FF3B]/35 shadow-[0_18px_50px_rgba(0,0,0,0.7)] overflow-hidden">
        {/* Header */}
        <div
          data-tauri-drag-region
          className="px-4 py-3 border-b border-white/[0.08] flex items-center justify-between select-none"
        >
          <div
            data-tauri-drag-region
            className="flex items-center gap-2 pointer-events-none"
          >
            <div className="w-7 h-7 rounded-lg bg-[#B6FF3B]/15 border border-[#B6FF3B]/35 flex items-center justify-center text-[#B6FF3B]">
              <Sparkles className="w-4 h-4" />
            </div>
            <div>
              <h2 className="text-[14px] font-bold text-white leading-tight">
                发现新版本
              </h2>
              <p className="text-[10.5px] text-white/50">
                下载后自动执行 Ed25519 签名校验
              </p>
            </div>
          </div>
          <button
            type="button"
            onClick={onClose}
            disabled={installing}
            className="p-1 rounded-lg text-white/45 hover:text-white hover:bg-white/10 disabled:opacity-35 transition-colors cursor-pointer"
          >
            <X className="w-4 h-4" />
          </button>
        </div>

        {/* Body */}
        <div className="p-4 space-y-3">
          {/* Version Pill */}
          <div className="rounded-xl bg-black/35 border border-white/[0.07] px-3 py-2.5 flex items-center justify-between gap-2">
            <div className="flex items-center gap-2 font-mono-code text-[13px]">
              <span className="px-2 py-0.5 rounded bg-white/[0.06] text-white/70">
                v{info.current_version}
              </span>
              <ArrowRight className="w-3.5 h-3.5 text-[#B6FF3B]" />
              <span className="px-2 py-0.5 rounded bg-[#B6FF3B]/15 border border-[#B6FF3B]/40 text-[#B6FF3B] font-semibold">
                v{info.latest_version}
              </span>
            </div>
            <span className="text-[10px] px-1.5 py-0.5 rounded bg-white/[0.06] text-white/55">
              {info.can_auto_install ? "安装版" : "便携版"}
            </span>
          </div>

          {/* Release Notes */}
          {info.notes && info.notes.trim() && (
            <div className="rounded-xl bg-white/[0.025] border border-white/[0.06] p-3 space-y-1">
              <div className="text-[10.5px] font-medium text-white/50">
                更新说明
              </div>
              <div className="text-[11.5px] text-white/80 leading-relaxed whitespace-pre-wrap max-h-[140px] overflow-y-auto pr-1">
                {info.notes.trim()}
              </div>
            </div>
          )}

          {/* Portable edition hint */}
          {!info.can_auto_install && (
            <div className="rounded-xl bg-sky-500/10 border border-sky-400/25 px-3 py-2 text-[11px] text-sky-200/90 leading-snug">
              当前运行在绿色便携模式，不支持应用内自动覆盖安装。请前往 GitHub Release 下载新版便携单文件替换即可（配置与备份自动保留）。
            </div>
          )}

          {/* Download / Install Progress */}
          {installing && (
            <div className="space-y-1.5">
              <div className="flex items-center justify-between text-[11px] text-white/70">
                <span>
                  {isInstallingPhase
                    ? "签名校验通过，正在启动安装程序…"
                    : isVerifyingPhase
                      ? "下载完成，正在校验 Ed25519 签名…"
                      : "正在下载更新包…"}
                </span>
                <span className="font-mono-code text-[#B6FF3B]">
                  {isPostDownload
                    ? "100%"
                    : pct !== null
                      ? `${pct}%`
                      : progress
                        ? formatMb(progress.downloaded)
                        : "准备中…"}
                </span>
              </div>
              <div className="h-1.5 w-full rounded-full bg-white/10 overflow-hidden">
                <div
                  className="h-full bg-[#B6FF3B] transition-all duration-200"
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
                <div className="text-[10px] font-mono-code text-white/40 text-right">
                  {formatMb(progress.downloaded)} / {formatMb(progress.total)}
                </div>
              ) : null}
            </div>
          )}

          {errorText && (
            <div className="rounded-lg bg-[#FF4D4D]/15 border border-[#FF4D4D]/35 px-3 py-2 text-[11px] text-[#FF8A80] break-words">
              {errorText}
            </div>
          )}

          {/* Actions */}
          <div className="flex items-center justify-between gap-2 pt-1">
            <button
              type="button"
              onClick={onOpenRelease}
              disabled={installing}
              className="h-8 px-2.5 rounded-lg text-[11px] text-white/60 hover:text-white hover:bg-white/[0.08] disabled:opacity-40 flex items-center gap-1 transition-colors cursor-pointer"
            >
              <ExternalLink className="w-3.5 h-3.5" />
              <span>Release 页面</span>
            </button>

            <div className="flex items-center gap-2">
              <button
                type="button"
                onClick={onClose}
                disabled={installing}
                className="h-8 px-3 rounded-lg bg-white/[0.08] hover:bg-white/[0.14] disabled:opacity-40 text-[12px] text-white/80 transition-colors cursor-pointer"
              >
                稍后
              </button>
              {info.can_auto_install ? (
                <button
                  type="button"
                  onClick={onInstall}
                  disabled={installing}
                  className="h-8 px-3.5 rounded-lg bg-[#B6FF3B] hover:bg-[#A5F032] disabled:opacity-45 text-[#0B0D0E] text-[12px] font-semibold flex items-center gap-1.5 transition-colors cursor-pointer"
                >
                  <Download className="w-3.5 h-3.5" />
                  <span>{installing ? "更新中…" : "立即下载并更新"}</span>
                </button>
              ) : (
                <button
                  type="button"
                  onClick={onOpenRelease}
                  className="h-8 px-3.5 rounded-lg bg-[#B6FF3B] hover:bg-[#A5F032] text-[#0B0D0E] text-[12px] font-semibold flex items-center gap-1.5 transition-colors cursor-pointer"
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
