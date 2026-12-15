import { useEffect, useState } from "react";
import {
  ChevronDown,
  ChevronRight,
  FolderOpen,
  History,
  Lock,
  RefreshCw,
  RotateCcw,
  X,
} from "lucide-react";
import { api } from "../api";
import type { BackupDiffPreview, BackupItem, EnvLevel } from "../types";

interface BackupDrawerProps {
  open: boolean;
  busy: boolean;
  escapeDisabled?: boolean;
  onClose: () => void;
  onRequestRollback: (item: BackupItem) => void;
}

const LEVEL_BADGE: Record<EnvLevel, string> = {
  dev: "bg-emerald-50 text-emerald-700 border-emerald-300 dark:bg-emerald-500/15 dark:text-emerald-300 dark:border-emerald-400/35",
  prod: "bg-rose-50 text-rose-700 border-rose-300 dark:bg-rose-500/15 dark:text-rose-300 dark:border-rose-400/40",
  unknown: "bg-amber-50 text-amber-800 border-amber-300 dark:bg-amber-500/15 dark:text-amber-300 dark:border-amber-400/35",
  error: "bg-slate-100 text-slate-600 border-slate-300 dark:bg-white/10 dark:text-white/55 dark:border-white/15",
};

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  return `${(bytes / 1024).toFixed(1)} KB`;
}

