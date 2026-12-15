import { useEffect, useRef, useState } from "react";
import {
  BookmarkPlus,
  ChevronDown,
  ChevronRight,
  FolderOpen,
  History,
  Lock,
  RefreshCw,
  RotateCcw,
  Sparkles,
  Trash2,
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
  onNotify?: (text: string, kind: "info" | "success" | "warning" | "error") => void;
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
  onNotify,
}: BackupDrawerProps) {
  const [items, setItems] = useState<BackupItem[]>([]);
  const [loading, setLoading] = useState(false);
  const [creating, setCreating] = useState(false);
  const [deduping, setDeduping] = useState(false);
  const [deletingFile, setDeletingFile] = useState<string | null>(null);
  const [confirmDeleteFile, setConfirmDeleteFile] = useState<string | null>(null);
  const [noteInput, setNoteInput] = useState("");
  const [expandedFile, setExpandedFile] = useState<string | null>(null);
  const [diffMap, setDiffMap] = useState<Record<string, BackupDiffPreview>>({});
  const [diffLoading, setDiffLoading] = useState<string | null>(null);
  const confirmTimerRef = useRef<number | null>(null);
  const loadSeqRef = useRef(0);
  const mountedRef = useRef(true);

  const actionBusy = busy || creating || deduping || deletingFile !== null;

  const clearConfirmDelete = () => {
    if (confirmTimerRef.current !== null) {
      window.clearTimeout(confirmTimerRef.current);
      confirmTimerRef.current = null;
    }
    setConfirmDeleteFile(null);
  };

  const armConfirmDelete = (filename: string) => {
    clearConfirmDelete();
    setConfirmDeleteFile(filename);
    confirmTimerRef.current = window.setTimeout(() => {
      confirmTimerRef.current = null;
      setConfirmDeleteFile(null);
    }, 4000);
  };

  const loadList = async () => {
    const seq = ++loadSeqRef.current;
    setLoading(true);
    try {
      const list = await api.listBackups();
      if (!mountedRef.current || seq !== loadSeqRef.current) return;
      setItems(list);
    } catch {
      if (!mountedRef.current || seq !== loadSeqRef.current) return;
      setItems([]);
    } finally {
      if (mountedRef.current && seq === loadSeqRef.current) {
        setLoading(false);
      }
    }
  };

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      if (confirmTimerRef.current !== null) {
        window.clearTimeout(confirmTimerRef.current);
      }
    };
  }, []);

  useEffect(() => {
    if (open) {
      setExpandedFile(null);
      setDiffMap({});
      setNoteInput("");
      clearConfirmDelete();
      void loadList();
    } else {
      loadSeqRef.current += 1;
      clearConfirmDelete();
    }
  }, [open]);

  useEffect(() => {
    if (!open || escapeDisabled) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        if (confirmDeleteFile) {
          clearConfirmDelete();
        } else {
          onClose();
        }
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [open, escapeDisabled, confirmDeleteFile, onClose]);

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

  const handleCreateManual = async (e: React.FormEvent) => {
    e.preventDefault();
    if (actionBusy) return;
    setCreating(true);
    clearConfirmDelete();
    try {
      const trimmed = noteInput.trim();
      const res = await api.createManualBackup(trimmed ? trimmed : null);
      setNoteInput("");
      setDiffMap({});
      onNotify?.(res.message, "success");
      await loadList();
    } catch (err) {
      onNotify?.(String(err), "error");
    } finally {
      setCreating(false);
    }
  };

  const handleDeduplicate = async () => {
    if (actionBusy) return;
    setDeduping(true);
    clearConfirmDelete();
    try {
      const removed = await api.deduplicateBackups();
      setDiffMap({});
      setExpandedFile(null);
      onNotify?.(
        removed > 0 ? `已清理 ${removed} 份重复自动备份` : "未发现可清理的重复备份",
        removed > 0 ? "success" : "info"
      );
      await loadList();
    } catch (err) {
      onNotify?.(String(err), "error");
    } finally {
      setDeduping(false);
    }
  };

  const handleConfirmDelete = async (filename: string) => {
    if (actionBusy) return;
    clearConfirmDelete();
    setDeletingFile(filename);
    try {
      await api.deleteBackup(filename);
      if (expandedFile === filename) {
        setExpandedFile(null);
      }
      setDiffMap((prev) => {
        if (!(filename in prev)) return prev;
        const next = { ...prev };
        delete next[filename];
        return next;
      });
      onNotify?.("已删除所选备份快照", "info");
      await loadList();
    } catch (err) {
      onNotify?.(String(err), "error");
    } finally {
      setDeletingFile(null);
    }
  };

  if (!open) return null;

  const duplicateCount = items.filter((item) => item.is_duplicate).length;

  return (
    <div className="fixed inset-0 z-40 bg-canvas/98 backdrop-blur-md flex flex-col text-ink">
      {/* Header (draggable) */}
      <div
        data-tauri-drag-region
        className="h-12 shrink-0 px-4 border-b border-hairline bg-surface/90 dark:bg-canvas/90 flex items-center justify-between gap-2 select-none"
      >
        <div
          data-tauri-drag-region
          className="flex items-center gap-2 min-w-0 pointer-events-none"
        >
          <History className="w-4 h-4 text-emerald-600 dark:text-emerald-400 shrink-0" />
          <span className="text-[14px] font-semibold text-ink shrink-0">
            备份与回滚
          </span>
          <span className="text-[11px] px-2 py-0.5 rounded-md bg-recessed border border-hairline text-ink-muted tabular-nums shrink-0 whitespace-nowrap">
            {items.length > 0 ? `共 ${items.length} 份 · 自动去重` : "自动去重"}
          </span>
        </div>

        <div className="flex items-center gap-1 shrink-0">
          <button
            type="button"
            onClick={() => void api.openFolder("backups")}
            title="在资源管理器中打开备份目录"
            className="pressable h-8 px-2.5 rounded-md text-[12px] text-ink-secondary hover:text-ink hover:bg-hover flex items-center gap-1.5 whitespace-nowrap shrink-0 cursor-pointer"
          >
            <FolderOpen className="w-3.5 h-3.5 shrink-0" />
            <span>目录</span>
          </button>
          <button
            type="button"
            onClick={() => void loadList()}
            title="刷新列表"
            className="pressable h-8 w-8 rounded-md text-ink-muted hover:text-ink hover:bg-hover flex items-center justify-center shrink-0 cursor-pointer"
          >
            <RefreshCw className={`w-4 h-4 ${loading ? "animate-spin" : ""}`} />
          </button>
          <button
            type="button"
            onClick={onClose}
            title="关闭"
            className="pressable h-8 w-8 rounded-md text-ink-muted hover:text-ink hover:bg-hover flex items-center justify-center shrink-0 cursor-pointer"
          >
            <X className="w-4 h-4" />
          </button>
        </div>
      </div>

      {/* Info strip */}
      <div className="px-4 py-2 text-[12px] text-ink-muted bg-recessed/70 border-b border-hairline">
        切换与回滚前自动按内容去重备份 <code className="font-mono-code text-ink">.env</code>；手动快照支持备注且不受自动清理覆盖。
      </div>

      {/* Manual Snapshot Creation Bar */}
      <form
        onSubmit={(e) => void handleCreateManual(e)}
        className="shrink-0 px-3.5 py-2.5 border-b border-hairline bg-surface/70 dark:bg-surface/40 flex items-center gap-2"
      >
        <input
          type="text"
          value={noteInput}
          onChange={(e) => setNoteInput(e.target.value)}
          maxLength={80}
          disabled={actionBusy}
          placeholder="保存当前 .env 快照备注（可选，如：改支付配置前）"
          className="flex-1 min-w-0 h-9 px-3 rounded-lg bg-surface dark:bg-recessed border border-hairline-strong focus:border-emerald-500/60 focus:outline-none text-[12px] text-ink placeholder:text-ink-subtle disabled:opacity-50"
        />
        <button
          type="submit"
          disabled={actionBusy}
          className="pressable h-9 px-3 rounded-lg text-[12px] font-medium flex items-center gap-1.5 shrink-0 whitespace-nowrap bg-emerald-50 hover:bg-emerald-100 text-emerald-700 border border-emerald-300 dark:bg-emerald-500/15 dark:hover:bg-emerald-500/25 dark:text-emerald-300 dark:border-emerald-400/35 disabled:opacity-40 disabled:cursor-not-allowed cursor-pointer"
        >
          <BookmarkPlus className="w-3.5 h-3.5 shrink-0" />
          <span>{creating ? "保存中…" : "保存快照"}</span>
        </button>
      </form>

      {/* Legacy Duplicate Cleanup Banner (only shown if pre-dedup duplicate copies exist) */}
      {duplicateCount > 0 && (
        <div className="shrink-0 px-3.5 py-2 bg-amber-50/90 dark:bg-amber-500/10 border-b border-amber-300/70 dark:border-amber-400/25 flex items-center justify-between gap-2 text-[12px] text-amber-900 dark:text-amber-200">
          <div className="flex items-center gap-1.5 min-w-0">
            <Sparkles className="w-3.5 h-3.5 shrink-0 text-amber-600 dark:text-amber-300" />
            <span className="truncate">
              检测到 {duplicateCount} 份旧版内容重复的自动备份
            </span>
          </div>
          <button
            type="button"
            disabled={actionBusy}
            onClick={() => void handleDeduplicate()}
            className="pressable h-7 px-2.5 rounded-md bg-amber-200/85 hover:bg-amber-300 text-amber-950 dark:bg-amber-400/20 dark:hover:bg-amber-400/35 dark:text-amber-100 text-[12px] font-medium shrink-0 whitespace-nowrap cursor-pointer disabled:opacity-40"
          >
            {deduping ? "清理中…" : "一键去重"}
          </button>
        </div>
      )}

      {/* List */}
      <div className="flex-1 overflow-y-auto p-3.5 space-y-2.5">
        {loading && items.length === 0 ? (
          <div className="h-full flex items-center justify-center text-[13px] text-ink-muted">
            正在读取备份列表…
          </div>
        ) : items.length === 0 ? (
          <div className="h-full flex flex-col items-center justify-center gap-2 text-ink-muted">
            <History className="w-8 h-8 opacity-40" />
            <p className="text-[13px]">暂无备份快照</p>
            <p className="text-[12px] text-ink-subtle">
              上方可随时保存当前 .env 快照，切换环境时也会自动去重备份
            </p>
          </div>
        ) : (
          items.map((item) => {
            const expanded = expandedFile === item.filename;
            const diff = diffMap[item.filename];
            const isProd = item.level === "prod";
            const confirmingDelete = confirmDeleteFile === item.filename;
            const isDeleting = deletingFile === item.filename;

            return (
              <div
                key={item.filename}
                className={`rounded-xl bg-surface border shadow-card transition-colors duration-150 overflow-hidden ${
                  item.is_manual
                    ? "border-sky-300/70 hover:border-sky-400/80 dark:border-sky-400/30 dark:hover:border-sky-400/45"
                    : "border-transparent hover:border-hairline-strong dark:border-hairline dark:hover:border-hairline-strong"
                }`}
              >
                <div className="p-3 flex items-center justify-between gap-2">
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
                      <div className="flex items-center gap-1.5 min-w-0">
                        <span
                          className={`text-[11px] px-1.5 py-0.5 rounded-md border font-medium shrink-0 whitespace-nowrap ${LEVEL_BADGE[item.level]}`}
                        >
                          {item.badge}
                        </span>
                        {item.is_manual && (
                          <span className="text-[11px] px-1.5 py-0.5 rounded-md border font-medium shrink-0 whitespace-nowrap bg-sky-50 text-sky-700 border-sky-300 dark:bg-sky-500/15 dark:text-sky-300 dark:border-sky-400/35">
                            手动
                          </span>
                        )}
                        <span className="font-mono-code text-[13px] text-ink truncate">
                          {item.db_value}
                        </span>
                        {item.is_current_same && (
                          <span className="text-[11px] px-1.5 py-0.5 rounded-md bg-recessed border border-hairline text-ink-secondary shrink-0 whitespace-nowrap">
                            与当前一致
                          </span>
                        )}
                      </div>
                      {item.note && (
                        <div
                          title={item.note}
                          className="mt-1 text-[12px] text-ink-secondary font-medium truncate"
                        >
                          {item.note}
                        </div>
                      )}
                      <div className="mt-1 flex items-center flex-wrap gap-x-2 gap-y-0.5 min-w-0 text-[11px] text-ink-muted tabular-nums">
                        <span className="min-w-0 truncate" title={item.created_at}>
                          {item.created_at}
                        </span>
                        <span className="shrink-0">·</span>
                        <span className="shrink-0">{formatBytes(item.size_bytes)}</span>
                        {item.is_duplicate && (
                          <span className="shrink-0 text-amber-700 dark:text-amber-300/85">
                            · 重复副本
                          </span>
                        )}
                      </div>
                    </div>
                  </button>

                  <div className="flex items-center gap-1.5 shrink-0">
                    <button
                      type="button"
                      disabled={actionBusy || item.is_current_same}
                      onClick={() => onRequestRollback(item)}
                      className={`pressable h-8 px-2.5 rounded-lg text-[12px] font-medium flex items-center gap-1.5 shrink-0 whitespace-nowrap cursor-pointer disabled:opacity-35 disabled:cursor-not-allowed ${
                        isProd
                          ? "bg-rose-50 hover:bg-rose-100 text-rose-700 border border-rose-300 dark:bg-rose-500/15 dark:hover:bg-rose-500/25 dark:text-rose-300 dark:border-rose-400/35"
                          : "bg-recessed hover:bg-hover text-ink-secondary hover:text-ink border border-hairline"
                      }`}
                    >
                      {isProd ? (
                        <Lock className="w-3.5 h-3.5 shrink-0" />
                      ) : (
                        <RotateCcw className="w-3.5 h-3.5 shrink-0" />
                      )}
                      <span>回滚</span>
                    </button>

                    {confirmingDelete ? (
                      <button
                        type="button"
                        disabled={actionBusy}
                        onClick={() => void handleConfirmDelete(item.filename)}
                        className="pressable h-8 px-2.5 rounded-lg text-[12px] font-medium bg-rose-600 hover:bg-rose-500 text-white shrink-0 whitespace-nowrap cursor-pointer disabled:opacity-40"
                      >
                        确认删除
                      </button>
                    ) : (
                      <button
                        type="button"
                        disabled={actionBusy}
                        onClick={() => armConfirmDelete(item.filename)}
                        title="删除此快照"
                        className="pressable h-8 w-8 rounded-lg text-ink-subtle hover:text-rose-600 dark:hover:text-rose-300 hover:bg-rose-500/10 flex items-center justify-center shrink-0 cursor-pointer disabled:opacity-35 disabled:cursor-not-allowed"
                      >
                        <Trash2 className={`w-3.5 h-3.5 ${isDeleting ? "animate-pulse" : ""}`} />
                      </button>
                    )}
                  </div>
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