export function BackupDrawer({
  open,
  busy,
  escapeDisabled = false,
  onClose,
  onRequestRollback,
}: BackupDrawerProps) {
  const [items, setItems] = useState<BackupItem[]>([]);
  const [loading, setLoading] = useState(false);
  const [expandedFile, setExpandedFile] = useState<string | null>(null);
  const [diffMap, setDiffMap] = useState<Record<string, BackupDiffPreview>>({});
  const [diffLoading, setDiffLoading] = useState<string | null>(null);

  const loadList = async () => {
    setLoading(true);
    try {
      const list = await api.listBackups();
      setItems(list);
    } catch {
      setItems([]);
    } finally {
      setLoading(false);
    }
  };

  useEffect(() => {
    if (open) {
      setExpandedFile(null);
      setDiffMap({});
      void loadList();
    }
  }, [open]);

  useEffect(() => {
    if (!open || escapeDisabled) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [open, escapeDisabled, onClose]);

  const togglePreview = async (filename: string) => {
    if (expandedFile === filename) {
      setExpandedFile(null);
      return;
    }
    setExpandedFile(filename);
    if (!diffMap[filename]) {
      setDiffLoading(filename);
      try {
        const diff = await api.previewBackup(filename);
        setDiffMap((prev) => ({ ...prev, [filename]: diff }));
      } catch {
        // Ignore preview error; user can still inspect folder
      } finally {
        setDiffLoading(null);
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
          <History className="w-4 h-4 text-emerald-600 dark:text-emerald-400" />
          <span className="text-[14px] font-semibold text-ink">
            自动备份与一键回滚
          </span>
          <span className="text-[11px] px-2 py-0.5 rounded-md bg-recessed border border-hairline text-ink-muted tabular-nums">
            保留最近 20 份
          </span>
        </div>

        <div className="flex items-center gap-1">
          <button
            type="button"
            onClick={() => void api.openFolder("backups")}
            title="在资源管理器中打开备份目录"
            className="pressable h-8 px-2.5 rounded-md text-[12px] text-ink-secondary hover:text-ink hover:bg-hover flex items-center gap-1.5 cursor-pointer"
          >
            <FolderOpen className="w-3.5 h-3.5" />
            <span>目录</span>
          </button>
          <button
            type="button"
            onClick={() => void loadList()}
            title="刷新列表"
            className="pressable h-8 w-8 rounded-md text-ink-muted hover:text-ink hover:bg-hover flex items-center justify-center cursor-pointer"
          >
            <RefreshCw className={`w-4 h-4 ${loading ? "animate-spin" : ""}`} />
          </button>
          <button
            type="button"
            onClick={onClose}
            className="pressable h-8 w-8 rounded-md text-ink-muted hover:text-ink hover:bg-hover flex items-center justify-center cursor-pointer"
          >
            <X className="w-4 h-4" />
          </button>
        </div>
      </div>

      {/* Info strip */}
      <div className="px-4 py-2.5 text-[12px] text-ink-muted bg-recessed/70 border-b border-hairline">
        每次切换或回滚前均自动备份当前 <code className="font-mono-code text-ink">.env</code>；回滚到生产备份同样需要切换密码验证。
      </div>

      {/* List */}
      <div className="flex-1 overflow-y-auto p-3.5 space-y-2.5">
        {loading && items.length === 0 ? (
          <div className="h-full flex items-center justify-center text-[13px] text-ink-muted">
            正在读取备份列表…
          </div>
        ) : items.length === 0 ? (
          <div className="h-full flex flex-col items-center justify-center gap-2 text-ink-muted">
            <History className="w-8 h-8 opacity-40" />
            <p className="text-[13px]">暂无备份记录</p>
            <p className="text-[12px] text-ink-subtle">
              执行环境切换时会自动生成历史快照
            </p>
          </div>
        ) : (
          items.map((item) => {
            const expanded = expandedFile === item.filename;
            const diff = diffMap[item.filename];
            const isProd = item.level === "prod";

            return (
              <div
                key={item.filename}
                className="rounded-xl bg-surface border border-transparent hover:border-hairline-strong shadow-card dark:border-hairline dark:hover:border-hairline-strong transition-colors duration-150 overflow-hidden"
              >
                <div className="p-3 flex items-center justify-between gap-2.5">
                  <button
                    type="button"
                    onClick={() => void togglePreview(item.filename)}
                    className="flex-1 min-w-0 text-left flex items-center gap-2 cursor-pointer"
                  >
                    {expanded ? (
                      <ChevronDown className="w-4 h-4 text-ink-muted shrink-0" />
                    ) : (
                      <ChevronRight className="w-4 h-4 text-ink-muted shrink-0" />
                    )}
                    <div className="min-w-0 flex-1">
                      <div className="flex items-center gap-1.5">
                        <span
                          className={`text-[11px] px-1.5 py-0.5 rounded-md border font-medium shrink-0 ${LEVEL_BADGE[item.level]}`}
                        >
                          {item.badge}
                        </span>
                        <span className="font-mono-code text-[13px] text-ink truncate">
                          {item.db_value}
                        </span>
                        {item.is_current_same && (
                          <span className="text-[11px] px-1.5 py-0.5 rounded-md bg-recessed border border-hairline text-ink-secondary shrink-0">
                            与当前一致
                          </span>
                        )}
                      </div>
                      <div className="mt-1 flex items-center gap-2 text-[11px] text-ink-muted tabular-nums">
                        <span>{item.created_at}</span>
                        <span>·</span>
                        <span>{formatBytes(item.size_bytes)}</span>
                      </div>
                    </div>
                  </button>

                  <button
                    type="button"
                    disabled={busy || item.is_current_same}
                    onClick={() => onRequestRollback(item)}
                    className={`pressable h-8 px-3 rounded-lg text-[12px] font-medium flex items-center gap-1.5 shrink-0 cursor-pointer disabled:opacity-35 disabled:cursor-not-allowed ${
                      isProd
                        ? "bg-rose-50 hover:bg-rose-100 text-rose-700 border border-rose-300 dark:bg-rose-500/15 dark:hover:bg-rose-500/25 dark:text-rose-300 dark:border-rose-400/35"
                        : "bg-recessed hover:bg-hover text-ink-secondary hover:text-ink border border-hairline"
                    }`}
                  >
                    {isProd ? (
                      <Lock className="w-3.5 h-3.5" />
                    ) : (
                      <RotateCcw className="w-3.5 h-3.5" />
                    )}
                    <span>回滚</span>
                  </button>
                </div>

                {expanded && (
                  <div className="px-3.5 pb-3 pt-2.5 border-t border-hairline bg-recessed text-[12px] space-y-1.5">
                    {diffLoading === item.filename ? (
                      <div className="text-ink-muted">正在分析变更摘要…</div>
                    ) : diff ? (
                      diff.is_identical ? (
                        <div className="text-ink-muted">
                          该备份与当前 .env 内容完全一致。
                        </div>
                      ) : (
                        <>
                          <div className="text-ink-secondary">
                            数据库：
                            <span className="font-mono-code text-ink">
                              {diff.current_db}
                            </span>{" "}
                            →{" "}
                            <span
                              className={`font-mono-code font-semibold ${
                                isProd
                                  ? "text-rose-600 dark:text-rose-300"
                                  : "text-emerald-700 dark:text-emerald-300"
                              }`}
                            >
                              {diff.backup_db}
                            </span>
                          </div>
                          {diff.changed_keys.length > 0 && (
                            <div className="text-ink-muted">
                              变更键：
                              <span className="font-mono-code text-amber-700 dark:text-amber-300/90">
                                {diff.changed_keys.join(", ")}
                              </span>
                            </div>
                          )}
                          {diff.added_keys.length > 0 && (
                            <div className="text-ink-muted">
                              恢复后新增键：
                              <span className="font-mono-code text-emerald-700 dark:text-emerald-300/90">
                                {diff.added_keys.join(", ")}
                              </span>
                            </div>
                          )}
                          {diff.removed_keys.length > 0 && (
                            <div className="text-ink-muted">
                              恢复后移除键：
                              <span className="font-mono-code text-rose-600 dark:text-rose-300/90">
                                {diff.removed_keys.join(", ")}
                              </span>
                            </div>
                          )}
                          {diff.changed_keys.length === 0 &&
                            diff.added_keys.length === 0 &&
                            diff.removed_keys.length === 0 && (
                              <div className="text-ink-muted">
                                仅注释、空行或换行格式存在差异。
                              </div>
                            )}
                        </>
                      )
                    ) : (
                      <div className="text-ink-muted">暂无差异详情</div>
                    )}
                    <div className="text-[11px] font-mono-code text-ink-subtle truncate">
                      文件：{item.filename}
                    </div>
                  </div>
                )}
              </div>
            );
          })
        )}
      </div>
    </div>
  );
}
